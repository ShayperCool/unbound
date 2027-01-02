use super::ffi::{
    ffi_output_create, ffi_output_destroy, ffi_skin_batch_retained, ffi_source_destroy,
    ffi_source_upsert,
};
#[cfg(target_arch = "aarch64")]
use super::neon;
#[cfg(target_arch = "aarch64")]
use super::portable::{
    skin_fixed1_portable, skin_fixed2_portable, skin_fixed4_portable, skin_variable_portable,
    transform_range_portable,
};
use super::retained::{unity_max, unity_min};
use super::*;

fn identity_mat() -> [f32; 16] {
    [
        1.0, 0.0, 0.0, 0.0, //
        0.0, 1.0, 0.0, 0.0, //
        0.0, 0.0, 1.0, 0.0, //
        0.0, 0.0, 0.0, 1.0,
    ]
}

#[test]
fn unity_min_max_match_csharp_mathf_on_nan() {
    assert_eq!(unity_max(f32::NAN, 0.0), 0.0);
    assert_eq!(unity_min(f32::NAN, 1.0), 1.0);
    assert_eq!(unity_max(2.0, 1.0), 2.0);
    assert_eq!(unity_min(0.25, 1.0), 0.25);
}

#[test]
fn retained_batch_duplicate_output_with_growing_source_and_clamped_nan_blend_weight_is_safe() {
    let _guard = super::retained::test_global_lock();
    let small_pos = [[1.0_f32, 0.0, 0.0], [2.0, 0.0, 0.0]];
    let large_pos = vec![[3.0_f32, 1.0, 0.0]; 64];
    let delta_pos = vec![[10.0_f32, 0.0, 0.0]; 64];
    let frame_counts = [1u32];
    let frames = [NativeSkinSourceBlendFrame {
        weight: 100.0,
        verts_len: delta_pos.len() as u32,
        norms_len: 0,
        tans_len: 0,
        verts: delta_pos.as_ptr(),
        norms: std::ptr::null(),
        tans: std::ptr::null(),
    }];

    let src_small_desc = NativeSkinSourceDesc {
        vertex_count: small_pos.len() as u32,
        flags: 0,
        positions: small_pos.as_ptr(),
        normals: std::ptr::null(),
        tangents: std::ptr::null(),
        fixed_weights: std::ptr::null(),
        fixed_weights_len: 0,
        var_counts: std::ptr::null(),
        var_counts_len: 0,
        var_offsets: std::ptr::null(),
        var_offsets_len: 0,
        var_influences: std::ptr::null(),
        var_influences_len: 0,
        blend_shape_count: 0,
        blend_shape_frame_counts: std::ptr::null(),
        blend_frames: std::ptr::null(),
        blend_frame_total: 0,
    };
    let src_large_desc = NativeSkinSourceDesc {
        vertex_count: large_pos.len() as u32,
        flags: 0,
        positions: large_pos.as_ptr(),
        normals: std::ptr::null(),
        tangents: std::ptr::null(),
        fixed_weights: std::ptr::null(),
        fixed_weights_len: 0,
        var_counts: std::ptr::null(),
        var_counts_len: 0,
        var_offsets: std::ptr::null(),
        var_offsets_len: 0,
        var_influences: std::ptr::null(),
        var_influences_len: 0,
        blend_shape_count: 1,
        blend_shape_frame_counts: frame_counts.as_ptr(),
        blend_frames: frames.as_ptr(),
        blend_frame_total: 1,
    };

    let src_small = ffi_source_upsert(0, &src_small_desc);
    let src_large = ffi_source_upsert(0, &src_large_desc);
    let out_id = ffi_output_create();
    assert_ne!(src_small, 0);
    assert_ne!(src_large, 0);
    assert_ne!(out_id, 0);

    let fallback = identity_mat();
    let nan_weight = [f32::NAN];
    let mut b0 = NativeSkinBounds::default();
    let mut b1 = NativeSkinBounds::default();

    // Two jobs sharing the exact same `output_id` where job 1 grows the output buffer
    // beyond job 0's capacity, AND passes a clamped NaN blend weight.
    let batch = [
        NativeRetainedSkinJob {
            source_id: src_small,
            output_id: out_id,
            flags: SKIN_FLAG_SAME_NORMAL_MAT,
            max_bones: 4,
            bone_count: 0,
            blend_weight_count: 0,
            matrices: std::ptr::null(),
            normal_matrices: std::ptr::null(),
            fallback,
            normal_fallback: fallback,
            blend_weights: std::ptr::null(),
            out_bounds: &mut b0,
        },
        NativeRetainedSkinJob {
            source_id: src_large,
            output_id: out_id,
            flags: SKIN_FLAG_SAME_NORMAL_MAT | SKIN_FLAG_CLAMP_BLEND_WEIGHTS,
            max_bones: 4,
            bone_count: 0,
            blend_weight_count: 1,
            matrices: std::ptr::null(),
            normal_matrices: std::ptr::null(),
            fallback,
            normal_fallback: fallback,
            blend_weights: nan_weight.as_ptr(),
            out_bounds: &mut b1,
        },
    ];

    assert_eq!(ffi_skin_batch_retained(batch.as_ptr(), 2), 1);
    assert!((b0.min[0] - 1.0).abs() < 1e-5);
    assert!((b0.max[0] - 2.0).abs() < 1e-5);
    // Clamped NaN blend weight must yield finite base positions [3, 1, 0], NOT NaN!
    assert!((b1.min[0] - 3.0).abs() < 1e-5);
    assert!((b1.max[0] - 3.0).abs() < 1e-5);

    ffi_output_destroy(out_id);
    ffi_source_destroy(src_small);
    ffi_source_destroy(src_large);
}

#[cfg(target_arch = "aarch64")]
#[test]
fn neon_skin_fixed4_matches_portable_across_counts_and_edge_cases() {
    fn make_mat(seed: usize, scale: f32) -> [f32; 16] {
        let a = (seed as f32) * 0.37 + 0.2;
        let (s, c) = a.sin_cos();
        let tx = ((seed % 7) as f32 - 3.0) * 1.25;
        let ty = (((seed * 3) % 5) as f32 - 2.0) * 0.75;
        let tz = (((seed * 5) % 9) as f32 - 4.0) * 0.5;
        [
            c * scale,
            s * scale,
            0.0,
            0.0,
            -s * scale,
            c * scale,
            0.0,
            0.0,
            0.0,
            0.0,
            scale,
            0.0,
            tx,
            ty,
            tz,
            1.0,
        ]
    }

    fn assert_close(a: f32, b: f32, label: &str) {
        if a.is_nan() && b.is_nan() {
            return;
        }
        assert!(
            (a - b).abs() <= 1e-5,
            "{label}: neon={a} vs portable={b} (diff={})",
            (a - b).abs()
        );
    }

    let mats: Vec<[f32; 16]> = (0..16)
        .map(|i| make_mat(i, 1.0 + 0.05 * i as f32))
        .collect();
    let nmats: Vec<[f32; 16]> = (0..16)
        .map(|i| make_mat(i + 100, 1.0 / (1.0 + 0.05 * i as f32)))
        .collect();
    let fallback = make_mat(77, 1.0);
    let normal_fallback = make_mat(88, 0.9);

    for count in [0usize, 1, 3, 4, 7, 16, 1025] {
        let mut src_pos = Vec::with_capacity(count);
        let mut src_norm = Vec::with_capacity(count);
        let mut src_tan = Vec::with_capacity(count);
        let mut weights = Vec::with_capacity(count);

        for i in 0..count {
            let fi = i as f32;
            let pos = if count > 1 && i == count / 2 {
                // Exercise `(NaN, finite) -> finite` bounds semantics.
                [f32::NAN, -fi * 0.1, fi * 0.05]
            } else if count > 2 && i == count - 1 {
                // Exercise `(finite, NaN) -> NaN` bounds semantics on a trailing vertex.
                [(fi * 0.13).sin() * 3.0, f32::NAN, fi * 0.01 - 1.5]
            } else {
                [
                    (fi * 0.13).sin() * 3.0,
                    (fi * 0.29).cos() * 2.0,
                    fi * 0.01 - 1.5,
                ]
            };
            src_pos.push(pos);
            src_norm.push([(fi * 0.17).cos(), (fi * 0.17).sin(), 0.25]);
            src_tan.push([
                (fi * 0.23).sin(),
                0.0,
                (fi * 0.23).cos(),
                if i % 2 == 0 { 1.0 } else { -1.0 },
            ]);

            let w = match i % 8 {
                // Single-bone fast path (w0 == 1.0, others <= 0.0).
                0 => NativeBoneWeight {
                    weight0: 1.0,
                    weight1: 0.0,
                    weight2: -0.1,
                    weight3: 0.0,
                    bone_index0: (i % 16) as i32,
                    bone_index1: 0,
                    bone_index2: 0,
                    bone_index3: 0,
                },
                // 4-bone normalized blend.
                1 => NativeBoneWeight {
                    weight0: 0.4,
                    weight1: 0.3,
                    weight2: 0.2,
                    weight3: 0.1,
                    bone_index0: (i % 16) as i32,
                    bone_index1: ((i + 3) % 16) as i32,
                    bone_index2: ((i + 7) % 16) as i32,
                    bone_index3: ((i + 11) % 16) as i32,
                },
                // Sub-unit total (< 0.999) exercising division normalization.
                2 => NativeBoneWeight {
                    weight0: 0.25,
                    weight1: 0.35,
                    weight2: 0.0,
                    weight3: 0.0,
                    bone_index0: ((i + 1) % 16) as i32,
                    bone_index1: ((i + 5) % 16) as i32,
                    bone_index2: 0,
                    bone_index3: 0,
                },
                // Zero / negative / NaN weights -> fallback matrix.
                3 => NativeBoneWeight {
                    weight0: 0.0,
                    weight1: -0.5,
                    weight2: f32::NAN,
                    weight3: 0.0,
                    bone_index0: 0,
                    bone_index1: 1,
                    bone_index2: 2,
                    bone_index3: 3,
                },
                // Out-of-bounds / negative bone indices mixed with valid bone.
                4 => NativeBoneWeight {
                    weight0: 0.5,
                    weight1: 0.3,
                    weight2: 0.2,
                    weight3: 0.1,
                    bone_index0: 99,
                    bone_index1: -1,
                    bone_index2: ((i + 2) % 16) as i32,
                    bone_index3: ((i + 4) % 16) as i32,
                },
                // w0 == NaN with valid w1/w3.
                5 => NativeBoneWeight {
                    weight0: f32::NAN,
                    weight1: 0.6,
                    weight2: 0.0,
                    weight3: 0.4,
                    bone_index0: 0,
                    bone_index1: ((i + 6) % 16) as i32,
                    bone_index2: 0,
                    bone_index3: ((i + 9) % 16) as i32,
                },
                // 2-bone blend.
                6 => NativeBoneWeight {
                    weight0: 0.75,
                    weight1: 0.25,
                    weight2: 0.0,
                    weight3: 0.0,
                    bone_index0: ((i + 2) % 16) as i32,
                    bone_index1: ((i + 13) % 16) as i32,
                    bone_index2: 0,
                    bone_index3: 0,
                },
                // 3-bone blend with zero w0.
                _ => NativeBoneWeight {
                    weight0: 0.0,
                    weight1: 0.5,
                    weight2: 0.3,
                    weight3: 0.2,
                    bone_index0: 0,
                    bone_index1: ((i + 1) % 16) as i32,
                    bone_index2: ((i + 4) % 16) as i32,
                    bone_index3: ((i + 8) % 16) as i32,
                },
            };
            weights.push(w);
        }

        for same_nm in [true, false] {
            let mut port_pos = vec![[0.0f32; 3]; count];
            let mut port_norm = vec![[0.0f32; 3]; count];
            let mut port_tan = vec![[0.0f32; 4]; count];
            let mut neon_pos = vec![[0.0f32; 3]; count];
            let mut neon_norm = vec![[0.0f32; 3]; count];
            let mut neon_tan = vec![[0.0f32; 4]; count];

            let make_job =
                |dp: *mut [f32; 3], dn: *mut [f32; 3], dt: *mut [f32; 4]| NativeSkinJob {
                    vertex_count: count as u32,
                    flags: SKIN_FLAG_IS_SKINNED
                        | SKIN_FLAG_COMPUTE_BOUNDS
                        | if same_nm {
                            SKIN_FLAG_SAME_NORMAL_MAT
                        } else {
                            0
                        },
                    max_bones: 4,
                    bone_count: mats.len() as u32,
                    src_positions: src_pos.as_ptr(),
                    dst_positions: dp,
                    src_normals: src_norm.as_ptr(),
                    dst_normals: dn,
                    src_tangents: src_tan.as_ptr(),
                    dst_tangents: dt,
                    fixed_weights: weights.as_ptr(),
                    var_counts: std::ptr::null(),
                    var_counts_len: 0,
                    var_influences_len: 0,
                    var_offsets: std::ptr::null(),
                    var_influences: std::ptr::null(),
                    matrices: mats.as_ptr(),
                    normal_matrices: nmats.as_ptr(),
                    fallback,
                    normal_fallback,
                    blend_terms: std::ptr::null(),
                    blend_term_count: 0,
                    _pad: 0,
                    out_bounds: std::ptr::null_mut(),
                };

            let port_job = make_job(
                port_pos.as_mut_ptr(),
                port_norm.as_mut_ptr(),
                port_tan.as_mut_ptr(),
            );
            let neon_job = make_job(
                neon_pos.as_mut_ptr(),
                neon_norm.as_mut_ptr(),
                neon_tan.as_mut_ptr(),
            );

            let (port_bounds, neon_bounds) = if same_nm {
                unsafe {
                    (
                        skin_fixed4_portable::<true, true, true>(
                            &port_job,
                            src_pos.as_ptr(),
                            src_norm.as_ptr(),
                            src_tan.as_ptr(),
                            0,
                            count,
                        ),
                        neon::skin_fixed4::<true, true, true>(
                            &neon_job,
                            src_pos.as_ptr(),
                            src_norm.as_ptr(),
                            src_tan.as_ptr(),
                            0,
                            count,
                        ),
                    )
                }
            } else {
                unsafe {
                    (
                        skin_fixed4_portable::<true, true, false>(
                            &port_job,
                            src_pos.as_ptr(),
                            src_norm.as_ptr(),
                            src_tan.as_ptr(),
                            0,
                            count,
                        ),
                        neon::skin_fixed4::<true, true, false>(
                            &neon_job,
                            src_pos.as_ptr(),
                            src_norm.as_ptr(),
                            src_tan.as_ptr(),
                            0,
                            count,
                        ),
                    )
                }
            };

            for c in 0..3 {
                assert_close(neon_bounds.min[c], port_bounds.min[c], "bounds.min");
                assert_close(neon_bounds.max[c], port_bounds.max[c], "bounds.max");
            }
            for i in 0..count {
                for c in 0..3 {
                    assert_close(neon_pos[i][c], port_pos[i][c], "pos");
                    assert_close(neon_norm[i][c], port_norm[i][c], "norm");
                }
                for c in 0..4 {
                    assert_close(neon_tan[i][c], port_tan[i][c], "tan");
                }
            }

            // Also verify skin_fixed1, skin_fixed2, skin_variable, and transform_range.
            let (p1, n1) = if same_nm {
                unsafe {
                    (
                        skin_fixed1_portable::<true, true, true>(
                            &port_job,
                            src_pos.as_ptr(),
                            src_norm.as_ptr(),
                            src_tan.as_ptr(),
                            0,
                            count,
                        ),
                        neon::skin_fixed1::<true, true, true>(
                            &neon_job,
                            src_pos.as_ptr(),
                            src_norm.as_ptr(),
                            src_tan.as_ptr(),
                            0,
                            count,
                        ),
                    )
                }
            } else {
                unsafe {
                    (
                        skin_fixed1_portable::<true, true, false>(
                            &port_job,
                            src_pos.as_ptr(),
                            src_norm.as_ptr(),
                            src_tan.as_ptr(),
                            0,
                            count,
                        ),
                        neon::skin_fixed1::<true, true, false>(
                            &neon_job,
                            src_pos.as_ptr(),
                            src_norm.as_ptr(),
                            src_tan.as_ptr(),
                            0,
                            count,
                        ),
                    )
                }
            };
            for c in 0..3 {
                assert_close(n1.min[c], p1.min[c], "fixed1.min");
                assert_close(n1.max[c], p1.max[c], "fixed1.max");
            }
            for i in 0..count {
                for c in 0..3 {
                    assert_close(neon_pos[i][c], port_pos[i][c], "fixed1.pos");
                    assert_close(neon_norm[i][c], port_norm[i][c], "fixed1.norm");
                }
                for c in 0..4 {
                    assert_close(neon_tan[i][c], port_tan[i][c], "fixed1.tan");
                }
            }

            let (p2, n2) = if same_nm {
                unsafe {
                    (
                        skin_fixed2_portable::<true, true, true>(
                            &port_job,
                            src_pos.as_ptr(),
                            src_norm.as_ptr(),
                            src_tan.as_ptr(),
                            0,
                            count,
                        ),
                        neon::skin_fixed2::<true, true, true>(
                            &neon_job,
                            src_pos.as_ptr(),
                            src_norm.as_ptr(),
                            src_tan.as_ptr(),
                            0,
                            count,
                        ),
                    )
                }
            } else {
                unsafe {
                    (
                        skin_fixed2_portable::<true, true, false>(
                            &port_job,
                            src_pos.as_ptr(),
                            src_norm.as_ptr(),
                            src_tan.as_ptr(),
                            0,
                            count,
                        ),
                        neon::skin_fixed2::<true, true, false>(
                            &neon_job,
                            src_pos.as_ptr(),
                            src_norm.as_ptr(),
                            src_tan.as_ptr(),
                            0,
                            count,
                        ),
                    )
                }
            };
            for c in 0..3 {
                assert_close(n2.min[c], p2.min[c], "fixed2.min");
                assert_close(n2.max[c], p2.max[c], "fixed2.max");
            }
            for i in 0..count {
                for c in 0..3 {
                    assert_close(neon_pos[i][c], port_pos[i][c], "fixed2.pos");
                    assert_close(neon_norm[i][c], port_norm[i][c], "fixed2.norm");
                }
                for c in 0..4 {
                    assert_close(neon_tan[i][c], port_tan[i][c], "fixed2.tan");
                }
            }

            if same_nm {
                let (pt, nt) = unsafe {
                    (
                        transform_range_portable::<true, true>(
                            &mats[0],
                            src_pos.as_ptr(),
                            port_pos.as_mut_ptr(),
                            src_norm.as_ptr(),
                            port_norm.as_mut_ptr(),
                            src_tan.as_ptr(),
                            port_tan.as_mut_ptr(),
                            0,
                            count,
                        ),
                        neon::transform_range::<true, true>(
                            &mats[0],
                            src_pos.as_ptr(),
                            neon_pos.as_mut_ptr(),
                            src_norm.as_ptr(),
                            neon_norm.as_mut_ptr(),
                            src_tan.as_ptr(),
                            neon_tan.as_mut_ptr(),
                            0,
                            count,
                        ),
                    )
                };
                for c in 0..3 {
                    assert_close(nt.min[c], pt.min[c], "transform.min");
                    assert_close(nt.max[c], pt.max[c], "transform.max");
                }
                for i in 0..count {
                    for c in 0..3 {
                        assert_close(neon_pos[i][c], port_pos[i][c], "transform.pos");
                        assert_close(neon_norm[i][c], port_norm[i][c], "transform.norm");
                    }
                    for c in 0..4 {
                        assert_close(neon_tan[i][c], port_tan[i][c], "transform.tan");
                    }
                }
            }
        }
    }

    // Verify skin_variable across 0..5 influences, max_bones=1 override, negative offsets, and NaN weights.
    let count = 33usize;
    let src_pos: Vec<[f32; 3]> = (0..count)
        .map(|i| {
            [
                (i as f32 * 0.19).sin(),
                (i as f32 * 0.31).cos(),
                i as f32 * 0.05,
            ]
        })
        .collect();
    let src_norm: Vec<[f32; 3]> = vec![[0.0, 1.0, 0.0]; count];
    let src_tan: Vec<[f32; 4]> = vec![[1.0, 0.0, 0.0, -1.0]; count];
    let mut var_counts = Vec::with_capacity(count);
    let mut var_offsets = Vec::with_capacity(count);
    let mut var_influences = Vec::new();
    for i in 0..count {
        let k = (i % 6) as u8;
        var_counts.push(k);
        var_offsets.push(if i == 7 {
            -1
        } else {
            var_influences.len() as i32
        });
        for j in 0..k as usize {
            var_influences.push(NativeBoneWeight1 {
                weight: if i == 11 && j == 0 { f32::NAN } else { 0.25 },
                bone_index: ((i + j * 3) % 18) as i32,
            });
        }
    }
    for max_bones in [1u32, 4] {
        let mut port_pos = vec![[0.0f32; 3]; count];
        let mut port_norm = vec![[0.0f32; 3]; count];
        let mut port_tan = vec![[0.0f32; 4]; count];
        let mut neon_pos = vec![[0.0f32; 3]; count];
        let mut neon_norm = vec![[0.0f32; 3]; count];
        let mut neon_tan = vec![[0.0f32; 4]; count];
        let make_vjob = |dp: *mut [f32; 3], dn: *mut [f32; 3], dt: *mut [f32; 4]| NativeSkinJob {
            vertex_count: count as u32,
            flags: SKIN_FLAG_IS_SKINNED | SKIN_FLAG_VARIABLE_WEIGHTS | SKIN_FLAG_COMPUTE_BOUNDS,
            max_bones,
            bone_count: mats.len() as u32,
            src_positions: src_pos.as_ptr(),
            dst_positions: dp,
            src_normals: src_norm.as_ptr(),
            dst_normals: dn,
            src_tangents: src_tan.as_ptr(),
            dst_tangents: dt,
            fixed_weights: std::ptr::null(),
            var_counts: var_counts.as_ptr(),
            var_counts_len: var_counts.len() as u32,
            var_influences_len: var_influences.len() as u32,
            var_offsets: var_offsets.as_ptr(),
            var_influences: var_influences.as_ptr(),
            matrices: mats.as_ptr(),
            normal_matrices: nmats.as_ptr(),
            fallback,
            normal_fallback,
            blend_terms: std::ptr::null(),
            blend_term_count: 0,
            _pad: 0,
            out_bounds: std::ptr::null_mut(),
        };
        let pjob = make_vjob(
            port_pos.as_mut_ptr(),
            port_norm.as_mut_ptr(),
            port_tan.as_mut_ptr(),
        );
        let njob = make_vjob(
            neon_pos.as_mut_ptr(),
            neon_norm.as_mut_ptr(),
            neon_tan.as_mut_ptr(),
        );
        let (pv, nv) = unsafe {
            (
                skin_variable_portable::<true, true, false>(
                    &pjob,
                    src_pos.as_ptr(),
                    src_norm.as_ptr(),
                    src_tan.as_ptr(),
                    0,
                    count,
                ),
                neon::skin_variable::<true, true, false>(
                    &njob,
                    src_pos.as_ptr(),
                    src_norm.as_ptr(),
                    src_tan.as_ptr(),
                    0,
                    count,
                ),
            )
        };
        for c in 0..3 {
            assert_close(nv.min[c], pv.min[c], "var.min");
            assert_close(nv.max[c], pv.max[c], "var.max");
        }
        for i in 0..count {
            for c in 0..3 {
                assert_close(neon_pos[i][c], port_pos[i][c], "var.pos");
                assert_close(neon_norm[i][c], port_norm[i][c], "var.norm");
            }
            for c in 0..4 {
                assert_close(neon_tan[i][c], port_tan[i][c], "var.tan");
            }
        }
    }
}

#[cfg(target_arch = "aarch64")]
#[test]
#[ignore]
fn bench_neon_vs_portable_skin_fixed4() {
    const VERTS: usize = 32_768;
    const ITERS: usize = 400;

    let mats: Vec<[f32; 16]> = (0..64)
        .map(|i| {
            let a = i as f32 * 0.21;
            let (s, c) = a.sin_cos();
            [
                c,
                s,
                0.0,
                0.0,
                -s,
                c,
                0.0,
                0.0,
                0.0,
                0.0,
                1.0,
                0.0,
                (i % 8) as f32 * 0.5,
                (i / 8) as f32 * 0.25,
                -0.5,
                1.0,
            ]
        })
        .collect();
    let src_pos: Vec<[f32; 3]> = (0..VERTS)
        .map(|i| {
            [
                (i as f32 * 0.01).sin(),
                (i as f32 * 0.02).cos(),
                (i % 100) as f32 * 0.01,
            ]
        })
        .collect();
    let src_norm: Vec<[f32; 3]> = vec![[0.0, 1.0, 0.0]; VERTS];
    let src_tan: Vec<[f32; 4]> = vec![[1.0, 0.0, 0.0, 1.0]; VERTS];
    let weights: Vec<NativeBoneWeight> = (0..VERTS)
        .map(|i| NativeBoneWeight {
            weight0: 0.45,
            weight1: 0.30,
            weight2: 0.15,
            weight3: 0.10,
            bone_index0: (i % 64) as i32,
            bone_index1: ((i + 7) % 64) as i32,
            bone_index2: ((i + 19) % 64) as i32,
            bone_index3: ((i + 37) % 64) as i32,
        })
        .collect();
    let mut dst_pos = vec![[0.0f32; 3]; VERTS];
    let mut dst_norm = vec![[0.0f32; 3]; VERTS];
    let mut dst_tan = vec![[0.0f32; 4]; VERTS];
    let fallback = identity_mat();

    let job = NativeSkinJob {
        vertex_count: VERTS as u32,
        flags: SKIN_FLAG_IS_SKINNED | SKIN_FLAG_COMPUTE_BOUNDS | SKIN_FLAG_SAME_NORMAL_MAT,
        max_bones: 4,
        bone_count: mats.len() as u32,
        src_positions: src_pos.as_ptr(),
        dst_positions: dst_pos.as_mut_ptr(),
        src_normals: src_norm.as_ptr(),
        dst_normals: dst_norm.as_mut_ptr(),
        src_tangents: src_tan.as_ptr(),
        dst_tangents: dst_tan.as_mut_ptr(),
        fixed_weights: weights.as_ptr(),
        var_counts: std::ptr::null(),
        var_counts_len: 0,
        var_influences_len: 0,
        var_offsets: std::ptr::null(),
        var_influences: std::ptr::null(),
        matrices: mats.as_ptr(),
        normal_matrices: mats.as_ptr(),
        fallback,
        normal_fallback: fallback,
        blend_terms: std::ptr::null(),
        blend_term_count: 0,
        _pad: 0,
        out_bounds: std::ptr::null_mut(),
    };

    // Warmup
    for _ in 0..10 {
        std::hint::black_box(unsafe {
            skin_fixed4_portable::<true, true, true>(
                &job,
                src_pos.as_ptr(),
                src_norm.as_ptr(),
                src_tan.as_ptr(),
                0,
                VERTS,
            )
        });
        std::hint::black_box(unsafe {
            neon::skin_fixed4::<true, true, true>(
                &job,
                src_pos.as_ptr(),
                src_norm.as_ptr(),
                src_tan.as_ptr(),
                0,
                VERTS,
            )
        });
    }

    let t0 = std::time::Instant::now();
    for _ in 0..ITERS {
        std::hint::black_box(unsafe {
            skin_fixed4_portable::<true, true, true>(
                &job,
                src_pos.as_ptr(),
                src_norm.as_ptr(),
                src_tan.as_ptr(),
                0,
                VERTS,
            )
        });
    }
    let portable_s = t0.elapsed().as_secs_f64();

    let t1 = std::time::Instant::now();
    for _ in 0..ITERS {
        std::hint::black_box(unsafe {
            neon::skin_fixed4::<true, true, true>(
                &job,
                src_pos.as_ptr(),
                src_norm.as_ptr(),
                src_tan.as_ptr(),
                0,
                VERTS,
            )
        });
    }
    let neon_s = t1.elapsed().as_secs_f64();

    let total_verts = (VERTS * ITERS) as f64;
    eprintln!(
        "skin_fixed4 (pos+norm+tan, 4 bones): portable={:.2}ms ({:.1} Mv/s), neon={:.2}ms ({:.1} Mv/s), speedup={:.2}x",
        portable_s * 1e3,
        total_verts / portable_s / 1e6,
        neon_s * 1e3,
        total_verts / neon_s / 1e6,
        portable_s / neon_s,
    );
}

#[test]
fn recalculate_normals_handles_multi_submesh_base_vertex_degenerate_nan_oob_and_parallel_parity() {
    // 1. Multi-submesh with base_vertex, shared edge averaging, degenerate/zero-area face,
    //    NaN vertex, and out-of-bounds indices (negative and >= vertex_count).
    let positions = vec![
        [0.0_f32, 0.0, 0.0], // 0: triangle 0 (+Z normal: cross((1,0,0), (0,1,0)) = (0,0,1))
        [1.0, 0.0, 0.0],     // 1
        [0.0, 1.0, 0.0],     // 2
        [0.0, 0.0, 1.0],     // 3: submesh 1 with base_vertex=1 uses verts 1,2,3
        [5.0, 5.0, 5.0],     // 4: degenerate/coincident triangle (4,4,4) -> (0,0,0)
        [f32::NAN, 0.0, 0.0], // 5: NaN vertex -> normalizes to (0,0,0)
        [1.0, 1.0, 0.0],     // 6
        [2.0, 0.0, 0.0],     // 7
    ];
    let sub0 = [0i32, 1, 2, 4, 4, 4, -5, 0, 1, 0, 1, 99];
    // With base_vertex = 1: (0, 1, 2) -> (1, 2, 3), (4, 5, 6) -> (5, 6, 7) (has NaN at 5)
    let sub1 = [0i32, 1, 2, 4, 5, 6];

    let mut out = vec![[99.0_f32; 3]; positions.len()];
    let ok0 = unsafe {
        recalculate_normals_submesh(
            positions.len() as u32,
            positions.as_ptr(),
            sub0.as_ptr(),
            sub0.len() as u32,
            0,
            out.as_mut_ptr(),
            RECALC_NORMALS_FLAG_CLEAR,
        )
    };
    assert!(ok0);
    let ok1 = unsafe {
        recalculate_normals_submesh(
            positions.len() as u32,
            positions.as_ptr(),
            sub1.as_ptr(),
            sub1.len() as u32,
            1,
            out.as_mut_ptr(),
            RECALC_NORMALS_FLAG_NORMALIZE,
        )
    };
    assert!(ok1);

    // Vertex 0 only belongs to tri (0,1,2) -> (0, 0, 1)
    assert!((out[0][0]).abs() < 1e-6);
    assert!((out[0][1]).abs() < 1e-6);
    assert!((out[0][2] - 1.0).abs() < 1e-6);
    // Vertex 3 belongs to tri (1,2,3): cross((-1,1,0), (-1,0,1)) = (1, 1, 1) normalized
    let inv_sqrt3 = 1.0_f32 / 3.0_f32.sqrt();
    assert!((out[3][0] - inv_sqrt3).abs() < 1e-6);
    assert!((out[3][1] - inv_sqrt3).abs() < 1e-6);
    assert!((out[3][2] - inv_sqrt3).abs() < 1e-6);
    // Vertices 1 and 2 share both triangles -> (0,0,1) + (1,1,1) = (1,1,2) normalized
    let inv_sqrt6 = 1.0_f32 / 6.0_f32.sqrt();
    for &v in &[1usize, 2usize] {
        assert!((out[v][0] - inv_sqrt6).abs() < 1e-6);
        assert!((out[v][1] - inv_sqrt6).abs() < 1e-6);
        assert!((out[v][2] - 2.0 * inv_sqrt6).abs() < 1e-6);
    }
    // Degenerate vertex 4 and NaN-affected vertices 5, 6, 7 normalize to exact zero.
    assert_eq!(out[4], [0.0, 0.0, 0.0]);
    assert_eq!(out[5], [0.0, 0.0, 0.0]);
    assert_eq!(out[6], [0.0, 0.0, 0.0]);
    assert_eq!(out[7], [0.0, 0.0, 0.0]);

    // 2. Large mesh (>= PARALLEL_VERTEX_THRESHOLD) parallel vs single-thread bit-exact parity.
    let grid = 72usize; // 72 * 72 = 5184 vertices (> 4096 threshold)
    let mut big_pos = Vec::with_capacity(grid * grid);
    for y in 0..grid {
        for x in 0..grid {
            let fx = x as f32 * 0.1;
            let fy = y as f32 * 0.1;
            big_pos.push([fx, fy, (fx * 1.3).sin() * (fy * 0.9).cos()]);
        }
    }
    let mut big_idx = Vec::with_capacity((grid - 1) * (grid - 1) * 6);
    for y in 0..(grid - 1) {
        for x in 0..(grid - 1) {
            let i0 = (y * grid + x) as i32;
            let i1 = i0 + 1;
            let i2 = i0 + grid as i32;
            let i3 = i2 + 1;
            big_idx.extend_from_slice(&[i0, i1, i2, i1, i3, i2]);
        }
    }
    let mut out_par = vec![[0.0_f32; 3]; big_pos.len()];
    let mut out_seq = vec![[0.0_f32; 3]; big_pos.len()];
    assert!(unsafe {
        recalculate_normals_submesh(
            big_pos.len() as u32,
            big_pos.as_ptr(),
            big_idx.as_ptr(),
            big_idx.len() as u32,
            0,
            out_par.as_mut_ptr(),
            RECALC_NORMALS_FLAG_CLEAR | RECALC_NORMALS_FLAG_NORMALIZE,
        )
    });
    assert!(unsafe {
        recalculate_normals_submesh(
            big_pos.len() as u32,
            big_pos.as_ptr(),
            big_idx.as_ptr(),
            big_idx.len() as u32,
            0,
            out_seq.as_mut_ptr(),
            RECALC_NORMALS_FLAG_CLEAR
                | RECALC_NORMALS_FLAG_NORMALIZE
                | RECALC_NORMALS_FLAG_FORCE_SINGLE_THREAD,
        )
    });
    assert_eq!(
        out_par, out_seq,
        "parallel and single-thread normals must be bit-identical"
    );

    // 3. Aliasing (`positions == out_normals`) and null-pointer error paths must return false
    // without mutating `out_normals` even when `CLEAR` is requested.
    let mut alias_buf = vec![[1.0_f32, 2.0, 3.0]; 3];
    let tri_idx = [0i32, 1, 2];
    assert!(!unsafe {
        recalculate_normals_submesh(
            3,
            alias_buf.as_ptr(),
            tri_idx.as_ptr(),
            3,
            0,
            alias_buf.as_mut_ptr(),
            RECALC_NORMALS_FLAG_CLEAR | RECALC_NORMALS_FLAG_NORMALIZE,
        )
    });
    assert_eq!(
        alias_buf,
        vec![[1.0_f32, 2.0, 3.0]; 3],
        "aliasing error must not clear or mutate out_normals"
    );
    assert!(!unsafe {
        recalculate_normals_submesh(
            3,
            std::ptr::null(),
            tri_idx.as_ptr(),
            3,
            0,
            alias_buf.as_mut_ptr(),
            RECALC_NORMALS_FLAG_CLEAR,
        )
    });
    assert_eq!(
        alias_buf,
        vec![[1.0_f32, 2.0, 3.0]; 3],
        "null positions error must not clear out_normals"
    );
}

#[test]
fn recalculate_tangents_handles_multi_submesh_base_vertex_degenerate_nan_oob_fallback_and_parallel_parity()
 {
    // 1. Multi-submesh with base_vertex, +1 and -1 UV handedness, degenerate zero-UV face,
    //    zero-length normal, normal parallel to +X, NaN vertex, and OOB indices.
    let positions = vec![
        // Tri 0 (0,1,2): +Z normal, right-handed UVs -> tangent (+1, 0, 0, +1)
        [0.0_f32, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        // Tri 1 via base_vertex=3 (indices 0,1,2 -> verts 3,4,5): +Z normal, mirrored V -> handedness -1
        [0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        // Vert 6: untouched by any valid triangle, normal = (1, 0, 0) -> fallback perpendicular to +X
        [0.0, 0.0, 0.0],
        // Vert 7: degenerate zero-UV triangle (7,8,9), normal = (0, 0, 0) -> fallback (1, 0, 0, 1)
        [0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        // Vert 10: NaN position in triangle (10,11,12) -> fallback tangent
        [f32::NAN, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
    ];
    let normals = vec![
        [0.0_f32, 0.0, 1.0],
        [0.0, 0.0, 1.0],
        [0.0, 0.0, 1.0],
        [0.0, 0.0, 1.0],
        [0.0, 0.0, 1.0],
        [0.0, 0.0, 1.0],
        [1.0, 0.0, 0.0],
        [0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, 0.0, 1.0],
        [0.0, 0.0, 1.0],
        [0.0, 0.0, 1.0],
    ];
    let uvs = vec![
        // Tri 0: standard UV (du1=1, dv1=0; du2=0, dv2=1) -> det = +1, tan1=(1,0,0), tan2=(0,1,0), cross(N,T)=(0,1,0) -> dot>0 -> w=-1 or +1 matching Unity!
        // Note: Unity convention: w = dot(cross(n, t), tan2) < 0 ? -1 : 1.
        // Here cross((0,0,1), (1,0,0)) = (0,1,0), dot((0,1,0), (0,1,0)) = +1 >= 0 -> w = +1.
        [0.0_f32, 0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        // Tri 1: mirrored V (dv2 = -1) -> det = -1, tan1=(1,0,0), tan2=(0,-1,0), dot((0,1,0),(0,-1,0))=-1 < 0 -> w = -1.
        [0.0, 0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0, 0.0],
        [0.0, -1.0, 0.0, 0.0],
        [0.0, 0.0, 0.0, 0.0],
        // Degenerate zero-UV triangle (all identical UVs)
        [0.5, 0.5, 0.0, 0.0],
        [0.5, 0.5, 0.0, 0.0],
        [0.5, 0.5, 0.0, 0.0],
        // NaN triangle
        [0.0, 0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
    ];
    let sub0 = [0i32, 1, 2, 7, 8, 9, 10, 11, 12, -3, 0, 1, 0, 1, 999];
    let sub1 = [0i32, 1, 2]; // base_vertex = 3 -> verts 3, 4, 5

    let mut out = vec![[99.0_f32; 4]; positions.len()];
    assert!(unsafe {
        recalculate_tangents_submesh(
            positions.len() as u32,
            positions.as_ptr(),
            normals.as_ptr(),
            uvs.as_ptr(),
            sub0.as_ptr(),
            sub0.len() as u32,
            0,
            out.as_mut_ptr(),
            RECALC_NORMALS_FLAG_CLEAR,
        )
    });
    assert!(unsafe {
        recalculate_tangents_submesh(
            positions.len() as u32,
            positions.as_ptr(),
            normals.as_ptr(),
            uvs.as_ptr(),
            sub1.as_ptr(),
            sub1.len() as u32,
            3,
            out.as_mut_ptr(),
            RECALC_NORMALS_FLAG_NORMALIZE,
        )
    });

    for v in 0..3 {
        assert!((out[v][0] - 1.0).abs() < 1e-6);
        assert!(out[v][1].abs() < 1e-6);
        assert!(out[v][2].abs() < 1e-6);
        assert_eq!(out[v][3], 1.0);
    }
    for v in 3..6 {
        assert!((out[v][0] - 1.0).abs() < 1e-6);
        assert!(out[v][1].abs() < 1e-6);
        assert!(out[v][2].abs() < 1e-6);
        assert_eq!(out[v][3], -1.0);
    }
    // Vert 6: normal = (1,0,0), smallest component is y -> axis (0,1,0), cross((1,0,0),(0,1,0))=(0,0,1) -> w = +1
    assert!(out[6][0].abs() < 1e-6);
    assert!((out[6][1] - 1.0).abs() < 1e-6);
    assert!(out[6][2].abs() < 1e-6);
    assert_eq!(out[6][3], 1.0);
    // Vert 7: zero normal, smallest component is x -> axis (1,0,0), cross=(0,0,0) -> w = -1
    assert_eq!(out[7], [1.0, 0.0, 0.0, -1.0]);
    // Vert 10..12: NaN position -> finite fallback tangent, never NaN
    for v in 10..13 {
        assert!(
            out[v].iter().all(|x| x.is_finite()),
            "vert {v} tangent must be finite: {:?}",
            out[v]
        );
    }

    // 2. Large mesh (>= PARALLEL_VERTEX_THRESHOLD) parallel vs single-thread bit-exact parity.
    let grid = 72usize; // 5184 vertices (> 4096 threshold)
    let mut big_pos = Vec::with_capacity(grid * grid);
    let mut big_norm = Vec::with_capacity(grid * grid);
    let mut big_uv = Vec::with_capacity(grid * grid);
    for y in 0..grid {
        for x in 0..grid {
            let fx = x as f32 * 0.1;
            let fy = y as f32 * 0.1;
            big_pos.push([fx, fy, (fx * 1.3).sin() * (fy * 0.9).cos()]);
            let nx = -(fx * 1.3).cos() * 1.3 * (fy * 0.9).cos();
            let ny = (fx * 1.3).sin() * (fy * 0.9).sin() * 0.9;
            let nz = 1.0_f32;
            let inv = 1.0 / (nx * nx + ny * ny + nz * nz).sqrt();
            big_norm.push([nx * inv, ny * inv, nz * inv]);
            big_uv.push([
                x as f32 / (grid - 1) as f32,
                y as f32 / (grid - 1) as f32,
                0.0,
                0.0,
            ]);
        }
    }
    let mut big_idx = Vec::with_capacity((grid - 1) * (grid - 1) * 6);
    for y in 0..(grid - 1) {
        for x in 0..(grid - 1) {
            let i0 = (y * grid + x) as i32;
            let i1 = i0 + 1;
            let i2 = i0 + grid as i32;
            let i3 = i2 + 1;
            big_idx.extend_from_slice(&[i0, i1, i2, i1, i3, i2]);
        }
    }
    let mut out_par = vec![[0.0_f32; 4]; big_pos.len()];
    let mut out_seq = vec![[0.0_f32; 4]; big_pos.len()];
    assert!(unsafe {
        recalculate_tangents_submesh(
            big_pos.len() as u32,
            big_pos.as_ptr(),
            big_norm.as_ptr(),
            big_uv.as_ptr(),
            big_idx.as_ptr(),
            big_idx.len() as u32,
            0,
            out_par.as_mut_ptr(),
            RECALC_NORMALS_FLAG_CLEAR | RECALC_NORMALS_FLAG_NORMALIZE,
        )
    });
    assert!(unsafe {
        recalculate_tangents_submesh(
            big_pos.len() as u32,
            big_pos.as_ptr(),
            big_norm.as_ptr(),
            big_uv.as_ptr(),
            big_idx.as_ptr(),
            big_idx.len() as u32,
            0,
            out_seq.as_mut_ptr(),
            RECALC_NORMALS_FLAG_CLEAR
                | RECALC_NORMALS_FLAG_NORMALIZE
                | RECALC_NORMALS_FLAG_FORCE_SINGLE_THREAD,
        )
    });
    assert_eq!(
        out_par, out_seq,
        "parallel and single-thread tangents must be bit-identical"
    );

    // 3. Aliasing (`uv0 == out_tangents`) and null-pointer error paths must return false
    // without mutating `out_tangents`.
    let mut alias_uv = vec![[1.0_f32, 2.0, 3.0, 4.0]; 3];
    let p3 = [[0.0_f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
    let n3 = [[0.0_f32, 0.0, 1.0]; 3];
    let tri_idx = [0i32, 1, 2];
    assert!(!unsafe {
        recalculate_tangents_submesh(
            3,
            p3.as_ptr(),
            n3.as_ptr(),
            alias_uv.as_ptr(),
            tri_idx.as_ptr(),
            3,
            0,
            alias_uv.as_mut_ptr(),
            RECALC_NORMALS_FLAG_CLEAR | RECALC_NORMALS_FLAG_NORMALIZE,
        )
    });
    assert_eq!(alias_uv, vec![[1.0_f32, 2.0, 3.0, 4.0]; 3]);
    assert!(!unsafe {
        recalculate_tangents_submesh(
            3,
            p3.as_ptr(),
            std::ptr::null(),
            alias_uv.as_ptr(),
            tri_idx.as_ptr(),
            3,
            0,
            alias_uv.as_mut_ptr(),
            RECALC_NORMALS_FLAG_CLEAR | RECALC_NORMALS_FLAG_NORMALIZE,
        )
    });
    assert!(!unsafe {
        recalculate_tangents_submesh(
            3,
            std::ptr::null(),
            n3.as_ptr(),
            alias_uv.as_ptr(),
            tri_idx.as_ptr(),
            3,
            0,
            alias_uv.as_mut_ptr(),
            RECALC_NORMALS_FLAG_CLEAR,
        )
    });
}

#[test]
fn retained_deformed_snapshot_double_buffers_recycles_and_survives_output_destroy() {
    let _guard = super::retained::test_global_lock();
    let positions = [[1.0_f32, 2.0, 3.0], [4.0, 5.0, 6.0]];
    let src_desc = NativeSkinSourceDesc {
        vertex_count: positions.len() as u32,
        flags: 0,
        positions: positions.as_ptr(),
        normals: std::ptr::null(),
        tangents: std::ptr::null(),
        fixed_weights: std::ptr::null(),
        fixed_weights_len: 0,
        var_counts: std::ptr::null(),
        var_counts_len: 0,
        var_offsets: std::ptr::null(),
        var_offsets_len: 0,
        var_influences: std::ptr::null(),
        var_influences_len: 0,
        blend_shape_count: 0,
        blend_shape_frame_counts: std::ptr::null(),
        blend_frames: std::ptr::null(),
        blend_frame_total: 0,
    };

    let src_id = ffi_source_upsert(0, &src_desc);
    let out_id = ffi_output_create();
    assert_ne!(src_id, 0);
    assert_ne!(out_id, 0);

    let make_translate = |tx: f32| -> [f32; 16] {
        [
            1.0, 0.0, 0.0, 0.0, //
            0.0, 1.0, 0.0, 0.0, //
            0.0, 0.0, 1.0, 0.0, //
            tx, 0.0, 0.0, 1.0,
        ]
    };

    let run_frame = |tx: f32| {
        let mat = make_translate(tx);
        let mut bounds = NativeSkinBounds::default();
        let job = NativeRetainedSkinJob {
            source_id: src_id,
            output_id: out_id,
            flags: SKIN_FLAG_IS_SKINNED | SKIN_FLAG_SAME_NORMAL_MAT,
            max_bones: 4,
            bone_count: 0,
            blend_weight_count: 0,
            matrices: std::ptr::null(),
            normal_matrices: std::ptr::null(),
            fallback: mat,
            normal_fallback: identity_mat(),
            blend_weights: std::ptr::null(),
            out_bounds: &mut bounds,
        };
        assert_eq!(ffi_skin_batch_retained(&job, 1), 1);
        snapshot_deformed_output(out_id).expect("snapshot after retained skinning")
    };

    // Frame 1: capture snapshot and keep it alive (simulating render-thread upload in flight).
    let snap1 = run_frame(10.0);
    let snap1_ptr = snap1.positions.as_ptr();
    assert_eq!(snap1.positions, vec![[11.0, 2.0, 3.0], [14.0, 5.0, 6.0]]);

    // Frame 2 while Frame 1 is still referenced: must double-buffer and never mutate snap1.
    let snap2 = run_frame(20.0);
    assert_ne!(
        snap2.positions.as_ptr(),
        snap1_ptr,
        "Frame 2 must write into a distinct backing buffer while Frame 1 snapshot is in flight"
    );
    assert_eq!(snap1.positions, vec![[11.0, 2.0, 3.0], [14.0, 5.0, 6.0]]);
    assert_eq!(snap2.positions, vec![[21.0, 2.0, 3.0], [24.0, 5.0, 6.0]]);

    // Render thread finishes Frame 1 -> drops snap1; Frame 3 while Frame 2 is still referenced
    // must recycle snap1's backing buffer without reallocating.
    drop(snap1);
    let snap3 = run_frame(30.0);
    assert_eq!(
        snap3.positions.as_ptr(),
        snap1_ptr,
        "Frame 3 should recycle the released Frame 1 buffer instead of reallocating"
    );
    assert_eq!(snap2.positions, vec![[21.0, 2.0, 3.0], [24.0, 5.0, 6.0]]);
    assert_eq!(snap3.positions, vec![[31.0, 2.0, 3.0], [34.0, 5.0, 6.0]]);

    // Destroying the output removes it from the store while in-flight snapshots remain valid.
    ffi_output_destroy(out_id);
    assert!(snapshot_deformed_output(out_id).is_none());
    assert_eq!(snap2.positions, vec![[21.0, 2.0, 3.0], [24.0, 5.0, 6.0]]);
    assert_eq!(snap3.positions, vec![[31.0, 2.0, 3.0], [34.0, 5.0, 6.0]]);

    ffi_source_destroy(src_id);
}
