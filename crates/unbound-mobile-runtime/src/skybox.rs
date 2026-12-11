//! Shared inward-facing unit skybox cube geometry and model-matrix helper used by both Android
//! and iOS mobile renderers (eliminating duplicated skybox cube construction in C# bridges).

use crate::render_state::{MobileVertex, VERTEX_FLOATS};

pub const SKYBOX_CUBE_VERTEX_COUNT: usize = 24;
pub const SKYBOX_CUBE_INDEX_COUNT: usize = 36;

/// Builds the 24 inward-facing unit skybox cube vertices (6 faces: +Z Front, -Z Back, +X Left,
/// -X Right, +Y Up, -Y Down) with radial corner normals (`normal = position`) for procedural and
/// panoramic skybox ray directions and per-face UVs in `[0, 1]`.
pub fn build_skybox_cube_vertices() -> [MobileVertex; SKYBOX_CUBE_VERTEX_COUNT] {
    const FACES: [[[f32; 3]; 4]; 6] = [
        // +Z (Front)
        [
            [-1.0, -1.0, 1.0],
            [1.0, -1.0, 1.0],
            [1.0, 1.0, 1.0],
            [-1.0, 1.0, 1.0],
        ],
        // -Z (Back)
        [
            [1.0, -1.0, -1.0],
            [-1.0, -1.0, -1.0],
            [-1.0, 1.0, -1.0],
            [1.0, 1.0, -1.0],
        ],
        // +X (Left)
        [
            [1.0, -1.0, 1.0],
            [1.0, -1.0, -1.0],
            [1.0, 1.0, -1.0],
            [1.0, 1.0, 1.0],
        ],
        // -X (Right)
        [
            [-1.0, -1.0, -1.0],
            [-1.0, -1.0, 1.0],
            [-1.0, 1.0, 1.0],
            [-1.0, 1.0, -1.0],
        ],
        // +Y (Up)
        [
            [-1.0, 1.0, 1.0],
            [1.0, 1.0, 1.0],
            [1.0, 1.0, -1.0],
            [-1.0, 1.0, -1.0],
        ],
        // -Y (Down)
        [
            [-1.0, -1.0, -1.0],
            [1.0, -1.0, -1.0],
            [1.0, -1.0, 1.0],
            [-1.0, -1.0, 1.0],
        ],
    ];
    const UVS: [[f32; 2]; 4] = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];

    let mut out = [MobileVertex::default(); SKYBOX_CUBE_VERTEX_COUNT];
    for (face_idx, corners) in FACES.iter().enumerate() {
        for corner in 0..4 {
            out[face_idx * 4 + corner] = MobileVertex {
                position: corners[corner],
                normal: corners[corner],
                uv: UVS[corner],
                color: [1.0, 1.0, 1.0, 1.0],
            };
        }
    }
    out
}

/// Builds the 24 inward-facing unit skybox cube vertices as a flat 12-float interleaved buffer.
pub fn build_skybox_cube_floats() -> Vec<f32> {
    let verts = build_skybox_cube_vertices();
    let mut out = Vec::with_capacity(SKYBOX_CUBE_VERTEX_COUNT * VERTEX_FLOATS);
    for v in &verts {
        out.extend_from_slice(&v.position);
        out.extend_from_slice(&v.normal);
        out.extend_from_slice(&v.uv);
        out.extend_from_slice(&v.color);
    }
    out
}

/// Single-face inward-facing triangle indices for a 4-vertex skybox face quad.
pub const SKYBOX_FACE_INDICES: [u32; 6] = [0, 2, 1, 0, 3, 2];

/// Builds the 36 inward-facing triangle indices for all 6 faces of the skybox cube (6 per face).
pub fn build_skybox_cube_indices() -> [u32; SKYBOX_CUBE_INDEX_COUNT] {
    let mut idx = [0u32; SKYBOX_CUBE_INDEX_COUNT];
    for face in 0..6u32 {
        let base = face * 4;
        let o = (face * 6) as usize;
        idx[o] = base;
        idx[o + 1] = base + 2;
        idx[o + 2] = base + 1;
        idx[o + 3] = base;
        idx[o + 4] = base + 3;
        idx[o + 5] = base + 2;
    }
    idx
}

/// Builds a column-major model matrix centered on `cam_pos` with uniform `scale` for rendering a
/// camera-following skybox cube.
#[inline]
pub fn skybox_model_matrix(cam_pos: [f32; 3], scale: f32) -> [f32; 16] {
    [
        scale, 0.0, 0.0, 0.0, //
        0.0, scale, 0.0, 0.0, //
        0.0, 0.0, scale, 0.0, //
        cam_pos[0], cam_pos[1], cam_pos[2], 1.0,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skybox_cube_has_valid_faces_and_indices() {
        let verts = build_skybox_cube_vertices();
        let floats = build_skybox_cube_floats();
        let indices = build_skybox_cube_indices();
        assert_eq!(verts.len(), 24);
        assert_eq!(floats.len(), 24 * VERTEX_FLOATS);
        assert_eq!(indices.len(), 36);
        assert!(indices.iter().all(|&i| (i as usize) < verts.len()));
        // Face 0 (+Z) corners all have z == +1.
        for v in &verts[0..4] {
            assert_eq!(v.position[2], 1.0);
        }
    }
}
