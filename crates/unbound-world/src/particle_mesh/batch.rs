//! Parallel batched particle geometry build (cross-system fan-out across cores).

use super::ffi::{build_meshes_raw, build_quads_raw, build_trails_raw};
use super::staging::{
    INDEX_PATTERN_QUADS, NativeParticleMeshBuffer, NativeParticleMeshSnapshot,
    single_source_mesh_index_pattern_tag,
};
use super::types::*;
use crate::fast_hash::{FastU64Map, FastU64Set};
use crate::particles::{NativeCurve, NativeKeyframe, NativeParticle};
use std::cell::RefCell;

// ---------------------------------------------------------------------------
// Parallel Batched Particle Geometry Build (cross-system fan-out across cores)
// ---------------------------------------------------------------------------

pub const BATCH_JOB_QUADS: u8 = 0;
pub const BATCH_JOB_MESHES: u8 = 1;
pub const BATCH_JOB_TRAILS: u8 = 2;

/// Descriptor for one particle/mesh/trail geometry build inside a parallel camera batch.
/// Mirrored in `managed/UnityEngine/Particles/ParticleMeshNative.cs`.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct NativeParticleMeshBatchJob {
    pub mesh_handle: u64,
    pub material_handle: u64,
    pub particles: *const NativeParticle,
    pub custom1: *const [f32; 4],
    pub custom2: *const [f32; 4],
    pub particle_count: u32,
    pub custom1_len: u32,
    pub custom2_len: u32,
    pub needed_verts: u32,
    pub needed_indices: u32,
    pub cfg_index: u32,
    pub curve_offset: u32,
    pub curve_count: u32,
    pub gradient_offset: u32,
    pub gradient_count: u32,
    pub sprite_rect_offset: u32,
    pub sprite_rect_count: u32,
    pub stream_offset: u32,
    pub source_mesh_offset: u32,
    pub source_mesh_count: u32,
    pub trail_input_offset: u32,
    pub trail_input_count: u32,
    pub kind: u8,
    pub uv_channel_mask: u8,
    pub _pad0: u8,
    pub _pad1: u8,
}

/// Request payload for building and packing a batch of visible particle/trail meshes in parallel.
/// Mirrored in `managed/UnityEngine/Particles/ParticleMeshNative.cs`.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct NativeParticleMeshBatchRequest {
    pub struct_size: u32,
    pub job_size: u32,
    pub jobs: *const NativeParticleMeshBatchJob,
    pub job_count: u32,
    pub quad_cfg_count: u32,
    pub quad_cfgs: *const NativeParticleBuildConfig,
    pub trail_cfgs: *const NativeTrailBuildConfig,
    pub trail_cfg_count: u32,
    pub curve_count: u32,
    pub curves: *const NativeCurve,
    pub keys: *const NativeKeyframe,
    pub key_count: u32,
    pub gradient_count: u32,
    pub gradients: *const NativeGradient,
    pub color_keys: *const NativeGradientColorKey,
    pub color_key_count: u32,
    pub alpha_key_count: u32,
    pub alpha_keys: *const NativeGradientAlphaKey,
    pub sprite_rects: *const [f32; 4],
    pub sprite_rect_count: u32,
    pub stream_count: u32,
    pub streams: *const u8,
    pub source_meshes: *const NativeSourceMesh,
    pub source_mesh_count: u32,
    pub trail_input_count: u32,
    pub trail_inputs: *const NativeTrailInput,
    pub trail_points: *const [f32; 3],
    pub trail_point_count: u32,
    pub trail_time_count: u32,
    pub trail_times: *const f32,
    pub ribbon_widths: *const f32,
    pub ribbon_colors: *const [u8; 4],
    pub ribbon_elem_count: u32,
    pub _pad: u32,
    pub out_results: *mut NativeParticleMeshResult,
    pub out_status: *mut u8,
}

thread_local! {
    static WORKER_MESH_BUF: RefCell<NativeParticleMeshBuffer> = RefCell::new(NativeParticleMeshBuffer::new());
    static BATCH_DISPATCH_ORDER: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
    static BATCH_DUP_SEEN: RefCell<FastU64Set> = RefCell::new(FastU64Set::default());
}

/// Releases retained thread-local batch staging/dispatch scratch buffers on the calling thread.
pub(super) fn shrink_batch_thread_scratch() {
    WORKER_MESH_BUF.with(|cell| {
        if let Ok(mut buf) = cell.try_borrow_mut() {
            *buf = NativeParticleMeshBuffer::new();
        }
    });
    BATCH_DISPATCH_ORDER.with(|cell| {
        if let Ok(mut v) = cell.try_borrow_mut() {
            v.clear();
            v.shrink_to_fit();
        }
    });
    BATCH_DUP_SEEN.with(|cell| {
        if let Ok(mut s) = cell.try_borrow_mut() {
            s.clear();
            s.shrink_to_fit();
        }
    });
}

/// Builds every job in `req` into thread-local native staging buffers in parallel across
/// `unbound-jobs`, invoking `pack_job` on the worker thread while vertex slices are hot in cache.
///
/// # Safety
/// All non-null pointers in `req` and its `jobs` must remain valid and immutable (outputs disjoint
/// and writable) for the duration of this synchronous call.
pub unsafe fn build_batch_parallel<T: Send>(
    req: &NativeParticleMeshBatchRequest,
    pack_job: impl Fn(usize, u64, &NativeParticleMeshSnapshot<'_>) -> Option<T> + Sync,
) -> Option<Vec<(u64, T)>> {
    unsafe { build_batch_parallel_filtered(req, |_| false, pack_job) }
}

/// Tracks monotonic index-buffer patterns already uploaded to the GPU per `mesh_handle`,
/// allowing steady-state particle batches (`index_count <= uploaded_index_count`, same pattern
/// tag and index width) to skip packing and re-uploading unchanged index data.
///
/// Owned per render backend so independent backends never alias GPU state and non-batch mesh
/// uploads / releases invalidate individual handles immediately.
#[derive(Default, Debug)]
pub struct ParticleGpuIndexCache {
    entries: FastU64Map<GpuIndexCacheEntry>,
}

#[derive(Clone, Copy, Debug)]
struct GpuIndexCacheEntry {
    tag: u64,
    use_u16: bool,
    uploaded_index_count: usize,
}

impl ParticleGpuIndexCache {
    pub fn invalidate(&mut self, mesh_handle: u64) {
        if mesh_handle != 0 {
            self.entries.remove(&mesh_handle);
        }
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.entries.shrink_to_fit();
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Like [`build_batch_parallel`], with a per-material predicate (`skip_nt_for_material`) that
/// omits computing and uploading `NormalTangent` streams when the renderer has confirmed the
/// material's compiled shader passes never declare normal or tangent vertex inputs.
///
/// # Safety
/// All non-null pointers in `req` and its `jobs` must remain valid and immutable (outputs disjoint
/// and writable) for the duration of this synchronous call.
pub unsafe fn build_batch_parallel_filtered<T: Send>(
    req: &NativeParticleMeshBatchRequest,
    skip_nt_for_material: impl Fn(u64) -> bool + Sync,
    pack_job: impl Fn(usize, u64, &NativeParticleMeshSnapshot<'_>) -> Option<T> + Sync,
) -> Option<Vec<(u64, T)>> {
    unsafe { build_batch_parallel_cached(req, skip_nt_for_material, None, pack_job) }
}

/// Like [`build_batch_parallel_filtered`], additionally consulting and updating `gpu_index_cache`
/// so steady-state quad and single-source mesh particle batches mark `indices_unchanged = true`
/// when the GPU already holds a valid monotonic index prefix for the mesh handle.
///
/// # Safety
/// All non-null pointers in `req` and its `jobs` must remain valid and immutable (outputs disjoint
/// and writable) for the duration of this synchronous call.
pub unsafe fn build_batch_parallel_cached<T: Send>(
    req: &NativeParticleMeshBatchRequest,
    skip_nt_for_material: impl Fn(u64) -> bool + Sync,
    mut gpu_index_cache: Option<&mut ParticleGpuIndexCache>,
    pack_job: impl Fn(usize, u64, &NativeParticleMeshSnapshot<'_>) -> Option<T> + Sync,
) -> Option<Vec<(u64, T)>> {
    if req.struct_size as usize != std::mem::size_of::<NativeParticleMeshBatchRequest>()
        || req.job_size as usize != std::mem::size_of::<NativeParticleMeshBatchJob>()
    {
        return None;
    }
    let job_count = req.job_count as usize;
    if job_count == 0 {
        return Some(Vec::new());
    }
    if req.jobs.is_null() || req.out_results.is_null() || req.out_status.is_null() {
        return None;
    }

    #[derive(Clone, Copy)]
    struct SyncReq(*const NativeParticleMeshBatchRequest);
    impl SyncReq {
        #[inline(always)]
        fn get(self) -> *const NativeParticleMeshBatchRequest {
            self.0
        }
    }
    unsafe impl Send for SyncReq {}
    unsafe impl Sync for SyncReq {}

    #[derive(Clone, Copy)]
    enum GpuIndexUpdate {
        Unchanged,
        Clear,
        Set(GpuIndexCacheEntry),
    }

    struct SyncSlots<U>(*mut Option<(u64, U, GpuIndexUpdate)>);
    impl<U> Clone for SyncSlots<U> {
        #[inline(always)]
        fn clone(&self) -> Self {
            *self
        }
    }
    impl<U> Copy for SyncSlots<U> {}
    impl<U> SyncSlots<U> {
        #[inline(always)]
        fn get(self) -> *mut Option<(u64, U, GpuIndexUpdate)> {
            self.0
        }
    }
    unsafe impl<U: Send> Send for SyncSlots<U> {}
    unsafe impl<U: Send> Sync for SyncSlots<U> {}

    let jobs = unsafe { std::slice::from_raw_parts(req.jobs, job_count) };
    // Guard against duplicate mesh handles within the same batch: invalidate any duplicate
    // before parallel dispatch so no job assumes stale GPU index state from an earlier job.
    if let Some(cache) = gpu_index_cache.as_deref_mut()
        && job_count > 1
        && !cache.entries.is_empty()
    {
        if job_count <= 8 {
            for i in 0..job_count {
                let h = jobs[i].mesh_handle;
                if h == 0 || !cache.entries.contains_key(&h) {
                    continue;
                }
                if jobs[i + 1..].iter().any(|other| other.mesh_handle == h) {
                    cache.entries.remove(&h);
                }
            }
        } else {
            BATCH_DUP_SEEN.with(|cell| {
                let mut seen = cell.borrow_mut();
                seen.clear();
                for job in jobs {
                    let h = job.mesh_handle;
                    if h != 0 && !seen.insert(h) {
                        cache.entries.remove(&h);
                    }
                }
            });
        }
    }
    let gpu_cache_read: Option<&ParticleGpuIndexCache> = gpu_index_cache.as_deref();
    let mut slots: Vec<Option<(u64, T, GpuIndexUpdate)>> = Vec::with_capacity(job_count);
    slots.resize_with(job_count, || None);

    let sync_req = SyncReq(req as *const NativeParticleMeshBatchRequest);
    let sync_slots = SyncSlots(slots.as_mut_ptr());
    let pack_ref = &pack_job;
    let skip_nt_ref = &skip_nt_for_material;

    let run_one = |job_idx: usize, allow_inner_parallel: bool| {
        let req = unsafe { &*sync_req.get() };
        let job = unsafe { &*req.jobs.add(job_idx) };
        let mut res = NativeParticleMeshResult::default();
        let mut ok: u32 = 0;

        let packed = WORKER_MESH_BUF.with(|cell| {
            let mut buf = cell.borrow_mut();
            let (mut has_normals, mut has_tangents, has_colors, job_stream_count) = match job.kind {
                BATCH_JOB_QUADS | BATCH_JOB_MESHES => {
                    if req.quad_cfgs.is_null() || job.cfg_index >= req.quad_cfg_count {
                        return None;
                    }
                    let cfg = unsafe { &*req.quad_cfgs.add(job.cfg_index as usize) };
                    (
                        (cfg.flags & BUILD_FLAG_STREAM_NORMALS) != 0,
                        (cfg.flags & BUILD_FLAG_STREAM_TANGENTS) != 0,
                        (cfg.flags & BUILD_FLAG_STREAM_COLORS) != 0,
                        cfg.stream_count as u32,
                    )
                }
                BATCH_JOB_TRAILS => {
                    if req.trail_cfgs.is_null() || job.cfg_index >= req.trail_cfg_count {
                        return None;
                    }
                    let cfg = unsafe { &*req.trail_cfgs.add(job.cfg_index as usize) };
                    (
                        (cfg.flags & TRAIL_FLAG_STREAM_NORMALS) != 0,
                        (cfg.flags & TRAIL_FLAG_STREAM_TANGENTS) != 0,
                        (cfg.flags & TRAIL_FLAG_STREAM_COLORS) != 0,
                        cfg.stream_count as u32,
                    )
                }
                _ => return None,
            };
            if (has_normals || has_tangents)
                && job.material_handle != 0
                && skip_nt_ref(job.material_handle)
            {
                has_normals = false;
                has_tangents = false;
            }

            if job_stream_count > 0
                && (req.streams.is_null()
                    || job
                        .stream_offset
                        .checked_add(job_stream_count)
                        .is_none_or(|end| end > req.stream_count))
            {
                return None;
            }

            let outputs = buf.prepare(
                job.needed_verts as usize,
                job.needed_indices as usize,
                has_normals,
                has_tangents,
                has_colors,
                job.uv_channel_mask,
            );

            let streams_ptr = if job_stream_count == 0 || req.streams.is_null() {
                std::ptr::null()
            } else {
                unsafe { req.streams.add(job.stream_offset as usize) }
            };

            let pattern_tag = match job.kind {
                BATCH_JOB_QUADS => INDEX_PATTERN_QUADS,
                BATCH_JOB_MESHES
                    if job.source_mesh_count == 1
                        && !req.source_meshes.is_null()
                        && (job.source_mesh_offset as usize) < (req.source_mesh_count as usize) =>
                {
                    let sm = unsafe { &*req.source_meshes.add(job.source_mesh_offset as usize) };
                    single_source_mesh_index_pattern_tag(sm)
                }
                _ => 0,
            };
            let skip_indices_below = if pattern_tag != 0 && buf.index_pattern_tag == pattern_tag {
                buf.indices_filled
            } else {
                0
            };

            ok = match job.kind {
                BATCH_JOB_QUADS => {
                    if req.curves.is_null()
                        || req.gradients.is_null()
                        || job
                            .curve_offset
                            .checked_add(job.curve_count)
                            .is_none_or(|end| end > req.curve_count)
                        || job
                            .gradient_offset
                            .checked_add(job.gradient_count)
                            .is_none_or(|end| end > req.gradient_count)
                        || job
                            .sprite_rect_offset
                            .checked_add(job.sprite_rect_count)
                            .is_none_or(|end| end > req.sprite_rect_count)
                    {
                        0
                    } else {
                        let cfg_ptr = unsafe { req.quad_cfgs.add(job.cfg_index as usize) };
                        let curves_ptr = unsafe { req.curves.add(job.curve_offset as usize) };
                        let grads_ptr = unsafe { req.gradients.add(job.gradient_offset as usize) };
                        let sprites_ptr =
                            if req.sprite_rects.is_null() || job.sprite_rect_count == 0 {
                                std::ptr::null()
                            } else {
                                unsafe { req.sprite_rects.add(job.sprite_rect_offset as usize) }
                            };
                        build_quads_raw(
                            job.particles,
                            job.particle_count,
                            cfg_ptr,
                            curves_ptr,
                            job.curve_count,
                            req.keys,
                            req.key_count,
                            grads_ptr,
                            job.gradient_count,
                            req.color_keys,
                            req.color_key_count,
                            req.alpha_keys,
                            req.alpha_key_count,
                            sprites_ptr,
                            job.sprite_rect_count,
                            streams_ptr,
                            job.custom1,
                            job.custom1_len,
                            job.custom2,
                            job.custom2_len,
                            &outputs,
                            &mut res,
                            allow_inner_parallel,
                            skip_indices_below,
                        )
                    }
                }
                BATCH_JOB_MESHES => {
                    if req.curves.is_null()
                        || req.gradients.is_null()
                        || req.source_meshes.is_null()
                        || job
                            .curve_offset
                            .checked_add(job.curve_count)
                            .is_none_or(|end| end > req.curve_count)
                        || job
                            .gradient_offset
                            .checked_add(job.gradient_count)
                            .is_none_or(|end| end > req.gradient_count)
                        || job
                            .sprite_rect_offset
                            .checked_add(job.sprite_rect_count)
                            .is_none_or(|end| end > req.sprite_rect_count)
                        || job
                            .source_mesh_offset
                            .checked_add(job.source_mesh_count)
                            .is_none_or(|end| end > req.source_mesh_count)
                    {
                        0
                    } else {
                        let cfg_ptr = unsafe { req.quad_cfgs.add(job.cfg_index as usize) };
                        let curves_ptr = unsafe { req.curves.add(job.curve_offset as usize) };
                        let grads_ptr = unsafe { req.gradients.add(job.gradient_offset as usize) };
                        let sprites_ptr =
                            if req.sprite_rects.is_null() || job.sprite_rect_count == 0 {
                                std::ptr::null()
                            } else {
                                unsafe { req.sprite_rects.add(job.sprite_rect_offset as usize) }
                            };
                        let sm_ptr =
                            unsafe { req.source_meshes.add(job.source_mesh_offset as usize) };
                        build_meshes_raw(
                            job.particles,
                            job.particle_count,
                            cfg_ptr,
                            curves_ptr,
                            job.curve_count,
                            req.keys,
                            req.key_count,
                            grads_ptr,
                            job.gradient_count,
                            req.color_keys,
                            req.color_key_count,
                            req.alpha_keys,
                            req.alpha_key_count,
                            sprites_ptr,
                            job.sprite_rect_count,
                            streams_ptr,
                            job.custom1,
                            job.custom1_len,
                            job.custom2,
                            job.custom2_len,
                            sm_ptr,
                            job.source_mesh_count,
                            &outputs,
                            &mut res,
                            allow_inner_parallel,
                            skip_indices_below,
                        )
                    }
                }
                BATCH_JOB_TRAILS => {
                    if req.trail_inputs.is_null()
                        || job
                            .trail_input_offset
                            .checked_add(job.trail_input_count)
                            .is_none_or(|end| end > req.trail_input_count)
                    {
                        0
                    } else {
                        let cfg_ptr = unsafe { req.trail_cfgs.add(job.cfg_index as usize) };
                        let ti_ptr =
                            unsafe { req.trail_inputs.add(job.trail_input_offset as usize) };
                        build_trails_raw(
                            ti_ptr,
                            job.trail_input_count,
                            req.trail_points,
                            req.trail_point_count,
                            req.trail_times,
                            req.trail_time_count,
                            req.ribbon_widths,
                            req.ribbon_colors,
                            req.ribbon_elem_count,
                            cfg_ptr,
                            req.keys,
                            req.key_count,
                            req.color_keys,
                            req.color_key_count,
                            req.alpha_keys,
                            req.alpha_key_count,
                            streams_ptr,
                            &outputs,
                            &mut res,
                            allow_inner_parallel,
                        )
                    }
                }
                _ => 0,
            };

            if ok == 0 {
                return None;
            }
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
                buf.index_pattern_tag = 0;
                buf.indices_filled = 0;
            }
            if res.vertex_count > 0 && job.mesh_handle != 0 {
                let use_u16 = (res.vertex_count as usize) <= u16::MAX as usize;
                let indices_unchanged = pattern_tag != 0
                    && gpu_cache_read
                        .and_then(|c| c.entries.get(&job.mesh_handle))
                        .is_some_and(|e| {
                            e.tag == pattern_tag
                                && e.use_u16 == use_u16
                                && buf.index_count <= e.uploaded_index_count
                        });
                let snap = buf.snapshot_tagged(pattern_tag, indices_unchanged);
                let update = if pattern_tag == 0 {
                    GpuIndexUpdate::Clear
                } else if indices_unchanged {
                    GpuIndexUpdate::Unchanged
                } else {
                    GpuIndexUpdate::Set(GpuIndexCacheEntry {
                        tag: pattern_tag,
                        use_u16,
                        uploaded_index_count: buf.index_count,
                    })
                };
                pack_ref(job_idx, job.mesh_handle, &snap).map(|v| (job.mesh_handle, v, update))
            } else {
                None
            }
        });

        unsafe {
            *req.out_results.add(job_idx) = res;
            *req.out_status.add(job_idx) = if ok != 0 { 1 } else { 0 };
            if packed.is_some() {
                *sync_slots.get().add(job_idx) = packed;
            }
        }
    };

    let mut total_verts: usize = 0;
    let mut max_verts: usize = 0;
    for job in jobs {
        let v = job.needed_verts as usize;
        total_verts = total_verts.saturating_add(v);
        if v > max_verts {
            max_verts = v;
        }
    }

    if job_count == 1 {
        run_one(0, true);
    } else if total_verts < 4_096 {
        for j in 0..job_count {
            run_one(j, false);
        }
    } else {
        // Schedule heaviest jobs (by needed vertex count) first so long mesh/trail jobs overlap
        // cleanly with smaller quad jobs across worker cores. Take the scratch `Vec` out before
        // `parallel_for` so no `RefCell` borrow is held across work-stealing execution.
        let mut order = BATCH_DISPATCH_ORDER.with(|cell| {
            cell.try_borrow_mut()
                .map(|mut v| std::mem::take(&mut *v))
                .unwrap_or_default()
        });
        order.clear();
        order.extend(0..job_count);
        order.sort_unstable_by(|&a, &b| jobs[b].needed_verts.cmp(&jobs[a].needed_verts));
        // If one dominant job accounts for a large share of total vertices (e.g., a large
        // mesh-particle, rain, or ribbon trail system), run it with inner parallelism first so a
        // single core never becomes the tail bottleneck while other cores sit idle. When only a
        // handful of jobs exist, lower the threshold so multi-thousand-vertex trail/mesh systems
        // still fan out across worker cores.
        let mut start_idx = 0;
        let dominant_min_verts = if job_count <= 4 { 2_048 } else { 16_384 };
        if max_verts >= dominant_min_verts && max_verts.saturating_mul(2) >= total_verts {
            run_one(order[0], true);
            start_idx = 1;
            total_verts = total_verts.saturating_sub(max_verts);
        }
        let remaining_slice = &order[start_idx..];
        if remaining_slice.len() == 1 {
            run_one(remaining_slice[0], true);
        } else if total_verts < 4_096 {
            for &j in remaining_slice {
                run_one(j, false);
            }
        } else if !remaining_slice.is_empty() {
            let max_helpers = (total_verts / 4_096).max(1);
            unbound_jobs::parallel_for_with_max_helpers(
                remaining_slice.len(),
                max_helpers,
                |dispatch_idx| {
                    run_one(remaining_slice[dispatch_idx], false);
                },
            );
        }
        BATCH_DISPATCH_ORDER.with(|cell| {
            if let Ok(mut slot) = cell.try_borrow_mut()
                && order.capacity() > slot.capacity()
            {
                *slot = order;
            }
        });
    }

    let mut uploads = Vec::with_capacity(job_count);
    for slot in slots {
        if let Some((handle, item, update)) = slot {
            if let Some(cache) = gpu_index_cache.as_deref_mut() {
                match update {
                    GpuIndexUpdate::Unchanged => {}
                    GpuIndexUpdate::Clear => {
                        cache.entries.remove(&handle);
                    }
                    GpuIndexUpdate::Set(entry) => {
                        cache.entries.insert(handle, entry);
                    }
                }
            }
            uploads.push((handle, item));
        }
    }
    Some(uploads)
}
