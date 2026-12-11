//! Frustum plane extraction and conservative local-to-world AABB frustum culling shared across
//! Android and iOS mobile renderers.

use crate::render_state::{MobileVertex, VERTEX_FLOATS};

/// Computes the finite local-space axis-aligned bounding box of a slice of `MobileVertex`.
/// Returns `None` if no vertex has finite coordinates.
pub fn compute_mesh_bounds(vertices: &[MobileVertex]) -> Option<([f32; 3], [f32; 3])> {
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    let mut any = false;
    for v in vertices {
        let [x, y, z] = v.position;
        if !(x.is_finite() && y.is_finite() && z.is_finite()) {
            continue;
        }
        any = true;
        if x < min[0] {
            min[0] = x;
        }
        if y < min[1] {
            min[1] = y;
        }
        if z < min[2] {
            min[2] = z;
        }
        if x > max[0] {
            max[0] = x;
        }
        if y > max[1] {
            max[1] = y;
        }
        if z > max[2] {
            max[2] = z;
        }
    }
    any.then_some((min, max))
}

/// Computes the finite local-space AABB of an interleaved 12-float (`VERTEX_FLOATS`) vertex buffer.
/// Returns `None` if no vertex has finite coordinates.
pub fn compute_mesh_bounds_floats(vertices: &[f32]) -> Option<([f32; 3], [f32; 3])> {
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    let mut any = false;
    for chunk in vertices.chunks_exact(VERTEX_FLOATS) {
        let (x, y, z) = (chunk[0], chunk[1], chunk[2]);
        if !(x.is_finite() && y.is_finite() && z.is_finite()) {
            continue;
        }
        any = true;
        if x < min[0] {
            min[0] = x;
        }
        if y < min[1] {
            min[1] = y;
        }
        if z < min[2] {
            min[2] = z;
        }
        if x > max[0] {
            max[0] = x;
        }
        if y > max[1] {
            max[1] = y;
        }
        if z > max[2] {
            max[2] = z;
        }
    }
    any.then_some((min, max))
}

/// Extracts the six inward-pointing clip-space frustum planes (`[nx, ny, nz, d]`) from a
/// column-major `view_proj` matrix using wgpu's `[0, 1]` Z clip range (Gribb-Hartmann).
/// Returns `None` if the matrix contains non-finite entries.
pub fn extract_frustum_planes(m: &[f32; 16]) -> Option<[[f32; 4]; 6]> {
    if !m.iter().all(|v| v.is_finite()) {
        return None;
    }
    let row = |r: usize| [m[r], m[4 + r], m[8 + r], m[12 + r]];
    let r0 = row(0);
    let r1 = row(1);
    let r2 = row(2);
    let r3 = row(3);
    let add = |a: [f32; 4], b: [f32; 4]| [a[0] + b[0], a[1] + b[1], a[2] + b[2], a[3] + b[3]];
    let sub = |a: [f32; 4], b: [f32; 4]| [a[0] - b[0], a[1] - b[1], a[2] - b[2], a[3] - b[3]];
    Some([
        add(r3, r0), // Left:   x >= -w
        sub(r3, r0), // Right:  x <=  w
        add(r3, r1), // Bottom: y >= -w
        sub(r3, r1), // Top:    y <=  w
        r2,          // Near:   z >=  0 (wgpu [0, 1] depth)
        sub(r3, r2), // Far:    z <=  w
    ])
}

/// Alias matching existing callers.
#[inline]
pub fn frustum_planes_from_view_proj(m: &[f32; 16]) -> Option<[[f32; 4]; 6]> {
    extract_frustum_planes(m)
}

/// Tests whether a local-space AABB transformed by a column-major `model` matrix intersects (or
/// touches) the six inward-pointing frustum planes. Non-finite transforms conservatively return
/// `true` so unusual content is never falsely culled.
#[inline]
pub fn aabb_intersects_frustum(
    bounds_min: [f32; 3],
    bounds_max: [f32; 3],
    model: &[f32; 16],
    planes: &[[f32; 4]; 6],
) -> bool {
    if !model.iter().all(|v| v.is_finite()) {
        return true;
    }
    let lc = [
        0.5 * (bounds_min[0] + bounds_max[0]),
        0.5 * (bounds_min[1] + bounds_max[1]),
        0.5 * (bounds_min[2] + bounds_max[2]),
    ];
    let le = [
        0.5 * (bounds_max[0] - bounds_min[0]),
        0.5 * (bounds_max[1] - bounds_min[1]),
        0.5 * (bounds_max[2] - bounds_min[2]),
    ];
    let wc = [
        model[0] * lc[0] + model[4] * lc[1] + model[8] * lc[2] + model[12],
        model[1] * lc[0] + model[5] * lc[1] + model[9] * lc[2] + model[13],
        model[2] * lc[0] + model[6] * lc[1] + model[10] * lc[2] + model[14],
    ];
    let we = [
        model[0].abs() * le[0] + model[4].abs() * le[1] + model[8].abs() * le[2],
        model[1].abs() * le[0] + model[5].abs() * le[1] + model[9].abs() * le[2],
        model[2].abs() * le[0] + model[6].abs() * le[1] + model[10].abs() * le[2],
    ];
    for p in planes {
        let dist = p[0] * wc[0] + p[1] * wc[1] + p[2] * wc[2] + p[3];
        let radius = p[0].abs() * we[0] + p[1].abs() * we[1] + p[2].abs() * we[2];
        if dist + radius < 0.0 {
            return false;
        }
    }
    true
}

/// Returns `true` when the transformed local-space AABB lies completely outside the frustum.
#[inline]
pub fn aabb_outside_frustum(
    bounds_min: [f32; 3],
    bounds_max: [f32; 3],
    model: &[f32; 16],
    planes: &[[f32; 4]; 6],
) -> bool {
    !aabb_intersects_frustum(bounds_min, bounds_max, model, planes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identity_with_translation(x: f32, y: f32, z: f32) -> [f32; 16] {
        [
            1.0, 0.0, 0.0, 0.0, //
            0.0, 1.0, 0.0, 0.0, //
            0.0, 0.0, 1.0, 0.0, //
            x, y, z, 1.0,
        ]
    }

    #[test]
    fn frustum_culling_accepts_inside_and_rejects_outside() {
        // Simple orthographic VP mapping [-10, 10] x [-10, 10] x [0, 20] into NDC [-1,1]^2 x [0,1].
        let vp = [
            0.1, 0.0, 0.0, 0.0, //
            0.0, 0.1, 0.0, 0.0, //
            0.0, 0.0, 0.05, 0.0, //
            0.0, 0.0, 0.0, 1.0,
        ];
        let planes = extract_frustum_planes(&vp).expect("finite VP");
        let bmin = [-0.5, -0.5, -0.5];
        let bmax = [0.5, 0.5, 0.5];

        assert!(!aabb_outside_frustum(
            bmin,
            bmax,
            &identity_with_translation(0.0, 0.0, 5.0),
            &planes
        ));
        assert!(aabb_outside_frustum(
            bmin,
            bmax,
            &identity_with_translation(25.0, 0.0, 5.0),
            &planes
        ));
        assert!(aabb_outside_frustum(
            bmin,
            bmax,
            &identity_with_translation(0.0, 0.0, -5.0),
            &planes
        ));
        // Non-finite model matrix must never be falsely culled.
        let mut nan_model = identity_with_translation(0.0, 0.0, 5.0);
        nan_model[12] = f32::NAN;
        assert!(!aabb_outside_frustum(bmin, bmax, &nan_model, &planes));
    }

    #[test]
    fn compute_bounds_skips_nan_vertices() {
        let verts = [
            MobileVertex {
                position: [f32::NAN, 0.0, 0.0],
                ..Default::default()
            },
            MobileVertex {
                position: [-2.0, 1.0, 3.0],
                ..Default::default()
            },
            MobileVertex {
                position: [4.0, -1.0, 5.0],
                ..Default::default()
            },
        ];
        let (min, max) = compute_mesh_bounds(&verts).expect("finite vertices present");
        assert_eq!(min, [-2.0, -1.0, 3.0]);
        assert_eq!(max, [4.0, 1.0, 5.0]);
    }
}
