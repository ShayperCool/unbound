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
    PARALLEL_VERTEX_THRESHOLD, SKIN_FLAG_COMPUTE_BOUNDS, SKIN_FLAG_FORCE_SINGLE_THREAD,
    SKIN_FLAG_IS_SKINNED, SKIN_FLAG_SAME_NORMAL_MAT, SKIN_FLAG_VARIABLE_WEIGHTS,
};

// ---------------------------------------------------------------------------
// Dispatch Helpers
// ---------------------------------------------------------------------------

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
                    let start = c * CHUNK_VERTS;
                    let end = (start + CHUNK_VERTS).min(count);
                    let b = unsafe { execute_chunk(job, start, end, use_avx2) };
                    unsafe { *ptr.get().add(c) = b };
                });
                let mut acc = stack_bounds[0];
                for b in &stack_bounds[1..num_chunks] {
                    acc = merge_bounds(acc, *b);
                }
                acc
            } else {
                let mut chunk_bounds = vec![NativeSkinBounds::default(); num_chunks];
                let ptr = BoundsPtr(chunk_bounds.as_mut_ptr());
                unbound_jobs::parallel_for(num_chunks, |c| {
                    let start = c * CHUNK_VERTS;
                    let end = (start + CHUNK_VERTS).min(count);
                    let b = unsafe { execute_chunk(job, start, end, use_avx2) };
                    unsafe { *ptr.get().add(c) = b };
                });
                let mut acc = chunk_bounds[0];
                for b in &chunk_bounds[1..] {
                    acc = merge_bounds(acc, *b);
                }
                acc
            }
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
                let start = c * CHUNK_VERTS;
                let end = (start + CHUNK_VERTS).min(count);
                let b = run_range(start, end);
                unsafe { *ptr.get().add(c) = b };
            });
            let mut acc = stack_bounds[0];
            for b in &stack_bounds[1..num_chunks] {
                acc = merge_bounds(acc, *b);
            }
            acc
        } else {
            let mut chunk_bounds = vec![NativeSkinBounds::default(); num_chunks];
            let ptr = BoundsPtr(chunk_bounds.as_mut_ptr());
            unbound_jobs::parallel_for(num_chunks, |c| {
                let start = c * CHUNK_VERTS;
                let end = (start + CHUNK_VERTS).min(count);
                let b = run_range(start, end);
                unsafe { *ptr.get().add(c) = b };
            });
            let mut acc = chunk_bounds[0];
            for b in &chunk_bounds[1..] {
                acc = merge_bounds(acc, *b);
            }
            acc
        }
    };

    if !out_bounds.is_null() {
        unsafe { *out_bounds = bounds };
    }
}
