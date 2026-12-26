// Exact AnimationCurve & ModuleCurve evaluation

use super::math::{lerp, ping_pong, repeat};
use super::types::{
    CURVE_MODE_CONSTANT, CURVE_MODE_TWO_CONSTANTS, CURVE_MODE_TWO_CURVES, DEFAULT_WEIGHT,
    NativeCurve, NativeKeyframe, WEIGHTED_IN, WEIGHTED_OUT, WRAP_LOOP, WRAP_PING_PONG,
    module_value,
};

#[inline]
fn clamp01_f64(f: f32) -> f64 {
    if f < 0.0 {
        0.0
    } else if f > 1.0 {
        1.0
    } else {
        f as f64
    }
}

fn solve_bezier_x(x1: f64, x2: f64, x: f64) -> f64 {
    if x <= 0.0 {
        return 0.0;
    }
    if x >= 1.0 {
        return 1.0;
    }
    let mut lo = 0.0_f64;
    let mut hi = 1.0_f64;
    let mut u = x;
    for _ in 0..32 {
        let v = 1.0 - u;
        let bx = 3.0 * v * v * u * x1 + 3.0 * v * u * u * x2 + u * u * u;
        let err = bx - x;
        if err.abs() < 1e-9 {
            return u;
        }
        if err > 0.0 {
            hi = u;
        } else {
            lo = u;
        }
        let d = 3.0 * v * v * x1 + 6.0 * v * u * (x2 - x1) + 3.0 * u * u * (1.0 - x2);
        let mut next = if d > 1e-12 {
            u - err / d
        } else {
            0.5 * (lo + hi)
        };
        if next <= lo || next >= hi {
            next = 0.5 * (lo + hi);
        }
        u = next;
    }
    u
}

#[inline]
fn evaluate_segment(k0: &NativeKeyframe, k1: &NativeKeyframe, time: f32) -> f32 {
    let dx = k1.time - k0.time;
    if dx <= 0.0 {
        return k0.value;
    }
    if k0.out_tangent == f32::INFINITY || k1.in_tangent == f32::INFINITY {
        return k0.value;
    }
    if k0.out_tangent == f32::NEG_INFINITY || k1.in_tangent == f32::NEG_INFINITY {
        return k1.value;
    }

    let s = if dx == 1.0 && k0.time == 0.0 {
        time
    } else {
        (time - k0.time) / dx
    };
    let out_weighted = (k0.weighted_mode & WEIGHTED_OUT) != 0;
    let in_weighted = (k1.weighted_mode & WEIGHTED_IN) != 0;
    if !out_weighted && !in_weighted {
        let m0 = if dx == 1.0 {
            k0.out_tangent
        } else {
            k0.out_tangent * dx
        };
        let m1 = if dx == 1.0 {
            k1.in_tangent
        } else {
            k1.in_tangent * dx
        };
        let s2 = s * s;
        let s3 = s2 * s;
        let h00 = 2.0 * s3 - 3.0 * s2 + 1.0;
        let h10 = s3 - 2.0 * s2 + s;
        let h01 = -2.0 * s3 + 3.0 * s2;
        let h11 = s3 - s2;
        return h00 * k0.value + h10 * m0 + h01 * k1.value + h11 * m1;
    }

    let w_out = if out_weighted {
        clamp01_f64(k0.out_weight)
    } else {
        DEFAULT_WEIGHT
    };
    let w_in = if in_weighted {
        clamp01_f64(k1.in_weight)
    } else {
        DEFAULT_WEIGHT
    };
    let x1 = w_out;
    let x2 = 1.0 - w_in;
    let y0 = k0.value as f64;
    let y1 = y0 + w_out * (dx as f64) * (k0.out_tangent as f64);
    let y2 = (k1.value as f64) - w_in * (dx as f64) * (k1.in_tangent as f64);
    let y3 = k1.value as f64;
    let u = solve_bezier_x(x1, x2, s as f64);
    let v = 1.0 - u;
    (v * v * v * y0 + 3.0 * v * v * u * y1 + 3.0 * v * u * u * y2 + u * u * u * y3) as f32
}

#[inline]
pub fn evaluate_animation_curve(
    keys: &[NativeKeyframe],
    pre_wrap: u8,
    post_wrap: u8,
    mut time: f32,
) -> f32 {
    let count = keys.len();
    if count == 0 {
        return 0.0;
    }
    if count == 1 {
        return keys[0].value;
    }
    if time.is_nan() {
        return f32::NAN;
    }

    let first = keys[0].time;
    let last = keys[count - 1].time;
    let duration = last - first;

    if time < first || time > last {
        let before = time < first;
        let mode = if before { pre_wrap } else { post_wrap };
        let no_wrap = time.is_infinite() || !(duration > 0.0);
        match mode {
            WRAP_PING_PONG if no_wrap => return keys[count - 1].value,
            WRAP_LOOP if no_wrap => {
                return if !before && !time.is_infinite() {
                    keys[0].value
                } else {
                    f32::NAN
                };
            }
            WRAP_LOOP => {
                time = first + repeat(time - first, duration);
            }
            WRAP_PING_PONG => {
                time = first + ping_pong(time - first, duration);
            }
            _ => {
                return if time.is_infinite() {
                    f32::NAN
                } else if before {
                    keys[0].value
                } else {
                    keys[count - 1].value
                };
            }
        }
    }

    if time >= last {
        return keys[count - 1].value;
    }
    if count == 2 {
        return evaluate_segment(&keys[0], &keys[1], time);
    }
    let mut lo = 0usize;
    let mut hi = count - 2;
    while lo < hi {
        let mid = (lo + hi + 1) >> 1;
        if keys[mid].time <= time {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    evaluate_segment(&keys[lo], &keys[lo + 1], time)
}

#[inline]
fn curve_slice<'a>(keys: &'a [NativeKeyframe], offset: u32, count: u32) -> &'a [NativeKeyframe] {
    if count == 0 {
        return &[];
    }
    let start = offset as usize;
    let end = start.saturating_add(count as usize);
    if end <= keys.len() {
        &keys[start..end]
    } else {
        &[]
    }
}

#[inline(always)]
pub fn curve_is_random(curve: &NativeCurve) -> bool {
    curve.mode == CURVE_MODE_TWO_CONSTANTS || curve.mode == CURVE_MODE_TWO_CURVES
}

#[inline(always)]
pub(super) fn eval_module_curve(
    curve: &NativeCurve,
    keys: &[NativeKeyframe],
    time: f32,
    seed: u32,
    salt: u32,
) -> f32 {
    match curve.mode {
        CURVE_MODE_CONSTANT => curve.scalar,
        CURVE_MODE_TWO_CONSTANTS => lerp(curve.min_scalar, curve.scalar, module_value(seed, salt)),
        CURVE_MODE_TWO_CURVES => {
            let min_v = evaluate_animation_curve(
                curve_slice(keys, curve.min_offset, curve.min_count),
                curve.min_pre_wrap,
                curve.min_post_wrap,
                time,
            );
            let max_v = evaluate_animation_curve(
                curve_slice(keys, curve.max_offset, curve.max_count),
                curve.max_pre_wrap,
                curve.max_post_wrap,
                time,
            );
            lerp(min_v, max_v, module_value(seed, salt)) * curve.scalar
        }
        _ => {
            let max_v = evaluate_animation_curve(
                curve_slice(keys, curve.max_offset, curve.max_count),
                curve.max_pre_wrap,
                curve.max_post_wrap,
                time,
            );
            max_v * curve.scalar
        }
    }
}

#[inline]
pub fn evaluate_curve(
    curve: &NativeCurve,
    keys: &[NativeKeyframe],
    time: f32,
    lerp_factor: f32,
) -> f32 {
    match curve.mode {
        CURVE_MODE_CONSTANT => curve.scalar,
        CURVE_MODE_TWO_CONSTANTS => lerp(curve.min_scalar, curve.scalar, lerp_factor),
        CURVE_MODE_TWO_CURVES => {
            let min_v = evaluate_animation_curve(
                curve_slice(keys, curve.min_offset, curve.min_count),
                curve.min_pre_wrap,
                curve.min_post_wrap,
                time,
            );
            let max_v = evaluate_animation_curve(
                curve_slice(keys, curve.max_offset, curve.max_count),
                curve.max_pre_wrap,
                curve.max_post_wrap,
                time,
            );
            lerp(min_v, max_v, lerp_factor) * curve.scalar
        }
        _ => {
            let max_v = evaluate_animation_curve(
                curve_slice(keys, curve.max_offset, curve.max_count),
                curve.max_pre_wrap,
                curve.max_post_wrap,
                time,
            );
            max_v * curve.scalar
        }
    }
}
