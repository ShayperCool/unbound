use super::types::{NativeSkinBounds, NativeSkinJob};

// ---------------------------------------------------------------------------
// Portable / NEON Column-Vector Skinning Kernels
// ---------------------------------------------------------------------------

#[cfg_attr(target_arch = "aarch64", allow(dead_code))]
#[inline(always)]
fn col_add_scaled(acc: [f32; 4], col: &[f32; 4], w: f32) -> [f32; 4] {
    [
        acc[0] + col[0] * w,
        acc[1] + col[1] * w,
        acc[2] + col[2] * w,
        acc[3] + col[3] * w,
    ]
}

#[cfg_attr(target_arch = "aarch64", allow(dead_code))]
#[inline(always)]
fn col_scale(col: &[f32; 4], w: f32) -> [f32; 4] {
    [col[0] * w, col[1] * w, col[2] * w, col[3] * w]
}

#[inline(always)]
fn mat_cols(m: &[f32; 16]) -> ([f32; 4], [f32; 4], [f32; 4], [f32; 4]) {
    (
        [m[0], m[1], m[2], m[3]],
        [m[4], m[5], m[6], m[7]],
        [m[8], m[9], m[10], m[11]],
        [m[12], m[13], m[14], m[15]],
    )
}

#[inline(always)]
fn mul_point3x4_cols(
    c0: [f32; 4],
    c1: [f32; 4],
    c2: [f32; 4],
    c3: [f32; 4],
    v: [f32; 3],
) -> [f32; 3] {
    [
        c0[0] * v[0] + c1[0] * v[1] + c2[0] * v[2] + c3[0],
        c0[1] * v[0] + c1[1] * v[1] + c2[1] * v[2] + c3[1],
        c0[2] * v[0] + c1[2] * v[1] + c2[2] * v[2] + c3[2],
    ]
}

#[inline(always)]
fn mul_vec_cols(c0: [f32; 4], c1: [f32; 4], c2: [f32; 4], v: [f32; 3]) -> [f32; 3] {
    [
        c0[0] * v[0] + c1[0] * v[1] + c2[0] * v[2],
        c0[1] * v[0] + c1[1] * v[1] + c2[1] * v[2],
        c0[2] * v[0] + c1[2] * v[1] + c2[2] * v[2],
    ]
}

#[inline(always)]
pub(super) unsafe fn transform_single_portable<
    const HAS_N: bool,
    const HAS_T: bool,
    const SAME_NM: bool,
>(
    m: &[f32; 16],
    nm: &[f32; 16],
    v: [f32; 3],
    src_n: *const [f32; 3],
    dst_n: *mut [f32; 3],
    src_t: *const [f32; 4],
    dst_t: *mut [f32; 4],
    i: usize,
) -> [f32; 3] {
    let (c0, c1, c2, c3) = mat_cols(m);
    let p = mul_point3x4_cols(c0, c1, c2, c3, v);
    if HAS_N {
        let sn = unsafe { *src_n.add(i) };
        let n = if SAME_NM {
            mul_vec_cols(c0, c1, c2, sn)
        } else {
            let (nc0, nc1, nc2, _) = mat_cols(nm);
            mul_vec_cols(nc0, nc1, nc2, sn)
        };
        unsafe { *dst_n.add(i) = n };
    }
    if HAS_T {
        let st = unsafe { *src_t.add(i) };
        let t = mul_vec_cols(c0, c1, c2, [st[0], st[1], st[2]]);
        unsafe { *dst_t.add(i) = [t[0], t[1], t[2], st[3]] };
    }
    p
}

#[inline(always)]
pub(super) fn expand_bounds_scalar(
    first: bool,
    p: [f32; 3],
    min: &mut [f32; 3],
    max: &mut [f32; 3],
) {
    if first {
        *min = p;
        *max = p;
    } else {
        if !(min[0] < p[0]) {
            min[0] = p[0];
        }
        if !(min[1] < p[1]) {
            min[1] = p[1];
        }
        if !(min[2] < p[2]) {
            min[2] = p[2];
        }
        if !(max[0] > p[0]) {
            max[0] = p[0];
        }
        if !(max[1] > p[1]) {
            max[1] = p[1];
        }
        if !(max[2] > p[2]) {
            max[2] = p[2];
        }
    }
}

#[cfg_attr(target_arch = "aarch64", allow(dead_code))]
pub(super) unsafe fn skin_fixed1_portable<
    const HAS_N: bool,
    const HAS_T: bool,
    const SAME_NM: bool,
>(
    job: &NativeSkinJob,
    in_pos: *const [f32; 3],
    in_norm: *const [f32; 3],
    in_tan: *const [f32; 4],
    start: usize,
    end: usize,
) -> NativeSkinBounds {
    let mut min = [0.0f32; 3];
    let mut max = [0.0f32; 3];
    let bone_count = job.bone_count;
    let weights = job.fixed_weights;
    let mats = job.matrices;
    let nmats = if SAME_NM {
        job.matrices
    } else {
        job.normal_matrices
    };
    let fb = &job.fallback;
    let nfb = if SAME_NM {
        &job.fallback
    } else {
        &job.normal_fallback
    };
    let dst_pos = job.dst_positions;
    let dst_norm = job.dst_normals;
    let dst_tan = job.dst_tangents;

    for i in start..end {
        let v = unsafe { *in_pos.add(i) };
        let w = unsafe { *weights.add(i) };
        let i0 = w.bone_index0 as u32;
        let p = if w.weight0 > 0.0 && i0 < bone_count {
            let m = unsafe { &*mats.add(i0 as usize) };
            let nm = unsafe { &*nmats.add(i0 as usize) };
            unsafe {
                transform_single_portable::<HAS_N, HAS_T, SAME_NM>(
                    m, nm, v, in_norm, dst_norm, in_tan, dst_tan, i,
                )
            }
        } else {
            unsafe {
                transform_single_portable::<HAS_N, HAS_T, SAME_NM>(
                    fb, nfb, v, in_norm, dst_norm, in_tan, dst_tan, i,
                )
            }
        };
        unsafe { *dst_pos.add(i) = p };
        expand_bounds_scalar(i == start, p, &mut min, &mut max);
    }
    NativeSkinBounds { min, max }
}

#[cfg_attr(target_arch = "aarch64", allow(dead_code))]
pub(super) unsafe fn skin_fixed2_portable<
    const HAS_N: bool,
    const HAS_T: bool,
    const SAME_NM: bool,
>(
    job: &NativeSkinJob,
    in_pos: *const [f32; 3],
    in_norm: *const [f32; 3],
    in_tan: *const [f32; 4],
    start: usize,
    end: usize,
) -> NativeSkinBounds {
    let mut min = [0.0f32; 3];
    let mut max = [0.0f32; 3];
    let bone_count = job.bone_count;
    let weights = job.fixed_weights;
    let mats = job.matrices;
    let nmats = if SAME_NM {
        job.matrices
    } else {
        job.normal_matrices
    };
    let fb = &job.fallback;
    let nfb = if SAME_NM {
        &job.fallback
    } else {
        &job.normal_fallback
    };
    let dst_pos = job.dst_positions;
    let dst_norm = job.dst_normals;
    let dst_tan = job.dst_tangents;

    for i in start..end {
        let v = unsafe { *in_pos.add(i) };
        let w = unsafe { *weights.add(i) };
        let w0 = w.weight0;
        let w1 = w.weight1;
        let i0 = w.bone_index0 as u32;
        let i1 = w.bone_index1 as u32;
        let p = if w0 == 1.0 && i0 < bone_count && w1 <= 0.0 {
            let m = unsafe { &*mats.add(i0 as usize) };
            let nm = unsafe { &*nmats.add(i0 as usize) };
            unsafe {
                transform_single_portable::<HAS_N, HAS_T, SAME_NM>(
                    m, nm, v, in_norm, dst_norm, in_tan, dst_tan, i,
                )
            }
        } else {
            let mut c0 = [0.0f32; 4];
            let mut c1 = [0.0f32; 4];
            let mut c2 = [0.0f32; 4];
            let mut c3 = [0.0f32; 4];
            let mut nc0 = [0.0f32; 4];
            let mut nc1 = [0.0f32; 4];
            let mut nc2 = [0.0f32; 4];
            let mut total = 0.0f32;
            if w0 > 0.0 && i0 < bone_count {
                let (m0, m1, m2, m3) = mat_cols(unsafe { &*mats.add(i0 as usize) });
                c0 = col_scale(&m0, w0);
                c1 = col_scale(&m1, w0);
                c2 = col_scale(&m2, w0);
                c3 = col_scale(&m3, w0);
                if HAS_N && !SAME_NM {
                    let (nm0, nm1, nm2, _) = mat_cols(unsafe { &*nmats.add(i0 as usize) });
                    nc0 = col_scale(&nm0, w0);
                    nc1 = col_scale(&nm1, w0);
                    nc2 = col_scale(&nm2, w0);
                }
                total += w0;
            }
            if w1 > 0.0 && i1 < bone_count {
                let (m0, m1, m2, m3) = mat_cols(unsafe { &*mats.add(i1 as usize) });
                c0 = col_add_scaled(c0, &m0, w1);
                c1 = col_add_scaled(c1, &m1, w1);
                c2 = col_add_scaled(c2, &m2, w1);
                c3 = col_add_scaled(c3, &m3, w1);
                if HAS_N && !SAME_NM {
                    let (nm0, nm1, nm2, _) = mat_cols(unsafe { &*nmats.add(i1 as usize) });
                    nc0 = col_add_scaled(nc0, &nm0, w1);
                    nc1 = col_add_scaled(nc1, &nm1, w1);
                    nc2 = col_add_scaled(nc2, &nm2, w1);
                }
                total += w1;
            }
            if total <= 0.0 {
                unsafe {
                    transform_single_portable::<HAS_N, HAS_T, SAME_NM>(
                        fb, nfb, v, in_norm, dst_norm, in_tan, dst_tan, i,
                    )
                }
            } else {
                let mut p = mul_point3x4_cols(c0, c1, c2, c3, v);
                let inv_norm = total < 0.999;
                if inv_norm {
                    p[0] /= total;
                    p[1] /= total;
                    p[2] /= total;
                }
                if HAS_N {
                    let sn = unsafe { *in_norm.add(i) };
                    let mut n = if SAME_NM {
                        mul_vec_cols(c0, c1, c2, sn)
                    } else {
                        mul_vec_cols(nc0, nc1, nc2, sn)
                    };
                    if inv_norm {
                        n[0] /= total;
                        n[1] /= total;
                        n[2] /= total;
                    }
                    unsafe { *dst_norm.add(i) = n };
                }
                if HAS_T {
                    let st = unsafe { *in_tan.add(i) };
                    let mut t = mul_vec_cols(c0, c1, c2, [st[0], st[1], st[2]]);
                    if inv_norm {
                        t[0] /= total;
                        t[1] /= total;
                        t[2] /= total;
                    }
                    unsafe { *dst_tan.add(i) = [t[0], t[1], t[2], st[3]] };
                }
                p
            }
        };
        unsafe { *dst_pos.add(i) = p };
        expand_bounds_scalar(i == start, p, &mut min, &mut max);
    }
    NativeSkinBounds { min, max }
}

#[cfg_attr(target_arch = "aarch64", allow(dead_code))]
pub(super) unsafe fn skin_fixed4_portable<
    const HAS_N: bool,
    const HAS_T: bool,
    const SAME_NM: bool,
>(
    job: &NativeSkinJob,
    in_pos: *const [f32; 3],
    in_norm: *const [f32; 3],
    in_tan: *const [f32; 4],
    start: usize,
    end: usize,
) -> NativeSkinBounds {
    let mut min = [0.0f32; 3];
    let mut max = [0.0f32; 3];
    let bone_count = job.bone_count;
    let weights = job.fixed_weights;
    let mats = job.matrices;
    let nmats = if SAME_NM {
        job.matrices
    } else {
        job.normal_matrices
    };
    let fb = &job.fallback;
    let nfb = if SAME_NM {
        &job.fallback
    } else {
        &job.normal_fallback
    };
    let dst_pos = job.dst_positions;
    let dst_norm = job.dst_normals;
    let dst_tan = job.dst_tangents;

    for i in start..end {
        let v = unsafe { *in_pos.add(i) };
        let w = unsafe { *weights.add(i) };
        let w0 = w.weight0;
        let w1 = w.weight1;
        let w2 = w.weight2;
        let w3 = w.weight3;
        let i0 = w.bone_index0 as u32;
        let p = if w0 == 1.0 && i0 < bone_count && w1 <= 0.0 && w2 <= 0.0 && w3 <= 0.0 {
            let m = unsafe { &*mats.add(i0 as usize) };
            let nm = unsafe { &*nmats.add(i0 as usize) };
            unsafe {
                transform_single_portable::<HAS_N, HAS_T, SAME_NM>(
                    m, nm, v, in_norm, dst_norm, in_tan, dst_tan, i,
                )
            }
        } else {
            let mut c0 = [0.0f32; 4];
            let mut c1 = [0.0f32; 4];
            let mut c2 = [0.0f32; 4];
            let mut c3 = [0.0f32; 4];
            let mut nc0 = [0.0f32; 4];
            let mut nc1 = [0.0f32; 4];
            let mut nc2 = [0.0f32; 4];
            let mut total = 0.0f32;

            let mut accum = |wk: f32, idx: u32| {
                let (m0, m1, m2, m3) = mat_cols(unsafe { &*mats.add(idx as usize) });
                c0 = col_add_scaled(c0, &m0, wk);
                c1 = col_add_scaled(c1, &m1, wk);
                c2 = col_add_scaled(c2, &m2, wk);
                c3 = col_add_scaled(c3, &m3, wk);
                if HAS_N && !SAME_NM {
                    let (nm0, nm1, nm2, _) = mat_cols(unsafe { &*nmats.add(idx as usize) });
                    nc0 = col_add_scaled(nc0, &nm0, wk);
                    nc1 = col_add_scaled(nc1, &nm1, wk);
                    nc2 = col_add_scaled(nc2, &nm2, wk);
                }
                total += wk;
            };

            if w0 > 0.0 && i0 < bone_count {
                accum(w0, i0);
            }
            if w1 > 0.0 {
                let i1 = w.bone_index1 as u32;
                if i1 < bone_count {
                    accum(w1, i1);
                }
            }
            if w2 > 0.0 {
                let i2 = w.bone_index2 as u32;
                if i2 < bone_count {
                    accum(w2, i2);
                }
            }
            if w3 > 0.0 {
                let i3 = w.bone_index3 as u32;
                if i3 < bone_count {
                    accum(w3, i3);
                }
            }

            if total <= 0.0 {
                unsafe {
                    transform_single_portable::<HAS_N, HAS_T, SAME_NM>(
                        fb, nfb, v, in_norm, dst_norm, in_tan, dst_tan, i,
                    )
                }
            } else {
                let mut p = mul_point3x4_cols(c0, c1, c2, c3, v);
                let inv_norm = total < 0.999;
                if inv_norm {
                    p[0] /= total;
                    p[1] /= total;
                    p[2] /= total;
                }
                if HAS_N {
                    let sn = unsafe { *in_norm.add(i) };
                    let mut n = if SAME_NM {
                        mul_vec_cols(c0, c1, c2, sn)
                    } else {
                        mul_vec_cols(nc0, nc1, nc2, sn)
                    };
                    if inv_norm {
                        n[0] /= total;
                        n[1] /= total;
                        n[2] /= total;
                    }
                    unsafe { *dst_norm.add(i) = n };
                }
                if HAS_T {
                    let st = unsafe { *in_tan.add(i) };
                    let mut t = mul_vec_cols(c0, c1, c2, [st[0], st[1], st[2]]);
                    if inv_norm {
                        t[0] /= total;
                        t[1] /= total;
                        t[2] /= total;
                    }
                    unsafe { *dst_tan.add(i) = [t[0], t[1], t[2], st[3]] };
                }
                p
            }
        };
        unsafe { *dst_pos.add(i) = p };
        expand_bounds_scalar(i == start, p, &mut min, &mut max);
    }
    NativeSkinBounds { min, max }
}

#[cfg_attr(target_arch = "aarch64", allow(dead_code))]
pub(super) unsafe fn skin_variable_portable<
    const HAS_N: bool,
    const HAS_T: bool,
    const SAME_NM: bool,
>(
    job: &NativeSkinJob,
    in_pos: *const [f32; 3],
    in_norm: *const [f32; 3],
    in_tan: *const [f32; 4],
    start: usize,
    end: usize,
) -> NativeSkinBounds {
    let mut min = [0.0f32; 3];
    let mut max = [0.0f32; 3];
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
    let fb = &job.fallback;
    let nfb = if SAME_NM {
        &job.fallback
    } else {
        &job.normal_fallback
    };
    let dst_pos = job.dst_positions;
    let dst_norm = job.dst_normals;
    let dst_tan = job.dst_tangents;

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

        let mut c0 = [0.0f32; 4];
        let mut c1 = [0.0f32; 4];
        let mut c2 = [0.0f32; 4];
        let mut c3 = [0.0f32; 4];
        let mut nc0 = [0.0f32; 4];
        let mut nc1 = [0.0f32; 4];
        let mut nc2 = [0.0f32; 4];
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
            let (m0, m1, m2, m3) = mat_cols(unsafe { &*mats.add(idx as usize) });
            c0 = col_add_scaled(c0, &m0, weight);
            c1 = col_add_scaled(c1, &m1, weight);
            c2 = col_add_scaled(c2, &m2, weight);
            c3 = col_add_scaled(c3, &m3, weight);
            if HAS_N && !SAME_NM {
                let (nm0, nm1, nm2, _) = mat_cols(unsafe { &*nmats.add(idx as usize) });
                nc0 = col_add_scaled(nc0, &nm0, weight);
                nc1 = col_add_scaled(nc1, &nm1, weight);
                nc2 = col_add_scaled(nc2, &nm2, weight);
            }
            total += weight;
        }

        let p = if total <= 0.0 {
            unsafe {
                transform_single_portable::<HAS_N, HAS_T, SAME_NM>(
                    fb, nfb, v, in_norm, dst_norm, in_tan, dst_tan, i,
                )
            }
        } else {
            let mut p = mul_point3x4_cols(c0, c1, c2, c3, v);
            let inv_norm = total < 0.999;
            if inv_norm {
                p[0] /= total;
                p[1] /= total;
                p[2] /= total;
            }
            if HAS_N {
                let sn = unsafe { *in_norm.add(i) };
                let mut n = if SAME_NM {
                    mul_vec_cols(c0, c1, c2, sn)
                } else {
                    mul_vec_cols(nc0, nc1, nc2, sn)
                };
                if inv_norm {
                    n[0] /= total;
                    n[1] /= total;
                    n[2] /= total;
                }
                unsafe { *dst_norm.add(i) = n };
            }
            if HAS_T {
                let st = unsafe { *in_tan.add(i) };
                let mut t = mul_vec_cols(c0, c1, c2, [st[0], st[1], st[2]]);
                if inv_norm {
                    t[0] /= total;
                    t[1] /= total;
                    t[2] /= total;
                }
                unsafe { *dst_tan.add(i) = [t[0], t[1], t[2], st[3]] };
            }
            p
        };

        unsafe { *dst_pos.add(i) = p };
        expand_bounds_scalar(i == start, p, &mut min, &mut max);
    }
    NativeSkinBounds { min, max }
}

/// Standalone affine vertex transform (`BakeMesh` fast path).
#[cfg_attr(target_arch = "aarch64", allow(dead_code))]
pub(super) unsafe fn transform_range_portable<const HAS_N: bool, const HAS_T: bool>(
    matrix: &[f32; 16],
    src_pos: *const [f32; 3],
    dst_pos: *mut [f32; 3],
    src_norm: *const [f32; 3],
    dst_norm: *mut [f32; 3],
    src_tan: *const [f32; 4],
    dst_tan: *mut [f32; 4],
    start: usize,
    end: usize,
) -> NativeSkinBounds {
    let (c0, c1, c2, c3) = mat_cols(matrix);
    let mut min = [0.0f32; 3];
    let mut max = [0.0f32; 3];
    for i in start..end {
        let v = unsafe { *src_pos.add(i) };
        let p = mul_point3x4_cols(c0, c1, c2, c3, v);
        unsafe { *dst_pos.add(i) = p };
        if HAS_N {
            let sn = unsafe { *src_norm.add(i) };
            unsafe { *dst_norm.add(i) = mul_vec_cols(c0, c1, c2, sn) };
        }
        if HAS_T {
            let st = unsafe { *src_tan.add(i) };
            let t = mul_vec_cols(c0, c1, c2, [st[0], st[1], st[2]]);
            unsafe { *dst_tan.add(i) = [t[0], t[1], t[2], st[3]] };
        }
        expand_bounds_scalar(i == start, p, &mut min, &mut max);
    }
    NativeSkinBounds { min, max }
}
