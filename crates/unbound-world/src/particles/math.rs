// Math helpers (matching UnityEngine.Mathf / Vector3 / Quaternion)

use super::types::{SIM_SPACE_LOCAL, SIM_SPACE_WORLD, VEC3_EPSILON};

#[inline]
pub(crate) fn clamp01(x: f32) -> f32 {
    if x < 0.0 {
        0.0
    } else if x > 1.0 {
        1.0
    } else {
        x
    }
}

#[inline]
pub(crate) fn clamp(x: f32, min: f32, max: f32) -> f32 {
    if x < min {
        min
    } else if x > max {
        max
    } else {
        x
    }
}

#[inline]
pub(crate) fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * clamp01(t)
}

#[inline]
pub(crate) fn inverse_lerp(a: f32, b: f32, value: f32) -> f32 {
    if a != b {
        clamp01((value - a) / (b - a))
    } else {
        0.0
    }
}

#[inline]
pub(super) fn unity_sign(f: f32) -> f32 {
    if f >= 0.0 { 1.0 } else { -1.0 }
}

#[inline]
pub(super) fn repeat(t: f32, length: f32) -> f32 {
    clamp(t - (t / length).floor() * length, 0.0, length)
}

#[inline]
pub(super) fn ping_pong(t: f32, length: f32) -> f32 {
    let t = repeat(t, length * 2.0);
    length - (t - length).abs()
}

#[inline]
pub(crate) fn vec3_add(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

#[inline]
pub(crate) fn vec3_sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

#[inline]
pub(crate) fn vec3_scale_scalar(a: [f32; 3], s: f32) -> [f32; 3] {
    [a[0] * s, a[1] * s, a[2] * s]
}

#[inline]
pub(crate) fn vec3_scale(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] * b[0], a[1] * b[1], a[2] * b[2]]
}

#[inline(always)]
pub(super) fn vec3_dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

#[inline]
pub(crate) fn vec3_sqr_mag(a: [f32; 3]) -> f32 {
    a[0] * a[0] + a[1] * a[1] + a[2] * a[2]
}

#[inline]
pub(crate) fn vec3_mag(a: [f32; 3]) -> f32 {
    (vec3_sqr_mag(a) as f64).sqrt() as f32
}

#[inline]
pub(crate) fn vec3_normalize(a: [f32; 3]) -> [f32; 3] {
    let mag = vec3_mag(a);
    if mag > VEC3_EPSILON {
        [a[0] / mag, a[1] / mag, a[2] / mag]
    } else {
        [0.0, 0.0, 0.0]
    }
}

/// Exact mirror of `Quaternion.operator *(Quaternion, Vector3)` with f64 accumulation.
#[inline]
pub(crate) fn quat_mul_vec3(q: [f32; 4], point: [f32; 3]) -> [f32; 3] {
    let x2 = q[0] * 2.0_f32;
    let y2 = q[1] * 2.0_f32;
    let z2 = q[2] * 2.0_f32;
    let xx = q[0] * x2;
    let yy = q[1] * y2;
    let zz = q[2] * z2;
    let xy = q[0] * y2;
    let xz = q[0] * z2;
    let yz = q[1] * z2;
    let wx = q[3] * x2;
    let wy = q[3] * y2;
    let wz = q[3] * z2;

    let px = point[0] as f64;
    let py = point[1] as f64;
    let pz = point[2] as f64;

    let rx = (1.0 - (yy as f64 + zz as f64)) * px
        + (xy as f64 - wz as f64) * py
        + (xz as f64 + wy as f64) * pz;
    let ry = (xy as f64 + wz as f64) * px
        + (1.0 - (xx as f64 + zz as f64)) * py
        + (yz as f64 - wx as f64) * pz;
    let rz = (xz as f64 - wy as f64) * px
        + (yz as f64 + wx as f64) * py
        + (1.0 - (xx as f64 + yy as f64)) * pz;
    [rx as f32, ry as f32, rz as f32]
}

/// Exact mirror of `Quaternion.FromEulerRad` (`q = qY * qX * qZ`).
#[inline]
pub(crate) fn quat_from_euler_rad(euler: [f32; 3]) -> [f32; 4] {
    let hx = euler[0] * 0.5_f32;
    let hy = euler[1] * 0.5_f32;
    let hz = euler[2] * 0.5_f32;
    let (sx, cx) = hx.sin_cos();
    let (sy, cy) = hy.sin_cos();
    let (sz, cz) = hz.sin_cos();
    [
        cy * sx * cz + sy * cx * sz,
        sy * cx * cz - cy * sx * sz,
        cy * cx * sz - sy * sx * cz,
        cy * cx * cz + sy * sx * sz,
    ]
}

#[inline]
pub(super) fn module_to_simulation(
    v: [f32; 3],
    space: u8,
    sim_space: u8,
    world_to_sim: [f32; 4],
    emitter_rot: [f32; 4],
) -> [f32; 3] {
    let sim_world = sim_space == SIM_SPACE_WORLD;
    if space == SIM_SPACE_WORLD {
        if sim_world {
            v
        } else {
            quat_mul_vec3(world_to_sim, v)
        }
    } else if sim_world {
        quat_mul_vec3(emitter_rot, v)
    } else if sim_space == SIM_SPACE_LOCAL {
        v
    } else {
        quat_mul_vec3(world_to_sim, quat_mul_vec3(emitter_rot, v))
    }
}

#[inline]
pub(super) fn mat4_mul_point3x4(m: &[f32; 16], p: [f32; 3]) -> [f32; 3] {
    [
        m[0] * p[0] + m[4] * p[1] + m[8] * p[2] + m[12],
        m[1] * p[0] + m[5] * p[1] + m[9] * p[2] + m[13],
        m[2] * p[0] + m[6] * p[1] + m[10] * p[2] + m[14],
    ]
}

#[inline]
pub(super) fn mat4_mul_vector3(m: &[f32; 16], v: [f32; 3]) -> [f32; 3] {
    [
        m[0] * v[0] + m[4] * v[1] + m[8] * v[2],
        m[1] * v[0] + m[5] * v[1] + m[9] * v[2],
        m[2] * v[0] + m[6] * v[1] + m[10] * v[2],
    ]
}

#[inline]
pub(super) fn largest_axis_3(v: [f32; 3]) -> f32 {
    v[0].abs().max(v[1].abs()).max(v[2].abs())
}
