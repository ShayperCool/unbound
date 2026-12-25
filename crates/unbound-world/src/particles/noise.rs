// Analytical Perlin / Curl Noise Derivatives (unrolled 1D, 2D, 3D)

use super::curves::{curve_is_random, eval_module_curve, evaluate_curve};
use super::math::{clamp01, vec3_add, vec3_scale, vec3_scale_scalar};
use super::types::{
    CFG_HAS_3D_ROTATIONS, CFG_NOISE_DAMPING, CFG_NOISE_REMAP_ENABLED, CFG_NOISE_SEPARATE_AXES,
    CFG_NOISE_SUM_ENABLED, CURVE_NOISE_POS_AMOUNT, CURVE_NOISE_REMAP_X, CURVE_NOISE_REMAP_Y,
    CURVE_NOISE_REMAP_Z, CURVE_NOISE_ROT_AMOUNT, CURVE_NOISE_STRENGTH_X, CURVE_NOISE_STRENGTH_Y,
    CURVE_NOISE_STRENGTH_Z, NOISE_POSITION_SALT, NOISE_QUALITY_HIGH, NOISE_QUALITY_LOW,
    NOISE_ROT_FACTOR, NOISE_ROTATION_SALT, NOISE_STRENGTH_SALT, NativeCurve, NativeKeyframe,
    NativeParticle, NativeStepConfig, SQRT2_F32_AS_F64, UnityRng,
};

const NOISE_PERM: [u8; 256] = [
    151, 160, 137, 91, 90, 15, 131, 13, 201, 95, 96, 53, 194, 233, 7, 225, 140, 36, 103, 30, 69,
    142, 8, 99, 37, 240, 21, 10, 23, 190, 6, 148, 247, 120, 234, 75, 0, 26, 197, 62, 94, 252, 219,
    203, 117, 35, 11, 32, 57, 177, 33, 88, 237, 149, 56, 87, 174, 20, 125, 136, 171, 168, 68, 175,
    74, 165, 71, 134, 139, 48, 27, 166, 77, 146, 158, 231, 83, 111, 229, 122, 60, 211, 133, 230,
    220, 105, 92, 41, 55, 46, 245, 40, 244, 102, 143, 54, 65, 25, 63, 161, 1, 216, 80, 73, 209, 76,
    132, 187, 208, 89, 18, 169, 200, 196, 135, 130, 116, 188, 159, 86, 164, 100, 109, 198, 173,
    186, 3, 64, 52, 217, 226, 250, 124, 123, 5, 202, 38, 147, 118, 126, 255, 82, 85, 212, 207, 206,
    59, 227, 47, 16, 58, 17, 182, 189, 28, 42, 223, 183, 170, 213, 119, 248, 152, 2, 44, 154, 163,
    70, 221, 153, 101, 155, 167, 43, 172, 9, 129, 22, 39, 253, 19, 98, 108, 110, 79, 113, 224, 232,
    178, 185, 112, 104, 218, 246, 97, 228, 251, 34, 242, 193, 238, 210, 144, 12, 191, 179, 162,
    241, 81, 51, 145, 235, 249, 14, 239, 107, 49, 192, 214, 31, 181, 199, 106, 157, 184, 84, 204,
    176, 115, 121, 50, 45, 127, 4, 150, 254, 138, 236, 205, 93, 222, 114, 67, 29, 24, 72, 243, 141,
    128, 195, 78, 66, 215, 61, 156, 180,
];

// Matches `s_NoiseGradients2` in `ParticleSystem.Noise.cs` (f32 constants promoted to f64).
pub(super) const NOISE_GRAD2: [[f64; 2]; 8] = [
    [1.0, 0.0],
    [-1.0, 0.0],
    [0.0, 1.0],
    [0.0, -1.0],
    [0.7071067690849304_f32 as f64, 0.7071067690849304_f32 as f64],
    [
        -0.7071067690849304_f32 as f64,
        0.7071067690849304_f32 as f64,
    ],
    [
        0.7071067690849304_f32 as f64,
        -0.7071067690849304_f32 as f64,
    ],
    [
        -0.7071067690849304_f32 as f64,
        -0.7071067690849304_f32 as f64,
    ],
];

// Matches `s_NoiseGradients3` in `ParticleSystem.Noise.cs`.
pub(super) const NOISE_GRAD3: [[f64; 3]; 16] = [
    [1.0, 1.0, 0.0],
    [-1.0, 1.0, 0.0],
    [1.0, -1.0, 0.0],
    [-1.0, -1.0, 0.0],
    [1.0, 0.0, 1.0],
    [-1.0, 0.0, 1.0],
    [1.0, 0.0, -1.0],
    [-1.0, 0.0, -1.0],
    [0.0, 1.0, 1.0],
    [0.0, -1.0, 1.0],
    [0.0, 1.0, -1.0],
    [0.0, -1.0, -1.0],
    [1.0, 1.0, 0.0],
    [-1.0, 1.0, 0.0],
    [0.0, -1.0, 1.0],
    [0.0, -1.0, -1.0],
];

// In 3D the two Z corners of each column differ by one permutation index.
// Fold the final hash into the gradient table so both loads are independent
// of a second lookup. Repeat index zero to handle a column spanning 255..0.
static NOISE_Z_GRADIENTS: [[f64; 3]; 257] = {
    let mut gradients = [[0.0; 3]; 257];
    let mut i = 0;
    while i < gradients.len() {
        gradients[i] = NOISE_GRAD3[(NOISE_PERM[i & 255] & 15) as usize];
        i += 1;
    }
    gradients
};

#[inline(always)]
pub(super) fn noise_z_pair(hash: i32, z: i32) -> ([f64; 3], [f64; 3]) {
    let i = (hash.wrapping_add(z) & 255) as usize;
    (NOISE_Z_GRADIENTS[i], NOISE_Z_GRADIENTS[i + 1])
}

#[inline(always)]
pub(super) fn noise_hash(x: i32) -> i32 {
    NOISE_PERM[(x & 255) as usize] as i32
}

/// 1D analytical Perlin derivative (Quality = Low). Matches `ParticleSystem.Noise.cs` bit-for-bit.
#[inline(always)]
pub fn perlin_derivative_1d(qx: f32, frequency: f32) -> f32 {
    let coordinate = qx * frequency;
    let cell = coordinate.floor() as i32;
    let x = coordinate - (cell as f32);
    let g0 = if (noise_hash(cell) & 1) == 0 {
        1.0_f32
    } else {
        -1.0_f32
    };
    let g1 = if (noise_hash(cell.wrapping_add(1)) & 1) == 0 {
        1.0_f32
    } else {
        -1.0_f32
    };
    let df = ((x - 2.0) * x + 1.0) * ((30.0 * x) * x);
    let f = ((6.0 * x - 15.0) * x + 10.0) * ((x * x) * x);
    let delta = (x - 1.0) * g1 - x * g0;
    let d = (df * delta + g0) + (g1 - g0) * f;
    (frequency + frequency) * d
}

/// 2D analytical Perlin derivative `(dx, dy)` (Quality = Medium).
/// Unrolled bilinear interpolation of 4 corner gradient dot products in `f64`.
#[inline(always)]
pub fn perlin_derivative_2d_xy(qx: f32, qy: f32, frequency: f32) -> (f32, f32) {
    let sx = qx * frequency;
    let sy = qy * frequency;
    let lx = sx.floor() as i32;
    let ly = sy.floor() as i32;
    let tx = (sx as f64) - (lx as f64);
    let ty = (sy as f64) - (ly as f64);

    let fx = tx * tx * tx * (tx * (tx * 6.0 - 15.0) + 10.0);
    let fy = ty * ty * ty * (ty * (ty * 6.0 - 15.0) + 10.0);
    let dfx = 30.0 * tx * tx * (tx * (tx - 2.0) + 1.0);
    let dfy = 30.0 * ty * ty * (ty * (ty - 2.0) + 1.0);

    let px0 = noise_hash(lx);
    let px1 = noise_hash(lx.wrapping_add(1));
    let ly1 = ly.wrapping_add(1);

    let g00 = NOISE_GRAD2[(noise_hash(px0.wrapping_add(ly)) & 7) as usize];
    let g10 = NOISE_GRAD2[(noise_hash(px1.wrapping_add(ly)) & 7) as usize];
    let g01 = NOISE_GRAD2[(noise_hash(px0.wrapping_add(ly1)) & 7) as usize];
    let g11 = NOISE_GRAD2[(noise_hash(px1.wrapping_add(ly1)) & 7) as usize];

    let tx1 = tx - 1.0;
    let ty1 = ty - 1.0;

    let d00 = g00[0] * tx + g00[1] * ty;
    let d10 = g10[0] * tx1 + g10[1] * ty;
    let d01 = g01[0] * tx + g01[1] * ty1;
    let d11 = g11[0] * tx1 + g11[1] * ty1;

    let wx0 = 1.0 - fx;
    let wy0 = 1.0 - fy;

    let gx_y0 = g00[0] * wx0 + g10[0] * fx;
    let gx_y1 = g01[0] * wx0 + g11[0] * fx;
    let gy_y0 = g00[1] * wx0 + g10[1] * fx;
    let gy_y1 = g01[1] * wx0 + g11[1] * fx;

    let rx = (gx_y0 * wy0 + gx_y1 * fy) + dfx * ((d10 - d00) * wy0 + (d11 - d01) * fy);
    let ry = (gy_y0 * wy0 + gy_y1 * fy) + dfy * ((d01 - d00) * wx0 + (d11 - d10) * fx);

    let scale = (frequency as f64) * SQRT2_F32_AS_F64;
    ((rx * scale) as f32, (ry * scale) as f32)
}

/// 3D analytical Perlin derivative `(dx, dy)` (Quality = High).
/// Curl noise only reads `.x` and `.y` of each of the 3 scalar potentials (`c.x - b.y, a.x - c.y, b.x - a.y`),
/// so computing only `(dx, dy)` saves 1/3 of the derivative work with zero precision loss.
#[inline(always)]
pub fn perlin_derivative_3d_xy(qx: f32, qy: f32, qz: f32, frequency: f32) -> (f32, f32) {
    let sx = qx * frequency;
    let sy = qy * frequency;
    let sz = qz * frequency;
    let lx = sx.floor() as i32;
    let ly = sy.floor() as i32;
    let lz = sz.floor() as i32;
    let tx = (sx as f64) - (lx as f64);
    let ty = (sy as f64) - (ly as f64);
    let tz = (sz as f64) - (lz as f64);

    let fx = tx * tx * tx * (tx * (tx * 6.0 - 15.0) + 10.0);
    let fy = ty * ty * ty * (ty * (ty * 6.0 - 15.0) + 10.0);
    let fz = tz * tz * tz * (tz * (tz * 6.0 - 15.0) + 10.0);
    let dfx = 30.0 * tx * tx * (tx * (tx - 2.0) + 1.0);
    let dfy = 30.0 * ty * ty * (ty * (ty - 2.0) + 1.0);

    let px0 = noise_hash(lx);
    let px1 = noise_hash(lx.wrapping_add(1));
    let ly1 = ly.wrapping_add(1);

    let py00 = noise_hash(px0.wrapping_add(ly));
    let py10 = noise_hash(px1.wrapping_add(ly));
    let py01 = noise_hash(px0.wrapping_add(ly1));
    let py11 = noise_hash(px1.wrapping_add(ly1));

    let (g000, g001) = noise_z_pair(py00, lz);
    let (g100, g101) = noise_z_pair(py10, lz);
    let (g010, g011) = noise_z_pair(py01, lz);
    let (g110, g111) = noise_z_pair(py11, lz);

    let tx1 = tx - 1.0;
    let ty1 = ty - 1.0;
    let tz1 = tz - 1.0;

    let d000 = g000[0] * tx + g000[1] * ty + g000[2] * tz;
    let d100 = g100[0] * tx1 + g100[1] * ty + g100[2] * tz;
    let d010 = g010[0] * tx + g010[1] * ty1 + g010[2] * tz;
    let d110 = g110[0] * tx1 + g110[1] * ty1 + g110[2] * tz;
    let d001 = g001[0] * tx + g001[1] * ty + g001[2] * tz1;
    let d101 = g101[0] * tx1 + g101[1] * ty + g101[2] * tz1;
    let d011 = g011[0] * tx + g011[1] * ty1 + g011[2] * tz1;
    let d111 = g111[0] * tx1 + g111[1] * ty1 + g111[2] * tz1;

    let wz0 = 1.0 - fz;
    let wx0 = 1.0 - fx;
    let wy0 = 1.0 - fy;

    // Interpolate along Z first.
    let d00 = d000 * wz0 + d001 * fz;
    let d10 = d100 * wz0 + d101 * fz;
    let d01 = d010 * wz0 + d011 * fz;
    let d11 = d110 * wz0 + d111 * fz;

    let gx00 = g000[0] * wz0 + g001[0] * fz;
    let gx10 = g100[0] * wz0 + g101[0] * fz;
    let gx01 = g010[0] * wz0 + g011[0] * fz;
    let gx11 = g110[0] * wz0 + g111[0] * fz;

    let gy00 = g000[1] * wz0 + g001[1] * fz;
    let gy10 = g100[1] * wz0 + g101[1] * fz;
    let gy01 = g010[1] * wz0 + g011[1] * fz;
    let gy11 = g110[1] * wz0 + g111[1] * fz;

    // Bilinear in X, Y.
    let gx_y0 = gx00 * wx0 + gx10 * fx;
    let gx_y1 = gx01 * wx0 + gx11 * fx;
    let gy_y0 = gy00 * wx0 + gy10 * fx;
    let gy_y1 = gy01 * wx0 + gy11 * fx;

    let rx = (gx_y0 * wy0 + gx_y1 * fy) + dfx * ((d10 - d00) * wy0 + (d11 - d01) * fy);
    let ry = (gy_y0 * wy0 + gy_y1 * fy) + dfy * ((d01 - d00) * wx0 + (d11 - d10) * fx);

    let scale = frequency as f64;
    ((rx * scale) as f32, (ry * scale) as f32)
}

#[inline]
fn noise_derivative_1d(
    qx: f32,
    mut frequency: f32,
    octave_count: i32,
    octave_scale: f32,
    octave_multiplier: f32,
) -> f32 {
    if octave_count == 1 {
        return perlin_derivative_1d(qx, frequency);
    }
    let mut sum = 0.0_f32;
    let mut amp = 1.0_f32;
    let mut norm = 0.0_f32;
    for _ in 0..octave_count {
        sum += perlin_derivative_1d(qx, frequency) * amp;
        norm += amp;
        frequency *= octave_scale;
        amp *= octave_multiplier;
    }
    sum / norm
}

#[inline]
fn noise_derivative_2d_xy(
    qx: f32,
    qy: f32,
    mut frequency: f32,
    octave_count: i32,
    octave_scale: f32,
    octave_multiplier: f32,
) -> (f32, f32) {
    if octave_count == 1 {
        return perlin_derivative_2d_xy(qx, qy, frequency);
    }
    let mut sum_x = 0.0_f32;
    let mut sum_y = 0.0_f32;
    let mut amp = 1.0_f32;
    let mut norm = 0.0_f32;
    for _ in 0..octave_count {
        let (dx, dy) = perlin_derivative_2d_xy(qx, qy, frequency);
        sum_x += dx * amp;
        sum_y += dy * amp;
        norm += amp;
        frequency *= octave_scale;
        amp *= octave_multiplier;
    }
    (sum_x / norm, sum_y / norm)
}

#[inline]
fn noise_derivative_3d_xy(
    qx: f32,
    qy: f32,
    qz: f32,
    mut frequency: f32,
    octave_count: i32,
    octave_scale: f32,
    octave_multiplier: f32,
) -> (f32, f32) {
    if octave_count == 1 {
        return perlin_derivative_3d_xy(qx, qy, qz, frequency);
    }
    let mut sum_x = 0.0_f32;
    let mut sum_y = 0.0_f32;
    let mut amp = 1.0_f32;
    let mut norm = 0.0_f32;
    for _ in 0..octave_count {
        let (dx, dy) = perlin_derivative_3d_xy(qx, qy, qz, frequency);
        sum_x += dx * amp;
        sum_y += dy * amp;
        norm += amp;
        frequency *= octave_scale;
        amp *= octave_multiplier;
    }
    (sum_x / norm, sum_y / norm)
}

/// Evaluates the raw 3D curl / 1D derivative noise field for offset-shifted position `q`.
#[inline]
pub fn evaluate_noise_field(
    q: [f32; 3],
    scroll: f32,
    frequency: f32,
    quality: i32,
    octave_count: i32,
    octave_scale: f32,
    octave_multiplier: f32,
) -> [f32; 3] {
    let u = q[0] + 100.0_f32;
    if quality == NOISE_QUALITY_LOW {
        [
            noise_derivative_1d(
                q[1] + scroll,
                frequency,
                octave_count,
                octave_scale,
                octave_multiplier,
            ),
            noise_derivative_1d(
                q[2] + scroll,
                frequency,
                octave_count,
                octave_scale,
                octave_multiplier,
            ),
            noise_derivative_1d(
                u + scroll,
                frequency,
                octave_count,
                octave_scale,
                octave_multiplier,
            ),
        ]
    } else if quality == NOISE_QUALITY_HIGH {
        let a = noise_derivative_3d_xy(
            q[2],
            q[1],
            q[0] + scroll,
            frequency,
            octave_count,
            octave_scale,
            octave_multiplier,
        );
        let b = noise_derivative_3d_xy(
            u,
            q[2],
            q[1] + scroll,
            frequency,
            octave_count,
            octave_scale,
            octave_multiplier,
        );
        let c = noise_derivative_3d_xy(
            q[1],
            u,
            q[2] + scroll,
            frequency,
            octave_count,
            octave_scale,
            octave_multiplier,
        );
        [c.0 - b.1, a.0 - c.1, b.0 - a.1]
    } else {
        let a = noise_derivative_2d_xy(
            q[2],
            q[1] + scroll,
            frequency,
            octave_count,
            octave_scale,
            octave_multiplier,
        );
        let b = noise_derivative_2d_xy(
            u,
            q[2] + scroll,
            frequency,
            octave_count,
            octave_scale,
            octave_multiplier,
        );
        let c = noise_derivative_2d_xy(
            q[1],
            u + scroll,
            frequency,
            octave_count,
            octave_scale,
            octave_multiplier,
        );
        [c.0 - b.1, a.0 - c.1, b.0 - a.1]
    }
}

#[inline]
pub(super) fn noise_velocity(
    p: &mut NativeParticle,
    age: f32,
    cfg: &NativeStepConfig,
    curves: &[NativeCurve],
    keys: &[NativeKeyframe],
) -> [f32; 3] {
    let f = cfg.flags;
    let frequency = cfg.noise_frequency;
    let q = vec3_add(p.position, cfg.noise_offset);
    let mut field = evaluate_noise_field(
        q,
        cfg.noise_scroll,
        frequency,
        cfg.noise_quality,
        cfg.noise_octave_count,
        cfg.noise_octave_scale,
        cfg.noise_octave_multiplier,
    );
    if (f & CFG_NOISE_REMAP_ENABLED) != 0 {
        let denom4f = 4.0_f32 * frequency;
        let sep = (f & CFG_NOISE_SEPARATE_AXES) != 0;
        let rx = &curves[CURVE_NOISE_REMAP_X];
        let ry = if sep {
            &curves[CURVE_NOISE_REMAP_Y]
        } else {
            rx
        };
        let rz = if sep {
            &curves[CURVE_NOISE_REMAP_Z]
        } else {
            rx
        };
        let scale2f = 2.0_f32 * frequency;
        field[0] =
            scale2f * evaluate_curve(rx, keys, clamp01(field[0] / denom4f + 0.5_f32), 1.0_f32);
        field[1] =
            scale2f * evaluate_curve(ry, keys, clamp01(field[1] / denom4f + 0.5_f32), 1.0_f32);
        field[2] =
            scale2f * evaluate_curve(rz, keys, clamp01(field[2] / denom4f + 0.5_f32), 1.0_f32);
    }
    let sep = (f & CFG_NOISE_SEPARATE_AXES) != 0;
    let c_sx = &curves[CURVE_NOISE_STRENGTH_X];
    let strength = if sep {
        let c_sy = &curves[CURVE_NOISE_STRENGTH_Y];
        let c_sz = &curves[CURVE_NOISE_STRENGTH_Z];
        if curve_is_random(c_sx) || curve_is_random(c_sy) || curve_is_random(c_sz) {
            let mut rng = UnityRng::from_seed(p.random_seed.wrapping_add(NOISE_STRENGTH_SALT));
            [
                evaluate_curve(c_sx, keys, age, rng.next_value()),
                evaluate_curve(c_sy, keys, age, rng.next_value()),
                evaluate_curve(c_sz, keys, age, rng.next_value()),
            ]
        } else {
            [
                evaluate_curve(c_sx, keys, age, 0.0),
                evaluate_curve(c_sy, keys, age, 0.0),
                evaluate_curve(c_sz, keys, age, 0.0),
            ]
        }
    } else {
        let sx = eval_module_curve(c_sx, keys, age, p.random_seed, NOISE_STRENGTH_SALT);
        [sx, sx, sx]
    };
    field = vec3_scale(field, strength);
    if (f & CFG_NOISE_DAMPING) != 0 {
        field = [
            field[0] / frequency,
            field[1] / frequency,
            field[2] / frequency,
        ];
    }
    p.noise_impulse = field;
    if (f & CFG_NOISE_SUM_ENABLED) != 0 {
        p.noise_sum = vec3_add(p.noise_sum, vec3_scale_scalar(field, cfg.dt));
    }
    let rot_amount = eval_module_curve(
        &curves[CURVE_NOISE_ROT_AMOUNT],
        keys,
        age,
        p.random_seed,
        NOISE_ROTATION_SALT,
    );
    if rot_amount != 0.0 {
        let rot_scale = rot_amount * cfg.dt * NOISE_ROT_FACTOR;
        if (f & CFG_HAS_3D_ROTATIONS) != 0 {
            p.rotation[0] += field[0] * rot_scale;
            p.rotation[1] += field[1] * rot_scale;
            p.rotation[2] += field[2] * rot_scale;
        } else {
            p.rotation[2] += field[2] * rot_scale;
        }
    }
    let pos_amount = eval_module_curve(
        &curves[CURVE_NOISE_POS_AMOUNT],
        keys,
        age,
        p.random_seed,
        NOISE_POSITION_SALT,
    );
    vec3_scale_scalar(field, pos_amount)
}
