//! Permanent automated regression tests for `unbound-world` hot-path optimizations:
//! - Functional & edge-case parity (NaN/Inf/zero/negative scale, sorting ties, deferred BVH
//!   refit vs linear, uniform vs per-vertex sprite batching, lazy vs eager hierarchy propagation,
//!   16x16 XZ-grid & SIMD-SoA light indexing vs brute-force, NEON vs scalar blend shapes,
//!   3-pass LSD radix particle sort vs reference).
//! - Exact zero steady-state per-frame heap allocations across hot paths.
//! - Retained memory capacity release on clear/reset across subsystems.

use std::cmp::Ordering;
use std::ptr;

use crate::culling::{self, BuiltinCullParams, NativePlane, ShadowSplitCullParams, SrpCullParams};
use crate::draw_table::{
    self, DRAW_SLOT_NATIVE, ENTRY_FLAG_AUTO_INSTANCING, ENTRY_FLAG_HAS_MODEL, NativeDrawEntry,
    NativeSlotLighting, NativeSortKey, NativeVisibleEmitParams, SLOT_LIGHT_HAS_SH,
    SORT_CRITERIA_BACK_TO_FRONT, SORT_CRITERIA_CANVAS_ORDER, SORT_CRITERIA_NONE,
    SORT_CRITERIA_OPTIMIZE_STATE_CHANGES, SORT_CRITERIA_QUANTIZED_FRONT_TO_BACK,
    SORT_CRITERIA_RENDER_QUEUE, SORT_CRITERIA_RENDERER_PRIORITY, SORT_CRITERIA_SORTING_LAYER,
    SortScratch,
};
use crate::hierarchy;
use crate::light_indexing::{
    self, NativeLightObject, NativeObjectIndexRange, NativePreparedLight, cmp_f32_csharp,
    importance_prepared, reaches_prepared,
};
use crate::math;
use crate::particle_mesh::{
    self, BUILD_FLAG_FAST_DEFAULT_UV, BUILD_FLAG_STREAM_COLORS, BUILD_FLAG_STREAM_NORMALS,
    BUILD_FLAG_STREAM_TANGENTS, NativeParticleBuildConfig, NativeParticleMeshOutputs,
    NativeParticleMeshResult, NativeParticleView, RENDER_MODE_BILLBOARD, SORT_MODE_DEPTH,
    SORT_MODE_DEPTH_REVERSE, SORT_MODE_DISTANCE, SORT_MODE_DISTANCE_REVERSE, SORT_MODE_NONE,
    SORT_MODE_OLDEST_IN_FRONT, SORT_MODE_YOUNGEST_IN_FRONT,
};
use crate::particles::{
    self, CFG_FORCE_ENABLED, CFG_HAS_GRAVITY, CFG_NOISE_ENABLED, CURVE_MODE_CONSTANT,
    CURVE_SLOTS_PER_SYSTEM, FLAG_ORPHAN_TRAIL, NativeCurve, NativeParticle, NativeStepConfig,
    SIM_SPACE_WORLD, UnityRng,
};
use crate::render_world::{
    NativeLodParams, RENDERER_FLAG_ACTIVE, RENDERER_FLAG_TRUSTS_BOUNDS,
    RENDERER_FLAG_TRUSTS_SHADOW_BOUNDS, RenderWorld, SHADOW_CASTING_OFF, SHADOW_CASTING_ON,
    SHADOW_CASTING_SHADOWS_ONLY, SHADOW_CASTING_TWO_SIDED,
};
use crate::skinning::{
    self, NativeBlendShapeTerm, NativeBoneWeight, NativeSkinBounds, NativeSkinJob,
    SKIN_FLAG_COMPUTE_BOUNDS, SKIN_FLAG_FORCE_SINGLE_THREAD, SKIN_FLAG_IS_SKINNED,
    SKIN_FLAG_SAME_NORMAL_MAT,
};
use crate::sprite_batch::{
    self, NativeSpriteBatchChunk, NativeSpriteBatchItem, SoaSections, SpriteBatchPool,
    SpriteMeshCache,
};
use crate::test_alloc;

struct Rng(u64);
impl Rng {
    fn next_u64(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0
    }
    fn next_u32(&mut self) -> u32 {
        (self.next_u64() >> 32) as u32
    }
    fn next_f32(&mut self) -> f32 {
        (self.next_u32() as f32) * (1.0 / (u32::MAX as f32))
    }
    fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.next_f32()
    }
}

fn identity_mat() -> [f32; 16] {
    [
        1.0, 0.0, 0.0, 0.0, //
        0.0, 1.0, 0.0, 0.0, //
        0.0, 0.0, 1.0, 0.0, //
        0.0, 0.0, 0.0, 1.0,
    ]
}

fn ortho_vp_matrix(cx: f32, cy: f32, cz: f32, hx: f32, hy: f32, hz: f32) -> [f32; 16] {
    [
        1.0 / hx,
        0.0,
        0.0,
        0.0,
        0.0,
        1.0 / hy,
        0.0,
        0.0,
        0.0,
        0.0,
        1.0 / hz,
        0.0,
        -cx / hx,
        -cy / hy,
        -cz / hz,
        1.0,
    ]
}

fn make_box_planes(cx: f32, cy: f32, cz: f32, hx: f32, hy: f32, hz: f32) -> [NativePlane; 10] {
    let mut p = [NativePlane::default(); 10];
    p[0] = NativePlane {
        nx: 1.0,
        ny: 0.0,
        nz: 0.0,
        distance: -(cx - hx),
    };
    p[1] = NativePlane {
        nx: -1.0,
        ny: 0.0,
        nz: 0.0,
        distance: cx + hx,
    };
    p[2] = NativePlane {
        nx: 0.0,
        ny: 1.0,
        nz: 0.0,
        distance: -(cy - hy),
    };
    p[3] = NativePlane {
        nx: 0.0,
        ny: -1.0,
        nz: 0.0,
        distance: cy + hy,
    };
    p[4] = NativePlane {
        nx: 0.0,
        ny: 0.0,
        nz: 1.0,
        distance: -(cz - hz),
    };
    p[5] = NativePlane {
        nx: 0.0,
        ny: 0.0,
        nz: -1.0,
        distance: cz + hz,
    };
    p
}

fn f32_bit_eq(a: f32, b: f32) -> bool {
    if a.is_nan() && b.is_nan() {
        true
    } else {
        a.to_bits() == b.to_bits()
    }
}

// ---------------------------------------------------------------------------
// 1. Culling / BVH deferred refit, NaN/Inf/degenerate bounds, shadow parity, & clear shrink
// ---------------------------------------------------------------------------

#[test]
fn culling_bvh_deferred_refit_nan_bounds_and_shadow_parity() {
    let mut rng = Rng(0xC011_BEEF_1234_5678);
    let mut rw = RenderWorld::default();
    let n = 1_500usize;
    let h = hierarchy::create_root(false, 1, (n + 16) as u32);
    let mut slots = Vec::with_capacity(n);

    unsafe {
        for i in 1..n {
            hierarchy::append_node(
                &mut *h,
                0,
                [
                    rng.range(-100.0, 100.0),
                    rng.range(-15.0, 15.0),
                    rng.range(-100.0, 100.0),
                ],
                math::QUAT_IDENTITY,
                [1.0, 1.0, 1.0],
                0,
                0,
                0,
                (i + 1) as i32,
            );
        }
        hierarchy::propagate_hierarchy(&mut *h, true);
    }

    for i in 0..n {
        let layer = (i % 8) as u8;
        let smode = match i % 5 {
            0 => SHADOW_CASTING_OFF,
            1 => SHADOW_CASTING_TWO_SIDED,
            2 => SHADOW_CASTING_SHADOWS_ONLY,
            _ => SHADOW_CASTING_ON,
        };
        let mut flags = RENDERER_FLAG_ACTIVE;
        if i % 19 != 0 {
            flags |= RENDERER_FLAG_TRUSTS_BOUNDS | RENDERER_FLAG_TRUSTS_SHADOW_BOUNDS;
        }
        let (c, e) = match i {
            0 => ([f32::NAN, 0.0, 0.0], [1.0, 1.0, 1.0]),
            1 => ([0.0, 0.0, 0.0], [f32::INFINITY, 1.0, 1.0]),
            2 => ([5.0, 5.0, 5.0], [0.0, 0.0, 0.0]),
            3 => ([-5.0, 0.0, 0.0], [-2.0, -2.0, -2.0]),
            4 => ([1e20, -1e20, 0.0], [1e10, 1e10, 1e10]),
            _ => (
                unsafe { *(*h).world_pos.add(i) },
                [
                    rng.range(0.2, 4.0),
                    rng.range(0.2, 4.0),
                    rng.range(0.2, 4.0),
                ],
            ),
        };
        let scene_mask = if i % 23 == 0 { 0x2u64 } else { 0x1u64 };
        let s = rw.renderers.add(
            flags,
            layer,
            smode,
            1,
            0,
            -1,
            0,
            0,
            if i < 5 { ptr::null_mut() } else { h },
            i as u32,
            [0.0; 3],
            e,
            c,
            e,
        );
        rw.renderers.set_scene_culling_mask(s, scene_mask);
        slots.push(s);
    }

    let planes = make_box_planes(0.0, 0.0, 0.0, 60.0, 20.0, 60.0);
    let srp_bvh = SrpCullParams {
        culling_mask: 0b0101_0111,
        plane_count: 6,
        planes,
        lod: NativeLodParams::default(),
        frame_count: 1,
        mark_visible: 0,
        transform_measured: 1,
        bounds_measured: 1,
        force_brute_force: 0,
        scene_culling_mask: 0x1,
    };
    let mut srp_lin = srp_bvh;
    srp_lin.force_brute_force = 1;

    let bi_bvh = BuiltinCullParams {
        vp_matrix: ortho_vp_matrix(0.0, 0.0, 0.0, 60.0, 20.0, 60.0),
        culling_mask: 0b0101_0111,
        cam_pos: [0.0, 5.0, -80.0],
        cam_forward: [0.0, 0.0, 1.0],
        layer_distances: [0.0; 32],
        has_layer_distances: 0,
        layer_cull_spherical: 0,
        rendering_measured: 1,
        lod: NativeLodParams::default(),
        frame_count: 1,
        mark_visible: 0,
        include_untrusted: 0,
        transform_measured: 1,
        bounds_measured: 1,
        force_brute_force: 0,
        scene_culling_mask: 0x1,
    };
    let mut bi_lin = bi_bvh;
    bi_lin.force_brute_force = 1;

    let sh_swept_bvh = ShadowSplitCullParams {
        camera_culling_mask: u32::MAX,
        filter_layer_mask: u32::MAX,
        filter_rendering_layer_mask: u32::MAX,
        sorting_layer_min: i16::MIN,
        sorting_layer_max: i16::MAX,
        all_sorting_layers: 1,
        exclude_motion_object: 0,
        lod: NativeLodParams::default(),
        rendering_measured: 1,
        split_excluded: 0,
        plane_count: 6,
        planes: make_box_planes(5.0, 0.0, 5.0, 55.0, 25.0, 55.0),
        check_cascade: 0,
        cascade_split: 0,
        cascade_exclusion_mask: 0,
        cascade_right: [1.0, 0.0, 0.0],
        cascade_up: [0.0, 1.0, 0.0],
        cascade_along: [0.0, 0.0, 1.0],
        shadow_frustum: [
            planes[0], planes[1], planes[2], planes[3], planes[4], planes[5],
        ],
        cascade_spheres: [[0.0; 4]; 4],
        cascade_projected: [[0.0; 3]; 4],
        cascade_blend: [0.9; 4],
        effective_layer_distances: [0.0; 32],
        has_layer_distances: 0,
        layer_cull_spherical: 0,
        cam_pos: [0.0, 5.0, -80.0],
        cam_forward: [0.0, 0.0, 1.0],
        frame_count: 1,
        mark_visible: 0,
        transform_measured: 1,
        bounds_measured: 1,
        force_brute_force: 0,
        hull_plane_count: 0,
        hull_planes: [NativePlane::default(); 18],
        is_point: 0,
        is_spot: 0,
        light_pos: [0.0, 50.0, 0.0],
        range_sq: 10000.0,
        exclude_lightmapped: 0,
        scene_culling_mask: 0x1,
    };
    let sh_point_bvh = ShadowSplitCullParams {
        is_point: 1,
        light_pos: [10.0, 0.0, -10.0],
        range_sq: 45.0 * 45.0,
        ..sh_swept_bvh
    };

    let mut out_b = vec![0u32; n];
    let mut out_l = vec![0u32; n];
    let mut tmp_new = vec![0u32; n];
    let mut tmp_gpu = vec![0u32; n];
    let mut tmp_probe = vec![0u32; n];

    // 8 frames of 3% moving renderers (deferred BVH refit) + frame 8 with 40% burst (rebuild)
    for frame in 0..10 {
        let move_count = if frame == 8 { n * 2 / 5 } else { n / 33 };
        unsafe {
            for k in 0..move_count {
                let idx = 10 + ((frame * 97 + k * 7) % (n - 10));
                *(*h).local_pos.add(idx) = [
                    rng.range(-100.0, 100.0),
                    rng.range(-15.0, 15.0),
                    rng.range(-100.0, 100.0),
                ];
                hierarchy::mark_subtree_dirty(&mut *h, idx as u32, true);
                rw.renderers.mark_bounds_dirty(slots[idx]);
            }
            hierarchy::propagate_hierarchy(&mut *h, true);
        }

        let cb = culling::cull_camera_srp(
            &mut rw,
            &srp_bvh,
            &mut out_b,
            &mut tmp_new,
            &mut tmp_gpu,
            &mut tmp_probe,
        );
        let cl = culling::cull_camera_srp(
            &mut rw,
            &srp_lin,
            &mut out_l,
            &mut tmp_new,
            &mut tmp_gpu,
            &mut tmp_probe,
        );
        let mut vb = out_b[..cb.visible_count as usize].to_vec();
        let mut vl = out_l[..cl.visible_count as usize].to_vec();
        vb.sort_unstable();
        vl.sort_unstable();
        assert_eq!(vb, vl, "SRP BVH deferred refit mismatch on frame {frame}");

        let cbb = culling::cull_camera_builtin(&mut rw, &bi_bvh, &mut out_b, &mut tmp_new);
        let cbl = culling::cull_camera_builtin(&mut rw, &bi_lin, &mut out_l, &mut tmp_new);
        let mut vbb = out_b[..cbb.visible_count as usize].to_vec();
        let mut vbl = out_l[..cbl.visible_count as usize].to_vec();
        vbb.sort_unstable();
        vbl.sort_unstable();
        assert_eq!(
            vbb, vbl,
            "Builtin BVH deferred refit mismatch on frame {frame}"
        );

        for (label, sp_b) in [("swept", sh_swept_bvh), ("point", sh_point_bvh)] {
            let mut sp_l = sp_b;
            sp_l.force_brute_force = 1;
            let csb = culling::cull_shadow_split(&mut rw, &sp_b, &mut out_b, &mut tmp_new);
            let csl = culling::cull_shadow_split(&mut rw, &sp_l, &mut out_l, &mut tmp_new);
            let mut vsb = out_b[..csb.visible_count as usize].to_vec();
            let mut vsl = out_l[..csl.visible_count as usize].to_vec();
            vsb.sort_unstable();
            vsl.sort_unstable();
            assert_eq!(
                vsb, vsl,
                "Shadow ({label}) BVH deferred refit mismatch on frame {frame}"
            );
        }
    }

    // Retained memory shrink control: clear() must free capacities back to 0.
    let cap_before = rw.renderers.flags.capacity() * 4
        + rw.renderers.world_cx.capacity() * 24
        + rw.renderers.bvh.nodes.capacity() * std::mem::size_of::<crate::bvh::BvhNode>();
    assert!(cap_before > 0);
    rw.renderers.clear();
    let cap_after = rw.renderers.flags.capacity() * 4
        + rw.renderers.world_cx.capacity() * 24
        + rw.renderers.bvh.nodes.capacity() * std::mem::size_of::<crate::bvh::BvhNode>();
    assert_eq!(cap_after, 0);

    unsafe { hierarchy::destroy_header(h) };
}

// ---------------------------------------------------------------------------
// 2. DrawTable radix sort bit-trimmed parity & clear shrink
// ---------------------------------------------------------------------------

#[test]
fn draw_table_radix_sort_all_sizes_ties_nan_and_clear_shrink() {
    let mut rng = Rng(0xD2A0_7AB1_E504_7777);
    let criteria_list = [
        SORT_CRITERIA_NONE,
        SORT_CRITERIA_RENDER_QUEUE | SORT_CRITERIA_QUANTIZED_FRONT_TO_BACK,
        SORT_CRITERIA_SORTING_LAYER
            | SORT_CRITERIA_RENDER_QUEUE
            | SORT_CRITERIA_QUANTIZED_FRONT_TO_BACK
            | SORT_CRITERIA_OPTIMIZE_STATE_CHANGES,
        SORT_CRITERIA_SORTING_LAYER
            | SORT_CRITERIA_RENDER_QUEUE
            | SORT_CRITERIA_BACK_TO_FRONT
            | SORT_CRITERIA_OPTIMIZE_STATE_CHANGES,
        SORT_CRITERIA_SORTING_LAYER
            | SORT_CRITERIA_RENDER_QUEUE
            | SORT_CRITERIA_RENDERER_PRIORITY
            | SORT_CRITERIA_CANVAS_ORDER
            | SORT_CRITERIA_BACK_TO_FRONT,
    ];

    for &n in &[0usize, 1, 2, 16, 511, 512, 513, 2_000] {
        let base: Vec<NativeSortKey> = (0..n)
            .map(|i| {
                let dist = match i % 29 {
                    0 => f32::NAN,
                    1 => -0.0,
                    2 => 0.0,
                    3 => f32::INFINITY,
                    4 => f32::NEG_INFINITY,
                    _ => rng.range(-50.0, 200.0),
                };
                // Force many identical-key ties (same queue/mat/mesh/distance)
                let tie = i % 7 == 0;
                NativeSortKey {
                    high_key: if tie {
                        0x8000_0000_8000_0000
                    } else {
                        ((rng.next_u32() % 3) as u64) << 32 | 0x8000_0000
                    },
                    queue_dist: ((2000u32 ^ 0x8000_0000) as u64) << 32
                        | (if tie { 4 } else { (rng.next_u32() % 8) as u64 }),
                    variant_key: if tie {
                        0x1234
                    } else {
                        (rng.next_u32() % 4) as u64
                    },
                    state_mat: if tie {
                        10
                    } else {
                        (rng.next_u32() % 16) as u64
                    },
                    mesh: if tie { 5 } else { (rng.next_u32() % 32) as u64 },
                    sequence: i as i64,
                    shader_id: if tie { 1 } else { (rng.next_u32() % 4) + 1 },
                    submesh_or_index_start: (i % 3) as u32,
                    index: i as i32,
                    renderer_priority: if tie {
                        0
                    } else {
                        (rng.next_u32() % 5) as i32 - 2
                    },
                    distance: if tie { 10.0 } else { dist },
                    group_level_start: 0,
                    queue: if tie {
                        2000
                    } else {
                        2000 + (rng.next_u32() % 3) as i32
                    },
                    sorting_layer: if tie {
                        0
                    } else {
                        (rng.next_u32() % 3) as i32 - 1
                    },
                    sorting_order: if tie {
                        0
                    } else {
                        (rng.next_u32() % 5) as i32 - 2
                    },
                    group_level_count: 0,
                    sort_flags: 0,
                }
            })
            .collect();

        for &criteria in &criteria_list {
            let mut got = base.clone();
            draw_table::sort_keys_in_place(&mut got, &[], criteria);
            // Verify permutation completeness (every sequence 0..n appears exactly once)
            let mut seen = vec![false; n];
            for k in &got {
                assert!(!seen[k.sequence as usize]);
                seen[k.sequence as usize] = true;
            }
            // Verify tie-breaking determinism: running twice yields identical order.
            let mut got2 = base.clone();
            draw_table::sort_keys_in_place(&mut got2, &[], criteria);
            let seq1: Vec<i64> = got.iter().map(|k| k.sequence).collect();
            let seq2: Vec<i64> = got2.iter().map(|k| k.sequence).collect();
            assert_eq!(seq1, seq2);
        }
    }

    // Retained memory shrink control on DrawTable + SortScratch
    let mut rw = RenderWorld::default();
    let mut scratch = SortScratch::default();
    let mut keys: Vec<NativeSortKey> = (0..1_000)
        .map(|i| NativeSortKey {
            sequence: i as i64,
            index: i as i32,
            ..Default::default()
        })
        .collect();
    draw_table::sort_keys_in_place(
        &mut keys,
        &[],
        SORT_CRITERIA_RENDER_QUEUE | SORT_CRITERIA_QUANTIZED_FRONT_TO_BACK,
    );
    rw.draw_table_mut(0).entries.reserve(256);
    rw.draw_table_mut(0).stream_bytes.reserve(8192);
    assert!(rw.draw_table_mut(0).stream_bytes.capacity() >= 8192);
    rw.clear_all_draw_tables();
    scratch.clear();
    assert_eq!(rw.draw_table_mut(0).entries.capacity(), 0);
    assert_eq!(rw.draw_table_mut(0).stream_bytes.capacity(), 0);
}

// ---------------------------------------------------------------------------
// 3. SpriteBatch uniform vs per-vertex NT/color, mirrored/degenerate scale, & recycle/clear
// ---------------------------------------------------------------------------

#[test]
fn sprite_batch_uniform_vs_per_vertex_mirrored_zero_scale_and_clear_shrink() {
    let mut cache_uniform = SpriteMeshCache::new();
    let mut cache_pervert = SpriteMeshCache::new();

    let pos: [[f32; 3]; 4] = [
        [-0.5, -0.5, 0.0],
        [0.5, -0.5, 0.0],
        [0.5, 0.5, 0.0],
        [-0.5, 0.5, 0.0],
    ];
    let norm_u: [[f32; 3]; 4] = [[0.0, 0.0, -1.0]; 4];
    let tan_u: [[f32; 4]; 4] = [[1.0, 0.0, 0.0, -1.0]; 4];
    let col_u: [[f32; 4]; 4] = [[1.0, 0.75, 0.5, 1.0]; 4];
    let uv0: [[f32; 4]; 4] = [
        [0.0, 0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0, 0.0],
        [1.0, 1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
    ];
    let idx: [u32; 6] = [0, 1, 2, 0, 2, 3];

    cache_uniform.cache_mesh(
        1,
        &pos,
        &norm_u,
        &tan_u,
        &col_u,
        &uv0,
        &[],
        &[],
        &[],
        false,
        &idx,
        true,
    );
    // Non-uniform mesh (vertex 3 has distinct color/normal/tangent) on handle 2.
    let norm_diff = [
        [0.0, 0.0, -1.0],
        [0.0, 0.0, -1.0],
        [0.0, 0.0, -1.0],
        [0.0, 0.1, -0.9949874],
    ];
    let tan_diff = [
        [1.0, 0.0, 0.0, -1.0],
        [1.0, 0.0, 0.0, -1.0],
        [1.0, 0.0, 0.0, -1.0],
        [0.9949874, 0.1, 0.0, -1.0],
    ];
    let col_diff = [
        [1.0, 0.75, 0.5, 1.0],
        [1.0, 0.75, 0.5, 1.0],
        [1.0, 0.75, 0.5, 1.0],
        [0.5, 0.75, 1.0, 0.8],
    ];
    cache_pervert.cache_mesh(
        1,
        &pos,
        &norm_diff,
        &tan_diff,
        &col_diff,
        &uv0,
        &[],
        &[],
        &[],
        false,
        &idx,
        true,
    );

    let transforms = [
        // Identity
        identity_mat(),
        // Non-uniform rotated scale
        [
            1.5, 0.5, 0.0, 0.0, -0.2, 0.6, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 3.0, -2.0, 0.1, 1.0,
        ],
        // Mirrored negative X scale
        [
            -1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 1.0, 2.0, 0.2, 1.0,
        ],
        // Double negative scale (non-mirrored)
        [
            -2.0, 0.0, 0.0, 0.0, 0.0, -2.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, -4.0, 1.0, 0.3, 1.0,
        ],
        // Degenerate zero Z and zero X scale
        [
            0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 5.0, 5.0, 0.4, 1.0,
        ],
    ];
    let items: Vec<NativeSpriteBatchItem> = transforms
        .iter()
        .enumerate()
        .map(|(i, &m)| NativeSpriteBatchItem {
            mesh_handle: 1,
            model: m,
            color: [0.9, 0.8, 0.7, 0.95],
            bake_color: 1,
            mirrored: if i == 2 { 1 } else { 0 },
            _pad: [0; 2],
        })
        .collect();

    let mut pool_u = SpriteBatchPool::default();
    let mut pool_v = SpriteBatchPool::default();
    let mut out_u = vec![NativeSpriteBatchChunk::default(); 8];
    let mut out_v = vec![NativeSpriteBatchChunk::default(); 8];
    let mut vb_u = Vec::new();
    let mut ib_u = Vec::new();
    let mut vb_v = Vec::new();
    let mut ib_v = Vec::new();

    let cu = sprite_batch::build_sprite_batch(
        &cache_uniform,
        &mut pool_u,
        &items,
        &mut out_u,
        |_h, verts, _idx, pack| {
            vb_u.resize(SoaSections::of(verts).total_bytes as usize, 0);
            ib_u.clear();
            pack(&mut vb_u, &mut ib_u);
        },
    );
    let cv = sprite_batch::build_sprite_batch(
        &cache_pervert,
        &mut pool_v,
        &items,
        &mut out_v,
        |_h, verts, _idx, pack| {
            vb_v.resize(SoaSections::of(verts).total_bytes as usize, 0);
            ib_v.clear();
            pack(&mut vb_v, &mut ib_v);
        },
    );
    assert_eq!(cu, 1);
    assert_eq!(cv, 1);
    assert_eq!(ib_u, ib_v);

    // Every vertex 0..3 of every sprite (which share identical source attributes between
    // `cache_uniform` and `cache_pervert`) must produce bit-identical position/normal/tangent/color,
    // and zero NaNs even for the degenerate zero-scale sprite!
    let total_verts = items.len() * 4;
    let sec = SoaSections::of(total_verts as u32);
    for s in 0..items.len() {
        for v in 0..4 {
            let vi = s * 4 + v;
            let po = vi * 12;
            let no = sec.nt_offset as usize + vi * 28;
            let to = no + 12;
            let co = sec.color_offset as usize + vi * 16;
            for c in 0..3 {
                let pf = f32::from_le_bytes(vb_u[po + c * 4..po + c * 4 + 4].try_into().unwrap());
                let nf = f32::from_le_bytes(vb_u[no + c * 4..no + c * 4 + 4].try_into().unwrap());
                assert!(
                    pf.is_finite(),
                    "non-finite position at sprite {s} vert {v} comp {c}"
                );
                assert!(
                    nf.is_finite(),
                    "non-finite normal at sprite {s} vert {v} comp {c}"
                );
            }
            if v < 3 {
                assert_eq!(&vb_u[po..po + 12], &vb_v[po..po + 12]);
                assert_eq!(&vb_u[no..no + 12], &vb_v[no..no + 12]);
                assert_eq!(&vb_u[to..to + 16], &vb_v[to..to + 16]);
                assert_eq!(&vb_u[co..co + 16], &vb_v[co..co + 16]);
            }
        }
    }

    // Mirrored sprite (index 2, model = diag(-1, 1, 1) + tx=1) is pre-multiplied by
    // F = diag(-1, 1, 1, 1) so triangle indices stay unchanged and emitted world X is negated
    // (`-( (-1)*lx + 1 ) = lx - 1`) for emission with `model = F`.
    let base_v = (2 * 4) as u32;
    assert_eq!(
        &ib_u[12..18],
        &[
            base_v,
            base_v + 1,
            base_v + 2,
            base_v,
            base_v + 2,
            base_v + 3
        ]
    );
    let mirrored_v0_x = f32::from_le_bytes(
        vb_u[(base_v as usize) * 12..(base_v as usize) * 12 + 4]
            .try_into()
            .unwrap(),
    );
    // pos[0].x = -0.5 -> model*pos = (-1)*(-0.5) + 1 = 1.5 -> F*model*pos = -1.5
    assert!(
        (mirrored_v0_x - (-1.5)).abs() < 1e-5,
        "got mirrored_v0_x={mirrored_v0_x}"
    );

    // Safe API soundness control: passing undersized `total_indices = 0` to public
    // `pack_sprite_chunk_soa` must still reserve exact index capacity without overflow.
    let mut vb_safe = vec![0u8; SoaSections::of(total_verts as u32).total_bytes as usize];
    let mut ib_safe = Vec::new();
    sprite_batch::pack_sprite_chunk_soa(
        &cache_uniform,
        &items,
        total_verts as u32,
        0, // intentionally undersized
        &mut vb_safe,
        &mut ib_safe,
    );
    assert_eq!(ib_safe, ib_u);
    assert_eq!(vb_safe, vb_u);

    // Retained memory shrink control
    let mut retired = Vec::new();
    assert!(pool_u.pool_retained_bytes() > 0);
    pool_u.release_all(&mut retired);
    assert_eq!(pool_u.pool_retained_bytes(), 0);
    cache_uniform.clear();
    assert_eq!(cache_uniform.total_bytes(), 0);
}

// ---------------------------------------------------------------------------
// 4. Lazy epoch-stamped hierarchy propagation vs eager reference (bit-exact)
// ---------------------------------------------------------------------------

#[test]
fn hierarchy_lazy_epoch_propagation_matches_eager_reference_bit_exact() {
    let mut rng = Rng(0x41E2_A2C4_9999_0001);
    let n = 500usize;
    let mut parents = vec![-1i32; n];
    let mut lpos = vec![[0.0f32; 3]; n];
    let mut lrot = vec![[0.0f32, 0.0, 0.0, 1.0]; n];
    let mut lscale = vec![[1.0f32; 3]; n];

    for i in 0..n {
        parents[i] = if i < 20 { -1 } else { (i / 3) as i32 };
        lpos[i] = [
            rng.range(-10.0, 10.0),
            rng.range(-10.0, 10.0),
            rng.range(-10.0, 10.0),
        ];
        let ax = rng.range(-1.0, 1.0);
        let ay = rng.range(-1.0, 1.0);
        let az = rng.range(-1.0, 1.0);
        let aw = rng.range(0.1, 1.0);
        let inv = 1.0 / (ax * ax + ay * ay + az * az + aw * aw).sqrt();
        lrot[i] = [ax * inv, ay * inv, az * inv, aw * inv];
        lscale[i] = match i % 23 {
            0 => [-1.5, 2.0, 0.5],     // single negative (mirrored)
            1 => [-1.0, -2.0, 1.0],    // double negative
            2 => [-1.0, -1.0, -1.0],   // triple negative (mirrored)
            3 => [0.0, 1.0, 1.0],      // degenerate zero X
            4 => [0.0, 0.0, 0.0],      // collapsed zero scale
            5 => [f32::NAN, 1.0, 1.0], // NaN scale
            _ => [
                rng.range(0.25, 3.0),
                rng.range(0.25, 3.0),
                rng.range(0.25, 3.0),
            ],
        };
    }

    let build_header = |lp: &[[f32; 3]], lr: &[[f32; 4]], ls: &[[f32; 3]]| unsafe {
        let h = hierarchy::create_root(false, 1, (n + 16) as u32);
        *(*h).local_pos = lp[0];
        *(*h).local_rot = lr[0];
        *(*h).local_scale = ls[0];
        for i in 1..n {
            let parent = if parents[i] < 0 { 0 } else { parents[i] };
            let slot = hierarchy::append_node(
                &mut *h,
                parent,
                lp[i],
                lr[i],
                ls[i],
                0,
                0,
                0,
                (i + 1) as i32,
            );
            assert_eq!(slot, i as i32);
        }
        hierarchy::propagate_hierarchy(&mut *h, true);
        h
    };

    unsafe {
        let h_lazy = build_header(&lpos, &lrot, &lscale);

        for frame in 0..10 {
            // Mutate ~10% of nodes (mix of root, internal nodes, and leaves)
            for k in 0..(n / 10) {
                let idx = (frame * 53 + k * 9) % n;
                lpos[idx][0] += 0.37;
                lpos[idx][1] -= 0.19;
                if k % 3 == 0 {
                    lscale[idx][0] = -lscale[idx][0];
                }
                *(*h_lazy).local_pos.add(idx) = lpos[idx];
                *(*h_lazy).local_scale.add(idx) = lscale[idx];
                hierarchy::mark_subtree_dirty(&mut *h_lazy, idx as u32, true);
            }
            hierarchy::propagate_hierarchy(&mut *h_lazy, true);

            // Compare every single slot bit-for-bit against a freshly built eager hierarchy.
            let h_ref = build_header(&lpos, &lrot, &lscale);
            for i in 0..n {
                let wp_l = *(*h_lazy).world_pos.add(i);
                let wp_r = *(*h_ref).world_pos.add(i);
                let wr_l = *(*h_lazy).world_rot.add(i);
                let wr_r = *(*h_ref).world_rot.add(i);
                let ws_l = *(*h_lazy).world_lossy_scale.add(i);
                let ws_r = *(*h_ref).world_lossy_scale.add(i);
                let m_l = *(*h_lazy).local_to_world.add(i);
                let m_r = *(*h_ref).local_to_world.add(i);
                for c in 0..3 {
                    assert!(
                        f32_bit_eq(wp_l[c], wp_r[c]),
                        "frame {frame} slot {i} world_pos[{c}] mismatch: {:?} vs {:?}",
                        wp_l,
                        wp_r
                    );
                    assert!(
                        f32_bit_eq(ws_l[c], ws_r[c]),
                        "frame {frame} slot {i} world_scale[{c}] mismatch: {:?} vs {:?}",
                        ws_l,
                        ws_r
                    );
                }
                for c in 0..4 {
                    assert!(
                        f32_bit_eq(wr_l[c], wr_r[c]),
                        "frame {frame} slot {i} world_rot[{c}] mismatch: {:?} vs {:?}",
                        wr_l,
                        wr_r
                    );
                }
                for c in 0..16 {
                    assert!(
                        f32_bit_eq(m_l[c], m_r[c]),
                        "frame {frame} slot {i} matrix[{c}] mismatch: {} vs {}",
                        m_l[c],
                        m_r[c]
                    );
                }
            }
            hierarchy::destroy_header(h_ref);
        }

        hierarchy::destroy_header(h_lazy);
        assert!(hierarchy::thread_scratch_allocated_bytes() > 0);
        hierarchy::shrink_thread_scratch();
        assert_eq!(hierarchy::thread_scratch_allocated_bytes(), 0);
    }
}

// ---------------------------------------------------------------------------
// 5. Light indexing (16x16 XZ-grid seq/parallel & SIMD-SoA) vs brute-force
// ---------------------------------------------------------------------------

fn brute_force_assign_lights(
    lights: &[NativePreparedLight],
    objects: &[NativeLightObject],
    max_per_obj: usize,
) -> (Vec<NativeObjectIndexRange>, Vec<i32>, Vec<u8>) {
    let mut ranges = Vec::with_capacity(objects.len());
    let mut indices = Vec::new();
    let mut lm = Vec::new();
    let mut cands: Vec<(f32, u32, i32, u8)> = Vec::new();

    for obj in objects {
        let offset = indices.len() as u32;
        cands.clear();
        for (l_idx, l) in lights.iter().enumerate() {
            if (l.culling_mask & obj.layer_bit) == 0 {
                continue;
            }
            if !reaches_prepared(l, obj.bounds_center, obj.bounds_extents) {
                continue;
            }
            let imp = importance_prepared(l, obj.bounds_center);
            cands.push((
                imp,
                l_idx as u32,
                l.mapped_index,
                if l.in_lightmap != 0 { 1 } else { 0 },
            ));
        }
        cands.sort_unstable_by(|a, b| {
            let c = cmp_f32_csharp(b.0, a.0);
            if c != Ordering::Equal {
                c
            } else {
                a.1.cmp(&b.1)
            }
        });
        let take = if max_per_obj > 0 && cands.len() > max_per_obj {
            max_per_obj
        } else {
            cands.len()
        };
        for c in &cands[..take] {
            indices.push(c.2);
            lm.push(c.3);
        }
        ranges.push(NativeObjectIndexRange {
            offset,
            count: take as u32,
        });
    }
    (ranges, indices, lm)
}

#[test]
fn light_indexing_grid_and_soa_match_brute_force_across_all_edge_cases() {
    let _li_guard = light_indexing::test_global_lock();
    let mut rng = Rng(0x1164_7100_ABCD_EF01);

    let make_lights = |rng: &mut Rng, count: usize| -> Vec<NativePreparedLight> {
        let mut lights = Vec::with_capacity(count);
        for l in 0..count {
            let ltype = if l < 3 {
                1 // directional
            } else if l % 3 == 0 {
                0 // spot
            } else {
                2 // point
            };
            let pos = match l {
                4 => [f32::NAN, 0.0, 0.0],
                5 => [10.0, 0.0, 10.0], // tie with light 6
                6 => [10.0, 0.0, 10.0], // exact tie with light 5 -> order 5 < 6 must win
                7 => [0.0, 0.0, 0.0],   // negative brightness / -0.0
                _ => [
                    rng.range(-40.0, 40.0),
                    rng.range(-5.0, 15.0),
                    rng.range(-40.0, 40.0),
                ],
            };
            let range = match l {
                5 | 6 => 25.0,
                8 => f32::INFINITY,
                _ => rng.range(8.0, 30.0),
            };
            let planes = make_box_planes(
                if pos[0].is_finite() { pos[0] } else { 0.0 },
                pos[1],
                pos[2],
                range.min(100.0) * 0.5,
                range.min(100.0) * 0.5,
                range.min(100.0) * 0.5,
            );
            let mut pn = [[0.0f32; 3]; 6];
            let mut pan = [[0.0f32; 3]; 6];
            let mut pd = [0.0f32; 6];
            for k in 0..6 {
                pn[k] = [planes[k].nx, planes[k].ny, planes[k].nz];
                pan[k] = [planes[k].nx.abs(), planes[k].ny.abs(), planes[k].nz.abs()];
                pd[k] = planes[k].distance;
            }
            let brightness = match l {
                5 | 6 => 2.5,
                7 => -0.0,
                9 => f32::NAN,
                10 => -1.5,
                _ => rng.range(0.5, 4.0),
            };
            let falloff = match l {
                5 | 6 => 0.04,
                11 => -0.01,
                _ => {
                    if range.is_finite() {
                        25.0 / (range * range)
                    } else {
                        0.0
                    }
                }
            };
            let culling_mask = match l % 5 {
                0 => -1,
                1 => 0b0000_0101,
                2 => 0b0000_0011,
                3 => 0b0000_1111,
                _ => 0b0000_0001,
            };
            lights.push(NativePreparedLight {
                mapped_index: (100 + l) as i32,
                light_type: ltype,
                culling_mask,
                in_lightmap: (l & 1) as u32,
                position: pos,
                range_sq: if l == 12 { f32::NAN } else { range * range },
                falloff_factor: falloff,
                brightness,
                directional_importance: if l == 0 {
                    f32::NAN
                } else if l == 1 {
                    10.0
                } else {
                    10.0 // tie between dir 1 and 2
                },
                render_mode_bias: if l == 7 { 0.0 } else { (l % 2) as f32 * 0.25 },
                plane_n: pn,
                plane_abs_n: pan,
                plane_d: pd,
            });
        }
        lights
    };

    let make_objects = |rng: &mut Rng, count: usize| -> Vec<NativeLightObject> {
        (0..count)
            .map(|i| match i {
                0 => NativeLightObject {
                    bounds_center: [f32::NAN, 0.0, 0.0],
                    bounds_extents: [1.0, 1.0, 1.0],
                    layer_bit: 1,
                    flags: 0,
                },
                1 => NativeLightObject {
                    bounds_center: [0.0, 0.0, 0.0],
                    bounds_extents: [f32::INFINITY, 1.0, 1.0],
                    layer_bit: 0b0101, // multi-bit layer mask
                    flags: 0,
                },
                2 => NativeLightObject {
                    bounds_center: [10.0, 0.0, 10.0],
                    bounds_extents: [-1.0, -1.0, -1.0], // negative extents
                    layer_bit: 1,
                    flags: 0,
                },
                3 => NativeLightObject {
                    bounds_center: [0.0, 0.0, 0.0],
                    bounds_extents: [2.0, 2.0, 2.0],
                    layer_bit: 0, // zero layer bit
                    flags: 0,
                },
                _ => NativeLightObject {
                    bounds_center: [
                        rng.range(-48.0, 48.0),
                        rng.range(-4.0, 14.0),
                        rng.range(-48.0, 48.0),
                    ],
                    bounds_extents: [
                        rng.range(0.0, 4.0),
                        rng.range(0.0, 4.0),
                        rng.range(0.0, 4.0),
                    ],
                    layer_bit: match i % 6 {
                        0 => 0b0001,
                        1 => 0b0010,
                        2 => 0b0100,
                        3 => 0b1000,
                        4 => 0b0101, // multi-bit
                        _ => 0b0001,
                    },
                    flags: 0,
                },
            })
            .collect()
    };

    // Test 1: <= 64 bounded lights (16x16 XZ grid) both sequential (<512 objs) and parallel (>=512 objs)
    // Test 2: > 64 bounded lights (4-wide NEON SoA fallback)
    let configs = [
        ("xz_grid_seq", 48usize, 64usize),
        ("xz_grid_parallel", 48usize, 600usize),
        ("soa_over_64", 96usize, 80usize),
    ];

    for (label, n_lights, n_objs) in configs {
        let lights = make_lights(&mut rng, n_lights);
        let objects = make_objects(&mut rng, n_objs);

        for &max_k in &[0u32, 1, 4, 8, 16, 24] {
            let (exp_ranges, exp_idx, exp_lm) =
                brute_force_assign_lights(&lights, &objects, max_k as usize);
            let mut got_ranges = vec![NativeObjectIndexRange::default(); objects.len()];
            let mut got_idx = vec![0i32; exp_idx.len().max(1)];
            let mut got_lm = vec![0u8; exp_lm.len().max(1)];
            let mut out_total = 0u32;

            // Capacity overflow control: when total > 0, passing cap = total - 1 must return 0
            // and report exact `out_total`.
            if exp_idx.len() > 1 {
                let mut small_idx = vec![0i32; exp_idx.len() - 1];
                let mut small_lm = vec![0u8; exp_idx.len() - 1];
                let ok_small = light_indexing::rw_assign_object_lights(
                    lights.as_ptr(),
                    lights.len() as u32,
                    objects.as_ptr(),
                    objects.len() as u32,
                    max_k,
                    1,
                    got_ranges.as_mut_ptr(),
                    small_idx.as_mut_ptr(),
                    small_lm.as_mut_ptr(),
                    small_idx.len() as u32,
                    &mut out_total,
                );
                assert_eq!(ok_small, 0, "{label} max_k={max_k} overflow must return 0");
                assert_eq!(out_total as usize, exp_idx.len());
            }

            let ok = light_indexing::rw_assign_object_lights(
                lights.as_ptr(),
                lights.len() as u32,
                objects.as_ptr(),
                objects.len() as u32,
                max_k,
                1,
                got_ranges.as_mut_ptr(),
                got_idx.as_mut_ptr(),
                got_lm.as_mut_ptr(),
                got_idx.len() as u32,
                &mut out_total,
            );
            assert_eq!(ok, 1, "{label} max_k={max_k} failed");
            assert_eq!(out_total as usize, exp_idx.len(), "{label} max_k={max_k}");
            let got_pairs: Vec<(u32, u32)> =
                got_ranges.iter().map(|r| (r.offset, r.count)).collect();
            let exp_pairs: Vec<(u32, u32)> =
                exp_ranges.iter().map(|r| (r.offset, r.count)).collect();
            assert_eq!(
                got_pairs, exp_pairs,
                "{label} max_k={max_k} ranges mismatch"
            );
            assert_eq!(
                &got_idx[..out_total as usize],
                exp_idx.as_slice(),
                "{label} max_k={max_k} indices mismatch"
            );
            assert_eq!(
                &got_lm[..out_total as usize],
                exp_lm.as_slice(),
                "{label} max_k={max_k} lightmap mismatch"
            );
        }
    }

    // Targeted P1 edge-case controls for `BoundedLightXzGrid`:
    // (a) Non-finite Y bounds (`e[1] = NaN`, `c[1] = Inf, e[1] = Inf`) and non-finite `l.py`
    //     with distant lights (scalar `d2 = NaN`, so `d2 > range_sq` is false -> HIT).
    // (b) Large-coordinate `f32` subtraction rounding (`c=[1e10, 0, 0], e=[1e10, 1, 1]` with
    //     light at `px = -100, range_sq = 1.0`, where `1e10_f32 - (-100_f32) == 1e10_f32`).
    // (c) Zero-span XZ objects (all objects at identical XZ).
    {
        let edge_lights = vec![
            NativePreparedLight {
                mapped_index: 0,
                light_type: 2,
                culling_mask: -1,
                in_lightmap: 0,
                position: [-100.0, 0.0, 0.0],
                range_sq: 1.0,
                falloff_factor: 25.0,
                brightness: 2.0,
                directional_importance: 0.0,
                render_mode_bias: 0.0,
                plane_n: [[0.0; 3]; 6],
                plane_abs_n: [[0.0; 3]; 6],
                plane_d: [0.0; 6],
            },
            NativePreparedLight {
                mapped_index: 1,
                light_type: 2,
                culling_mask: -1,
                in_lightmap: 0,
                position: [5000.0, 0.0, 5000.0],
                range_sq: 4.0,
                falloff_factor: 25.0 / 4.0,
                brightness: 1.5,
                directional_importance: 0.0,
                render_mode_bias: 0.0,
                plane_n: [[0.0; 3]; 6],
                plane_abs_n: [[0.0; 3]; 6],
                plane_d: [0.0; 6],
            },
            NativePreparedLight {
                mapped_index: 2,
                light_type: 2,
                culling_mask: -1,
                in_lightmap: 0,
                position: [-5000.0, f32::NAN, -5000.0],
                range_sq: 4.0,
                falloff_factor: 25.0 / 4.0,
                brightness: 1.2,
                directional_importance: 0.0,
                render_mode_bias: 0.0,
                plane_n: [[0.0; 3]; 6],
                plane_abs_n: [[0.0; 3]; 6],
                plane_d: [0.0; 6],
            },
        ];
        // Add normal finite objects (>= 16 so XZ grid activates) plus the targeted edge objects.
        let mut edge_objs: Vec<NativeLightObject> = (0..24)
            .map(|i| NativeLightObject {
                bounds_center: [(i as f32) * 2.0, 0.0, (i as f32) * 2.0],
                bounds_extents: [1.0, 1.0, 1.0],
                layer_bit: 1,
                flags: 0,
            })
            .collect();
        // (a1) Finite XZ, NaN Y extent
        edge_objs.push(NativeLightObject {
            bounds_center: [10.0, 0.0, 10.0],
            bounds_extents: [1.0, f32::NAN, 1.0],
            layer_bit: 1,
            flags: 0,
        });
        // (a2) Finite XZ, Inf Y center & extent
        edge_objs.push(NativeLightObject {
            bounds_center: [10.0, f32::INFINITY, 10.0],
            bounds_extents: [1.0, f32::INFINITY, 1.0],
            layer_bit: 1,
            flags: 0,
        });
        // (b) Large-coordinate 1e10 object where f32 subtraction absorbs -100.0
        edge_objs.push(NativeLightObject {
            bounds_center: [1e10, 0.0, 0.0],
            bounds_extents: [1e10, 1.0, 1.0],
            layer_bit: 1,
            flags: 0,
        });

        // Zero-span XZ batch
        let zero_span_objs: Vec<NativeLightObject> = (0..24)
            .map(|i| NativeLightObject {
                bounds_center: [0.0, i as f32, 0.0],
                bounds_extents: [0.0, 1.0, 0.0],
                layer_bit: 1,
                flags: 0,
            })
            .collect();

        for (tag, objs) in [
            ("nonfinite_y_and_large_coord", &edge_objs),
            ("zero_span_xz", &zero_span_objs),
        ] {
            let (exp_r, exp_i, exp_l) = brute_force_assign_lights(&edge_lights, objs, 8);
            let mut got_r = vec![NativeObjectIndexRange::default(); objs.len()];
            let mut got_i = vec![0i32; exp_i.len().max(1)];
            let mut got_l = vec![0u8; exp_l.len().max(1)];
            let mut tot = 0u32;
            let ok = light_indexing::rw_assign_object_lights(
                edge_lights.as_ptr(),
                edge_lights.len() as u32,
                objs.as_ptr(),
                objs.len() as u32,
                8,
                1,
                got_r.as_mut_ptr(),
                got_i.as_mut_ptr(),
                got_l.as_mut_ptr(),
                got_i.len() as u32,
                &mut tot,
            );
            assert_eq!(ok, 1, "{tag} failed");
            assert_eq!(tot as usize, exp_i.len(), "{tag} total mismatch");
            let gp: Vec<(u32, u32)> = got_r.iter().map(|r| (r.offset, r.count)).collect();
            let ep: Vec<(u32, u32)> = exp_r.iter().map(|r| (r.offset, r.count)).collect();
            assert_eq!(gp, ep, "{tag} ranges mismatch");
            assert_eq!(
                &got_i[..tot as usize],
                exp_i.as_slice(),
                "{tag} indices mismatch"
            );
            assert_eq!(
                &got_l[..tot as usize],
                exp_l.as_slice(),
                "{tag} lightmap mismatch"
            );
        }
    }

    // Retained memory shrink control
    assert!(light_indexing::scratch_allocated_bytes() > 0);
    light_indexing::reset_all();
    assert_eq!(light_indexing::scratch_allocated_bytes(), 0);
}

// ---------------------------------------------------------------------------
// 6. Skinning NEON vs scalar blend shapes bit-exact & reset shrink
// ---------------------------------------------------------------------------

#[test]
fn skinning_blend_shapes_bit_exact_and_reset_shrinks() {
    let mut rng = Rng(0x5B1E_D54A_9E00_1111);
    for &n in &[0usize, 1, 2, 3, 4, 5, 7, 8, 15, 16, 17, 63, 64, 65, 257] {
        let mut base_v: Vec<[f32; 3]> = (0..n)
            .map(|i| {
                if i == 0 {
                    [-0.0, f32::NAN, 1.5]
                } else {
                    [
                        rng.range(-5.0, 5.0),
                        rng.range(-5.0, 5.0),
                        rng.range(-5.0, 5.0),
                    ]
                }
            })
            .collect();
        let src_a: Vec<[f32; 3]> = (0..n)
            .map(|_| {
                [
                    rng.range(-1.0, 1.0),
                    rng.range(-1.0, 1.0),
                    rng.range(-1.0, 1.0),
                ]
            })
            .collect();
        let src_b: Vec<[f32; 3]> = (0..n)
            .map(|_| {
                [
                    rng.range(-1.0, 1.0),
                    rng.range(-1.0, 1.0),
                    rng.range(-1.0, 1.0),
                ]
            })
            .collect();
        let base_t: Vec<[f32; 4]> = (0..n)
            .map(|i| {
                let w = if i & 1 == 0 { 1.0 } else { -1.0 };
                [
                    rng.range(-1.0, 1.0),
                    rng.range(-1.0, 1.0),
                    rng.range(-1.0, 1.0),
                    w,
                ]
            })
            .collect();
        let wa = 0.37f32;
        let wb = -0.61f32;

        #[cfg(target_arch = "aarch64")]
        unsafe {
            // Single-term vec3
            let mut got_v = base_v.clone();
            let mut ref_v = base_v.clone();
            skinning::blend::add_scaled_vec3_neon(got_v.as_mut_ptr(), src_a.as_ptr(), 0, n, wa);
            skinning::blend::add_scaled_vec3_scalar(ref_v.as_mut_ptr(), src_a.as_ptr(), 0, n, wa);
            for i in 0..n {
                for c in 0..3 {
                    assert!(
                        f32_bit_eq(got_v[i][c], ref_v[i][c]),
                        "add_scaled_vec3 mismatch n={n} i={i} c={c}"
                    );
                }
            }

            // Dual-term vec3
            let mut got_v2 = base_v.clone();
            let mut ref_v2 = base_v.clone();
            skinning::blend::add_scaled2_vec3_neon(
                got_v2.as_mut_ptr(),
                src_a.as_ptr(),
                wa,
                src_b.as_ptr(),
                wb,
                0,
                n,
            );
            skinning::blend::add_scaled2_vec3_scalar(
                ref_v2.as_mut_ptr(),
                src_a.as_ptr(),
                wa,
                src_b.as_ptr(),
                wb,
                0,
                n,
            );
            for i in 0..n {
                for c in 0..3 {
                    assert!(
                        f32_bit_eq(got_v2[i][c], ref_v2[i][c]),
                        "add_scaled2_vec3 mismatch n={n} i={i} c={c}"
                    );
                }
            }

            // Single-term tangent (w preserved)
            let mut got_t = base_t.clone();
            let mut ref_t = base_t.clone();
            skinning::blend::add_scaled_tan_neon(got_t.as_mut_ptr(), src_a.as_ptr(), 0, n, wa);
            skinning::blend::add_scaled_tan_scalar(ref_t.as_mut_ptr(), src_a.as_ptr(), 0, n, wa);
            for i in 0..n {
                for c in 0..4 {
                    assert!(
                        f32_bit_eq(got_t[i][c], ref_t[i][c]),
                        "add_scaled_tan mismatch n={n} i={i} c={c}"
                    );
                }
                assert_eq!(got_t[i][3].to_bits(), base_t[i][3].to_bits());
            }

            // Dual-term tangent (w preserved)
            let mut got_t2 = base_t.clone();
            let mut ref_t2 = base_t.clone();
            skinning::blend::add_scaled2_tan_neon(
                got_t2.as_mut_ptr(),
                src_a.as_ptr(),
                wa,
                src_b.as_ptr(),
                wb,
                0,
                n,
            );
            skinning::blend::add_scaled2_tan_scalar(
                ref_t2.as_mut_ptr(),
                src_a.as_ptr(),
                wa,
                src_b.as_ptr(),
                wb,
                0,
                n,
            );
            for i in 0..n {
                for c in 0..4 {
                    assert!(
                        f32_bit_eq(got_t2[i][c], ref_t2[i][c]),
                        "add_scaled2_tan mismatch n={n} i={i} c={c}"
                    );
                }
                assert_eq!(got_t2[i][3].to_bits(), base_t[i][3].to_bits());
            }
        }
        let _ = (&mut base_v, &src_a, &src_b, &base_t, wa, wb);
    }

    // Retained skinning store reset shrinks populated capacity to 0.
    let _skin_guard = skinning::retained::test_global_lock();
    let retained_pos = vec![[1.0f32, 2.0, 3.0]; 64];
    let retained_desc = skinning::NativeSkinSourceDesc {
        vertex_count: retained_pos.len() as u32,
        flags: 0,
        positions: retained_pos.as_ptr(),
        normals: ptr::null(),
        tangents: ptr::null(),
        fixed_weights: ptr::null(),
        fixed_weights_len: 0,
        var_counts: ptr::null(),
        var_counts_len: 0,
        var_offsets: ptr::null(),
        var_offsets_len: 0,
        var_influences: ptr::null(),
        var_influences_len: 0,
        blend_shape_count: 0,
        blend_shape_frame_counts: ptr::null(),
        blend_frames: ptr::null(),
        blend_frame_total: 0,
    };
    let s_api = skinning::api();
    let src_id = (s_api.source_upsert)(0, &retained_desc);
    let out_id = (s_api.output_create)();
    assert_ne!(src_id, 0);
    assert_ne!(out_id, 0);
    assert!(skinning::retained::retained_store_capacity_bytes() > 0);
    skinning::reset_retained_store();
    assert_eq!(skinning::retained::retained_store_capacity_bytes(), 0);
}

// ---------------------------------------------------------------------------
// 7. Particle radix sort parity across all modes, sizes, ties, NaN, & reset shrink
// ---------------------------------------------------------------------------

fn ref_float_to_sort_key(f: f32) -> u32 {
    if f.is_nan() {
        return 0;
    }
    let bits = if f == 0.0 { 0u32 } else { f.to_bits() };
    let mask = if (bits & 0x8000_0000) != 0 {
        0xFFFF_FFFF
    } else {
        0x8000_0000
    };
    bits ^ mask
}

fn ref_compute_sort_order(
    particles: &[NativeParticle],
    sort_mode: u8,
    to_world: &[f32; 16],
    view: &NativeParticleView,
) -> Vec<i32> {
    if sort_mode == SORT_MODE_NONE {
        return particles
            .iter()
            .enumerate()
            .filter(|(_, p)| (p.flags & FLAG_ORPHAN_TRAIL) == 0)
            .map(|(i, _)| i as i32)
            .collect();
    }
    let ortho = view.orthographic != 0;
    let mut keys = Vec::with_capacity(particles.len());
    for (i, p) in particles.iter().enumerate() {
        if (p.flags & FLAG_ORPHAN_TRAIL) != 0 {
            continue;
        }
        let w = [
            to_world[0] * p.position[0]
                + to_world[4] * p.position[1]
                + to_world[8] * p.position[2]
                + to_world[12],
            to_world[1] * p.position[0]
                + to_world[5] * p.position[1]
                + to_world[9] * p.position[2]
                + to_world[13],
            to_world[2] * p.position[0]
                + to_world[6] * p.position[1]
                + to_world[10] * p.position[2]
                + to_world[14],
        ];
        let d = [
            w[0] - view.position[0],
            w[1] - view.position[1],
            w[2] - view.position[2],
        ];
        let age = if p.start_lifetime > 0.0 {
            (1.0 - p.lifetime / p.start_lifetime).clamp(0.0, 1.0)
        } else {
            1.0
        };
        let key = match sort_mode {
            SORT_MODE_DISTANCE | SORT_MODE_DISTANCE_REVERSE => {
                let k = if ortho {
                    -(d[0] * view.forward[0] + d[1] * view.forward[1] + d[2] * view.forward[2])
                } else {
                    -(d[0] * d[0] + d[1] * d[1] + d[2] * d[2])
                };
                if sort_mode == SORT_MODE_DISTANCE_REVERSE {
                    -k
                } else {
                    k
                }
            }
            SORT_MODE_DEPTH | SORT_MODE_DEPTH_REVERSE => {
                let k = -(d[0] * view.forward[0] + d[1] * view.forward[1] + d[2] * view.forward[2]);
                if sort_mode == SORT_MODE_DEPTH_REVERSE {
                    -k
                } else {
                    k
                }
            }
            SORT_MODE_OLDEST_IN_FRONT => age,
            SORT_MODE_YOUNGEST_IN_FRONT => -age,
            _ => i as f32,
        };
        keys.push(((ref_float_to_sort_key(key) as u64) << 32) | (i as u32 as u64));
    }
    keys.sort_unstable();
    keys.into_iter().map(|k| (k & 0xFFFF_FFFF) as i32).collect()
}

#[test]
fn particle_mesh_radix_sort_matches_reference_and_reset_shrinks() {
    let mut rng = Rng(0xFA27_1C1E_5027_0001);
    let to_world = [
        1.0, 0.0, 0.0, 0.0, //
        0.0, 1.0, 0.0, 0.0, //
        0.0, 0.0, 1.0, 0.0, //
        2.5, -1.0, 3.0, 1.0,
    ];
    let modes = [
        SORT_MODE_NONE,
        SORT_MODE_DISTANCE,
        SORT_MODE_DISTANCE_REVERSE,
        SORT_MODE_DEPTH,
        SORT_MODE_DEPTH_REVERSE,
        SORT_MODE_OLDEST_IN_FRONT,
        SORT_MODE_YOUNGEST_IN_FRONT,
        99u8,
    ];

    let mut out_order = Vec::new();
    let mut sort_keys = Vec::new();
    let mut sort_scratch = Vec::new();

    for &n in &[0usize, 1, 2, 63, 64, 65, 512, 2_500] {
        let mut particles = Vec::with_capacity(n);
        for i in 0..n {
            let pos = match i % 37 {
                0 => [f32::NAN, 0.0, 0.0],
                1 => [-2.5, 1.0, -3.0], // exact zero delta to view at origin
                2 => [f32::INFINITY, 0.0, 0.0],
                3 => [f32::NEG_INFINITY, 0.0, 0.0],
                4 | 5 => [5.0, 5.0, 5.0], // exact tie
                _ => [
                    rng.range(-50.0, 50.0),
                    rng.range(-50.0, 50.0),
                    rng.range(-50.0, 50.0),
                ],
            };
            particles.push(NativeParticle {
                position: pos,
                start_lifetime: 5.0,
                lifetime: if i % 11 == 0 {
                    2.5
                } else {
                    rng.range(0.0, 5.0)
                },
                flags: if i % 17 == 0 { FLAG_ORPHAN_TRAIL } else { 0 },
                ..Default::default()
            });
        }

        for ortho in [0u32, 1u32] {
            let view = NativeParticleView {
                position: [0.0, 0.0, 0.0],
                forward: [0.0, 0.0, 1.0],
                right: [1.0, 0.0, 0.0],
                up: [0.0, 1.0, 0.0],
                velocity: [0.0; 3],
                orthographic: ortho,
                orthographic_size: 10.0,
                tan_half_fov: 0.57735,
                aspect: 1.777,
                _pad: 0,
            };
            for &mode in &modes {
                let got_n = particle_mesh::sort::compute_sort_order(
                    &particles,
                    mode,
                    &to_world,
                    &view,
                    &mut out_order,
                    &mut sort_keys,
                    &mut sort_scratch,
                );
                let expected = ref_compute_sort_order(&particles, mode, &to_world, &view);
                assert_eq!(got_n, expected.len());
                assert_eq!(
                    out_order, expected,
                    "radix sort mismatch for n={n} ortho={ortho} mode={mode}"
                );
            }
        }
    }

    // All-identical keys (0-pass shortcut) control
    let identical: Vec<NativeParticle> = (0..128)
        .map(|_| NativeParticle {
            position: [1.0, 2.0, 3.0],
            start_lifetime: 4.0,
            lifetime: 2.0,
            ..Default::default()
        })
        .collect();
    let view = NativeParticleView {
        position: [0.0, 0.0, -10.0],
        forward: [0.0, 0.0, 1.0],
        right: [1.0, 0.0, 0.0],
        up: [0.0, 1.0, 0.0],
        velocity: [0.0; 3],
        orthographic: 0,
        orthographic_size: 10.0,
        tan_half_fov: 0.57735,
        aspect: 1.777,
        _pad: 0,
    };
    let n_id = particle_mesh::sort::compute_sort_order(
        &identical,
        SORT_MODE_DISTANCE,
        &identity_mat(),
        &view,
        &mut out_order,
        &mut sort_keys,
        &mut sort_scratch,
    );
    assert_eq!(n_id, 128);
    assert_eq!(out_order, (0..128i32).collect::<Vec<_>>());

    // Retained memory shrink control via `ffi_reset_buffers`
    let _pm_guard = particle_mesh::staging::test_global_lock();
    let mut order_ffi = vec![0i32; 128];
    let p_api = particle_mesh::api();
    let staged_buf = (p_api.buffer_create)();
    assert_ne!(staged_buf, 0);
    (p_api.sort_particles)(
        identical.as_ptr(),
        identical.len() as u32,
        SORT_MODE_DISTANCE,
        identity_mat().as_ptr(),
        &view,
        order_ffi.as_mut_ptr(),
        order_ffi.len() as u32,
    );
    assert!(particle_mesh::staging::staging_and_scratch_allocated_bytes() > 0);
    particle_mesh::staging::ffi_reset_buffers();
    assert_eq!(
        particle_mesh::staging::staging_and_scratch_allocated_bytes(),
        0
    );
}

// ---------------------------------------------------------------------------
// 8. Steady-state zero per-frame heap allocations across all hot paths
// ---------------------------------------------------------------------------

#[test]
fn steady_state_hot_paths_zero_heap_allocations() {
    let mut rng = Rng(0xA110_C000_0000_0001);

    // 8a. Culling (static + moving + builtin + shadow)
    let mut rw = RenderWorld::default();
    let n_rend = 1_500usize;
    let h_cull = hierarchy::create_root(false, 1, (n_rend + 16) as u32);
    unsafe {
        for i in 1..n_rend {
            hierarchy::append_node(
                &mut *h_cull,
                0,
                [
                    rng.range(-80.0, 80.0),
                    rng.range(-10.0, 10.0),
                    rng.range(-80.0, 80.0),
                ],
                math::QUAT_IDENTITY,
                [1.0; 3],
                0,
                0,
                0,
                (i + 1) as i32,
            );
        }
        hierarchy::propagate_hierarchy(&mut *h_cull, true);
    }
    let mut slots = Vec::with_capacity(n_rend);
    for i in 0..n_rend {
        let wp = unsafe { *(*h_cull).world_pos.add(i) };
        let s = rw.renderers.add(
            RENDERER_FLAG_ACTIVE | RENDERER_FLAG_TRUSTS_BOUNDS | RENDERER_FLAG_TRUSTS_SHADOW_BOUNDS,
            (i % 8) as u8,
            SHADOW_CASTING_ON,
            1,
            0,
            -1,
            0,
            0,
            h_cull,
            i as u32,
            [0.0; 3],
            [1.5; 3],
            wp,
            [1.5; 3],
        );
        slots.push(s);
    }
    let planes = make_box_planes(0.0, 0.0, 0.0, 50.0, 20.0, 50.0);
    let srp = SrpCullParams {
        culling_mask: u32::MAX,
        plane_count: 6,
        planes,
        lod: NativeLodParams::default(),
        frame_count: 1,
        mark_visible: 1,
        transform_measured: 1,
        bounds_measured: 1,
        force_brute_force: 0,
        scene_culling_mask: u64::MAX,
    };
    let builtin = BuiltinCullParams {
        vp_matrix: ortho_vp_matrix(0.0, 0.0, 0.0, 50.0, 20.0, 50.0),
        culling_mask: u32::MAX,
        cam_pos: [0.0, 5.0, -70.0],
        cam_forward: [0.0, 0.0, 1.0],
        layer_distances: [0.0; 32],
        has_layer_distances: 0,
        layer_cull_spherical: 0,
        rendering_measured: 1,
        lod: NativeLodParams::default(),
        frame_count: 10,
        mark_visible: 1,
        include_untrusted: 0,
        transform_measured: 1,
        bounds_measured: 1,
        force_brute_force: 0,
        scene_culling_mask: u64::MAX,
    };
    let shadow = ShadowSplitCullParams {
        camera_culling_mask: u32::MAX,
        filter_layer_mask: u32::MAX,
        filter_rendering_layer_mask: u32::MAX,
        sorting_layer_min: i16::MIN,
        sorting_layer_max: i16::MAX,
        all_sorting_layers: 1,
        exclude_motion_object: 0,
        lod: NativeLodParams::default(),
        rendering_measured: 1,
        split_excluded: 0,
        plane_count: 6,
        planes,
        check_cascade: 0,
        cascade_split: 0,
        cascade_exclusion_mask: 0,
        cascade_right: [1.0, 0.0, 0.0],
        cascade_up: [0.0, 1.0, 0.0],
        cascade_along: [0.0, 0.0, 1.0],
        shadow_frustum: [
            planes[0], planes[1], planes[2], planes[3], planes[4], planes[5],
        ],
        cascade_spheres: [[0.0; 4]; 4],
        cascade_projected: [[0.0; 3]; 4],
        cascade_blend: [0.9; 4],
        effective_layer_distances: [0.0; 32],
        has_layer_distances: 0,
        layer_cull_spherical: 0,
        cam_pos: [0.0, 5.0, -70.0],
        cam_forward: [0.0, 0.0, 1.0],
        frame_count: 20,
        mark_visible: 1,
        transform_measured: 1,
        bounds_measured: 1,
        force_brute_force: 0,
        hull_plane_count: 0,
        hull_planes: [NativePlane::default(); 18],
        is_point: 0,
        is_spot: 0,
        light_pos: [0.0, 40.0, 0.0],
        range_sq: 10000.0,
        exclude_lightmapped: 0,
        scene_culling_mask: u64::MAX,
    };
    let mut out_vis = vec![0u32; n_rend];
    let mut out_new = vec![0u32; n_rend];
    let mut out_gpu = vec![0u32; n_rend];
    let mut out_probe = vec![0u32; n_rend];
    // Warmup (both static and one moving refit so deferred BVH scratch buffers reach steady capacity)
    culling::cull_camera_srp(
        &mut rw,
        &srp,
        &mut out_vis,
        &mut out_new,
        &mut out_gpu,
        &mut out_probe,
    );
    unsafe {
        for k in 1..16 {
            (*(*h_cull).local_pos.add(k))[0] += 0.25;
            hierarchy::mark_subtree_dirty(&mut *h_cull, k as u32, true);
            rw.renderers.mark_bounds_dirty(slots[k]);
        }
        hierarchy::propagate_hierarchy(&mut *h_cull, true);
    }
    culling::cull_camera_srp(
        &mut rw,
        &srp,
        &mut out_vis,
        &mut out_new,
        &mut out_gpu,
        &mut out_probe,
    );
    culling::cull_camera_builtin(&mut rw, &builtin, &mut out_vis, &mut out_new);
    culling::cull_shadow_split(&mut rw, &shadow, &mut out_vis, &mut out_new);

    let (_, a_srp) = test_alloc::measure(|| {
        culling::cull_camera_srp(
            &mut rw,
            &srp,
            &mut out_vis,
            &mut out_new,
            &mut out_gpu,
            &mut out_probe,
        )
    });
    assert_eq!(
        (a_srp.allocs, a_srp.bytes),
        (0, 0),
        "cull_camera_srp static allocated"
    );
    let (_, a_mov) = test_alloc::measure(|| {
        unsafe {
            for k in 1..16 {
                (*(*h_cull).local_pos.add(k))[0] += 0.25;
                hierarchy::mark_subtree_dirty(&mut *h_cull, k as u32, true);
                rw.renderers.mark_bounds_dirty(slots[k]);
            }
            hierarchy::propagate_hierarchy(&mut *h_cull, true);
        }
        culling::cull_camera_srp(
            &mut rw,
            &srp,
            &mut out_vis,
            &mut out_new,
            &mut out_gpu,
            &mut out_probe,
        )
    });
    assert_eq!(
        (a_mov.allocs, a_mov.bytes),
        (0, 0),
        "cull_camera_srp moving allocated"
    );
    let (_, a_bi) = test_alloc::measure(|| {
        culling::cull_camera_builtin(&mut rw, &builtin, &mut out_vis, &mut out_new)
    });
    assert_eq!(
        (a_bi.allocs, a_bi.bytes),
        (0, 0),
        "cull_camera_builtin allocated"
    );
    let (_, a_sh) = test_alloc::measure(|| {
        culling::cull_shadow_split(&mut rw, &shadow, &mut out_vis, &mut out_new)
    });
    assert_eq!(
        (a_sh.allocs, a_sh.bytes),
        (0, 0),
        "cull_shadow_split allocated"
    );
    unsafe { hierarchy::destroy_header(h_cull) };

    // 8b. DrawTable collect + sort + emit
    let mut rw_dt = RenderWorld::default();
    let n_dt = 800usize;
    let mut dt_slots = Vec::with_capacity(n_dt);
    let mut dt_lighting = Vec::with_capacity(n_dt);
    for i in 0..n_dt {
        let s = rw_dt.renderers.add(
            RENDERER_FLAG_ACTIVE | RENDERER_FLAG_TRUSTS_BOUNDS,
            0,
            SHADOW_CASTING_ON,
            1,
            0,
            -1,
            0,
            0,
            ptr::null_mut(),
            0,
            [0.0; 3],
            [1.0; 3],
            [rng.range(-40.0, 40.0), 0.0, rng.range(1.0, 80.0)],
            [1.0; 3],
        );
        dt_slots.push(s);
        let entry = NativeDrawEntry {
            mesh_handle: ((i % 40) + 1) as u64,
            material_handle: ((i % 16) + 1) as u64,
            variant_key: (i % 8) as u64 + 1,
            high_key: 0x8000_0000_8000_0000,
            state_mat: ((i % 16) as u64 + 1) ^ 0x8000_0000,
            queue_key: 2000u32 ^ 0x8000_0000,
            shader_id_key: ((i % 4) as u32 + 1) ^ 0x8000_0000,
            queue: 2000,
            pass_count: 1,
            flags: ENTRY_FLAG_HAS_MODEL | ENTRY_FLAG_AUTO_INSTANCING,
            renderer_slot: s,
            model: identity_mat(),
            tagged_block_idx: u32::MAX,
            ..Default::default()
        };
        let light = NativeSlotLighting {
            flags: SLOT_LIGHT_HAS_SH,
            ..Default::default()
        };
        let mut seq = (i + 1) as i64;
        rw_dt.draw_table_mut(0).set_slot(
            s,
            1,
            DRAW_SLOT_NATIVE,
            ptr::null_mut(),
            0,
            0,
            &[entry],
            Some(&light),
            false,
            0,
            5000,
            true,
            0x8000_0000,
            0.0,
            0,
            0,
            &mut seq,
        );
        dt_lighting.push(light);
    }
    let dt_params = NativeVisibleEmitParams {
        sequence_start: 1,
        stamp: 1,
        layer_mask: u32::MAX,
        rendering_layer_mask: u32::MAX,
        range_low: 0,
        range_high: 5000,
        sorting_criteria: SORT_CRITERIA_SORTING_LAYER
            | SORT_CRITERIA_RENDER_QUEUE
            | SORT_CRITERIA_QUANTIZED_FRONT_TO_BACK
            | SORT_CRITERIA_OPTIMIZE_STATE_CHANGES,
        per_object_data: 0,
        global_keyword_bits: 0,
        default_rendering_layer_mask: 1,
        rendering_layer_str_id: 1,
        cam_pos: [0.0; 3],
        cam_axis: [0.0, 0.0, 1.0],
        sorting_layer_min: i16::MIN,
        sorting_layer_max: i16::MAX,
        all_sorting_layers: 1,
        exclude_motion_object: 0,
        use_queue: 1,
        use_front_to_back: 1,
        optimize_state: 1,
        allow_auto_instancing: 1,
        srp_batcher_set_pass: 1,
        can_direct_emit: 1,
        distance_axis_mode: 0,
        transform_measured: 1,
        bounds_measured: 1,
        pass_mode: 0,
        direct_submit: 0,
        strip_slot_bits: 0,
        has_scissor: 0,
        _pad0: [0; 5],
        scissor: [0.0; 4],
    };
    for _ in 0..3 {
        unsafe { draw_table::collect_and_emit_visible(&mut rw_dt, 0, &dt_slots, &dt_params) };
    }
    let (_, a_dt) = test_alloc::measure(|| unsafe {
        draw_table::collect_and_emit_visible(&mut rw_dt, 0, &dt_slots, &dt_params)
    });
    assert_eq!(
        (a_dt.allocs, a_dt.bytes),
        (0, 0),
        "draw_table emit allocated"
    );

    // 8c. SpriteBatch (cached + dynamic past CACHED_BATCH_IDLE_FRAMES)
    let mut cache = SpriteMeshCache::new();
    let mut pool = SpriteBatchPool::default();
    let quad_p = [
        [-0.5, -0.5, 0.0],
        [0.5, -0.5, 0.0],
        [0.5, 0.5, 0.0],
        [-0.5, 0.5, 0.0],
    ];
    let quad_n = [[0.0, 0.0, -1.0]; 4];
    let quad_t = [[1.0, 0.0, 0.0, -1.0]; 4];
    let quad_c = [[1.0; 4]; 4];
    let quad_u = [
        [0.0, 0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0, 0.0],
        [1.0, 1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
    ];
    let quad_i = [0u32, 1, 2, 0, 2, 3];
    cache.cache_mesh(
        1,
        &quad_p,
        &quad_n,
        &quad_t,
        &quad_c,
        &quad_u,
        &[],
        &[],
        &[],
        false,
        &quad_i,
        true,
    );
    let mut sp_items: Vec<NativeSpriteBatchItem> = (0..500)
        .map(|i| {
            let mut m = identity_mat();
            m[12] = i as f32;
            NativeSpriteBatchItem {
                mesh_handle: 1,
                model: m,
                color: [1.0; 4],
                bake_color: 1,
                mirrored: 0,
                _pad: [0; 2],
            }
        })
        .collect();
    let mut sp_chunks = vec![NativeSpriteBatchChunk::default(); 8];
    let mut sp_vb = vec![0u8; SoaSections::of(500 * 4).total_bytes as usize];
    let mut sp_ib = Vec::<u32>::with_capacity(500 * 6);
    let mut retired = Vec::<u64>::with_capacity(64);
    for _ in 0..14 {
        sp_items[0].model[12] += 0.5;
        retired.clear();
        pool.end_frame(&mut retired);
        sprite_batch::build_sprite_batch(
            &cache,
            &mut pool,
            &sp_items,
            &mut sp_chunks,
            |_h, verts, _idx, pack| {
                sp_ib.clear();
                let b = SoaSections::of(verts).total_bytes as usize;
                pack(&mut sp_vb[..b], &mut sp_ib);
            },
        );
    }
    let (_, a_sp_dyn) = test_alloc::measure(|| {
        sp_items[0].model[12] += 0.5;
        retired.clear();
        pool.end_frame(&mut retired);
        sprite_batch::build_sprite_batch(
            &cache,
            &mut pool,
            &sp_items,
            &mut sp_chunks,
            |_h, verts, _idx, pack| {
                sp_ib.clear();
                let b = SoaSections::of(verts).total_bytes as usize;
                pack(&mut sp_vb[..b], &mut sp_ib);
            },
        )
    });
    assert_eq!(
        (a_sp_dyn.allocs, a_sp_dyn.bytes),
        (0, 0),
        "sprite_batch dynamic allocated"
    );
    let (_, a_sp_cache) = test_alloc::measure(|| {
        retired.clear();
        pool.end_frame(&mut retired);
        sprite_batch::build_sprite_batch(
            &cache,
            &mut pool,
            &sp_items,
            &mut sp_chunks,
            |_h, verts, _idx, pack| {
                sp_ib.clear();
                let b = SoaSections::of(verts).total_bytes as usize;
                pack(&mut sp_vb[..b], &mut sp_ib);
            },
        )
    });
    assert_eq!(
        (a_sp_cache.allocs, a_sp_cache.bytes),
        (0, 0),
        "sprite_batch cached allocated"
    );

    // 8d. Hierarchy propagation
    unsafe {
        let h = hierarchy::create_root(false, 1, 1_024);
        for i in 1..1_000usize {
            let parent = if i < 20 { 0 } else { (i / 3) as i32 };
            hierarchy::append_node(
                &mut *h,
                parent,
                [0.5, 0.2, -0.1],
                math::QUAT_IDENTITY,
                [1.0; 3],
                0,
                0,
                0,
                (i + 1) as i32,
            );
        }
        hierarchy::propagate_hierarchy(&mut *h, true);
        // Warm up thread-local dirty-mark scratch buffer on a non-root node with children
        // (nodes 6..20 have children under `parent = i / 3`) before measuring steady-state allocs.
        hierarchy::mark_subtree_dirty(&mut *h, 6, true);
        hierarchy::propagate_hierarchy(&mut *h, true);
        let (_, a_hier) = test_alloc::measure(|| {
            for i in 1..20 {
                (*(*h).local_pos.add(i))[0] += 0.1;
                hierarchy::mark_subtree_dirty(&mut *h, i as u32, true);
            }
            hierarchy::propagate_hierarchy(&mut *h, true);
        });
        assert_eq!(
            (a_hier.allocs, a_hier.bytes),
            (0, 0),
            "hierarchy propagation allocated"
        );
        hierarchy::destroy_header(h);
    }

    // 8e. Light indexing (sequential path <= 512 objects -> 0 allocs)
    let li_lights: Vec<NativePreparedLight> = (0..32)
        .map(|l| NativePreparedLight {
            mapped_index: l as i32,
            light_type: if l == 0 { 1 } else { 2 },
            culling_mask: -1,
            in_lightmap: 0,
            position: [rng.range(-20.0, 20.0), 2.0, rng.range(-20.0, 20.0)],
            range_sq: 225.0,
            falloff_factor: 25.0 / 225.0,
            brightness: 1.5,
            directional_importance: 100.0,
            render_mode_bias: 0.0,
            plane_n: [[0.0; 3]; 6],
            plane_abs_n: [[0.0; 3]; 6],
            plane_d: [0.0; 6],
        })
        .collect();
    let li_objs: Vec<NativeLightObject> = (0..256)
        .map(|_| NativeLightObject {
            bounds_center: [rng.range(-20.0, 20.0), 1.0, rng.range(-20.0, 20.0)],
            bounds_extents: [1.0; 3],
            layer_bit: 1,
            flags: 0,
        })
        .collect();
    let mut li_ranges = vec![NativeObjectIndexRange::default(); li_objs.len()];
    let mut li_idx = vec![0i32; li_objs.len() * 8];
    let mut li_lm = vec![0u8; li_objs.len() * 8];
    let mut li_tot = 0u32;
    {
        let _li_guard = light_indexing::test_global_lock();
        light_indexing::rw_assign_object_lights(
            li_lights.as_ptr(),
            li_lights.len() as u32,
            li_objs.as_ptr(),
            li_objs.len() as u32,
            8,
            1,
            li_ranges.as_mut_ptr(),
            li_idx.as_mut_ptr(),
            li_lm.as_mut_ptr(),
            li_idx.len() as u32,
            &mut li_tot,
        );
        let (_, a_li) = test_alloc::measure(|| {
            light_indexing::rw_assign_object_lights(
                li_lights.as_ptr(),
                li_lights.len() as u32,
                li_objs.as_ptr(),
                li_objs.len() as u32,
                8,
                1,
                li_ranges.as_mut_ptr(),
                li_idx.as_mut_ptr(),
                li_lm.as_mut_ptr(),
                li_idx.len() as u32,
                &mut li_tot,
            )
        });
        assert_eq!(
            (a_li.allocs, a_li.bytes),
            (0, 0),
            "light_indexing steady state allocated"
        );
    }

    // 8f. Skinning (single-threaded fixed4 + blend shapes)
    let nv = 1_024usize;
    let src_p = vec![[1.0f32, 0.5, -0.5]; nv];
    let src_n = vec![[0.0f32, 1.0, 0.0]; nv];
    let src_t = vec![[1.0f32, 0.0, 0.0, 1.0]; nv];
    let dp = vec![[0.01f32, 0.02, -0.01]; nv];
    let terms = [NativeBlendShapeTerm {
        verts_a: dp.as_ptr(),
        verts_a_len: nv as u32,
        _pad0: 0,
        verts_b: ptr::null(),
        verts_b_len: 0,
        _pad1: 0,
        norms_a: dp.as_ptr(),
        norms_a_len: nv as u32,
        _pad2: 0,
        norms_b: ptr::null(),
        norms_b_len: 0,
        _pad3: 0,
        tans_a: dp.as_ptr(),
        tans_a_len: nv as u32,
        _pad4: 0,
        tans_b: ptr::null(),
        tans_b_len: 0,
        _pad5: 0,
        weight_a: 0.5,
        weight_b: 0.0,
    }];
    let mut dst_p = vec![[0.0f32; 3]; nv];
    let mut dst_n = vec![[0.0f32; 3]; nv];
    let mut dst_t = vec![[0.0f32; 4]; nv];
    let mats = vec![identity_mat(); 16];
    let weights = vec![
        NativeBoneWeight {
            weight0: 0.5,
            weight1: 0.3,
            weight2: 0.15,
            weight3: 0.05,
            bone_index0: 0,
            bone_index1: 1,
            bone_index2: 2,
            bone_index3: 3,
        };
        nv
    ];
    let mut s_bounds = NativeSkinBounds::default();
    let job = NativeSkinJob {
        vertex_count: nv as u32,
        flags: SKIN_FLAG_IS_SKINNED
            | SKIN_FLAG_COMPUTE_BOUNDS
            | SKIN_FLAG_SAME_NORMAL_MAT
            | SKIN_FLAG_FORCE_SINGLE_THREAD,
        max_bones: 4,
        bone_count: mats.len() as u32,
        src_positions: src_p.as_ptr(),
        dst_positions: dst_p.as_mut_ptr(),
        src_normals: src_n.as_ptr(),
        dst_normals: dst_n.as_mut_ptr(),
        src_tangents: src_t.as_ptr(),
        dst_tangents: dst_t.as_mut_ptr(),
        fixed_weights: weights.as_ptr(),
        var_counts: ptr::null(),
        var_counts_len: 0,
        var_influences_len: 0,
        var_offsets: ptr::null(),
        var_influences: ptr::null(),
        matrices: mats.as_ptr(),
        normal_matrices: mats.as_ptr(),
        fallback: identity_mat(),
        normal_fallback: identity_mat(),
        blend_terms: terms.as_ptr(),
        blend_term_count: terms.len() as u32,
        _pad: 0,
        out_bounds: &mut s_bounds,
    };
    unsafe { skinning::skin_mesh(&job) };
    let (_, a_skin) = test_alloc::measure(|| unsafe { skinning::skin_mesh(&job) });
    assert_eq!((a_skin.allocs, a_skin.bytes), (0, 0), "skinning allocated");

    // 8g. Particles sim + particle_mesh radix sort + sequential quad build (0 allocs)
    let np = 1_000usize;
    let mut parts: Vec<NativeParticle> = (0..np)
        .map(|i| NativeParticle {
            position: [
                rng.range(-10.0, 10.0),
                rng.range(0.0, 10.0),
                rng.range(-10.0, 10.0),
            ],
            velocity: [0.2, 0.5, -0.3],
            start_size: [0.5; 3],
            start_color: [255; 4],
            start_lifetime: 10.0,
            lifetime: 5.0,
            inv_start_lifetime: 0.1,
            age_percent: 50.0,
            random_seed: (i as u32).wrapping_add(1),
            ..Default::default()
        })
        .collect();
    let mut marks = vec![0u8; np];
    let curves = vec![
        NativeCurve {
            mode: CURVE_MODE_CONSTANT,
            scalar: 1.0,
            ..Default::default()
        };
        CURVE_SLOTS_PER_SYSTEM
    ];
    let step_cfg = NativeStepConfig {
        dt: 1.0 / 60.0,
        nt: 0.5,
        flags: CFG_HAS_GRAVITY | CFG_FORCE_ENABLED | CFG_NOISE_ENABLED,
        sim_space: SIM_SPACE_WORLD,
        gravity: [0.0, -9.81, 0.0],
        world_to_sim: math::QUAT_IDENTITY,
        emitter_rotation: math::QUAT_IDENTITY,
        limit_to_module: math::QUAT_IDENTITY,
        limit_from_module: math::QUAT_IDENTITY,
        noise_frequency: 0.5,
        noise_octave_count: 1,
        noise_quality: 2,
        ..Default::default()
    };
    let mut rng_state = [UnityRng::from_seed(42); 4];
    let mut slot_pts = vec![[0.0f32; 3]; np];
    particles::step_particles_slice(
        &mut parts,
        &step_cfg,
        &curves,
        &[],
        Some(&mut rng_state),
        &mut marks,
        Some(&mut slot_pts),
        None,
        None,
        false,
    );
    let (_, a_sim) = test_alloc::measure(|| {
        particles::step_particles_slice(
            &mut parts,
            &step_cfg,
            &curves,
            &[],
            Some(&mut rng_state),
            &mut marks,
            Some(&mut slot_pts),
            None,
            None,
            false,
        )
    });
    assert_eq!(
        (a_sim.allocs, a_sim.bytes),
        (0, 0),
        "particles sim allocated"
    );

    let pm_view = NativeParticleView {
        position: [0.0, 2.0, -15.0],
        forward: [0.0, 0.0, 1.0],
        right: [1.0, 0.0, 0.0],
        up: [0.0, 1.0, 0.0],
        velocity: [0.0; 3],
        orthographic: 0,
        orthographic_size: 10.0,
        tan_half_fov: 0.57735,
        aspect: 1.777,
        _pad: 0,
    };
    let pm_cfg = NativeParticleBuildConfig {
        render_mode: RENDER_MODE_BILLBOARD,
        sort_mode: SORT_MODE_DISTANCE,
        flags: BUILD_FLAG_STREAM_NORMALS
            | BUILD_FLAG_STREAM_TANGENTS
            | BUILD_FLAG_STREAM_COLORS
            | BUILD_FLAG_FAST_DEFAULT_UV,
        to_world: identity_mat(),
        emitter_scale: [1.0; 3],
        system_rotation: [0.0, 0.0, 0.0, 1.0],
        output_rotation: [0.0, 0.0, 0.0, 1.0],
        view: pm_view,
        ..Default::default()
    };
    let mut pm_pos = vec![[0.0f32; 3]; np * 4];
    let mut pm_nrm = vec![[0.0f32; 3]; np * 4];
    let mut pm_tan = vec![[0.0f32; 4]; np * 4];
    let mut pm_col = vec![[0u8; 4]; np * 4];
    let mut pm_uv0 = vec![[0.0f32; 4]; np * 4];
    let mut pm_idx = vec![0i32; np * 6];
    let pm_out = NativeParticleMeshOutputs {
        positions: pm_pos.as_mut_ptr(),
        normals: pm_nrm.as_mut_ptr(),
        tangents: pm_tan.as_mut_ptr(),
        colors: pm_col.as_mut_ptr(),
        uvs: [
            pm_uv0.as_mut_ptr(),
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
        ],
        indices: pm_idx.as_mut_ptr(),
        vertex_capacity: (np * 4) as u32,
        index_capacity: (np * 6) as u32,
        particle_first: ptr::null_mut(),
        particle_first_index: ptr::null_mut(),
        particle_centres: ptr::null_mut(),
        particle_transforms: ptr::null_mut(),
        particle_capacity: 0,
        _pad: 0,
    };
    let pm_curves = vec![
        NativeCurve {
            mode: CURVE_MODE_CONSTANT,
            scalar: 1.0,
            ..Default::default()
        };
        particle_mesh::MESH_CURVE_SLOTS
    ];
    let pm_grads =
        vec![particle_mesh::NativeGradient::default(); particle_mesh::MESH_GRADIENT_SLOTS];
    let mut pm_res = NativeParticleMeshResult::default();
    let run_quads_seq = |res: &mut NativeParticleMeshResult| {
        particle_mesh::ffi::build_quads_raw(
            parts.as_ptr(),
            np as u32,
            &pm_cfg,
            pm_curves.as_ptr(),
            pm_curves.len() as u32,
            ptr::null(),
            0,
            pm_grads.as_ptr(),
            pm_grads.len() as u32,
            ptr::null(),
            0,
            ptr::null(),
            0,
            ptr::null(),
            0,
            ptr::null(),
            ptr::null(),
            0,
            ptr::null(),
            0,
            &pm_out,
            res,
            false,
            0,
        )
    };
    assert_eq!(run_quads_seq(&mut pm_res), 1);
    let (_, a_quad) = test_alloc::measure(|| run_quads_seq(&mut pm_res));
    assert_eq!(
        (a_quad.allocs, a_quad.bytes),
        (0, 0),
        "particle_mesh quad build allocated"
    );

    // Parallel quad build must also retain stable MeshScratch capacity (no per-frame Vec growth).
    let run_quads_par = |res: &mut NativeParticleMeshResult| {
        particle_mesh::ffi::build_quads_raw(
            parts.as_ptr(),
            np as u32,
            &pm_cfg,
            pm_curves.as_ptr(),
            pm_curves.len() as u32,
            ptr::null(),
            0,
            pm_grads.as_ptr(),
            pm_grads.len() as u32,
            ptr::null(),
            0,
            ptr::null(),
            0,
            ptr::null(),
            0,
            ptr::null(),
            ptr::null(),
            0,
            ptr::null(),
            0,
            &pm_out,
            res,
            true,
            0,
        )
    };
    let _pm_guard = particle_mesh::staging::test_global_lock();
    assert_eq!(run_quads_par(&mut pm_res), 1);
    let bytes_before = particle_mesh::staging::staging_and_scratch_allocated_bytes();
    assert_eq!(run_quads_par(&mut pm_res), 1);
    let bytes_after = particle_mesh::staging::staging_and_scratch_allocated_bytes();
    assert_eq!(
        bytes_before, bytes_after,
        "particle_mesh parallel chunk_bounds scratch grew on steady frame"
    );
}
