//! Math and Unity parity helpers for particle mesh geometry.

use super::types::*;
use crate::particles::{
    FLAG_AGE_INITIALIZED, NativeParticle, UnityRng, clamp01, vec3_mag, vec3_sqr_mag,
};

// ---------------------------------------------------------------------------
// Math & Unity parity helpers
// ---------------------------------------------------------------------------

#[inline(always)]
pub(super) fn dot3(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

#[inline(always)]
pub(super) fn cross3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

#[inline(always)]
pub(super) fn vec3_neg(a: [f32; 3]) -> [f32; 3] {
    [-a[0], -a[1], -a[2]]
}

#[inline(always)]
pub(super) fn vec3_min(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0].min(b[0]), a[1].min(b[1]), a[2].min(b[2])]
}

#[inline(always)]
pub(super) fn vec3_max(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0].max(b[0]), a[1].max(b[1]), a[2].max(b[2])]
}

#[inline(always)]
pub(super) fn vec3_lerp_unclamped(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

#[inline(always)]
pub(super) fn vec3_is_finite(v: [f32; 3]) -> bool {
    v[0].is_finite() && v[1].is_finite() && v[2].is_finite()
}

#[inline(always)]
pub(super) fn safe_normalize(v: [f32; 3]) -> [f32; 3] {
    let sqr = vec3_sqr_mag(v);
    if sqr > 1e-30_f32 && sqr.is_finite() {
        let len = sqr.sqrt();
        [v[0] / len, v[1] / len, v[2] / len]
    } else {
        [0.0, 0.0, 0.0]
    }
}

/// Column-major `Matrix4x4.MultiplyPoint3x4`.
#[inline(always)]
pub(super) fn mat_mul_point3x4(m: &[f32; 16], p: [f32; 3]) -> [f32; 3] {
    [
        m[0] * p[0] + m[4] * p[1] + m[8] * p[2] + m[12],
        m[1] * p[0] + m[5] * p[1] + m[9] * p[2] + m[13],
        m[2] * p[0] + m[6] * p[1] + m[10] * p[2] + m[14],
    ]
}

/// Column-major `Matrix4x4.MultiplyVector` (upper 3x3).
#[inline(always)]
pub(super) fn mat_mul_vec(m: &[f32; 16], v: [f32; 3]) -> [f32; 3] {
    [
        m[0] * v[0] + m[4] * v[1] + m[8] * v[2],
        m[1] * v[0] + m[5] * v[1] + m[9] * v[2],
        m[2] * v[0] + m[6] * v[1] + m[10] * v[2],
    ]
}

#[inline(always)]
pub(super) fn mat_mul_4x4(a: &[f32; 16], b: &[f32; 16]) -> [f32; 16] {
    let mut r = [0.0_f32; 16];
    for col in 0..4 {
        let b0 = b[col * 4];
        let b1 = b[col * 4 + 1];
        let b2 = b[col * 4 + 2];
        let b3 = b[col * 4 + 3];
        r[col * 4] = a[0] * b0 + a[4] * b1 + a[8] * b2 + a[12] * b3;
        r[col * 4 + 1] = a[1] * b0 + a[5] * b1 + a[9] * b2 + a[13] * b3;
        r[col * 4 + 2] = a[2] * b0 + a[6] * b1 + a[10] * b2 + a[14] * b3;
        r[col * 4 + 3] = a[3] * b0 + a[7] * b1 + a[11] * b2 + a[15] * b3;
    }
    r
}

#[inline(always)]
pub(super) fn mat_from_quat(q: [f32; 4]) -> [f32; 16] {
    let x = q[0] * 2.0_f32;
    let y = q[1] * 2.0_f32;
    let z = q[2] * 2.0_f32;
    let xx = q[0] * x;
    let yy = q[1] * y;
    let zz = q[2] * z;
    let xy = q[0] * y;
    let xz = q[0] * z;
    let yz = q[1] * z;
    let wx = q[3] * x;
    let wy = q[3] * y;
    let wz = q[3] * z;
    [
        1.0 - (yy + zz),
        xy + wz,
        xz - wy,
        0.0,
        xy - wz,
        1.0 - (xx + zz),
        yz + wx,
        0.0,
        xz + wy,
        yz - wx,
        1.0 - (xx + yy),
        0.0,
        0.0,
        0.0,
        0.0,
        1.0,
    ]
}

#[inline(always)]
pub(super) fn mat_scale(s: [f32; 3]) -> [f32; 16] {
    [
        s[0], 0.0, 0.0, 0.0, 0.0, s[1], 0.0, 0.0, 0.0, 0.0, s[2], 0.0, 0.0, 0.0, 0.0, 1.0,
    ]
}

#[inline(always)]
pub(super) fn quat_mul(lhs: [f32; 4], rhs: [f32; 4]) -> [f32; 4] {
    [
        lhs[3] * rhs[0] + lhs[0] * rhs[3] + lhs[1] * rhs[2] - lhs[2] * rhs[1],
        lhs[3] * rhs[1] + lhs[1] * rhs[3] + lhs[2] * rhs[0] - lhs[0] * rhs[2],
        lhs[3] * rhs[2] + lhs[2] * rhs[3] + lhs[0] * rhs[1] - lhs[1] * rhs[0],
        lhs[3] * rhs[3] - lhs[0] * rhs[0] - lhs[1] * rhs[1] - lhs[2] * rhs[2],
    ]
}

#[inline(always)]
pub(super) fn quat_inverse(q: [f32; 4]) -> [f32; 4] {
    let len_sq = q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3];
    if len_sq > 0.0 {
        let inv = 1.0 / len_sq;
        [-q[0] * inv, -q[1] * inv, -q[2] * inv, q[3] * inv]
    } else {
        [0.0, 0.0, 0.0, 1.0]
    }
}

/// Exact mirror of `QuaternionMath.AngleAxis(float degrees, Vector3 axis)`.
#[inline]
pub(super) fn quat_angle_axis(degrees: f32, axis: [f32; 3]) -> [f32; 4] {
    let mag = vec3_mag(axis);
    if mag <= 1e-5_f32 {
        return [0.0, 0.0, 0.0, 1.0];
    }
    let half = (degrees * DEG_TO_RAD) as f64 * 0.5;
    let s = (half.sin() as f32) / mag;
    [axis[0] * s, axis[1] * s, axis[2] * s, half.cos() as f32]
}

/// Exact mirror of `RotationMatrix.ToQuaternion` for 3x3 column-major matrix.
fn rot_mat3_to_quat(m: &[f32; 9]) -> [f32; 4] {
    // m[col * 3 + row]: m00=m[0], m10=m[1], m20=m[2], m01=m[3], m11=m[4], m21=m[5], m02=m[6], m12=m[7], m22=m[8]
    let trace = m[0] + m[4] + m[8];
    let (qx, qy, qz, qw);
    if trace > 0.0 {
        let root = (trace + 1.0).sqrt();
        qw = 0.5 * root;
        let inv = 0.5 / root;
        qx = (m[5] - m[7]) * inv;
        qy = (m[6] - m[2]) * inv;
        qz = (m[1] - m[3]) * inv;
    } else {
        let mut i = 0usize;
        if m[4] > m[0] {
            i = 1;
        }
        if m[8] > m[i * 3 + i] {
            i = 2;
        }
        const NEXT: [usize; 3] = [1, 2, 0];
        let j = NEXT[i];
        let k = NEXT[j];
        let root = (m[i * 3 + i] - m[j * 3 + j] - m[k * 3 + k] + 1.0).sqrt();
        let mut q = [0.0_f32; 4];
        q[i] = 0.5 * root;
        let inv = 0.5 / root;
        q[3] = (m[j * 3 + k] - m[k * 3 + j]) * inv;
        q[j] = (m[i * 3 + j] + m[j * 3 + i]) * inv;
        q[k] = (m[i * 3 + k] + m[k * 3 + i]) * inv;
        qx = q[0];
        qy = q[1];
        qz = q[2];
        qw = q[3];
    }
    let len = (qx * qx + qy * qy + qz * qz + qw * qw).sqrt();
    if len > 0.0 {
        [qx / len, qy / len, qz / len, qw / len]
    } else {
        [0.0, 0.0, 0.0, 1.0]
    }
}

/// Exact mirror of `Quaternion.FromToRotation` (`RotationMatrix.FromTo`).
fn quat_from_to(from_dir: [f32; 3], to_dir: [f32; 3]) -> [f32; 4] {
    let fl =
        (from_dir[0] * from_dir[0] + from_dir[1] * from_dir[1] + from_dir[2] * from_dir[2]).sqrt();
    let tl = (to_dir[0] * to_dir[0] + to_dir[1] * to_dir[1] + to_dir[2] * to_dir[2]).sqrt();
    if fl < 1e-5_f32 || tl < 1e-5_f32 {
        return [0.0, 0.0, 0.0, 1.0];
    }
    let from = [from_dir[0] / fl, from_dir[1] / fl, from_dir[2] / fl];
    let to = [to_dir[0] / tl, to_dir[1] / tl, to_dir[2] / tl];
    const PARALLEL: f64 = 1.0 - (1e-6_f32 as f64);
    let e = from[0] * to[0] + from[1] * to[1] + from[2] * to[2];
    if (e as f64) > PARALLEL {
        return [0.0, 0.0, 0.0, 1.0];
    }
    let mut m = [0.0_f32; 9];
    if (e as f64) < -PARALLEL {
        let (mut lx, mut ly, mut lz) = (0.0_f32, from[2], -from[1]);
        if from[2] * from[2] + from[1] * from[1] < 1e-6_f32 {
            lx = -from[2];
            ly = 0.0;
            lz = from[0];
        }
        let k = 1.0 / (lx * lx + ly * ly + lz * lz).sqrt();
        lx *= k;
        ly *= k;
        lz *= k;
        let ux = from[2] * ly - from[1] * lz;
        let uy = from[0] * lz - from[2] * lx;
        let uz = from[1] * lx - from[0] * ly;
        m[0] = ux * ux - from[0] * from[0] - lx * lx;
        m[1] = ux * uy - from[0] * from[1] - lx * ly;
        m[3] = m[1];
        m[2] = ux * uz - from[0] * from[2] - lx * lz;
        m[6] = m[2];
        m[4] = uy * uy - from[1] * from[1] - ly * ly;
        m[5] = uy * uz - from[2] * from[1] - ly * lz;
        m[7] = m[5];
        m[8] = uz * uz - from[2] * from[2] - lz * lz;
        return rot_mat3_to_quat(&m);
    }
    let vx = from[1] * to[2] - from[2] * to[1];
    let vy = from[2] * to[0] - to[2] * from[0];
    let vz = to[1] * from[0] - from[1] * to[0];
    let h = (1.0 - e) / (vx * vx + vy * vy + vz * vz);
    let hvx = vx * h;
    let hvz = vz * h;
    let hvxy = vy * hvx;
    let hvxz = vz * hvx;
    let hvyz = vy * hvz;
    m[0] = e + vx * hvx;
    m[1] = vz + hvxy;
    m[2] = hvxz - vy;
    m[3] = hvxy - vz;
    m[4] = e + vy * (vy * h);
    m[5] = vx + hvyz;
    m[6] = vy + hvxz;
    m[7] = hvyz - vx;
    m[8] = e + vz * hvz;
    rot_mat3_to_quat(&m)
}

/// Exact mirror of `QuaternionMath.LookRotation(Vector3 forward, Vector3 upwards)`.
pub(super) fn quat_look_rotation(forward: [f32; 3], upwards: [f32; 3]) -> [f32; 4] {
    let mut fx = forward[0] as f64;
    let mut fy = forward[1] as f64;
    let mut fz = forward[2] as f64;
    let f_mag = (fx * fx + fy * fy + fz * fz).sqrt();
    if f_mag <= 1e-5_f64 {
        return [0.0, 0.0, 0.0, 1.0];
    }
    fx /= f_mag;
    fy /= f_mag;
    fz /= f_mag;
    let mut rx = upwards[1] as f64 * fz - upwards[2] as f64 * fy;
    let mut ry = upwards[2] as f64 * fx - upwards[0] as f64 * fz;
    let mut rz = upwards[0] as f64 * fy - upwards[1] as f64 * fx;
    let r_mag = (rx * rx + ry * ry + rz * rz).sqrt();
    let up_mag = (upwards[0] as f64 * upwards[0] as f64
        + upwards[1] as f64 * upwards[1] as f64
        + upwards[2] as f64 * upwards[2] as f64)
        .sqrt();
    if r_mag <= 1e-5_f64 * up_mag.max(1.0) {
        return quat_from_to([0.0, 0.0, 1.0], [fx as f32, fy as f32, fz as f32]);
    }
    rx /= r_mag;
    ry /= r_mag;
    rz /= r_mag;
    let ux = fy * rz - fz * ry;
    let uy = fz * rx - fx * rz;
    let uz = fx * ry - fy * rx;
    let (m00, m01, m02) = (rx, ux, fx);
    let (m10, m11, m12) = (ry, uy, fy);
    let (m20, m21, m22) = (rz, uz, fz);
    let trace = m00 + m11 + m22;
    let (qx, qy, qz, qw);
    if trace > 0.0 {
        let mut s = (trace + 1.0).sqrt();
        qw = 0.5 * s;
        s = 0.5 / s;
        qx = (m21 - m12) * s;
        qy = (m02 - m20) * s;
        qz = (m10 - m01) * s;
    } else if if m11 > m00 { m22 > m11 } else { m22 > m00 } {
        let mut s = (m22 - m00 - m11 + 1.0).sqrt();
        qz = 0.5 * s;
        s = 0.5 / s;
        qw = (m10 - m01) * s;
        qx = (m02 + m20) * s;
        qy = (m12 + m21) * s;
    } else if m11 > m00 {
        let mut s = (m11 - m22 - m00 + 1.0).sqrt();
        qy = 0.5 * s;
        s = 0.5 / s;
        qw = (m02 - m20) * s;
        qz = (m21 + m12) * s;
        qx = (m01 + m10) * s;
    } else {
        let mut s = (m00 - m11 - m22 + 1.0).sqrt();
        qx = 0.5 * s;
        s = 0.5 / s;
        qw = (m21 - m12) * s;
        qy = (m10 + m01) * s;
        qz = (m20 + m02) * s;
    }
    let n = (qx * qx + qy * qy + qz * qz + qw * qw).sqrt();
    [
        (qx / n) as f32,
        (qy / n) as f32,
        (qz / n) as f32,
        (qw / n) as f32,
    ]
}

#[inline(always)]
pub(super) fn module_value(seed: u32, salt: u32) -> f32 {
    let mut rng = UnityRng::from_seed(seed.wrapping_add(salt));
    rng.next_value()
}

#[inline(always)]
fn module_word(seed: u32, salt: u32) -> u32 {
    let mut rng = UnityRng::from_seed(seed.wrapping_add(salt));
    let _ = rng.next_value();
    rng.s3
}

#[inline(always)]
fn unmeasured_hash(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^= x >> 16;
    x
}

#[inline(always)]
pub(super) fn unmeasured_random_value(seed: u32, salt: u32) -> f32 {
    let h = unmeasured_hash(
        seed ^ unmeasured_hash(salt.wrapping_mul(0x9e37_79b9).wrapping_add(0x632b_e5ab)),
    );
    ((h >> 8) as f32) * (1.0_f32 / 16_777_216.0_f32)
}

#[inline(always)]
pub(super) fn particle_age01(p: &NativeParticle) -> f32 {
    if (p.flags & FLAG_AGE_INITIALIZED) != 0 {
        clamp01(p.age_percent * 0.01_f32)
    } else if p.start_lifetime > 0.0 {
        clamp01(1.0 - p.lifetime / p.start_lifetime)
    } else {
        1.0
    }
}

#[inline(always)]
pub(super) fn mesh_index_of(p: &NativeParticle, mesh_count: i32) -> i32 {
    if (p.flags & FLAG_MESH_INDEX_SET) != 0 {
        p.mesh_index
    } else if mesh_count <= 1 {
        0
    } else {
        (module_word(p.random_seed, MESH_INDEX_SALT) % (mesh_count as u32)) as i32
    }
}
