//! Native Rust dynamic 2D sprite geometry cache and zero-allocation SoA batch builder.
//!
//! Caches small single-submesh triangle meshes (`Sprite.RenderMesh()`, `FlippedMesh`,
//! `SlicedMesh`, deformed sprite meshes, and `TilemapRenderer` individual cell meshes) on
//! upload, and merges runs of compatible adjacent 2D draws into pooled 7-section SoA vertex
//! and 32-bit index buffers (`Position`, `Uv0`, `NormalTangent`, `Color`, `Uv1`, `Uv2`, `Uv3`)
//! matching `unbound-render`'s mesh layout byte-for-byte.

use crate::fast_hash::FastU64Map;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock, RwLock};

/// Maximum vertex count of an individual mesh retained in the CPU sprite geometry cache.
/// Covers tight sprites, 9-slice meshes, tiled meshes, and tilemap cells while skipping
/// large 3D meshes.
pub const MAX_CACHED_MESH_VERTICES: usize = 4096;

/// Soft byte cap for CPU geometry retained in [`SpriteMeshCache`].
/// A typical tight sprite mesh uses ~0.2–2 KiB, so 32 MiB comfortably retains tens of thousands
/// of live 2D sprites/UI elements without eviction while preventing unbounded CPU growth.
pub const MAX_CACHED_BYTES: usize = 32 * 1024 * 1024;

/// Maximum vertex count accumulated into a single merged dynamic sprite batch chunk before
/// splitting cleanly into the next draw call. Fits comfortably inside 16-bit index space
/// while using 32-bit indices on the GPU.
pub const MAX_BATCH_VERTICES: u32 = 65_532;

/// Dedicated GPU mesh handle range for native dynamic sprite batches, guaranteed disjoint
/// from ascending `RenderHandles.Next()` handles.
pub const SPRITE_BATCH_HANDLE_BASE: u64 = 1u64 << 62;

/// Maximum concurrent dynamic batch mesh handles retained in a single frame before falling
/// back to passthrough draws (never wrapping and overwriting in-flight handles in `GfxStream`).
pub const MAX_DYNAMIC_HANDLES_PER_FRAME: usize = 512;

/// Number of dynamic batch handles kept warm indefinitely without idle trimming.
const STEADY_DYNAMIC_HANDLES: usize = 64;

/// Idle frames before excess pooled dynamic batch handles above [`STEADY_DYNAMIC_HANDLES`]
/// are released back to the GPU backend.
const DYNAMIC_HANDLE_IDLE_FRAMES: u64 = 120;

/// Maximum number of unchanged merged sprite/canvas batches retained across frames so static
/// UI canvases and sprite layers skip per-frame SoA repacking and GPU buffer uploads.
const MAX_CACHED_BATCHES: usize = 128;

/// Unused frames before a retained cached batch slot is evicted and recycled. Exceeds
/// `MAX_IN_FLIGHT_FRAMES` so an evicted handle is never still referenced by an in-flight draw.
const CACHED_BATCH_IDLE_FRAMES: u64 = 8;

const POS_BYTES: usize = 12;
const UV0_BYTES: usize = 16;
const NT_BYTES: usize = 28;
const COLOR_BYTES: usize = 16;
const UV_BYTES: usize = 16;

const DEFAULT_NORMAL: [f32; 3] = [0.0, 0.0, -1.0];
const DEFAULT_TANGENT: [f32; 4] = [1.0, 0.0, 0.0, 1.0];
const DEFAULT_COLOR: [f32; 4] = [1.0, 1.0, 1.0, 1.0];
const ZERO_UV: [f32; 4] = [0.0, 0.0, 0.0, 0.0];

/// SoA byte layout offsets matching `unbound_render::protocol::VertexSections::all`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SoaSections {
    pub vertices: u32,
    pub uv0_offset: u64,
    pub nt_offset: u64,
    pub color_offset: u64,
    pub uv1_offset: u64,
    pub uv2_offset: u64,
    pub uv3_offset: u64,
    pub total_bytes: u64,
}

impl SoaSections {
    #[inline]
    pub const fn of(vertices: u32) -> Self {
        let n = vertices as u64;
        let uv0_offset = (n * POS_BYTES as u64).next_multiple_of(16);
        let nt_offset = (uv0_offset + n * UV0_BYTES as u64).next_multiple_of(16);
        let color_offset = (nt_offset + n * NT_BYTES as u64).next_multiple_of(16);
        let uv1_offset = (color_offset + n * COLOR_BYTES as u64).next_multiple_of(16);
        let uv2_offset = (uv1_offset + n * UV_BYTES as u64).next_multiple_of(16);
        let uv3_offset = (uv2_offset + n * UV_BYTES as u64).next_multiple_of(16);
        let total = uv3_offset + n * UV_BYTES as u64;
        let total_bytes = if total < 16 { 16 } else { total };
        Self {
            vertices,
            uv0_offset,
            nt_offset,
            color_offset,
            uv1_offset,
            uv2_offset,
            uv3_offset,
            total_bytes,
        }
    }
}

/// One sprite draw descriptor passed across FFI from `FrameBuilder` (`#[repr(C)]`, flat POD).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct NativeSpriteBatchItem {
    pub mesh_handle: u64,
    /// Column-major 4x4 `localToWorldMatrix`.
    pub model: [f32; 16],
    /// Renderer tint color (already converted to active color space).
    pub color: [f32; 4],
    /// `1` = bake quantized `DrawTint::Vertices` color into vertex colors (emitted draw uses
    /// white color + `DrawTint::None`); `0` = keep mesh vertex colors untouched (emitted draw
    /// keeps `head.Color` + `DrawTint::Vertices` for shaders declaring `unity_SpriteColor`).
    pub bake_color: u8,
    /// `1` = `det(model) < 0`: vertices are pre-multiplied by `F = diag(-1, 1, 1, 1)` so
    /// `det(F * model) > 0` and the merged batch is emitted with `model = F`, preserving
    /// exact world positions, normals, tangents, `unity_WorldTransformParams.w`, and winding.
    pub mirrored: u8,
    pub _pad: [u8; 2],
}

/// Output chunk descriptor produced by [`build_sprite_batch`] (`#[repr(C)]`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NativeSpriteBatchChunk {
    /// Dynamic GPU mesh handle for a merged batch (`item_count >= 2`), or `0` for a
    /// passthrough single item (`item_count == 1`) that should be emitted with its own mesh.
    pub mesh_handle: u64,
    /// Index of the first item in the input slice covered by this chunk.
    pub first_item: u32,
    /// Number of consecutive input items merged into this chunk.
    pub item_count: u32,
    /// Total triangles in the merged chunk (0 for passthrough).
    pub triangles: u32,
    /// Total vertices in the merged chunk, clamped to `triangles * 3` (0 for passthrough).
    pub vertices: u32,
}

/// Compact CPU copy of a small single-submesh triangle mesh retained for dynamic 2D batching.
#[derive(Debug)]
pub struct CachedSpriteMesh {
    /// Monotonic revision bumped on every upload or deformed update for batch cache validation.
    pub version: u64,
    pub positions: Box<[[f32; 3]]>,
    pub normals: Box<[[f32; 3]]>,
    pub tangents: Box<[[f32; 4]]>,
    pub colors: Box<[[f32; 4]]>,
    pub uv0: Box<[[f32; 4]]>,
    /// Populated only when at least one of UV1..UV3 is explicitly present; when empty,
    /// UV1..UV3 alias UV0 identically to `resources::build_mesh_soa`.
    pub uv123: Box<[[[f32; 4]; 3]]>,
    pub indices: Box<[u32]>,
    /// Bit-exact uniform normal across all vertices (common for 2D sprites), allowing normal
    /// transform/normalization once per sprite instead of per vertex.
    uniform_normal: Option<[f32; 3]>,
    /// Bit-exact uniform tangent across all vertices (common for 2D sprites).
    uniform_tangent: Option<[f32; 4]>,
    /// Bit-exact uniform vertex color across all vertices (common for 2D sprites).
    uniform_color: Option<[f32; 4]>,
    /// True iff every cached local position is `(0, 0, 0)`.
    all_positions_zero: bool,
    approx_bytes: usize,
    last_touch: AtomicU64,
}

#[inline]
fn uniform_vec3(slice: &[[f32; 3]], default_val: [f32; 3]) -> Option<[f32; 3]> {
    let Some(&first) = slice.first() else {
        return Some(default_val);
    };
    let fb = [first[0].to_bits(), first[1].to_bits(), first[2].to_bits()];
    if slice[1..]
        .iter()
        .all(|v| v[0].to_bits() == fb[0] && v[1].to_bits() == fb[1] && v[2].to_bits() == fb[2])
    {
        Some(first)
    } else {
        None
    }
}

#[inline]
fn uniform_vec4(slice: &[[f32; 4]], default_val: [f32; 4]) -> Option<[f32; 4]> {
    let Some(&first) = slice.first() else {
        return Some(default_val);
    };
    let fb = [
        first[0].to_bits(),
        first[1].to_bits(),
        first[2].to_bits(),
        first[3].to_bits(),
    ];
    if slice[1..].iter().all(|v| {
        v[0].to_bits() == fb[0]
            && v[1].to_bits() == fb[1]
            && v[2].to_bits() == fb[2]
            && v[3].to_bits() == fb[3]
    }) {
        Some(first)
    } else {
        None
    }
}

#[inline]
fn positions_all_zero(slice: &[[f32; 3]]) -> bool {
    slice
        .iter()
        .all(|p| p[0] == 0.0 && p[1] == 0.0 && p[2] == 0.0)
}

impl CachedSpriteMesh {
    fn compute_approx_bytes(
        positions: &[[f32; 3]],
        normals: &[[f32; 3]],
        tangents: &[[f32; 4]],
        colors: &[[f32; 4]],
        uv0: &[[f32; 4]],
        uv123: &[[[f32; 4]; 3]],
        indices: &[u32],
    ) -> usize {
        std::mem::size_of_val(positions)
            + std::mem::size_of_val(normals)
            + std::mem::size_of_val(tangents)
            + std::mem::size_of_val(colors)
            + std::mem::size_of_val(uv0)
            + std::mem::size_of_val(uv123)
            + std::mem::size_of_val(indices)
            + std::mem::size_of::<Self>()
    }
}

/// CPU geometry cache for small 2D-batchable meshes, keyed by GPU mesh handle.
#[derive(Default)]
pub struct SpriteMeshCache {
    meshes: FastU64Map<CachedSpriteMesh>,
    next_version: u64,
    total_bytes: usize,
    max_bytes: usize,
    touch_clock: AtomicU64,
    is_global: bool,
}

impl SpriteMeshCache {
    pub fn new() -> Self {
        Self::with_max_bytes(MAX_CACHED_BYTES)
    }

    pub fn with_max_bytes(max_bytes: usize) -> Self {
        Self {
            meshes: FastU64Map::default(),
            next_version: 1,
            total_bytes: 0,
            max_bytes,
            touch_clock: AtomicU64::new(1),
            is_global: false,
        }
    }

    #[cfg(test)]
    #[allow(dead_code)]
    pub(crate) fn total_bytes(&self) -> usize {
        self.total_bytes
    }

    #[inline]
    fn sync_global_count(&self) {
        if self.is_global {
            GLOBAL_CACHED_BYTES.store(self.total_bytes, Ordering::Relaxed);
            GLOBAL_CACHED_MESH_COUNT.store(self.meshes.len(), Ordering::Release);
        }
    }

    #[inline]
    fn next_touch(&self) -> u64 {
        self.touch_clock.fetch_add(1, Ordering::Relaxed)
    }

    fn evict_if_over_budget(&mut self, keep_handle: u64) {
        let cap = if self.max_bytes == 0 {
            MAX_CACHED_BYTES
        } else {
            self.max_bytes
        };
        if self.total_bytes <= cap || self.meshes.len() <= 1 {
            return;
        }
        let target = cap.saturating_mul(3) / 4;
        let mut order: Vec<(u64, u64)> = self
            .meshes
            .iter()
            .filter(|&(&h, _)| h != keep_handle)
            .map(|(&h, m)| (m.last_touch.load(Ordering::Relaxed), h))
            .collect();
        order.sort_unstable_by_key(|&(t, _)| t);
        for (_, h) in order {
            if self.total_bytes <= target {
                break;
            }
            if let Some(removed) = self.meshes.remove(&h) {
                self.total_bytes = self.total_bytes.saturating_sub(removed.approx_bytes);
            }
        }
        self.sync_global_count();
    }

    #[inline]
    fn alloc_version(&mut self) -> u64 {
        let v = self.next_version.max(1);
        self.next_version = v.wrapping_add(1).max(1);
        v
    }

    /// Inserts or replaces a mesh if it is eligible for dynamic 2D batching, otherwise removes
    /// any stale cached copy for `handle`.
    #[allow(clippy::too_many_arguments)]
    pub fn cache_mesh(
        &mut self,
        handle: u64,
        positions: &[[f32; 3]],
        normals: &[[f32; 3]],
        tangents: &[[f32; 4]],
        colors: &[[f32; 4]],
        uv0: &[[f32; 4]],
        uv1: &[[f32; 4]],
        uv2: &[[f32; 4]],
        uv3: &[[f32; 4]],
        has_extra_uvs: bool,
        indices: &[u32],
        single_triangle_submesh_zero_base: bool,
    ) {
        if handle == 0 || handle >= SPRITE_BATCH_HANDLE_BASE {
            return;
        }
        let n = positions.len();
        if !single_triangle_submesh_zero_base
            || has_extra_uvs
            || n == 0
            || n > MAX_CACHED_MESH_VERTICES
            || indices.is_empty()
            || !indices.len().is_multiple_of(3)
        {
            self.remove_mesh(handle);
            return;
        }
        let limit = n as u32;
        if indices.iter().any(|&idx| idx >= limit) {
            self.remove_mesh(handle);
            return;
        }

        let sources: [Option<usize>; 4] = [
            (!uv0.is_empty()).then_some(0),
            (!uv1.is_empty())
                .then_some(1)
                .or_else(|| (!uv0.is_empty()).then_some(0)),
            (!uv2.is_empty())
                .then_some(2)
                .or_else(|| (!uv1.is_empty()).then_some(1))
                .or_else(|| (!uv0.is_empty()).then_some(0)),
            (!uv3.is_empty())
                .then_some(3)
                .or_else(|| (!uv2.is_empty()).then_some(2))
                .or_else(|| (!uv1.is_empty()).then_some(1))
                .or_else(|| (!uv0.is_empty()).then_some(0)),
        ];
        let uv_slices = [uv0, uv1, uv2, uv3];
        let has_distinct_uv123 = !uv1.is_empty() || !uv2.is_empty() || !uv3.is_empty();

        let uv0_box: Box<[[f32; 4]]> = if uv0.is_empty() {
            Box::new([])
        } else if uv0.len() == n {
            uv0.to_vec().into_boxed_slice()
        } else {
            (0..n)
                .map(|i| uv0.get(i).copied().unwrap_or(ZERO_UV))
                .collect::<Vec<_>>()
                .into_boxed_slice()
        };

        let uv123_box: Box<[[[f32; 4]; 3]]> = if !has_distinct_uv123 {
            Box::new([])
        } else {
            (0..n)
                .map(|i| {
                    [
                        sources[1]
                            .and_then(|s| uv_slices[s].get(i).copied())
                            .unwrap_or(ZERO_UV),
                        sources[2]
                            .and_then(|s| uv_slices[s].get(i).copied())
                            .unwrap_or(ZERO_UV),
                        sources[3]
                            .and_then(|s| uv_slices[s].get(i).copied())
                            .unwrap_or(ZERO_UV),
                    ]
                })
                .collect::<Vec<_>>()
                .into_boxed_slice()
        };

        let normals_box: Box<[[f32; 3]]> = if normals.is_empty() {
            Box::new([])
        } else if normals.len() == n {
            normals.to_vec().into_boxed_slice()
        } else {
            (0..n)
                .map(|i| normals.get(i).copied().unwrap_or(DEFAULT_NORMAL))
                .collect::<Vec<_>>()
                .into_boxed_slice()
        };

        let tangents_box: Box<[[f32; 4]]> = if tangents.is_empty() {
            Box::new([])
        } else if tangents.len() == n {
            tangents.to_vec().into_boxed_slice()
        } else {
            (0..n)
                .map(|i| tangents.get(i).copied().unwrap_or(DEFAULT_TANGENT))
                .collect::<Vec<_>>()
                .into_boxed_slice()
        };

        let colors_box: Box<[[f32; 4]]> = if colors.is_empty() {
            Box::new([])
        } else if colors.len() == n {
            colors.to_vec().into_boxed_slice()
        } else {
            (0..n)
                .map(|i| colors.get(i).copied().unwrap_or(DEFAULT_COLOR))
                .collect::<Vec<_>>()
                .into_boxed_slice()
        };

        let version = self.alloc_version();
        let positions_box = positions.to_vec().into_boxed_slice();
        let indices_box = indices.to_vec().into_boxed_slice();
        let uniform_normal = uniform_vec3(&normals_box, DEFAULT_NORMAL);
        let uniform_tangent = uniform_vec4(&tangents_box, DEFAULT_TANGENT);
        let uniform_color = uniform_vec4(&colors_box, DEFAULT_COLOR);
        let all_positions_zero = positions_all_zero(&positions_box);
        let approx_bytes = CachedSpriteMesh::compute_approx_bytes(
            &positions_box,
            &normals_box,
            &tangents_box,
            &colors_box,
            &uv0_box,
            &uv123_box,
            &indices_box,
        );
        let touch = self.next_touch();
        if let Some(prev) = self.meshes.insert(
            handle,
            CachedSpriteMesh {
                version,
                positions: positions_box,
                normals: normals_box,
                tangents: tangents_box,
                colors: colors_box,
                uv0: uv0_box,
                uv123: uv123_box,
                indices: indices_box,
                uniform_normal,
                uniform_tangent,
                uniform_color,
                all_positions_zero,
                approx_bytes,
                last_touch: AtomicU64::new(touch),
            },
        ) {
            self.total_bytes = self.total_bytes.saturating_sub(prev.approx_bytes);
        }
        self.total_bytes = self.total_bytes.saturating_add(approx_bytes);
        self.sync_global_count();
        self.evict_if_over_budget(handle);
    }

    /// Updates positions/normals/tangents in place after `UploadMeshDeformed` (e.g. 2D
    /// Animation `SpriteSkin`); evicts the entry if vertex count mismatches.
    pub fn update_mesh_deformed(
        &mut self,
        handle: u64,
        positions: &[[f32; 3]],
        normals: &[[f32; 3]],
        tangents: &[[f32; 4]],
    ) {
        let next_version = self.alloc_version();
        let touch = self.next_touch();
        let Some(entry) = self.meshes.get_mut(&handle) else {
            return;
        };
        let n = entry.positions.len();
        if positions.len() != n {
            self.remove_mesh(handle);
            return;
        }
        let old_bytes = entry.approx_bytes;
        entry.version = next_version;
        entry.last_touch.store(touch, Ordering::Relaxed);
        entry.positions.copy_from_slice(positions);
        if normals.is_empty() {
            entry.normals = Box::new([]);
        } else if normals.len() == n && entry.normals.len() == n {
            entry.normals.copy_from_slice(normals);
        } else {
            entry.normals = (0..n)
                .map(|i| normals.get(i).copied().unwrap_or(DEFAULT_NORMAL))
                .collect::<Vec<_>>()
                .into_boxed_slice();
        }
        if tangents.is_empty() {
            entry.tangents = Box::new([]);
        } else if tangents.len() == n && entry.tangents.len() == n {
            entry.tangents.copy_from_slice(tangents);
        } else {
            entry.tangents = (0..n)
                .map(|i| tangents.get(i).copied().unwrap_or(DEFAULT_TANGENT))
                .collect::<Vec<_>>()
                .into_boxed_slice();
        }
        entry.uniform_normal = uniform_vec3(&entry.normals, DEFAULT_NORMAL);
        entry.uniform_tangent = uniform_vec4(&entry.tangents, DEFAULT_TANGENT);
        entry.all_positions_zero = positions_all_zero(&entry.positions);
        let new_bytes = CachedSpriteMesh::compute_approx_bytes(
            &entry.positions,
            &entry.normals,
            &entry.tangents,
            &entry.colors,
            &entry.uv0,
            &entry.uv123,
            &entry.indices,
        );
        entry.approx_bytes = new_bytes;
        self.total_bytes = self
            .total_bytes
            .saturating_sub(old_bytes)
            .saturating_add(new_bytes);
        self.sync_global_count();
        self.evict_if_over_budget(handle);
    }

    #[inline]
    pub fn remove_mesh(&mut self, handle: u64) {
        if let Some(removed) = self.meshes.remove(&handle) {
            self.total_bytes = self.total_bytes.saturating_sub(removed.approx_bytes);
            self.sync_global_count();
        }
    }

    #[inline]
    pub fn clear(&mut self) {
        self.meshes.clear();
        self.meshes.shrink_to_fit();
        self.total_bytes = 0;
        self.sync_global_count();
    }

    #[inline]
    pub fn get(&self, handle: u64) -> Option<&CachedSpriteMesh> {
        let entry = self.meshes.get(&handle)?;
        entry.last_touch.store(self.next_touch(), Ordering::Relaxed);
        Some(entry)
    }

    #[inline]
    fn get_with_touch(&self, handle: u64, touch: u64) -> Option<&CachedSpriteMesh> {
        let entry = self.meshes.get(&handle)?;
        entry.last_touch.store(touch, Ordering::Relaxed);
        Some(entry)
    }

    #[inline]
    pub fn cached_bytes(&self) -> usize {
        self.total_bytes
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.meshes.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.meshes.is_empty()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct CachedBatchItemKey {
    mesh_handle: u64,
    mesh_version: u64,
    model_u64: [u64; 8],
    color_u64: [u64; 2],
    bake_color: u8,
    mirrored: u8,
}

#[cfg(not(target_endian = "little"))]
#[inline(always)]
fn pack_f32_pair(a: f32, b: f32) -> u64 {
    (a.to_bits() as u64) | ((b.to_bits() as u64) << 32)
}

#[inline(always)]
fn pack_model_u64(m: &[f32; 16]) -> [u64; 8] {
    #[cfg(target_endian = "little")]
    {
        // SAFETY: `[f32; 16]` is 64 contiguous bytes with no padding; reading as `[u64; 8]`
        // via unaligned load preserves exact IEEE bit patterns on little-endian hosts.
        unsafe { std::ptr::read_unaligned(m.as_ptr().cast::<[u64; 8]>()) }
    }
    #[cfg(not(target_endian = "little"))]
    {
        [
            pack_f32_pair(m[0], m[1]),
            pack_f32_pair(m[2], m[3]),
            pack_f32_pair(m[4], m[5]),
            pack_f32_pair(m[6], m[7]),
            pack_f32_pair(m[8], m[9]),
            pack_f32_pair(m[10], m[11]),
            pack_f32_pair(m[12], m[13]),
            pack_f32_pair(m[14], m[15]),
        ]
    }
}

#[inline(always)]
fn pack_color_u64(c: &[f32; 4]) -> [u64; 2] {
    #[cfg(target_endian = "little")]
    {
        // SAFETY: `[f32; 4]` is 16 contiguous bytes with no padding.
        unsafe { std::ptr::read_unaligned(c.as_ptr().cast::<[u64; 2]>()) }
    }
    #[cfg(not(target_endian = "little"))]
    {
        [pack_f32_pair(c[0], c[1]), pack_f32_pair(c[2], c[3])]
    }
}

impl CachedBatchItemKey {
    #[inline]
    fn from_item(item: &NativeSpriteBatchItem, mesh_version: u64) -> Self {
        Self {
            mesh_handle: item.mesh_handle,
            mesh_version,
            model_u64: pack_model_u64(&item.model),
            color_u64: pack_color_u64(&item.color),
            bake_color: item.bake_color,
            mirrored: item.mirrored,
        }
    }

    #[inline]
    fn matches(&self, item: &NativeSpriteBatchItem, mesh_version: u64) -> bool {
        self.mesh_handle == item.mesh_handle
            && self.mesh_version == mesh_version
            && self.bake_color == item.bake_color
            && self.mirrored == item.mirrored
            && self.color_u64 == pack_color_u64(&item.color)
            && self.model_u64 == pack_model_u64(&item.model)
    }
}

#[inline(always)]
fn mix_u64(acc: u64, v: u64) -> u64 {
    acc.rotate_left(5)
        .wrapping_add(v)
        .wrapping_mul(0x517c_c1b7_2722_0a95)
}

fn hash_batch_slice_resolved(items: &[NativeSpriteBatchItem], meshes: &[&CachedSpriteMesh]) -> u64 {
    let mut h0 = mix_u64(0x9e37_79b9_7f4a_7c15, items.len() as u64);
    let mut h1 = 0xbf58_476d_1ce4_e5b9u64;
    let mut h2 = 0x94d0_49bb_1331_11ebu64;
    let mut h3 = 0x2545_f491_4f6c_dd1du64;
    for (item, mesh) in items.iter().zip(meshes.iter()) {
        let meta = ((item.bake_color as u64) << 8) | (item.mirrored as u64);
        let c = pack_color_u64(&item.color);
        let m = pack_model_u64(&item.model);
        h0 = mix_u64(h0, item.mesh_handle ^ (meta << 48));
        h1 = mix_u64(h1, mesh.version);
        h2 = mix_u64(h2, c[0]);
        h3 = mix_u64(h3, c[1]);
        h0 = mix_u64(h0, m[0]);
        h1 = mix_u64(h1, m[1]);
        h2 = mix_u64(h2, m[2]);
        h3 = mix_u64(h3, m[3]);
        h0 = mix_u64(h0, m[4]);
        h1 = mix_u64(h1, m[5]);
        h2 = mix_u64(h2, m[6]);
        h3 = mix_u64(h3, m[7]);
    }
    let a = mix_u64(h0, h1 ^ (h1 >> 32));
    let b = mix_u64(h2, h3 ^ (h3 >> 32));
    mix_u64(a, b ^ (b >> 29))
}

struct CachedBatchEntry {
    slot: usize,
    handle: u64,
    triangles: u32,
    vertices: u32,
    last_used_frame: u64,
    items: Vec<CachedBatchItemKey>,
}

/// Reusable scratch buffer holding borrowed `*const CachedSpriteMesh` strictly during a single
/// `build_sprite_batch` call (always cleared before returning via [`ScratchMeshGuard`]).
#[derive(Default)]
struct ResolvedMeshScratch(Vec<*const CachedSpriteMesh>);

// SAFETY: `ResolvedMeshScratch` is always empty outside `build_sprite_batch` (enforced by
// `ScratchMeshGuard`), so no pointer ever outlives `&SpriteMeshCache` or crosses threads.
unsafe impl Send for ResolvedMeshScratch {}

struct ScratchMeshGuard<'a>(&'a mut Vec<*const CachedSpriteMesh>);
impl Drop for ScratchMeshGuard<'_> {
    #[inline]
    fn drop(&mut self) {
        self.0.clear();
    }
}

/// Dynamic GPU mesh handle pool recycled across frames with idle high-water trimming and
/// content-keyed retention for unchanged merged sprite/canvas batches.
pub struct SpriteBatchPool {
    frame_cursor: usize,
    allocated_count: usize,
    frame_index: u64,
    last_high_water_frame: u64,
    retained_slots: [bool; MAX_DYNAMIC_HANDLES_PER_FRAME],
    cached_batches: FastU64Map<Vec<CachedBatchEntry>>,
    cached_count: usize,
    free_entries: Vec<CachedBatchEntry>,
    free_buckets: Vec<Vec<CachedBatchEntry>>,
    empty_hashes_scratch: Vec<u64>,
    resolved_meshes_scratch: ResolvedMeshScratch,
}

impl Default for SpriteBatchPool {
    fn default() -> Self {
        Self {
            frame_cursor: 0,
            allocated_count: 0,
            frame_index: 0,
            last_high_water_frame: 0,
            retained_slots: [false; MAX_DYNAMIC_HANDLES_PER_FRAME],
            cached_batches: FastU64Map::default(),
            cached_count: 0,
            free_entries: Vec::new(),
            free_buckets: Vec::new(),
            empty_hashes_scratch: Vec::new(),
            resolved_meshes_scratch: ResolvedMeshScratch::default(),
        }
    }
}

impl SpriteBatchPool {
    /// Allocates the next unretained dynamic GPU mesh handle for the current frame, or returns
    /// `None` once [`MAX_DYNAMIC_HANDLES_PER_FRAME`] handles are already in flight in the current
    /// unflushed command stream (preventing wrap-around overwrite of buffered draws).
    pub fn next_handle(&mut self) -> Option<u64> {
        while self.frame_cursor < MAX_DYNAMIC_HANDLES_PER_FRAME
            && self.retained_slots[self.frame_cursor]
        {
            self.frame_cursor += 1;
        }
        if self.frame_cursor >= MAX_DYNAMIC_HANDLES_PER_FRAME {
            return None;
        }
        let slot = self.frame_cursor;
        self.frame_cursor += 1;
        let needed = slot + 1;
        if needed > self.allocated_count {
            self.allocated_count = needed;
        }
        if needed > STEADY_DYNAMIC_HANDLES {
            self.last_high_water_frame = self.frame_index;
        }
        Some(SPRITE_BATCH_HANDLE_BASE + slot as u64)
    }

    fn lookup_cached_batch_resolved(
        &mut self,
        hash: u64,
        items: &[NativeSpriteBatchItem],
        meshes: &[&CachedSpriteMesh],
    ) -> Option<(u64, u32, u32)> {
        let bucket = self.cached_batches.get_mut(&hash)?;
        for entry in bucket.iter_mut() {
            if entry.items.len() != items.len() {
                continue;
            }
            let all_match = entry
                .items
                .iter()
                .zip(items.iter())
                .zip(meshes.iter())
                .all(|((k, item), mesh)| k.matches(item, mesh.version));
            if all_match {
                entry.last_used_frame = self.frame_index;
                if entry.slot + 1 > STEADY_DYNAMIC_HANDLES {
                    self.last_high_water_frame = self.frame_index;
                }
                return Some((entry.handle, entry.triangles, entry.vertices));
            }
        }
        None
    }

    fn retain_cached_batch_resolved(
        &mut self,
        hash: u64,
        handle: u64,
        triangles: u32,
        vertices: u32,
        items: &[NativeSpriteBatchItem],
        meshes: &[&CachedSpriteMesh],
    ) {
        if self.cached_count >= MAX_CACHED_BATCHES {
            return;
        }
        let slot = (handle - SPRITE_BATCH_HANDLE_BASE) as usize;
        if slot >= MAX_DYNAMIC_HANDLES_PER_FRAME || self.retained_slots[slot] {
            return;
        }
        // Prefer a recycled entry whose existing capacity already fits `items.len()` to prevent
        // steady-state reallocations when dynamic batches vary in size.
        let entry_idx = self
            .free_entries
            .iter()
            .position(|e| e.items.capacity() >= items.len())
            .or_else(|| (!self.free_entries.is_empty()).then_some(self.free_entries.len() - 1));
        let mut entry = match entry_idx {
            Some(idx) => self.free_entries.swap_remove(idx),
            None => CachedBatchEntry {
                slot: 0,
                handle: 0,
                triangles: 0,
                vertices: 0,
                last_used_frame: 0,
                items: Vec::with_capacity(items.len()),
            },
        };
        entry.slot = slot;
        entry.handle = handle;
        entry.triangles = triangles;
        entry.vertices = vertices;
        entry.last_used_frame = self.frame_index;
        entry.items.clear();
        entry.items.reserve(items.len());
        for (item, mesh) in items.iter().zip(meshes.iter()) {
            entry
                .items
                .push(CachedBatchItemKey::from_item(item, mesh.version));
        }
        self.retained_slots[slot] = true;
        self.cached_count += 1;
        if let Some(bucket) = self.cached_batches.get_mut(&hash) {
            bucket.push(entry);
        } else {
            let mut bucket = self.free_buckets.pop().unwrap_or_default();
            bucket.push(entry);
            self.cached_batches.insert(hash, bucket);
        }
    }

    /// Resets the per-frame handle cursor at `EndFrame`, evicts stale retained batch cache
    /// entries, and appends any excess idle dynamic handles (above [`STEADY_DYNAMIC_HANDLES`])
    /// into `retired_handles` so the backend can release their GPU buffers.
    pub fn end_frame(&mut self, retired_handles: &mut Vec<u64>) {
        self.frame_cursor = 0;
        self.frame_index = self.frame_index.wrapping_add(1);
        if self.cached_count > 0 {
            let now = self.frame_index;
            self.empty_hashes_scratch.clear();
            for (&hash, entries) in &mut self.cached_batches {
                let mut idx = 0;
                while idx < entries.len() {
                    if now.saturating_sub(entries[idx].last_used_frame) >= CACHED_BATCH_IDLE_FRAMES
                    {
                        let mut evicted = entries.swap_remove(idx);
                        self.retained_slots[evicted.slot] = false;
                        self.cached_count = self.cached_count.saturating_sub(1);
                        evicted.items.clear();
                        // Cap recycled entry capacity so transient giant batches don't pin peak RAM.
                        if evicted.items.capacity() > 4096 {
                            evicted.items.shrink_to(4096);
                        }
                        if self.free_entries.len() < MAX_CACHED_BATCHES {
                            self.free_entries.push(evicted);
                        }
                    } else {
                        idx += 1;
                    }
                }
                if entries.is_empty() {
                    self.empty_hashes_scratch.push(hash);
                }
            }
            for hash in self.empty_hashes_scratch.drain(..) {
                if let Some(bucket) = self.cached_batches.remove(&hash) {
                    if self.free_buckets.len() < MAX_CACHED_BATCHES {
                        self.free_buckets.push(bucket);
                    }
                }
            }
        }
        if self.allocated_count > STEADY_DYNAMIC_HANDLES
            && self.frame_index.saturating_sub(self.last_high_water_frame)
                >= DYNAMIC_HANDLE_IDLE_FRAMES
        {
            let mut new_allocated = STEADY_DYNAMIC_HANDLES;
            for slot in (STEADY_DYNAMIC_HANDLES..self.allocated_count).rev() {
                if self.retained_slots[slot] {
                    new_allocated = slot + 1;
                    break;
                }
            }
            for slot in new_allocated..self.allocated_count {
                retired_handles.push(SPRITE_BATCH_HANDLE_BASE + slot as u64);
            }
            self.allocated_count = new_allocated;
        }
    }

    /// Releases every allocated dynamic handle (e.g. domain reload / renderer reset) and shrinks
    /// retained pool buffers back to zero capacity.
    pub fn release_all(&mut self, retired_handles: &mut Vec<u64>) {
        for slot in 0..self.allocated_count {
            retired_handles.push(SPRITE_BATCH_HANDLE_BASE + slot as u64);
        }
        self.frame_cursor = 0;
        self.allocated_count = 0;
        self.last_high_water_frame = self.frame_index;
        self.retained_slots.fill(false);
        self.cached_batches.clear();
        self.cached_batches.shrink_to_fit();
        self.cached_count = 0;
        self.free_entries.clear();
        self.free_entries.shrink_to_fit();
        self.free_buckets.clear();
        self.free_buckets.shrink_to_fit();
        self.empty_hashes_scratch.clear();
        self.empty_hashes_scratch.shrink_to_fit();
        self.resolved_meshes_scratch.0.clear();
        self.resolved_meshes_scratch.0.shrink_to_fit();
    }

    #[cfg(test)]
    #[allow(dead_code)]
    pub(crate) fn pool_retained_bytes(&self) -> usize {
        self.cached_batches.capacity() * std::mem::size_of::<(u64, Vec<CachedBatchEntry>)>()
            + self.free_entries.capacity() * std::mem::size_of::<CachedBatchEntry>()
            + self.free_buckets.capacity() * std::mem::size_of::<Vec<CachedBatchEntry>>()
            + self.empty_hashes_scratch.capacity() * std::mem::size_of::<u64>()
            + self.resolved_meshes_scratch.0.capacity() * std::mem::size_of::<usize>()
    }
}

static GLOBAL_MESH_CACHE: OnceLock<RwLock<SpriteMeshCache>> = OnceLock::new();
static GLOBAL_HANDLE_POOL: OnceLock<Mutex<SpriteBatchPool>> = OnceLock::new();
static GLOBAL_CACHED_MESH_COUNT: AtomicUsize = AtomicUsize::new(0);
static GLOBAL_CACHED_BYTES: AtomicUsize = AtomicUsize::new(0);

#[inline]
pub fn global_cache() -> &'static RwLock<SpriteMeshCache> {
    GLOBAL_MESH_CACHE.get_or_init(|| {
        let mut cache = SpriteMeshCache::new();
        cache.is_global = true;
        RwLock::new(cache)
    })
}

/// Fast lock-free check of whether the global [`SpriteMeshCache`] currently holds any entries.
#[inline]
pub fn has_cached_meshes() -> bool {
    GLOBAL_CACHED_MESH_COUNT.load(Ordering::Acquire) != 0
}

#[inline]
pub fn global_cached_mesh_count() -> usize {
    GLOBAL_CACHED_MESH_COUNT.load(Ordering::Acquire)
}

#[inline]
pub fn global_cached_bytes() -> usize {
    GLOBAL_CACHED_BYTES.load(Ordering::Relaxed)
}

#[inline]
pub fn global_pool() -> &'static Mutex<SpriteBatchPool> {
    GLOBAL_HANDLE_POOL.get_or_init(|| Mutex::new(SpriteBatchPool::default()))
}

/// Quantizes a `DrawTint::Vertices` color identically to `unbound-render`'s `vertex_tint`
/// (each channel clamped to `0..=1`, multiplied by `255`, rounded half-up, divided by `255`;
/// `NaN` maps to `0.0`).
#[inline]
pub fn quantize_sprite_color(color: [f32; 4]) -> [f32; 4] {
    color.map(|c| {
        if c.is_nan() {
            0.0
        } else {
            (c.clamp(0.0, 1.0) * 255.0 + 0.5).floor() / 255.0
        }
    })
}

#[inline]
fn is_affine(m: &[f32; 16]) -> bool {
    m[3] == 0.0 && m[7] == 0.0 && m[11] == 0.0 && m[15] == 1.0
}

#[inline]
fn is_identity(m: &[f32; 16]) -> bool {
    m[0] == 1.0
        && m[1] == 0.0
        && m[2] == 0.0
        && m[3] == 0.0
        && m[4] == 0.0
        && m[5] == 1.0
        && m[6] == 0.0
        && m[7] == 0.0
        && m[8] == 0.0
        && m[9] == 0.0
        && m[10] == 1.0
        && m[11] == 0.0
        && m[12] == 0.0
        && m[13] == 0.0
        && m[14] == 0.0
        && m[15] == 1.0
}

#[inline(always)]
fn write_f32s<const N: usize>(dst: &mut [u8], vals: [f32; N]) {
    debug_assert!(dst.len() >= N * 4);
    // SAFETY: `[f32; N]` has no padding and `dst` has at least `N * 4` writable bytes.
    unsafe {
        std::ptr::copy_nonoverlapping(vals.as_ptr().cast::<u8>(), dst.as_mut_ptr(), N * 4);
    }
}

#[inline(always)]
fn fill_f32_tuple<const N: usize>(dst: &mut [u8], count: usize, vals: [f32; N]) {
    let stride = N * 4;
    debug_assert!(dst.len() >= count * stride);
    // SAFETY: `[f32; N]` has no padding and `dst` has at least `count * N * 4` writable bytes.
    unsafe {
        let mut p = dst.as_mut_ptr();
        let src = vals.as_ptr().cast::<u8>();
        for _ in 0..count {
            std::ptr::copy_nonoverlapping(src, p, stride);
            p = p.add(stride);
        }
    }
}

#[inline(always)]
fn transform_positions_into(positions: &[[f32; 3]], m: &[f32; 16], dst: &mut [u8]) -> u32 {
    debug_assert!(dst.len() >= positions.len() * POS_BYTES);
    #[cfg(target_arch = "aarch64")]
    {
        use std::arch::aarch64::{
            vaddq_f32, vandq_u32, vdupq_n_u32, vget_low_f32, vgetq_lane_f32, vgetq_lane_u32,
            vld1q_f32, vmulq_n_f32, vorrq_u32, vreinterpretq_u32_f32, vst1_f32,
        };
        // SAFETY: NEON is mandatory on aarch64; `dst` has `positions.len() * 12` writable bytes.
        // Uses `vmulq_n_f32` + `vaddq_f32` (non-FMA) in exact left-to-right order so IEEE 754
        // rounding is bit-for-bit identical to scalar `m[0]*p[0] + m[4]*p[1] + m[8]*p[2] + m[12]`.
        unsafe {
            let col0 = [m[0], m[1], m[2], 0.0];
            let col1 = [m[4], m[5], m[6], 0.0];
            let col2 = [m[8], m[9], m[10], 0.0];
            let col3 = [m[12], m[13], m[14], 0.0];
            let c0 = vld1q_f32(col0.as_ptr());
            let c1 = vld1q_f32(col1.as_ptr());
            let c2 = vld1q_f32(col2.as_ptr());
            let c3 = vld1q_f32(col3.as_ptr());
            let abs_mask = vdupq_n_u32(0x7FFF_FFFF);
            let mut nonzero = vdupq_n_u32(0);
            let mut out = dst.as_mut_ptr();
            for p in positions {
                let r = vaddq_f32(
                    vaddq_f32(
                        vaddq_f32(vmulq_n_f32(c0, p[0]), vmulq_n_f32(c1, p[1])),
                        vmulq_n_f32(c2, p[2]),
                    ),
                    c3,
                );
                nonzero = vorrq_u32(nonzero, vandq_u32(vreinterpretq_u32_f32(r), abs_mask));
                vst1_f32(out.cast::<f32>(), vget_low_f32(r));
                std::ptr::write_unaligned(out.add(8).cast::<f32>(), vgetq_lane_f32::<2>(r));
                out = out.add(POS_BYTES);
            }
            vgetq_lane_u32::<0>(nonzero)
                | vgetq_lane_u32::<1>(nonzero)
                | vgetq_lane_u32::<2>(nonzero)
        }
    }
    #[cfg(not(target_arch = "aarch64"))]
    {
        let mut nonzero_bits = 0u32;
        let mut p_off = 0usize;
        for p in positions {
            let wx = m[0] * p[0] + m[4] * p[1] + m[8] * p[2] + m[12];
            let wy = m[1] * p[0] + m[5] * p[1] + m[9] * p[2] + m[13];
            let wz = m[2] * p[0] + m[6] * p[1] + m[10] * p[2] + m[14];
            nonzero_bits |= (wx.to_bits() | wy.to_bits() | wz.to_bits()) & 0x7FFF_FFFF;
            write_f32s(&mut dst[p_off..p_off + POS_BYTES], [wx, wy, wz]);
            p_off += POS_BYTES;
        }
        nonzero_bits
    }
}

#[inline(always)]
fn copy_f32_arrays<const N: usize>(dst: &mut [u8], src: &[[f32; N]]) {
    let bytes = src.len() * N * 4;
    debug_assert!(dst.len() >= bytes);
    // SAFETY: `[[f32; N]]` is tightly packed f32 data with no padding.
    unsafe {
        std::ptr::copy_nonoverlapping(src.as_ptr().cast::<u8>(), dst.as_mut_ptr(), bytes);
    }
}

#[inline]
fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

#[inline]
fn normalize_or_fallback(v: [f32; 3], fallback: [f32; 3]) -> [f32; 3] {
    let len_sq = v[0] * v[0] + v[1] * v[1] + v[2] * v[2];
    if len_sq > 1e-24 && len_sq.is_finite() {
        let inv = 1.0 / len_sq.sqrt();
        [v[0] * inv, v[1] * inv, v[2] * inv]
    } else {
        fallback
    }
}

/// Packs `items` directly into 7-section SoA `vertex_bytes` and `indices_out`.
/// Returns `all_positions_zero`.
pub fn pack_sprite_chunk_soa(
    cache: &SpriteMeshCache,
    items: &[NativeSpriteBatchItem],
    total_verts: u32,
    total_indices: u32,
    vertex_bytes: &mut [u8],
    indices_out: &mut Vec<u32>,
) -> bool {
    let touch = cache.next_touch();
    let mut resolved = Vec::with_capacity(items.len());
    for item in items {
        resolved.push(
            cache
                .get_with_touch(item.mesh_handle, touch)
                .expect("verified cached in planning pass"),
        );
    }
    pack_sprite_chunk_soa_resolved(
        items,
        &resolved,
        total_verts,
        total_indices,
        vertex_bytes,
        indices_out,
    )
}

fn pack_sprite_chunk_soa_resolved(
    items: &[NativeSpriteBatchItem],
    meshes: &[&CachedSpriteMesh],
    total_verts: u32,
    total_indices: u32,
    vertex_bytes: &mut [u8],
    indices_out: &mut Vec<u32>,
) -> bool {
    let sections = SoaSections::of(total_verts);
    debug_assert!(vertex_bytes.len() >= sections.total_bytes as usize);
    debug_assert_eq!(items.len(), meshes.len());

    let n = total_verts as usize;
    let pos_end = n * POS_BYTES;
    let uv0_start = sections.uv0_offset as usize;
    let uv0_end = uv0_start + n * UV0_BYTES;
    let nt_start = sections.nt_offset as usize;
    let nt_end = nt_start + n * NT_BYTES;
    let color_start = sections.color_offset as usize;
    let color_end = color_start + n * COLOR_BYTES;
    let uv1_start = sections.uv1_offset as usize;
    let uv1_end = uv1_start + n * UV_BYTES;
    let uv2_start = sections.uv2_offset as usize;
    let uv2_end = uv2_start + n * UV_BYTES;
    let uv3_start = sections.uv3_offset as usize;
    let uv3_end = uv3_start + n * UV_BYTES;
    let total = sections.total_bytes as usize;

    // Zero any alignment padding gaps between sections.
    vertex_bytes[pos_end..uv0_start].fill(0);
    vertex_bytes[uv0_end..nt_start].fill(0);
    vertex_bytes[nt_end..color_start].fill(0);
    vertex_bytes[color_end..uv1_start].fill(0);
    vertex_bytes[uv1_end..uv2_start].fill(0);
    vertex_bytes[uv2_end..uv3_start].fill(0);
    vertex_bytes[uv3_end..total].fill(0);

    let (pos_sec, rest) = vertex_bytes.split_at_mut(uv0_start);
    let (uv0_sec, rest) = rest.split_at_mut(nt_start - uv0_start);
    let (nt_sec, rest) = rest.split_at_mut(color_start - nt_start);
    let (color_sec, rest) = rest.split_at_mut(uv1_start - color_start);
    let (uv1_sec, rest) = rest.split_at_mut(uv2_start - uv1_start);
    let (uv2_sec, uv3_sec) = rest.split_at_mut(uv3_start - uv2_start);

    let any_uv123 = meshes.iter().any(|m| !m.uv123.is_empty());

    let actual_indices: usize = meshes.iter().map(|m| m.indices.len()).sum();
    indices_out.clear();
    indices_out.reserve(actual_indices.max(total_indices as usize));
    let mut idx_written = 0usize;
    let idx_ptr = indices_out.as_mut_ptr();

    let mut base_v: usize = 0;
    let mut pos_nonzero_bits: u32 = 0;

    for (item, &mesh) in items.iter().zip(meshes.iter()) {
        let vcount = mesh.positions.len();

        // Section 1: UV0 is transform-independent -> bulk memcpy or zero-fill on ALL paths.
        let u_start = base_v * UV0_BYTES;
        let has_uv0 = !mesh.uv0.is_empty();
        if has_uv0 {
            copy_f32_arrays(
                &mut uv0_sec[u_start..u_start + vcount * UV0_BYTES],
                &mesh.uv0,
            );
        } else {
            uv0_sec[u_start..u_start + vcount * UV0_BYTES].fill(0);
        }

        // Sections 4..6: only populate per-sprite when at least one mesh in the chunk has UV1..3;
        // otherwise bulk copy UV0 -> UV1/2/3 once after the loop.
        if any_uv123 {
            if !mesh.uv123.is_empty() {
                for i in 0..vcount {
                    let extra = mesh.uv123[i];
                    let u_off = (base_v + i) * UV_BYTES;
                    write_f32s(&mut uv1_sec[u_off..u_off + UV_BYTES], extra[0]);
                    write_f32s(&mut uv2_sec[u_off..u_off + UV_BYTES], extra[1]);
                    write_f32s(&mut uv3_sec[u_off..u_off + UV_BYTES], extra[2]);
                }
            } else {
                let u_bytes = vcount * UV_BYTES;
                let src = &uv0_sec[u_start..u_start + u_bytes];
                uv1_sec[u_start..u_start + u_bytes].copy_from_slice(src);
                uv2_sec[u_start..u_start + u_bytes].copy_from_slice(src);
                uv3_sec[u_start..u_start + u_bytes].copy_from_slice(src);
            }
        }

        // Section 3: Color (transform-independent; uniform fast path covers almost all sprites).
        let bake_color = item.bake_color != 0;
        let q_color = if bake_color {
            quantize_sprite_color(item.color)
        } else {
            DEFAULT_COLOR
        };
        if let Some(uc) = mesh.uniform_color {
            let c = if bake_color {
                [
                    uc[0] * q_color[0],
                    uc[1] * q_color[1],
                    uc[2] * q_color[2],
                    uc[3] * q_color[3],
                ]
            } else {
                uc
            };
            let c_start = base_v * COLOR_BYTES;
            fill_f32_tuple(
                &mut color_sec[c_start..c_start + vcount * COLOR_BYTES],
                vcount,
                c,
            );
        } else if !bake_color {
            let c_start = base_v * COLOR_BYTES;
            copy_f32_arrays(
                &mut color_sec[c_start..c_start + vcount * COLOR_BYTES],
                &mesh.colors,
            );
        } else {
            let mut off = base_v * COLOR_BYTES;
            for mc in mesh.colors.iter() {
                write_f32s(
                    &mut color_sec[off..off + COLOR_BYTES],
                    [
                        mc[0] * q_color[0],
                        mc[1] * q_color[1],
                        mc[2] * q_color[2],
                        mc[3] * q_color[3],
                    ],
                );
                off += COLOR_BYTES;
            }
        }

        // If `mirrored != 0`, pre-multiply by F = diag(-1, 1, 1, 1) (negate row 0) so
        // `det(m) >= 0` and the emitted draw uses `model = F`.
        let mut m = item.model;
        if item.mirrored != 0 {
            m[0] = -m[0];
            m[4] = -m[4];
            m[8] = -m[8];
            m[12] = -m[12];
        }

        let identity_xform = item.mirrored == 0 && is_identity(&m);
        if identity_xform {
            // Section 0: Position (bulk memcpy)
            let p_start = base_v * POS_BYTES;
            copy_f32_arrays(
                &mut pos_sec[p_start..p_start + vcount * POS_BYTES],
                &mesh.positions,
            );
            if !mesh.all_positions_zero {
                pos_nonzero_bits |= 1;
            }

            // Section 2: Normal + Tangent
            if let (Some(wn), Some(wt)) = (mesh.uniform_normal, mesh.uniform_tangent) {
                let nt = [wn[0], wn[1], wn[2], wt[0], wt[1], wt[2], wt[3]];
                let nt_start = base_v * NT_BYTES;
                fill_f32_tuple(
                    &mut nt_sec[nt_start..nt_start + vcount * NT_BYTES],
                    vcount,
                    nt,
                );
            } else {
                let has_normals = !mesh.normals.is_empty();
                let has_tangents = !mesh.tangents.is_empty();
                let mut off = base_v * NT_BYTES;
                for i in 0..vcount {
                    let wn = if has_normals {
                        mesh.normals[i]
                    } else {
                        DEFAULT_NORMAL
                    };
                    let wt = if has_tangents {
                        mesh.tangents[i]
                    } else {
                        DEFAULT_TANGENT
                    };
                    write_f32s(
                        &mut nt_sec[off..off + NT_BYTES],
                        [wn[0], wn[1], wn[2], wt[0], wt[1], wt[2], wt[3]],
                    );
                    off += NT_BYTES;
                }
            }
        } else {
            let col0 = [m[0], m[1], m[2]];
            let col1 = [m[4], m[5], m[6]];
            let col2 = [m[8], m[9], m[10]];
            // Cofactor matrix columns: C = det(A) * (A^-1)^T. Since det(A) >= 0, normalizing C * n
            // yields exact `UnityObjectToWorldNormal(n)` even under non-uniform scale or scale.z = 0.
            let cof0 = cross(col1, col2);
            let cof1 = cross(col2, col0);
            let cof2 = cross(col0, col1);

            // Section 0: Transform positions tightly.
            let p_start = base_v * POS_BYTES;
            pos_nonzero_bits |= transform_positions_into(
                &mesh.positions,
                &m,
                &mut pos_sec[p_start..p_start + vcount * POS_BYTES],
            );

            // Section 2: Normal + Tangent (compute once per sprite when uniform!).
            if let (Some(n0), Some(t0)) = (mesh.uniform_normal, mesh.uniform_tangent) {
                let wn = normalize_or_fallback(
                    [
                        cof0[0] * n0[0] + cof1[0] * n0[1] + cof2[0] * n0[2],
                        cof0[1] * n0[0] + cof1[1] * n0[1] + cof2[1] * n0[2],
                        cof0[2] * n0[0] + cof1[2] * n0[1] + cof2[2] * n0[2],
                    ],
                    n0,
                );
                let txyz = normalize_or_fallback(
                    [
                        col0[0] * t0[0] + col1[0] * t0[1] + col2[0] * t0[2],
                        col0[1] * t0[0] + col1[1] * t0[1] + col2[1] * t0[2],
                        col0[2] * t0[0] + col1[2] * t0[1] + col2[2] * t0[2],
                    ],
                    [t0[0], t0[1], t0[2]],
                );
                let nt = [wn[0], wn[1], wn[2], txyz[0], txyz[1], txyz[2], t0[3]];
                let nt_start = base_v * NT_BYTES;
                fill_f32_tuple(
                    &mut nt_sec[nt_start..nt_start + vcount * NT_BYTES],
                    vcount,
                    nt,
                );
            } else {
                let uni_wn = mesh.uniform_normal.map(|n0| {
                    normalize_or_fallback(
                        [
                            cof0[0] * n0[0] + cof1[0] * n0[1] + cof2[0] * n0[2],
                            cof0[1] * n0[0] + cof1[1] * n0[1] + cof2[1] * n0[2],
                            cof0[2] * n0[0] + cof1[2] * n0[1] + cof2[2] * n0[2],
                        ],
                        n0,
                    )
                });
                let uni_wt = mesh.uniform_tangent.map(|t0| {
                    let txyz = normalize_or_fallback(
                        [
                            col0[0] * t0[0] + col1[0] * t0[1] + col2[0] * t0[2],
                            col0[1] * t0[0] + col1[1] * t0[1] + col2[1] * t0[2],
                            col0[2] * t0[0] + col1[2] * t0[1] + col2[2] * t0[2],
                        ],
                        [t0[0], t0[1], t0[2]],
                    );
                    [txyz[0], txyz[1], txyz[2], t0[3]]
                });
                let mut nt_off = base_v * NT_BYTES;
                for i in 0..vcount {
                    let wn = if let Some(u) = uni_wn {
                        u
                    } else {
                        let n0 = mesh.normals[i];
                        normalize_or_fallback(
                            [
                                cof0[0] * n0[0] + cof1[0] * n0[1] + cof2[0] * n0[2],
                                cof0[1] * n0[0] + cof1[1] * n0[1] + cof2[1] * n0[2],
                                cof0[2] * n0[0] + cof1[2] * n0[1] + cof2[2] * n0[2],
                            ],
                            n0,
                        )
                    };
                    let wt = if let Some(u) = uni_wt {
                        u
                    } else {
                        let t0 = mesh.tangents[i];
                        let txyz = normalize_or_fallback(
                            [
                                col0[0] * t0[0] + col1[0] * t0[1] + col2[0] * t0[2],
                                col0[1] * t0[0] + col1[1] * t0[1] + col2[1] * t0[2],
                                col0[2] * t0[0] + col1[2] * t0[1] + col2[2] * t0[2],
                            ],
                            [t0[0], t0[1], t0[2]],
                        );
                        [txyz[0], txyz[1], txyz[2], t0[3]]
                    };
                    write_f32s(
                        &mut nt_sec[nt_off..nt_off + NT_BYTES],
                        [wn[0], wn[1], wn[2], wt[0], wt[1], wt[2], wt[3]],
                    );
                    nt_off += NT_BYTES;
                }
            }
        }

        let base_u32 = base_v as u32;
        // SAFETY: `indices_out.reserve(actual_indices.max(total_indices as usize))` guarantees
        // at least `actual_indices` writable u32s across all resolved meshes in this chunk.
        unsafe {
            let mut p = idx_ptr.add(idx_written);
            for &idx in mesh.indices.iter() {
                p.write(base_u32 + idx);
                p = p.add(1);
            }
        }
        idx_written += mesh.indices.len();
        base_v += vcount;
    }

    // SAFETY: `idx_written == actual_indices` elements initialized in `indices_out`.
    unsafe {
        indices_out.set_len(idx_written);
    }

    if !any_uv123 {
        let uv_bytes = n * UV_BYTES;
        let src = &uv0_sec[..uv_bytes];
        uv1_sec[..uv_bytes].copy_from_slice(src);
        uv2_sec[..uv_bytes].copy_from_slice(src);
        uv3_sec[..uv_bytes].copy_from_slice(src);
    }

    pos_nonzero_bits == 0
}

/// Plans and builds merged SoA chunks for a contiguous run of compatible sprite draws.
///
/// For each merged chunk (`item_count >= 2`), invokes `upload_chunk(handle, total_verts,
/// total_indices, pack_fn)` where `pack_fn` fills the caller's pooled vertex/index buffers
/// directly in-place and returns `all_positions_zero`. Any uncached/ineligible item or
/// trailing 1-item chunk is emitted as a passthrough (`mesh_handle == 0`).
///
/// Returns the number of chunks written into `out_chunks`.
pub fn build_sprite_batch<F>(
    cache: &SpriteMeshCache,
    pool: &mut SpriteBatchPool,
    items: &[NativeSpriteBatchItem],
    out_chunks: &mut [NativeSpriteBatchChunk],
    mut upload_chunk: F,
) -> usize
where
    F: FnMut(u64, u32, u32, &mut dyn FnMut(&mut [u8], &mut Vec<u32>) -> bool),
{
    let count = items.len();
    if count == 0 || out_chunks.is_empty() {
        return 0;
    }

    // One atomic touch increment per batch call instead of 3-5 per sprite.
    let touch = cache.next_touch();
    let mut last_handle = 0u64;
    let mut last_mesh: Option<&CachedSpriteMesh> = None;

    let mut resolve_mesh = |handle: u64| -> Option<&CachedSpriteMesh> {
        if handle == last_handle && handle != 0 {
            return last_mesh;
        }
        let m = cache.get_with_touch(handle, touch);
        last_handle = handle;
        last_mesh = m;
        m
    };

    // Move reusable resolved-pointer scratch out temporarily so `pool` can be borrowed cleanly
    // while holding `&[&CachedSpriteMesh]` references bounded to `cache`'s lifetime.
    let mut resolved_ptrs = std::mem::take(&mut pool.resolved_meshes_scratch.0);
    let guard = ScratchMeshGuard(&mut resolved_ptrs);

    let mut chunk_count = 0usize;
    let mut i = 0usize;
    while i < count {
        if chunk_count >= out_chunks.len() {
            break;
        }
        // Check if `items[i]` is eligible to start a merged chunk.
        if !is_affine(&items[i].model) {
            out_chunks[chunk_count] = NativeSpriteBatchChunk {
                mesh_handle: 0,
                first_item: i as u32,
                item_count: 1,
                triangles: 0,
                vertices: 0,
            };
            chunk_count += 1;
            i += 1;
            continue;
        }
        let Some(first_mesh) = resolve_mesh(items[i].mesh_handle) else {
            out_chunks[chunk_count] = NativeSpriteBatchChunk {
                mesh_handle: 0,
                first_item: i as u32,
                item_count: 1,
                triangles: 0,
                vertices: 0,
            };
            chunk_count += 1;
            i += 1;
            continue;
        };

        let start = i;
        let mut total_verts = first_mesh.positions.len() as u32;
        let mut total_indices = first_mesh.indices.len() as u32;
        guard.0.clear();
        guard.0.push(first_mesh as *const CachedSpriteMesh);

        let mut j = i + 1;
        while j < count {
            if !is_affine(&items[j].model) {
                break;
            }
            let Some(m) = resolve_mesh(items[j].mesh_handle) else {
                break;
            };
            let v = m.positions.len() as u32;
            let idx = m.indices.len() as u32;
            if total_verts.saturating_add(v) > MAX_BATCH_VERTICES {
                break;
            }
            total_verts += v;
            total_indices += idx;
            guard.0.push(m as *const CachedSpriteMesh);
            j += 1;
        }

        let item_count = j - start;
        if item_count < 2 {
            out_chunks[chunk_count] = NativeSpriteBatchChunk {
                mesh_handle: 0,
                first_item: start as u32,
                item_count: 1,
                triangles: 0,
                vertices: 0,
            };
            chunk_count += 1;
            i = j;
            continue;
        }

        let slice = &items[start..j];
        // SAFETY: Every pointer in `guard.0` came from `&CachedSpriteMesh` borrowed from `cache`,
        // which stays immutably borrowed for the entire duration of `build_sprite_batch`.
        let resolved_meshes: &[&CachedSpriteMesh] = unsafe {
            std::slice::from_raw_parts(guard.0.as_ptr().cast::<&CachedSpriteMesh>(), guard.0.len())
        };

        let chunk_hash = hash_batch_slice_resolved(slice, resolved_meshes);
        if let Some((handle, triangles, reported_verts)) =
            pool.lookup_cached_batch_resolved(chunk_hash, slice, resolved_meshes)
        {
            out_chunks[chunk_count] = NativeSpriteBatchChunk {
                mesh_handle: handle,
                first_item: start as u32,
                item_count: item_count as u32,
                triangles,
                vertices: reported_verts,
            };
            chunk_count += 1;
            i = j;
            continue;
        }

        let Some(handle) = pool.next_handle() else {
            out_chunks[chunk_count] = NativeSpriteBatchChunk {
                mesh_handle: 0,
                first_item: start as u32,
                item_count: item_count as u32,
                triangles: 0,
                vertices: 0,
            };
            chunk_count += 1;
            i = j;
            continue;
        };
        let mut pack = |vbuf: &mut [u8], ibuf: &mut Vec<u32>| -> bool {
            pack_sprite_chunk_soa_resolved(
                slice,
                resolved_meshes,
                total_verts,
                total_indices,
                vbuf,
                ibuf,
            )
        };
        upload_chunk(handle, total_verts, total_indices, &mut pack);

        let triangles = total_indices / 3;
        let reported_verts = total_verts.min(triangles.saturating_mul(3));
        pool.retain_cached_batch_resolved(
            chunk_hash,
            handle,
            triangles,
            reported_verts,
            slice,
            resolved_meshes,
        );
        out_chunks[chunk_count] = NativeSpriteBatchChunk {
            mesh_handle: handle,
            first_item: start as u32,
            item_count: item_count as u32,
            triangles,
            vertices: reported_verts,
        };
        chunk_count += 1;
        i = j;
    }

    drop(guard);
    pool.resolved_meshes_scratch.0 = resolved_ptrs;
    chunk_count
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identity() -> [f32; 16] {
        [
            1.0, 0.0, 0.0, 0.0, //
            0.0, 1.0, 0.0, 0.0, //
            0.0, 0.0, 1.0, 0.0, //
            0.0, 0.0, 0.0, 1.0, //
        ]
    }

    fn translation_scale(tx: f32, ty: f32, tz: f32, sx: f32, sy: f32, sz: f32) -> [f32; 16] {
        [
            sx, 0.0, 0.0, 0.0, //
            0.0, sy, 0.0, 0.0, //
            0.0, 0.0, sz, 0.0, //
            tx, ty, tz, 1.0, //
        ]
    }

    fn read_f32(bytes: &[u8], off: usize) -> f32 {
        f32::from_ne_bytes(bytes[off..off + 4].try_into().unwrap())
    }

    fn insert_quad(
        cache: &mut SpriteMeshCache,
        handle: u64,
        u_offset: f32,
        color: Option<[f32; 4]>,
    ) {
        let positions = [
            [-0.5, -0.5, 0.0],
            [-0.5, 0.5, 0.0],
            [0.5, 0.5, 0.0],
            [0.5, -0.5, 0.0],
        ];
        let normals = [[0.0, 0.0, -1.0]; 4];
        let tangents = [[1.0, 0.0, 0.0, -1.0]; 4];
        let colors = color.map_or_else(Vec::new, |c| vec![c; 4]);
        let uv0 = [
            [u_offset, 0.0, 0.0, 0.0],
            [u_offset, 1.0, 0.0, 0.0],
            [u_offset + 0.5, 1.0, 0.0, 0.0],
            [u_offset + 0.5, 0.0, 0.0, 0.0],
        ];
        let indices = [0u32, 1, 2, 2, 3, 0];
        cache.cache_mesh(
            handle,
            &positions,
            &normals,
            &tangents,
            &colors,
            &uv0,
            &[],
            &[],
            &[],
            false,
            &indices,
            true,
        );
    }

    #[test]
    fn merges_multiple_sprites_with_baked_quantized_colors_and_uvs() {
        let mut cache = SpriteMeshCache::new();
        let mut pool = SpriteBatchPool::default();
        insert_quad(&mut cache, 10, 0.0, None);
        insert_quad(&mut cache, 11, 0.5, Some([0.5, 1.0, 1.0, 1.0]));

        let items = [
            NativeSpriteBatchItem {
                mesh_handle: 10,
                model: translation_scale(2.0, 3.0, 0.5, 2.0, 4.0, 1.0),
                color: [0.5, 0.0, 1.5, -0.2],
                bake_color: 1,
                mirrored: 0,
                _pad: [0; 2],
            },
            NativeSpriteBatchItem {
                mesh_handle: 11,
                model: translation_scale(-1.0, 0.0, 0.0, 1.0, 1.0, 1.0),
                color: [1.0, 0.502, f32::NAN, 0.3],
                bake_color: 1,
                mirrored: 0,
                _pad: [0; 2],
            },
        ];

        let mut chunks = [NativeSpriteBatchChunk::default(); 4];
        let mut uploaded: Vec<(u64, Vec<u8>, Vec<u32>, bool)> = Vec::new();
        let n = build_sprite_batch(&cache, &mut pool, &items, &mut chunks, |h, v, idx, pack| {
            let sec = SoaSections::of(v);
            let mut vb = vec![0u8; sec.total_bytes as usize];
            let mut ib = Vec::with_capacity(idx as usize);
            let zero = pack(&mut vb, &mut ib);
            uploaded.push((h, vb, ib, zero));
        });

        assert_eq!(n, 1);
        assert_eq!(chunks[0].mesh_handle, SPRITE_BATCH_HANDLE_BASE);
        assert_eq!(chunks[0].first_item, 0);
        assert_eq!(chunks[0].item_count, 2);
        assert_eq!(chunks[0].triangles, 4);
        assert_eq!(chunks[0].vertices, 8);
        assert_eq!(uploaded.len(), 1);

        let (_, vb, ib, all_zero) = &uploaded[0];
        assert!(!all_zero);
        assert_eq!(ib.as_slice(), &[0, 1, 2, 2, 3, 0, 4, 5, 6, 6, 7, 4]);

        // Sprite 0 vertex 0: (-0.5*2 + 2, -0.5*4 + 3, 0.5) = (1.0, 1.0, 0.5)
        assert_eq!(read_f32(vb, 0), 1.0);
        assert_eq!(read_f32(vb, 4), 1.0);
        assert_eq!(read_f32(vb, 8), 0.5);

        // Sprite 0 baked color: [128/255, 0, 1.0, 0.0]
        let sec = SoaSections::of(8);
        let c0 = sec.color_offset as usize;
        assert!((read_f32(vb, c0) - 128.0 / 255.0).abs() < 1e-6);
        assert_eq!(read_f32(vb, c0 + 4), 0.0);
        assert_eq!(read_f32(vb, c0 + 8), 1.0);
        assert_eq!(read_f32(vb, c0 + 12), 0.0);
        // UV1 aliases UV0
        assert_eq!(read_f32(vb, sec.uv1_offset as usize), 0.0);

        // Sprite 1 vertex 4 color: mesh [0.5, 1, 1, 1] * quantized([1, 0.502, NaN, 0.3])
        let c4 = sec.color_offset as usize + 4 * COLOR_BYTES;
        assert!((read_f32(vb, c4) - 0.5).abs() < 1e-6);
        assert!((read_f32(vb, c4 + 4) - 128.0 / 255.0).abs() < 1e-6);
        assert_eq!(read_f32(vb, c4 + 8), 0.0);
        assert!((read_f32(vb, c4 + 12) - 77.0 / 255.0).abs() < 1e-6);
    }

    #[test]
    fn mirrored_batch_preserves_world_positions_and_normal_orientation() {
        let mut cache = SpriteMeshCache::new();
        let mut pool = SpriteBatchPool::default();
        insert_quad(&mut cache, 20, 0.0, None);

        // Negative X scale (det < 0)
        let model = translation_scale(5.0, 2.0, 0.0, -2.0, 3.0, 1.0);
        let items = [
            NativeSpriteBatchItem {
                mesh_handle: 20,
                model,
                color: [1.0; 4],
                bake_color: 0,
                mirrored: 1,
                _pad: [0; 2],
            },
            NativeSpriteBatchItem {
                mesh_handle: 20,
                model,
                color: [1.0; 4],
                bake_color: 0,
                mirrored: 1,
                _pad: [0; 2],
            },
        ];

        let mut chunks = [NativeSpriteBatchChunk::default(); 2];
        let mut vb_out = Vec::new();
        let n = build_sprite_batch(&cache, &mut pool, &items, &mut chunks, |_, v, idx, pack| {
            let sec = SoaSections::of(v);
            let mut vb = vec![0u8; sec.total_bytes as usize];
            let mut ib = Vec::with_capacity(idx as usize);
            pack(&mut vb, &mut ib);
            vb_out = vb;
        });
        assert_eq!(n, 1);

        // World pos of (-0.5, -0.5, 0) under model is (-0.5 * -2 + 5, -0.5 * 3 + 2, 0) = (6.0, 0.5, 0).
        // Baked pos is F * world = (-6.0, 0.5, 0), so F * baked = (6.0, 0.5, 0)!
        assert_eq!(read_f32(&vb_out, 0), -6.0);
        assert_eq!(read_f32(&vb_out, 4), 0.5);
        assert_eq!(read_f32(&vb_out, 8), 0.0);

        // Normal under F*model (det > 0): still (0, 0, -1), finite.
        let sec = SoaSections::of(8);
        let nt = sec.nt_offset as usize;
        assert_eq!(read_f32(&vb_out, nt), 0.0);
        assert_eq!(read_f32(&vb_out, nt + 4), 0.0);
        assert_eq!(read_f32(&vb_out, nt + 8), -1.0);
        // Tangent under F*model: col0 of F*model is (+2, 0, 0) -> normalized (+1, 0, 0), w=-1.
        assert_eq!(read_f32(&vb_out, nt + 12), 1.0);
        assert_eq!(read_f32(&vb_out, nt + 24), -1.0);
    }

    #[test]
    fn handles_zero_z_scale_and_degenerate_scale_without_nan() {
        let mut cache = SpriteMeshCache::new();
        let mut pool = SpriteBatchPool::default();
        insert_quad(&mut cache, 30, 0.0, None);

        let items = [
            NativeSpriteBatchItem {
                mesh_handle: 30,
                model: translation_scale(0.0, 0.0, 0.0, 1.0, 1.0, 0.0),
                color: [1.0; 4],
                bake_color: 1,
                mirrored: 0,
                _pad: [0; 2],
            },
            NativeSpriteBatchItem {
                mesh_handle: 30,
                model: translation_scale(1.0, 0.0, 0.0, 0.0, 0.0, 0.0),
                color: [1.0; 4],
                bake_color: 1,
                mirrored: 0,
                _pad: [0; 2],
            },
        ];

        let mut chunks = [NativeSpriteBatchChunk::default(); 2];
        let mut vb_out = Vec::new();
        let n = build_sprite_batch(&cache, &mut pool, &items, &mut chunks, |_, v, idx, pack| {
            let sec = SoaSections::of(v);
            let mut vb = vec![0u8; sec.total_bytes as usize];
            let mut ib = Vec::with_capacity(idx as usize);
            pack(&mut vb, &mut ib);
            vb_out = vb;
        });
        assert_eq!(n, 1);
        for chunk in vb_out.chunks_exact(4) {
            let f = f32::from_ne_bytes(chunk.try_into().unwrap());
            assert!(f.is_finite(), "found non-finite float in packed vertices");
        }
        let sec = SoaSections::of(8);
        // scale.z == 0 preserves normal (0, 0, -1).
        assert_eq!(read_f32(&vb_out, sec.nt_offset as usize + 8), -1.0);
    }

    #[test]
    fn splits_huge_runs_over_max_batch_vertices_and_passes_through_uncached() {
        let mut cache = SpriteMeshCache::new();
        let mut pool = SpriteBatchPool::default();
        insert_quad(&mut cache, 40, 0.0, None);

        // 16_384 quads = 65_536 verts (> MAX_BATCH_VERTICES = 65_532) -> splits into 16_383 + 1 passthrough
        // Add 2 more quads after -> 16_383 + 3 = 2 merged chunks!
        let mut items = vec![
            NativeSpriteBatchItem {
                mesh_handle: 40,
                model: identity(),
                color: [1.0; 4],
                bake_color: 1,
                mirrored: 0,
                _pad: [0; 2],
            };
            16_386
        ];
        // Insert an uncached handle in the middle of the second chunk.
        items[16_384].mesh_handle = 9999;

        let mut chunks = [NativeSpriteBatchChunk::default(); 8];
        let mut upload_calls = 0usize;
        let n = build_sprite_batch(&cache, &mut pool, &items, &mut chunks, |_, v, idx, pack| {
            upload_calls += 1;
            let sec = SoaSections::of(v);
            let mut vb = vec![0u8; sec.total_bytes as usize];
            let mut ib = Vec::with_capacity(idx as usize);
            pack(&mut vb, &mut ib);
        });

        assert_eq!(n, 4);
        assert_eq!(upload_calls, 1);
        // Chunk 0: 16_383 merged quads (65_532 verts)
        assert_eq!(chunks[0].mesh_handle, SPRITE_BATCH_HANDLE_BASE);
        assert_eq!(chunks[0].first_item, 0);
        assert_eq!(chunks[0].item_count, 16_383);
        assert_eq!(chunks[0].vertices, 65_532);
        // Chunk 1: single item 16_383 before uncached item -> passthrough
        assert_eq!(chunks[1].mesh_handle, 0);
        assert_eq!(chunks[1].first_item, 16_383);
        assert_eq!(chunks[1].item_count, 1);
        // Chunk 2: uncached item 16_384 -> passthrough
        assert_eq!(chunks[2].mesh_handle, 0);
        assert_eq!(chunks[2].first_item, 16_384);
        assert_eq!(chunks[2].item_count, 1);
        // Chunk 3: trailing single item 16_385 -> passthrough
        assert_eq!(chunks[3].mesh_handle, 0);
        assert_eq!(chunks[3].first_item, 16_385);
        assert_eq!(chunks[3].item_count, 1);
    }

    #[test]
    fn deformed_mesh_update_and_pool_idle_trim() {
        let mut cache = SpriteMeshCache::new();
        insert_quad(&mut cache, 50, 0.0, None);
        let moved = [
            [1.0, 2.0, 3.0],
            [1.0, 3.0, 3.0],
            [2.0, 3.0, 3.0],
            [2.0, 2.0, 3.0],
        ];
        cache.update_mesh_deformed(50, &moved, &[], &[]);
        assert_eq!(cache.get(50).unwrap().positions[0], [1.0, 2.0, 3.0]);
        cache.remove_mesh(50);
        assert!(cache.get(50).is_none());

        let mut pool = SpriteBatchPool::default();
        for _ in 0..80 {
            assert!(pool.next_handle().is_some());
        }
        let mut retired = Vec::new();
        for _ in 0..(DYNAMIC_HANDLE_IDLE_FRAMES - 1) {
            pool.end_frame(&mut retired);
            assert!(retired.is_empty());
        }
        pool.end_frame(&mut retired);
        assert_eq!(retired.len(), 80 - STEADY_DYNAMIC_HANDLES);
        assert_eq!(
            retired[0],
            SPRITE_BATCH_HANDLE_BASE + STEADY_DYNAMIC_HANDLES as u64
        );
    }

    #[test]
    fn pool_exhaustion_falls_back_to_passthrough_without_wrapping_in_flight_handles() {
        let mut cache = SpriteMeshCache::new();
        let mut pool = SpriteBatchPool::default();
        insert_quad(&mut cache, 60, 0.0, None);

        for slot in 0..MAX_DYNAMIC_HANDLES_PER_FRAME {
            assert_eq!(
                pool.next_handle(),
                Some(SPRITE_BATCH_HANDLE_BASE + slot as u64)
            );
        }
        assert_eq!(pool.next_handle(), None);

        let items = [NativeSpriteBatchItem {
            mesh_handle: 60,
            model: identity(),
            color: [1.0; 4],
            bake_color: 1,
            mirrored: 0,
            _pad: [0; 2],
        }; 3];
        let mut chunks = [NativeSpriteBatchChunk::default(); 2];
        let mut upload_calls = 0usize;
        let n = build_sprite_batch(&cache, &mut pool, &items, &mut chunks, |_, _, _, _| {
            upload_calls += 1;
        });
        assert_eq!(n, 1);
        assert_eq!(upload_calls, 0);
        assert_eq!(chunks[0].mesh_handle, 0);
        assert_eq!(chunks[0].first_item, 0);
        assert_eq!(chunks[0].item_count, 3);

        // After end_frame(), slot 0 is available again cleanly.
        let mut retired = Vec::new();
        pool.end_frame(&mut retired);
        assert_eq!(pool.next_handle(), Some(SPRITE_BATCH_HANDLE_BASE));
    }

    #[test]
    fn ffi_abi_sizes_and_offsets_match_managed() {
        assert_eq!(std::mem::size_of::<NativeSpriteBatchItem>(), 96);
        assert_eq!(std::mem::align_of::<NativeSpriteBatchItem>(), 8);
        assert_eq!(std::mem::offset_of!(NativeSpriteBatchItem, mesh_handle), 0);
        assert_eq!(std::mem::offset_of!(NativeSpriteBatchItem, model), 8);
        assert_eq!(std::mem::offset_of!(NativeSpriteBatchItem, color), 72);
        assert_eq!(std::mem::offset_of!(NativeSpriteBatchItem, bake_color), 88);
        assert_eq!(std::mem::offset_of!(NativeSpriteBatchItem, mirrored), 89);

        assert_eq!(std::mem::size_of::<NativeSpriteBatchChunk>(), 24);
        assert_eq!(std::mem::align_of::<NativeSpriteBatchChunk>(), 8);
        assert_eq!(std::mem::offset_of!(NativeSpriteBatchChunk, mesh_handle), 0);
        assert_eq!(std::mem::offset_of!(NativeSpriteBatchChunk, first_item), 8);
        assert_eq!(std::mem::offset_of!(NativeSpriteBatchChunk, item_count), 12);
        assert_eq!(std::mem::offset_of!(NativeSpriteBatchChunk, triangles), 16);
        assert_eq!(std::mem::offset_of!(NativeSpriteBatchChunk, vertices), 20);
    }

    #[test]
    fn unchanged_batch_reuses_cached_handle_and_invalidates_on_mesh_or_transform_change() {
        let mut cache = SpriteMeshCache::new();
        let mut pool = SpriteBatchPool::default();
        insert_quad(&mut cache, 70, 0.0, None);
        insert_quad(&mut cache, 71, 0.25, None);

        let mut items = [
            NativeSpriteBatchItem {
                mesh_handle: 70,
                model: identity(),
                color: [1.0; 4],
                bake_color: 1,
                mirrored: 0,
                _pad: [0; 2],
            },
            NativeSpriteBatchItem {
                mesh_handle: 71,
                model: identity(),
                color: [1.0; 4],
                bake_color: 1,
                mirrored: 0,
                _pad: [0; 2],
            },
        ];
        let run = |cache: &SpriteMeshCache,
                   pool: &mut SpriteBatchPool,
                   items: &[NativeSpriteBatchItem],
                   uploads: &mut usize|
         -> NativeSpriteBatchChunk {
            let mut chunks = [NativeSpriteBatchChunk::default(); 2];
            let n = build_sprite_batch(cache, pool, items, &mut chunks, |_, v, idx, pack| {
                *uploads += 1;
                let sec = SoaSections::of(v);
                let mut vb = vec![0u8; sec.total_bytes as usize];
                let mut ib = Vec::with_capacity(idx as usize);
                pack(&mut vb, &mut ib);
            });
            assert_eq!(n, 1);
            chunks[0]
        };

        let mut uploads = 0usize;

        // Frame 1: miss -> packs & uploads once.
        let c1 = run(&cache, &mut pool, &items, &mut uploads);
        assert_eq!(uploads, 1);
        assert_eq!(c1.mesh_handle, SPRITE_BATCH_HANDLE_BASE);

        // Frame 2: identical inputs -> cache hit, zero repacking/upload.
        let mut retired = Vec::new();
        pool.end_frame(&mut retired);
        let c2 = run(&cache, &mut pool, &items, &mut uploads);
        assert_eq!(uploads, 1);
        assert_eq!(c2.mesh_handle, c1.mesh_handle);
        assert_eq!(c2.triangles, c1.triangles);

        // Control 1: deform one source mesh -> version bumps -> cache miss -> re-uploads.
        pool.end_frame(&mut retired);
        let moved = [
            [1.0, 0.0, 0.0],
            [1.0, 1.0, 0.0],
            [2.0, 1.0, 0.0],
            [2.0, 0.0, 0.0],
        ];
        cache.update_mesh_deformed(70, &moved, &[], &[]);
        let c3 = run(&cache, &mut pool, &items, &mut uploads);
        assert_eq!(uploads, 2);
        assert_ne!(c3.mesh_handle, c1.mesh_handle);

        // Control 2: change item transform -> cache miss -> re-uploads.
        pool.end_frame(&mut retired);
        items[1].model = translation_scale(3.0, 4.0, 0.0, 1.0, 1.0, 1.0);
        let c4 = run(&cache, &mut pool, &items, &mut uploads);
        assert_eq!(uploads, 3);
        assert_ne!(c4.mesh_handle, c3.mesh_handle);

        // After CACHED_BATCH_IDLE_FRAMES unused frames, stale retained entries are evicted.
        for _ in 0..CACHED_BATCH_IDLE_FRAMES {
            pool.end_frame(&mut retired);
        }
        assert_eq!(pool.cached_count, 0);
        assert_eq!(pool.next_handle(), Some(SPRITE_BATCH_HANDLE_BASE));
    }

    #[test]
    fn sprite_mesh_cache_evicts_least_recently_used_entries_above_byte_budget() {
        // Each 4-vertex quad with uv0 + indices is ~300 bytes; cap at 1024 bytes so inserting
        // several quads triggers LRU eviction while keeping the most recently accessed entry.
        let mut cache = SpriteMeshCache::with_max_bytes(1024);
        insert_quad(&mut cache, 1, 0.0, None);
        insert_quad(&mut cache, 2, 0.0, None);
        assert_eq!(cache.len(), 2);
        assert!(cache.cached_bytes() > 0);

        // Touch handle 1 so handle 2 becomes the least-recently-used entry.
        assert!(cache.get(1).is_some());

        for h in 3..=8 {
            insert_quad(&mut cache, h, 0.0, None);
        }
        assert!(
            cache.cached_bytes() <= 1024,
            "cached_bytes {} must stay within budget 1024",
            cache.cached_bytes()
        );
        assert!(
            cache.get(8).is_some(),
            "most recently inserted handle must remain"
        );
        assert!(
            cache.get(2).is_none(),
            "oldest untouched handle 2 must be evicted"
        );

        cache.clear();
        assert_eq!(cache.len(), 0);
        assert_eq!(cache.cached_bytes(), 0);
    }
}
