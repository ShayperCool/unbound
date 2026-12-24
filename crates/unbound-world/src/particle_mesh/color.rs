//! Color conversion and Unity-parity gradient evaluation.

use super::types::*;
use crate::particles::clamp01;
use std::sync::OnceLock;

// ---------------------------------------------------------------------------
// Color & Gradient evaluation (exact mirror of Gradient.cs & ParticleColors.cs)
// ---------------------------------------------------------------------------

#[inline(always)]
fn color_to_byte(v: f32) -> u8 {
    (clamp01(v) * 255.0_f32 + 0.5_f32) as u8
}

#[inline(always)]
pub(super) fn color_to_bytes(c: [f32; 4]) -> [u8; 4] {
    [
        color_to_byte(c[0]),
        color_to_byte(c[1]),
        color_to_byte(c[2]),
        color_to_byte(c[3]),
    ]
}

#[inline(always)]
pub(super) fn color32_from_color_round_even(c: [f32; 4]) -> [u8; 4] {
    [
        (clamp01(c[0]) * 255.0_f32).round_ties_even() as u8,
        (clamp01(c[1]) * 255.0_f32).round_ties_even() as u8,
        (clamp01(c[2]) * 255.0_f32).round_ties_even() as u8,
        (clamp01(c[3]) * 255.0_f32).round_ties_even() as u8,
    ]
}

#[inline(always)]
pub(super) fn modulate_color32(c: [u8; 4], factor: [u8; 4]) -> [u8; 4] {
    [
        (((c[0] as u32) * (factor[0] as u32 + 1)) >> 8) as u8,
        (((c[1] as u32) * (factor[1] as u32 + 1)) >> 8) as u8,
        (((c[2] as u32) * (factor[2] as u32 + 1)) >> 8) as u8,
        (((c[3] as u32) * (factor[3] as u32 + 1)) >> 8) as u8,
    ]
}

#[inline(always)]
pub(super) fn trail_tint(particle: [u8; 4], gradient: [u8; 4]) -> [u8; 4] {
    [
        (((particle[0] as u32 + 1) * (gradient[0] as u32)) >> 8) as u8,
        (((particle[1] as u32 + 1) * (gradient[1] as u32)) >> 8) as u8,
        (((particle[2] as u32 + 1) * (gradient[2] as u32)) >> 8) as u8,
        (((particle[3] as u32 + 1) * (gradient[3] as u32)) >> 8) as u8,
    ]
}

#[inline(always)]
fn lerp_color32_bytes(min: [u8; 4], max: [u8; 4], t: f32) -> [u8; 4] {
    let s = (clamp01(t) * 255.0_f32) as i32;
    let inv = 256 - s;
    [
        (((min[0] as i32) * inv + (max[0] as i32) * s + 128) >> 8) as u8,
        (((min[1] as i32) * inv + (max[1] as i32) * s + 128) >> 8) as u8,
        (((min[2] as i32) * inv + (max[2] as i32) * s + 128) >> 8) as u8,
        (((min[3] as i32) * inv + (max[3] as i32) * s + 128) >> 8) as u8,
    ]
}

#[inline(always)]
pub(super) fn linear_particle_color(c: [u8; 4]) -> [u8; 4] {
    [
        LINEAR_PARTICLE_COLORS[c[0] as usize],
        LINEAR_PARTICLE_COLORS[c[1] as usize],
        LINEAR_PARTICLE_COLORS[c[2] as usize],
        c[3],
    ]
}

#[inline(always)]
pub(super) fn gamma_to_linear_space(value: f32) -> f32 {
    if value <= 0.04045_f32 {
        value / 12.92_f32
    } else if value < 1.0_f32 {
        ((value + 0.055_f32) / 1.055_f32).powf(2.4_f32)
    } else if value == 1.0_f32 {
        1.0_f32
    } else {
        value.powf(2.2_f32)
    }
}

/// Bit-exact 256-entry LUT for `gamma_to_linear_space(b as f32 / 255.0_f32)`, avoiding three
/// `powf` calls per trail vertex in linear color space.
#[inline(always)]
pub(super) fn gamma_u8_to_linear(b: u8) -> f32 {
    static LUT: OnceLock<[f32; 256]> = OnceLock::new();
    let table =
        LUT.get_or_init(|| std::array::from_fn(|i| gamma_to_linear_space(i as f32 / 255.0_f32)));
    table[b as usize]
}

#[inline(always)]
fn grad_srgb_to_linear(c: f32) -> f32 {
    let c = c.max(0.0_f32);
    if c < 0.04045_f32 {
        c * 0.0773993805_f32
    } else if c < 1.0_f32 {
        ((c + 0.055_f32) * 0.947867334_f32).powf(2.4_f32)
    } else {
        c.powf(2.2_f32)
    }
}

#[inline(always)]
fn grad_linear_to_srgb(x: f32) -> f32 {
    let x = x.max(0.0_f32);
    if x > 1.0_f32 {
        return x.powf(0.454545468_f32);
    }
    let srgb = if x <= 0.0031308_f32 {
        x * 12.92_f32
    } else {
        1.055_f32 * x.powf(0.416666687_f32) - 0.055_f32
    };
    (srgb * 255.0_f32 + 0.5_f32).floor() / 255.0_f32
}

#[inline]
fn cube_root_lms(c: [f32; 4], linear: bool) -> [f32; 3] {
    let r = if linear {
        c[0]
    } else {
        grad_srgb_to_linear(c[0])
    };
    let g = if linear {
        c[1]
    } else {
        grad_srgb_to_linear(c[1])
    };
    let b = if linear {
        c[2]
    } else {
        grad_srgb_to_linear(c[2])
    };
    let l = g * 0.536332548_f32 + b * 0.0514459945_f32 + r * 0.412221462_f32;
    let m = g * 0.680699527_f32 + b * 0.10739696_f32 + r * 0.211903498_f32;
    let s = g * 0.28171885_f32 + b * 0.629978716_f32 + r * 0.0883024633_f32;
    [l.cbrt(), m.cbrt(), s.cbrt()]
}

fn perceptual_lerp(a: [f32; 4], b: [f32; 4], t: f32, linear_keys: bool) -> [f32; 4] {
    let la = cube_root_lms(a, linear_keys);
    let lb = cube_root_lms(b, linear_keys);
    let l = la[0] + (lb[0] - la[0]) * t;
    let m = la[1] + (lb[1] - la[1]) * t;
    let s = la[2] + (lb[2] - la[2]) * t;
    let l3 = l * l * l;
    let m3 = m * m * m;
    let s3 = s * s * s;
    let r = s3 * 0.230969936_f32 + m3 * -3.3077116_f32 + l3 * 4.0767417_f32;
    let g = s3 * -0.341319382_f32 + m3 * 2.60975742_f32 + l3 * -1.26843798_f32;
    let bl = s3 * 1.70761466_f32 + m3 * -0.703418612_f32 + l3 * -0.00419608643_f32;
    if linear_keys {
        [r, g, bl, 1.0]
    } else {
        [
            grad_linear_to_srgb(r),
            grad_linear_to_srgb(g),
            grad_linear_to_srgb(bl),
            1.0,
        ]
    }
}

#[inline(always)]
fn key_step(time: f32) -> f32 {
    ((clamp01(time) * KEY_STEPS + 0.5_f32) as i32) as f32
}

#[inline(always)]
pub(super) fn grad_step(time: f32, first: f32, last: f32) -> f32 {
    let v = time * KEY_STEPS;
    if v.is_nan() {
        return f32::NAN;
    }
    let v = if v < first { first } else { v };
    if v > last { last } else { v }
}

#[inline(always)]
fn grad_fraction(step: f32, from: f32, to: f32) -> f32 {
    let a = key_step(from);
    let b = key_step(to);
    ((step - a) / (b - a).max(MIN_KEY_SPAN)).min(1.0_f32)
}

pub(super) fn eval_single_gradient(
    grad_mode: u8,
    linear_keys: bool,
    color_keys: &[NativeGradientColorKey],
    alpha_keys: &[NativeGradientAlphaKey],
    time: f32,
) -> [f32; 4] {
    let mut rgb = if color_keys.is_empty() {
        [1.0_f32, 1.0, 1.0, 1.0]
    } else {
        let last = color_keys.len() - 1;
        let (k0, k1, t) = if time <= color_keys[0].time || time >= color_keys[last].time {
            let k = if time <= color_keys[0].time {
                color_keys[0]
            } else {
                color_keys[last]
            };
            (k, k, 0.0_f32)
        } else if last == 1 {
            let k0 = color_keys[0];
            let k1 = color_keys[1];
            if grad_mode == GRAD_INTERP_FIXED {
                (k1, k1, -1.0_f32)
            } else if !time.is_nan()
                && grad_mode != GRAD_INTERP_PERCEPTUAL
                && k0.color[0] == k1.color[0]
                && k0.color[1] == k1.color[1]
                && k0.color[2] == k1.color[2]
                && k0.color[0].is_finite()
                && k0.color[1].is_finite()
                && k0.color[2].is_finite()
            {
                // Alpha-only fade gradients share constant finite RGB across both endpoints.
                (k0, k0, -1.0_f32)
            } else {
                let s0 = key_step(k0.time);
                let s1 = key_step(k1.time);
                let step = grad_step(time, s0, s1);
                let frac = ((step - s0) / (s1 - s0).max(MIN_KEY_SPAN)).min(1.0_f32);
                (k0, k1, frac)
            }
        } else {
            let s0 = key_step(color_keys[0].time);
            let s_last = key_step(color_keys[last].time);
            let step = grad_step(time, s0, s_last);
            let mut i = 1usize;
            while i < last && key_step(color_keys[i].time) < step {
                i += 1;
            }
            let k0 = color_keys[i - 1];
            let k1 = color_keys[i];
            if grad_mode == GRAD_INTERP_FIXED {
                (k1, k1, -1.0_f32)
            } else {
                (k0, k1, grad_fraction(step, k0.time, k1.time))
            }
        };
        if t < 0.0 {
            k1.color
        } else if grad_mode == GRAD_INTERP_PERCEPTUAL {
            perceptual_lerp(k0.color, k1.color, t, linear_keys)
        } else {
            [
                k0.color[0] + (k1.color[0] - k0.color[0]) * t,
                k0.color[1] + (k1.color[1] - k0.color[1]) * t,
                k0.color[2] + (k1.color[2] - k0.color[2]) * t,
                k0.color[3] + (k1.color[3] - k0.color[3]) * t,
            ]
        }
    };

    let alpha = if alpha_keys.is_empty() {
        1.0_f32
    } else if time <= alpha_keys[0].time {
        alpha_keys[0].alpha
    } else {
        let last = alpha_keys.len() - 1;
        if time >= alpha_keys[last].time {
            alpha_keys[last].alpha
        } else if last == 1 {
            let k0 = alpha_keys[0];
            let k1 = alpha_keys[1];
            if grad_mode == GRAD_INTERP_FIXED {
                k1.alpha
            } else if !time.is_nan() && k0.alpha == k1.alpha && k0.alpha.is_finite() {
                k0.alpha
            } else {
                let s0 = key_step(k0.time);
                let s1 = key_step(k1.time);
                let step = grad_step(time, s0, s1);
                let frac = ((step - s0) / (s1 - s0).max(MIN_KEY_SPAN)).min(1.0_f32);
                k0.alpha + (k1.alpha - k0.alpha) * frac
            }
        } else {
            let s0 = key_step(alpha_keys[0].time);
            let s_last = key_step(alpha_keys[last].time);
            let step = grad_step(time, s0, s_last);
            let mut i = 1usize;
            while i < last && key_step(alpha_keys[i].time) < step {
                i += 1;
            }
            let k0 = alpha_keys[i - 1];
            let k1 = alpha_keys[i];
            if grad_mode == GRAD_INTERP_FIXED {
                k1.alpha
            } else {
                k0.alpha + (k1.alpha - k0.alpha) * grad_fraction(step, k0.time, k1.time)
            }
        }
    };

    rgb[3] = alpha;
    rgb
}

#[inline]
fn slice_or_empty<T>(slice: &[T], offset: u32, count: u32) -> &[T] {
    if count == 0 {
        return &[];
    }
    let start = offset as usize;
    let end = start.saturating_add(count as usize);
    if end <= slice.len() {
        &slice[start..end]
    } else {
        &[]
    }
}

pub(super) fn eval_minmax_gradient_float(
    g: &NativeGradient,
    color_keys: &[NativeGradientColorKey],
    alpha_keys: &[NativeGradientAlphaKey],
    time: f32,
    lerp_factor: f32,
) -> [f32; 4] {
    match g.mode {
        GRADIENT_MODE_GRADIENT => {
            let ck = slice_or_empty(color_keys, g.max_color_offset, g.max_color_count);
            let ak = slice_or_empty(alpha_keys, g.max_alpha_offset, g.max_alpha_count);
            eval_single_gradient(g.max_grad_mode, g.max_linear != 0, ck, ak, time)
        }
        GRADIENT_MODE_TWO_COLORS => {
            let t = clamp01(lerp_factor);
            [
                g.color_min[0] + (g.color_max[0] - g.color_min[0]) * t,
                g.color_min[1] + (g.color_max[1] - g.color_min[1]) * t,
                g.color_min[2] + (g.color_max[2] - g.color_min[2]) * t,
                g.color_min[3] + (g.color_max[3] - g.color_min[3]) * t,
            ]
        }
        GRADIENT_MODE_TWO_GRADIENTS => {
            let c0 = eval_single_gradient(
                g.min_grad_mode,
                g.min_linear != 0,
                slice_or_empty(color_keys, g.min_color_offset, g.min_color_count),
                slice_or_empty(alpha_keys, g.min_alpha_offset, g.min_alpha_count),
                time,
            );
            let c1 = eval_single_gradient(
                g.max_grad_mode,
                g.max_linear != 0,
                slice_or_empty(color_keys, g.max_color_offset, g.max_color_count),
                slice_or_empty(alpha_keys, g.max_alpha_offset, g.max_alpha_count),
                time,
            );
            let t = clamp01(lerp_factor);
            [
                c0[0] + (c1[0] - c0[0]) * t,
                c0[1] + (c1[1] - c0[1]) * t,
                c0[2] + (c1[2] - c0[2]) * t,
                c0[3] + (c1[3] - c0[3]) * t,
            ]
        }
        GRADIENT_MODE_RANDOM_COLOR => {
            let ck = slice_or_empty(color_keys, g.max_color_offset, g.max_color_count);
            let ak = slice_or_empty(alpha_keys, g.max_alpha_offset, g.max_alpha_count);
            eval_single_gradient(g.max_grad_mode, g.max_linear != 0, ck, ak, lerp_factor)
        }
        _ => g.color_max,
    }
}

pub(super) fn eval_minmax_gradient_particle(
    g: &NativeGradient,
    color_keys: &[NativeGradientColorKey],
    alpha_keys: &[NativeGradientAlphaKey],
    time: f32,
    lerp_factor: f32,
) -> [u8; 4] {
    match g.mode {
        GRADIENT_MODE_GRADIENT => {
            let ck = slice_or_empty(color_keys, g.max_color_offset, g.max_color_count);
            let ak = slice_or_empty(alpha_keys, g.max_alpha_offset, g.max_alpha_count);
            color_to_bytes(eval_single_gradient(
                g.max_grad_mode,
                g.max_linear != 0,
                ck,
                ak,
                time,
            ))
        }
        GRADIENT_MODE_TWO_COLORS => {
            let t = clamp01(lerp_factor);
            color_to_bytes([
                g.color_min[0] + (g.color_max[0] - g.color_min[0]) * t,
                g.color_min[1] + (g.color_max[1] - g.color_min[1]) * t,
                g.color_min[2] + (g.color_max[2] - g.color_min[2]) * t,
                g.color_min[3] + (g.color_max[3] - g.color_min[3]) * t,
            ])
        }
        GRADIENT_MODE_TWO_GRADIENTS => {
            let b0 = color_to_bytes(eval_single_gradient(
                g.min_grad_mode,
                g.min_linear != 0,
                slice_or_empty(color_keys, g.min_color_offset, g.min_color_count),
                slice_or_empty(alpha_keys, g.min_alpha_offset, g.min_alpha_count),
                time,
            ));
            let b1 = color_to_bytes(eval_single_gradient(
                g.max_grad_mode,
                g.max_linear != 0,
                slice_or_empty(color_keys, g.max_color_offset, g.max_color_count),
                slice_or_empty(alpha_keys, g.max_alpha_offset, g.max_alpha_count),
                time,
            ));
            lerp_color32_bytes(b0, b1, lerp_factor)
        }
        GRADIENT_MODE_RANDOM_COLOR => {
            let ck = slice_or_empty(color_keys, g.max_color_offset, g.max_color_count);
            let ak = slice_or_empty(alpha_keys, g.max_alpha_offset, g.max_alpha_count);
            color_to_bytes(eval_single_gradient(
                g.max_grad_mode,
                g.max_linear != 0,
                ck,
                ak,
                lerp_factor,
            ))
        }
        _ => color_to_bytes(g.color_max),
    }
}
