//! ETC1 and ETC2 blocks of imports for targets that store them (Android).
//!
//! ETC1 blocks use [`encode_etc1`] (Individual / Differential modes); ETC2 RGB blocks
//! ([`encode_etc2_rgb`]) additionally evaluate ETC2 Planar, T, and H modes and pick the lowest
//! squared-error representation. ETC2 RGBA8 adds an EAC block for the alpha ([`encode_alpha`]).
//! The formats, sizes and layout match the Unity 6000.0.71f1 Editor
//! (`tests/projects/texturecompression` Android profiles).

use super::BlockFormat;
use rayon::prelude::*;
use std::sync::OnceLock;

/// EAC modifier tables, each the negative half of its eight modifiers (the positive half is
/// `-m - 1` of each), as the ETC2 specification lists them.
const EAC_TABLES: [[i32; 4]; 16] = [
    [-3, -6, -9, -15],
    [-3, -7, -10, -13],
    [-2, -5, -8, -13],
    [-2, -4, -6, -13],
    [-3, -6, -8, -12],
    [-3, -7, -9, -11],
    [-4, -7, -8, -11],
    [-3, -5, -8, -11],
    [-2, -6, -8, -10],
    [-2, -5, -8, -10],
    [-2, -4, -8, -10],
    [-2, -5, -7, -10],
    [-3, -4, -7, -10],
    [-1, -2, -3, -10],
    [-4, -6, -8, -9],
    [-3, -5, -7, -9],
];

/// Precomputed eight-entry EAC modifier tables in index order (negative half, then positive).
const EAC_MODS: [[i32; 8]; 16] = {
    let mut out = [[0i32; 8]; 16];
    let mut t = 0;
    while t < 16 {
        let n = EAC_TABLES[t];
        out[t] = [
            n[0],
            n[1],
            n[2],
            n[3],
            -n[0] - 1,
            -n[1] - 1,
            -n[2] - 1,
            -n[3] - 1,
        ];
        t += 1;
    }
    out
};

/// Precomputed `EAC_MODS[table][k] * mul` as `i16` for `mul in 0..16`, avoiding per-candidate
/// scalar multiplies and GPR->SIMD transfers in the EAC search hot loop.
const EAC_MODS_MUL: [[[i16; 8]; 16]; 16] = {
    let mut out = [[[0i16; 8]; 16]; 16];
    let mut t = 0;
    while t < 16 {
        let mut mul = 0;
        while mul < 16 {
            let mut k = 0;
            while k < 8 {
                out[t][mul][k] = (EAC_MODS[t][k] * mul as i32) as i16;
                k += 1;
            }
            mul += 1;
        }
        t += 1;
    }
    out
};

/// The eight modifiers of an EAC table in index order: the negative ones, then the positive.
#[inline]
pub(super) fn eac_modifiers(table: usize) -> [i32; 8] {
    EAC_MODS[table]
}

/// Exact squared error of fitting an 8-entry byte palette `(base + mods_mul).clamp(0, 255)` to
/// 16 alpha texels. Uses ARM64 NEON directly in SIMD registers (zero GPR->SIMD lane transfers)
/// on aarch64 and auto-vectorizable byte arithmetic elsewhere.
#[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
#[inline(always)]
unsafe fn eac_palette_error_neon(
    a: core::arch::aarch64::uint8x16_t,
    base: i16,
    mods_mul: core::arch::aarch64::int16x8_t,
) -> i64 {
    use core::arch::aarch64::*;
    // SAFETY: Caller guarantees aarch64 NEON; `vqmovun_s16` saturates `< 0` to `0` and `> 255` to `255`,
    // matching `(base + mod * mul).clamp(0, 255) as u8` exactly for all `base in 0..=255`, `mod * mul in -225..=210`.
    unsafe {
        let sum16 = vaddq_s16(vdupq_n_s16(base), mods_mul);
        let pal = vqmovun_s16(sum16);
        let mut best = vabdq_u8(a, vdupq_lane_u8::<0>(pal));
        best = vminq_u8(best, vabdq_u8(a, vdupq_lane_u8::<1>(pal)));
        best = vminq_u8(best, vabdq_u8(a, vdupq_lane_u8::<2>(pal)));
        best = vminq_u8(best, vabdq_u8(a, vdupq_lane_u8::<3>(pal)));
        best = vminq_u8(best, vabdq_u8(a, vdupq_lane_u8::<4>(pal)));
        best = vminq_u8(best, vabdq_u8(a, vdupq_lane_u8::<5>(pal)));
        best = vminq_u8(best, vabdq_u8(a, vdupq_lane_u8::<6>(pal)));
        best = vminq_u8(best, vabdq_u8(a, vdupq_lane_u8::<7>(pal)));
        let sq_lo = vmull_u8(vget_low_u8(best), vget_low_u8(best));
        let sq_hi = vmull_high_u8(best, best);
        let sum32 = vaddq_u32(vpaddlq_u16(sq_lo), vpaddlq_u16(sq_hi));
        i64::from(vaddvq_u32(sum32))
    }
}

#[cfg(not(all(target_arch = "aarch64", target_feature = "neon")))]
#[inline]
fn eac_palette_error_scalar(alpha: &[u8; 16], base: i32, mods_mul: &[i16; 8]) -> i64 {
    let pal = mods_mul.map(|mm| (base + i32::from(mm)).clamp(0, 255) as u8);
    let mut min_d = [255u8; 16];
    for p in pal {
        for i in 0..16 {
            let d = alpha[i].abs_diff(p);
            if d < min_d[i] {
                min_d[i] = d;
            }
        }
    }
    let mut sum = 0u32;
    for d in min_d {
        let d = u32::from(d);
        sum += d * d;
    }
    i64::from(sum)
}

fn encode_alpha_search(alpha: &[u8; 16], lo: i32, hi: i32) -> [u8; 8] {
    let mut best = (i64::MAX, 0usize, 1i32, lo);
    #[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
    // SAFETY: `target_feature = "neon"` is enabled and `alpha` is 16 bytes.
    let alpha_vec = unsafe { core::arch::aarch64::vld1q_u8(alpha.as_ptr()) };

    'search: for (table, mods) in EAC_MODS.iter().enumerate() {
        let (low, high) = (mods[3], mods[7]);
        let span = high - low;
        let fit = ((hi - lo + span - 1) / span).clamp(1, 15);
        for mul in (fit - 1).max(1)..=(fit + 1).min(15) {
            let centre = ((lo - low * mul) + (hi - high * mul)) / 2;
            let mods_mul = &EAC_MODS_MUL[table][mul as usize];
            #[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
            // SAFETY: `target_feature = "neon"` is enabled and `mods_mul` is 8 `i16`s.
            let mods_mul_vec = unsafe { core::arch::aarch64::vld1q_s16(mods_mul.as_ptr()) };
            let mut prev_base = -1;
            for raw_base in centre - 1..=centre + 1 {
                let base = raw_base.clamp(0, 255);
                if base == prev_base {
                    continue;
                }
                prev_base = base;
                let pal_min = (base + low * mul).clamp(0, 255);
                let pal_max = (base + high * mul).clamp(0, 255);
                let d_lo = (pal_min - lo).max(0);
                let d_hi = (hi - pal_max).max(0);
                // Because `pal_min <= pal_max`, at most one of `d_lo`, `d_hi` is non-zero when
                // `lo == hi`, so `d_lo^2 + d_hi^2` is a valid lower bound for both `lo == hi` and
                // `lo < hi`.
                let lb = i64::from(d_lo * d_lo + d_hi * d_hi);
                if lb >= best.0 {
                    continue;
                }
                #[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
                // SAFETY: `target_feature = "neon"` is enabled.
                let e = unsafe { eac_palette_error_neon(alpha_vec, base as i16, mods_mul_vec) };
                #[cfg(not(all(target_arch = "aarch64", target_feature = "neon")))]
                let e = eac_palette_error_scalar(alpha, base, mods_mul);
                if e < best.0 {
                    best = (e, table, mul, base);
                    if e == 0 {
                        break 'search;
                    }
                }
            }
        }
    }
    let (_, table, mul, base) = best;
    let mods_mul = &EAC_MODS_MUL[table][mul as usize];
    let pal = mods_mul.map(|mm| (base + i32::from(mm)).clamp(0, 255) as u8);
    // Indices of the texels column by column, three bits each, the first texel highest.
    let mut bits = 0u64;
    for x in 0..4 {
        for y in 0..4 {
            let a = alpha[y * 4 + x];
            let mut best_err = u16::MAX;
            let mut index = 0u64;
            for (i, &p) in pal.iter().enumerate() {
                let d = u16::from(a.abs_diff(p));
                if d < best_err {
                    best_err = d;
                    index = i as u64;
                }
            }
            bits = (bits << 3) | index;
        }
    }
    let mut out = [0u8; 8];
    out[0] = base as u8;
    out[1] = ((mul as u8) << 4) | table as u8;
    out[2..].copy_from_slice(&bits.to_be_bytes()[2..]);
    out
}

/// Bit-exact LUT of encoded EAC blocks for uniform `[v; 16]` blocks (all 256 values).
fn constant_eac_lut() -> &'static [[u8; 8]; 256] {
    static LUT: OnceLock<[[u8; 8]; 256]> = OnceLock::new();
    LUT.get_or_init(|| {
        std::array::from_fn(|v| encode_alpha_search(&[v as u8; 16], v as i32, v as i32))
    })
}

/// An EAC block of 8-bit alpha (texels row by row): the table, multiplier and base value that
/// reproduce the texels with the least squared error, searched around the multiplier and base
/// that make each table span the block's alpha range.
pub fn encode_alpha(alpha: &[u8; 16]) -> [u8; 8] {
    let mut lo = alpha[0];
    let mut hi = alpha[0];
    for &a in &alpha[1..] {
        if a < lo {
            lo = a;
        }
        if a > hi {
            hi = a;
        }
    }
    if lo == hi {
        return constant_eac_lut()[lo as usize];
    }
    encode_alpha_search(alpha, i32::from(lo), i32::from(hi))
}

/// ETC1 luminance modifiers per table, for pixel indices 0..3 (the specification's order:
/// +a, +b, -a, -b).
const ETC1_MODIFIERS: [[i32; 4]; 8] = [
    [2, 8, -2, -8],
    [5, 17, -5, -17],
    [9, 29, -9, -29],
    [13, 42, -13, -42],
    [18, 60, -18, -60],
    [24, 80, -24, -80],
    [33, 106, -33, -106],
    [47, 183, -47, -183],
];

/// Texel indices `y * 4 + x` for each half `[flip][second]` in [`half`] order.
const HALF_TEXEL_IDX: [[[usize; 8]; 2]; 2] = [
    [[0, 1, 4, 5, 8, 9, 12, 13], [2, 3, 6, 7, 10, 11, 14, 15]],
    [[0, 1, 2, 3, 4, 5, 6, 7], [8, 9, 10, 11, 12, 13, 14, 15]],
];

/// Column-major ETC1/ETC2 bit positions `x * 4 + y` for each half `[flip][second]`.
const HALF_BIT_POS: [[[u32; 8]; 2]; 2] = [
    [[0, 4, 1, 5, 2, 6, 3, 7], [8, 12, 9, 13, 10, 14, 11, 15]],
    [[0, 4, 8, 12, 1, 5, 9, 13], [2, 6, 10, 14, 3, 7, 11, 15]],
];

/// Exact 8-texel sum quantization LUTs matching `(sum as f32 / 8.0 * max / 255.0).round() as i32`.
fn quant8_luts() -> &'static ([i32; 2041], [i32; 2041]) {
    static LUTS: OnceLock<([i32; 2041], [i32; 2041])> = OnceLock::new();
    LUTS.get_or_init(|| {
        let q31 = std::array::from_fn(|s| ((s as f32 / 8.0) * 31.0 / 255.0).round() as i32);
        let q15 = std::array::from_fn(|s| ((s as f32 / 8.0) * 15.0 / 255.0).round() as i32);
        (q31, q15)
    })
}

/// The texels (x, y) of one half of a block: columns 0-1 or 2-3, or rows 0-1 or 2-3 (`flip`).
#[cfg(test)]
fn half(flip: bool, second: bool) -> impl Iterator<Item = (usize, usize)> {
    let o = if second { 2 } else { 0 };
    (0..8).map(move |i| {
        if flip {
            (i % 4, o + i / 4)
        } else {
            (o + i % 2, i / 2)
        }
    })
}

/// The best table of a half around `base` (expanded 8-bit colour): (squared error, table,
/// per-texel indices in [`half`] order), pruning any table whose error cannot beat `bound`.
fn fit_half_bounded(
    block: &[[u8; 4]; 16],
    flip: bool,
    second: bool,
    base: [i32; 3],
    bound: i64,
) -> (i64, u32, [u32; 8]) {
    let idxs = HALF_TEXEL_IDX[usize::from(flip)][usize::from(second)];
    let mut tr = [0i32; 8];
    let mut tg = [0i32; 8];
    let mut tb = [0i32; 8];
    let mut sum_d = [0i32; 8];
    let mut base_err_sum = 0i64;
    for i in 0..8 {
        let t = block[idxs[i]];
        let r = i32::from(t[0]);
        let g = i32::from(t[1]);
        let b = i32::from(t[2]);
        tr[i] = r;
        tg[i] = g;
        tb[i] = b;
        let dr = r - base[0];
        let dg = g - base[1];
        let db = b - base[2];
        sum_d[i] = dr + dg + db;
        base_err_sum += i64::from(dr * dr + dg * dg + db * db);
    }
    let min_base = base[0].min(base[1]).min(base[2]);
    let max_base = base[0].max(base[1]).max(base[2]);

    let mut best_err = bound;
    let mut best_table = 0usize;
    let mut found = false;

    for (table, mods) in ETC1_MODIFIERS.iter().enumerate() {
        let a = mods[0];
        let b = mods[1];
        if min_base >= b && max_base <= 255 - b {
            // Unclamped algebraic form: err(m) = base_err + 3*m^2 - 2*m*sum_d.
            let thresh = 3 * (a + b);
            let ca = 3 * a * a;
            let cb = 3 * b * b;
            let a2 = 2 * a;
            let b2 = 2 * b;
            let mut delta = 0i32;
            for i in 0..8 {
                let abs_s = sum_d[i].abs();
                delta += if 2 * abs_s > thresh {
                    cb - b2 * abs_s
                } else {
                    ca - a2 * abs_s
                };
            }
            let sum = base_err_sum + i64::from(delta);
            if sum < best_err {
                best_err = sum;
                best_table = table;
                found = true;
            }
        } else {
            let pal = mods.map(|m| {
                [
                    (base[0] + m).clamp(0, 255),
                    (base[1] + m).clamp(0, 255),
                    (base[2] + m).clamp(0, 255),
                ]
            });
            let mut sum = 0i64;
            for i in 0..8 {
                let (r, g, b) = (tr[i], tg[i], tb[i]);
                let mut e = i32::MAX;
                for p in &pal {
                    let d0 = p[0] - r;
                    let d1 = p[1] - g;
                    let d2 = p[2] - b;
                    let err = d0 * d0 + d1 * d1 + d2 * d2;
                    if err < e {
                        e = err;
                    }
                }
                sum += i64::from(e);
                if sum >= best_err {
                    break;
                }
            }
            if sum < best_err {
                best_err = sum;
                best_table = table;
                found = true;
            }
        }
    }

    if !found {
        return (bound, 0, [0; 8]);
    }

    let mods = ETC1_MODIFIERS[best_table];
    let mut indices = [0u32; 8];
    let a = mods[0];
    let b = mods[1];
    if min_base >= b && max_base <= 255 - b {
        let thresh = 3 * (a + b);
        for i in 0..8 {
            let s = sum_d[i];
            indices[i] = if s >= 0 {
                if 2 * s > thresh { 1 } else { 0 }
            } else if -2 * s > thresh {
                3
            } else {
                2
            };
        }
    } else {
        let pal = mods.map(|m| {
            [
                (base[0] + m).clamp(0, 255),
                (base[1] + m).clamp(0, 255),
                (base[2] + m).clamp(0, 255),
            ]
        });
        for i in 0..8 {
            let (r, g, b) = (tr[i], tg[i], tb[i]);
            let (mut e, mut pick) = (i32::MAX, 0u32);
            for (k, p) in pal.iter().enumerate() {
                let d0 = p[0] - r;
                let d1 = p[1] - g;
                let d2 = p[2] - b;
                let err = d0 * d0 + d1 * d1 + d2 * d2;
                if err < e {
                    (e, pick) = (err, k as u32);
                }
            }
            indices[i] = pick;
        }
    }
    (best_err, best_table as u32, indices)
}

#[cfg(test)]
fn fit_half(
    block: &[[u8; 4]; 16],
    flip: bool,
    second: bool,
    base: [i32; 3],
) -> (i64, u32, [u32; 8]) {
    fit_half_bounded(block, flip, second, base, i64::MAX)
}

#[inline]
fn is_solid_rgb(block: &[[u8; 4]; 16]) -> bool {
    let r = block[0][0];
    let g = block[0][1];
    let b = block[0][2];
    block[1..]
        .iter()
        .all(|p| p[0] == r && p[1] == g && p[2] == b)
}

/// Bit-exact ETC1 encoding for a uniform solid RGB block `[r, g, b]`.
fn encode_etc1_solid(rgb: [u8; 3]) -> (i64, [u8; 8]) {
    let (q31, _) = quant8_luts();
    let c = [
        q31[usize::from(rgb[0]) * 8],
        q31[usize::from(rgb[1]) * 8],
        q31[usize::from(rgb[2]) * 8],
    ];
    let base = c.map(|v| (v << 3) | (v >> 2));
    let (r, g, b) = (i32::from(rgb[0]), i32::from(rgb[1]), i32::from(rgb[2]));
    let mut best_e = i32::MAX;
    let mut best_table = 0u32;
    let mut best_idx = 0u32;
    for (table, mods) in ETC1_MODIFIERS.iter().enumerate() {
        for (k, &m) in mods.iter().enumerate() {
            let d0 = (base[0] + m).clamp(0, 255) - r;
            let d1 = (base[1] + m).clamp(0, 255) - g;
            let d2 = (base[2] + m).clamp(0, 255) - b;
            let err = d0 * d0 + d1 * d1 + d2 * d2;
            if err < best_e {
                best_e = err;
                best_table = table as u32;
                best_idx = k as u32;
            }
        }
    }
    let mut word = 1u64 << 33; // diff = 1, flip = 0
    for ch in 0..3 {
        word |= (c[ch] as u64) << (59 - 8 * ch);
    }
    word |= u64::from(best_table) << 37 | u64::from(best_table) << 34;
    if (best_idx >> 1) != 0 {
        word |= 0xffffu64 << 16;
    }
    if (best_idx & 1) != 0 {
        word |= 0xffffu64;
    }
    (i64::from(best_e) * 16, word.to_be_bytes())
}

/// An ETC1 block (also a valid ETC2 RGB block) of RGBA8 texels row by row: each half takes its
/// average colour, differential when the two 5-bit averages are close enough, else individual
/// 4-bit, and the modifier table that fits its texels best; the split (columns or rows) with
/// the smaller error wins.
pub fn encode_etc1(block: &[[u8; 4]; 16]) -> [u8; 8] {
    encode_etc1_with_error(block).1
}

fn encode_etc1_with_error(block: &[[u8; 4]; 16]) -> (i64, [u8; 8]) {
    if is_solid_rgb(block) {
        return encode_etc1_solid([block[0][0], block[0][1], block[0][2]]);
    }
    // Precompute the four 2x2 quadrant RGB sums once for both vertical and horizontal splits.
    let quad_sum = |idxs: [usize; 4]| -> [usize; 3] {
        let mut s = [0usize; 3];
        for i in idxs {
            let t = block[i];
            s[0] += usize::from(t[0]);
            s[1] += usize::from(t[1]);
            s[2] += usize::from(t[2]);
        }
        s
    };
    let q00 = quad_sum([0, 1, 4, 5]);
    let q10 = quad_sum([2, 3, 6, 7]);
    let q01 = quad_sum([8, 9, 12, 13]);
    let q11 = quad_sum([10, 11, 14, 15]);
    let (q31, q15) = quant8_luts();

    let mut best = (i64::MAX, 0u64);
    for flip in [false, true] {
        let (s1, s2) = if flip {
            (
                [q00[0] + q10[0], q00[1] + q10[1], q00[2] + q10[2]],
                [q01[0] + q11[0], q01[1] + q11[1], q01[2] + q11[2]],
            )
        } else {
            (
                [q00[0] + q01[0], q00[1] + q01[1], q00[2] + q01[2]],
                [q10[0] + q11[0], q10[1] + q11[1], q10[2] + q11[2]],
            )
        };
        let c1 = [q31[s1[0]], q31[s1[1]], q31[s1[2]]];
        let c2 = [q31[s2[0]], q31[s2[1]], q31[s2[2]]];
        let diff = [c2[0] - c1[0], c2[1] - c1[1], c2[2] - c1[2]];
        let mut word = 0u64;
        let (b1, b2) = if (-4..=3).contains(&diff[0])
            && (-4..=3).contains(&diff[1])
            && (-4..=3).contains(&diff[2])
        {
            word |= 1 << 33;
            for c in 0..3 {
                word |= (c1[c] as u64) << (59 - 8 * c);
                word |= ((diff[c] & 7) as u64) << (56 - 8 * c);
            }
            let e = |v: i32| (v << 3) | (v >> 2);
            (c1.map(e), c2.map(e))
        } else {
            let c1 = [q15[s1[0]], q15[s1[1]], q15[s1[2]]];
            let c2 = [q15[s2[0]], q15[s2[1]], q15[s2[2]]];
            for c in 0..3 {
                word |= (c1[c] as u64) << (60 - 8 * c);
                word |= (c2[c] as u64) << (56 - 8 * c);
            }
            let e = |v: i32| (v << 4) | v;
            (c1.map(e), c2.map(e))
        };
        let (e1, t1, i1) = fit_half_bounded(block, flip, false, b1, best.0);
        if e1 >= best.0 {
            continue;
        }
        let (e2, t2, i2) = fit_half_bounded(block, flip, true, b2, best.0 - e1);
        if e1 + e2 >= best.0 {
            continue;
        }
        word |= u64::from(t1) << 37 | u64::from(t2) << 34 | u64::from(flip) << 32;
        let bits0 = HALF_BIT_POS[usize::from(flip)][0];
        let bits1 = HALF_BIT_POS[usize::from(flip)][1];
        for k in 0..8 {
            let idx0 = i1[k];
            let bit0 = bits0[k];
            word |= u64::from(idx0 >> 1) << (16 + bit0);
            word |= u64::from(idx0 & 1) << bit0;
            let idx1 = i2[k];
            let bit1 = bits1[k];
            word |= u64::from(idx1 >> 1) << (16 + bit1);
            word |= u64::from(idx1 & 1) << bit1;
        }
        best = (e1 + e2, word);
        if best.0 == 0 {
            break;
        }
    }
    (best.0, best.1.to_be_bytes())
}

/// ETC2 T-mode and H-mode distance table from the OpenGL ES 3.0 ETC2 specification.
const ETC2_DISTANCES: [i32; 8] = [3, 6, 11, 16, 23, 32, 41, 64];

#[inline]
fn expand4(v: u8) -> i32 {
    let v = i32::from(v & 0x0f);
    (v << 4) | v
}

#[inline]
fn expand6(v: u8) -> i32 {
    let v = i32::from(v & 0x3f);
    (v << 2) | (v >> 4)
}

#[inline]
fn expand7(v: u8) -> i32 {
    let v = i32::from(v & 0x7f);
    (v << 1) | (v >> 6)
}

#[inline]
fn quant_u8(v: f32, max: i32) -> u8 {
    ((v * max as f32 / 255.0).round() as i32).clamp(0, max) as u8
}

/// Packs 4-bit-per-channel ETC2 T/H pixel indices (row-major `block` order) into the big-endian
/// 32-bit MSB/LSB index words (column-major bit `x * 4 + y`).
fn pack_etc2_indices(indices: &[u32; 16]) -> [u8; 4] {
    let mut msb = 0u16;
    let mut lsb = 0u16;
    for y in 0..4 {
        for x in 0..4 {
            let idx = indices[y * 4 + x];
            let bit = x * 4 + y;
            msb |= (((idx >> 1) & 1) as u16) << bit;
            lsb |= ((idx & 1) as u16) << bit;
        }
    }
    let m = msb.to_be_bytes();
    let l = lsb.to_be_bytes();
    [m[0], m[1], l[0], l[1]]
}

/// Fits a 4-entry RGB palette to all 16 texels, returning `(squared_error, indices)`.
fn fit_palette4(block: &[[u8; 4]; 16], pal: &[[i32; 3]; 4], bound: i64) -> (i64, [u32; 16]) {
    let mut sum = 0i64;
    let mut indices = [0u32; 16];
    for (i, t) in block.iter().enumerate() {
        let (r, g, b) = (i32::from(t[0]), i32::from(t[1]), i32::from(t[2]));
        let (mut best_e, mut pick) = (i32::MAX, 0u32);
        for (k, p) in pal.iter().enumerate() {
            let d0 = p[0] - r;
            let d1 = p[1] - g;
            let d2 = p[2] - b;
            let err = d0 * d0 + d1 * d1 + d2 * d2;
            if err < best_e {
                best_e = err;
                pick = k as u32;
            }
        }
        indices[i] = pick;
        sum += i64::from(best_e);
        if sum >= bound {
            return (sum, indices);
        }
    }
    (sum, indices)
}

#[inline]
fn pack_etc2_planar(o_q: [u8; 3], h_q: [u8; 3], v_q: [u8; 3]) -> [u8; 8] {
    let (ro, go, bo) = (o_q[0], o_q[1], o_q[2]);
    let (rh, gh, bh) = (h_q[0], h_q[1], h_q[2]);
    let (rv, gv, bv) = (v_q[0], v_q[1], v_q[2]);

    // Ensure R does not overflow: bit 7 is free, bits 6..1 = ro[5..0], bit 0 = go[6].
    let d0_lo = ((ro & 0x3f) << 1) | ((go >> 6) & 1);
    let r_pad = if (d0_lo & 4) != 0 { 0x80u8 } else { 0x00u8 };
    let d0 = r_pad | d0_lo;

    // Ensure G does not overflow: bit 7 is free, bits 6..1 = go[5..0], bit 0 = bo[5].
    let d1_lo = ((go & 0x3f) << 1) | ((bo >> 5) & 1);
    let g_pad = if (d1_lo & 4) != 0 { 0x80u8 } else { 0x00u8 };
    let d1 = g_pad | d1_lo;

    // Force B overflow: bits 4..3 = bo[4..3], bits 1..0 = bo[2..1]; bits 7..5 and bit 2 are free.
    let bo_hi = (bo >> 3) & 3;
    let bo_mid = (bo >> 1) & 3;
    let d2 = if bo_hi + bo_mid < 4 {
        (bo_hi << 3) | 4 | bo_mid
    } else {
        0xe0 | (bo_hi << 3) | bo_mid
    };

    let d3 = ((bo & 1) << 7) | ((rh & 0x3e) << 1) | 2 | (rh & 1);
    let d4 = ((gh & 0x7f) << 1) | ((bh >> 5) & 1);
    let d5 = ((bh & 0x1f) << 3) | ((rv >> 3) & 7);
    let d6 = ((rv & 7) << 5) | ((gv >> 2) & 0x1f);
    let d7 = ((gv & 3) << 6) | (bv & 0x3f);

    [d0, d1, d2, d3, d4, d5, d6, d7]
}

/// Fits an ETC2 Planar block via least-squares RGB plane regression across the 4×4 texels,
/// aborting early if the error cannot beat `bound`.
fn fit_etc2_planar_bounded(block: &[[u8; 4]; 16], bound: i64) -> Option<(i64, [u8; 8])> {
    // Row and column integer sums are exact in f32 (<= 1020 each) and match the f32
    // dx/dy plane regression bit-for-bit.
    let mut row_sum = [[0i32; 3]; 4];
    let mut col_sum = [[0i32; 3]; 4];
    for y in 0..4 {
        for x in 0..4 {
            let t = block[y * 4 + x];
            for c in 0..3 {
                let v = i32::from(t[c]);
                row_sum[y][c] += v;
                col_sum[x][c] += v;
            }
        }
    }
    let mut o_q = [0u8; 3];
    let mut h_q = [0u8; 3];
    let mut v_q = [0u8; 3];
    let max_bits = [63, 127, 63];
    for c in 0..3 {
        let mean = (row_sum[0][c] + row_sum[1][c] + row_sum[2][c] + row_sum[3][c]) as f32;
        let sx =
            (-3 * col_sum[0][c] - col_sum[1][c] + col_sum[2][c] + 3 * col_sum[3][c]) as f32 * 0.5;
        let sy =
            (-3 * row_sum[0][c] - row_sum[1][c] + row_sum[2][c] + 3 * row_sum[3][c]) as f32 * 0.5;
        let m = mean / 16.0;
        let gx = sx / 20.0;
        let gy = sy / 20.0;
        let o = m - 1.5 * gx - 1.5 * gy;
        let h = o + 4.0 * gx;
        let v = o + 4.0 * gy;
        o_q[c] = quant_u8(o, max_bits[c]);
        h_q[c] = quant_u8(h, max_bits[c]);
        v_q[c] = quant_u8(v, max_bits[c]);
    }

    let o_exp = [expand6(o_q[0]), expand7(o_q[1]), expand6(o_q[2])];
    let dh = [
        expand6(h_q[0]) - o_exp[0],
        expand7(h_q[1]) - o_exp[1],
        expand6(h_q[2]) - o_exp[2],
    ];
    let dv = [
        expand6(v_q[0]) - o_exp[0],
        expand7(v_q[1]) - o_exp[1],
        expand6(v_q[2]) - o_exp[2],
    ];

    let mut err = 0i64;
    let mut row_base = [4 * o_exp[0] + 2, 4 * o_exp[1] + 2, 4 * o_exp[2] + 2];
    for y in 0..4 {
        let mut cur = row_base;
        for x in 0..4 {
            let t = block[y * 4 + x];
            let d0 = (cur[0] >> 2).clamp(0, 255) - i32::from(t[0]);
            let d1 = (cur[1] >> 2).clamp(0, 255) - i32::from(t[1]);
            let d2 = (cur[2] >> 2).clamp(0, 255) - i32::from(t[2]);
            err += i64::from(d0 * d0 + d1 * d1 + d2 * d2);
            cur[0] += dh[0];
            cur[1] += dh[1];
            cur[2] += dh[2];
        }
        if err >= bound {
            return None;
        }
        row_base[0] += dv[0];
        row_base[1] += dv[1];
        row_base[2] += dv[2];
    }

    Some((err, pack_etc2_planar(o_q, h_q, v_q)))
}

#[cfg(test)]
fn fit_etc2_planar(block: &[[u8; 4]; 16]) -> (i64, [u8; 8]) {
    fit_etc2_planar_bounded(block, i64::MAX).unwrap()
}

/// Finds two 4-bit representative RGB endpoints for a 4×4 block via max-variance channel split
/// followed by two iterations of 2-means clustering.
fn cluster_two_colors_4bit(block: &[[u8; 4]; 16]) -> ([u8; 3], [u8; 3]) {
    let mut min_c = [255u8; 3];
    let mut max_c = [0u8; 3];
    let mut tf = [[0.0f32; 3]; 16];
    for (i, t) in block.iter().enumerate() {
        for c in 0..3 {
            let v = t[c];
            if v < min_c[c] {
                min_c[c] = v;
            }
            if v > max_c[c] {
                max_c[c] = v;
            }
            tf[i][c] = f32::from(v);
        }
    }
    let span = [
        max_c[0] - min_c[0],
        max_c[1] - min_c[1],
        max_c[2] - min_c[2],
    ];
    let axis = if span[0] >= span[1] && span[0] >= span[2] {
        0
    } else if span[1] >= span[2] {
        1
    } else {
        2
    };
    let mid = ((u16::from(min_c[axis]) + u16::from(max_c[axis])) / 2) as u8;
    let mut c0 = [0.0f32; 3];
    let mut c1 = [0.0f32; 3];
    let mut n0 = 0u32;
    let mut n1 = 0u32;
    for (i, t) in block.iter().enumerate() {
        if t[axis] <= mid {
            c0[0] += tf[i][0];
            c0[1] += tf[i][1];
            c0[2] += tf[i][2];
            n0 += 1;
        } else {
            c1[0] += tf[i][0];
            c1[1] += tf[i][1];
            c1[2] += tf[i][2];
            n1 += 1;
        }
    }
    if n0 > 0 {
        let inv = n0 as f32;
        c0[0] /= inv;
        c0[1] /= inv;
        c0[2] /= inv;
    }
    if n1 > 0 {
        let inv = n1 as f32;
        c1[0] /= inv;
        c1[1] /= inv;
        c1[2] /= inv;
    } else {
        c1 = c0;
    }

    for _ in 0..2 {
        let mut s0 = [0.0f32; 3];
        let mut s1 = [0.0f32; 3];
        let mut k0 = 0u32;
        let mut k1 = 0u32;
        for p in &tf {
            let e00 = p[0] - c0[0];
            let e01 = p[1] - c0[1];
            let e02 = p[2] - c0[2];
            let e10 = p[0] - c1[0];
            let e11 = p[1] - c1[1];
            let e12 = p[2] - c1[2];
            let d0 = e00 * e00 + e01 * e01 + e02 * e02;
            let d1 = e10 * e10 + e11 * e11 + e12 * e12;
            if d0 <= d1 {
                s0[0] += p[0];
                s0[1] += p[1];
                s0[2] += p[2];
                k0 += 1;
            } else {
                s1[0] += p[0];
                s1[1] += p[1];
                s1[2] += p[2];
                k1 += 1;
            }
        }
        if k0 > 0 && k1 > 0 {
            let ik0 = k0 as f32;
            let ik1 = k1 as f32;
            for c in 0..3 {
                c0[c] = s0[c] / ik0;
                c1[c] = s1[c] / ik1;
            }
        } else {
            break;
        }
    }

    (
        [
            quant_u8(c0[0], 15),
            quant_u8(c0[1], 15),
            quant_u8(c0[2], 15),
        ],
        [
            quant_u8(c1[0], 15),
            quant_u8(c1[1], 15),
            quant_u8(c1[2], 15),
        ],
    )
}

fn pack_etc2_t(c0: [u8; 3], c1: [u8; 3], dist_idx: usize, indices: &[u32; 16]) -> [u8; 8] {
    let r0_hi = (c0[0] >> 2) & 3;
    let r0_lo = c0[0] & 3;
    // Force R overflow: bits 4..3 = r0[3..2], bits 1..0 = r0[1..0]; bits 7..5 and bit 2 are free.
    let d0 = if r0_hi + r0_lo < 4 {
        (r0_hi << 3) | 4 | r0_lo
    } else {
        0xe0 | (r0_hi << 3) | r0_lo
    };
    let d1 = ((c0[1] & 0x0f) << 4) | (c0[2] & 0x0f);
    let d2 = ((c1[0] & 0x0f) << 4) | (c1[1] & 0x0f);
    let d3 = ((c1[2] & 0x0f) << 4) | (((dist_idx as u8) & 6) << 1) | 2 | ((dist_idx as u8) & 1);
    let idx = pack_etc2_indices(indices);
    [d0, d1, d2, d3, idx[0], idx[1], idx[2], idx[3]]
}

fn pack_etc2_h(c0: [u8; 3], c1: [u8; 3], dist_idx: usize, indices: &[u32; 16]) -> [u8; 8] {
    // Prevent R overflow: bit 7 is free, bits 6..3 = r0[3..0], bits 2..0 = g0[3..1].
    let d0_lo = ((c0[0] & 0x0f) << 3) | ((c0[1] >> 1) & 7);
    let r_pad = if (d0_lo & 4) != 0 { 0x80u8 } else { 0x00u8 };
    let d0 = r_pad | d0_lo;

    // Force G overflow: bit 4 = g0[0], bit 3 = b0[3], bits 1..0 = b0[2..1]; bits 7..5 and bit 2 free.
    let g_lo = ((c0[1] & 1) << 1) | ((c0[2] >> 3) & 1);
    let b_mid = (c0[2] >> 1) & 3;
    let d1 = if g_lo + b_mid < 4 {
        (g_lo << 3) | 4 | b_mid
    } else {
        0xe0 | (g_lo << 3) | b_mid
    };

    let d2 = ((c0[2] & 1) << 7) | ((c1[0] & 0x0f) << 3) | ((c1[1] >> 1) & 7);
    let d3 = ((c1[1] & 1) << 7)
        | ((c1[2] & 0x0f) << 3)
        | ((dist_idx as u8) & 4)
        | 2
        | (((dist_idx as u8) >> 1) & 1);
    let idx = pack_etc2_indices(indices);
    [d0, d1, d2, d3, idx[0], idx[1], idx[2], idx[3]]
}

/// Evaluates ETC2 T-mode and H-mode sharing precomputed per-texel base distances and channel sums,
/// computing palette indices only once for the winning candidate (bit-exact with full search).
fn fit_etc2_t_and_h(
    block: &[[u8; 4]; 16],
    ca: [u8; 3],
    cb: [u8; 3],
    mut bound: i64,
) -> Option<[u8; 8]> {
    let pa = [expand4(ca[0]), expand4(ca[1]), expand4(ca[2])];
    let pb = [expand4(cb[0]), expand4(cb[1]), expand4(cb[2])];

    let mut tr = [0i32; 16];
    let mut tg = [0i32; 16];
    let mut tb = [0i32; 16];
    let mut ea = [0i32; 16];
    let mut eb = [0i32; 16];
    let mut sa = [0i32; 16];
    let mut sb = [0i32; 16];
    let mut base_min = [0i32; 16];
    for i in 0..16 {
        let t = block[i];
        let (r, g, b) = (i32::from(t[0]), i32::from(t[1]), i32::from(t[2]));
        tr[i] = r;
        tg[i] = g;
        tb[i] = b;
        let dra = r - pa[0];
        let dga = g - pa[1];
        let dba = b - pa[2];
        ea[i] = dra * dra + dga * dga + dba * dba;
        sa[i] = (dra + dga + dba).abs();
        let drb = r - pb[0];
        let dgb = g - pb[1];
        let dbb = b - pb[2];
        eb[i] = drb * drb + dgb * dgb + dbb * dbb;
        sb[i] = (drb + dgb + dbb).abs();
        base_min[i] = ea[i].min(eb[i]);
    }

    let pa_min = pa[0].min(pa[1]).min(pa[2]);
    let pa_max = pa[0].max(pa[1]).max(pa[2]);
    let pb_min = pb[0].min(pb[1]).min(pb[2]);
    let pb_max = pb[0].max(pb[1]).max(pb[2]);

    // T-mode: tries (ca, cb) then (cb, ca).
    let mut best_t: Option<([u8; 3], [u8; 3], usize)> = None;
    let same = ca == cb;
    let orderings: &[([u8; 3], [u8; 3], [i32; 3], i32, i32, &[i32; 16], &[i32; 16])] = if same {
        &[(ca, cb, pb, pb_min, pb_max, &eb, &sb)]
    } else {
        &[
            (ca, cb, pb, pb_min, pb_max, &eb, &sb),
            (cb, ca, pa, pa_min, pa_max, &ea, &sa),
        ]
    };
    for &(c0, c1, p1, p1_min, p1_max, e1, s1) in orderings {
        for (dist_idx, &d) in ETC2_DISTANCES.iter().enumerate() {
            let err: i64 = if p1_min >= d && p1_max <= 255 - d {
                let c3 = 3 * d * d;
                let d2 = 2 * d;
                let mut sum = 0i32;
                for i in 0..16 {
                    let e_mod = e1[i] + c3 - d2 * s1[i];
                    sum += base_min[i].min(e_mod);
                }
                i64::from(sum)
            } else {
                let pp = [
                    (p1[0] + d).clamp(0, 255),
                    (p1[1] + d).clamp(0, 255),
                    (p1[2] + d).clamp(0, 255),
                ];
                let pm = [
                    (p1[0] - d).clamp(0, 255),
                    (p1[1] - d).clamp(0, 255),
                    (p1[2] - d).clamp(0, 255),
                ];
                let mut sum = 0i32;
                for i in 0..16 {
                    let (r, g, b) = (tr[i], tg[i], tb[i]);
                    let dp0 = pp[0] - r;
                    let dp1 = pp[1] - g;
                    let dp2 = pp[2] - b;
                    let ep = dp0 * dp0 + dp1 * dp1 + dp2 * dp2;
                    let dm0 = pm[0] - r;
                    let dm1 = pm[1] - g;
                    let dm2 = pm[2] - b;
                    let em = dm0 * dm0 + dm1 * dm1 + dm2 * dm2;
                    sum += base_min[i].min(ep).min(em);
                }
                i64::from(sum)
            };
            if err < bound {
                bound = err;
                best_t = Some((c0, c1, dist_idx));
            }
        }
    }

    if bound == 0
        && let Some((c0, c1, dist_idx)) = best_t
    {
        let p0 = [expand4(c0[0]), expand4(c0[1]), expand4(c0[2])];
        let p1 = [expand4(c1[0]), expand4(c1[1]), expand4(c1[2])];
        let d = ETC2_DISTANCES[dist_idx];
        let pal = [
            p0,
            [
                (p1[0] + d).clamp(0, 255),
                (p1[1] + d).clamp(0, 255),
                (p1[2] + d).clamp(0, 255),
            ],
            p1,
            [
                (p1[0] - d).clamp(0, 255),
                (p1[1] - d).clamp(0, 255),
                (p1[2] - d).clamp(0, 255),
            ],
        ];
        let (_, indices) = fit_palette4(block, &pal, i64::MAX);
        return Some(pack_etc2_t(c0, c1, dist_idx, &indices));
    }

    // H-mode: unordered endpoints {pa, pb} with ±d.
    let (hi, lo) = if ca >= cb { (ca, cb) } else { (cb, ca) };
    let both_min = pa_min.min(pb_min);
    let both_max = pa_max.max(pb_max);
    let mut best_h: Option<([u8; 3], [u8; 3], usize)> = None;
    for (dist_idx, &d) in ETC2_DISTANCES.iter().enumerate() {
        let need_ge = (dist_idx & 1) == 1;
        if same && !need_ge {
            continue;
        }
        let err: i64 = if both_min >= d && both_max <= 255 - d {
            let d2 = 2 * d;
            let mut sum = 16 * 3 * d * d;
            for i in 0..16 {
                sum += (ea[i] - d2 * sa[i]).min(eb[i] - d2 * sb[i]);
            }
            i64::from(sum)
        } else {
            let pap = [
                (pa[0] + d).clamp(0, 255),
                (pa[1] + d).clamp(0, 255),
                (pa[2] + d).clamp(0, 255),
            ];
            let pam = [
                (pa[0] - d).clamp(0, 255),
                (pa[1] - d).clamp(0, 255),
                (pa[2] - d).clamp(0, 255),
            ];
            let pbp = [
                (pb[0] + d).clamp(0, 255),
                (pb[1] + d).clamp(0, 255),
                (pb[2] + d).clamp(0, 255),
            ];
            let pbm = [
                (pb[0] - d).clamp(0, 255),
                (pb[1] - d).clamp(0, 255),
                (pb[2] - d).clamp(0, 255),
            ];
            let mut sum = 0i32;
            for i in 0..16 {
                let (r, g, b) = (tr[i], tg[i], tb[i]);
                let e0 = (pap[0] - r).pow(2) + (pap[1] - g).pow(2) + (pap[2] - b).pow(2);
                let e1 = (pam[0] - r).pow(2) + (pam[1] - g).pow(2) + (pam[2] - b).pow(2);
                let e2 = (pbp[0] - r).pow(2) + (pbp[1] - g).pow(2) + (pbp[2] - b).pow(2);
                let e3 = (pbm[0] - r).pow(2) + (pbm[1] - g).pow(2) + (pbm[2] - b).pow(2);
                sum += e0.min(e1).min(e2.min(e3));
            }
            i64::from(sum)
        };
        if err < bound {
            bound = err;
            let (c0, c1) = if need_ge { (hi, lo) } else { (lo, hi) };
            best_h = Some((c0, c1, dist_idx));
        }
    }

    if let Some((c0, c1, dist_idx)) = best_h {
        let p0 = [expand4(c0[0]), expand4(c0[1]), expand4(c0[2])];
        let p1 = [expand4(c1[0]), expand4(c1[1]), expand4(c1[2])];
        let d = ETC2_DISTANCES[dist_idx];
        let pal = [
            [
                (p0[0] + d).clamp(0, 255),
                (p0[1] + d).clamp(0, 255),
                (p0[2] + d).clamp(0, 255),
            ],
            [
                (p0[0] - d).clamp(0, 255),
                (p0[1] - d).clamp(0, 255),
                (p0[2] - d).clamp(0, 255),
            ],
            [
                (p1[0] + d).clamp(0, 255),
                (p1[1] + d).clamp(0, 255),
                (p1[2] + d).clamp(0, 255),
            ],
            [
                (p1[0] - d).clamp(0, 255),
                (p1[1] - d).clamp(0, 255),
                (p1[2] - d).clamp(0, 255),
            ],
        ];
        let (_, indices) = fit_palette4(block, &pal, i64::MAX);
        return Some(pack_etc2_h(c0, c1, dist_idx, &indices));
    }

    if let Some((c0, c1, dist_idx)) = best_t {
        let p0 = [expand4(c0[0]), expand4(c0[1]), expand4(c0[2])];
        let p1 = [expand4(c1[0]), expand4(c1[1]), expand4(c1[2])];
        let d = ETC2_DISTANCES[dist_idx];
        let pal = [
            p0,
            [
                (p1[0] + d).clamp(0, 255),
                (p1[1] + d).clamp(0, 255),
                (p1[2] + d).clamp(0, 255),
            ],
            p1,
            [
                (p1[0] - d).clamp(0, 255),
                (p1[1] - d).clamp(0, 255),
                (p1[2] - d).clamp(0, 255),
            ],
        ];
        let (_, indices) = fit_palette4(block, &pal, i64::MAX);
        return Some(pack_etc2_t(c0, c1, dist_idx, &indices));
    }

    None
}

/// Bit-exact ETC2 RGB8 encoding for a uniform solid RGB block `[r, g, b]`.
fn encode_etc2_rgb_solid(rgb: [u8; 3]) -> [u8; 8] {
    let (mut best_err, mut best_bytes) = encode_etc1_solid(rgb);
    if best_err == 0 {
        return best_bytes;
    }
    let (r, g, b) = (i32::from(rgb[0]), i32::from(rgb[1]), i32::from(rgb[2]));
    let o_q = [
        quant_u8(f32::from(rgb[0]), 63),
        quant_u8(f32::from(rgb[1]), 127),
        quant_u8(f32::from(rgb[2]), 63),
    ];
    let o_exp = [expand6(o_q[0]), expand7(o_q[1]), expand6(o_q[2])];
    let planar_err =
        i64::from((o_exp[0] - r).pow(2) + (o_exp[1] - g).pow(2) + (o_exp[2] - b).pow(2)) * 16;
    if planar_err < best_err {
        best_err = planar_err;
        best_bytes = pack_etc2_planar(o_q, o_q, o_q);
        if best_err == 0 {
            return best_bytes;
        }
    }
    let c4 = [
        quant_u8(f32::from(rgb[0]), 15),
        quant_u8(f32::from(rgb[1]), 15),
        quant_u8(f32::from(rgb[2]), 15),
    ];
    let p = [expand4(c4[0]), expand4(c4[1]), expand4(c4[2])];
    let e_base = (p[0] - r).pow(2) + (p[1] - g).pow(2) + (p[2] - b).pow(2);

    // T-mode (ca == cb == c4): check all 8 distances on 1 pixel.
    let mut best_t: Option<(usize, u32)> = None;
    for (dist_idx, &d) in ETC2_DISTANCES.iter().enumerate() {
        let mut best_1 = e_base;
        let mut pick = 0u32;
        let ep = ((p[0] + d).clamp(0, 255) - r).pow(2)
            + ((p[1] + d).clamp(0, 255) - g).pow(2)
            + ((p[2] + d).clamp(0, 255) - b).pow(2);
        if ep < best_1 {
            best_1 = ep;
            pick = 1;
        }
        let em = ((p[0] - d).clamp(0, 255) - r).pow(2)
            + ((p[1] - d).clamp(0, 255) - g).pow(2)
            + ((p[2] - d).clamp(0, 255) - b).pow(2);
        if em < best_1 {
            best_1 = em;
            pick = 3;
        }
        let err = i64::from(best_1) * 16;
        if err < best_err {
            best_err = err;
            best_t = Some((dist_idx, pick));
        }
    }
    if best_err == 0
        && let Some((dist_idx, pick)) = best_t
    {
        return pack_etc2_t(c4, c4, dist_idx, &[pick; 16]);
    }

    // H-mode (ca == cb == c4): only odd dist_idx (need_ge == true).
    let mut best_h: Option<(usize, u32)> = None;
    for (dist_idx, &d) in ETC2_DISTANCES.iter().enumerate() {
        if (dist_idx & 1) == 0 {
            continue;
        }
        let ep = ((p[0] + d).clamp(0, 255) - r).pow(2)
            + ((p[1] + d).clamp(0, 255) - g).pow(2)
            + ((p[2] + d).clamp(0, 255) - b).pow(2);
        let em = ((p[0] - d).clamp(0, 255) - r).pow(2)
            + ((p[1] - d).clamp(0, 255) - g).pow(2)
            + ((p[2] - d).clamp(0, 255) - b).pow(2);
        let (best_1, pick) = if em < ep { (em, 1u32) } else { (ep, 0u32) };
        let err = i64::from(best_1) * 16;
        if err < best_err {
            best_err = err;
            best_h = Some((dist_idx, pick));
        }
    }
    if let Some((dist_idx, pick)) = best_h {
        return pack_etc2_h(c4, c4, dist_idx, &[pick; 16]);
    }
    if let Some((dist_idx, pick)) = best_t {
        return pack_etc2_t(c4, c4, dist_idx, &[pick; 16]);
    }
    best_bytes
}

/// An ETC2 RGB8 colour block of RGBA8 texels row by row: evaluates ETC1 Individual/Differential,
/// ETC2 Planar (smooth gradients), ETC2 T-mode, and ETC2 H-mode (sharp two-hue edges) and selects
/// the lowest squared-error mode.
pub fn encode_etc2_rgb(block: &[[u8; 4]; 16]) -> [u8; 8] {
    if is_solid_rgb(block) {
        return encode_etc2_rgb_solid([block[0][0], block[0][1], block[0][2]]);
    }
    let (mut best_err, mut best_bytes) = encode_etc1_with_error(block);
    if best_err == 0 {
        return best_bytes;
    }
    if let Some((planar_err, planar_bytes)) = fit_etc2_planar_bounded(block, best_err) {
        best_err = planar_err;
        best_bytes = planar_bytes;
        if best_err == 0 {
            return best_bytes;
        }
    }
    let (ca, cb) = cluster_two_colors_4bit(block);
    if let Some(th_bytes) = fit_etc2_t_and_h(block, ca, cb, best_err) {
        best_bytes = th_bytes;
    }
    best_bytes
}

/// Fits two 5-bit differential base values (`0..=31`, `c2 - c1 in -4..=3`) close to the two
/// halves' channel averages so an ETC2 punch-through block never overflows into T/H/Planar modes.
#[inline]
fn fit_diff5(a1: f32, a2: f32) -> (i32, i32) {
    let c1 = (a1 * 31.0 / 255.0).round() as i32;
    let c2 = (a2 * 31.0 / 255.0).round() as i32;
    let diff = c2 - c1;
    if (-4..=3).contains(&diff) {
        (c1.clamp(0, 31), c2.clamp(0, 31))
    } else {
        let span = if diff > 3 { 3 } else { -4 };
        let mid = ((a1 + a2) * 0.5 * 31.0 / 255.0).round() as i32;
        let b1 = (mid - span / 2).clamp(0, 31);
        let b2 = (b1 + span).clamp(0, 31);
        let b1 = (b2 - span).clamp(0, 31);
        (b1, b2)
    }
}

/// Best punch-through modifier table for one half when `opaque == 0`: texels with `alpha < 128`
/// take index 2 (`[0, 0, 0, 0]`), opaque texels choose among index 0 (`0`), 1 (`+b`), and 3 (`-b`).
fn fit_punchthrough_half_bounded(
    block: &[[u8; 4]; 16],
    flip: bool,
    second: bool,
    base: [i32; 3],
    bound: i64,
) -> (i64, u32, [u32; 8]) {
    let idxs = HALF_TEXEL_IDX[usize::from(flip)][usize::from(second)];
    let mut tr = [0i32; 8];
    let mut tg = [0i32; 8];
    let mut tb = [0i32; 8];
    let mut opaque_mask = 0u8;
    let mut sum_d = [0i32; 8];
    let mut base_err_sum = 0i64;
    for i in 0..8 {
        let t = block[idxs[i]];
        if t[3] >= 128 {
            opaque_mask |= 1 << i;
            let (r, g, b) = (i32::from(t[0]), i32::from(t[1]), i32::from(t[2]));
            tr[i] = r;
            tg[i] = g;
            tb[i] = b;
            let dr = r - base[0];
            let dg = g - base[1];
            let db = b - base[2];
            sum_d[i] = dr + dg + db;
            base_err_sum += i64::from(dr * dr + dg * dg + db * db);
        }
    }
    if opaque_mask == 0 {
        return (0, 0, [2; 8]);
    }
    let min_base = base[0].min(base[1]).min(base[2]);
    let max_base = base[0].max(base[1]).max(base[2]);
    let mut best_err = bound;
    let mut best_table = 0usize;
    let mut found = false;

    for (table, mods) in ETC1_MODIFIERS.iter().enumerate() {
        let b = mods[1];
        if min_base >= b && max_base <= 255 - b {
            let cb = 3 * b * b;
            let b2 = 2 * b;
            let thresh = 3 * b;
            let mut delta = 0i32;
            for i in 0..8 {
                if (opaque_mask & (1 << i)) == 0 {
                    continue;
                }
                let abs_s = sum_d[i].abs();
                if 2 * abs_s > thresh {
                    delta += cb - b2 * abs_s;
                }
            }
            let sum = base_err_sum + i64::from(delta);
            if sum < best_err {
                best_err = sum;
                best_table = table;
                found = true;
            }
        } else {
            let choices = [
                [
                    base[0].clamp(0, 255),
                    base[1].clamp(0, 255),
                    base[2].clamp(0, 255),
                ],
                [
                    (base[0] + b).clamp(0, 255),
                    (base[1] + b).clamp(0, 255),
                    (base[2] + b).clamp(0, 255),
                ],
                [
                    (base[0] - b).clamp(0, 255),
                    (base[1] - b).clamp(0, 255),
                    (base[2] - b).clamp(0, 255),
                ],
            ];
            let mut sum = 0i64;
            for i in 0..8 {
                if (opaque_mask & (1 << i)) == 0 {
                    continue;
                }
                let (r, g, b_ch) = (tr[i], tg[i], tb[i]);
                let e0 = (choices[0][0] - r).pow(2)
                    + (choices[0][1] - g).pow(2)
                    + (choices[0][2] - b_ch).pow(2);
                let e1 = (choices[1][0] - r).pow(2)
                    + (choices[1][1] - g).pow(2)
                    + (choices[1][2] - b_ch).pow(2);
                let e3 = (choices[2][0] - r).pow(2)
                    + (choices[2][1] - g).pow(2)
                    + (choices[2][2] - b_ch).pow(2);
                sum += i64::from(e0.min(e1).min(e3));
                if sum >= best_err {
                    break;
                }
            }
            if sum < best_err {
                best_err = sum;
                best_table = table;
                found = true;
            }
        }
    }

    if !found {
        return (bound, 0, [2; 8]);
    }

    let b = ETC1_MODIFIERS[best_table][1];
    let mut indices = [2u32; 8];
    if min_base >= b && max_base <= 255 - b {
        let thresh = 3 * b;
        for i in 0..8 {
            if (opaque_mask & (1 << i)) == 0 {
                continue;
            }
            let s = sum_d[i];
            indices[i] = if s >= 0 {
                if 2 * s > thresh { 1 } else { 0 }
            } else if -2 * s > thresh {
                3
            } else {
                0
            };
        }
    } else {
        let choices = [
            (
                0u32,
                [
                    base[0].clamp(0, 255),
                    base[1].clamp(0, 255),
                    base[2].clamp(0, 255),
                ],
            ),
            (
                1u32,
                [
                    (base[0] + b).clamp(0, 255),
                    (base[1] + b).clamp(0, 255),
                    (base[2] + b).clamp(0, 255),
                ],
            ),
            (
                3u32,
                [
                    (base[0] - b).clamp(0, 255),
                    (base[1] - b).clamp(0, 255),
                    (base[2] - b).clamp(0, 255),
                ],
            ),
        ];
        for i in 0..8 {
            if (opaque_mask & (1 << i)) == 0 {
                continue;
            }
            let (r, g, b_ch) = (tr[i], tg[i], tb[i]);
            let (mut e, mut pick) = (i32::MAX, 0u32);
            for (idx, p) in choices {
                let d0 = p[0] - r;
                let d1 = p[1] - g;
                let d2 = p[2] - b_ch;
                let err = d0 * d0 + d1 * d1 + d2 * d2;
                if err < e {
                    (e, pick) = (err, idx);
                }
            }
            indices[i] = pick;
        }
    }
    (best_err, best_table as u32, indices)
}

/// An ETC2 RGB8 punch-through alpha1 block of RGBA8 texels row by row: always uses 5+3-bit
/// differential colour without mode overflow; sets the opaque bit when every texel has
/// `alpha >= 128`, else clears it so index 2 encodes transparent black.
pub fn encode_etc2_rgba1(block: &[[u8; 4]; 16]) -> [u8; 8] {
    let mut opaque_count = 0u32;
    for t in block {
        opaque_count += u32::from(t[3] >= 128);
    }
    if opaque_count == 0 {
        // All 16 texels transparent: opaque=0, base=0, diff=0, tables=0, flip=0, all indices=2 (msb=0xffff, lsb=0).
        return (0xffffu64 << 16).to_be_bytes();
    }
    let all_opaque = opaque_count == 16;
    if all_opaque && is_solid_rgb(block) {
        return encode_etc1_solid([block[0][0], block[0][1], block[0][2]]).1;
    }
    let mut best = (i64::MAX, 0u64);
    for flip in [false, true] {
        let average = |second: bool| -> Option<[f32; 3]> {
            let mut sum = [0u32; 3];
            let mut count = 0u32;
            for idx in HALF_TEXEL_IDX[usize::from(flip)][usize::from(second)] {
                let t = block[idx];
                if all_opaque || t[3] >= 128 {
                    sum[0] += u32::from(t[0]);
                    sum[1] += u32::from(t[1]);
                    sum[2] += u32::from(t[2]);
                    count += 1;
                }
            }
            (count > 0).then(|| {
                let c = count as f32;
                [sum[0] as f32 / c, sum[1] as f32 / c, sum[2] as f32 / c]
            })
        };
        let (a1, a2) = match (average(false), average(true)) {
            (Some(a), Some(b)) => (a, b),
            (Some(a), None) => (a, a),
            (None, Some(b)) => (b, b),
            (None, None) => ([0.0; 3], [0.0; 3]),
        };
        let mut c1 = [0i32; 3];
        let mut c2 = [0i32; 3];
        for c in 0..3 {
            (c1[c], c2[c]) = fit_diff5(a1[c], a2[c]);
        }
        let diff = [c2[0] - c1[0], c2[1] - c1[1], c2[2] - c1[2]];
        let mut word = if all_opaque { 1u64 << 33 } else { 0u64 };
        for c in 0..3 {
            word |= (c1[c] as u64) << (59 - 8 * c);
            word |= ((diff[c] & 7) as u64) << (56 - 8 * c);
        }
        let expand = |v: i32| (v << 3) | (v >> 2);
        let (b1, b2) = (c1.map(expand), c2.map(expand));
        let (e1, t1, i1) = if all_opaque {
            fit_half_bounded(block, flip, false, b1, best.0)
        } else {
            fit_punchthrough_half_bounded(block, flip, false, b1, best.0)
        };
        if e1 >= best.0 {
            continue;
        }
        let (e2, t2, i2) = if all_opaque {
            fit_half_bounded(block, flip, true, b2, best.0 - e1)
        } else {
            fit_punchthrough_half_bounded(block, flip, true, b2, best.0 - e1)
        };
        if e1 + e2 >= best.0 {
            continue;
        }
        word |= u64::from(t1) << 37 | u64::from(t2) << 34 | u64::from(flip) << 32;
        let bits0 = HALF_BIT_POS[usize::from(flip)][0];
        let bits1 = HALF_BIT_POS[usize::from(flip)][1];
        for k in 0..8 {
            let idx0 = i1[k];
            let bit0 = bits0[k];
            word |= u64::from(idx0 >> 1) << (16 + bit0);
            word |= u64::from(idx0 & 1) << bit0;
            let idx1 = i2[k];
            let bit1 = bits1[k];
            word |= u64::from(idx1 >> 1) << (16 + bit1);
            word |= u64::from(idx1 & 1) << bit1;
        }
        best = (e1 + e2, word);
        if best.0 == 0 {
            break;
        }
    }
    best.1.to_be_bytes()
}

/// How partial edge 4×4 blocks sample texels past `(w, h)`.
#[derive(Clone, Copy)]
enum EdgeMode {
    /// Wrap across the full image (`% w`, `% h`), matching the Editor's tiled `< 4` mip blocks.
    Tile,
    /// Tile only within the remaining partial strip, matching runtime EAC compression.
    RuntimeTile,
    /// Clamp to `(w - 1, h - 1)` so NPOT textures never bleed opposite-edge pixels into partial
    /// 4×4 boundary blocks.
    Clamp,
}

/// Gathers one 4x4 RGBA8 block at `(bx, by)`, using a direct 4-row copy for interior blocks
/// and edge-padded fallback only at partial edges.
#[inline]
fn gather_block(
    rgba: &[u8],
    w: usize,
    h: usize,
    bx: usize,
    by: usize,
    edge: EdgeMode,
) -> [[u8; 4]; 16] {
    let mut block = [[0u8; 4]; 16];
    let x0 = bx * 4;
    let y0 = by * 4;
    if x0 + 4 <= w && y0 + 4 <= h {
        let stride = w * 4;
        let mut src = (y0 * w + x0) * 4;
        for row in 0..4 {
            let r = &rgba[src..src + 16];
            block[row * 4].copy_from_slice(&r[0..4]);
            block[row * 4 + 1].copy_from_slice(&r[4..8]);
            block[row * 4 + 2].copy_from_slice(&r[8..12]);
            block[row * 4 + 3].copy_from_slice(&r[12..16]);
            src += stride;
        }
        return block;
    }
    for (i, texel) in block.iter_mut().enumerate() {
        let (x, y) = match edge {
            EdgeMode::RuntimeTile => (
                x0 + (i % 4) % (w - x0).min(4),
                y0 + (i / 4) % (h - y0).min(4),
            ),
            EdgeMode::Tile => ((x0 + i % 4) % w, (y0 + i / 4) % h),
            EdgeMode::Clamp => ((x0 + i % 4).min(w - 1), (y0 + i / 4).min(h - 1)),
        };
        texel.copy_from_slice(&rgba[(y * w + x) * 4..][..4]);
    }
    block
}

/// Compresses one RGBA8 level (rows as stored; a level smaller than a block repeats as tiles in
/// it, as the Editor's blocks do) to ETC1/ETC2/EAC blocks.
pub fn compress_level(rgba: &[u8], width: u32, height: u32, format: BlockFormat) -> Vec<u8> {
    compress(rgba, width, height, format, EdgeMode::Tile)
}

/// Compresses one RGBA8 level to ETC1/ETC2/EAC blocks, clamping partial 4×4 edge blocks to
/// `(width - 1, height - 1)` instead of wrapping to `(0, 0)`. Bit-identical to
/// [`compress_level`] when both dimensions are multiples of 4, while preventing opposite-edge
/// color/alpha bleeding on NPOT textures.
pub fn compress_level_clamped(
    rgba: &[u8],
    width: u32,
    height: u32,
    format: BlockFormat,
) -> Vec<u8> {
    compress(rgba, width, height, format, EdgeMode::Clamp)
}

pub(super) fn compress_runtime_eac(
    rgba: &[u8],
    width: u32,
    height: u32,
    format: BlockFormat,
) -> Vec<u8> {
    assert!(format.is_eac());
    compress(rgba, width, height, format, EdgeMode::RuntimeTile)
}

fn compress(rgba: &[u8], width: u32, height: u32, format: BlockFormat, edge: EdgeMode) -> Vec<u8> {
    let (w, h) = (width.max(1) as usize, height.max(1) as usize);
    let (bw, bh) = (w.div_ceil(4), h.div_ceil(4));
    let size = format.block_bytes();
    let mut out = vec![0u8; bw * bh * size];
    let encode_row = |(by, row): (usize, &mut [u8])| match format {
        BlockFormat::EacR => {
            for bx in 0..bw {
                let block = gather_block(rgba, w, h, bx, by, edge);
                row[bx * 8..bx * 8 + 8].copy_from_slice(&encode_alpha(&block.map(|t| t[0])));
            }
        }
        BlockFormat::EacRg => {
            for bx in 0..bw {
                let block = gather_block(rgba, w, h, bx, by, edge);
                let dst = &mut row[bx * 16..bx * 16 + 16];
                dst[..8].copy_from_slice(&encode_alpha(&block.map(|t| t[0])));
                dst[8..].copy_from_slice(&encode_alpha(&block.map(|t| t[1])));
            }
        }
        BlockFormat::Etc2Rgba1 => {
            for bx in 0..bw {
                let block = gather_block(rgba, w, h, bx, by, edge);
                row[bx * 8..bx * 8 + 8].copy_from_slice(&encode_etc2_rgba1(&block));
            }
        }
        BlockFormat::Etc1 => {
            for bx in 0..bw {
                let block = gather_block(rgba, w, h, bx, by, edge);
                row[bx * 8..bx * 8 + 8].copy_from_slice(&encode_etc1(&block));
            }
        }
        BlockFormat::Etc2Rgba8 => {
            let mut last_solid: Option<([u8; 3], [u8; 8])> = None;
            for bx in 0..bw {
                let block = gather_block(rgba, w, h, bx, by, edge);
                let dst = &mut row[bx * 16..bx * 16 + 16];
                dst[..8].copy_from_slice(&encode_alpha(&block.map(|t| t[3])));
                if is_solid_rgb(&block) {
                    let rgb = [block[0][0], block[0][1], block[0][2]];
                    let encoded = match last_solid {
                        Some((prev, bytes)) if prev == rgb => bytes,
                        _ => {
                            let bytes = encode_etc2_rgb_solid(rgb);
                            last_solid = Some((rgb, bytes));
                            bytes
                        }
                    };
                    dst[8..].copy_from_slice(&encoded);
                } else {
                    dst[8..].copy_from_slice(&encode_etc2_rgb(&block));
                }
            }
        }
        _ => {
            let mut last_solid: Option<([u8; 3], [u8; 8])> = None;
            for bx in 0..bw {
                let block = gather_block(rgba, w, h, bx, by, edge);
                if is_solid_rgb(&block) {
                    let rgb = [block[0][0], block[0][1], block[0][2]];
                    let encoded = match last_solid {
                        Some((prev, bytes)) if prev == rgb => bytes,
                        _ => {
                            let bytes = encode_etc2_rgb_solid(rgb);
                            last_solid = Some((rgb, bytes));
                            bytes
                        }
                    };
                    row[bx * size..bx * size + size].copy_from_slice(&encoded);
                } else {
                    row[bx * size..bx * size + size].copy_from_slice(&encode_etc2_rgb(&block));
                }
            }
        }
    };
    if bw * bh >= 256 && bh >= 4 {
        out.par_chunks_mut(bw * size)
            .enumerate()
            .for_each(encode_row);
    } else {
        out.chunks_mut(bw * size).enumerate().for_each(encode_row);
    }
    out
}

/// CPU reads use the eight-bit EAC interpretation measured in texturecompression. GPU
/// sampling uses the unsigned eleven-bit definition, including its multiplier-zero case.
pub(super) fn eac_texel(block: &[u8], x: usize, y: usize, eleven: bool) -> u16 {
    let table = (block[1] & 15) as usize;
    let multiplier = i32::from(block[1] >> 4);
    let bits = u64::from_be_bytes([
        0, 0, block[2], block[3], block[4], block[5], block[6], block[7],
    ]);
    let index = ((bits >> ((15 - (x * 4 + y)) * 3)) & 7) as usize;
    let modifier = eac_modifiers(table)[index];
    let base = i32::from(block[0]);
    if eleven {
        (base * 8 + 4 + modifier * if multiplier == 0 { 1 } else { multiplier * 8 }).clamp(0, 2047)
            as u16
    } else {
        (base + modifier * multiplier).clamp(0, 255) as u16
    }
}

pub(super) fn decode_eac_texel(format: BlockFormat, block: &[u8], index: usize) -> [u8; 4] {
    let (x, y) = (index % 4, index / 4);
    let mut output = [0, 0, 0, 255];
    output[0] = eac_texel(block, x, y, false) as u8;
    if format == BlockFormat::EacRg {
        output[1] = eac_texel(&block[8..], x, y, false) as u8;
    }
    output
}

/// Fixed-point approximation of the measured OpenGL channel conversion. The complete
/// eac.values control retains one-UNorm16-step residuals for multiplier-zero blocks;
/// other profiles use ideal UNorm11. No byte-precision reduction is applied to GPU data.
fn eac_gpu_value(value: u16, measured: bool) -> u16 {
    if measured {
        const SCALE_NUMERATOR: u32 = 65567;
        const SCALE_DENOMINATOR: u32 = 2048;
        let expanded =
            (u32::from(value) * SCALE_NUMERATOR + SCALE_DENOMINATOR / 2) / SCALE_DENOMINATOR;
        expanded as u16
    } else {
        ((u32::from(value) * 65535 + 1023) / 2047) as u16
    }
}

/// Tightly packed unsigned normalized 16-bit red or red/green channels for GPU upload.
pub fn decode_eac_gpu(
    format: BlockFormat,
    blocks: &[u8],
    width: u32,
    height: u32,
    measured: bool,
) -> Vec<u8> {
    assert!(format.is_eac());
    let (w, h) = (width.max(1) as usize, height.max(1) as usize);
    let channels = if format == BlockFormat::EacR { 1 } else { 2 };
    let mut output = vec![0; w * h * channels * 2];
    let columns = w.div_ceil(4);
    for (i, block) in blocks.chunks_exact(format.block_bytes()).enumerate() {
        let (bx, by) = (i % columns * 4, i / columns * 4);
        if by >= h {
            break;
        }
        for y in 0..4.min(h - by) {
            for x in 0..4.min(w - bx) {
                for channel in 0..channels {
                    let value = eac_texel(&block[channel * 8..], x, y, true);
                    let at = (((by + y) * w + bx + x) * channels + channel) * 2;
                    output[at..at + 2]
                        .copy_from_slice(&eac_gpu_value(value, measured).to_le_bytes());
                }
            }
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn eac_cpu_bytes_and_gpu_channels_use_distinct_precision() {
        let red = [128, 13, 255, 255, 255, 255, 255, 255];
        let green = [64, 48, 0, 0, 0, 0, 0, 0];
        let block: Vec<_> = red.into_iter().chain(green).collect();
        for format in [BlockFormat::EacR, BlockFormat::EacRg] {
            let bytes = &block[..format.block_bytes()];
            for index in 0..16 {
                assert_eq!(
                    decode_eac_texel(format, bytes, index),
                    [
                        128,
                        if format == BlockFormat::EacRg { 55 } else { 0 },
                        0,
                        255
                    ]
                );
            }
            let blocks = bytes.repeat(format.level_size(3, 7) / format.block_bytes());
            let gpu = decode_eac_gpu(format, &blocks, 3, 7, true);
            let channels = if format == BlockFormat::EacR { 1 } else { 2 };
            assert_eq!(gpu.len(), 3 * 7 * channels * 2);
            for pixel in gpu.chunks_exact(channels * 2) {
                // Unity 6000.0.71f1, texturecompression eac.manual controls.
                assert_eq!(u16::from_le_bytes(pixel[..2].try_into().unwrap()), 33200);
                if channels == 2 {
                    assert_eq!(u16::from_le_bytes(pixel[2..].try_into().unwrap()), 14215);
                }
            }
            assert_eq!(
                super::super::decode_block_texel(format, bytes, 0).unwrap()[0],
                128.0 / 255.0
            );
            assert!(super::super::decode_block_texel(format, bytes, 16).is_none());
            assert!(
                super::super::decode_block_texel(format, &bytes[..bytes.len() - 1], 0).is_none()
            );
        }
    }
    #[test]
    fn runtime_eac_partial_blocks_repeat_the_remaining_rows_and_columns() {
        let rgba: Vec<_> = (0..5)
            .flat_map(|y| (0..6).flat_map(move |x| [(x * 39) as u8, (y * 51) as u8, 0, 255]))
            .collect();
        let encoded = compress_runtime_eac(&rgba, 6, 5, BlockFormat::EacRg);
        let mut edge = [[0; 4]; 16];
        for (i, pixel) in edge.iter_mut().enumerate() {
            let x = 4 + (i % 4) % 2;
            pixel.copy_from_slice(&rgba[(4 * 6 + x) * 4..][..4]);
        }
        assert_eq!(&encoded[48..56], &encode_alpha(&edge.map(|p| p[0])));
        assert_eq!(&encoded[56..64], &encode_alpha(&edge.map(|p| p[1])));
    }

    #[test]
    fn etc2_rgba1_round_trips_opaque_transparent_and_mixed_blocks() {
        let opaque = [[180, 90, 40, 255]; 16];
        let encoded_opaque = encode_etc2_rgba1(&opaque);
        assert_ne!(encoded_opaque[3] & 2, 0, "opaque bit set");
        let mut decoded = [0u32; 16];
        texture2ddecoder::decode_etc2_rgba1_block(&encoded_opaque, &mut decoded);
        for p in decoded {
            let [b, g, r, a] = p.to_le_bytes();
            assert_eq!(a, 255);
            assert!((i32::from(r) - 180).abs() <= 8);
            assert!((i32::from(g) - 90).abs() <= 8);
            assert!((i32::from(b) - 40).abs() <= 8);
        }

        let mut mixed = [[200, 100, 50, 255]; 16];
        for i in [0, 3, 5, 10, 15] {
            mixed[i] = [12, 34, 56, 0];
        }
        mixed[1] = [240, 140, 90, 255];
        mixed[2] = [160, 60, 10, 255];
        let encoded_mixed = encode_etc2_rgba1(&mixed);
        assert_eq!(encoded_mixed[3] & 2, 0, "opaque bit clear");
        texture2ddecoder::decode_etc2_rgba1_block(&encoded_mixed, &mut decoded);
        for (i, p) in decoded.into_iter().enumerate() {
            let [b, g, r, a] = p.to_le_bytes();
            if mixed[i][3] < 128 {
                assert_eq!(a, 0, "texel {i} transparent");
            } else {
                assert_eq!(a, 255, "texel {i} opaque");
                assert!(
                    (i32::from(r) - i32::from(mixed[i][0])).abs() <= 16,
                    "texel {i} r"
                );
                assert!(
                    (i32::from(g) - i32::from(mixed[i][1])).abs() <= 16,
                    "texel {i} g"
                );
                assert!(
                    (i32::from(b) - i32::from(mixed[i][2])).abs() <= 16,
                    "texel {i} b"
                );
            }
        }

        // Extreme contrast halves must stay in differential range without T/H/Planar overflow.
        let mut extreme = [[0, 0, 0, 255]; 16];
        for y in 0..4 {
            for x in 2..4 {
                extreme[y * 4 + x] = [255, 255, 255, 255];
            }
        }
        let encoded_extreme = encode_etc2_rgba1(&extreme);
        texture2ddecoder::decode_etc2_rgba1_block(&encoded_extreme, &mut decoded);
        for p in decoded {
            assert_eq!(p.to_le_bytes()[3], 255);
        }
    }

    #[test]
    fn etc_and_eac_encoders_match_reference_search_bit_for_bit() {
        let mut block = [[0u8; 4]; 16];
        for (i, px) in block.iter_mut().enumerate() {
            *px = [
                ((i * 19 + 11) & 0xff) as u8,
                ((i * 37 + 5) & 0xff) as u8,
                ((i * 53 + 29) & 0xff) as u8,
                ((i * 17) & 0xff) as u8,
            ];
        }
        // Verify optimized fit_half matches unoptimized table/modifier scan bit-for-bit.
        for flip in [false, true] {
            for second in [false, true] {
                let base = [120, 95, 160];
                let got = fit_half(&block, flip, second, base);
                let mut ref_best = (i64::MAX, 0u32, [0u32; 8]);
                for (table, mods) in ETC1_MODIFIERS.iter().enumerate() {
                    let mut sum = 0i64;
                    let mut indices = [0u32; 8];
                    for (i, (x, y)) in half(flip, second).enumerate() {
                        let t = block[y * 4 + x];
                        let (mut e, mut pick) = (i64::MAX, 0u32);
                        for (k, m) in mods.iter().enumerate() {
                            let err: i64 = (0..3)
                                .map(|c| {
                                    let d =
                                        i64::from((base[c] + m).clamp(0, 255)) - i64::from(t[c]);
                                    d * d
                                })
                                .sum();
                            if err < e {
                                (e, pick) = (err, k as u32);
                            }
                        }
                        indices[i] = pick;
                        sum += e;
                    }
                    if sum < ref_best.0 {
                        ref_best = (sum, table as u32, indices);
                    }
                }
                assert_eq!(got, ref_best);
            }
        }
        // Verify encode_alpha matches unoptimized search bit-for-bit on a full-range ramp.
        let alpha_in = block.map(|p| p[3]);
        let alpha = encode_alpha(&alpha_in);
        let (lo, hi) = alpha_in.iter().fold((255i32, 0i32), |(lo, hi), &a| {
            (lo.min(a.into()), hi.max(a.into()))
        });
        let mut ref_best = (i64::MAX, 0usize, 1i32, lo);
        'ref_search: for table in 0..16 {
            let mods = eac_modifiers(table);
            let (low, high) = (mods[3], mods[7]);
            let span = high - low;
            let fit = ((hi - lo + span - 1) / span).clamp(1, 15);
            for mul in (fit - 1).max(1)..=(fit + 1).min(15) {
                let centre = ((lo - low * mul) + (hi - high * mul)) / 2;
                for base in centre - 1..=centre + 1 {
                    let base = base.clamp(0, 255);
                    let mut sum = 0i64;
                    for &a in &alpha_in {
                        let a = i32::from(a);
                        let best_d = mods
                            .iter()
                            .map(|m| {
                                let d = (base + m * mul).clamp(0, 255) - a;
                                d * d
                            })
                            .min()
                            .unwrap();
                        sum += i64::from(best_d);
                    }
                    if sum < ref_best.0 {
                        ref_best = (sum, table, mul, base);
                        if sum == 0 {
                            break 'ref_search;
                        }
                    }
                }
            }
        }
        assert_eq!(alpha[0], ref_best.3 as u8);
        assert_eq!(alpha[1], ((ref_best.2 as u8) << 4) | ref_best.1 as u8);
        for y in 0..4 {
            for x in 0..4 {
                let decoded = eac_texel(&alpha, x, y, false) as i32;
                assert!((decoded - i32::from(alpha_in[y * 4 + x])).abs() <= 24);
            }
        }
    }

    fn decode_etc2_block_rgb(bytes: &[u8; 8]) -> [[u8; 3]; 16] {
        let mut out = [0u32; 16];
        texture2ddecoder::decode_etc2_rgb_block(bytes, &mut out);
        std::array::from_fn(|i| {
            let [b, g, r, _] = out[i].to_le_bytes();
            [r, g, b]
        })
    }

    fn block_mse(src: &[[u8; 4]; 16], decoded: &[[u8; 3]; 16]) -> i64 {
        src.iter()
            .zip(decoded.iter())
            .map(|(a, b)| {
                let dr = i64::from(a[0]) - i64::from(b[0]);
                let dg = i64::from(a[1]) - i64::from(b[1]);
                let db = i64::from(a[2]) - i64::from(b[2]);
                dr * dr + dg * dg + db * db
            })
            .sum()
    }

    #[test]
    fn etc2_planar_packs_and_decodes_across_all_blue_overflow_cases() {
        // Test every 6-bit blue origin value (0..64) so both underflow and overflow B-trigger
        // branches and R/G non-overflow padding are verified against the ETC2 spec decoder.
        for bo in 0u8..64 {
            let mut block = [[0u8; 4]; 16];
            let o = [expand6(19), expand7(73), expand6(bo)];
            let h = [expand6(45), expand7(101), expand6(bo.wrapping_add(17) & 63)];
            let v = [expand6(9), expand7(31), expand6(bo.wrapping_add(39) & 63)];
            for y in 0..4i32 {
                for x in 0..4i32 {
                    let r = ((x * (h[0] - o[0]) + y * (v[0] - o[0]) + 4 * o[0] + 2) >> 2)
                        .clamp(0, 255) as u8;
                    let g = ((x * (h[1] - o[1]) + y * (v[1] - o[1]) + 4 * o[1] + 2) >> 2)
                        .clamp(0, 255) as u8;
                    let b = ((x * (h[2] - o[2]) + y * (v[2] - o[2]) + 4 * o[2] + 2) >> 2)
                        .clamp(0, 255) as u8;
                    block[(y * 4 + x) as usize] = [r, g, b, 255];
                }
            }
            let (err, packed) = fit_etc2_planar(&block);
            let decoded = decode_etc2_block_rgb(&packed);
            assert_eq!(
                block_mse(&block, &decoded),
                err,
                "planar bit-packing mismatch for bo={bo}"
            );
            assert!(
                err <= 16 * 3 * 16,
                "planar gradient error too high for bo={bo}: {err}"
            );
        }
    }

    #[test]
    fn etc2_t_mode_packs_and_decodes_exact_palette() {
        for r0 in 0u8..16 {
            for dist_idx in 0usize..8 {
                let c0 = [r0, (r0 * 5 + 3) & 15, (r0 * 7 + 1) & 15];
                let c1 = [(r0 + 7) & 15, (r0 + 11) & 15, (r0 + 3) & 15];
                let p0 = [expand4(c0[0]), expand4(c0[1]), expand4(c0[2])];
                let p1 = [expand4(c1[0]), expand4(c1[1]), expand4(c1[2])];
                let d = ETC2_DISTANCES[dist_idx];
                let pal = [
                    p0,
                    [
                        (p1[0] + d).clamp(0, 255),
                        (p1[1] + d).clamp(0, 255),
                        (p1[2] + d).clamp(0, 255),
                    ],
                    p1,
                    [
                        (p1[0] - d).clamp(0, 255),
                        (p1[1] - d).clamp(0, 255),
                        (p1[2] - d).clamp(0, 255),
                    ],
                ];
                let indices: [u32; 16] = std::array::from_fn(|i| ((i + dist_idx) & 3) as u32);
                let packed = pack_etc2_t(c0, c1, dist_idx, &indices);
                let decoded = decode_etc2_block_rgb(&packed);
                for (i, (&idx, &px)) in indices.iter().zip(decoded.iter()).enumerate() {
                    let expected = pal[idx as usize].map(|v| v as u8);
                    assert_eq!(
                        px, expected,
                        "T-mode mismatch r0={r0} d={dist_idx} pixel={i}"
                    );
                }
            }
        }
    }

    #[test]
    fn etc2_h_mode_packs_and_decodes_exact_palette() {
        for seed in 0u8..16 {
            let ca = [seed, (seed * 3 + 5) & 15, (seed * 11 + 2) & 15];
            let cb = [(seed + 9) & 15, (seed + 4) & 15, (seed + 13) & 15];
            let (hi, lo) = if ca >= cb { (ca, cb) } else { (cb, ca) };
            for dist_idx in 0usize..8 {
                let (c0, c1) = if (dist_idx & 1) == 1 {
                    (hi, lo)
                } else {
                    (lo, hi)
                };
                let p0 = [expand4(c0[0]), expand4(c0[1]), expand4(c0[2])];
                let p1 = [expand4(c1[0]), expand4(c1[1]), expand4(c1[2])];
                let d = ETC2_DISTANCES[dist_idx];
                let pal = [
                    [
                        (p0[0] + d).clamp(0, 255),
                        (p0[1] + d).clamp(0, 255),
                        (p0[2] + d).clamp(0, 255),
                    ],
                    [
                        (p0[0] - d).clamp(0, 255),
                        (p0[1] - d).clamp(0, 255),
                        (p0[2] - d).clamp(0, 255),
                    ],
                    [
                        (p1[0] + d).clamp(0, 255),
                        (p1[1] + d).clamp(0, 255),
                        (p1[2] + d).clamp(0, 255),
                    ],
                    [
                        (p1[0] - d).clamp(0, 255),
                        (p1[1] - d).clamp(0, 255),
                        (p1[2] - d).clamp(0, 255),
                    ],
                ];
                let indices: [u32; 16] = std::array::from_fn(|i| ((i * 3 + dist_idx) & 3) as u32);
                let packed = pack_etc2_h(c0, c1, dist_idx, &indices);
                let decoded = decode_etc2_block_rgb(&packed);
                for (i, (&idx, &px)) in indices.iter().zip(decoded.iter()).enumerate() {
                    let expected = pal[idx as usize].map(|v| v as u8);
                    assert_eq!(
                        px, expected,
                        "H-mode mismatch seed={seed} d={dist_idx} pixel={i}"
                    );
                }
            }
        }
    }

    #[test]
    fn etc2_rgb_sharply_outperforms_etc1_on_diagonal_two_hue_edges_and_gradients() {
        // Diagonal bright-white line across a saturated pink UI band: ETC1 subblocks mix hues,
        // while ETC2 T/H modes represent both exact hues cleanly.
        let pink = [238u8, 51, 136, 255];
        let white = [255u8, 255, 255, 255];
        let mut diag = [pink; 16];
        for i in 0..4 {
            diag[i * 4 + i] = white;
        }
        let etc1_mse = block_mse(&diag, &decode_etc2_block_rgb(&encode_etc1(&diag)));
        let etc2_mse = block_mse(&diag, &decode_etc2_block_rgb(&encode_etc2_rgb(&diag)));
        assert!(
            etc2_mse * 10 < etc1_mse,
            "expected ETC2 T/H mode to cut diagonal edge MSE by >10x: etc1={etc1_mse}, etc2={etc2_mse}"
        );

        // Smooth 2D RGB gradient: ETC2 Planar mode eliminates subblock staircasing.
        let mut grad = [[0u8; 4]; 16];
        for y in 0..4 {
            for x in 0..4 {
                grad[y * 4 + x] = [
                    (40 + x * 48 + y * 12) as u8,
                    (200 - x * 16 - y * 36) as u8,
                    (60 + x * 20 + y * 40) as u8,
                    255,
                ];
            }
        }
        let g_etc1 = block_mse(&grad, &decode_etc2_block_rgb(&encode_etc1(&grad)));
        let g_etc2 = block_mse(&grad, &decode_etc2_block_rgb(&encode_etc2_rgb(&grad)));
        assert!(
            g_etc2 * 20 < g_etc1,
            "expected ETC2 Planar mode to cut smooth gradient MSE by >20x: etc1={g_etc1}, etc2={g_etc2}"
        );
    }

    #[test]
    fn etc2_clamped_npot_avoids_opposite_edge_bleed_and_matches_aligned_levels() {
        // Aligned 16x12 level: clamped and tiled encoders must produce bit-identical blocks.
        let mut aligned = vec![0u8; 16 * 12 * 4];
        for y in 0..12 {
            for x in 0..16 {
                let i = (y * 16 + x) * 4;
                aligned[i..i + 4].copy_from_slice(&[(x * 15) as u8, (y * 20) as u8, 120, 200]);
            }
        }
        assert_eq!(
            compress_level_clamped(&aligned, 16, 12, BlockFormat::Etc2Rgb),
            compress_level(&aligned, 16, 12, BlockFormat::Etc2Rgb),
            "aligned ETC2 RGB8 must be bit-identical between clamped and tiled encoders"
        );
        assert_eq!(
            compress_level_clamped(&aligned, 16, 12, BlockFormat::Etc2Rgba8),
            compress_level(&aligned, 16, 12, BlockFormat::Etc2Rgba8),
            "aligned ETC2 RGBA8 must be bit-identical between clamped and tiled encoders"
        );

        // NPOT 17x13 sprite: left column (x < 4) is bright red, right column (x == 16, single
        // valid pixel in the rightmost partial 4x4 block) is pure blue. Tiling wraps x=0..2 (red)
        // into the rightmost block, while clamping repeats x=16 (blue) so the right edge stays
        // pure blue with zero red bleed.
        let (w, h) = (17usize, 13usize);
        let mut npot = vec![0u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let px = if x < 4 {
                    [255u8, 0, 0, 255]
                } else if x == w - 1 {
                    [0u8, 0, 255, 180]
                } else {
                    [40u8, 180, 40, 220]
                };
                let i = (y * w + x) * 4;
                npot[i..i + 4].copy_from_slice(&px);
            }
        }
        let blocks = compress_level_clamped(&npot, w as u32, h as u32, BlockFormat::Etc2Rgba8);
        assert_eq!(blocks.len(), w.div_ceil(4) * h.div_ceil(4) * 16);

        // Inspect the rightmost partial 4x4 block (bx=4, by=0 -> x=16..20, y=0..4).
        let bw = w.div_ceil(4);
        let right_block = &blocks[4 * 16..5 * 16];
        let right_rgb: &[u8; 8] = right_block[8..16].try_into().unwrap();
        let right_alpha: &[u8; 8] = right_block[0..8].try_into().unwrap();
        let decoded_rgb = decode_etc2_block_rgb(right_rgb);
        for y in 0..4 {
            for x in 0..4 {
                let i = y * 4 + x;
                assert!(
                    decoded_rgb[i][0] <= 4 && decoded_rgb[i][1] <= 4 && decoded_rgb[i][2] >= 250,
                    "clamped rightmost partial ETC2 block must stay pure blue (no red wrap bleed), got {:?}",
                    decoded_rgb[i]
                );
                let a = eac_texel(right_alpha, x, y, false);
                assert!(
                    (a as i32 - 180).abs() <= 4,
                    "clamped rightmost partial ETC2 alpha must stay ~180, got {a}"
                );
            }
        }
        // Bottom-right corner block (bx=4, by=3 -> x=16, y=12) must also stay pure blue.
        let corner_idx = 3 * bw + 4;
        let corner_block = &blocks[corner_idx * 16..(corner_idx + 1) * 16];
        let corner_rgb = decode_etc2_block_rgb(corner_block[8..16].try_into().unwrap());
        assert!(
            corner_rgb[0][0] <= 4 && corner_rgb[0][2] >= 250,
            "clamped bottom-right corner block must stay pure blue, got {:?}",
            corner_rgb[0]
        );
        // Full NPOT decode via texture2ddecoder must keep the rightmost column pure blue.
        let mut bgra = vec![0u32; w * h];
        texture2ddecoder::decode_etc2_rgba8(&blocks, w, h, &mut bgra).unwrap();
        for y in 0..h {
            let [b, g, r, a] = bgra[y * w + (w - 1)].to_le_bytes();
            assert!(
                r <= 4 && g <= 4 && b >= 250 && (a as i32 - 180).abs() <= 4,
                "decoded NPOT right edge at y={y} must stay pure blue without red wrap bleed: [{r},{g},{b},{a}]"
            );
        }
    }
}
