use super::types::NativeBlendShapeTerm;

// ---------------------------------------------------------------------------
// Blend-Shape Accumulation (Chunked, AVX2 + AArch64 NEON + Portable)
// ---------------------------------------------------------------------------

#[cfg(target_arch = "aarch64")]
#[inline]
pub(crate) unsafe fn add_scaled_vec3_neon(
    dst: *mut [f32; 3],
    src: *const [f32; 3],
    start: usize,
    end: usize,
    w: f32,
) {
    use std::arch::aarch64::*;
    let total_floats = (end - start) * 3;
    let dp = unsafe { dst.add(start) as *mut f32 };
    let sp = unsafe { src.add(start) as *const f32 };
    let vw = unsafe { vdupq_n_f32(w) };
    let mut f = 0usize;
    while f + 16 <= total_floats {
        unsafe {
            let s0 = vld1q_f32(sp.add(f));
            let d0 = vld1q_f32(dp.add(f));
            let s1 = vld1q_f32(sp.add(f + 4));
            let d1 = vld1q_f32(dp.add(f + 4));
            let s2 = vld1q_f32(sp.add(f + 8));
            let d2 = vld1q_f32(dp.add(f + 8));
            let s3 = vld1q_f32(sp.add(f + 12));
            let d3 = vld1q_f32(dp.add(f + 12));
            vst1q_f32(dp.add(f), vaddq_f32(d0, vmulq_f32(s0, vw)));
            vst1q_f32(dp.add(f + 4), vaddq_f32(d1, vmulq_f32(s1, vw)));
            vst1q_f32(dp.add(f + 8), vaddq_f32(d2, vmulq_f32(s2, vw)));
            vst1q_f32(dp.add(f + 12), vaddq_f32(d3, vmulq_f32(s3, vw)));
        }
        f += 16;
    }
    while f + 4 <= total_floats {
        unsafe {
            let s0 = vld1q_f32(sp.add(f));
            let d0 = vld1q_f32(dp.add(f));
            vst1q_f32(dp.add(f), vaddq_f32(d0, vmulq_f32(s0, vw)));
        }
        f += 4;
    }
    while f < total_floats {
        unsafe {
            *dp.add(f) += *sp.add(f) * w;
        }
        f += 1;
    }
}

#[cfg(target_arch = "aarch64")]
#[inline]
pub(crate) unsafe fn add_scaled2_vec3_neon(
    dst: *mut [f32; 3],
    src_a: *const [f32; 3],
    wa: f32,
    src_b: *const [f32; 3],
    wb: f32,
    start: usize,
    end: usize,
) {
    use std::arch::aarch64::*;
    let total_floats = (end - start) * 3;
    let dp = unsafe { dst.add(start) as *mut f32 };
    let sa = unsafe { src_a.add(start) as *const f32 };
    let sb = unsafe { src_b.add(start) as *const f32 };
    let vwa = unsafe { vdupq_n_f32(wa) };
    let vwb = unsafe { vdupq_n_f32(wb) };
    let mut f = 0usize;
    while f + 8 <= total_floats {
        unsafe {
            let a0 = vld1q_f32(sa.add(f));
            let b0 = vld1q_f32(sb.add(f));
            let d0 = vld1q_f32(dp.add(f));
            let a1 = vld1q_f32(sa.add(f + 4));
            let b1 = vld1q_f32(sb.add(f + 4));
            let d1 = vld1q_f32(dp.add(f + 4));
            let del0 = vaddq_f32(vmulq_f32(a0, vwa), vmulq_f32(b0, vwb));
            let del1 = vaddq_f32(vmulq_f32(a1, vwa), vmulq_f32(b1, vwb));
            vst1q_f32(dp.add(f), vaddq_f32(d0, del0));
            vst1q_f32(dp.add(f + 4), vaddq_f32(d1, del1));
        }
        f += 8;
    }
    while f + 4 <= total_floats {
        unsafe {
            let a0 = vld1q_f32(sa.add(f));
            let b0 = vld1q_f32(sb.add(f));
            let d0 = vld1q_f32(dp.add(f));
            let del0 = vaddq_f32(vmulq_f32(a0, vwa), vmulq_f32(b0, vwb));
            vst1q_f32(dp.add(f), vaddq_f32(d0, del0));
        }
        f += 4;
    }
    while f < total_floats {
        unsafe {
            *dp.add(f) += *sa.add(f) * wa + *sb.add(f) * wb;
        }
        f += 1;
    }
}

#[cfg(target_arch = "aarch64")]
#[inline]
pub(crate) unsafe fn add_scaled_tan_neon(
    dst: *mut [f32; 4],
    src: *const [f32; 3],
    start: usize,
    end: usize,
    w: f32,
) {
    use std::arch::aarch64::*;
    let vw = unsafe { vdupq_n_f32(w) };
    let mut i = start;
    while i + 4 <= end {
        unsafe {
            let s = vld3q_f32(src.add(i) as *const f32);
            let mut d = vld4q_f32(dst.add(i) as *const f32);
            d.0 = vaddq_f32(d.0, vmulq_f32(s.0, vw));
            d.1 = vaddq_f32(d.1, vmulq_f32(s.1, vw));
            d.2 = vaddq_f32(d.2, vmulq_f32(s.2, vw));
            vst4q_f32(dst.add(i) as *mut f32, d);
        }
        i += 4;
    }
    while i < end {
        let d = unsafe { *src.add(i) };
        let o = unsafe { &mut *dst.add(i) };
        o[0] += d[0] * w;
        o[1] += d[1] * w;
        o[2] += d[2] * w;
        i += 1;
    }
}

#[cfg(target_arch = "aarch64")]
#[inline]
pub(crate) unsafe fn add_scaled2_tan_neon(
    dst: *mut [f32; 4],
    src_a: *const [f32; 3],
    wa: f32,
    src_b: *const [f32; 3],
    wb: f32,
    start: usize,
    end: usize,
) {
    use std::arch::aarch64::*;
    let vwa = unsafe { vdupq_n_f32(wa) };
    let vwb = unsafe { vdupq_n_f32(wb) };
    let mut i = start;
    while i + 4 <= end {
        unsafe {
            let sa = vld3q_f32(src_a.add(i) as *const f32);
            let sb = vld3q_f32(src_b.add(i) as *const f32);
            let mut d = vld4q_f32(dst.add(i) as *const f32);
            d.0 = vaddq_f32(d.0, vaddq_f32(vmulq_f32(sa.0, vwa), vmulq_f32(sb.0, vwb)));
            d.1 = vaddq_f32(d.1, vaddq_f32(vmulq_f32(sa.1, vwa), vmulq_f32(sb.1, vwb)));
            d.2 = vaddq_f32(d.2, vaddq_f32(vmulq_f32(sa.2, vwa), vmulq_f32(sb.2, vwb)));
            vst4q_f32(dst.add(i) as *mut f32, d);
        }
        i += 4;
    }
    while i < end {
        let da = unsafe { *src_a.add(i) };
        let db = unsafe { *src_b.add(i) };
        let o = unsafe { &mut *dst.add(i) };
        o[0] += da[0] * wa + db[0] * wb;
        o[1] += da[1] * wa + db[1] * wb;
        o[2] += da[2] * wa + db[2] * wb;
        i += 1;
    }
}

#[cfg_attr(target_arch = "aarch64", allow(dead_code))]
#[inline]
pub(crate) unsafe fn add_scaled_vec3_scalar(
    dst: *mut [f32; 3],
    src: *const [f32; 3],
    start: usize,
    end: usize,
    w: f32,
) {
    let mut i = start;
    while i < end {
        let d = unsafe { *src.add(i) };
        let o = unsafe { &mut *dst.add(i) };
        o[0] += d[0] * w;
        o[1] += d[1] * w;
        o[2] += d[2] * w;
        i += 1;
    }
}

#[cfg_attr(target_arch = "aarch64", allow(dead_code))]
#[inline]
pub(crate) unsafe fn add_scaled2_vec3_scalar(
    dst: *mut [f32; 3],
    src_a: *const [f32; 3],
    wa: f32,
    src_b: *const [f32; 3],
    wb: f32,
    start: usize,
    end: usize,
) {
    let mut i = start;
    while i < end {
        let da = unsafe { *src_a.add(i) };
        let db = unsafe { *src_b.add(i) };
        let o = unsafe { &mut *dst.add(i) };
        o[0] += da[0] * wa + db[0] * wb;
        o[1] += da[1] * wa + db[1] * wb;
        o[2] += da[2] * wa + db[2] * wb;
        i += 1;
    }
}

#[cfg_attr(target_arch = "aarch64", allow(dead_code))]
#[inline]
pub(crate) unsafe fn add_scaled_tan_scalar(
    dst: *mut [f32; 4],
    src: *const [f32; 3],
    start: usize,
    end: usize,
    w: f32,
) {
    let mut i = start;
    while i < end {
        let d = unsafe { *src.add(i) };
        let o = unsafe { &mut *dst.add(i) };
        o[0] += d[0] * w;
        o[1] += d[1] * w;
        o[2] += d[2] * w;
        i += 1;
    }
}

#[cfg_attr(target_arch = "aarch64", allow(dead_code))]
#[inline]
pub(crate) unsafe fn add_scaled2_tan_scalar(
    dst: *mut [f32; 4],
    src_a: *const [f32; 3],
    wa: f32,
    src_b: *const [f32; 3],
    wb: f32,
    start: usize,
    end: usize,
) {
    let mut i = start;
    while i < end {
        let da = unsafe { *src_a.add(i) };
        let db = unsafe { *src_b.add(i) };
        let o = unsafe { &mut *dst.add(i) };
        o[0] += da[0] * wa + db[0] * wb;
        o[1] += da[1] * wa + db[1] * wb;
        o[2] += da[2] * wa + db[2] * wb;
        i += 1;
    }
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[target_feature(enable = "avx2")]
unsafe fn add_scaled_vec3_avx2(
    dst: *mut [f32; 3],
    src: *const [f32; 3],
    start: usize,
    end: usize,
    w: f32,
) {
    #[cfg(target_arch = "x86")]
    use std::arch::x86::*;
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64::*;

    let count = end - start;
    let total_floats = count * 3;
    let dp = unsafe { (dst.add(start)) as *mut f32 };
    let sp = unsafe { (src.add(start)) as *const f32 };
    let vw = _mm256_set1_ps(w);
    let mut f = 0usize;
    while f + 16 <= total_floats {
        unsafe {
            let s0 = _mm256_loadu_ps(sp.add(f));
            let d0 = _mm256_loadu_ps(dp.add(f));
            let s1 = _mm256_loadu_ps(sp.add(f + 8));
            let d1 = _mm256_loadu_ps(dp.add(f + 8));
            _mm256_storeu_ps(dp.add(f), _mm256_add_ps(d0, _mm256_mul_ps(s0, vw)));
            _mm256_storeu_ps(dp.add(f + 8), _mm256_add_ps(d1, _mm256_mul_ps(s1, vw)));
        }
        f += 16;
    }
    while f + 8 <= total_floats {
        unsafe {
            let s0 = _mm256_loadu_ps(sp.add(f));
            let d0 = _mm256_loadu_ps(dp.add(f));
            _mm256_storeu_ps(dp.add(f), _mm256_add_ps(d0, _mm256_mul_ps(s0, vw)));
        }
        f += 8;
    }
    while f < total_floats {
        unsafe {
            *dp.add(f) += *sp.add(f) * w;
        }
        f += 1;
    }
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[target_feature(enable = "avx2")]
unsafe fn add_scaled2_vec3_avx2(
    dst: *mut [f32; 3],
    src_a: *const [f32; 3],
    wa: f32,
    src_b: *const [f32; 3],
    wb: f32,
    start: usize,
    end: usize,
) {
    #[cfg(target_arch = "x86")]
    use std::arch::x86::*;
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64::*;

    let count = end - start;
    let total_floats = count * 3;
    let dp = unsafe { (dst.add(start)) as *mut f32 };
    let sa = unsafe { (src_a.add(start)) as *const f32 };
    let sb = unsafe { (src_b.add(start)) as *const f32 };
    let vwa = _mm256_set1_ps(wa);
    let vwb = _mm256_set1_ps(wb);
    let mut f = 0usize;
    while f + 8 <= total_floats {
        unsafe {
            let a0 = _mm256_loadu_ps(sa.add(f));
            let b0 = _mm256_loadu_ps(sb.add(f));
            let d0 = _mm256_loadu_ps(dp.add(f));
            let delta = _mm256_add_ps(_mm256_mul_ps(a0, vwa), _mm256_mul_ps(b0, vwb));
            _mm256_storeu_ps(dp.add(f), _mm256_add_ps(d0, delta));
        }
        f += 8;
    }
    while f < total_floats {
        unsafe {
            *dp.add(f) += *sa.add(f) * wa + *sb.add(f) * wb;
        }
        f += 1;
    }
}

pub(super) unsafe fn apply_blend_terms_range(
    start: usize,
    end: usize,
    dst_positions: *mut [f32; 3],
    dst_normals: *mut [f32; 3],
    dst_tangents: *mut [f32; 4],
    terms: &[NativeBlendShapeTerm],
    use_avx2: bool,
) {
    let has_normals = !dst_normals.is_null();
    let has_tangents = !dst_tangents.is_null();

    for term in terms {
        let wa = term.weight_a;
        let wb = term.weight_b;

        // Positions
        if !term.verts_a.is_null() {
            if !term.verts_b.is_null() {
                let lim = end
                    .min(term.verts_a_len as usize)
                    .min(term.verts_b_len as usize);
                if start < lim {
                    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
                    if use_avx2 {
                        unsafe {
                            add_scaled2_vec3_avx2(
                                dst_positions,
                                term.verts_a,
                                wa,
                                term.verts_b,
                                wb,
                                start,
                                lim,
                            );
                        }
                    } else {
                        unsafe {
                            add_scaled2_vec3_scalar(
                                dst_positions,
                                term.verts_a,
                                wa,
                                term.verts_b,
                                wb,
                                start,
                                lim,
                            );
                        }
                    }
                    #[cfg(target_arch = "aarch64")]
                    {
                        let _ = use_avx2;
                        unsafe {
                            add_scaled2_vec3_neon(
                                dst_positions,
                                term.verts_a,
                                wa,
                                term.verts_b,
                                wb,
                                start,
                                lim,
                            );
                        }
                    }
                    #[cfg(not(any(
                        target_arch = "x86",
                        target_arch = "x86_64",
                        target_arch = "aarch64"
                    )))]
                    {
                        let _ = use_avx2;
                        unsafe {
                            add_scaled2_vec3_scalar(
                                dst_positions,
                                term.verts_a,
                                wa,
                                term.verts_b,
                                wb,
                                start,
                                lim,
                            );
                        }
                    }
                }
            } else {
                let lim = end.min(term.verts_a_len as usize);
                if start < lim {
                    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
                    if use_avx2 {
                        unsafe {
                            add_scaled_vec3_avx2(dst_positions, term.verts_a, start, lim, wa)
                        };
                    } else {
                        unsafe {
                            add_scaled_vec3_scalar(dst_positions, term.verts_a, start, lim, wa)
                        };
                    }
                    #[cfg(target_arch = "aarch64")]
                    {
                        let _ = use_avx2;
                        unsafe {
                            add_scaled_vec3_neon(dst_positions, term.verts_a, start, lim, wa);
                        }
                    }
                    #[cfg(not(any(
                        target_arch = "x86",
                        target_arch = "x86_64",
                        target_arch = "aarch64"
                    )))]
                    unsafe {
                        add_scaled_vec3_scalar(dst_positions, term.verts_a, start, lim, wa);
                    }
                }
            }
        }

        // Normals
        if has_normals {
            if !term.norms_a.is_null() && !term.norms_b.is_null() {
                let lim = end
                    .min(term.norms_a_len as usize)
                    .min(term.norms_b_len as usize);
                if start < lim {
                    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
                    if use_avx2 {
                        unsafe {
                            add_scaled2_vec3_avx2(
                                dst_normals,
                                term.norms_a,
                                wa,
                                term.norms_b,
                                wb,
                                start,
                                lim,
                            );
                        }
                    } else {
                        unsafe {
                            add_scaled2_vec3_scalar(
                                dst_normals,
                                term.norms_a,
                                wa,
                                term.norms_b,
                                wb,
                                start,
                                lim,
                            );
                        }
                    }
                    #[cfg(target_arch = "aarch64")]
                    unsafe {
                        add_scaled2_vec3_neon(
                            dst_normals,
                            term.norms_a,
                            wa,
                            term.norms_b,
                            wb,
                            start,
                            lim,
                        );
                    }
                    #[cfg(not(any(
                        target_arch = "x86",
                        target_arch = "x86_64",
                        target_arch = "aarch64"
                    )))]
                    unsafe {
                        add_scaled2_vec3_scalar(
                            dst_normals,
                            term.norms_a,
                            wa,
                            term.norms_b,
                            wb,
                            start,
                            lim,
                        );
                    }
                }
            } else if !term.norms_a.is_null() {
                let lim = end.min(term.norms_a_len as usize);
                if start < lim {
                    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
                    if use_avx2 {
                        unsafe { add_scaled_vec3_avx2(dst_normals, term.norms_a, start, lim, wa) };
                    } else {
                        unsafe {
                            add_scaled_vec3_scalar(dst_normals, term.norms_a, start, lim, wa)
                        };
                    }
                    #[cfg(target_arch = "aarch64")]
                    unsafe {
                        add_scaled_vec3_neon(dst_normals, term.norms_a, start, lim, wa);
                    }
                    #[cfg(not(any(
                        target_arch = "x86",
                        target_arch = "x86_64",
                        target_arch = "aarch64"
                    )))]
                    unsafe {
                        add_scaled_vec3_scalar(dst_normals, term.norms_a, start, lim, wa);
                    }
                }
            } else if !term.norms_b.is_null() {
                let lim = end.min(term.norms_b_len as usize);
                if start < lim {
                    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
                    if use_avx2 {
                        unsafe { add_scaled_vec3_avx2(dst_normals, term.norms_b, start, lim, wb) };
                    } else {
                        unsafe {
                            add_scaled_vec3_scalar(dst_normals, term.norms_b, start, lim, wb)
                        };
                    }
                    #[cfg(target_arch = "aarch64")]
                    unsafe {
                        add_scaled_vec3_neon(dst_normals, term.norms_b, start, lim, wb);
                    }
                    #[cfg(not(any(
                        target_arch = "x86",
                        target_arch = "x86_64",
                        target_arch = "aarch64"
                    )))]
                    unsafe {
                        add_scaled_vec3_scalar(dst_normals, term.norms_b, start, lim, wb);
                    }
                }
            }
        }

        // Tangents (w preserved)
        if has_tangents {
            if !term.tans_a.is_null() && !term.tans_b.is_null() {
                let lim = end
                    .min(term.tans_a_len as usize)
                    .min(term.tans_b_len as usize);
                if start < lim {
                    #[cfg(target_arch = "aarch64")]
                    unsafe {
                        add_scaled2_tan_neon(
                            dst_tangents,
                            term.tans_a,
                            wa,
                            term.tans_b,
                            wb,
                            start,
                            lim,
                        );
                    }
                    #[cfg(not(target_arch = "aarch64"))]
                    unsafe {
                        add_scaled2_tan_scalar(
                            dst_tangents,
                            term.tans_a,
                            wa,
                            term.tans_b,
                            wb,
                            start,
                            lim,
                        );
                    }
                }
            } else if !term.tans_a.is_null() {
                let lim = end.min(term.tans_a_len as usize);
                if start < lim {
                    #[cfg(target_arch = "aarch64")]
                    unsafe {
                        add_scaled_tan_neon(dst_tangents, term.tans_a, start, lim, wa);
                    }
                    #[cfg(not(target_arch = "aarch64"))]
                    unsafe {
                        add_scaled_tan_scalar(dst_tangents, term.tans_a, start, lim, wa);
                    }
                }
            } else if !term.tans_b.is_null() {
                let lim = end.min(term.tans_b_len as usize);
                if start < lim {
                    #[cfg(target_arch = "aarch64")]
                    unsafe {
                        add_scaled_tan_neon(dst_tangents, term.tans_b, start, lim, wb);
                    }
                    #[cfg(not(target_arch = "aarch64"))]
                    unsafe {
                        add_scaled_tan_scalar(dst_tangents, term.tans_b, start, lim, wb);
                    }
                }
            }
        }
    }
}
