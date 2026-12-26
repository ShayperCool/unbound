//! Bit-exact Unity 6000.0 transform hierarchy mathematics.
//!
//! Matches the Unity 6000.0.71f1 Editor (`tests/projects/transformmatrix`,
//! `tests/projects/cameramatrices`, `tests/projects/solverpairorder`) in single precision.

/// Identity quaternion `(0, 0, 0, 1)`.
pub const QUAT_IDENTITY: [f32; 4] = [0.0, 0.0, 0.0, 1.0];

/// Identity 4x4 column-major matrix.
pub const MAT4_IDENTITY: [f32; 16] = [
    1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
];

/// Conjugate / inverse of a unit quaternion.
#[inline]
pub fn quat_inverse(q: [f32; 4]) -> [f32; 4] {
    [-q[0], -q[1], -q[2], q[3]]
}

/// Rotation matrix of a unit quaternion in column-major order (`m[col * 4 + row]`),
/// matching `Matrix4x4.Rotate`.
#[inline]
pub fn rotate_matrix(q: [f32; 4]) -> [f32; 16] {
    let x2 = q[0] * 2.0;
    let y2 = q[1] * 2.0;
    let z2 = q[2] * 2.0;
    let xx = q[0] * x2;
    let yy = q[1] * y2;
    let zz = q[2] * z2;
    let xy = q[0] * y2;
    let xz = q[0] * z2;
    let yz = q[1] * z2;
    let wx = q[3] * x2;
    let wy = q[3] * y2;
    let wz = q[3] * z2;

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

/// Translation-rotation-scale matrix in column-major order, matching `Matrix4x4.TRS`.
/// When `positive_off_diagonal_zero` is true (6000.0 measured family), exact off-diagonal zeros
/// are normalized to `+0.0` before scaling so their final sign comes from `scale`.
#[inline]
pub fn trs(
    pos: [f32; 3],
    q: [f32; 4],
    scale: [f32; 3],
    positive_off_diagonal_zero: bool,
) -> [f32; 16] {
    trs_and_rot_delta(pos, q, scale, positive_off_diagonal_zero).0
}

/// Computes both the column-major TRS matrix and the 3x3 rotation delta matrix used by
/// [`transform_local_point_with_delta`] in a single quaternion-to-matrix pass.
#[inline]
pub fn trs_and_rot_delta(
    pos: [f32; 3],
    q: [f32; 4],
    scale: [f32; 3],
    positive_off_diagonal_zero: bool,
) -> ([f32; 16], [f32; 9]) {
    let x2 = q[0] * 2.0;
    let y2 = q[1] * 2.0;
    let z2 = q[2] * 2.0;
    let xx = q[0] * x2;
    let yy = q[1] * y2;
    let zz = q[2] * z2;
    let xy = q[0] * y2;
    let xz = q[0] * z2;
    let yz = q[1] * z2;
    let wx = q[3] * x2;
    let wy = q[3] * y2;
    let wz = q[3] * z2;

    let d10 = xy + wz;
    let d20 = xz - wy;
    let d01 = xy - wz;
    let d21 = yz + wx;
    let d02 = xz + wy;
    let d12 = yz - wx;

    let delta = [
        -(yy + zz),
        d10,
        d20,
        d01,
        -(xx + zz),
        d21,
        d02,
        d12,
        -(xx + yy),
    ];

    let mut m = [
        1.0 - (yy + zz),
        d10,
        d20,
        0.0,
        d01,
        1.0 - (xx + zz),
        d21,
        0.0,
        d02,
        d12,
        1.0 - (xx + yy),
        0.0,
        0.0,
        0.0,
        0.0,
        1.0,
    ];
    if positive_off_diagonal_zero {
        m[1] += 0.0;
        m[2] += 0.0;
        m[4] += 0.0;
        m[6] += 0.0;
        m[8] += 0.0;
        m[9] += 0.0;
    }
    m[0] *= scale[0];
    m[1] *= scale[0];
    m[2] *= scale[0];
    m[4] *= scale[1];
    m[5] *= scale[1];
    m[6] *= scale[1];
    m[8] *= scale[2];
    m[9] *= scale[2];
    m[10] *= scale[2];
    m[12] = pos[0];
    m[13] = pos[1];
    m[14] = pos[2];
    (m, delta)
}

/// Computes the 3x3 rotation delta matrix for [`transform_local_point_with_delta`].
#[inline]
pub fn rotate_hierarchy_delta(q: [f32; 4]) -> [f32; 9] {
    let x2 = q[0] * 2.0;
    let y2 = q[1] * 2.0;
    let z2 = q[2] * 2.0;
    let xx = q[0] * x2;
    let yy = q[1] * y2;
    let zz = q[2] * z2;
    let xy = q[0] * y2;
    let xz = q[0] * z2;
    let yz = q[1] * z2;
    let wx = q[3] * x2;
    let wy = q[3] * y2;
    let wz = q[3] * z2;
    [
        -(yy + zz),
        xy + wz,
        xz - wy,
        xy - wz,
        -(xx + zz),
        yz + wx,
        xz + wy,
        yz - wx,
        -(xx + yy),
    ]
}

/// Precomputed sign factors `[y*z, x*z, x*y]` for [`reflect_rotation`].
#[inline(always)]
pub fn reflect_rotation_signs(scale: [f32; 3]) -> [f32; 3] {
    let x = if scale[0] < 0.0 { -1.0 } else { 1.0 };
    let y = if scale[1] < 0.0 { -1.0 } else { 1.0 };
    let z = if scale[2] < 0.0 { -1.0 } else { 1.0 };
    [y * z, x * z, x * y]
}

/// Applies precomputed [`reflect_rotation_signs`] bit-identically to [`reflect_rotation`].
#[inline(always)]
pub fn reflect_rotation_with_signs(rotation: [f32; 4], signs: [f32; 3]) -> [f32; 4] {
    [
        rotation[0] * signs[0],
        rotation[1] * signs[1],
        rotation[2] * signs[2],
        rotation[3],
    ]
}

/// Affine 4x4 matrix product `a * b` in the exact summation order measured for Unity 6000.0.
#[inline]
pub fn multiply_affine(a: &[f32; 16], b: &[f32; 16]) -> [f32; 16] {
    #[cfg(target_arch = "aarch64")]
    {
        use std::arch::aarch64::*;
        // SAFETY: NEON is baseline on all aarch64 targets. Uses separate vmulq + vaddq (no FMA)
        // in the exact `(a_col1 * b1 + a_col2 * b2) + a_col0 * b0` order and exact row-3
        // `[0, 0, 0, 1]` even for NaN/Inf inputs.
        unsafe {
            let ap = a.as_ptr();
            let a0 = vld1q_f32(ap);
            let a1 = vld1q_f32(ap.add(4));
            let a2 = vld1q_f32(ap.add(8));
            let a3 = vld1q_f32(ap.add(12));

            let c0 = vaddq_f32(
                vaddq_f32(vmulq_n_f32(a1, b[1]), vmulq_n_f32(a2, b[2])),
                vmulq_n_f32(a0, b[0]),
            );
            let c1 = vaddq_f32(
                vaddq_f32(vmulq_n_f32(a1, b[5]), vmulq_n_f32(a2, b[6])),
                vmulq_n_f32(a0, b[4]),
            );
            let c2 = vaddq_f32(
                vaddq_f32(vmulq_n_f32(a1, b[9]), vmulq_n_f32(a2, b[10])),
                vmulq_n_f32(a0, b[8]),
            );
            let c3 = vaddq_f32(
                vaddq_f32(
                    vaddq_f32(vmulq_n_f32(a1, b[13]), vmulq_n_f32(a2, b[14])),
                    vmulq_n_f32(a0, b[12]),
                ),
                a3,
            );

            let mut out = [0.0f32; 16];
            let op = out.as_mut_ptr();
            vst1q_f32(op, vsetq_lane_f32::<3>(0.0, c0));
            vst1q_f32(op.add(4), vsetq_lane_f32::<3>(0.0, c1));
            vst1q_f32(op.add(8), vsetq_lane_f32::<3>(0.0, c2));
            vst1q_f32(op.add(12), vsetq_lane_f32::<3>(1.0, c3));
            out
        }
    }
    #[cfg(not(target_arch = "aarch64"))]
    {
        // Column-major index: m_{row,col} = m[col * 4 + row]
        let a00 = a[0];
        let a10 = a[1];
        let a20 = a[2];
        let a01 = a[4];
        let a11 = a[5];
        let a21 = a[6];
        let a02 = a[8];
        let a12 = a[9];
        let a22 = a[10];
        let a03 = a[12];
        let a13 = a[13];
        let a23 = a[14];

        let b00 = b[0];
        let b10 = b[1];
        let b20 = b[2];
        let b01 = b[4];
        let b11 = b[5];
        let b21 = b[6];
        let b02 = b[8];
        let b12 = b[9];
        let b22 = b[10];
        let b03 = b[12];
        let b13 = b[13];
        let b23 = b[14];

        [
            (a01 * b10 + a02 * b20) + a00 * b00,
            (a11 * b10 + a12 * b20) + a10 * b00,
            (a21 * b10 + a22 * b20) + a20 * b00,
            0.0,
            (a01 * b11 + a02 * b21) + a00 * b01,
            (a11 * b11 + a12 * b21) + a10 * b01,
            (a21 * b11 + a22 * b21) + a20 * b01,
            0.0,
            (a01 * b12 + a02 * b22) + a00 * b02,
            (a11 * b12 + a12 * b22) + a10 * b02,
            (a21 * b12 + a22 * b22) + a20 * b02,
            0.0,
            ((a01 * b13 + a02 * b23) + a00 * b03) + a03,
            ((a11 * b13 + a12 * b23) + a10 * b03) + a13,
            ((a21 * b13 + a22 * b23) + a20 * b03) + a23,
            1.0,
        ]
    }
}

/// Diagonal of `Rotate(Inverse(world_rot)) * local_to_world` in the measured accumulation order.
#[inline]
pub fn lossy_scale_from_world(world_rot: [f32; 4], local_to_world: &[f32; 16]) -> [f32; 3] {
    let ir = rotate_matrix(quat_inverse(world_rot));
    [
        (ir[4] * local_to_world[1] + ir[8] * local_to_world[2]) + ir[0] * local_to_world[0],
        (ir[5] * local_to_world[5] + ir[9] * local_to_world[6]) + ir[1] * local_to_world[4],
        (ir[6] * local_to_world[9] + ir[10] * local_to_world[10]) + ir[2] * local_to_world[8],
    ]
}

/// Reflects a child rotation by the signs of its parent's scale.
#[inline]
pub fn reflect_rotation(rotation: [f32; 4], scale: [f32; 3]) -> [f32; 4] {
    let x = if scale[0] < 0.0 { -1.0 } else { 1.0 };
    let y = if scale[1] < 0.0 { -1.0 } else { 1.0 };
    let z = if scale[2] < 0.0 { -1.0 } else { 1.0 };
    [
        rotation[0] * y * z,
        rotation[1] * x * z,
        rotation[2] * x * y,
        rotation[3],
    ]
}

/// Quaternion product in the exact summation order used during hierarchy composition.
#[inline]
pub fn multiply_hierarchy_rotation(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [
        (a[3] * b[0] + (a[1] * b[2] - a[2] * b[1])) + a[0] * b[3],
        (a[3] * b[1] + (a[2] * b[0] - a[0] * b[2])) + a[1] * b[3],
        ((a[3] * b[2] - a[1] * b[0]) + a[2] * b[3]) + a[0] * b[1],
        ((a[3] * b[3] - a[0] * b[0]) - a[2] * b[2]) - a[1] * b[1],
    ]
}

/// Quaternion normalization matching `Transform.localRotation` setter on Unity 6000.0 Linux x86_64.
#[inline]
pub fn normalize_parenting_rotation(q: [f32; 4]) -> [f32; 4] {
    let x = q[0] * q[0];
    let y = q[1] * q[1];
    let z = q[2] * q[2];
    let w = q[3] * q[3];
    let xz = (x + y) + (z + w);
    let yw = (y + z) + (w + x);
    let sxz = xz.sqrt();
    let syw = yw.sqrt();
    [
        if xz > 1e-30 { q[0] / sxz } else { 0.0 },
        if yw > 1e-30 { q[1] / syw } else { 0.0 },
        if xz > 1e-30 { q[2] / sxz } else { 0.0 },
        if yw > 1e-30 { q[3] / syw } else { 1.0 },
    ]
}

/// Hardware reciprocal estimate (`rcpss` on x86_64, `vrecpes_f32` on aarch64).
#[inline]
fn reciprocal_estimate(x: f32) -> f32 {
    #[cfg(target_arch = "x86_64")]
    {
        // SAFETY: SSE is baseline on all x86_64 targets.
        unsafe {
            use std::arch::x86_64::{_mm_cvtss_f32, _mm_rcp_ss, _mm_set_ss};
            _mm_cvtss_f32(_mm_rcp_ss(_mm_set_ss(x)))
        }
    }
    #[cfg(target_arch = "aarch64")]
    {
        // SAFETY: NEON is baseline on all aarch64 targets.
        unsafe { std::arch::aarch64::vrecpes_f32(x) }
    }
    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    {
        1.0 / x
    }
}

/// Scale reciprocal with two Newton-Raphson refinement steps from the CPU estimate.
#[inline]
pub fn reciprocal_scale(scale: f32) -> f32 {
    if scale.abs() < 1e-9 {
        return 0.0;
    }
    let estimate = reciprocal_estimate(scale);
    let first = estimate * (2.0000005 - scale * estimate);
    let refined = first * (2.0 - scale * first);
    if refined.is_nan() { estimate } else { refined }
}

/// Rotates a point by `q`, keeping the original vector separate from the diagonal correction
/// (matches `Transform.RotateHierarchyPoint`).
#[inline]
pub fn rotate_hierarchy_point(q: [f32; 4], point: [f32; 3]) -> [f32; 3] {
    let mut delta = rotate_matrix(q);
    delta[0] = -(q[1] * (q[1] * 2.0) + q[2] * (q[2] * 2.0));
    delta[5] = -(q[0] * (q[0] * 2.0) + q[2] * (q[2] * 2.0));
    delta[10] = -(q[0] * (q[0] * 2.0) + q[1] * (q[1] * 2.0));
    [
        (delta[8] * point[2] + delta[4] * point[1]) + (delta[0] * point[0] + point[0]),
        (delta[9] * point[2] + delta[5] * point[1]) + (delta[1] * point[0] + point[1]),
        (delta[10] * point[2] + delta[6] * point[1]) + (delta[2] * point[0] + point[2]),
    ]
}

/// Transforms a point from a node's local space into its parent's local space using a precomputed
/// 3x3 rotation delta matrix from [`trs_and_rot_delta`] or [`rotate_hierarchy_delta`].
#[inline]
pub fn transform_local_point_with_delta(
    local_pos: [f32; 3],
    delta: &[f32; 9],
    local_scale: [f32; 3],
    point: [f32; 3],
) -> [f32; 3] {
    let sx = point[0] * local_scale[0];
    let sy = point[1] * local_scale[1];
    let sz = point[2] * local_scale[2];
    [
        ((delta[6] * sz + delta[3] * sy) + (delta[0] * sx + sx)) + local_pos[0],
        ((delta[7] * sz + delta[4] * sy) + (delta[1] * sx + sy)) + local_pos[1],
        ((delta[8] * sz + delta[5] * sy) + (delta[2] * sx + sz)) + local_pos[2],
    ]
}

/// Transforms a point from a node's local space into its parent's local space.
#[inline]
pub fn transform_local_point(
    local_pos: [f32; 3],
    local_rot: [f32; 4],
    local_scale: [f32; 3],
    point: [f32; 3],
) -> [f32; 3] {
    let scaled = [
        point[0] * local_scale[0],
        point[1] * local_scale[1],
        point[2] * local_scale[2],
    ];
    let rotated = rotate_hierarchy_point(local_rot, scaled);
    [
        rotated[0] + local_pos[0],
        rotated[1] + local_pos[1],
        rotated[2] + local_pos[2],
    ]
}

/// Inverse of a single TRS level (matches `Transform.InverseTRS`).
#[inline]
pub fn inverse_trs(pos: [f32; 3], rot: [f32; 4], scale: [f32; 3], scaled: bool) -> [f32; 16] {
    let mut inv = rotate_matrix(quat_inverse(rot));
    inv[1] += 0.0;
    inv[2] += 0.0;
    inv[4] += 0.0;
    inv[6] += 0.0;
    inv[8] += 0.0;
    inv[9] += 0.0;
    let nx = -pos[0];
    let ny = -pos[1];
    let nz = -pos[2];
    for row in 0..3 {
        if scaled {
            let r = reciprocal_scale(scale[row]);
            inv[row] *= r;
            inv[4 + row] *= r;
            inv[8 + row] *= r;
        }
        inv[12 + row] = inv[row] * nx + (inv[4 + row] * ny + inv[8 + row] * nz);
    }
    inv
}

/// Transforms a local-space axis-aligned bounding box `(center, extents)` into world space by
/// column-major affine matrix `m`, matching `Renderer.TransformBoundsToWorld` bit-for-bit.
///
/// When `bounds_transform_measured` is true (Unity 6000.0 measured family), each basis column
/// contributes a single forward product per row so infinite entries on unrelated columns are not
/// multiplied by zero, and the resulting extents are stored directly. When false (unmeasured
/// release family), sparse basis vectors are multiplied by the full 3x3 and rounded through
/// `extents * 2.0 * 0.5` as `new Bounds(c, extents * 2f)` does.
#[inline]
pub fn transform_bounds_to_world(
    local_center: [f32; 3],
    local_extents: [f32; 3],
    m: &[f32; 16],
    bounds_transform_measured: bool,
) -> ([f32; 3], [f32; 3]) {
    let cx = ((m[0] * local_center[0] + m[4] * local_center[1]) + m[8] * local_center[2]) + m[12];
    let cy = ((m[1] * local_center[0] + m[5] * local_center[1]) + m[9] * local_center[2]) + m[13];
    let cz = ((m[2] * local_center[0] + m[6] * local_center[1]) + m[10] * local_center[2]) + m[14];
    let center = [cx, cy, cz];

    if bounds_transform_measured {
        let ex = ((m[0] * local_extents[0]).abs() + (m[4] * local_extents[1]).abs())
            + (m[8] * local_extents[2]).abs();
        let ey = ((m[1] * local_extents[0]).abs() + (m[5] * local_extents[1]).abs())
            + (m[9] * local_extents[2]).abs();
        let ez = ((m[2] * local_extents[0]).abs() + (m[6] * local_extents[1]).abs())
            + (m[10] * local_extents[2]).abs();
        return (center, [ex, ey, ez]);
    }

    // Unmeasured release path matching `MultiplyVector((e.x, 0, 0))` etc. + `new Bounds(c, extents * 2f)`.
    let xx = (m[0] * local_extents[0] + m[4] * 0.0) + m[8] * 0.0;
    let xy = (m[1] * local_extents[0] + m[5] * 0.0) + m[9] * 0.0;
    let xz = (m[2] * local_extents[0] + m[6] * 0.0) + m[10] * 0.0;

    let yx = (m[0] * 0.0 + m[4] * local_extents[1]) + m[8] * 0.0;
    let yy = (m[1] * 0.0 + m[5] * local_extents[1]) + m[9] * 0.0;
    let yz = (m[2] * 0.0 + m[6] * local_extents[1]) + m[10] * 0.0;

    let zx = (m[0] * 0.0 + m[4] * 0.0) + m[8] * local_extents[2];
    let zy = (m[1] * 0.0 + m[5] * 0.0) + m[9] * local_extents[2];
    let zz = (m[2] * 0.0 + m[6] * 0.0) + m[10] * local_extents[2];

    let ex = ((xx.abs() + yx.abs()) + zx.abs()) * 2.0 * 0.5;
    let ey = ((xy.abs() + yy.abs()) + zy.abs()) * 2.0 * 0.5;
    let ez = ((xz.abs() + yz.abs()) + zz.abs()) * 2.0 * 0.5;
    (center, [ex, ey, ez])
}
