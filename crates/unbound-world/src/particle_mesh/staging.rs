//! Retained native particle mesh staging store (zero C# output array round-trip).

use super::ffi::{build_meshes_raw, build_quads_raw, ffi_build_trails};
use super::types::*;
use crate::fast_hash::FastU64Map;
use crate::ffi::ffi_guard;
use crate::particles::{NativeCurve, NativeKeyframe, NativeParticle};
use std::sync::{Mutex, OnceLock};

// ---------------------------------------------------------------------------
// Retained Native Particle Mesh Staging Store (zero C# output array round-trip)
// ---------------------------------------------------------------------------

/// Canonical monotonic index pattern tag for quad/billboard particle meshes
/// (`[4q, 4q+1, 4q+2, 4q, 4q+2, 4q+3]`).
pub const INDEX_PATTERN_QUADS: u64 = 1;

/// Computes a non-zero monotonic index pattern tag for a single-source-mesh particle job whose
/// repeated instances emit `sm.indices[k] + p * sm.vertex_count` without winding flips.
pub(super) fn single_source_mesh_index_pattern_tag(sm: &NativeSourceMesh) -> u64 {
    if sm.vertex_count == 0 || sm.index_count == 0 || sm.indices.is_null() {
        return 0;
    }
    let idx = unsafe { std::slice::from_raw_parts(sm.indices, sm.index_count as usize) };
    let mut h: u64 = 0xcbf29ce484222325;
    h ^= u64::from(sm.vertex_count);
    h = h.wrapping_mul(0x100000001b3);
    h ^= u64::from(sm.index_count);
    h = h.wrapping_mul(0x100000001b3);
    for &i in idx {
        h ^= i as u32 as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h | (1u64 << 63)
}

/// Borrowed view over a retained native particle/trail mesh staging buffer for direct
/// `unbound-runtime` upload into the render backend.
pub struct NativeParticleMeshSnapshot<'a> {
    pub positions: &'a [[f32; 3]],
    pub normals: &'a [[f32; 3]],
    pub tangents: &'a [[f32; 4]],
    pub colors: &'a [[u8; 4]],
    pub uvs: [&'a [[f32; 4]]; 8],
    pub indices: &'a [i32],
    pub vertex_count: usize,
    pub index_count: usize,
    /// Non-zero tag identifying a monotonic prefix-invariant index pattern (`INDEX_PATTERN_QUADS`
    /// or hashed single-source mesh), or `0` for dynamic/multi-mesh/trail indices.
    pub index_pattern_tag: u64,
    /// True when the render backend's GPU index buffer for this mesh handle already contains the
    /// exact prefix `0..index_count` for `index_pattern_tag` and the active index format (`u16`
    /// vs `u32`), so index conversion and GPU index upload can be skipped.
    pub indices_unchanged: bool,
}

pub(super) struct NativeParticleMeshBuffer {
    positions: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    tangents: Vec<[f32; 4]>,
    colors: Vec<[u8; 4]>,
    uvs: [Vec<[f32; 4]>; 8],
    indices: Vec<i32>,
    pub(super) vertex_count: usize,
    pub(super) index_count: usize,
    has_normals: bool,
    has_tangents: bool,
    has_colors: bool,
    uv_mask: u8,
    pub(super) index_pattern_tag: u64,
    pub(super) indices_filled: usize,
}

impl NativeParticleMeshBuffer {
    pub(super) fn new() -> Self {
        Self {
            positions: Vec::new(),
            normals: Vec::new(),
            tangents: Vec::new(),
            colors: Vec::new(),
            uvs: std::array::from_fn(|_| Vec::new()),
            indices: Vec::new(),
            vertex_count: 0,
            index_count: 0,
            has_normals: false,
            has_tangents: false,
            has_colors: false,
            uv_mask: 0,
            index_pattern_tag: 0,
            indices_filled: 0,
        }
    }

    fn reset_index_cache(&mut self) {
        self.index_pattern_tag = 0;
        self.indices_filled = 0;
    }

    pub(super) fn prepare(
        &mut self,
        needed_verts: usize,
        needed_indices: usize,
        has_normals: bool,
        has_tangents: bool,
        has_colors: bool,
        uv_mask: u8,
    ) -> NativeParticleMeshOutputs {
        self.vertex_count = 0;
        self.index_count = 0;
        self.has_normals = has_normals;
        self.has_tangents = has_tangents;
        self.has_colors = has_colors;
        self.uv_mask = uv_mask;

        if self.positions.len() < needed_verts {
            self.positions.resize(needed_verts, [0.0; 3]);
        }
        if has_normals && self.normals.len() < needed_verts {
            self.normals.resize(needed_verts, [0.0; 3]);
        }
        if has_tangents && self.tangents.len() < needed_verts {
            self.tangents.resize(needed_verts, [0.0; 4]);
        }
        if has_colors && self.colors.len() < needed_verts {
            self.colors.resize(needed_verts, [0; 4]);
        }
        let mut uv_ptrs = [std::ptr::null_mut(); 8];
        for ch in 0..8 {
            if (uv_mask & (1u8 << ch)) != 0 {
                if self.uvs[ch].len() < needed_verts {
                    self.uvs[ch].resize(needed_verts, [0.0; 4]);
                }
                if needed_verts > 0 {
                    uv_ptrs[ch] = self.uvs[ch].as_mut_ptr();
                }
            }
        }
        if self.indices.len() < needed_indices {
            self.indices.resize(needed_indices, 0);
        }

        NativeParticleMeshOutputs {
            positions: if needed_verts > 0 {
                self.positions.as_mut_ptr()
            } else {
                std::ptr::null_mut()
            },
            normals: if has_normals && needed_verts > 0 {
                self.normals.as_mut_ptr()
            } else {
                std::ptr::null_mut()
            },
            tangents: if has_tangents && needed_verts > 0 {
                self.tangents.as_mut_ptr()
            } else {
                std::ptr::null_mut()
            },
            colors: if has_colors && needed_verts > 0 {
                self.colors.as_mut_ptr()
            } else {
                std::ptr::null_mut()
            },
            uvs: uv_ptrs,
            indices: if needed_indices > 0 {
                self.indices.as_mut_ptr()
            } else {
                std::ptr::null_mut()
            },
            vertex_capacity: needed_verts as u32,
            index_capacity: needed_indices as u32,
            particle_first: std::ptr::null_mut(),
            particle_first_index: std::ptr::null_mut(),
            particle_centres: std::ptr::null_mut(),
            particle_transforms: std::ptr::null_mut(),
            particle_capacity: 0,
            _pad: 0,
        }
    }

    pub(super) fn snapshot_tagged(
        &self,
        index_pattern_tag: u64,
        indices_unchanged: bool,
    ) -> NativeParticleMeshSnapshot<'_> {
        let vc = self.vertex_count.min(self.positions.len());
        let ic = self.index_count.min(self.indices.len());
        NativeParticleMeshSnapshot {
            positions: &self.positions[..vc],
            normals: if self.has_normals && self.normals.len() >= vc {
                &self.normals[..vc]
            } else {
                &[]
            },
            tangents: if self.has_tangents && self.tangents.len() >= vc {
                &self.tangents[..vc]
            } else {
                &[]
            },
            colors: if self.has_colors && self.colors.len() >= vc {
                &self.colors[..vc]
            } else {
                &[]
            },
            uvs: std::array::from_fn(|ch| {
                if (self.uv_mask & (1u8 << ch)) != 0 && self.uvs[ch].len() >= vc {
                    &self.uvs[ch][..vc]
                } else {
                    &[]
                }
            }),
            indices: &self.indices[..ic],
            vertex_count: vc,
            index_count: ic,
            index_pattern_tag,
            indices_unchanged,
        }
    }

    pub(super) fn snapshot(&self) -> NativeParticleMeshSnapshot<'_> {
        self.snapshot_tagged(0, false)
    }
}

struct ParticleMeshStore {
    next_id: u64,
    buffers: FastU64Map<NativeParticleMeshBuffer>,
}

static PARTICLE_MESH_STORE: OnceLock<Mutex<ParticleMeshStore>> = OnceLock::new();

fn particle_mesh_store() -> &'static Mutex<ParticleMeshStore> {
    PARTICLE_MESH_STORE.get_or_init(|| {
        Mutex::new(ParticleMeshStore {
            next_id: 1,
            buffers: FastU64Map::default(),
        })
    })
}

/// Grants `unbound-runtime` direct read access to a retained native particle/trail mesh buffer
/// so `upload_mesh` can upload straight to the render backend without managed copies.
pub fn with_native_mesh<R>(
    buffer_id: u64,
    f: impl FnOnce(&NativeParticleMeshSnapshot<'_>) -> R,
) -> Option<R> {
    if buffer_id == 0 {
        return None;
    }
    let store = particle_mesh_store()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let buf = store.buffers.get(&buffer_id)?;
    let snap = buf.snapshot();
    Some(f(&snap))
}

pub(super) extern "C" fn ffi_buffer_create() -> u64 {
    ffi_guard!("particle_mesh_buffer_create", 0, {
        let mut store = particle_mesh_store()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let id = store.next_id;
        store.next_id = store.next_id.wrapping_add(1).max(1);
        store.buffers.insert(id, NativeParticleMeshBuffer::new());
        id
    })
}

pub(super) extern "C" fn ffi_buffer_destroy(id: u64) {
    ffi_guard!("particle_mesh_buffer_destroy", (), {
        if id == 0 {
            return;
        }
        let mut store = particle_mesh_store()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        store.buffers.remove(&id);
    })
}

#[allow(clippy::too_many_arguments)]
pub(super) extern "C" fn ffi_build_quads_native(
    buffer_id: u64,
    needed_verts: u32,
    needed_indices: u32,
    uv_channel_mask: u8,
    particles: *const NativeParticle,
    count: u32,
    config: *const NativeParticleBuildConfig,
    curves: *const NativeCurve,
    curve_count: u32,
    keys: *const NativeKeyframe,
    key_count: u32,
    gradients: *const NativeGradient,
    gradient_count: u32,
    color_keys: *const NativeGradientColorKey,
    color_key_count: u32,
    alpha_keys: *const NativeGradientAlphaKey,
    alpha_key_count: u32,
    sprite_rects: *const [f32; 4],
    sprite_rect_count: u32,
    streams: *const u8,
    custom1: *const [f32; 4],
    custom1_len: u32,
    custom2: *const [f32; 4],
    custom2_len: u32,
    out_result: *mut NativeParticleMeshResult,
) -> u32 {
    ffi_guard!("particle_build_quads_native", 0, {
        if buffer_id == 0 || config.is_null() || out_result.is_null() {
            return 0;
        }
        let cfg = unsafe { &*config };
        let mut store = particle_mesh_store()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let Some(buf) = store.buffers.get_mut(&buffer_id) else {
            return 0;
        };
        let outputs = buf.prepare(
            needed_verts as usize,
            needed_indices as usize,
            (cfg.flags & BUILD_FLAG_STREAM_NORMALS) != 0,
            (cfg.flags & BUILD_FLAG_STREAM_TANGENTS) != 0,
            (cfg.flags & BUILD_FLAG_STREAM_COLORS) != 0,
            uv_channel_mask,
        );
        let skip_indices_below = if buf.index_pattern_tag == INDEX_PATTERN_QUADS {
            buf.indices_filled
        } else {
            0
        };
        let mut res = NativeParticleMeshResult::default();
        let ok = build_quads_raw(
            particles,
            count,
            config,
            curves,
            curve_count,
            keys,
            key_count,
            gradients,
            gradient_count,
            color_keys,
            color_key_count,
            alpha_keys,
            alpha_key_count,
            sprite_rects,
            sprite_rect_count,
            streams,
            custom1,
            custom1_len,
            custom2,
            custom2_len,
            &outputs,
            &mut res,
            true,
            skip_indices_below,
        );
        if ok != 0 {
            buf.vertex_count = res.vertex_count as usize;
            buf.index_count = res.index_count as usize;
            if buf.index_pattern_tag == INDEX_PATTERN_QUADS {
                buf.indices_filled = buf.indices_filled.max(buf.index_count);
            } else {
                buf.index_pattern_tag = INDEX_PATTERN_QUADS;
                buf.indices_filled = buf.index_count;
            }
            unsafe { *out_result = res };
        }
        ok
    })
}

#[allow(clippy::too_many_arguments)]
pub(super) extern "C" fn ffi_build_meshes_native(
    buffer_id: u64,
    needed_verts: u32,
    needed_indices: u32,
    uv_channel_mask: u8,
    particles: *const NativeParticle,
    count: u32,
    config: *const NativeParticleBuildConfig,
    curves: *const NativeCurve,
    curve_count: u32,
    keys: *const NativeKeyframe,
    key_count: u32,
    gradients: *const NativeGradient,
    gradient_count: u32,
    color_keys: *const NativeGradientColorKey,
    color_key_count: u32,
    alpha_keys: *const NativeGradientAlphaKey,
    alpha_key_count: u32,
    sprite_rects: *const [f32; 4],
    sprite_rect_count: u32,
    streams: *const u8,
    custom1: *const [f32; 4],
    custom1_len: u32,
    custom2: *const [f32; 4],
    custom2_len: u32,
    source_meshes: *const NativeSourceMesh,
    source_mesh_count: u32,
    out_result: *mut NativeParticleMeshResult,
) -> u32 {
    ffi_guard!("particle_build_meshes_native", 0, {
        if buffer_id == 0 || config.is_null() || out_result.is_null() {
            return 0;
        }
        let cfg = unsafe { &*config };
        let mut store = particle_mesh_store()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let Some(buf) = store.buffers.get_mut(&buffer_id) else {
            return 0;
        };
        let outputs = buf.prepare(
            needed_verts as usize,
            needed_indices as usize,
            (cfg.flags & BUILD_FLAG_STREAM_NORMALS) != 0,
            (cfg.flags & BUILD_FLAG_STREAM_TANGENTS) != 0,
            (cfg.flags & BUILD_FLAG_STREAM_COLORS) != 0,
            uv_channel_mask,
        );
        let pattern_tag = if source_mesh_count == 1 && !source_meshes.is_null() {
            single_source_mesh_index_pattern_tag(unsafe { &*source_meshes })
        } else {
            0
        };
        let skip_indices_below = if pattern_tag != 0 && buf.index_pattern_tag == pattern_tag {
            buf.indices_filled
        } else {
            0
        };
        let mut res = NativeParticleMeshResult::default();
        let ok = build_meshes_raw(
            particles,
            count,
            config,
            curves,
            curve_count,
            keys,
            key_count,
            gradients,
            gradient_count,
            color_keys,
            color_key_count,
            alpha_keys,
            alpha_key_count,
            sprite_rects,
            sprite_rect_count,
            streams,
            custom1,
            custom1_len,
            custom2,
            custom2_len,
            source_meshes,
            source_mesh_count,
            &outputs,
            &mut res,
            true,
            skip_indices_below,
        );
        if ok != 0 {
            buf.vertex_count = res.vertex_count as usize;
            buf.index_count = res.index_count as usize;
            if pattern_tag != 0 {
                if buf.index_pattern_tag == pattern_tag {
                    buf.indices_filled = buf.indices_filled.max(buf.index_count);
                } else {
                    buf.index_pattern_tag = pattern_tag;
                    buf.indices_filled = buf.index_count;
                }
            } else {
                buf.reset_index_cache();
            }
            unsafe { *out_result = res };
        }
        ok
    })
}

#[allow(clippy::too_many_arguments)]
pub(super) extern "C" fn ffi_build_trails_native(
    buffer_id: u64,
    needed_verts: u32,
    needed_indices: u32,
    uv_channel_mask: u8,
    trails: *const NativeTrailInput,
    trail_count: u32,
    points: *const [f32; 3],
    point_count: u32,
    times: *const f32,
    time_count: u32,
    ribbon_widths: *const f32,
    ribbon_colors: *const [u8; 4],
    ribbon_elem_count: u32,
    config: *const NativeTrailBuildConfig,
    keys: *const NativeKeyframe,
    key_count: u32,
    color_keys: *const NativeGradientColorKey,
    color_key_count: u32,
    alpha_keys: *const NativeGradientAlphaKey,
    alpha_key_count: u32,
    streams: *const u8,
    out_result: *mut NativeParticleMeshResult,
) -> u32 {
    ffi_guard!("particle_build_trails_native", 0, {
        if buffer_id == 0 || config.is_null() || out_result.is_null() {
            return 0;
        }
        let cfg = unsafe { &*config };
        let mut store = particle_mesh_store()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let Some(buf) = store.buffers.get_mut(&buffer_id) else {
            return 0;
        };
        let outputs = buf.prepare(
            needed_verts as usize,
            needed_indices as usize,
            (cfg.flags & TRAIL_FLAG_STREAM_NORMALS) != 0,
            (cfg.flags & TRAIL_FLAG_STREAM_TANGENTS) != 0,
            (cfg.flags & TRAIL_FLAG_STREAM_COLORS) != 0,
            uv_channel_mask,
        );
        let mut res = NativeParticleMeshResult::default();
        let ok = ffi_build_trails(
            trails,
            trail_count,
            points,
            point_count,
            times,
            time_count,
            ribbon_widths,
            ribbon_colors,
            ribbon_elem_count,
            config,
            keys,
            key_count,
            color_keys,
            color_key_count,
            alpha_keys,
            alpha_key_count,
            streams,
            &outputs,
            &mut res,
        );
        if ok != 0 {
            buf.vertex_count = res.vertex_count as usize;
            buf.index_count = res.index_count as usize;
            buf.reset_index_cache();
            unsafe { *out_result = res };
        }
        ok
    })
}

pub(crate) extern "C" fn ffi_reset_buffers() {
    ffi_guard!("particle_mesh_reset_buffers", (), {
        let mut store = particle_mesh_store()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        store.buffers.clear();
        store.buffers.shrink_to_fit();
        super::scratch::shrink_thread_scratch();
        super::batch::shrink_batch_thread_scratch();
    })
}

#[cfg(test)]
pub(crate) fn test_global_lock() -> std::sync::MutexGuard<'static, ()> {
    static TEST_LOCK: Mutex<()> = Mutex::new(());
    TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
#[allow(dead_code)]
pub(crate) fn staging_and_scratch_allocated_bytes() -> usize {
    let store = particle_mesh_store()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let map_bytes =
        store.buffers.capacity() * std::mem::size_of::<(u64, NativeParticleMeshBuffer)>();
    let buf_bytes: usize = store
        .buffers
        .values()
        .map(|b| {
            b.positions.capacity() * std::mem::size_of::<[f32; 3]>()
                + b.normals.capacity() * std::mem::size_of::<[f32; 3]>()
                + b.tangents.capacity() * std::mem::size_of::<[f32; 4]>()
                + b.colors.capacity() * std::mem::size_of::<[u8; 4]>()
                + b.indices.capacity() * std::mem::size_of::<i32>()
                + b.uvs
                    .iter()
                    .map(|u| u.capacity() * std::mem::size_of::<[f32; 4]>())
                    .sum::<usize>()
        })
        .sum();
    drop(store);
    map_bytes + buf_bytes + super::scratch::scratch_allocated_bytes()
}
