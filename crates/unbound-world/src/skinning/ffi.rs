use crate::ffi::ffi_guard;

use super::blend::apply_blend_terms_range;
use super::bones::{
    assemble_bone_matrices_batch, assemble_bone_matrices_from_skeleton,
    assemble_bone_matrices_from_transforms,
};
use super::dispatch::{
    cpu_has_avx2, recalculate_normals_submesh, recalculate_tangents_submesh, skin_batch, skin_mesh,
    transform_vertices,
};
use super::retained::{
    NativeSkinOutput, execute_retained_batch, reset_retained_store, skin_store, upsert_source_inner,
};
use super::types::{
    CHUNK_VERTS, NativeBlendShapeTerm, NativeBoneAssemblyJob, NativeBoneTransform,
    NativeBoneWeight, NativeBoneWeight1, NativeRetainedSkinJob, NativeSkinBounds, NativeSkinJob,
    NativeSkinOutputInfo, NativeSkinSourceBlendFrame, NativeSkinSourceDesc,
    PARALLEL_VERTEX_THRESHOLD, SKINNING_API_VERSION, SkinningApi,
};

static SKINNING_API: SkinningApi = SkinningApi {
    version: SKINNING_API_VERSION,
    bone_weight_size: size_of::<NativeBoneWeight>() as u32,
    bone_weight1_size: size_of::<NativeBoneWeight1>() as u32,
    bone_transform_size: size_of::<NativeBoneTransform>() as u32,
    blend_term_size: size_of::<NativeBlendShapeTerm>() as u32,
    skin_job_size: size_of::<NativeSkinJob>() as u32,
    bounds_size: size_of::<NativeSkinBounds>() as u32,
    retained_job_size: size_of::<NativeRetainedSkinJob>() as u32,
    source_desc_size: size_of::<NativeSkinSourceDesc>() as u32,
    source_blend_frame_size: size_of::<NativeSkinSourceBlendFrame>() as u32,
    output_info_size: size_of::<NativeSkinOutputInfo>() as u32,
    bone_assembly_job_size: size_of::<NativeBoneAssemblyJob>() as u32,
    assemble_bone_matrices_from_transforms: ffi_assemble_bone_matrices_from_transforms,
    assemble_bone_matrices_from_skeleton: ffi_assemble_bone_matrices_from_skeleton,
    skin_mesh: ffi_skin_mesh,
    skin_batch: ffi_skin_batch,
    apply_blend_shapes: ffi_apply_blend_shapes,
    transform_vertices: ffi_transform_vertices,
    source_upsert: ffi_source_upsert,
    source_destroy: ffi_source_destroy,
    output_create: ffi_output_create,
    output_destroy: ffi_output_destroy,
    skin_mesh_retained: ffi_skin_mesh_retained,
    skin_batch_retained: ffi_skin_batch_retained,
    output_readback: ffi_output_readback,
    reset_retained: ffi_reset_retained,
    assemble_bone_matrices_batch: ffi_assemble_bone_matrices_batch,
    recalculate_normals_submesh: ffi_recalculate_normals_submesh,
    recalculate_tangents_submesh: ffi_recalculate_tangents_submesh,
};

pub fn api() -> &'static SkinningApi {
    &SKINNING_API
}

// ---------------------------------------------------------------------------
// FFI Entry Points
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
extern "C" fn ffi_assemble_bone_matrices_from_transforms(
    bones: *const NativeBoneTransform,
    bindposes: *const [f32; 16],
    bone_count: u32,
    renderer_to_world: *const [f32; 16],
    to_root: *const [f32; 16],
    normal_to_root: *const [f32; 16],
    measured_transform: i32,
    out_matrices: *mut [f32; 16],
    out_normal_matrices: *mut [f32; 16],
    check_changed: i32,
) -> i32 {
    ffi_guard!("skin_assemble_bone_matrices_from_transforms", 1, {
        unsafe {
            if assemble_bone_matrices_from_transforms(
                bones,
                bindposes,
                bone_count,
                renderer_to_world,
                to_root,
                normal_to_root,
                measured_transform != 0,
                out_matrices,
                out_normal_matrices,
                check_changed != 0,
            ) {
                1
            } else {
                0
            }
        }
    })
}

#[allow(clippy::too_many_arguments)]
extern "C" fn ffi_assemble_bone_matrices_from_skeleton(
    skeleton_matrices: *const [f32; 16],
    skeleton_count: u32,
    skin_nodes: *const i32,
    bindposes: *const [f32; 16],
    bone_count: u32,
    to_world: *const [f32; 16],
    renderer_to_world: *const [f32; 16],
    to_root: *const [f32; 16],
    normal_to_root: *const [f32; 16],
    out_matrices: *mut [f32; 16],
    out_normal_matrices: *mut [f32; 16],
    check_changed: i32,
) -> i32 {
    ffi_guard!("skin_assemble_bone_matrices_from_skeleton", 1, {
        unsafe {
            if assemble_bone_matrices_from_skeleton(
                skeleton_matrices,
                skeleton_count,
                skin_nodes,
                bindposes,
                bone_count,
                to_world,
                renderer_to_world,
                to_root,
                normal_to_root,
                out_matrices,
                out_normal_matrices,
                check_changed != 0,
            ) {
                1
            } else {
                0
            }
        }
    })
}

extern "C" fn ffi_skin_mesh(job: *const NativeSkinJob) {
    ffi_guard!("skin_mesh", (), {
        if job.is_null() {
            return;
        }
        unsafe { skin_mesh(&*job) };
    })
}

extern "C" fn ffi_skin_batch(jobs: *const NativeSkinJob, job_count: u32) {
    ffi_guard!("skin_batch", (), {
        if jobs.is_null() || job_count == 0 {
            return;
        }
        let slice = unsafe { std::slice::from_raw_parts(jobs, job_count as usize) };
        unsafe { skin_batch(slice) };
    })
}

extern "C" fn ffi_apply_blend_shapes(
    vertex_count: u32,
    dst_positions: *mut [f32; 3],
    dst_normals: *mut [f32; 3],
    dst_tangents: *mut [f32; 4],
    terms: *const NativeBlendShapeTerm,
    term_count: u32,
    force_single_thread: i32,
) {
    ffi_guard!("skin_apply_blend_shapes", (), {
        let count = vertex_count as usize;
        if count == 0 || dst_positions.is_null() || terms.is_null() || term_count == 0 {
            return;
        }
        let term_slice = unsafe { std::slice::from_raw_parts(terms, term_count as usize) };
        let use_avx2 = cpu_has_avx2();
        let num_chunks = count.div_ceil(CHUNK_VERTS);
        if force_single_thread != 0 || count < PARALLEL_VERTEX_THRESHOLD || num_chunks <= 1 {
            unsafe {
                apply_blend_terms_range(
                    0,
                    count,
                    dst_positions,
                    dst_normals,
                    dst_tangents,
                    term_slice,
                    use_avx2,
                );
            }
        } else {
            #[derive(Clone, Copy)]
            struct BlendPtrs {
                dp: *mut [f32; 3],
                dn: *mut [f32; 3],
                dt: *mut [f32; 4],
                terms: *const NativeBlendShapeTerm,
                term_count: usize,
            }
            unsafe impl Send for BlendPtrs {}
            unsafe impl Sync for BlendPtrs {}
            let ptrs = BlendPtrs {
                dp: dst_positions,
                dn: dst_normals,
                dt: dst_tangents,
                terms,
                term_count: term_count as usize,
            };
            unbound_jobs::parallel_for(num_chunks, |c| {
                let p = ptrs;
                let start = c * CHUNK_VERTS;
                let end = (start + CHUNK_VERTS).min(count);
                let ts = unsafe { std::slice::from_raw_parts(p.terms, p.term_count) };
                unsafe { apply_blend_terms_range(start, end, p.dp, p.dn, p.dt, ts, use_avx2) };
            });
        }
    })
}

#[allow(clippy::too_many_arguments)]
extern "C" fn ffi_transform_vertices(
    vertex_count: u32,
    matrix: *const [f32; 16],
    src_positions: *const [f32; 3],
    dst_positions: *mut [f32; 3],
    src_normals: *const [f32; 3],
    dst_normals: *mut [f32; 3],
    src_tangents: *const [f32; 4],
    dst_tangents: *mut [f32; 4],
    out_bounds: *mut NativeSkinBounds,
    force_single_thread: i32,
) {
    ffi_guard!("skin_transform_vertices", (), {
        if matrix.is_null() {
            return;
        }
        unsafe {
            transform_vertices(
                vertex_count,
                &*matrix,
                src_positions,
                dst_positions,
                src_normals,
                dst_normals,
                src_tangents,
                dst_tangents,
                out_bounds,
                force_single_thread != 0,
            );
        }
    })
}

pub(super) extern "C" fn ffi_source_upsert(id: u64, desc: *const NativeSkinSourceDesc) -> u64 {
    ffi_guard!("skin_source_upsert", 0, {
        if desc.is_null() {
            return 0;
        }
        unsafe { upsert_source_inner(id, &*desc) }
    })
}

pub(super) extern "C" fn ffi_source_destroy(id: u64) {
    ffi_guard!("skin_source_destroy", (), {
        if id == 0 {
            return;
        }
        let mut store = skin_store().lock().unwrap_or_else(|e| e.into_inner());
        store.sources.remove(&id);
    })
}

pub(super) extern "C" fn ffi_output_create() -> u64 {
    ffi_guard!("skin_output_create", 0, {
        let mut store = skin_store().lock().unwrap_or_else(|e| e.into_inner());
        let id = store.next_output_id;
        store.next_output_id = store.next_output_id.wrapping_add(1).max(1);
        store.outputs.insert(id, NativeSkinOutput::new());
        id
    })
}

pub(super) extern "C" fn ffi_output_destroy(id: u64) {
    ffi_guard!("skin_output_destroy", (), {
        if id == 0 {
            return;
        }
        let mut store = skin_store().lock().unwrap_or_else(|e| e.into_inner());
        store.outputs.remove(&id);
    })
}

extern "C" fn ffi_skin_mesh_retained(job: *const NativeRetainedSkinJob) -> i32 {
    ffi_guard!("skin_mesh_retained", 0, {
        if job.is_null() {
            return 0;
        }
        let slice = unsafe { std::slice::from_ref(&*job) };
        if unsafe { execute_retained_batch(slice) } {
            1
        } else {
            0
        }
    })
}

pub(super) extern "C" fn ffi_skin_batch_retained(
    jobs: *const NativeRetainedSkinJob,
    job_count: u32,
) -> i32 {
    ffi_guard!("skin_batch_retained", 0, {
        if job_count == 0 {
            return 1;
        }
        if jobs.is_null() {
            return 0;
        }
        let slice = unsafe { std::slice::from_raw_parts(jobs, job_count as usize) };
        if unsafe { execute_retained_batch(slice) } {
            1
        } else {
            0
        }
    })
}

extern "C" fn ffi_output_readback(
    output_id: u64,
    dst_positions: *mut [f32; 3],
    dst_normals: *mut [f32; 3],
    dst_tangents: *mut [f32; 4],
    vertex_capacity: u32,
    out_info: *mut NativeSkinOutputInfo,
) -> i32 {
    ffi_guard!("skin_output_readback", 0, {
        if output_id == 0 {
            return 0;
        }
        let store = skin_store().lock().unwrap_or_else(|e| e.into_inner());
        let Some(output) = store.outputs.get(&output_id) else {
            return 0;
        };
        let front = &output.front;
        let vc = front.positions.len();
        let has_normals = front.normals.len() == vc && vc > 0;
        let has_tangents = front.tangents.len() == vc && vc > 0;
        if !out_info.is_null() {
            unsafe {
                *out_info = NativeSkinOutputInfo {
                    vertex_count: vc as u32,
                    has_normals: u32::from(has_normals),
                    has_tangents: u32::from(has_tangents),
                    _pad: 0,
                    bounds: output.bounds,
                };
            }
        }
        let cap = vertex_capacity as usize;
        if vc > 0 {
            if cap < vc {
                return 0;
            }
            if !dst_positions.is_null() {
                unsafe {
                    std::ptr::copy_nonoverlapping(front.positions.as_ptr(), dst_positions, vc);
                }
            }
            if has_normals && !dst_normals.is_null() {
                unsafe {
                    std::ptr::copy_nonoverlapping(front.normals.as_ptr(), dst_normals, vc);
                }
            }
            if has_tangents && !dst_tangents.is_null() {
                unsafe {
                    std::ptr::copy_nonoverlapping(front.tangents.as_ptr(), dst_tangents, vc);
                }
            }
        }
        1
    })
}

extern "C" fn ffi_reset_retained() {
    ffi_guard!("skin_reset_retained", (), {
        reset_retained_store();
    })
}

extern "C" fn ffi_assemble_bone_matrices_batch(
    jobs: *const NativeBoneAssemblyJob,
    job_count: u32,
    measured_transform: i32,
    force_single_thread: i32,
) -> i32 {
    ffi_guard!("skin_assemble_bone_matrices_batch", 0, {
        if job_count == 0 {
            return 1;
        }
        if jobs.is_null() {
            return 0;
        }
        let slice = unsafe { std::slice::from_raw_parts(jobs, job_count as usize) };
        unsafe {
            assemble_bone_matrices_batch(slice, measured_transform != 0, force_single_thread != 0);
        }
        1
    })
}

extern "C" fn ffi_recalculate_normals_submesh(
    vertex_count: u32,
    positions: *const [f32; 3],
    indices: *const i32,
    index_count: u32,
    base_vertex: i32,
    out_normals: *mut [f32; 3],
    flags: u32,
) -> i32 {
    ffi_guard!("skin_recalculate_normals_submesh", 0, {
        let ok = unsafe {
            recalculate_normals_submesh(
                vertex_count,
                positions,
                indices,
                index_count,
                base_vertex,
                out_normals,
                flags,
            )
        };
        i32::from(ok)
    })
}

#[allow(clippy::too_many_arguments)]
extern "C" fn ffi_recalculate_tangents_submesh(
    vertex_count: u32,
    positions: *const [f32; 3],
    normals: *const [f32; 3],
    uvs: *const [f32; 4],
    indices: *const i32,
    index_count: u32,
    base_vertex: i32,
    out_tangents: *mut [f32; 4],
    flags: u32,
) -> i32 {
    ffi_guard!("skin_recalculate_tangents_submesh", 0, {
        let ok = unsafe {
            recalculate_tangents_submesh(
                vertex_count,
                positions,
                normals,
                uvs,
                indices,
                index_count,
                base_vertex,
                out_tangents,
                flags,
            )
        };
        i32::from(ok)
    })
}
