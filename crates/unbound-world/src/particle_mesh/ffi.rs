//! FFI dispatch table (`ParticleMeshApi`) and direct raw-pointer entry points.

use super::eval::BuildContext;
use super::math::{mesh_index_of, vec3_is_finite, vec3_max, vec3_min};
use super::meshes::{MeshPrecomputed, emit_mesh_particle};
use super::quads::{QuadPrecomputed, emit_quad_particle};
use super::scratch::{MeshScratch, SCRATCH, SyncOutputs, SyncPtr};
use super::sort::compute_sort_order;
use super::staging::{
    ffi_buffer_create, ffi_buffer_destroy, ffi_build_meshes_native, ffi_build_quads_native,
    ffi_build_trails_native, ffi_reset_buffers,
};
use super::trails::build_trails_impl;
use super::types::*;
use crate::particles::{NativeCurve, NativeKeyframe, NativeParticle, vec3_add, vec3_scale_scalar};

static PARTICLE_MESH_API: ParticleMeshApi = ParticleMeshApi {
    version: PARTICLE_MESH_API_VERSION,
    build_config_size: std::mem::size_of::<NativeParticleBuildConfig>() as u32,
    outputs_size: std::mem::size_of::<NativeParticleMeshOutputs>() as u32,
    result_size: std::mem::size_of::<NativeParticleMeshResult>() as u32,
    gradient_size: std::mem::size_of::<NativeGradient>() as u32,
    source_mesh_size: std::mem::size_of::<NativeSourceMesh>() as u32,
    trail_config_size: std::mem::size_of::<NativeTrailBuildConfig>() as u32,
    trail_input_size: std::mem::size_of::<NativeTrailInput>() as u32,
    sort_particles: ffi_sort_particles,
    build_quads: ffi_build_quads,
    build_meshes: ffi_build_meshes,
    build_trails: ffi_build_trails,
    buffer_create: ffi_buffer_create,
    buffer_destroy: ffi_buffer_destroy,
    build_quads_native: ffi_build_quads_native,
    build_meshes_native: ffi_build_meshes_native,
    build_trails_native: ffi_build_trails_native,
    reset_buffers: ffi_reset_buffers,
};

pub fn api() -> &'static ParticleMeshApi {
    &PARTICLE_MESH_API
}

// ---------------------------------------------------------------------------
// FFI entry points
// ---------------------------------------------------------------------------

extern "C" fn ffi_sort_particles(
    particles: *const NativeParticle,
    count: u32,
    sort_mode: u8,
    to_world: *const f32,
    view: *const NativeParticleView,
    out_order: *mut i32,
    out_order_cap: u32,
) -> u32 {
    if particles.is_null()
        || count == 0
        || count > i32::MAX as u32
        || to_world.is_null()
        || view.is_null()
        || out_order.is_null()
    {
        return 0;
    }
    let count_usize = count as usize;
    if (out_order_cap as usize) < count_usize {
        return 0;
    }
    // SAFETY: pointers and lengths validated above; caller keeps arrays pinned for the call.
    let p_slice = unsafe { std::slice::from_raw_parts(particles, count_usize) };
    let mut m = [0.0_f32; 16];
    unsafe { std::ptr::copy_nonoverlapping(to_world, m.as_mut_ptr(), 16) };
    let v = unsafe { *view };
    let written = SCRATCH.with(|cell| {
        let mut s = cell.borrow_mut();
        let MeshScratch {
            order,
            sort_keys,
            sort_scratch,
            ..
        } = &mut *s;
        let n = compute_sort_order(p_slice, sort_mode, &m, &v, order, sort_keys, sort_scratch);
        unsafe {
            std::ptr::copy_nonoverlapping(order.as_ptr(), out_order, n);
        }
        n
    });
    written as u32
}

#[allow(clippy::too_many_arguments)]
pub(super) extern "C" fn ffi_build_quads(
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
    outputs: *const NativeParticleMeshOutputs,
    out_result: *mut NativeParticleMeshResult,
) -> u32 {
    build_quads_raw(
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
        outputs,
        out_result,
        true,
        0,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn build_quads_raw(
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
    outputs: *const NativeParticleMeshOutputs,
    out_result: *mut NativeParticleMeshResult,
    allow_inner_parallel: bool,
    skip_indices_below: usize,
) -> u32 {
    if out_result.is_null() {
        return 0;
    }
    unsafe { *out_result = NativeParticleMeshResult::default() };
    if particles.is_null()
        || count == 0
        || count > i32::MAX as u32
        || config.is_null()
        || outputs.is_null()
        || curves.is_null()
        || (curve_count as usize) < MESH_CURVE_SLOTS
        || gradients.is_null()
        || (gradient_count as usize) < MESH_GRADIENT_SLOTS
    {
        return 0;
    }

    let cfg = unsafe { &*config };
    let out = unsafe { &*outputs };

    let p_slice = unsafe { std::slice::from_raw_parts(particles, count as usize) };
    let curves_slice = unsafe { std::slice::from_raw_parts(curves, curve_count as usize) };
    let keys_slice = if keys.is_null() || key_count == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(keys, key_count as usize) }
    };
    let grad_slice = unsafe { std::slice::from_raw_parts(gradients, gradient_count as usize) };
    let ck_slice = if color_keys.is_null() || color_key_count == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(color_keys, color_key_count as usize) }
    };
    let ak_slice = if alpha_keys.is_null() || alpha_key_count == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(alpha_keys, alpha_key_count as usize) }
    };
    let sprite_slice = if sprite_rects.is_null() || sprite_rect_count == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(sprite_rects, sprite_rect_count as usize) }
    };
    let stream_slice = if streams.is_null() || cfg.stream_count == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(streams, cfg.stream_count as usize) }
    };
    let custom1_slice = if custom1.is_null() || custom1_len == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(custom1, custom1_len as usize) }
    };
    let custom2_slice = if custom2.is_null() || custom2_len == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(custom2, custom2_len as usize) }
    };

    let ctx = BuildContext {
        cfg,
        curves: curves_slice,
        keys: keys_slice,
        gradients: grad_slice,
        color_keys: ck_slice,
        alpha_keys: ak_slice,
        sprite_rects: sprite_slice,
        streams: stream_slice,
        custom1: custom1_slice,
        custom2: custom2_slice,
    };

    let ok = SCRATCH.with(|cell| {
        let mut s = cell.borrow_mut();
        let MeshScratch {
            order,
            sort_keys,
            sort_scratch,
            chunk_bounds,
            ..
        } = &mut *s;
        let drawn = compute_sort_order(
            p_slice,
            cfg.sort_mode,
            &cfg.to_world,
            &cfg.view,
            order,
            sort_keys,
            sort_scratch,
        );
        if drawn == 0 {
            return true;
        }
        let Some(needed_v) = drawn.checked_mul(4) else {
            return false;
        };
        let Some(needed_i) = drawn.checked_mul(6) else {
            return false;
        };
        if needed_v > i32::MAX as usize
            || needed_i > i32::MAX as usize
            || needed_v > out.vertex_capacity as usize
            || needed_i > out.index_capacity as usize
            || out.positions.is_null()
            || out.indices.is_null()
        {
            return false;
        }
        if (cfg.flags & BUILD_FLAG_WRITE_BAKE_META) != 0 && drawn > out.particle_capacity as usize {
            return false;
        }

        let pre = QuadPrecomputed::of(cfg);
        let (min_pt, max_pt) = if allow_inner_parallel && drawn >= PARALLEL_QUAD_THRESHOLD {
            let sync_out = SyncOutputs(*out);
            let order_slice = order.as_slice();
            let chunks = drawn.div_ceil(QUAD_CHUNK_SIZE);
            chunk_bounds.clear();
            chunk_bounds.resize(chunks, ([f32::MAX; 3], [-f32::MAX; 3]));
            #[derive(Clone, Copy)]
            struct MutBoundsPtr(*mut ([f32; 3], [f32; 3]));
            impl MutBoundsPtr {
                #[inline(always)]
                fn get(self) -> *mut ([f32; 3], [f32; 3]) {
                    self.0
                }
            }
            unsafe impl Send for MutBoundsPtr {}
            unsafe impl Sync for MutBoundsPtr {}
            let bounds_ptr = MutBoundsPtr(chunk_bounds.as_mut_ptr());
            unbound_jobs::parallel_for(chunks, |chunk_idx| {
                let start = chunk_idx * QUAD_CHUNK_SIZE;
                let end = (start + QUAD_CHUNK_SIZE).min(drawn);
                let mut cmin = [f32::MAX, f32::MAX, f32::MAX];
                let mut cmax = [-f32::MAX, -f32::MAX, -f32::MAX];
                for draw_idx in start..end {
                    let pi = order_slice[draw_idx] as usize;
                    let (pmin, pmax) = unsafe {
                        emit_quad_particle(
                            &ctx,
                            &pre,
                            &p_slice[pi],
                            pi,
                            draw_idx,
                            sync_out.get(),
                            skip_indices_below,
                        )
                    };
                    cmin = vec3_min(cmin, pmin);
                    cmax = vec3_max(cmax, pmax);
                }
                unsafe { *bounds_ptr.get().add(chunk_idx) = (cmin, cmax) };
            });
            let mut mn = [f32::MAX; 3];
            let mut mx = [-f32::MAX; 3];
            for &(cmin, cmax) in chunk_bounds.iter() {
                mn = vec3_min(mn, cmin);
                mx = vec3_max(mx, cmax);
            }
            (mn, mx)
        } else {
            let mut cmin = [f32::MAX, f32::MAX, f32::MAX];
            let mut cmax = [-f32::MAX, -f32::MAX, -f32::MAX];
            for (draw_idx, &pi_i32) in order.iter().enumerate() {
                let pi = pi_i32 as usize;
                let (pmin, pmax) = unsafe {
                    emit_quad_particle(
                        &ctx,
                        &pre,
                        &p_slice[pi],
                        pi,
                        draw_idx,
                        out,
                        skip_indices_below,
                    )
                };
                cmin = vec3_min(cmin, pmin);
                cmax = vec3_max(cmax, pmax);
            }
            (cmin, cmax)
        };

        let last_finite = unsafe { vec3_is_finite(*out.positions.add(needed_v - 1)) };
        unsafe {
            *out_result = NativeParticleMeshResult {
                vertex_count: needed_v as u32,
                index_count: needed_i as u32,
                particle_count: drawn as u32,
                last_vertex_finite: if last_finite { 1 } else { 0 },
                center: vec3_scale_scalar(vec3_add(min_pt, max_pt), 0.5_f32),
                _pad: 0,
            };
        }
        true
    });

    if ok { 1 } else { 0 }
}

#[allow(clippy::too_many_arguments)]
pub(super) extern "C" fn ffi_build_meshes(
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
    outputs: *const NativeParticleMeshOutputs,
    out_result: *mut NativeParticleMeshResult,
) -> u32 {
    build_meshes_raw(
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
        outputs,
        out_result,
        true,
        0,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build_meshes_raw(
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
    outputs: *const NativeParticleMeshOutputs,
    out_result: *mut NativeParticleMeshResult,
    allow_inner_parallel: bool,
    skip_indices_below: usize,
) -> u32 {
    if out_result.is_null() {
        return 0;
    }
    unsafe { *out_result = NativeParticleMeshResult::default() };
    if particles.is_null()
        || count == 0
        || count > i32::MAX as u32
        || config.is_null()
        || outputs.is_null()
        || curves.is_null()
        || (curve_count as usize) < MESH_CURVE_SLOTS
        || gradients.is_null()
        || (gradient_count as usize) < MESH_GRADIENT_SLOTS
        || source_meshes.is_null()
        || source_mesh_count == 0
        || source_mesh_count > i32::MAX as u32
    {
        return 0;
    }

    let cfg = unsafe { &*config };
    let out = unsafe { &*outputs };

    let p_slice = unsafe { std::slice::from_raw_parts(particles, count as usize) };
    let curves_slice = unsafe { std::slice::from_raw_parts(curves, curve_count as usize) };
    let keys_slice = if keys.is_null() || key_count == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(keys, key_count as usize) }
    };
    let grad_slice = unsafe { std::slice::from_raw_parts(gradients, gradient_count as usize) };
    let ck_slice = if color_keys.is_null() || color_key_count == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(color_keys, color_key_count as usize) }
    };
    let ak_slice = if alpha_keys.is_null() || alpha_key_count == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(alpha_keys, alpha_key_count as usize) }
    };
    let sprite_slice = if sprite_rects.is_null() || sprite_rect_count == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(sprite_rects, sprite_rect_count as usize) }
    };
    let stream_slice = if streams.is_null() || cfg.stream_count == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(streams, cfg.stream_count as usize) }
    };
    let custom1_slice = if custom1.is_null() || custom1_len == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(custom1, custom1_len as usize) }
    };
    let custom2_slice = if custom2.is_null() || custom2_len == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(custom2, custom2_len as usize) }
    };
    let meshes_slice =
        unsafe { std::slice::from_raw_parts(source_meshes, source_mesh_count as usize) };
    for sm in meshes_slice {
        if sm.vertex_count > 0 && sm.vertices.is_null() {
            return 0;
        }
        if sm.vertex_count > 0 && sm.index_count > 0 && sm.indices.is_null() {
            return 0;
        }
    }

    let ctx = BuildContext {
        cfg,
        curves: curves_slice,
        keys: keys_slice,
        gradients: grad_slice,
        color_keys: ck_slice,
        alpha_keys: ak_slice,
        sprite_rects: sprite_slice,
        streams: stream_slice,
        custom1: custom1_slice,
        custom2: custom2_slice,
    };

    let ok = SCRATCH.with(|cell| {
        let mut s = cell.borrow_mut();
        let MeshScratch {
            order,
            sort_keys,
            sort_scratch,
            chunk_bounds,
            mesh_vert_offsets,
            mesh_idx_offsets,
            mesh_picks,
            ..
        } = &mut *s;
        let drawn = compute_sort_order(
            p_slice,
            cfg.sort_mode,
            &cfg.to_world,
            &cfg.view,
            order,
            sort_keys,
            sort_scratch,
        );
        if drawn == 0 {
            return true;
        }
        if (cfg.flags & BUILD_FLAG_WRITE_BAKE_META) != 0 && drawn > out.particle_capacity as usize {
            return false;
        }

        let single_mesh = meshes_slice.len() == 1;
        let (total_verts, total_indices) = if single_mesh {
            let sm0 = &meshes_slice[0];
            let vc = sm0.vertex_count as usize;
            let ic = if vc > 0 { sm0.index_count as usize } else { 0 };
            let Some(tv) = drawn.checked_mul(vc) else {
                return false;
            };
            let Some(ti) = drawn.checked_mul(ic) else {
                return false;
            };
            if tv > i32::MAX as usize || ti > i32::MAX as usize {
                return false;
            }
            (tv, ti)
        } else {
            mesh_vert_offsets.clear();
            mesh_idx_offsets.clear();
            mesh_picks.clear();
            mesh_vert_offsets.reserve(drawn);
            mesh_idx_offsets.reserve(drawn);
            mesh_picks.reserve(drawn);

            let mesh_count_i32 = meshes_slice.len() as i32;
            let mut tv = 0usize;
            let mut ti = 0usize;
            for &pi_i32 in order.iter() {
                let p = &p_slice[pi_i32 as usize];
                let raw_idx = mesh_index_of(p, cfg.renderer_mesh_count);
                let pick = (raw_idx.min(mesh_count_i32 - 1).rem_euclid(mesh_count_i32)) as usize;
                let sm = &meshes_slice[pick];
                let vc = sm.vertex_count as usize;
                let ic = if vc > 0 { sm.index_count as usize } else { 0 };
                let Some(next_v) = tv.checked_add(vc) else {
                    return false;
                };
                let Some(next_i) = ti.checked_add(ic) else {
                    return false;
                };
                if next_v > i32::MAX as usize || next_i > i32::MAX as usize {
                    return false;
                }
                mesh_vert_offsets.push(tv as u32);
                mesh_idx_offsets.push(ti as u32);
                mesh_picks.push(pick as u32);
                tv = next_v;
                ti = next_i;
            }
            (tv, ti)
        };

        if total_verts > out.vertex_capacity as usize
            || total_indices > out.index_capacity as usize
            || (total_verts > 0 && out.positions.is_null())
            || (total_indices > 0 && out.indices.is_null())
        {
            return false;
        }

        let mesh_pre = MeshPrecomputed::of(cfg);
        let (min_pt, max_pt) = if allow_inner_parallel
            && total_verts >= PARALLEL_MESH_VERTEX_THRESHOLD
            && drawn >= 2
        {
            let sync_out = SyncOutputs(*out);
            let sync_meshes = SyncPtr(meshes_slice.as_ptr());
            let order_slice = order.as_slice();
            let vo_slice = mesh_vert_offsets.as_slice();
            let io_slice = mesh_idx_offsets.as_slice();
            let picks_slice = mesh_picks.as_slice();
            let avg_verts = (total_verts / drawn).max(1);
            let chunk_size = (MESH_VERTICES_PER_CHUNK / avg_verts).clamp(1, 64);
            let chunks = drawn.div_ceil(chunk_size);
            chunk_bounds.clear();
            chunk_bounds.resize(chunks, ([f32::MAX; 3], [-f32::MAX; 3]));
            #[derive(Clone, Copy)]
            struct MutBoundsPtr(*mut ([f32; 3], [f32; 3]));
            impl MutBoundsPtr {
                #[inline(always)]
                fn get(self) -> *mut ([f32; 3], [f32; 3]) {
                    self.0
                }
            }
            unsafe impl Send for MutBoundsPtr {}
            unsafe impl Sync for MutBoundsPtr {}
            let bounds_ptr = MutBoundsPtr(chunk_bounds.as_mut_ptr());
            let single_vc = if single_mesh {
                meshes_slice[0].vertex_count as usize
            } else {
                0
            };
            let single_ic = if single_mesh && single_vc > 0 {
                meshes_slice[0].index_count as usize
            } else {
                0
            };
            unbound_jobs::parallel_for(chunks, |chunk_idx| {
                let start = chunk_idx * chunk_size;
                let end = (start + chunk_size).min(drawn);
                let mut cmin = [f32::MAX, f32::MAX, f32::MAX];
                let mut cmax = [-f32::MAX, -f32::MAX, -f32::MAX];
                if single_mesh {
                    let sm = unsafe { &*sync_meshes.get() };
                    for draw_idx in start..end {
                        let pi = order_slice[draw_idx] as usize;
                        let (pmin, pmax) = unsafe {
                            emit_mesh_particle(
                                &ctx,
                                &mesh_pre,
                                &p_slice[pi],
                                pi,
                                draw_idx,
                                sm,
                                draw_idx * single_vc,
                                draw_idx * single_ic,
                                sync_out.get(),
                                skip_indices_below,
                            )
                        };
                        cmin = vec3_min(cmin, pmin);
                        cmax = vec3_max(cmax, pmax);
                    }
                } else {
                    for draw_idx in start..end {
                        let pi = order_slice[draw_idx] as usize;
                        let pick = picks_slice[draw_idx] as usize;
                        let sm = unsafe { &*sync_meshes.get().add(pick) };
                        let (pmin, pmax) = unsafe {
                            emit_mesh_particle(
                                &ctx,
                                &mesh_pre,
                                &p_slice[pi],
                                pi,
                                draw_idx,
                                sm,
                                vo_slice[draw_idx] as usize,
                                io_slice[draw_idx] as usize,
                                sync_out.get(),
                                skip_indices_below,
                            )
                        };
                        cmin = vec3_min(cmin, pmin);
                        cmax = vec3_max(cmax, pmax);
                    }
                }
                unsafe { *bounds_ptr.get().add(chunk_idx) = (cmin, cmax) };
            });
            let mut mn = [f32::MAX; 3];
            let mut mx = [-f32::MAX; 3];
            for &(cmin, cmax) in chunk_bounds.iter() {
                mn = vec3_min(mn, cmin);
                mx = vec3_max(mx, cmax);
            }
            (mn, mx)
        } else {
            let mut cmin = [f32::MAX, f32::MAX, f32::MAX];
            let mut cmax = [-f32::MAX, -f32::MAX, -f32::MAX];
            if single_mesh {
                let sm = &meshes_slice[0];
                let vc = sm.vertex_count as usize;
                let ic = if vc > 0 { sm.index_count as usize } else { 0 };
                for draw_idx in 0..drawn {
                    let pi = order[draw_idx] as usize;
                    let (pmin, pmax) = unsafe {
                        emit_mesh_particle(
                            &ctx,
                            &mesh_pre,
                            &p_slice[pi],
                            pi,
                            draw_idx,
                            sm,
                            draw_idx * vc,
                            draw_idx * ic,
                            out,
                            skip_indices_below,
                        )
                    };
                    cmin = vec3_min(cmin, pmin);
                    cmax = vec3_max(cmax, pmax);
                }
            } else {
                for draw_idx in 0..drawn {
                    let pi = order[draw_idx] as usize;
                    let pick = mesh_picks[draw_idx] as usize;
                    let (pmin, pmax) = unsafe {
                        emit_mesh_particle(
                            &ctx,
                            &mesh_pre,
                            &p_slice[pi],
                            pi,
                            draw_idx,
                            &meshes_slice[pick],
                            mesh_vert_offsets[draw_idx] as usize,
                            mesh_idx_offsets[draw_idx] as usize,
                            out,
                            skip_indices_below,
                        )
                    };
                    cmin = vec3_min(cmin, pmin);
                    cmax = vec3_max(cmax, pmax);
                }
            }
            (cmin, cmax)
        };

        let last_finite = if total_verts > 0 {
            unsafe { vec3_is_finite(*out.positions.add(total_verts - 1)) }
        } else {
            true
        };
        unsafe {
            *out_result = NativeParticleMeshResult {
                vertex_count: total_verts as u32,
                index_count: total_indices as u32,
                particle_count: drawn as u32,
                last_vertex_finite: if last_finite { 1 } else { 0 },
                center: vec3_scale_scalar(vec3_add(min_pt, max_pt), 0.5_f32),
                _pad: 0,
            };
        }
        true
    });

    if ok { 1 } else { 0 }
}

#[allow(clippy::too_many_arguments)]
pub(super) extern "C" fn ffi_build_trails(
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
    outputs: *const NativeParticleMeshOutputs,
    out_result: *mut NativeParticleMeshResult,
) -> u32 {
    build_trails_raw(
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
        outputs,
        out_result,
        true,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build_trails_raw(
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
    outputs: *const NativeParticleMeshOutputs,
    out_result: *mut NativeParticleMeshResult,
    allow_inner_parallel: bool,
) -> u32 {
    if out_result.is_null() {
        return 0;
    }
    unsafe { *out_result = NativeParticleMeshResult::default() };
    if trails.is_null()
        || trail_count == 0
        || trail_count > i32::MAX as u32
        || config.is_null()
        || outputs.is_null()
    {
        return 0;
    }
    let cfg = unsafe { &*config };
    let out = unsafe { &*outputs };

    let t_slice = unsafe { std::slice::from_raw_parts(trails, trail_count as usize) };
    let pt_slice = if points.is_null() || point_count == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(points, point_count as usize) }
    };
    let time_slice = if times.is_null() || time_count == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(times, time_count as usize) }
    };
    let rw_slice = if ribbon_widths.is_null() || ribbon_elem_count == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(ribbon_widths, ribbon_elem_count as usize) }
    };
    let rc_slice = if ribbon_colors.is_null() || ribbon_elem_count == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(ribbon_colors, ribbon_elem_count as usize) }
    };
    let keys_slice = if keys.is_null() || key_count == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(keys, key_count as usize) }
    };
    let ck_slice = if color_keys.is_null() || color_key_count == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(color_keys, color_key_count as usize) }
    };
    let ak_slice = if alpha_keys.is_null() || alpha_key_count == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(alpha_keys, alpha_key_count as usize) }
    };
    let stream_slice = if streams.is_null() || cfg.stream_count == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(streams, cfg.stream_count as usize) }
    };

    let Some(res) = build_trails_impl(
        t_slice,
        pt_slice,
        time_slice,
        rw_slice,
        rc_slice,
        cfg,
        keys_slice,
        ck_slice,
        ak_slice,
        stream_slice,
        out,
        allow_inner_parallel,
    ) else {
        return 0;
    };
    unsafe { *out_result = res };
    1
}
