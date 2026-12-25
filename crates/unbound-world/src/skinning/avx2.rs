// ---------------------------------------------------------------------------
// AVX2 256-bit Matrix-Blending + VEX 128-bit Transform Kernels (x86 / x86_64)
// ---------------------------------------------------------------------------

use super::types::{NativeSkinBounds, NativeSkinJob};

#[cfg(target_arch = "x86")]
use std::arch::x86::*;
#[cfg(target_arch = "x86_64")]
use std::arch::x86_64::*;

#[inline(always)]
unsafe fn store_vec3(dst: *mut [f32; 3], v: __m128) {
    let mut tmp = [0.0f32; 4];
    unsafe { _mm_storeu_ps(tmp.as_mut_ptr(), v) };
    unsafe { *dst = [tmp[0], tmp[1], tmp[2]] };
}

#[inline(always)]
unsafe fn store_tan(dst: *mut [f32; 4], v: __m128, w: f32) {
    let mut tmp = [0.0f32; 4];
    unsafe { _mm_storeu_ps(tmp.as_mut_ptr(), v) };
    unsafe { *dst = [tmp[0], tmp[1], tmp[2], w] };
}

#[target_feature(enable = "avx2")]
#[inline]
unsafe fn transform_cols<const HAS_N: bool, const HAS_T: bool, const SAME_NM: bool>(
    c0: __m128,
    c1: __m128,
    c2: __m128,
    c3: __m128,
    nc0: __m128,
    nc1: __m128,
    nc2: __m128,
    v: [f32; 3],
    in_norm: *const [f32; 3],
    dst_norm: *mut [f32; 3],
    in_tan: *const [f32; 4],
    dst_tan: *mut [f32; 4],
    i: usize,
    div_total: Option<__m128>,
) -> __m128 {
    let vx = _mm_set1_ps(v[0]);
    let vy = _mm_set1_ps(v[1]);
    let vz = _mm_set1_ps(v[2]);
    let mut p = _mm_add_ps(
        _mm_add_ps(
            _mm_add_ps(_mm_mul_ps(c0, vx), _mm_mul_ps(c1, vy)),
            _mm_mul_ps(c2, vz),
        ),
        c3,
    );
    if let Some(vt) = div_total {
        p = _mm_div_ps(p, vt);
    }
    if HAS_N {
        let sn = unsafe { *in_norm.add(i) };
        let nx = _mm_set1_ps(sn[0]);
        let ny = _mm_set1_ps(sn[1]);
        let nz = _mm_set1_ps(sn[2]);
        let mut n = if SAME_NM {
            _mm_add_ps(
                _mm_add_ps(_mm_mul_ps(c0, nx), _mm_mul_ps(c1, ny)),
                _mm_mul_ps(c2, nz),
            )
        } else {
            _mm_add_ps(
                _mm_add_ps(_mm_mul_ps(nc0, nx), _mm_mul_ps(nc1, ny)),
                _mm_mul_ps(nc2, nz),
            )
        };
        if let Some(vt) = div_total {
            n = _mm_div_ps(n, vt);
        }
        unsafe { store_vec3(dst_norm.add(i), n) };
    }
    if HAS_T {
        let st = unsafe { *in_tan.add(i) };
        let tx = _mm_set1_ps(st[0]);
        let ty = _mm_set1_ps(st[1]);
        let tz = _mm_set1_ps(st[2]);
        let mut t = _mm_add_ps(
            _mm_add_ps(_mm_mul_ps(c0, tx), _mm_mul_ps(c1, ty)),
            _mm_mul_ps(c2, tz),
        );
        if let Some(vt) = div_total {
            t = _mm_div_ps(t, vt);
        }
        unsafe { store_tan(dst_tan.add(i), t, st[3]) };
    }
    p
}

#[target_feature(enable = "avx2")]
#[inline]
unsafe fn transform_single_mat<const HAS_N: bool, const HAS_T: bool, const SAME_NM: bool>(
    m: *const [f32; 16],
    nm: *const [f32; 16],
    v: [f32; 3],
    in_norm: *const [f32; 3],
    dst_norm: *mut [f32; 3],
    in_tan: *const [f32; 4],
    dst_tan: *mut [f32; 4],
    i: usize,
) -> __m128 {
    let mp = m as *const f32;
    let c0 = unsafe { _mm_loadu_ps(mp) };
    let c1 = unsafe { _mm_loadu_ps(mp.add(4)) };
    let c2 = unsafe { _mm_loadu_ps(mp.add(8)) };
    let c3 = unsafe { _mm_loadu_ps(mp.add(12)) };
    let (nc0, nc1, nc2) = if HAS_N && !SAME_NM {
        let np = nm as *const f32;
        unsafe {
            (
                _mm_loadu_ps(np),
                _mm_loadu_ps(np.add(4)),
                _mm_loadu_ps(np.add(8)),
            )
        }
    } else {
        (c0, c1, c2)
    };
    unsafe {
        transform_cols::<HAS_N, HAS_T, SAME_NM>(
            c0, c1, c2, c3, nc0, nc1, nc2, v, in_norm, dst_norm, in_tan, dst_tan, i, None,
        )
    }
}

#[target_feature(enable = "avx2")]
#[inline]
unsafe fn extract_bounds(min_v: __m128, max_v: __m128) -> NativeSkinBounds {
    let mut lo = [0.0f32; 4];
    let mut hi = [0.0f32; 4];
    unsafe {
        _mm_storeu_ps(lo.as_mut_ptr(), min_v);
        _mm_storeu_ps(hi.as_mut_ptr(), max_v);
    }
    NativeSkinBounds {
        min: [lo[0], lo[1], lo[2]],
        max: [hi[0], hi[1], hi[2]],
    }
}

#[target_feature(enable = "avx2")]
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

    let mut min_v = _mm_setzero_ps();
    let mut max_v = _mm_setzero_ps();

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
        if i == start {
            min_v = p;
            max_v = p;
        } else {
            // SSE MINPS/MAXPS: `(a < b) ? a : b` and `(a > b) ? a : b` (matches C# NaN order).
            min_v = _mm_min_ps(min_v, p);
            max_v = _mm_max_ps(max_v, p);
        }
    }
    unsafe { extract_bounds(min_v, max_v) }
}

#[target_feature(enable = "avx2")]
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

    let mut min_v = _mm_setzero_ps();
    let mut max_v = _mm_setzero_ps();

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
            let mut b01 = _mm256_setzero_ps();
            let mut b23 = _mm256_setzero_ps();
            let mut nb01 = _mm256_setzero_ps();
            let mut nb2 = _mm_setzero_ps();
            let mut total = 0.0f32;

            if w0 > 0.0 && i0 < bone_count {
                let mp = unsafe { mats.add(i0 as usize) as *const f32 };
                let vw = _mm256_set1_ps(w0);
                b01 = _mm256_mul_ps(unsafe { _mm256_loadu_ps(mp) }, vw);
                b23 = _mm256_mul_ps(unsafe { _mm256_loadu_ps(mp.add(8)) }, vw);
                if HAS_N && !SAME_NM {
                    let np = unsafe { nmats.add(i0 as usize) as *const f32 };
                    nb01 = _mm256_mul_ps(unsafe { _mm256_loadu_ps(np) }, vw);
                    nb2 = _mm_mul_ps(unsafe { _mm_loadu_ps(np.add(8)) }, _mm_set1_ps(w0));
                }
                total += w0;
            }
            if w1 > 0.0 && i1 < bone_count {
                let mp = unsafe { mats.add(i1 as usize) as *const f32 };
                let vw = _mm256_set1_ps(w1);
                b01 = _mm256_add_ps(b01, _mm256_mul_ps(unsafe { _mm256_loadu_ps(mp) }, vw));
                b23 = _mm256_add_ps(
                    b23,
                    _mm256_mul_ps(unsafe { _mm256_loadu_ps(mp.add(8)) }, vw),
                );
                if HAS_N && !SAME_NM {
                    let np = unsafe { nmats.add(i1 as usize) as *const f32 };
                    nb01 = _mm256_add_ps(nb01, _mm256_mul_ps(unsafe { _mm256_loadu_ps(np) }, vw));
                    nb2 = _mm_add_ps(
                        nb2,
                        _mm_mul_ps(unsafe { _mm_loadu_ps(np.add(8)) }, _mm_set1_ps(w1)),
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
                let c0 = _mm256_castps256_ps128(b01);
                let c1 = _mm256_extractf128_ps::<1>(b01);
                let c2 = _mm256_castps256_ps128(b23);
                let c3 = _mm256_extractf128_ps::<1>(b23);
                let nc0 = _mm256_castps256_ps128(nb01);
                let nc1 = _mm256_extractf128_ps::<1>(nb01);
                let div_total = if total < 0.999 {
                    Some(_mm_set1_ps(total))
                } else {
                    None
                };
                unsafe {
                    transform_cols::<HAS_N, HAS_T, SAME_NM>(
                        c0, c1, c2, c3, nc0, nc1, nb2, v, in_norm, dst_norm, in_tan, dst_tan, i,
                        div_total,
                    )
                }
            }
        };
        unsafe { store_vec3(dst_pos.add(i), p) };
        if i == start {
            min_v = p;
            max_v = p;
        } else {
            min_v = _mm_min_ps(min_v, p);
            max_v = _mm_max_ps(max_v, p);
        }
    }
    unsafe { extract_bounds(min_v, max_v) }
}

#[target_feature(enable = "avx2")]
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

    let mut min_v = _mm_setzero_ps();
    let mut max_v = _mm_setzero_ps();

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
            let mut b01 = _mm256_setzero_ps();
            let mut b23 = _mm256_setzero_ps();
            let mut nb01 = _mm256_setzero_ps();
            let mut nb2 = _mm_setzero_ps();
            let mut total = 0.0f32;

            if w0 > 0.0 && i0 < bone_count {
                let mp = unsafe { mats.add(i0 as usize) as *const f32 };
                let vw = _mm256_set1_ps(w0);
                b01 = _mm256_mul_ps(unsafe { _mm256_loadu_ps(mp) }, vw);
                b23 = _mm256_mul_ps(unsafe { _mm256_loadu_ps(mp.add(8)) }, vw);
                if HAS_N && !SAME_NM {
                    let np = unsafe { nmats.add(i0 as usize) as *const f32 };
                    nb01 = _mm256_mul_ps(unsafe { _mm256_loadu_ps(np) }, vw);
                    nb2 = _mm_mul_ps(unsafe { _mm_loadu_ps(np.add(8)) }, _mm_set1_ps(w0));
                }
                total += w0;
            }
            if w1 > 0.0 {
                let i1 = w.bone_index1 as u32;
                if i1 < bone_count {
                    let mp = unsafe { mats.add(i1 as usize) as *const f32 };
                    let vw = _mm256_set1_ps(w1);
                    b01 = _mm256_add_ps(b01, _mm256_mul_ps(unsafe { _mm256_loadu_ps(mp) }, vw));
                    b23 = _mm256_add_ps(
                        b23,
                        _mm256_mul_ps(unsafe { _mm256_loadu_ps(mp.add(8)) }, vw),
                    );
                    if HAS_N && !SAME_NM {
                        let np = unsafe { nmats.add(i1 as usize) as *const f32 };
                        nb01 =
                            _mm256_add_ps(nb01, _mm256_mul_ps(unsafe { _mm256_loadu_ps(np) }, vw));
                        nb2 = _mm_add_ps(
                            nb2,
                            _mm_mul_ps(unsafe { _mm_loadu_ps(np.add(8)) }, _mm_set1_ps(w1)),
                        );
                    }
                    total += w1;
                }
            }
            if w2 > 0.0 {
                let i2 = w.bone_index2 as u32;
                if i2 < bone_count {
                    let mp = unsafe { mats.add(i2 as usize) as *const f32 };
                    let vw = _mm256_set1_ps(w2);
                    b01 = _mm256_add_ps(b01, _mm256_mul_ps(unsafe { _mm256_loadu_ps(mp) }, vw));
                    b23 = _mm256_add_ps(
                        b23,
                        _mm256_mul_ps(unsafe { _mm256_loadu_ps(mp.add(8)) }, vw),
                    );
                    if HAS_N && !SAME_NM {
                        let np = unsafe { nmats.add(i2 as usize) as *const f32 };
                        nb01 =
                            _mm256_add_ps(nb01, _mm256_mul_ps(unsafe { _mm256_loadu_ps(np) }, vw));
                        nb2 = _mm_add_ps(
                            nb2,
                            _mm_mul_ps(unsafe { _mm_loadu_ps(np.add(8)) }, _mm_set1_ps(w2)),
                        );
                    }
                    total += w2;
                }
            }
            if w3 > 0.0 {
                let i3 = w.bone_index3 as u32;
                if i3 < bone_count {
                    let mp = unsafe { mats.add(i3 as usize) as *const f32 };
                    let vw = _mm256_set1_ps(w3);
                    b01 = _mm256_add_ps(b01, _mm256_mul_ps(unsafe { _mm256_loadu_ps(mp) }, vw));
                    b23 = _mm256_add_ps(
                        b23,
                        _mm256_mul_ps(unsafe { _mm256_loadu_ps(mp.add(8)) }, vw),
                    );
                    if HAS_N && !SAME_NM {
                        let np = unsafe { nmats.add(i3 as usize) as *const f32 };
                        nb01 =
                            _mm256_add_ps(nb01, _mm256_mul_ps(unsafe { _mm256_loadu_ps(np) }, vw));
                        nb2 = _mm_add_ps(
                            nb2,
                            _mm_mul_ps(unsafe { _mm_loadu_ps(np.add(8)) }, _mm_set1_ps(w3)),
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
                let c0 = _mm256_castps256_ps128(b01);
                let c1 = _mm256_extractf128_ps::<1>(b01);
                let c2 = _mm256_castps256_ps128(b23);
                let c3 = _mm256_extractf128_ps::<1>(b23);
                let nc0 = _mm256_castps256_ps128(nb01);
                let nc1 = _mm256_extractf128_ps::<1>(nb01);
                let div_total = if total < 0.999 {
                    Some(_mm_set1_ps(total))
                } else {
                    None
                };
                unsafe {
                    transform_cols::<HAS_N, HAS_T, SAME_NM>(
                        c0, c1, c2, c3, nc0, nc1, nb2, v, in_norm, dst_norm, in_tan, dst_tan, i,
                        div_total,
                    )
                }
            }
        };
        unsafe { store_vec3(dst_pos.add(i), p) };
        if i == start {
            min_v = p;
            max_v = p;
        } else {
            min_v = _mm_min_ps(min_v, p);
            max_v = _mm_max_ps(max_v, p);
        }
    }
    unsafe { extract_bounds(min_v, max_v) }
}

#[target_feature(enable = "avx2")]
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

    let mut min_v = _mm_setzero_ps();
    let mut max_v = _mm_setzero_ps();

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

        let mut b01 = _mm256_setzero_ps();
        let mut b23 = _mm256_setzero_ps();
        let mut nb01 = _mm256_setzero_ps();
        let mut nb2 = _mm_setzero_ps();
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
            let mp = unsafe { mats.add(idx as usize) as *const f32 };
            let vw = _mm256_set1_ps(weight);
            b01 = _mm256_add_ps(b01, _mm256_mul_ps(unsafe { _mm256_loadu_ps(mp) }, vw));
            b23 = _mm256_add_ps(
                b23,
                _mm256_mul_ps(unsafe { _mm256_loadu_ps(mp.add(8)) }, vw),
            );
            if HAS_N && !SAME_NM {
                let np = unsafe { nmats.add(idx as usize) as *const f32 };
                nb01 = _mm256_add_ps(nb01, _mm256_mul_ps(unsafe { _mm256_loadu_ps(np) }, vw));
                nb2 = _mm_add_ps(
                    nb2,
                    _mm_mul_ps(unsafe { _mm_loadu_ps(np.add(8)) }, _mm_set1_ps(weight)),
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
            let c0 = _mm256_castps256_ps128(b01);
            let c1 = _mm256_extractf128_ps::<1>(b01);
            let c2 = _mm256_castps256_ps128(b23);
            let c3 = _mm256_extractf128_ps::<1>(b23);
            let nc0 = _mm256_castps256_ps128(nb01);
            let nc1 = _mm256_extractf128_ps::<1>(nb01);
            let div_total = if total < 0.999 {
                Some(_mm_set1_ps(total))
            } else {
                None
            };
            unsafe {
                transform_cols::<HAS_N, HAS_T, SAME_NM>(
                    c0, c1, c2, c3, nc0, nc1, nb2, v, in_norm, dst_norm, in_tan, dst_tan, i,
                    div_total,
                )
            }
        };
        unsafe { store_vec3(dst_pos.add(i), p) };
        if i == start {
            min_v = p;
            max_v = p;
        } else {
            min_v = _mm_min_ps(min_v, p);
            max_v = _mm_max_ps(max_v, p);
        }
    }
    unsafe { extract_bounds(min_v, max_v) }
}

#[target_feature(enable = "avx2")]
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
    let c0 = unsafe { _mm_loadu_ps(mp) };
    let c1 = unsafe { _mm_loadu_ps(mp.add(4)) };
    let c2 = unsafe { _mm_loadu_ps(mp.add(8)) };
    let c3 = unsafe { _mm_loadu_ps(mp.add(12)) };

    let mut min_v = _mm_setzero_ps();
    let mut max_v = _mm_setzero_ps();

    for i in start..end {
        let v = unsafe { *src_pos.add(i) };
        let p = unsafe {
            transform_cols::<HAS_N, HAS_T, true>(
                c0, c1, c2, c3, c0, c1, c2, v, src_norm, dst_norm, src_tan, dst_tan, i, None,
            )
        };
        unsafe { store_vec3(dst_pos.add(i), p) };
        if i == start {
            min_v = p;
            max_v = p;
        } else {
            min_v = _mm_min_ps(min_v, p);
            max_v = _mm_max_ps(max_v, p);
        }
    }
    unsafe { extract_bounds(min_v, max_v) }
}
