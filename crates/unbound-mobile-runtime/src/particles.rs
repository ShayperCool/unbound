//! Shared dynamic particle/trail/line-strip vertex packing utilities for mobile renderers.

use crate::render_state::{MobileVertex, VERTEX_FLOATS};

/// Appends a single `MobileVertex` into an interleaved 12-float (`VERTEX_FLOATS`) scratch buffer.
#[inline]
pub fn push_vertex_floats(dst: &mut Vec<f32>, v: &MobileVertex) {
    dst.extend_from_slice(&v.position);
    dst.extend_from_slice(&v.normal);
    dst.extend_from_slice(&v.uv);
    dst.extend_from_slice(&v.color);
}

/// Packs raw per-vertex particle/line arrays (`positions`, `uvs`, `colors`, optional `normals`)
/// into a reusable `Vec<MobileVertex>` without extra intermediate allocations.
pub fn pack_dynamic_vertices(
    positions: &[[f32; 3]],
    normals: Option<&[[f32; 3]]>,
    uvs: Option<&[[f32; 2]]>,
    colors: Option<&[[f32; 4]]>,
    out: &mut Vec<MobileVertex>,
) {
    out.clear();
    out.reserve(positions.len());
    for (i, &pos) in positions.iter().enumerate() {
        let normal = normals
            .and_then(|n| n.get(i))
            .copied()
            .unwrap_or([0.0, 0.0, -1.0]);
        let uv = uvs.and_then(|u| u.get(i)).copied().unwrap_or([0.0, 0.0]);
        let color = colors
            .and_then(|c| c.get(i))
            .copied()
            .unwrap_or([1.0, 1.0, 1.0, 1.0]);
        out.push(MobileVertex {
            position: pos,
            normal,
            uv,
            color,
        });
    }
}

/// Converts a slice of `MobileVertex` into an interleaved 12-float buffer inside `out`.
pub fn pack_vertices_to_floats(vertices: &[MobileVertex], out: &mut Vec<f32>) {
    out.clear();
    out.reserve(vertices.len() * VERTEX_FLOATS);
    for v in vertices {
        push_vertex_floats(out, v);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pack_dynamic_vertices_fills_defaults_when_optional_channels_absent() {
        let pos = [[1.0, 2.0, 3.0], [4.0, 5.0, 6.0]];
        let mut verts = Vec::new();
        pack_dynamic_vertices(&pos, None, None, None, &mut verts);
        assert_eq!(verts.len(), 2);
        assert_eq!(verts[0].normal, [0.0, 0.0, -1.0]);
        assert_eq!(verts[1].color, [1.0, 1.0, 1.0, 1.0]);
        let mut floats = Vec::new();
        pack_vertices_to_floats(&verts, &mut floats);
        assert_eq!(floats.len(), 2 * VERTEX_FLOATS);
    }
}
