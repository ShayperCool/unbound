#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
use super::avx2;
use super::blend::apply_blend_terms_range;
use super::bones::{compute_bounds_range, merge_bounds};
#[cfg(target_arch = "aarch64")]
use super::neon;
use super::portable::{expand_bounds_scalar, transform_single_portable};
#[cfg(not(target_arch = "aarch64"))]
use super::portable::{
    skin_fixed1_portable, skin_fixed2_portable, skin_fixed4_portable, skin_variable_portable,
    transform_range_portable,
};
use super::types::{
    BATCH_PARALLEL_VERTEX_THRESHOLD, CHUNK_VERTS, NativeSkinBounds, NativeSkinJob,
    PARALLEL_VERTEX_THRESHOLD, RECALC_NORMALS_FLAG_CLEAR, RECALC_NORMALS_FLAG_FORCE_SINGLE_THREAD,
    RECALC_NORMALS_FLAG_NORMALIZE, SKIN_FLAG_COMPUTE_BOUNDS, SKIN_FLAG_FORCE_SINGLE_THREAD,
    SKIN_FLAG_IS_SKINNED, SKIN_FLAG_SAME_NORMAL_MAT, SKIN_FLAG_VARIABLE_WEIGHTS,
};

use std::cell::RefCell;

// ---------------------------------------------------------------------------
// Dispatch Helpers
// ---------------------------------------------------------------------------

thread_local! {
    /// Reusable per-thread chunk-bounds scratch for huge meshes (`num_chunks > 128`, >32k verts)
    /// so steady-state parallel skinning/transform never allocates on the heap.
    static CHUNK_BOUNDS_SCRATCH: RefCell<Vec<NativeSkinBounds>> = const { RefCell::new(Vec::new()) };
}

pub(super) fn shrink_dispatch_scratch() {
    CHUNK_BOUNDS_SCRATCH.with(|cell| {
        if let Ok(mut v) = cell.try_borrow_mut() {
            v.clear();
            v.shrink_to_fit();
        }
    });
}

#[inline]
fn parallel_reduce_chunk_bounds(
    num_chunks: usize,
    run_chunk: impl Fn(usize) -> NativeSkinBounds + Sync,
) -> NativeSkinBounds {
    const STACK_CHUNKS: usize = 128;
    #[derive(Clone, Copy)]
    struct BoundsPtr(*mut NativeSkinBounds);
    impl BoundsPtr {
        #[inline(always)]
        fn get(self) -> *mut NativeSkinBounds {
            self.0
        }
    }
    unsafe impl Send for BoundsPtr {}
    unsafe impl Sync for BoundsPtr {}

    if num_chunks <= STACK_CHUNKS {
        let mut stack_bounds = [NativeSkinBounds::default(); STACK_CHUNKS];
        let ptr = BoundsPtr(stack_bounds.as_mut_ptr());
        unbound_jobs::parallel_for(num_chunks, |c| {
            let b = run_chunk(c);
            unsafe { *ptr.get().add(c) = b };
        });
        let mut acc = stack_bounds[0];
        for b in &stack_bounds[1..num_chunks] {
            acc = merge_bounds(acc, *b);
        }
        acc
    } else {
        let mut chunk_bounds = CHUNK_BOUNDS_SCRATCH.with(|cell| {
            cell.try_borrow_mut()
                .map(|mut v| std::mem::take(&mut *v))
                .unwrap_or_default()
        });
        chunk_bounds.clear();
        chunk_bounds.resize(num_chunks, NativeSkinBounds::default());
        let ptr = BoundsPtr(chunk_bounds.as_mut_ptr());
        unbound_jobs::parallel_for(num_chunks, |c| {
            let b = run_chunk(c);
            unsafe { *ptr.get().add(c) = b };
        });
        let mut acc = chunk_bounds[0];
        for b in &chunk_bounds[1..num_chunks] {
            acc = merge_bounds(acc, *b);
        }
        CHUNK_BOUNDS_SCRATCH.with(|cell| {
            if let Ok(mut slot) = cell.try_borrow_mut()
                && chunk_bounds.capacity() > slot.capacity()
            {
                *slot = chunk_bounds;
            }
        });
        acc
    }
}

#[inline]
pub(super) fn cpu_has_avx2() -> bool {
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    {
        std::arch::is_x86_feature_detected!("avx2")
    }
    #[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
    {
        false
    }
}

macro_rules! dispatch_skin_kernel {
    ($($fn_avx2:ident)::+, $($fn_neon:ident)::+, $fn_port:ident, $use_avx2:expr, $has_n:expr, $has_t:expr, $same_nm:expr, $($arg:expr),+) => {
        match ($has_n, $has_t, $same_nm) {
            (true, true, true) => {
                #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
                if $use_avx2 { unsafe { $($fn_avx2)::+::<true, true, true>($($arg),+) } }
                else { unsafe { $fn_port::<true, true, true>($($arg),+) } }
                #[cfg(target_arch = "aarch64")]
                {
                    let _ = $use_avx2;
                    unsafe { $($fn_neon)::+::<true, true, true>($($arg),+) }
                }
                #[cfg(not(any(target_arch = "x86", target_arch = "x86_64", target_arch = "aarch64")))]
                unsafe { $fn_port::<true, true, true>($($arg),+) }
            }
            (true, true, false) => {
                #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
                if $use_avx2 { unsafe { $($fn_avx2)::+::<true, true, false>($($arg),+) } }
                else { unsafe { $fn_port::<true, true, false>($($arg),+) } }
                #[cfg(target_arch = "aarch64")]
                {
                    let _ = $use_avx2;
                    unsafe { $($fn_neon)::+::<true, true, false>($($arg),+) }
                }
                #[cfg(not(any(target_arch = "x86", target_arch = "x86_64", target_arch = "aarch64")))]
                unsafe { $fn_port::<true, true, false>($($arg),+) }
            }
            (true, false, true) => {
                #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
                if $use_avx2 { unsafe { $($fn_avx2)::+::<true, false, true>($($arg),+) } }
                else { unsafe { $fn_port::<true, false, true>($($arg),+) } }
                #[cfg(target_arch = "aarch64")]
                {
                    let _ = $use_avx2;
                    unsafe { $($fn_neon)::+::<true, false, true>($($arg),+) }
                }
                #[cfg(not(any(target_arch = "x86", target_arch = "x86_64", target_arch = "aarch64")))]
                unsafe { $fn_port::<true, false, true>($($arg),+) }
            }
            (true, false, false) => {
                #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
                if $use_avx2 { unsafe { $($fn_avx2)::+::<true, false, false>($($arg),+) } }
                else { unsafe { $fn_port::<true, false, false>($($arg),+) } }
                #[cfg(target_arch = "aarch64")]
                {
                    let _ = $use_avx2;
                    unsafe { $($fn_neon)::+::<true, false, false>($($arg),+) }
                }
                #[cfg(not(any(target_arch = "x86", target_arch = "x86_64", target_arch = "aarch64")))]
                unsafe { $fn_port::<true, false, false>($($arg),+) }
            }
            (false, true, _) => {
                #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
                if $use_avx2 { unsafe { $($fn_avx2)::+::<false, true, true>($($arg),+) } }
                else { unsafe { $fn_port::<false, true, true>($($arg),+) } }
                #[cfg(target_arch = "aarch64")]
                {
                    let _ = $use_avx2;
                    unsafe { $($fn_neon)::+::<false, true, true>($($arg),+) }
                }
                #[cfg(not(any(target_arch = "x86", target_arch = "x86_64", target_arch = "aarch64")))]
                unsafe { $fn_port::<false, true, true>($($arg),+) }
            }
            (false, false, _) => {
                #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
                if $use_avx2 { unsafe { $($fn_avx2)::+::<false, false, true>($($arg),+) } }
                else { unsafe { $fn_port::<false, false, true>($($arg),+) } }
                #[cfg(target_arch = "aarch64")]
                {
                    let _ = $use_avx2;
                    unsafe { $($fn_neon)::+::<false, false, true>($($arg),+) }
                }
                #[cfg(not(any(target_arch = "x86", target_arch = "x86_64", target_arch = "aarch64")))]
                unsafe { $fn_port::<false, false, true>($($arg),+) }
            }
        }
    };
}

unsafe fn execute_chunk(
    job: &NativeSkinJob,
    start: usize,
    end: usize,
    use_avx2: bool,
) -> NativeSkinBounds {
    let has_n = !job.src_normals.is_null() && !job.dst_normals.is_null();
    let has_t = !job.src_tangents.is_null() && !job.dst_tangents.is_null();
    let is_skinned = (job.flags & SKIN_FLAG_IS_SKINNED) != 0;
    let has_shapes = job.blend_term_count > 0 && !job.blend_terms.is_null();

    let (in_pos, in_norm, in_tan) = if has_shapes || !is_skinned {
        // Copy chunk from source to destination (when not in-place) so blend shapes run hot in L1.
        let len = end - start;
        if job.src_positions as *const _ != job.dst_positions as *const _ {
            unsafe {
                std::ptr::copy_nonoverlapping(
                    job.src_positions.add(start),
                    job.dst_positions.add(start),
                    len,
                );
            }
        }
        if has_n && job.src_normals as *const _ != job.dst_normals as *const _ {
            unsafe {
                std::ptr::copy_nonoverlapping(
                    job.src_normals.add(start),
                    job.dst_normals.add(start),
                    len,
                );
            }
        }
        if has_t && job.src_tangents as *const _ != job.dst_tangents as *const _ {
            unsafe {
                std::ptr::copy_nonoverlapping(
                    job.src_tangents.add(start),
                    job.dst_tangents.add(start),
                    len,
                );
            }
        }
        if has_shapes {
            let terms = unsafe {
                std::slice::from_raw_parts(job.blend_terms, job.blend_term_count as usize)
            };
            unsafe {
                apply_blend_terms_range(
                    start,
                    end,
                    job.dst_positions,
                    if has_n {
                        job.dst_normals
                    } else {
                        std::ptr::null_mut()
                    },
                    if has_t {
                        job.dst_tangents
                    } else {
                        std::ptr::null_mut()
                    },
                    terms,
                    use_avx2,
                );
            }
        }
        (
            job.dst_positions as *const [f32; 3],
            if has_n {
                job.dst_normals as *const [f32; 3]
            } else {
                std::ptr::null()
            },
            if has_t {
                job.dst_tangents as *const [f32; 4]
            } else {
                std::ptr::null()
            },
        )
    } else {
        (
            job.src_positions,
            if has_n {
                job.src_normals
            } else {
                std::ptr::null()
            },
            if has_t {
                job.src_tangents
            } else {
                std::ptr::null()
            },
        )
    };

    if !is_skinned {
        return if (job.flags & SKIN_FLAG_COMPUTE_BOUNDS) != 0 {
            compute_bounds_range(job.dst_positions, start, end)
        } else {
            NativeSkinBounds::default()
        };
    }

    let variable = (job.flags & SKIN_FLAG_VARIABLE_WEIGHTS) != 0;
    let same_nm = (job.flags & SKIN_FLAG_SAME_NORMAL_MAT) != 0;

    // Defensive guard: if required bone matrix pointers are null, clamp effective bone_count to 0
    // so every vertex uses `fallback` / `normal_fallback` cleanly without null dereference while
    // preserving distinct `normal_fallback` when `!same_nm`.
    let mut sanitized = *job;
    if sanitized.matrices.is_null() || (!same_nm && sanitized.normal_matrices.is_null()) {
        sanitized.bone_count = 0;
    }

    if variable {
        dispatch_skin_kernel!(
            avx2::skin_variable,
            neon::skin_variable,
            skin_variable_portable,
            use_avx2,
            has_n,
            has_t,
            same_nm,
            &sanitized,
            in_pos,
            in_norm,
            in_tan,
            start,
            end
        )
    } else if sanitized.fixed_weights.is_null() {
        // Defensive fallback when fixed weights pointer is null: transform every vertex by fallback.
        let mut min = [0.0f32; 3];
        let mut max = [0.0f32; 3];
        let fb = &sanitized.fallback;
        let nfb = if same_nm {
            &sanitized.fallback
        } else {
            &sanitized.normal_fallback
        };
        for i in start..end {
            let v = unsafe { *in_pos.add(i) };
            let p = match (has_n, has_t, same_nm) {
                (true, true, true) => unsafe {
                    transform_single_portable::<true, true, true>(
                        fb,
                        nfb,
                        v,
                        in_norm,
                        sanitized.dst_normals,
                        in_tan,
                        sanitized.dst_tangents,
                        i,
                    )
                },
                (true, true, false) => unsafe {
                    transform_single_portable::<true, true, false>(
                        fb,
                        nfb,
                        v,
                        in_norm,
                        sanitized.dst_normals,
                        in_tan,
                        sanitized.dst_tangents,
                        i,
                    )
                },
                (true, false, true) => unsafe {
                    transform_single_portable::<true, false, true>(
                        fb,
                        nfb,
                        v,
                        in_norm,
                        sanitized.dst_normals,
                        in_tan,
                        sanitized.dst_tangents,
                        i,
                    )
                },
                (true, false, false) => unsafe {
                    transform_single_portable::<true, false, false>(
                        fb,
                        nfb,
                        v,
                        in_norm,
                        sanitized.dst_normals,
                        in_tan,
                        sanitized.dst_tangents,
                        i,
                    )
                },
                (false, true, _) => unsafe {
                    transform_single_portable::<false, true, true>(
                        fb,
                        nfb,
                        v,
                        in_norm,
                        sanitized.dst_normals,
                        in_tan,
                        sanitized.dst_tangents,
                        i,
                    )
                },
                (false, false, _) => unsafe {
                    transform_single_portable::<false, false, true>(
                        fb,
                        nfb,
                        v,
                        in_norm,
                        sanitized.dst_normals,
                        in_tan,
                        sanitized.dst_tangents,
                        i,
                    )
                },
            };
            unsafe { *sanitized.dst_positions.add(i) = p };
            expand_bounds_scalar(i == start, p, &mut min, &mut max);
        }
        NativeSkinBounds { min, max }
    } else if sanitized.max_bones <= 1 {
        dispatch_skin_kernel!(
            avx2::skin_fixed1,
            neon::skin_fixed1,
            skin_fixed1_portable,
            use_avx2,
            has_n,
            has_t,
            same_nm,
            &sanitized,
            in_pos,
            in_norm,
            in_tan,
            start,
            end
        )
    } else if sanitized.max_bones == 2 {
        dispatch_skin_kernel!(
            avx2::skin_fixed2,
            neon::skin_fixed2,
            skin_fixed2_portable,
            use_avx2,
            has_n,
            has_t,
            same_nm,
            &sanitized,
            in_pos,
            in_norm,
            in_tan,
            start,
            end
        )
    } else {
        dispatch_skin_kernel!(
            avx2::skin_fixed4,
            neon::skin_fixed4,
            skin_fixed4_portable,
            use_avx2,
            has_n,
            has_t,
            same_nm,
            &sanitized,
            in_pos,
            in_norm,
            in_tan,
            start,
            end
        )
    }
}

/// Executes a single `NativeSkinJob`, optionally already inside a Rayon thread pool.
unsafe fn execute_job(job: &NativeSkinJob, in_pool: bool, use_avx2: bool) {
    let count = job.vertex_count as usize;
    if count == 0 || job.src_positions.is_null() || job.dst_positions.is_null() {
        if !job.out_bounds.is_null() && (job.flags & SKIN_FLAG_COMPUTE_BOUNDS) != 0 {
            unsafe { *job.out_bounds = NativeSkinBounds::default() };
        }
        return;
    }

    let force_single = (job.flags & SKIN_FLAG_FORCE_SINGLE_THREAD) != 0;
    let num_chunks = count.div_ceil(CHUNK_VERTS);

    let final_bounds =
        if force_single || count < PARALLEL_VERTEX_THRESHOLD || num_chunks <= 1 || in_pool {
            let mut acc = NativeSkinBounds::default();
            for c in 0..num_chunks {
                let start = c * CHUNK_VERTS;
                let end = (start + CHUNK_VERTS).min(count);
                let b = unsafe { execute_chunk(job, start, end, use_avx2) };
                acc = if c == 0 { b } else { merge_bounds(acc, b) };
            }
            acc
        } else {
            parallel_reduce_chunk_bounds(num_chunks, |c| {
                let start = c * CHUNK_VERTS;
                let end = (start + CHUNK_VERTS).min(count);
                unsafe { execute_chunk(job, start, end, use_avx2) }
            })
        };

    if !job.out_bounds.is_null() && (job.flags & SKIN_FLAG_COMPUTE_BOUNDS) != 0 {
        unsafe { *job.out_bounds = final_bounds };
    }
}

/// Executes a single mesh deformation job.
///
/// # Safety
/// All buffers referenced by `job` must remain valid and non-aliasing (except `src == dst`
/// in-place buffers) for the duration of the call.
pub unsafe fn skin_mesh(job: &NativeSkinJob) {
    let use_avx2 = cpu_has_avx2();
    unsafe { execute_job(job, false, use_avx2) };
}

/// Executes a batch of independent mesh deformation jobs in one parallel pool dispatch.
///
/// # Safety
/// All jobs must write to mutually disjoint destination buffers.
pub unsafe fn skin_batch(jobs: &[NativeSkinJob]) {
    if jobs.is_empty() {
        return;
    }
    if jobs.len() == 1 {
        unsafe { skin_mesh(&jobs[0]) };
        return;
    }
    let use_avx2 = cpu_has_avx2();
    let mut total_verts = 0usize;
    let mut any_force_single = false;
    for j in jobs {
        total_verts = total_verts.saturating_add(j.vertex_count as usize);
        if (j.flags & SKIN_FLAG_FORCE_SINGLE_THREAD) != 0 {
            any_force_single = true;
        }
    }
    if any_force_single || total_verts < BATCH_PARALLEL_VERTEX_THRESHOLD {
        for j in jobs {
            unsafe { execute_job(j, false, use_avx2) };
        }
    } else {
        unbound_jobs::parallel_for(jobs.len(), |i| {
            unsafe { execute_job(&jobs[i], true, use_avx2) };
        });
    }
}

/// Applies an affine 4x4 matrix to vertex positions (`MulPoint3x4`), optional normals (`MulVec`),
/// and optional tangents (`MulVec`, preserving `w`), optionally returning tight AABB bounds.
///
/// # Safety
/// All non-null pointers must be valid for `vertex_count` elements.
#[allow(clippy::too_many_arguments)]
pub unsafe fn transform_vertices(
    vertex_count: u32,
    matrix: &[f32; 16],
    src_positions: *const [f32; 3],
    dst_positions: *mut [f32; 3],
    src_normals: *const [f32; 3],
    dst_normals: *mut [f32; 3],
    src_tangents: *const [f32; 4],
    dst_tangents: *mut [f32; 4],
    out_bounds: *mut NativeSkinBounds,
    force_single_thread: bool,
) {
    let count = vertex_count as usize;
    if count == 0 || src_positions.is_null() || dst_positions.is_null() {
        if !out_bounds.is_null() {
            unsafe { *out_bounds = NativeSkinBounds::default() };
        }
        return;
    }

    let has_n = !src_normals.is_null() && !dst_normals.is_null();
    let has_t = !src_tangents.is_null() && !dst_tangents.is_null();
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    let use_avx2 = cpu_has_avx2();
    let mat = *matrix;

    // Wrapper to send raw pointers across Rayon closures cleanly.
    #[derive(Clone, Copy)]
    struct TransformPtrs {
        sp: *const [f32; 3],
        dp: *mut [f32; 3],
        sn: *const [f32; 3],
        dn: *mut [f32; 3],
        st: *const [f32; 4],
        dt: *mut [f32; 4],
    }
    unsafe impl Send for TransformPtrs {}
    unsafe impl Sync for TransformPtrs {}

    let ptrs = TransformPtrs {
        sp: src_positions,
        dp: dst_positions,
        sn: src_normals,
        dn: dst_normals,
        st: src_tangents,
        dt: dst_tangents,
    };

    let run_range = |start: usize, end: usize| -> NativeSkinBounds {
        let p = ptrs;
        match (has_n, has_t) {
            (true, true) => {
                #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
                if use_avx2 {
                    return unsafe {
                        avx2::transform_range::<true, true>(
                            &mat, p.sp, p.dp, p.sn, p.dn, p.st, p.dt, start, end,
                        )
                    };
                }
                #[cfg(target_arch = "aarch64")]
                return unsafe {
                    neon::transform_range::<true, true>(
                        &mat, p.sp, p.dp, p.sn, p.dn, p.st, p.dt, start, end,
                    )
                };
                #[cfg(not(target_arch = "aarch64"))]
                unsafe {
                    transform_range_portable::<true, true>(
                        &mat, p.sp, p.dp, p.sn, p.dn, p.st, p.dt, start, end,
                    )
                }
            }
            (true, false) => {
                #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
                if use_avx2 {
                    return unsafe {
                        avx2::transform_range::<true, false>(
                            &mat, p.sp, p.dp, p.sn, p.dn, p.st, p.dt, start, end,
                        )
                    };
                }
                #[cfg(target_arch = "aarch64")]
                return unsafe {
                    neon::transform_range::<true, false>(
                        &mat, p.sp, p.dp, p.sn, p.dn, p.st, p.dt, start, end,
                    )
                };
                #[cfg(not(target_arch = "aarch64"))]
                unsafe {
                    transform_range_portable::<true, false>(
                        &mat, p.sp, p.dp, p.sn, p.dn, p.st, p.dt, start, end,
                    )
                }
            }
            (false, true) => {
                #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
                if use_avx2 {
                    return unsafe {
                        avx2::transform_range::<false, true>(
                            &mat, p.sp, p.dp, p.sn, p.dn, p.st, p.dt, start, end,
                        )
                    };
                }
                #[cfg(target_arch = "aarch64")]
                return unsafe {
                    neon::transform_range::<false, true>(
                        &mat, p.sp, p.dp, p.sn, p.dn, p.st, p.dt, start, end,
                    )
                };
                #[cfg(not(target_arch = "aarch64"))]
                unsafe {
                    transform_range_portable::<false, true>(
                        &mat, p.sp, p.dp, p.sn, p.dn, p.st, p.dt, start, end,
                    )
                }
            }
            (false, false) => {
                #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
                if use_avx2 {
                    return unsafe {
                        avx2::transform_range::<false, false>(
                            &mat, p.sp, p.dp, p.sn, p.dn, p.st, p.dt, start, end,
                        )
                    };
                }
                #[cfg(target_arch = "aarch64")]
                return unsafe {
                    neon::transform_range::<false, false>(
                        &mat, p.sp, p.dp, p.sn, p.dn, p.st, p.dt, start, end,
                    )
                };
                #[cfg(not(target_arch = "aarch64"))]
                unsafe {
                    transform_range_portable::<false, false>(
                        &mat, p.sp, p.dp, p.sn, p.dn, p.st, p.dt, start, end,
                    )
                }
            }
        }
    };

    let num_chunks = count.div_ceil(CHUNK_VERTS);
    let bounds = if force_single_thread || count < PARALLEL_VERTEX_THRESHOLD || num_chunks <= 1 {
        let mut acc = NativeSkinBounds::default();
        for c in 0..num_chunks {
            let start = c * CHUNK_VERTS;
            let end = (start + CHUNK_VERTS).min(count);
            let b = run_range(start, end);
            acc = if c == 0 { b } else { merge_bounds(acc, b) };
        }
        acc
    } else {
        parallel_reduce_chunk_bounds(num_chunks, |c| {
            let start = c * CHUNK_VERTS;
            let end = (start + CHUNK_VERTS).min(count);
            run_range(start, end)
        })
    };

    if !out_bounds.is_null() {
        unsafe { *out_bounds = bounds };
    }
}

/// Unity's `Vector3.kEpsilon` (`1e-5f`) used by `Vector3.Normalize` / `Mesh.RecalculateNormals`.
const VECTOR3_NORMALIZE_EPSILON: f32 = 1e-5_f32;

#[inline]
fn normalize_normals_slice(normals: &mut [[f32; 3]]) {
    for n in normals.iter_mut() {
        let nx = n[0];
        let ny = n[1];
        let nz = n[2];
        let mag = (nx * nx + ny * ny + nz * nz).sqrt();
        if mag > VECTOR3_NORMALIZE_EPSILON {
            n[0] = nx / mag;
            n[1] = ny / mag;
            n[2] = nz / mag;
        } else {
            *n = [0.0, 0.0, 0.0];
        }
    }
}

/// Accumulates face normals for one triangle submesh and optionally clears / normalizes
/// `out_normals` in place with zero heap allocations.
///
/// Out-of-range triangle indices (after adding `base_vertex`) are safely skipped instead of
/// indexing out of bounds. Degenerate/zero-area faces contribute `(0, 0, 0)` and vertices with
/// accumulated magnitude `<= 1e-5` (or NaN) normalize to `(0, 0, 0)`, matching `Vector3.normalized`.
///
/// # Safety
/// When `vertex_count > 0`, `out_normals` must be valid for `vertex_count` writable elements, and
/// when `index_count >= 3`, `positions` (`vertex_count` elements) and `indices` (`index_count`
/// elements) must be valid readable slices that do not alias `out_normals`.
pub unsafe fn recalculate_normals_submesh(
    vertex_count: u32,
    positions: *const [f32; 3],
    indices: *const i32,
    index_count: u32,
    base_vertex: i32,
    out_normals: *mut [f32; 3],
    flags: u32,
) -> bool {
    let vcount = vertex_count as usize;
    if vcount == 0 {
        return true;
    }
    if out_normals.is_null() {
        return false;
    }
    let icount = index_count as usize;
    if icount >= 3 {
        if positions.is_null() || indices.is_null() {
            return false;
        }
        // Reject aliasing/overlapping `positions` and `out_normals` buffers before forming
        // `&[[f32; 3]]` and `&mut [[f32; 3]]` slices.
        let Some(byte_len) = vcount.checked_mul(std::mem::size_of::<[f32; 3]>()) else {
            return false;
        };
        let p_start = positions as usize;
        let n_start = out_normals as usize;
        let Some(p_end) = p_start.checked_add(byte_len) else {
            return false;
        };
        let Some(n_end) = n_start.checked_add(byte_len) else {
            return false;
        };
        if p_start < n_end && n_start < p_end {
            return false;
        }
    }
    let normals = unsafe { std::slice::from_raw_parts_mut(out_normals, vcount) };
    if (flags & RECALC_NORMALS_FLAG_CLEAR) != 0 {
        normals.fill([0.0, 0.0, 0.0]);
    }

    if icount >= 3 {
        let verts = unsafe { std::slice::from_raw_parts(positions, vcount) };
        let idxs = unsafe { std::slice::from_raw_parts(indices, icount) };
        let base = base_vertex as i64;
        let limit = vcount as u64;
        let tri_end = (icount / 3) * 3;
        let mut i = 0usize;
        while i < tri_end {
            let a_i = idxs[i] as i64 + base;
            let b_i = idxs[i + 1] as i64 + base;
            let c_i = idxs[i + 2] as i64 + base;
            i += 3;
            let a = a_i as u64;
            let b = b_i as u64;
            let c = c_i as u64;
            // Signed negative values wrap to >= i64::MAX as u64, so a single unsigned compare
            // guards both < 0 and >= vcount.
            if a >= limit || b >= limit || c >= limit {
                continue;
            }
            let a = a as usize;
            let b = b as usize;
            let c = c as usize;
            // SAFETY: bounds checked above against `limit == vcount`.
            let va = unsafe { *verts.get_unchecked(a) };
            let vb = unsafe { *verts.get_unchecked(b) };
            let vc = unsafe { *verts.get_unchecked(c) };
            let abx = vb[0] - va[0];
            let aby = vb[1] - va[1];
            let abz = vb[2] - va[2];
            let acx = vc[0] - va[0];
            let acy = vc[1] - va[1];
            let acz = vc[2] - va[2];
            let nx = aby * acz - abz * acy;
            let ny = abz * acx - abx * acz;
            let nz = abx * acy - aby * acx;
            unsafe {
                let na = normals.get_unchecked_mut(a);
                na[0] += nx;
                na[1] += ny;
                na[2] += nz;
                let nb = normals.get_unchecked_mut(b);
                nb[0] += nx;
                nb[1] += ny;
                nb[2] += nz;
                let nc = normals.get_unchecked_mut(c);
                nc[0] += nx;
                nc[1] += ny;
                nc[2] += nz;
            }
        }
    }

    if (flags & RECALC_NORMALS_FLAG_NORMALIZE) != 0 {
        let force_single = (flags & RECALC_NORMALS_FLAG_FORCE_SINGLE_THREAD) != 0;
        let num_chunks = vcount.div_ceil(CHUNK_VERTS);
        if force_single || vcount < PARALLEL_VERTEX_THRESHOLD || num_chunks <= 1 {
            normalize_normals_slice(normals);
        } else {
            #[derive(Clone, Copy)]
            struct NormPtr(*mut [f32; 3]);
            impl NormPtr {
                #[inline(always)]
                fn get(self) -> *mut [f32; 3] {
                    self.0
                }
            }
            unsafe impl Send for NormPtr {}
            unsafe impl Sync for NormPtr {}
            let ptr = NormPtr(out_normals);
            unbound_jobs::parallel_for(num_chunks, |c| {
                let start = c * CHUNK_VERTS;
                let len = (vcount - start).min(CHUNK_VERTS);
                let chunk = unsafe { std::slice::from_raw_parts_mut(ptr.get().add(start), len) };
                normalize_normals_slice(chunk);
            });
        }
    }

    true
}

/// Unity's `Mathf.Epsilon * 8` (`float.Epsilon * 8`, i.e., `f32::from_bits(8)`) used in
/// `Mathf.Approximately(r, 0f)` during `Mesh.RecalculateTangents`.
const MATHF_APPROX_ZERO_EPSILON: f32 = f32::from_bits(1) * 8.0;

/// Cap retained per-thread tangent accumulator scratch (131,072 verts * 24 bytes = 3 MiB) so
/// one-off huge meshes do not pin memory permanently while typical dynamic meshes stay zero-alloc.
const MAX_RETAINED_TANGENT_SCRATCH_VERTS: usize = 131_072;

thread_local! {
    static TANGENT_ACCUM: std::cell::RefCell<Vec<[f32; 6]>> = const { std::cell::RefCell::new(Vec::new()) };
}

#[inline(always)]
fn approx_zero(r: f32) -> bool {
    let ar = r.abs();
    ar < (1e-6_f32 * ar).max(MATHF_APPROX_ZERO_EPSILON)
}

#[inline(always)]
fn buffers_overlap(a: usize, a_bytes: usize, b: usize, b_bytes: usize) -> bool {
    let Some(a_end) = a.checked_add(a_bytes) else {
        return true;
    };
    let Some(b_end) = b.checked_add(b_bytes) else {
        return true;
    };
    a < b_end && b < a_end
}

#[inline]
fn finalize_tangents_slice(
    accum: &[[f32; 6]],
    normals: &[[f32; 3]],
    out_tangents: &mut [[f32; 4]],
) {
    debug_assert_eq!(accum.len(), normals.len());
    debug_assert_eq!(accum.len(), out_tangents.len());
    for i in 0..accum.len() {
        // SAFETY: lengths checked equal above.
        let acc = unsafe { *accum.get_unchecked(i) };
        let n = unsafe { *normals.get_unchecked(i) };
        let nx = n[0];
        let ny = n[1];
        let nz = n[2];
        let t1x = acc[0];
        let t1y = acc[1];
        let t1z = acc[2];
        let t2x = acc[3];
        let t2y = acc[4];
        let t2z = acc[5];

        let dot_nt1 = nx * t1x + ny * t1y + nz * t1z;
        let ox = t1x - nx * dot_nt1;
        let oy = t1y - ny * dot_nt1;
        let oz = t1z - nz * dot_nt1;
        let mag = (ox * ox + oy * oy + oz * oz).sqrt();
        let (tx, ty, tz, w) = if mag > VECTOR3_NORMALIZE_EPSILON {
            let tx = ox / mag;
            let ty = oy / mag;
            let tz = oz / mag;
            let cx = ny * t1z - nz * t1y;
            let cy = nz * t1x - nx * t1z;
            let cz = nx * t1y - ny * t1x;
            let w = if cx * t2x + cy * t2y + cz * t2z < 0.0 {
                -1.0
            } else {
                1.0
            };
            (tx, ty, tz, w)
        } else {
            // No direction from the UVs (degenerate or zero) or one along the normal:
            // the axis of the normal's smallest component made perpendicular to it,
            // with handedness from cross(normal, tangent) (measured on Unity 6000.0).
            let ax = nx.abs();
            let ay = ny.abs();
            let az = nz.abs();
            let (axis_x, axis_y, axis_z) = if ax <= ay && ax <= az {
                (1.0_f32, 0.0_f32, 0.0_f32)
            } else if ay <= az {
                (0.0_f32, 1.0_f32, 0.0_f32)
            } else {
                (0.0_f32, 0.0_f32, 1.0_f32)
            };
            let dot_na = nx * axis_x + ny * axis_y + nz * axis_z;
            let px = axis_x - nx * dot_na;
            let py = axis_y - ny * dot_na;
            let pz = axis_z - nz * dot_na;
            let pmag = (px * px + py * py + pz * pz).sqrt();
            let (tx, ty, tz) = if pmag > VECTOR3_NORMALIZE_EPSILON {
                (px / pmag, py / pmag, pz / pmag)
            } else {
                (axis_x, axis_y, axis_z)
            };
            let cx = ny * tz - nz * ty;
            let cy = nz * tx - nx * tz;
            let cz = nx * ty - ny * tx;
            let w = if cx + cy + cz > 0.0 { 1.0 } else { -1.0 };
            (tx, ty, tz, w)
        };
        unsafe {
            *out_tangents.get_unchecked_mut(i) = [tx, ty, tz, w];
        }
    }
}

/// Accumulates Lengyel tangent and bitangent sums for one triangle submesh into a reusable
/// thread-local scratch buffer and optionally clears (`RECALC_NORMALS_FLAG_CLEAR`) and/or
/// orthonormalizes into `out_tangents` (`RECALC_NORMALS_FLAG_NORMALIZE`).
///
/// Out-of-range triangle indices (after adding `base_vertex`) are safely skipped instead of
/// indexing out of bounds. Degenerate zero-UV-area triangles contribute `(0, 0, 0)` and vertices
/// with zero/collinear/NaN tangent fall back to the smallest-normal-component perpendicular axis,
/// matching Unity's `Mesh.RecalculateTangents`.
///
/// # Safety
/// When `vertex_count > 0`:
/// - If `index_count >= 3`, `positions` (`vertex_count` `[f32; 3]`), `uvs` (`vertex_count`
///   `[f32; 4]`), and `indices` (`index_count` `i32`) must be valid readable slices.
/// - If `RECALC_NORMALS_FLAG_NORMALIZE` is set, `normals` (`vertex_count` `[f32; 3]`) must be
///   readable and `out_tangents` (`vertex_count` `[f32; 4]`) must be writable and non-aliasing
///   with all input buffers.
#[allow(clippy::too_many_arguments)]
pub unsafe fn recalculate_tangents_submesh(
    vertex_count: u32,
    positions: *const [f32; 3],
    normals: *const [f32; 3],
    uvs: *const [f32; 4],
    indices: *const i32,
    index_count: u32,
    base_vertex: i32,
    out_tangents: *mut [f32; 4],
    flags: u32,
) -> bool {
    let vcount = vertex_count as usize;
    if vcount == 0 {
        return true;
    }
    let icount = index_count as usize;
    let clear = (flags & RECALC_NORMALS_FLAG_CLEAR) != 0;
    let finalize = (flags & RECALC_NORMALS_FLAG_NORMALIZE) != 0;

    if icount >= 3 && (positions.is_null() || uvs.is_null() || indices.is_null()) {
        return false;
    }
    if finalize {
        if normals.is_null() || out_tangents.is_null() {
            return false;
        }
        let Some(vec3_bytes) = vcount.checked_mul(std::mem::size_of::<[f32; 3]>()) else {
            return false;
        };
        let Some(vec4_bytes) = vcount.checked_mul(std::mem::size_of::<[f32; 4]>()) else {
            return false;
        };
        let out_addr = out_tangents as usize;
        if buffers_overlap(normals as usize, vec3_bytes, out_addr, vec4_bytes) {
            return false;
        }
        if icount >= 3
            && (buffers_overlap(positions as usize, vec3_bytes, out_addr, vec4_bytes)
                || buffers_overlap(uvs as usize, vec4_bytes, out_addr, vec4_bytes))
        {
            return false;
        }
    }

    TANGENT_ACCUM.with(|cell| {
        let mut accum = cell.borrow_mut();
        if clear {
            accum.clear();
            accum.resize(vcount, [0.0; 6]);
        } else if accum.len() != vcount {
            return false;
        }

        if icount >= 3 {
            let verts = unsafe { std::slice::from_raw_parts(positions, vcount) };
            let uv_slice = unsafe { std::slice::from_raw_parts(uvs, vcount) };
            let idxs = unsafe { std::slice::from_raw_parts(indices, icount) };
            let base = base_vertex as i64;
            let limit = vcount as u64;
            let tri_end = (icount / 3) * 3;
            let mut i = 0usize;
            while i < tri_end {
                let a_i = idxs[i] as i64 + base;
                let b_i = idxs[i + 1] as i64 + base;
                let c_i = idxs[i + 2] as i64 + base;
                i += 3;
                let a = a_i as u64;
                let b = b_i as u64;
                let c = c_i as u64;
                if a >= limit || b >= limit || c >= limit {
                    continue;
                }
                let a = a as usize;
                let b = b as usize;
                let c = c as usize;
                // SAFETY: bounds checked above against `limit == vcount`.
                let va = unsafe { *verts.get_unchecked(a) };
                let vb = unsafe { *verts.get_unchecked(b) };
                let vc = unsafe { *verts.get_unchecked(c) };
                let uva = unsafe { *uv_slice.get_unchecked(a) };
                let uvb = unsafe { *uv_slice.get_unchecked(b) };
                let uvc = unsafe { *uv_slice.get_unchecked(c) };

                let e1x = vb[0] - va[0];
                let e1y = vb[1] - va[1];
                let e1z = vb[2] - va[2];
                let e2x = vc[0] - va[0];
                let e2y = vc[1] - va[1];
                let e2z = vc[2] - va[2];

                let s1 = uvb[0] - uva[0];
                let s2 = uvc[0] - uva[0];
                let t1 = uvb[1] - uva[1];
                let t2 = uvc[1] - uva[1];

                let det = s1 * t2 - s2 * t1;
                let r = if approx_zero(det) { 0.0 } else { 1.0 / det };

                let sx = (e1x * t2 - e2x * t1) * r;
                let sy = (e1y * t2 - e2y * t1) * r;
                let sz = (e1z * t2 - e2z * t1) * r;
                let tx = (e2x * s1 - e1x * s2) * r;
                let ty = (e2y * s1 - e1y * s2) * r;
                let tz = (e2z * s1 - e1z * s2) * r;

                unsafe {
                    let aa = accum.get_unchecked_mut(a);
                    aa[0] += sx;
                    aa[1] += sy;
                    aa[2] += sz;
                    aa[3] += tx;
                    aa[4] += ty;
                    aa[5] += tz;
                    let ab = accum.get_unchecked_mut(b);
                    ab[0] += sx;
                    ab[1] += sy;
                    ab[2] += sz;
                    ab[3] += tx;
                    ab[4] += ty;
                    ab[5] += tz;
                    let ac = accum.get_unchecked_mut(c);
                    ac[0] += sx;
                    ac[1] += sy;
                    ac[2] += sz;
                    ac[3] += tx;
                    ac[4] += ty;
                    ac[5] += tz;
                }
            }
        }

        if finalize {
            let norm_slice = unsafe { std::slice::from_raw_parts(normals, vcount) };
            let tan_slice = unsafe { std::slice::from_raw_parts_mut(out_tangents, vcount) };
            let force_single = (flags & RECALC_NORMALS_FLAG_FORCE_SINGLE_THREAD) != 0;
            let num_chunks = vcount.div_ceil(CHUNK_VERTS);
            if force_single || vcount < PARALLEL_VERTEX_THRESHOLD || num_chunks <= 1 {
                finalize_tangents_slice(&accum, norm_slice, tan_slice);
            } else {
                #[derive(Clone, Copy)]
                struct AccumPtr(*const [f32; 6]);
                #[derive(Clone, Copy)]
                struct NormConstPtr(*const [f32; 3]);
                #[derive(Clone, Copy)]
                struct TanOutPtr(*mut [f32; 4]);
                unsafe impl Send for AccumPtr {}
                unsafe impl Sync for AccumPtr {}
                unsafe impl Send for NormConstPtr {}
                unsafe impl Sync for NormConstPtr {}
                unsafe impl Send for TanOutPtr {}
                unsafe impl Sync for TanOutPtr {}

                let ap = AccumPtr(accum.as_ptr());
                let np = NormConstPtr(normals);
                let tp = TanOutPtr(out_tangents);
                unbound_jobs::parallel_for(num_chunks, |c| {
                    let (AccumPtr(a_ptr), NormConstPtr(n_ptr), TanOutPtr(t_ptr)) = (ap, np, tp);
                    let start = c * CHUNK_VERTS;
                    let len = (vcount - start).min(CHUNK_VERTS);
                    let a_chunk = unsafe { std::slice::from_raw_parts(a_ptr.add(start), len) };
                    let n_chunk = unsafe { std::slice::from_raw_parts(n_ptr.add(start), len) };
                    let t_chunk = unsafe { std::slice::from_raw_parts_mut(t_ptr.add(start), len) };
                    finalize_tangents_slice(a_chunk, n_chunk, t_chunk);
                });
            }
            if accum.capacity() > MAX_RETAINED_TANGENT_SCRATCH_VERTS {
                accum.clear();
                accum.shrink_to(MAX_RETAINED_TANGENT_SCRATCH_VERTS);
            }
        }

        true
    })
}
