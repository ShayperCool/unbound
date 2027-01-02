use crate::protocol::owned;
use bytemuck::{Pod, Zeroable};
use std::ops::Deref;
use std::sync::Arc;

/// Compact split vertex streams stored in up to 7 contiguous 16-byte-aligned sections inside a
/// single mesh vertex buffer (`Pos`, optional `Uv0`, `NormalTangent`, `Color` [Float32x4 or
/// Unorm8x4], `Uv1`, `Uv2`, `Uv3`) plus optional `Extra` (`UV4..7`). Absent optional streams are
/// omitted from the mesh's GPU buffer (0 B/vert) and bind shared default buffers or alias a lower
/// UV section in hardware.
pub const VERTEX_STREAM_POS: u8 = 1 << 0;
pub const VERTEX_STREAM_UV0: u8 = 1 << 1;
pub const VERTEX_STREAM_NT: u8 = 1 << 2;
pub const VERTEX_STREAM_COLOR: u8 = 1 << 3;
pub const VERTEX_STREAM_UV1: u8 = 1 << 4;
pub const VERTEX_STREAM_UV2: u8 = 1 << 5;
pub const VERTEX_STREAM_UV3: u8 = 1 << 6;
pub const VERTEX_STREAM_EXTRA: u8 = 1 << 7;
pub const VERTEX_STREAM_BASE_ALL: u8 = VERTEX_STREAM_POS
    | VERTEX_STREAM_UV0
    | VERTEX_STREAM_NT
    | VERTEX_STREAM_COLOR
    | VERTEX_STREAM_UV1
    | VERTEX_STREAM_UV2
    | VERTEX_STREAM_UV3;

pub use crate::protocol::{
    ColorVertex, ExtraVertex, NormalTangentVertex, PositionVertex, SECTION_ABSENT, Uv0Vertex,
    VertexSections,
};

pub const POS_VERTEX_ATTRIBUTES: [wgpu::VertexAttribute; 1] = wgpu::vertex_attr_array![
    0 => Float32x3,
];
pub const UV0_VERTEX_ATTRIBUTES: [wgpu::VertexAttribute; 1] = wgpu::vertex_attr_array![
    4 => Float32x4,
];
pub const NT_VERTEX_ATTRIBUTES: [wgpu::VertexAttribute; 2] = wgpu::vertex_attr_array![
    1 => Float32x3,
    2 => Float32x4,
];
pub const COLOR_VERTEX_ATTRIBUTES: [wgpu::VertexAttribute; 1] = wgpu::vertex_attr_array![
    3 => Float32x4,
];
pub const COLOR_UNORM8_VERTEX_ATTRIBUTES: [wgpu::VertexAttribute; 1] = wgpu::vertex_attr_array![
    3 => Unorm8x4,
];
pub const UV1_VERTEX_ATTRIBUTES: [wgpu::VertexAttribute; 1] = wgpu::vertex_attr_array![
    5 => Float32x4,
];
pub const UV2_VERTEX_ATTRIBUTES: [wgpu::VertexAttribute; 1] = wgpu::vertex_attr_array![
    6 => Float32x4,
];
pub const UV3_VERTEX_ATTRIBUTES: [wgpu::VertexAttribute; 1] = wgpu::vertex_attr_array![
    7 => Float32x4,
];

pub fn pos_vertex_layout() -> wgpu::VertexBufferLayout<'static> {
    wgpu::VertexBufferLayout {
        array_stride: size_of::<PositionVertex>() as u64,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &POS_VERTEX_ATTRIBUTES,
    }
}

pub fn uv0_vertex_layout() -> wgpu::VertexBufferLayout<'static> {
    wgpu::VertexBufferLayout {
        array_stride: size_of::<Uv0Vertex>() as u64,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &UV0_VERTEX_ATTRIBUTES,
    }
}

pub fn nt_vertex_layout() -> wgpu::VertexBufferLayout<'static> {
    wgpu::VertexBufferLayout {
        array_stride: size_of::<NormalTangentVertex>() as u64,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &NT_VERTEX_ATTRIBUTES,
    }
}

pub fn color_vertex_layout() -> wgpu::VertexBufferLayout<'static> {
    wgpu::VertexBufferLayout {
        array_stride: size_of::<ColorVertex>() as u64,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &COLOR_VERTEX_ATTRIBUTES,
    }
}

pub fn color_unorm8_vertex_layout() -> wgpu::VertexBufferLayout<'static> {
    wgpu::VertexBufferLayout {
        array_stride: 4,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &COLOR_UNORM8_VERTEX_ATTRIBUTES,
    }
}

pub fn uv1_vertex_layout() -> wgpu::VertexBufferLayout<'static> {
    wgpu::VertexBufferLayout {
        array_stride: size_of::<Uv0Vertex>() as u64,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &UV1_VERTEX_ATTRIBUTES,
    }
}

pub fn uv2_vertex_layout() -> wgpu::VertexBufferLayout<'static> {
    wgpu::VertexBufferLayout {
        array_stride: size_of::<Uv0Vertex>() as u64,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &UV2_VERTEX_ATTRIBUTES,
    }
}

pub fn uv3_vertex_layout() -> wgpu::VertexBufferLayout<'static> {
    wgpu::VertexBufferLayout {
        array_stride: size_of::<Uv0Vertex>() as u64,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &UV3_VERTEX_ATTRIBUTES,
    }
}

/// The one vertex layout every mesh is uploaded with (`VertexIn` in unity.wgsl).
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct Vertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub tangent: [f32; 4],
    pub color: [f32; 4],
    pub uv: [[f32; 4]; 4],
}

pub const EXTRA_VERTEX_ATTRIBUTES: [wgpu::VertexAttribute; 4] = wgpu::vertex_attr_array![
    8 => Float32x4,
    9 => Float32x4,
    10 => Float32x4,
    11 => Float32x4,
];

pub fn extra_vertex_layout() -> wgpu::VertexBufferLayout<'static> {
    wgpu::VertexBufferLayout {
        array_stride: size_of::<ExtraVertex>() as u64,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &EXTRA_VERTEX_ATTRIBUTES,
    }
}

/// A mesh's channels 4..7, interleaved; none when it has none of them.
pub fn build_extra(mesh: &owned::Mesh) -> Option<Vec<ExtraVertex>> {
    if mesh.uv[4..].iter().all(Vec::is_empty) {
        return None;
    }
    let n = mesh.positions.len();
    let mut extra = vec![ExtraVertex::zeroed(); n];
    for (i, v) in extra.iter_mut().enumerate() {
        for (k, out) in v.uv.iter_mut().enumerate() {
            if let Some(u) = mesh.uv[4 + k].get(i) {
                *out = [u.x, u.y, u.z, u.w];
            }
        }
    }
    Some(extra)
}

/// Unity's `MeshTopology`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Topology {
    Triangles,
    Lines,
    LineStrip,
    Points,
}

impl Topology {
    pub fn wgpu(self) -> wgpu::PrimitiveTopology {
        match self {
            Topology::Triangles => wgpu::PrimitiveTopology::TriangleList,
            Topology::Lines => wgpu::PrimitiveTopology::LineList,
            Topology::LineStrip => wgpu::PrimitiveTopology::LineStrip,
            Topology::Points => wgpu::PrimitiveTopology::PointList,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct SubMesh {
    pub start: u32,
    pub count: u32,
    /// Raw 4-vertex quad indices appended after the triangulated index stream for `MeshTopology.Quads`
    /// submeshes, used when a 4-control-point tessellation shader draws the submesh as patches.
    pub quad_start: u32,
    pub quad_count: u32,
    pub base_vertex: i32,
    pub topology: Topology,
}

/// Computes the 8-bit `VERTEX_STREAM_*` mask of vertex attribute streams present in `sections`
/// and optional `extra` buffer, for O(1) missing-stream checks on the draw hot path.
#[inline]
pub fn compute_present_stream_mask(sections: &VertexSections, has_extra: bool) -> u8 {
    let mut mask = VERTEX_STREAM_POS;
    if sections.uv0_offset != SECTION_ABSENT {
        mask |= VERTEX_STREAM_UV0;
    }
    if sections.nt_offset != SECTION_ABSENT {
        mask |= VERTEX_STREAM_NT;
    }
    if sections.color_offset != SECTION_ABSENT {
        mask |= VERTEX_STREAM_COLOR;
    }
    if sections.uv1_offset != SECTION_ABSENT {
        mask |= VERTEX_STREAM_UV1;
    }
    if sections.uv2_offset != SECTION_ABSENT {
        mask |= VERTEX_STREAM_UV2;
    }
    if sections.uv3_offset != SECTION_ABSENT {
        mask |= VERTEX_STREAM_UV3;
    }
    if has_extra {
        mask |= VERTEX_STREAM_EXTRA;
    }
    mask
}

/// Immutable GPU buffer bundle for one mesh version, shared via `Arc` between `GpuMesh` and
/// every `PlannedDraw` referencing it (1 atomic refcount instead of cloning 2–3 `wgpu::Buffer`
/// handles and copying 72 B of `VertexSections` per draw).
#[derive(Clone)]
pub struct GpuMeshBuffers {
    pub vertex: wgpu::Buffer,
    /// Section offsets of the 7 split SoA attribute streams inside `vertex`.
    pub sections: VertexSections,
    /// Bitmask of `VERTEX_STREAM_*` streams present in `vertex`/`extra`.
    pub present_stream_mask: u8,
    /// Channels 4..7 (`ExtraVertex`), when the mesh has them.
    pub extra: Option<wgpu::Buffer>,
    pub index: wgpu::Buffer,
    pub index_format: wgpu::IndexFormat,
}

impl GpuMeshBuffers {
    #[inline]
    pub fn new(
        vertex: wgpu::Buffer,
        sections: VertexSections,
        extra: Option<wgpu::Buffer>,
        index: wgpu::Buffer,
        index_format: wgpu::IndexFormat,
    ) -> Self {
        let present_stream_mask = compute_present_stream_mask(&sections, extra.is_some());
        Self {
            vertex,
            sections,
            present_stream_mask,
            extra,
            index,
            index_format,
        }
    }
}

/// Static geometry classification for submesh 0 used by direct-to-swapchain planning to detect
/// guaranteed fullscreen opaque overwrites (`URP FinalBlitPass`, `Graphics.Blit`, NDC blit quads)
/// in O(1) without re-inspecting vertex/index buffers on every frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FullscreenMeshCoverage {
    /// Not a guaranteed fullscreen primitive.
    None,
    /// 3-vertex all-zero stand-in triangle (`CommandBuffer.DrawProcedural` / URP `Blitter.DrawTriangle`)
    /// whose vertex shader generates clip-space positions from `SV_VertexID`.
    ProceduralTriangle3,
    /// 1 triangle or convex 2-triangle quad covering clip-space NDC `[-1, 1] x [-1, 1]` with
    /// finite `z` bounds in `[-1, 1]` (also a superset of `[0, 1] x [0, 1]`).
    ClipNdc { z_min: f32, z_max: f32 },
    /// 1 triangle or convex 2-triangle quad covering `[0, 1] x [0, 1]` with finite `z` bounds
    /// (e.g. `Graphics.Blit` unit quad under `Matrix4x4.Ortho(0, 1, 0, 1, ...)`).
    UnitQuad01 { z_min: f32, z_max: f32 },
}

pub struct GpuMesh {
    pub buffers: Arc<GpuMeshBuffers>,
    pub submeshes: Vec<SubMesh>,
    /// True when every vertex position is `(0, 0, 0)` (e.g. procedural stand-in meshes used by
    /// `CommandBuffer.DrawProcedural` / URP `Blitter`, which generate clip positions from
    /// `SV_VertexID`).
    pub all_positions_zero: bool,
    /// Precomputed fullscreen coverage classification of submesh 0.
    pub fullscreen_coverage: FullscreenMeshCoverage,
    /// Non-zero tag identifying a monotonic prefix-invariant index pattern (e.g. canonical quads
    /// or single-source particle meshes) currently stored in `index[0..uploaded_index_count]`.
    pub index_pattern_tag: u64,
    /// Number of valid indices uploaded into `index` under `index_pattern_tag`.
    pub uploaded_index_count: u32,
}

/// Classifies whether `submeshes[0]` of an uploaded mesh is a guaranteed fullscreen primitive.
pub fn classify_fullscreen_mesh(
    positions: &[crate::protocol::Vector3],
    indices: &[u32],
    submeshes: &[SubMesh],
    all_positions_zero: bool,
) -> FullscreenMeshCoverage {
    let Some(sub) = submeshes.first() else {
        return FullscreenMeshCoverage::None;
    };
    if sub.topology != Topology::Triangles
        || sub.base_vertex != 0
        || (sub.count != 3 && sub.count != 6)
    {
        return FullscreenMeshCoverage::None;
    }
    let start = sub.start as usize;
    let end = start.saturating_add(sub.count as usize);
    let Some(idx_slice) = indices.get(start..end) else {
        return FullscreenMeshCoverage::None;
    };
    let mut idx = [0u32; 6];
    idx[..idx_slice.len()].copy_from_slice(idx_slice);
    classify_fullscreen_indexed(
        positions.len(),
        &idx[..idx_slice.len()],
        all_positions_zero,
        |i| {
            let p = positions[i];
            [p.x, p.y, p.z]
        },
    )
}

/// Classifies whether a [`owned::PrepackedMesh`] is a guaranteed fullscreen primitive.
pub fn classify_fullscreen_prepacked(mesh: &owned::PrepackedMesh) -> FullscreenMeshCoverage {
    if mesh.indices_unchanged || (mesh.index_count != 3 && mesh.index_count != 6) {
        return FullscreenMeshCoverage::None;
    }
    let count = mesh.index_count as usize;
    let vcount = mesh.sections.vertices as usize;
    let pos_bytes = vcount.saturating_mul(size_of::<PositionVertex>());
    if mesh.vertex_bytes.len() < pos_bytes {
        return FullscreenMeshCoverage::None;
    }
    let mut idx = [0u32; 6];
    if mesh.index_is_u16 {
        if mesh.indices_u16.len() < count {
            return FullscreenMeshCoverage::None;
        }
        for (dst, &src) in idx.iter_mut().zip(&mesh.indices_u16[..count]) {
            *dst = u32::from(src);
        }
    } else {
        if mesh.indices.len() < count {
            return FullscreenMeshCoverage::None;
        }
        idx[..count].copy_from_slice(&mesh.indices[..count]);
    }
    let positions: &[PositionVertex] = bytemuck::cast_slice(&mesh.vertex_bytes[..pos_bytes]);
    classify_fullscreen_indexed(vcount, &idx[..count], mesh.all_positions_zero, |i| {
        positions[i].position
    })
}

fn classify_fullscreen_indexed(
    vertex_count: usize,
    indices: &[u32],
    all_positions_zero: bool,
    mut pos_at: impl FnMut(usize) -> [f32; 3],
) -> FullscreenMeshCoverage {
    let count = indices.len();
    if count != 3 && count != 6 {
        return FullscreenMeshCoverage::None;
    }
    for &i in indices {
        if i as usize >= vertex_count {
            return FullscreenMeshCoverage::None;
        }
    }
    if all_positions_zero {
        if vertex_count == 3
            && count == 3
            && indices[0] != indices[1]
            && indices[1] != indices[2]
            && indices[0] != indices[2]
        {
            return FullscreenMeshCoverage::ProceduralTriangle3;
        }
        return FullscreenMeshCoverage::None;
    }

    let mut pts = [[0.0f32; 2]; 6];
    let mut z_min = f32::INFINITY;
    let mut z_max = f32::NEG_INFINITY;
    for (slot, &i) in indices.iter().enumerate() {
        let p = pos_at(i as usize);
        if !p[0].is_finite() || !p[1].is_finite() || !p[2].is_finite() {
            return FullscreenMeshCoverage::None;
        }
        z_min = z_min.min(p[2]);
        z_max = z_max.max(p[2]);
        pts[slot] = [p[0], p[1]];
    }
    let slice = &pts[..count];
    if z_min >= -1.0 && z_max <= 1.0 && covers_box_2d(slice, -1.0, 1.0) {
        FullscreenMeshCoverage::ClipNdc { z_min, z_max }
    } else if covers_box_2d(slice, 0.0, 1.0) {
        FullscreenMeshCoverage::UnitQuad01 { z_min, z_max }
    } else {
        FullscreenMeshCoverage::None
    }
}

#[inline]
fn cross_2d(a: [f32; 2], b: [f32; 2], c: [f32; 2]) -> f32 {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}

#[inline]
fn near_2d(a: [f32; 2], b: [f32; 2]) -> bool {
    (a[0] - b[0]).abs() <= 1e-5 && (a[1] - b[1]).abs() <= 1e-5
}

fn convex_poly_covers_box(poly: &[[f32; 2]], min_xy: f32, max_xy: f32) -> bool {
    let n = poly.len();
    debug_assert!(n == 3 || n == 4);
    let mut sign = 0.0f32;
    for i in 0..n {
        let c = cross_2d(poly[i], poly[(i + 1) % n], poly[(i + 2) % n]);
        if !c.is_finite() || c.abs() <= 1e-6 {
            return false;
        }
        let s = c.signum();
        if sign == 0.0 {
            sign = s;
        } else if s != sign {
            return false;
        }
    }
    let corners = [
        [min_xy, min_xy],
        [max_xy, min_xy],
        [max_xy, max_xy],
        [min_xy, max_xy],
    ];
    for corner in corners {
        for i in 0..n {
            if cross_2d(poly[i], poly[(i + 1) % n], corner) * sign < -1e-5 {
                return false;
            }
        }
    }
    true
}

fn covers_box_2d(pts: &[[f32; 2]], min_xy: f32, max_xy: f32) -> bool {
    if pts.len() == 3 {
        return convex_poly_covers_box(pts, min_xy, max_xy);
    }
    if pts.len() != 6 {
        return false;
    }
    let t0 = &pts[0..3];
    let t1 = &pts[3..6];
    if convex_poly_covers_box(t0, min_xy, max_xy) || convex_poly_covers_box(t1, min_xy, max_xy) {
        return true;
    }
    // Check whether the two triangles share a full diagonal edge and form a convex quad covering
    // `[min_xy, max_xy]^2` with no gap along the diagonal.
    for i0 in 0..3 {
        for i1 in (i0 + 1)..3 {
            let u = t0[i0];
            let v = t0[i1];
            let w0 = t0[3 - i0 - i1];
            for j0 in 0..3 {
                if !near_2d(u, t1[j0]) {
                    continue;
                }
                for j1 in 0..3 {
                    if j1 == j0 || !near_2d(v, t1[j1]) {
                        continue;
                    }
                    let w1 = t1[3 - j0 - j1];
                    let o0 = cross_2d(u, v, w0);
                    let o1 = cross_2d(u, v, w1);
                    if !o0.is_finite()
                        || !o1.is_finite()
                        || o0.abs() <= 1e-6
                        || o1.abs() <= 1e-6
                        || o0 * o1 >= 0.0
                    {
                        continue;
                    }
                    let quad = [u, w0, v, w1];
                    if convex_poly_covers_box(&quad, min_xy, max_xy) {
                        return true;
                    }
                }
            }
        }
    }
    false
}

impl Deref for GpuMesh {
    type Target = GpuMeshBuffers;

    #[inline]
    fn deref(&self) -> &Self::Target {
        &self.buffers
    }
}

/// Packs a mesh's vertices into 4 contiguous SoA attribute sections inside `out_bytes`
/// (`Position`, `Uv0`, `NormalTangent`, `ColorUv123`) and rewrites its submeshes' indices.
/// Packs `positions` into Section 0 (`PositionVertex`, 12 B/vert) of `out`.
pub fn write_positions_section(positions: &[crate::protocol::Vector3], out: &mut [u8]) {
    const _: () = assert!(size_of::<crate::protocol::Vector3>() == size_of::<PositionVertex>());
    const _: () = assert!(align_of::<crate::protocol::Vector3>() == align_of::<PositionVertex>());
    // SAFETY: `Vector3` is `#[repr(C)] { x: f32, y: f32, z: f32 }`, layout-identical to `PositionVertex`.
    let src_bytes: &[u8] = unsafe {
        std::slice::from_raw_parts(
            positions.as_ptr().cast::<u8>(),
            std::mem::size_of_val(positions),
        )
    };
    out[..src_bytes.len()].copy_from_slice(src_bytes);
}

/// Packs raw `normals` and `tangents` into Section 2 (`NormalTangentVertex`, 28 B/vert) of `out`.
pub fn write_normal_tangent_section_raw(
    n: usize,
    normals: &[[f32; 3]],
    tangents: &[[f32; 4]],
    out: &mut [u8],
) {
    let nt_dst: &mut [NormalTangentVertex] = bytemuck::cast_slice_mut(out);
    if normals.len() >= n && tangents.len() >= n {
        for ((dst, nm), tg) in nt_dst.iter_mut().zip(normals).zip(tangents) {
            dst.normal = *nm;
            dst.tangent = *tg;
        }
    } else {
        for (i, dst) in nt_dst.iter_mut().enumerate() {
            dst.normal = normals.get(i).copied().unwrap_or([0.0, 0.0, -1.0]);
            dst.tangent = tangents.get(i).copied().unwrap_or([1.0, 0.0, 0.0, 1.0]);
        }
    }
}

/// Packs `normals` and `tangents` into Section 2 (`NormalTangentVertex`, 28 B/vert) of `out`.
pub fn write_normal_tangent_section(
    n: usize,
    normals: &[crate::protocol::Vector3],
    tangents: &[crate::protocol::Vector4],
    out: &mut [u8],
) {
    const _: () = assert!(size_of::<crate::protocol::Vector3>() == size_of::<[f32; 3]>());
    const _: () = assert!(align_of::<crate::protocol::Vector3>() == align_of::<[f32; 3]>());
    const _: () = assert!(size_of::<crate::protocol::Vector4>() == size_of::<[f32; 4]>());
    const _: () = assert!(align_of::<crate::protocol::Vector4>() == align_of::<[f32; 4]>());
    // SAFETY: `Vector3`/`Vector4` are `#[repr(C)]` f32 tuples layout-identical to `[f32; 3]`/`[f32; 4]`.
    let raw_normals: &[[f32; 3]] =
        unsafe { std::slice::from_raw_parts(normals.as_ptr().cast::<[f32; 3]>(), normals.len()) };
    let raw_tangents: &[[f32; 4]] =
        unsafe { std::slice::from_raw_parts(tangents.as_ptr().cast::<[f32; 4]>(), tangents.len()) };
    write_normal_tangent_section_raw(n, raw_normals, raw_tangents, out);
}

/// Packs `mesh`'s present split SoA attribute sections (`Position` + present optional `Uv0`,
/// `NormalTangent`, `Color`, `Uv1..3`) directly into `out_bytes[..sections.total_bytes]`.
/// Callers can point `out_bytes` straight at a `mapped_at_creation` `wgpu::Buffer` slice to
/// avoid an intermediate scratch buffer and full-mesh copy.
pub fn write_mesh_soa_into(mesh: &owned::Mesh, sections: VertexSections, out_bytes: &mut [u8]) {
    let n = mesh.positions.len();
    let total = sections.total_bytes as usize;
    let out_bytes = &mut out_bytes[..total];

    if n == 0 {
        out_bytes.fill(0);
        return;
    }

    let sources: [Option<usize>; 4] =
        std::array::from_fn(|channel| (0..=channel).rev().find(|&c| !mesh.uv[c].is_empty()));

    // Section 0: Position (12 B/vert)
    let pos_bytes = n * size_of::<PositionVertex>();
    write_positions_section(&mesh.positions, &mut out_bytes[..pos_bytes]);
    let mut cursor = pos_bytes;

    let write_uv_section =
        |bytes: &mut [u8], cursor: &mut usize, offset: u64, src_ch: Option<usize>| {
            const _: () = assert!(size_of::<crate::protocol::Vector4>() == size_of::<Uv0Vertex>());
            const _: () =
                assert!(align_of::<crate::protocol::Vector4>() == align_of::<Uv0Vertex>());
            let start = offset as usize;
            bytes[*cursor..start].fill(0);
            let end = start + n * size_of::<Uv0Vertex>();
            if let Some(ch) = src_ch {
                let src = &mesh.uv[ch];
                let copy_n = src.len().min(n);
                let copy_bytes = copy_n * size_of::<Uv0Vertex>();
                // SAFETY: `Vector4` is `#[repr(C)] { x, y, z, w: f32 }`, layout-identical to `Uv0Vertex`.
                let src_bytes: &[u8] =
                    unsafe { std::slice::from_raw_parts(src.as_ptr().cast::<u8>(), copy_bytes) };
                bytes[start..start + copy_bytes].copy_from_slice(src_bytes);
                if copy_n < n {
                    bytes[start + copy_bytes..end].fill(0);
                }
            } else {
                bytes[start..end].fill(0);
            }
            *cursor = end;
        };

    // Section 1: UV0 (16 B/vert, optional)
    if sections.has_uv0() {
        write_uv_section(out_bytes, &mut cursor, sections.uv0_offset, sources[0]);
    }

    // Section 2: Normal + Tangent (28 B/vert, optional)
    if sections.has_nt() {
        let nt_start = sections.nt_offset as usize;
        out_bytes[cursor..nt_start].fill(0);
        let nt_end = nt_start + n * size_of::<NormalTangentVertex>();
        write_normal_tangent_section(
            n,
            &mesh.normals,
            &mesh.tangents,
            &mut out_bytes[nt_start..nt_end],
        );
        cursor = nt_end;
    }

    // Section 3: Color (16 B/vert, optional)
    if sections.has_color() {
        const _: () = assert!(size_of::<crate::protocol::Vector4>() == size_of::<ColorVertex>());
        const _: () = assert!(align_of::<crate::protocol::Vector4>() == align_of::<ColorVertex>());
        let color_start = sections.color_offset as usize;
        out_bytes[cursor..color_start].fill(0);
        let color_end = color_start + n * size_of::<ColorVertex>();
        let color_dst: &mut [ColorVertex] =
            bytemuck::cast_slice_mut(&mut out_bytes[color_start..color_end]);
        if mesh.colors.len() >= n {
            // SAFETY: `Vector4` is layout-identical to `ColorVertex`.
            let src_bytes: &[u8] = unsafe {
                std::slice::from_raw_parts(
                    mesh.colors.as_ptr().cast::<u8>(),
                    n * size_of::<ColorVertex>(),
                )
            };
            out_bytes[color_start..color_end].copy_from_slice(src_bytes);
        } else if mesh.colors.is_empty() {
            color_dst.fill(ColorVertex { color: [1.0; 4] });
        } else {
            for (i, dst) in color_dst.iter_mut().enumerate() {
                dst.color = mesh
                    .colors
                    .get(i)
                    .map_or([1.0; 4], |c| [c.x, c.y, c.z, c.w]);
            }
        }
        cursor = color_end;
    }

    // Sections 4..6: UV1..UV3 (16 B/vert each, only when present as a distinct section)
    if sections.has_own_uv1() {
        write_uv_section(out_bytes, &mut cursor, sections.uv1_offset, sources[1]);
    }
    if sections.has_own_uv2() {
        write_uv_section(out_bytes, &mut cursor, sections.uv2_offset, sources[2]);
    }
    if sections.has_own_uv3() {
        write_uv_section(out_bytes, &mut cursor, sections.uv3_offset, sources[3]);
    }
    out_bytes[cursor..total].fill(0);
}

/// Streams `mesh`'s present split SoA attribute sections directly into a `mapped_at_creation`
/// `wgpu::WriteOnly` GPU buffer view:
/// - `positions`, `uv0..3`, and full `colors` copy straight from `owned::Mesh` with zero
///   intermediate buffer;
/// - `NormalTangent` (and partial `colors`) pack through small L1-resident stack strips so every
///   write into write-combined GPU memory is a sequential vectorized `memcpy` with zero heap
///   allocation.
pub fn write_mesh_soa_to_mapped(
    mesh: &owned::Mesh,
    sections: VertexSections,
    mut dst: wgpu::WriteOnly<'_, [u8]>,
) {
    let n = mesh.positions.len();
    let total = sections.total_bytes as usize;
    if n == 0 {
        dst.slice(..total).fill(0);
        return;
    }

    let sources: [Option<usize>; 4] =
        std::array::from_fn(|channel| (0..=channel).rev().find(|&c| !mesh.uv[c].is_empty()));

    // Section 0: Position (12 B/vert) — zero-copy straight from `mesh.positions`.
    const _: () = assert!(size_of::<crate::protocol::Vector3>() == size_of::<PositionVertex>());
    const _: () = assert!(align_of::<crate::protocol::Vector3>() == align_of::<PositionVertex>());
    let pos_bytes = n * size_of::<PositionVertex>();
    // SAFETY: `Vector3` is `#[repr(C)] { x, y, z: f32 }`, layout-identical to `PositionVertex`.
    let pos_src: &[u8] =
        unsafe { std::slice::from_raw_parts(mesh.positions.as_ptr().cast::<u8>(), pos_bytes) };
    dst.slice(..pos_bytes).copy_from_slice(pos_src);
    let mut cursor = pos_bytes;

    let write_uv_mapped = |dst: &mut wgpu::WriteOnly<'_, [u8]>,
                           cursor: &mut usize,
                           offset: u64,
                           src_ch: Option<usize>| {
        const _: () = assert!(size_of::<crate::protocol::Vector4>() == size_of::<Uv0Vertex>());
        const _: () = assert!(align_of::<crate::protocol::Vector4>() == align_of::<Uv0Vertex>());
        let start = offset as usize;
        if start > *cursor {
            dst.slice(*cursor..start).fill(0);
        }
        let end = start + n * size_of::<Uv0Vertex>();
        if let Some(ch) = src_ch {
            let src = &mesh.uv[ch];
            let copy_n = src.len().min(n);
            let copy_bytes = copy_n * size_of::<Uv0Vertex>();
            // SAFETY: `Vector4` is `#[repr(C)] { x, y, z, w: f32 }`, layout-identical to `Uv0Vertex`.
            let uv_src: &[u8] =
                unsafe { std::slice::from_raw_parts(src.as_ptr().cast::<u8>(), copy_bytes) };
            dst.slice(start..start + copy_bytes).copy_from_slice(uv_src);
            if start + copy_bytes < end {
                dst.slice(start + copy_bytes..end).fill(0);
            }
        } else {
            dst.slice(start..end).fill(0);
        }
        *cursor = end;
    };

    // Section 1: UV0 (16 B/vert, optional)
    if sections.has_uv0() {
        write_uv_mapped(&mut dst, &mut cursor, sections.uv0_offset, sources[0]);
    }

    // Section 2: Normal + Tangent (28 B/vert, optional) — packed in L1-resident strips.
    if sections.has_nt() {
        let nt_start = sections.nt_offset as usize;
        if nt_start > cursor {
            dst.slice(cursor..nt_start).fill(0);
        }
        const NT_STRIP_VERTS: usize = 512; // 512 * 28 = 14 KiB
        let mut nt_strip = [NormalTangentVertex {
            normal: [0.0, 0.0, -1.0],
            tangent: [1.0, 0.0, 0.0, 1.0],
        }; NT_STRIP_VERTS];
        let mut off = nt_start;
        let mut v_idx = 0usize;
        let fast_nt = mesh.normals.len() >= n && mesh.tangents.len() >= n;
        while v_idx < n {
            let count = (n - v_idx).min(NT_STRIP_VERTS);
            let strip = &mut nt_strip[..count];
            if fast_nt {
                for ((out, nm), tg) in strip
                    .iter_mut()
                    .zip(&mesh.normals[v_idx..v_idx + count])
                    .zip(&mesh.tangents[v_idx..v_idx + count])
                {
                    out.normal = [nm.x, nm.y, nm.z];
                    out.tangent = [tg.x, tg.y, tg.z, tg.w];
                }
            } else {
                for (k, out) in strip.iter_mut().enumerate() {
                    let i = v_idx + k;
                    out.normal = mesh
                        .normals
                        .get(i)
                        .map_or([0.0, 0.0, -1.0], |nm| [nm.x, nm.y, nm.z]);
                    out.tangent = mesh
                        .tangents
                        .get(i)
                        .map_or([1.0, 0.0, 0.0, 1.0], |tg| [tg.x, tg.y, tg.z, tg.w]);
                }
            }
            let bytes: &[u8] = bytemuck::cast_slice(strip);
            dst.slice(off..off + bytes.len()).copy_from_slice(bytes);
            off += bytes.len();
            v_idx += count;
        }
        cursor = off;
    }

    // Section 3: Color (16 B/vert, optional)
    if sections.has_color() {
        const _: () = assert!(size_of::<crate::protocol::Vector4>() == size_of::<ColorVertex>());
        const _: () = assert!(align_of::<crate::protocol::Vector4>() == align_of::<ColorVertex>());
        let color_start = sections.color_offset as usize;
        if color_start > cursor {
            dst.slice(cursor..color_start).fill(0);
        }
        let color_end = color_start + n * size_of::<ColorVertex>();
        if mesh.colors.len() >= n {
            // SAFETY: `Vector4` is layout-identical to `ColorVertex`.
            let src_bytes: &[u8] = unsafe {
                std::slice::from_raw_parts(
                    mesh.colors.as_ptr().cast::<u8>(),
                    n * size_of::<ColorVertex>(),
                )
            };
            dst.slice(color_start..color_end).copy_from_slice(src_bytes);
        } else {
            const COLOR_STRIP_VERTS: usize = 512; // 512 * 16 = 8 KiB
            let mut strip_buf = [ColorVertex { color: [1.0; 4] }; COLOR_STRIP_VERTS];
            let mut off = color_start;
            let mut v_idx = 0usize;
            while v_idx < n {
                let count = (n - v_idx).min(COLOR_STRIP_VERTS);
                let strip = &mut strip_buf[..count];
                for (k, out) in strip.iter_mut().enumerate() {
                    out.color = mesh
                        .colors
                        .get(v_idx + k)
                        .map_or([1.0; 4], |c| [c.x, c.y, c.z, c.w]);
                }
                let bytes: &[u8] = bytemuck::cast_slice(strip);
                dst.slice(off..off + bytes.len()).copy_from_slice(bytes);
                off += bytes.len();
                v_idx += count;
            }
        }
        cursor = color_end;
    }

    // Sections 4..6: UV1..UV3 (16 B/vert each, only when present as a distinct section)
    if sections.has_own_uv1() {
        write_uv_mapped(&mut dst, &mut cursor, sections.uv1_offset, sources[1]);
    }
    if sections.has_own_uv2() {
        write_uv_mapped(&mut dst, &mut cursor, sections.uv2_offset, sources[2]);
    }
    if sections.has_own_uv3() {
        write_uv_mapped(&mut dst, &mut cursor, sections.uv3_offset, sources[3]);
    }

    if total > cursor {
        dst.slice(cursor..total).fill(0);
    }
}

pub fn build_mesh_soa(
    mesh: &owned::Mesh,
    out_bytes: &mut Vec<u8>,
) -> (VertexSections, Vec<u32>, Vec<SubMesh>) {
    let sections = VertexSections::for_mesh(mesh);
    let total = sections.total_bytes as usize;
    if out_bytes.len() < total {
        out_bytes.resize(total, 0);
    } else {
        out_bytes.truncate(total);
    }
    write_mesh_soa_into(mesh, sections, out_bytes);
    let (indices, submeshes) = build_mesh_indices_cow(mesh);
    (sections, indices.into_owned(), submeshes)
}

/// Builds submesh descriptors and returns the index stream, borrowing `mesh.indices` directly
/// without allocating or copying whenever all submeshes are contiguous non-quad slices from 0.
pub fn build_mesh_indices_cow(mesh: &owned::Mesh) -> (std::borrow::Cow<'_, [u32]>, Vec<SubMesh>) {
    let all;
    let packets: &[crate::protocol::SubMeshPacket] = if mesh.submeshes.is_empty() {
        all = [crate::protocol::SubMeshPacket {
            index_start: 0,
            index_count: mesh.indices.len() as i32,
            topology: 0,
            base_vertex: 0,
        }];
        &all
    } else {
        &mesh.submeshes
    };

    // Fast path: every submesh is non-quad and maps a contiguous prefix of `mesh.indices`.
    let mut cursor = 0usize;
    let mut contiguous = true;
    for sm in packets {
        if sm.topology == MESH_TOPOLOGY_QUADS {
            contiguous = false;
            break;
        }
        let start = sm.index_start.max(0) as usize;
        let end = (start + sm.index_count.max(0) as usize).min(mesh.indices.len());
        let clamped_start = start.min(end);
        let len = end - clamped_start;
        if len > 0 && clamped_start != cursor {
            contiguous = false;
            break;
        }
        cursor += len;
    }
    if contiguous {
        let mut submeshes = Vec::with_capacity(packets.len());
        let mut first = 0u32;
        for sm in packets {
            let start = sm.index_start.max(0) as usize;
            let end = (start + sm.index_count.max(0) as usize).min(mesh.indices.len());
            let count = (end - start.min(end)) as u32;
            let topology = match sm.topology {
                3 => Topology::Lines,
                4 => Topology::LineStrip,
                5 => Topology::Points,
                _ => Topology::Triangles,
            };
            submeshes.push(SubMesh {
                start: first,
                count,
                quad_start: 0,
                quad_count: 0,
                base_vertex: sm.base_vertex,
                topology,
            });
            first += count;
        }
        return (
            std::borrow::Cow::Borrowed(&mesh.indices[..cursor]),
            submeshes,
        );
    }

    let mut indices = Vec::with_capacity(mesh.indices.len());
    let mut submeshes = Vec::with_capacity(packets.len());
    let mut pending_quads: Vec<(usize, usize, usize)> = Vec::new();
    for (sub_index, sm) in packets.iter().enumerate() {
        let start = sm.index_start.max(0) as usize;
        let end = (start + sm.index_count.max(0) as usize).min(mesh.indices.len());
        let source = &mesh.indices[start.min(end)..end];
        let first = indices.len() as u32;
        // Unity's MeshTopology: 0 triangles, 2 quads, 3 lines, 4 line strip, 5 points.
        let topology = match sm.topology {
            3 => Topology::Lines,
            4 => Topology::LineStrip,
            5 => Topology::Points,
            _ => Topology::Triangles,
        };
        if sm.topology == MESH_TOPOLOGY_QUADS {
            let quads = source.as_chunks::<4>().0;
            for quad in quads {
                indices.extend_from_slice(&[quad[0], quad[1], quad[2], quad[0], quad[2], quad[3]]);
            }
            if !quads.is_empty() {
                pending_quads.push((sub_index, start.min(end), quads.len() * 4));
            }
        } else {
            indices.extend_from_slice(source);
        }
        submeshes.push(SubMesh {
            start: first,
            count: indices.len() as u32 - first,
            quad_start: 0,
            quad_count: 0,
            base_vertex: sm.base_vertex,
            topology,
        });
    }
    for (sub_index, src_start, len) in pending_quads {
        let q_start = indices.len() as u32;
        indices.extend_from_slice(&mesh.indices[src_start..src_start + len]);
        submeshes[sub_index].quad_start = q_start;
        submeshes[sub_index].quad_count = len as u32;
    }
    (std::borrow::Cow::Owned(indices), submeshes)
}

/// `MeshTopology.Quads`: drawn as two triangles per quad.
const MESH_TOPOLOGY_QUADS: i32 = 2;

/// Byte capacity for a GPU buffer upload: allocates the exact 4-byte-aligned size (minimum 16)
/// on initial creation so static assets do not pay power-of-two slack, and rounds up to the next
/// power of two only when growing an existing dynamic buffer.
pub(crate) fn buffer_alloc_size(data_len: usize, growing: bool) -> u64 {
    let size = (data_len as u64).max(16).next_multiple_of(4);
    if growing {
        size.next_power_of_two()
    } else {
        size
    }
}

/// Grows or reuses a buffer for `data`.
pub fn write_buffer(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    existing: Option<wgpu::Buffer>,
    data: &[u8],
    usage: wgpu::BufferUsages,
    label: &str,
) -> wgpu::Buffer {
    let size = buffer_alloc_size(data.len(), false);
    let buffer = match existing {
        Some(b) if b.size() >= size => b,
        other => device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: buffer_alloc_size(data.len(), other.is_some()),
            usage: usage | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        }),
    };
    if !data.is_empty() {
        if data.len().is_multiple_of(4) {
            queue.write_buffer(&buffer, 0, data);
        } else {
            let mut padded = data.to_vec();
            padded.resize(data.len().next_multiple_of(4), 0);
            queue.write_buffer(&buffer, 0, &padded);
        }
    }
    buffer
}
