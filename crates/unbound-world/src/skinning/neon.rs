// ---------------------------------------------------------------------------
// AArch64 NEON 128-bit FMA Matrix-Blending & Transform Kernels
// ---------------------------------------------------------------------------

use super::types::{NativeSkinBounds, NativeSkinJob};

use std::arch::aarch64::*;

#[inline(always)]
unsafe fn store_vec3(dst: *mut [f32; 3], v: float32x4_t) {
    let ptr = dst as *mut f32;
    // Write exact 12 bytes (lanes 0..2 + lane 2) so the final vertex never overwrites past dst.
    unsafe {
        vst1_f32(ptr, vget_low_f32(v));
        *ptr.add(2) = vgetq_lane_f32::<2>(v);
    }
}

#[inline(always)]
unsafe fn store_tan(dst: *mut [f32; 4], v: float32x4_t, w: f32) {
    unsafe {
        let out = vsetq_lane_f32::<3>(w, v);
        vst1q_f32(dst as *mut f32, out);
    }
}

#[inline(always)]
unsafe fn extract_bounds(min_v: float32x4_t, max_v: float32x4_t) -> NativeSkinBounds {
    let mut lo = [0.0f32; 4];
    let mut hi = [0.0f32; 4];
    unsafe {
        vst1q_f32(lo.as_mut_ptr(), min_v);
        vst1q_f32(hi.as_mut_ptr(), max_v);
    }
    NativeSkinBounds {
        min: [lo[0], lo[1], lo[2]],
        max: [hi[0], hi[1], hi[2]],
    }
}

#[inline(always)]
fn expand_bounds_next(p: float32x4_t, min_v: &mut float32x4_t, max_v: &mut float32x4_t) {
    // Exact `(a < b) ? a : b` and `(a > b) ? a : b` matching C# Mathf / SSE MINPS/MAXPS
    // NaN order (`vminq_f32` and `vminnmq_f32` differ on asymmetric NaN operands).
    unsafe {
        *min_v = vbslq_f32(vcltq_f32(*min_v, p), *min_v, p);
        *max_v = vbslq_f32(vcgtq_f32(*max_v, p), *max_v, p);
    }
}

#[inline(always)]
#[allow(clippy::too_many_arguments)]
unsafe fn accum_bone<const HAS_N: bool, const SAME_NM: bool>(
    mats: *const [f32; 16],
    nmats: *const [f32; 16],
    idx: usize,
    weight: f32,
    c0: &mut float32x4_t,
    c1: &mut float32x4_t,
    c2: &mut float32x4_t,
    c3: &mut float32x4_t,
    nc0: &mut float32x4_t,
    nc1: &mut float32x4_t,
    nc2: &mut float32x4_t,
) {
    let mp = unsafe { mats.add(idx) as *const f32 };
    unsafe {
        *c0 = vfmaq_n_f32(*c0, vld1q_f32(mp), weight);
        *c1 = vfmaq_n_f32(*c1, vld1q_f32(mp.add(4)), weight);
        *c2 = vfmaq_n_f32(*c2, vld1q_f32(mp.add(8)), weight);
        *c3 = vfmaq_n_f32(*c3, vld1q_f32(mp.add(12)), weight);
        if HAS_N && !SAME_NM {
            let np = nmats.add(idx) as *const f32;
            *nc0 = vfmaq_n_f32(*nc0, vld1q_f32(np), weight);
            *nc1 = vfmaq_n_f32(*nc1, vld1q_f32(np.add(4)), weight);
            *nc2 = vfmaq_n_f32(*nc2, vld1q_f32(np.add(8)), weight);
        }
    }
}

#[inline(always)]
#[allow(clippy::too_many_arguments)]
unsafe fn transform_cols<const HAS_N: bool, const HAS_T: bool, const SAME_NM: bool>(
    c0: float32x4_t,
    c1: float32x4_t,
    c2: float32x4_t,
    c3: float32x4_t,
    nc0: float32x4_t,
    nc1: float32x4_t,
    nc2: float32x4_t,
    v: [f32; 3],
    in_norm: *const [f32; 3],
    dst_norm: *mut [f32; 3],
    in_tan: *const [f32; 4],
    dst_tan: *mut [f32; 4],
    i: usize,
    div_total: Option<float32x4_t>,
) -> float32x4_t {
    let mut p = unsafe {
        let p = vfmaq_n_f32(c3, c0, v[0]);
        let p = vfmaq_n_f32(p, c1, v[1]);
        vfmaq_n_f32(p, c2, v[2])
    };
    if let Some(vt) = div_total {
        p = unsafe { vdivq_f32(p, vt) };
    }
    if HAS_N {
        let sn = unsafe { *in_norm.add(i) };
        let mut n = unsafe {
            if SAME_NM {
                let n = vmulq_n_f32(c0, sn[0]);
                let n = vfmaq_n_f32(n, c1, sn[1]);
                vfmaq_n_f32(n, c2, sn[2])
            } else {
                let n = vmulq_n_f32(nc0, sn[0]);
                let n = vfmaq_n_f32(n, nc1, sn[1]);
                vfmaq_n_f32(n, nc2, sn[2])
            }
        };
        if let Some(vt) = div_total {
            n = unsafe { vdivq_f32(n, vt) };
        }
        unsafe { store_vec3(dst_norm.add(i), n) };
    }
    if HAS_T {
        let st = unsafe { *in_tan.add(i) };
        let mut t = unsafe {
            let t = vmulq_n_f32(c0, st[0]);
            let t = vfmaq_n_f32(t, c1, st[1]);
            vfmaq_n_f32(t, c2, st[2])
        };
        if let Some(vt) = div_total {
            t = unsafe { vdivq_f32(t, vt) };
        }
        unsafe { store_tan(dst_tan.add(i), t, st[3]) };
    }
    p
}

#[inline(always)]
#[allow(clippy::too_many_arguments)]
unsafe fn transform_single_mat<const HAS_N: bool, const HAS_T: bool, const SAME_NM: bool>(
    m: *const [f32; 16],
    nm: *const [f32; 16],
    v: [f32; 3],
    in_norm: *const [f32; 3],
    dst_norm: *mut [f32; 3],
    in_tan: *const [f32; 4],
    dst_tan: *mut [f32; 4],
    i: usize,
) -> float32x4_t {
    let mp = m as *const f32;
    let (c0, c1, c2, c3) = unsafe {
        (
            vld1q_f32(mp),
            vld1q_f32(mp.add(4)),
            vld1q_f32(mp.add(8)),
            vld1q_f32(mp.add(12)),
        )
    };
    let (nc0, nc1, nc2) = if HAS_N && !SAME_NM {
        let np = nm as *const f32;
        unsafe { (vld1q_f32(np), vld1q_f32(np.add(4)), vld1q_f32(np.add(8))) }
    } else {
        (c0, c1, c2)
    };
    unsafe {
        transform_cols::<HAS_N, HAS_T, SAME_NM>(
            c0, c1, c2, c3, nc0, nc1, nc2, v, in_norm, dst_norm, in_tan, dst_tan, i, None,
        )
    }
}

pub unsafe fn skin_fixed1<const HAS_N: bool, const HAS_T: bool, const SAME_NM: bool>(
    job: &NativeSkinJob,
    in_pos: *const [f32; 3],
    in_norm: *const [f32; 3],
    in_tan: *const [f32; 4],
    start: usize,
    end: usize,
) -> NativeSkinBounds {
    let bone_count = job.bone_count;
    let weights = job.fixed_weights;
    let mats = job.matrices;
    let nmats = if SAME_NM {
        job.matrices
    } else {
        job.normal_matrices
    };
    let fb = &job.fallback as *const [f32; 16];
    let nfb = if SAME_NM {
        fb
    } else {
        &job.normal_fallback as *const [f32; 16]
    };
    let dst_pos = job.dst_positions;
    let dst_norm = job.dst_normals;
    let dst_tan = job.dst_tangents;

    if start >= end {
        return NativeSkinBounds::default();
    }
    let mut min_v = unsafe { vdupq_n_f32(f32::INFINITY) };
    let mut max_v = unsafe { vdupq_n_f32(f32::NEG_INFINITY) };
    for i in start..end {
        let v = unsafe { *in_pos.add(i) };
        let w = unsafe { *weights.add(i) };
        let i0 = w.bone_index0 as u32;
        let p = if w.weight0 > 0.0 && i0 < bone_count {
            unsafe {
                transform_single_mat::<HAS_N, HAS_T, SAME_NM>(
                    mats.add(i0 as usize),
                    nmats.add(i0 as usize),
                    v,
                    in_norm,
                    dst_norm,
                    in_tan,
                    dst_tan,
                    i,
                )
            }
        } else {
            unsafe {
                transform_single_mat::<HAS_N, HAS_T, SAME_NM>(
                    fb, nfb, v, in_norm, dst_norm, in_tan, dst_tan, i,
                )
            }
        };
        unsafe { store_vec3(dst_pos.add(i), p) };
        expand_bounds_next(p, &mut min_v, &mut max_v);
    }
    unsafe { extract_bounds(min_v, max_v) }
}

pub unsafe fn skin_fixed2<const HAS_N: bool, const HAS_T: bool, const SAME_NM: bool>(
    job: &NativeSkinJob,
    in_pos: *const [f32; 3],
    in_norm: *const [f32; 3],
    in_tan: *const [f32; 4],
    start: usize,
    end: usize,
) -> NativeSkinBounds {
    let bone_count = job.bone_count;
    let weights = job.fixed_weights;
    let mats = job.matrices;
    let nmats = if SAME_NM {
        job.matrices
    } else {
        job.normal_matrices
    };
    let fb = &job.fallback as *const [f32; 16];
    let nfb = if SAME_NM {
        fb
    } else {
        &job.normal_fallback as *const [f32; 16]
    };
    let dst_pos = job.dst_positions;
    let dst_norm = job.dst_normals;
    let dst_tan = job.dst_tangents;

    if start >= end {
        return NativeSkinBounds::default();
    }
    let zero = unsafe { vdupq_n_f32(0.0) };
    let mut min_v = unsafe { vdupq_n_f32(f32::INFINITY) };
    let mut max_v = unsafe { vdupq_n_f32(f32::NEG_INFINITY) };
    for i in start..end {
        let v = unsafe { *in_pos.add(i) };
        let w = unsafe { *weights.add(i) };
        let w0 = w.weight0;
        let w1 = w.weight1;
        let i0 = w.bone_index0 as u32;
        let i1 = w.bone_index1 as u32;
        let p = if w0 == 1.0 && i0 < bone_count && w1 <= 0.0 {
            unsafe {
                transform_single_mat::<HAS_N, HAS_T, SAME_NM>(
                    mats.add(i0 as usize),
                    nmats.add(i0 as usize),
                    v,
                    in_norm,
                    dst_norm,
                    in_tan,
                    dst_tan,
                    i,
                )
            }
        } else {
            let mut c0 = zero;
            let mut c1 = zero;
            let mut c2 = zero;
            let mut c3 = zero;
            let mut nc0 = zero;
            let mut nc1 = zero;
            let mut nc2 = zero;
            let mut total = 0.0f32;

            if w0 > 0.0 && i0 < bone_count {
                let mp = unsafe { mats.add(i0 as usize) as *const f32 };
                unsafe {
                    c0 = vmulq_n_f32(vld1q_f32(mp), w0);
                    c1 = vmulq_n_f32(vld1q_f32(mp.add(4)), w0);
                    c2 = vmulq_n_f32(vld1q_f32(mp.add(8)), w0);
                    c3 = vmulq_n_f32(vld1q_f32(mp.add(12)), w0);
                    if HAS_N && !SAME_NM {
                        let np = nmats.add(i0 as usize) as *const f32;
                        nc0 = vmulq_n_f32(vld1q_f32(np), w0);
                        nc1 = vmulq_n_f32(vld1q_f32(np.add(4)), w0);
                        nc2 = vmulq_n_f32(vld1q_f32(np.add(8)), w0);
                    }
                }
                total += w0;
            }
            if w1 > 0.0 && i1 < bone_count {
                unsafe {
                    accum_bone::<HAS_N, SAME_NM>(
                        mats,
                        nmats,
                        i1 as usize,
                        w1,
                        &mut c0,
                        &mut c1,
                        &mut c2,
                        &mut c3,
                        &mut nc0,
                        &mut nc1,
                        &mut nc2,
                    );
                }
                total += w1;
            }

            if total <= 0.0 {
                unsafe {
                    transform_single_mat::<HAS_N, HAS_T, SAME_NM>(
                        fb, nfb, v, in_norm, dst_norm, in_tan, dst_tan, i,
                    )
                }
            } else {
                let div_total = if total < 0.999 {
                    Some(unsafe { vdupq_n_f32(total) })
                } else {
                    None
                };
                unsafe {
                    transform_cols::<HAS_N, HAS_T, SAME_NM>(
                        c0, c1, c2, c3, nc0, nc1, nc2, v, in_norm, dst_norm, in_tan, dst_tan, i,
                        div_total,
                    )
                }
            }
        };
        unsafe { store_vec3(dst_pos.add(i), p) };
        expand_bounds_next(p, &mut min_v, &mut max_v);
    }
    unsafe { extract_bounds(min_v, max_v) }
}

pub unsafe fn skin_fixed4<const HAS_N: bool, const HAS_T: bool, const SAME_NM: bool>(
    job: &NativeSkinJob,
    in_pos: *const [f32; 3],
    in_norm: *const [f32; 3],
    in_tan: *const [f32; 4],
    start: usize,
    end: usize,
) -> NativeSkinBounds {
    let bone_count = job.bone_count;
    let weights = job.fixed_weights;
    let mats = job.matrices;
    let nmats = if SAME_NM {
        job.matrices
    } else {
        job.normal_matrices
    };
    let fb = &job.fallback as *const [f32; 16];
    let nfb = if SAME_NM {
        fb
    } else {
        &job.normal_fallback as *const [f32; 16]
    };
    let dst_pos = job.dst_positions;
    let dst_norm = job.dst_normals;
    let dst_tan = job.dst_tangents;

    if start >= end {
        return NativeSkinBounds::default();
    }
    let zero = unsafe { vdupq_n_f32(0.0) };
    let mut min_v = unsafe { vdupq_n_f32(f32::INFINITY) };
    let mut max_v = unsafe { vdupq_n_f32(f32::NEG_INFINITY) };
    for i in start..end {
        let v = unsafe { *in_pos.add(i) };
        let w = unsafe { *weights.add(i) };
        let w0 = w.weight0;
        let w1 = w.weight1;
        let w2 = w.weight2;
        let w3 = w.weight3;
        let i0 = w.bone_index0 as u32;
        let p = if w0 == 1.0 && i0 < bone_count && w1 <= 0.0 && w2 <= 0.0 && w3 <= 0.0 {
            unsafe {
                transform_single_mat::<HAS_N, HAS_T, SAME_NM>(
                    mats.add(i0 as usize),
                    nmats.add(i0 as usize),
                    v,
                    in_norm,
                    dst_norm,
                    in_tan,
                    dst_tan,
                    i,
                )
            }
        } else {
            let mut c0 = zero;
            let mut c1 = zero;
            let mut c2 = zero;
            let mut c3 = zero;
            let mut nc0 = zero;
            let mut nc1 = zero;
            let mut nc2 = zero;
            let mut total = 0.0f32;

            if w0 > 0.0 && i0 < bone_count {
                let mp = unsafe { mats.add(i0 as usize) as *const f32 };
                unsafe {
                    c0 = vmulq_n_f32(vld1q_f32(mp), w0);
                    c1 = vmulq_n_f32(vld1q_f32(mp.add(4)), w0);
                    c2 = vmulq_n_f32(vld1q_f32(mp.add(8)), w0);
                    c3 = vmulq_n_f32(vld1q_f32(mp.add(12)), w0);
                    if HAS_N && !SAME_NM {
                        let np = nmats.add(i0 as usize) as *const f32;
                        nc0 = vmulq_n_f32(vld1q_f32(np), w0);
                        nc1 = vmulq_n_f32(vld1q_f32(np.add(4)), w0);
                        nc2 = vmulq_n_f32(vld1q_f32(np.add(8)), w0);
                    }
                }
                total += w0;
            }
            if w1 > 0.0 {
                let i1 = w.bone_index1 as u32;
                if i1 < bone_count {
                    unsafe {
                        accum_bone::<HAS_N, SAME_NM>(
                            mats,
                            nmats,
                            i1 as usize,
                            w1,
                            &mut c0,
                            &mut c1,
                            &mut c2,
                            &mut c3,
                            &mut nc0,
                            &mut nc1,
                            &mut nc2,
                        );
                    }
                    total += w1;
                }
            }
            if w2 > 0.0 {
                let i2 = w.bone_index2 as u32;
                if i2 < bone_count {
                    unsafe {
                        accum_bone::<HAS_N, SAME_NM>(
                            mats,
                            nmats,
                            i2 as usize,
                            w2,
                            &mut c0,
                            &mut c1,
                            &mut c2,
                            &mut c3,
                            &mut nc0,
                            &mut nc1,
                            &mut nc2,
                        );
                    }
                    total += w2;
                }
            }
            if w3 > 0.0 {
                let i3 = w.bone_index3 as u32;
                if i3 < bone_count {
                    unsafe {
                        accum_bone::<HAS_N, SAME_NM>(
                            mats,
                            nmats,
                            i3 as usize,
                            w3,
                            &mut c0,
                            &mut c1,
                            &mut c2,
                            &mut c3,
                            &mut nc0,
                            &mut nc1,
                            &mut nc2,
                        );
                    }
                    total += w3;
                }
            }

            if total <= 0.0 {
                unsafe {
                    transform_single_mat::<HAS_N, HAS_T, SAME_NM>(
                        fb, nfb, v, in_norm, dst_norm, in_tan, dst_tan, i,
                    )
                }
            } else {
                let div_total = if total < 0.999 {
                    Some(unsafe { vdupq_n_f32(total) })
                } else {
                    None
                };
                unsafe {
                    transform_cols::<HAS_N, HAS_T, SAME_NM>(
                        c0, c1, c2, c3, nc0, nc1, nc2, v, in_norm, dst_norm, in_tan, dst_tan, i,
                        div_total,
                    )
                }
            }
        };
        unsafe { store_vec3(dst_pos.add(i), p) };
        expand_bounds_next(p, &mut min_v, &mut max_v);
    }
    unsafe { extract_bounds(min_v, max_v) }
}

pub unsafe fn skin_variable<const HAS_N: bool, const HAS_T: bool, const SAME_NM: bool>(
    job: &NativeSkinJob,
    in_pos: *const [f32; 3],
    in_norm: *const [f32; 3],
    in_tan: *const [f32; 4],
    start: usize,
    end: usize,
) -> NativeSkinBounds {
    let bone_count = job.bone_count;
    let max_bones = job.max_bones as usize;
    let counts = job.var_counts;
    let counts_len = job.var_counts_len as usize;
    let offsets = job.var_offsets;
    let influences = job.var_influences;
    let influences_len = if influences.is_null() {
        0
    } else {
        job.var_influences_len as usize
    };
    let mats = job.matrices;
    let nmats = if SAME_NM {
        job.matrices
    } else {
        job.normal_matrices
    };
    let fb = &job.fallback as *const [f32; 16];
    let nfb = if SAME_NM {
        fb
    } else {
        &job.normal_fallback as *const [f32; 16]
    };
    let dst_pos = job.dst_positions;
    let dst_norm = job.dst_normals;
    let dst_tan = job.dst_tangents;

    if start >= end {
        return NativeSkinBounds::default();
    }
    let zero = unsafe { vdupq_n_f32(0.0) };
    let mut min_v = unsafe { vdupq_n_f32(f32::INFINITY) };
    let mut max_v = unsafe { vdupq_n_f32(f32::NEG_INFINITY) };
    for i in start..end {
        let v = unsafe { *in_pos.add(i) };
        let inf_count = if i < counts_len && !counts.is_null() {
            unsafe { *counts.add(i) as usize }
        } else {
            0
        };
        let mut limit = max_bones.min(inf_count);
        let row_offset = if limit > 0 && !offsets.is_null() {
            let off = unsafe { *offsets.add(i) };
            if off >= 0 && (off as usize) < influences_len {
                let uoff = off as usize;
                limit = limit.min(influences_len - uoff);
                uoff
            } else {
                limit = 0;
                0
            }
        } else {
            limit = 0;
            0
        };

        let mut c0 = zero;
        let mut c1 = zero;
        let mut c2 = zero;
        let mut c3 = zero;
        let mut nc0 = zero;
        let mut nc1 = zero;
        let mut nc2 = zero;
        let mut total = 0.0f32;

        for k in 0..limit {
            let bw = unsafe { *influences.add(row_offset + k) };
            let mut weight = bw.weight;
            let idx = bw.bone_index as u32;
            if weight <= 0.0 || idx >= bone_count {
                continue;
            }
            if max_bones == 1 {
                weight = 1.0;
            }
            unsafe {
                accum_bone::<HAS_N, SAME_NM>(
                    mats,
                    nmats,
                    idx as usize,
                    weight,
                    &mut c0,
                    &mut c1,
                    &mut c2,
                    &mut c3,
                    &mut nc0,
                    &mut nc1,
                    &mut nc2,
                );
            }
            total += weight;
        }

        let p = if total <= 0.0 {
            unsafe {
                transform_single_mat::<HAS_N, HAS_T, SAME_NM>(
                    fb, nfb, v, in_norm, dst_norm, in_tan, dst_tan, i,
                )
            }
        } else {
            let div_total = if total < 0.999 {
                Some(unsafe { vdupq_n_f32(total) })
            } else {
                None
            };
            unsafe {
                transform_cols::<HAS_N, HAS_T, SAME_NM>(
                    c0, c1, c2, c3, nc0, nc1, nc2, v, in_norm, dst_norm, in_tan, dst_tan, i,
                    div_total,
                )
            }
        };
        unsafe { store_vec3(dst_pos.add(i), p) };
        expand_bounds_next(p, &mut min_v, &mut max_v);
    }
    unsafe { extract_bounds(min_v, max_v) }
}

#[allow(clippy::too_many_arguments)]
pub unsafe fn transform_range<const HAS_N: bool, const HAS_T: bool>(
    matrix: *const [f32; 16],
    src_pos: *const [f32; 3],
    dst_pos: *mut [f32; 3],
    src_norm: *const [f32; 3],
    dst_norm: *mut [f32; 3],
    src_tan: *const [f32; 4],
    dst_tan: *mut [f32; 4],
    start: usize,
    end: usize,
) -> NativeSkinBounds {
    let mp = matrix as *const f32;
    let (c0, c1, c2, c3) = unsafe {
        (
            vld1q_f32(mp),
            vld1q_f32(mp.add(4)),
            vld1q_f32(mp.add(8)),
            vld1q_f32(mp.add(12)),
        )
    };

    if start >= end {
        return NativeSkinBounds::default();
    }
    let mut min_v = unsafe { vdupq_n_f32(f32::INFINITY) };
    let mut max_v = unsafe { vdupq_n_f32(f32::NEG_INFINITY) };
    for i in start..end {
        let v = unsafe { *src_pos.add(i) };
        let p = unsafe {
            transform_cols::<HAS_N, HAS_T, true>(
                c0, c1, c2, c3, c0, c1, c2, v, src_norm, dst_norm, src_tan, dst_tan, i, None,
            )
        };
        unsafe { store_vec3(dst_pos.add(i), p) };
        expand_bounds_next(p, &mut min_v, &mut max_v);
    }
    unsafe { extract_bounds(min_v, max_v) }
}
