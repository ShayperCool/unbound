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
                    renderer_instance_id: if tie {
                        (rng.next_u32() % 5) as i32 - 2
                    } else {
                        (rng.next_u32() % 11) as i32 - 5
                    },
                    _pad0: 0,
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

// ---------------------------------------------------------------------------
// 9. Terrain trees precomputed affine/trig, O(N+P) bucket scatter, zero-alloc & reset shrink
// ---------------------------------------------------------------------------

#[test]
fn terrain_trees_cull_parity_zero_alloc_and_reset_shrink() {
    use crate::terrain_trees::{
        self, NativeTerrainLegacyBillboard, NativeTerrainTreeCullCounts,
        NativeTerrainTreeCullParams, NativeTerrainTreeInstance, NativeTerrainTreePartDesc,
        NativeTerrainTreeVisibleDraw, TREE_PART_FLAG_BILLBOARD, TREE_PART_FLAG_HAS_LOD,
        TREE_PART_FLAG_LEGACY,
    };

    let _guard = terrain_trees::test_global_lock();
    terrain_trees::reset_all();

    fn mat_mul_ref(a: &[f32; 16], b: &[f32; 16]) -> [f32; 16] {
        let mut out = [0.0f32; 16];
        for col in 0..4 {
            for row in 0..4 {
                out[col * 4 + row] = a[row] * b[col * 4]
                    + a[4 + row] * b[col * 4 + 1]
                    + a[8 + row] * b[col * 4 + 2]
                    + a[12 + row] * b[col * 4 + 3];
            }
        }
        out
    }

    fn trs_ref(pos: [f32; 3], q: [f32; 4], scale: [f32; 3]) -> [f32; 16] {
        let [qx, qy, qz, qw] = q;
        let xx = qx * qx;
        let yy = qy * qy;
        let zz = qz * qz;
        let xy = qx * qy;
        let xz = qx * qz;
        let yz = qy * qz;
        let wx = qw * qx;
        let wy = qw * qy;
        let wz = qw * qz;
        [
            (1.0 - 2.0 * (yy + zz)) * scale[0],
            (2.0 * (xy + wz)) * scale[0],
            (2.0 * (xz - wy)) * scale[0],
            0.0,
            (2.0 * (xy - wz)) * scale[1],
            (1.0 - 2.0 * (xx + zz)) * scale[1],
            (2.0 * (yz + wx)) * scale[1],
            0.0,
            (2.0 * (xz + wy)) * scale[2],
            (2.0 * (yz - wx)) * scale[2],
            (1.0 - 2.0 * (xx + yy)) * scale[2],
            0.0,
            pos[0],
            pos[1],
            pos[2],
            1.0,
        ]
    }

    fn trs_y_ref(pos: [f32; 3], rot: f32, ws: f32, hs: f32) -> [f32; 16] {
        let (s, c) = rot.sin_cos();
        [
            c * ws,
            0.0,
            -s * ws,
            0.0,
            0.0,
            hs,
            0.0,
            0.0,
            s * ws,
            0.0,
            c * ws,
            0.0,
            pos[0],
            pos[1],
            pos[2],
            1.0,
        ]
    }

    let q_root = math::normalize_parenting_rotation([0.1, 0.25, -0.15, 0.94]);
    let root_scale = [1.25f32, 0.9, 1.1];
    let mut part_to_root_1 = identity_mat();
    part_to_root_1[0] = 0.8;
    part_to_root_1[5] = 1.2;
    part_to_root_1[10] = 0.9;
    part_to_root_1[12] = 0.5;
    part_to_root_1[13] = 2.0;
    part_to_root_1[14] = -0.3;

    // Prototype 0: 3 parts (2 LOD0 meshes + 1 LOD1 billboard); Prototype 1: legacy tree.
    let parts = [
        NativeTerrainTreePartDesc {
            proto_index: 0,
            part_index: 10,
            flags: TREE_PART_FLAG_HAS_LOD,
            lod_levels_mask: 1 << 0,
            lod_count: 2,
            lod_forced: -1,
            lod_size: 4.0,
            lod_local_ref: [0.2, 2.5, -0.1],
            root_rot: q_root,
            root_scale,
            part_to_root: identity_mat(),
            mesh_bounds_center: [0.0, 2.0, 0.0],
            mesh_bounds_extents: [1.5, 2.0, 1.5],
            bb_width: 0.0,
            bb_height: 0.0,
            bb_bottom: 0.0,
            lod_thresholds: [0.2, 0.02, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
        },
        NativeTerrainTreePartDesc {
            proto_index: 0,
            part_index: 11,
            flags: TREE_PART_FLAG_HAS_LOD,
            lod_levels_mask: 1 << 0,
            lod_count: 2,
            lod_forced: -1,
            lod_size: 4.0,
            lod_local_ref: [0.2, 2.5, -0.1],
            root_rot: q_root,
            root_scale,
            part_to_root: part_to_root_1,
            mesh_bounds_center: [0.1, 1.0, 0.2],
            mesh_bounds_extents: [1.0, 1.2, 1.0],
            bb_width: 0.0,
            bb_height: 0.0,
            bb_bottom: 0.0,
            lod_thresholds: [0.2, 0.02, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
        },
        NativeTerrainTreePartDesc {
            proto_index: 0,
            part_index: 12,
            flags: TREE_PART_FLAG_HAS_LOD | TREE_PART_FLAG_BILLBOARD,
            lod_levels_mask: 1 << 1,
            lod_count: 2,
            lod_forced: -1,
            lod_size: 4.0,
            lod_local_ref: [0.2, 2.5, -0.1],
            root_rot: q_root,
            root_scale,
            part_to_root: identity_mat(),
            mesh_bounds_center: [0.0; 3],
            mesh_bounds_extents: [0.0; 3],
            bb_width: 4.0,
            bb_height: 6.0,
            bb_bottom: -0.5,
            lod_thresholds: [0.2, 0.02, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
        },
        NativeTerrainTreePartDesc {
            proto_index: 1,
            part_index: 20,
            flags: TREE_PART_FLAG_LEGACY,
            lod_levels_mask: 0,
            lod_count: 0,
            lod_forced: -1,
            lod_size: 0.0,
            lod_local_ref: [0.0; 3],
            root_rot: q_root,
            root_scale,
            part_to_root: part_to_root_1,
            mesh_bounds_center: [0.0, 1.5, 0.0],
            mesh_bounds_extents: [1.0, 1.5, 1.0],
            bb_width: 0.0,
            bb_height: 0.0,
            bb_bottom: 0.0,
            lod_thresholds: [0.0; 8],
        },
    ];

    let mut rng = Rng(0x7EE_5EED_1234);
    let mut instances = Vec::with_capacity(600);
    for i in 0..600usize {
        instances.push(NativeTerrainTreeInstance {
            position: [
                rng.range(0.0, 1.0),
                rng.range(0.0, 0.2),
                rng.range(0.0, 1.0),
            ],
            width_scale: rng.range(0.6, 1.8),
            height_scale: rng.range(0.7, 1.9),
            rotation: rng.range(0.0, std::f32::consts::TAU),
            prototype_index: if i % 4 == 0 { 1 } else { 0 },
        });
    }

    let origin = [10.0f32, -2.0, 5.0];
    let terrain_size = [120.0f32, 20.0, 120.0];
    let handle = terrain_trees::rw_terrain_trees_upsert(
        0,
        origin.as_ptr(),
        terrain_size.as_ptr(),
        parts.as_ptr(),
        parts.len() as u32,
        instances.as_ptr(),
        instances.len() as u32,
    );
    assert_ne!(handle, 0);

    let params = NativeTerrainTreeCullParams {
        cam_pos: [65.0, 5.0, 65.0],
        tree_distance: 90.0,
        mesh_cutoff_sq: 30.0 * 30.0,
        has_atlas: 1,
        lod: NativeLodParams {
            cam_pos: [65.0, 5.0, 65.0],
            dist_or_scale_sq: 4.0,
            min_level: 0,
            orthographic: 0,
            has_camera: 1,
            _pad: 0,
        },
    };

    let mut draws = vec![NativeTerrainTreeVisibleDraw::default(); 2_000];
    let mut bbs = vec![NativeTerrainLegacyBillboard::default(); 1_000];
    let mut counts = NativeTerrainTreeCullCounts::default();

    // Warmup + parity check
    terrain_trees::rw_terrain_trees_cull(
        handle,
        &params,
        draws.as_mut_ptr(),
        draws.len() as u32,
        bbs.as_mut_ptr(),
        bbs.len() as u32,
        &mut counts,
    );
    assert!(counts.draw_count > 100);
    assert_eq!(counts.written_draws, counts.draw_count);

    // Verify strict (proto_index, part_index, tree_index) sort order AND exact matrix math.
    let root_mat_ref = trs_ref([0.0; 3], q_root, root_scale);
    let n_draws = counts.written_draws as usize;
    for k in 1..n_draws {
        let prev = (
            draws[k - 1].proto_index,
            draws[k - 1].part_index,
            draws[k - 1].tree_index,
        );
        let curr = (
            draws[k].proto_index,
            draws[k].part_index,
            draws[k].tree_index,
        );
        assert!(
            prev < curr,
            "terrain tree draws out of order at {k}: {prev:?} >= {curr:?}"
        );
    }
    for d in &draws[..n_draws] {
        let inst = instances[d.tree_index as usize];
        let wp = [
            origin[0] + inst.position[0] * terrain_size[0],
            origin[1] + inst.position[1] * terrain_size[1],
            origin[2] + inst.position[2] * terrain_size[2],
        ];
        if (d.flags & (TREE_PART_FLAG_BILLBOARD | TREE_PART_FLAG_LEGACY)) != 0 {
            let mut expected_t = identity_mat();
            expected_t[12] = wp[0];
            expected_t[13] = wp[1];
            expected_t[14] = wp[2];
            for m in 0..16 {
                assert!(
                    (d.model[m] - expected_t[m]).abs() < 1e-4,
                    "legacy/billboard tree {} part {} model[{m}] mismatch: {} vs {}",
                    d.tree_index,
                    d.part_index,
                    d.model[m],
                    expected_t[m]
                );
            }
            continue;
        }
        let p2r = if d.part_index == 10 {
            identity_mat()
        } else {
            part_to_root_1
        };
        let expected = mat_mul_ref(
            &mat_mul_ref(
                &trs_y_ref(wp, inst.rotation, inst.width_scale, inst.height_scale),
                &root_mat_ref,
            ),
            &p2r,
        );
        for m in 0..16 {
            assert!(
                (d.model[m] - expected[m]).abs() < 1e-4,
                "tree {} part {} model[{m}] mismatch: {} vs {}",
                d.tree_index,
                d.part_index,
                d.model[m],
                expected[m]
            );
        }
    }

    // Small draw_cap truncation must return the exact sorted prefix!
    let small_cap = 17usize;
    let mut small_draws = vec![NativeTerrainTreeVisibleDraw::default(); small_cap];
    let mut small_counts = NativeTerrainTreeCullCounts::default();
    terrain_trees::rw_terrain_trees_cull(
        handle,
        &params,
        small_draws.as_mut_ptr(),
        small_cap as u32,
        bbs.as_mut_ptr(),
        bbs.len() as u32,
        &mut small_counts,
    );
    assert_eq!(small_counts.draw_count, counts.draw_count);
    assert_eq!(small_counts.written_draws, small_cap as u32);
    for k in 0..small_cap {
        assert_eq!(
            (
                small_draws[k].proto_index,
                small_draws[k].part_index,
                small_draws[k].tree_index
            ),
            (
                draws[k].proto_index,
                draws[k].part_index,
                draws[k].tree_index
            ),
            "truncated terrain tree prefix mismatch at {k}"
        );
    }

    // Steady-state zero heap allocations!
    let (_, alloc_cull) = test_alloc::measure(|| {
        terrain_trees::rw_terrain_trees_cull(
            handle,
            &params,
            draws.as_mut_ptr(),
            draws.len() as u32,
            bbs.as_mut_ptr(),
            bbs.len() as u32,
            &mut counts,
        );
    });
    assert_eq!(
        (alloc_cull.allocs, alloc_cull.bytes),
        (0, 0),
        "terrain_trees_cull allocated in steady state"
    );

    // Duplicate part_index fallback must still sort cleanly by (proto_index, part_index, tree_index).
    let mut dup_parts = parts;
    dup_parts[1].part_index = dup_parts[0].part_index;
    let dup_handle = terrain_trees::rw_terrain_trees_upsert(
        0,
        origin.as_ptr(),
        terrain_size.as_ptr(),
        dup_parts.as_ptr(),
        dup_parts.len() as u32,
        instances.as_ptr(),
        64,
    );
    let mut dup_counts = NativeTerrainTreeCullCounts::default();
    terrain_trees::rw_terrain_trees_cull(
        dup_handle,
        &params,
        draws.as_mut_ptr(),
        draws.len() as u32,
        bbs.as_mut_ptr(),
        bbs.len() as u32,
        &mut dup_counts,
    );
    for k in 1..dup_counts.written_draws as usize {
        let prev = (
            draws[k - 1].proto_index,
            draws[k - 1].part_index,
            draws[k - 1].tree_index,
        );
        let curr = (
            draws[k].proto_index,
            draws[k].part_index,
            draws[k].tree_index,
        );
        assert!(
            prev <= curr,
            "duplicate-part terrain tree sort failed at {k}"
        );
    }

    // Reset must shrink all retained storage & scratch back to 0 bytes.
    assert!(terrain_trees::terrain_trees_retained_bytes() > 0);
    terrain_trees::reset_all();
    assert_eq!(
        terrain_trees::terrain_trees_retained_bytes(),
        0,
        "terrain_trees::reset_all leaked retained capacity"
    );
}

// ---------------------------------------------------------------------------
// 10. DrawTable property-reuse fast path, wind profile gating & 32-bit exact opaque sort
// ---------------------------------------------------------------------------

#[test]
fn draw_table_property_reuse_wind_gate_and_32bit_opaque_sort_parity() {
    use crate::draw_table::{
        NativeDrawStringIds, NativeWindProfileRange, NativeWindProp, PER_OBJECT_LIGHT_PROBE,
    };

    // (a) Verify exact 32-bit opaque sort (both multi-field 32-bit and single-field 32-bit span)
    // and fused Key64Idx 22/33/44-bit paths match introsort reference.
    let opaque_criteria = SORT_CRITERIA_SORTING_LAYER
        | SORT_CRITERIA_RENDER_QUEUE
        | SORT_CRITERIA_QUANTIZED_FRONT_TO_BACK
        | SORT_CRITERIA_OPTIMIZE_STATE_CHANGES;
    let mut rng = Rng(0x32B1_7507_CAFE_BABE);

    for case in 0..4usize {
        let n = 700usize;
        let mut keys = Vec::with_capacity(n);
        for i in 0..n {
            let mut k = NativeSortKey {
                high_key: 0x8000_0000_8000_0000,
                queue_dist: ((2000u32 ^ 0x8000_0000) as u64) << 32,
                variant_key: 1,
                state_mat: 1,
                mesh: 1,
                sequence: (n - i) as i64, // reversed sequence to test `!seq_strict` too
                shader_id: 1,
                submesh_or_index_start: 0,
                index: i as i32,
                queue: 2000,
                ..Default::default()
            };
            match case {
                0 => {
                    // Exactly 32 bits in a single field (`submesh_or_index_start` spans 0..=u32::MAX).
                    k.submesh_or_index_start = if i == 0 {
                        0
                    } else if i == 1 {
                        u32::MAX
                    } else {
                        rng.next_u32()
                    };
                }
                1 => {
                    // Multi-field totaling exactly 32 bits: dk(8) + sh(4) + var(4) + mat(6) + mesh(8) + sub(2) = 32.
                    k.queue_dist |= (rng.next_u32() % 256) as u64;
                    k.shader_id = 1 + (rng.next_u32() % 16);
                    k.variant_key =
                        ((rng.next_u32() % 16) as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
                    k.state_mat = 1 + (rng.next_u32() % 64) as u64;
                    k.mesh = 1 + (rng.next_u32() % 256) as u64;
                    k.submesh_or_index_start = rng.next_u32() % 4;
                    k.sequence = i as i64; // strict sequence path
                }
                2 => {
                    // 33 bits -> enters fused 3x11-bit Key64Idx path.
                    k.queue_dist |= (rng.next_u32() % 512) as u64; // 9 bits
                    k.shader_id = 1 + (rng.next_u32() % 16); // 4 bits
                    k.state_mat = 1 + (rng.next_u32() % 256) as u64; // 8 bits
                    k.mesh = 1 + (rng.next_u32() % 4096) as u64; // 12 bits -> total 33
                    k.sequence = i as i64;
                }
                _ => {
                    // 40 bits -> enters fused 4x11-bit Key64Idx path.
                    k.queue_dist |= (rng.next_u32() % 1024) as u64; // 10 bits
                    k.mesh = 1 + (rng.next_u64() & 0x3FFF_FFFF); // 30 bits -> total 40
                }
            }
            keys.push(k);
        }

        let mut expected = keys.clone();
        expected.sort_by(|a, b| {
            a.high_key
                .cmp(&b.high_key)
                .then_with(|| a.queue_dist.cmp(&b.queue_dist))
                .then_with(|| a.shader_id.cmp(&b.shader_id))
                .then_with(|| a.variant_key.cmp(&b.variant_key))
                .then_with(|| a.state_mat.cmp(&b.state_mat))
                .then_with(|| a.mesh.cmp(&b.mesh))
                .then_with(|| a.submesh_or_index_start.cmp(&b.submesh_or_index_start))
                .then_with(|| a.sequence.cmp(&b.sequence))
        });

        let mut actual = keys;
        draw_table::sort_keys_in_place(&mut actual, &[], opaque_criteria);
        for idx in 0..n {
            assert_eq!(
                actual[idx].index, expected[idx].index,
                "opaque radix sort case {case} diverged at {idx}"
            );
        }
    }

    // (b) Verify DrawTable property-reuse fast path + no-props reset + wind_profile gating.
    let mut rw = RenderWorld::default();
    rw.draw_string_ids = NativeDrawStringIds {
        rendering_layer: 101,
        sh: [200, 201, 202, 203, 204, 205, 206],
        ..Default::default()
    };
    rw.wind_profiles.set(
        &[
            NativeWindProfileRange { offset: 0, len: 0 },
            NativeWindProfileRange { offset: 0, len: 1 },
            NativeWindProfileRange { offset: 1, len: 1 },
        ],
        &[
            NativeWindProp {
                str_id: 300,
                value: [1.0, 2.0, 3.0, 4.0],
            },
            NativeWindProp {
                str_id: 300,
                value: [5.0, 6.0, 7.0, 8.0],
            },
        ],
    );

    // 4 renderers:
    // 0: SH lighting (2 submeshes sharing the exact same `lighting_index` -> second submesh MUST hit reuse fast path!)
    // 1: No lighting, default RLM (no-props fast path -> MUST reset prev_props!)
    // 2: Same SH lighting as 0 (different slot_lighting entry, identical bytes -> byte-compare reuse)
    // 3: Wind profile 1 and slot 4: Wind profile 2 with `per_object_data == 0` -> MUST NOT merge auto-instance!
    let mut vis = Vec::new();
    let mut seq = 1i64;
    let make_entry = |slot: u32, submesh: i32, auto_inst: bool| NativeDrawEntry {
        mesh_handle: 10,
        material_handle: 20,
        variant_key: 1,
        high_key: 0x8000_0000_8000_0000,
        state_mat: 20 ^ 0x8000_0000,
        triangles: 12,
        vertices: 24,
        queue_key: 2000u32 ^ 0x8000_0000,
        shader_id_key: 1,
        submesh_or_index_start: submesh as u32,
        submesh,
        static_batch_root_id: -1,
        rendering_layer_mask: 1,
        queue: 2000,
        pass_count: 1,
        flags: ENTRY_FLAG_HAS_MODEL
            | if auto_inst {
                ENTRY_FLAG_AUTO_INSTANCING
            } else {
                0
            },
        material_slot: 1,
        renderer_slot: slot,
        model: identity_mat(),
        tagged_block_idx: 0,
        ..Default::default()
    };

    let mut sh_light = NativeSlotLighting::default();
    sh_light.flags = SLOT_LIGHT_HAS_SH;
    sh_light.sh[0] = [0.25, 0.5, 0.75, 1.0];

    for i in 0..5usize {
        let s = rw.renderers.add(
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
            [i as f32, 0.0, 5.0],
            [1.0; 3],
        );
        vis.push(s);
    }

    // Slot 0: 2 submeshes sharing `sh_light`
    let e0_a = make_entry(vis[0], 0, false);
    let e0_b = make_entry(vis[0], 1, false);
    rw.draw_table_mut(0).set_slot(
        vis[0],
        1,
        DRAW_SLOT_NATIVE,
        ptr::null_mut(),
        0,
        0,
        &[e0_a, e0_b],
        Some(&sh_light),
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
    // Slot 1: no lighting (breaks property reuse)
    let e1 = make_entry(vis[1], 0, false);
    rw.draw_table_mut(0).set_slot(
        vis[1],
        1,
        DRAW_SLOT_NATIVE,
        ptr::null_mut(),
        0,
        0,
        &[e1],
        None,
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
    // Slot 2: identical SH lighting (must NOT reuse after no-props slot 1, so re-emits full SH!)
    let e2 = make_entry(vis[2], 0, false);
    rw.draw_table_mut(0).set_slot(
        vis[2],
        1,
        DRAW_SLOT_NATIVE,
        ptr::null_mut(),
        0,
        0,
        &[e2],
        Some(&sh_light),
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

    let emit_params = NativeVisibleEmitParams {
        sequence_start: 1,
        stamp: 1,
        layer_mask: u32::MAX,
        rendering_layer_mask: u32::MAX,
        range_low: 0,
        range_high: 5000,
        sorting_criteria: SORT_CRITERIA_NONE,
        per_object_data: PER_OBJECT_LIGHT_PROBE,
        global_keyword_bits: 0,
        default_rendering_layer_mask: 1,
        rendering_layer_str_id: 101,
        cam_pos: [0.0; 3],
        cam_axis: [0.0, 0.0, 1.0],
        sorting_layer_min: i16::MIN,
        sorting_layer_max: i16::MAX,
        all_sorting_layers: 1,
        exclude_motion_object: 0,
        use_queue: 1,
        use_front_to_back: 0,
        optimize_state: 0,
        allow_auto_instancing: 0,
        srp_batcher_set_pass: 0,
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

    let res = unsafe { draw_table::collect_and_emit_visible(&mut rw, 0, &vis[..3], &emit_params) };
    assert_eq!(res.emitted_direct, 1);
    let stream =
        unsafe { std::slice::from_raw_parts(res.stream_bytes_ptr, res.stream_bytes_len as usize) };
    // Draw 0: 134 header + 7 * 21 (SH vec4s) = 281 bytes
    // Draw 1 (reuse fast path): 130 bytes with flag 32 (`GFX_DRAW_FLAG_REUSE_PROPERTIES`)
    // Draw 2 (no-props fast path): 134 bytes with prop_count == 0
    // Draw 3 (re-emits full SH since Draw 2 cleared prev_props!): 281 bytes
    assert_eq!(stream.len(), 281 + 130 + 134 + 281);
    assert_eq!(stream[113], 0, "draw 0 must not set REUSE_PROPERTIES");
    assert_eq!(
        stream[281 + 113],
        32,
        "draw 1 must set REUSE_PROPERTIES via fast path"
    );
    assert_eq!(
        stream[281 + 130 + 113],
        0,
        "draw 2 (no-props) must not set REUSE_PROPERTIES"
    );
    assert_eq!(
        stream[281 + 130 + 134 + 113],
        0,
        "draw 3 after no-props must emit full properties"
    );

    // Now test wind-profile gating with `per_object_data == 0` and auto-instancing enabled!
    let mut wind1 = NativeSlotLighting::default();
    wind1.wind_profile_id = 1;
    let mut wind2 = NativeSlotLighting::default();
    wind2.wind_profile_id = 2;
    let e3 = make_entry(vis[3], 0, true);
    let e4 = make_entry(vis[4], 0, true);
    rw.draw_table_mut(1).set_slot(
        vis[3],
        1,
        DRAW_SLOT_NATIVE,
        ptr::null_mut(),
        0,
        0,
        &[e3],
        Some(&wind1),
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
    rw.draw_table_mut(1).set_slot(
        vis[4],
        1,
        DRAW_SLOT_NATIVE,
        ptr::null_mut(),
        0,
        0,
        &[e4],
        Some(&wind2),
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
    let mut wind_params = emit_params;
    wind_params.per_object_data = 0;
    wind_params.allow_auto_instancing = 1;
    let wres =
        unsafe { draw_table::collect_and_emit_visible(&mut rw, 1, &vis[3..5], &wind_params) };
    let segs =
        unsafe { std::slice::from_raw_parts(wres.segments_ptr, wres.segment_count as usize) };
    assert_eq!(segs.len(), 1);
    // Distinct wind profiles MUST NOT coalesce into 1 auto-instanced draw!
    assert_eq!(
        segs[0].draw_commands, 2,
        "distinct wind profiles must split auto-instancing even when per_object_data == 0"
    );
    // Each draw must carry 1 wind vec4 property (134 + 21 = 155 bytes each -> 310 total).
    assert_eq!(wres.stream_bytes_len, 310);
}

// ---------------------------------------------------------------------------
// 11. Shadow split BVH fast paths (no hull planes, all-caster vs mixed, mark_visible 0/1)
// ---------------------------------------------------------------------------

#[test]
fn shadow_split_bvh_fast_path_vs_brute_force_parity() {
    let mut rng = Rng(0x54AD_0000_9876);
    let mut rw = RenderWorld::default();
    let n = 1_200usize;
    for i in 0..n {
        let smode = match i % 4 {
            0 => SHADOW_CASTING_OFF,
            1 => SHADOW_CASTING_ON,
            2 => SHADOW_CASTING_TWO_SIDED,
            _ => SHADOW_CASTING_SHADOWS_ONLY,
        };
        rw.renderers.add(
            RENDERER_FLAG_ACTIVE | RENDERER_FLAG_TRUSTS_BOUNDS | RENDERER_FLAG_TRUSTS_SHADOW_BOUNDS,
            (i % 4) as u8,
            smode,
            1,
            0,
            -1,
            0,
            0,
            ptr::null_mut(),
            0,
            [0.0; 3],
            [1.0; 3],
            [
                rng.range(-50.0, 50.0),
                rng.range(-10.0, 10.0),
                rng.range(-50.0, 50.0),
            ],
            [rng.range(0.5, 2.5); 3],
        );
    }

    let split_planes = make_box_planes(0.0, 0.0, 0.0, 25.0, 15.0, 25.0);
    let hull_planes_src = make_box_planes(5.0, 0.0, -5.0, 30.0, 20.0, 30.0);
    let mut hull_planes = [NativePlane::default(); 18];
    hull_planes[..6].copy_from_slice(&hull_planes_src[..6]);

    let base = ShadowSplitCullParams {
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
        planes: split_planes,
        check_cascade: 0,
        cascade_split: 0,
        cascade_exclusion_mask: 0,
        cascade_right: [1.0, 0.0, 0.0],
        cascade_up: [0.0, 1.0, 0.0],
        cascade_along: [0.0, 0.0, 1.0],
        shadow_frustum: [
            split_planes[0],
            split_planes[1],
            split_planes[2],
            split_planes[3],
            split_planes[4],
            split_planes[5],
        ],
        cascade_spheres: [[0.0; 4]; 4],
        cascade_projected: [[0.0; 3]; 4],
        cascade_blend: [0.9; 4],
        effective_layer_distances: [0.0; 32],
        has_layer_distances: 0,
        layer_cull_spherical: 0,
        cam_pos: [0.0, 5.0, -40.0],
        cam_forward: [0.0, 0.0, 1.0],
        frame_count: 10,
        mark_visible: 0,
        transform_measured: 1,
        bounds_measured: 1,
        force_brute_force: 0,
        hull_plane_count: 0,
        hull_planes,
        is_point: 0,
        is_spot: 0,
        light_pos: [0.0; 3],
        range_sq: 0.0,
        exclude_lightmapped: 0,
        scene_culling_mask: u64::MAX,
    };

    let mut vis_bvh = vec![0u32; n];
    let mut new_bvh = vec![0u32; n];
    let mut vis_ref = vec![0u32; n];
    let mut new_ref = vec![0u32; n];

    for &(hull_cnt, mark_vis, layer_mask) in &[
        (0u32, 0i32, u32::MAX),
        (0u32, 1i32, u32::MAX),
        (6u32, 0i32, u32::MAX),
        (0u32, 0i32, 0b0101u32),
    ] {
        let mut pb = base;
        pb.hull_plane_count = hull_cnt;
        pb.mark_visible = mark_vis;
        pb.filter_layer_mask = layer_mask;
        let mut pr = pb;
        pr.force_brute_force = 1;
        pr.mark_visible = 0;

        let cb = culling::cull_shadow_split(&mut rw, &pb, &mut vis_bvh, &mut new_bvh);
        let cr = culling::cull_shadow_split(&mut rw, &pr, &mut vis_ref, &mut new_ref);
        assert_eq!(cb.visible_count, cr.visible_count);
        assert_eq!(
            &vis_bvh[..cb.visible_count as usize],
            &vis_ref[..cr.visible_count as usize],
            "shadow split BVH fast-path mismatch for hull={hull_cnt} mark={mark_vis} mask={layer_mask:#x}"
        );
    }
}

// ---------------------------------------------------------------------------
// 12. SpriteBatch NEON position parity (-0.0 / NaN) & evicted entry capacity cap
// ---------------------------------------------------------------------------

#[test]
fn sprite_batch_neon_signed_zero_nan_and_eviction_cap() {
    let mut cache = SpriteMeshCache::new();
    let idx: [u32; 6] = [0, 1, 2, 0, 2, 3];
    // Mesh 1: all -0.0 positions -> must report `all_positions_zero == true` even after affine scale.
    let neg_zero_pos = [[-0.0f32, -0.0, -0.0]; 4];
    cache.cache_mesh(
        1,
        &neg_zero_pos,
        &[],
        &[],
        &[],
        &[],
        &[],
        &[],
        &[],
        false,
        &idx,
        true,
    );

    // Mesh 2: arbitrary non-zero quad -> verify exact IEEE non-FMA bit parity vs scalar.
    let quad_pos = [
        [-0.37f32, -0.53, 0.19],
        [0.41, -0.29, -0.11],
        [0.67, 0.73, 0.31],
        [-0.83, 0.47, -0.23],
    ];
    cache.cache_mesh(
        2,
        &quad_pos,
        &[],
        &[],
        &[],
        &[],
        &[],
        &[],
        &[],
        false,
        &idx,
        true,
    );

    // Mesh 3: contains a NaN coordinate -> must report `all_positions_zero == false`.
    let nan_pos = [[0.0f32, 0.0, 0.0], [f32::NAN, 0.0, 0.0], [0.0; 3], [0.0; 3]];
    cache.cache_mesh(
        3,
        &nan_pos,
        &[],
        &[],
        &[],
        &[],
        &[],
        &[],
        &[],
        false,
        &idx,
        true,
    );

    let rot_mat = [
        0.8660254f32,
        0.5,
        0.0,
        0.0,
        -0.5,
        0.8660254,
        0.0,
        0.0,
        0.0,
        0.0,
        1.5,
        0.0,
        0.0,
        0.0,
        0.0,
        1.0,
    ];
    let item_nz = NativeSpriteBatchItem {
        mesh_handle: 1,
        model: rot_mat,
        color: [1.0; 4],
        bake_color: 0,
        mirrored: 0,
        _pad: [0; 2],
    };
    let mut vb = vec![0u8; SoaSections::of(8).total_bytes as usize];
    let mut ib = Vec::new();
    let all_zero =
        sprite_batch::pack_sprite_chunk_soa(&cache, &[item_nz, item_nz], 8, 12, &mut vb, &mut ib);
    assert!(
        all_zero,
        "transformed -0.0 positions must report all_positions_zero == true"
    );

    let item_nan = NativeSpriteBatchItem {
        mesh_handle: 3,
        model: rot_mat,
        color: [1.0; 4],
        bake_color: 0,
        mirrored: 0,
        _pad: [0; 2],
    };
    let nan_zero =
        sprite_batch::pack_sprite_chunk_soa(&cache, &[item_nan, item_nz], 8, 12, &mut vb, &mut ib);
    assert!(
        !nan_zero,
        "NaN vertex must report all_positions_zero == false"
    );

    let mut xform = rot_mat;
    xform[12] = 12.345;
    xform[13] = -6.789;
    xform[14] = 3.21;
    let item_q = NativeSpriteBatchItem {
        mesh_handle: 2,
        model: xform,
        color: [1.0; 4],
        bake_color: 0,
        mirrored: 0,
        _pad: [0; 2],
    };
    let q_zero =
        sprite_batch::pack_sprite_chunk_soa(&cache, &[item_q, item_q], 8, 12, &mut vb, &mut ib);
    assert!(!q_zero);
    for (vi, p) in quad_pos.iter().enumerate() {
        let ex = xform[0] * p[0] + xform[4] * p[1] + xform[8] * p[2] + xform[12];
        let ey = xform[1] * p[0] + xform[5] * p[1] + xform[9] * p[2] + xform[13];
        let ez = xform[2] * p[0] + xform[6] * p[1] + xform[10] * p[2] + xform[14];
        let off = vi * 12;
        let gx = f32::from_le_bytes(vb[off..off + 4].try_into().unwrap());
        let gy = f32::from_le_bytes(vb[off + 4..off + 8].try_into().unwrap());
        let gz = f32::from_le_bytes(vb[off + 8..off + 12].try_into().unwrap());
        assert_eq!(gx.to_bits(), ex.to_bits(), "NEON x mismatch at v{vi}");
        assert_eq!(gy.to_bits(), ey.to_bits(), "NEON y mismatch at v{vi}");
        assert_eq!(gz.to_bits(), ez.to_bits(), "NEON z mismatch at v{vi}");
    }

    // Evicting a giant batch (>4096 items) must cap retained free-entry capacity cleanly.
    let mut pool = SpriteBatchPool::default();
    let giant_items = vec![item_q; 5_000];
    let mut chunks = vec![NativeSpriteBatchChunk::default(); 8];
    let mut giant_vb = vec![0u8; SoaSections::of(20_000).total_bytes as usize];
    let mut giant_ib = Vec::new();
    let c = sprite_batch::build_sprite_batch(
        &cache,
        &mut pool,
        &giant_items,
        &mut chunks,
        |_h, v, _i, pack| {
            let bytes = SoaSections::of(v).total_bytes as usize;
            let _ = pack(&mut giant_vb[..bytes], &mut giant_ib);
        },
    );
    assert_eq!(c, 1);
    let mut retired = Vec::new();
    for _ in 0..10 {
        pool.end_frame(&mut retired);
    }
    pool.release_all(&mut retired);
    assert_eq!(pool.pool_retained_bytes(), 0);
}

// ---------------------------------------------------------------------------
// 13. Huge skinning (>128 chunks) TLS chunk-bounds reuse & NEON NaN/Inf bounds parity
// ---------------------------------------------------------------------------

#[test]
fn skinning_huge_mesh_chunk_bounds_and_neon_nan_bounds_parity() {
    // (a) Verify NEON bounds initialization (+inf / -inf) matches exact `(min < p) ? min : p`
    // scalar semantics on NaN at vertex 0, single `-0.0` vertex, and Inf/NaN combinations across
    // skinned and unskinned paths.
    let edge_pos = [
        [f32::NAN, 10.0, -0.0f32],
        [-3.0, 2.0, -5.0],
        [4.0, -2.0, 1.0],
        [0.0, 0.0, 0.0],
    ];
    let weights = [NativeBoneWeight {
        weight0: 1.0,
        weight1: 0.0,
        weight2: 0.0,
        weight3: 0.0,
        bone_index0: 0,
        bone_index1: 0,
        bone_index2: 0,
        bone_index3: 0,
    }; 4];
    let mats = [identity_mat()];
    let ref_bounds = |pts: &[[f32; 3]]| -> NativeSkinBounds {
        let mut min = pts[0];
        let mut max = pts[0];
        for p in &pts[1..] {
            for a in 0..3 {
                if !(min[a] < p[a]) {
                    min[a] = p[a];
                }
                if !(max[a] > p[a]) {
                    max[a] = p[a];
                }
            }
        }
        NativeSkinBounds { min, max }
    };
    for &(max_bones, extra_flags) in &[
        (1u32, SKIN_FLAG_IS_SKINNED),
        (2u32, SKIN_FLAG_IS_SKINNED),
        (4u32, SKIN_FLAG_IS_SKINNED),
        (4u32, 0u32), // unskinned blend-shape-only copy
    ] {
        let mut dst_p = [[0.0f32; 3]; 4];
        let mut bounds = NativeSkinBounds::default();
        let job = NativeSkinJob {
            vertex_count: 4,
            flags: extra_flags
                | SKIN_FLAG_COMPUTE_BOUNDS
                | SKIN_FLAG_SAME_NORMAL_MAT
                | SKIN_FLAG_FORCE_SINGLE_THREAD,
            max_bones,
            bone_count: 1,
            src_positions: edge_pos.as_ptr(),
            dst_positions: dst_p.as_mut_ptr(),
            src_normals: ptr::null(),
            dst_normals: ptr::null_mut(),
            src_tangents: ptr::null(),
            dst_tangents: ptr::null_mut(),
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
            blend_terms: ptr::null(),
            blend_term_count: 0,
            _pad: 0,
            out_bounds: &mut bounds,
        };
        unsafe { skinning::skin_mesh(&job) };
        let expected = ref_bounds(&dst_p);
        for a in 0..3 {
            assert!(
                f32_bit_eq(bounds.min[a], expected.min[a]),
                "max_bones={max_bones} extra={extra_flags} min[{a}]: {} vs {}",
                bounds.min[a],
                expected.min[a]
            );
            assert!(
                f32_bit_eq(bounds.max[a], expected.max[a]),
                "max_bones={max_bones} extra={extra_flags} max[{a}]: {} vs {}",
                bounds.max[a],
                expected.max[a]
            );
        }
        assert!(f32_bit_eq(bounds.min[0], -3.0));
        assert!(f32_bit_eq(bounds.max[0], 4.0));
    }

    // Also verify `transform_vertices` (NEON `transform_range`) on NaN at vertex 0.
    {
        let mut dst_t = [[0.0f32; 3]; 4];
        let mut t_bounds = NativeSkinBounds::default();
        unsafe {
            skinning::transform_vertices(
                4,
                &mats[0],
                edge_pos.as_ptr(),
                dst_t.as_mut_ptr(),
                ptr::null(),
                ptr::null_mut(),
                ptr::null(),
                ptr::null_mut(),
                &mut t_bounds,
                true,
            );
        }
        let expected = ref_bounds(&dst_t);
        for a in 0..3 {
            assert!(f32_bit_eq(t_bounds.min[a], expected.min[a]));
            assert!(f32_bit_eq(t_bounds.max[a], expected.max[a]));
        }
    }

    // Single `-0.0` vertex must preserve `-0.0` sign bit in both min and max (verifying +inf/-inf init).
    let neg_zero_pos = [[-0.0f32, -0.0f32, -0.0f32]];
    let mut dst_nz = [[0.0f32; 3]; 1];
    let mut nz_bounds = NativeSkinBounds::default();
    let nz_job = NativeSkinJob {
        vertex_count: 1,
        flags: SKIN_FLAG_IS_SKINNED
            | SKIN_FLAG_COMPUTE_BOUNDS
            | SKIN_FLAG_SAME_NORMAL_MAT
            | SKIN_FLAG_FORCE_SINGLE_THREAD,
        max_bones: 4,
        bone_count: 1,
        src_positions: neg_zero_pos.as_ptr(),
        dst_positions: dst_nz.as_mut_ptr(),
        src_normals: ptr::null(),
        dst_normals: ptr::null_mut(),
        src_tangents: ptr::null(),
        dst_tangents: ptr::null_mut(),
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
        blend_terms: ptr::null(),
        blend_term_count: 0,
        _pad: 0,
        out_bounds: &mut nz_bounds,
    };
    unsafe { skinning::skin_mesh(&nz_job) };
    for axis in 0..3 {
        assert!(f32_bit_eq(nz_bounds.min[axis], dst_nz[0][axis]));
        assert!(f32_bit_eq(nz_bounds.max[axis], dst_nz[0][axis]));
    }

    // (b) Huge mesh (> 32,768 verts -> > 128 chunks of 256) exercises parallel_reduce_chunk_bounds
    // TLS `CHUNK_BOUNDS_SCRATCH` reuse without per-call heap Vec allocation.
    let nv = 34_000usize;
    let src_big: Vec<[f32; 3]> = (0..nv)
        .map(|i| [(i as f32) * 0.01, -((i % 97) as f32), (i % 53) as f32])
        .collect();
    let weights_big = vec![
        NativeBoneWeight {
            weight0: 0.6,
            weight1: 0.4,
            weight2: 0.0,
            weight3: 0.0,
            bone_index0: 0,
            bone_index1: 0,
            bone_index2: 0,
            bone_index3: 0,
        };
        nv
    ];
    let mut dst_big = vec![[0.0f32; 3]; nv];
    let mut big_bounds = NativeSkinBounds::default();
    let big_job = NativeSkinJob {
        vertex_count: nv as u32,
        flags: SKIN_FLAG_IS_SKINNED | SKIN_FLAG_COMPUTE_BOUNDS | SKIN_FLAG_SAME_NORMAL_MAT,
        max_bones: 2,
        bone_count: 1,
        src_positions: src_big.as_ptr(),
        dst_positions: dst_big.as_mut_ptr(),
        src_normals: ptr::null(),
        dst_normals: ptr::null_mut(),
        src_tangents: ptr::null(),
        dst_tangents: ptr::null_mut(),
        fixed_weights: weights_big.as_ptr(),
        var_counts: ptr::null(),
        var_counts_len: 0,
        var_influences_len: 0,
        var_offsets: ptr::null(),
        var_influences: ptr::null(),
        matrices: mats.as_ptr(),
        normal_matrices: mats.as_ptr(),
        fallback: identity_mat(),
        normal_fallback: identity_mat(),
        blend_terms: ptr::null(),
        blend_term_count: 0,
        _pad: 0,
        out_bounds: &mut big_bounds,
    };
    unsafe { skinning::skin_mesh(&big_job) };
    assert!((big_bounds.min[0] - 0.0).abs() < 1e-4);
    assert!((big_bounds.max[0] - ((nv - 1) as f32) * 0.01).abs() < 1e-2);
    assert!((big_bounds.min[1] - (-96.0)).abs() < 1e-4);
    assert!((big_bounds.max[2] - 52.0).abs() < 1e-4);
    // Calling again reuses the TLS scratch cleanly.
    unsafe { skinning::skin_mesh(&big_job) };
    skinning::reset_retained_store();
}

// ---------------------------------------------------------------------------
// 14. Particle batch O(N) duplicate mesh_handle detection (> 8 jobs)
// ---------------------------------------------------------------------------

#[test]
fn particle_mesh_batch_duplicate_mesh_handle_many_jobs() {
    use crate::particle_mesh::{
        BATCH_JOB_QUADS, NativeParticleMeshBatchJob, NativeParticleMeshBatchRequest,
        ParticleGpuIndexCache, build_batch_parallel_cached,
    };

    let _pm_guard = particle_mesh::staging::test_global_lock();
    particle_mesh::staging::ffi_reset_buffers();

    let parts = [NativeParticle {
        position: [0.0, 1.0, 2.0],
        start_size: [0.5; 3],
        start_color: [255; 4],
        start_lifetime: 5.0,
        lifetime: 2.5,
        inv_start_lifetime: 0.2,
        age_percent: 50.0,
        random_seed: 1,
        ..Default::default()
    }; 4];
    let cfg = NativeParticleBuildConfig {
        render_mode: RENDER_MODE_BILLBOARD,
        sort_mode: SORT_MODE_NONE,
        flags: BUILD_FLAG_STREAM_COLORS | BUILD_FLAG_FAST_DEFAULT_UV,
        stream_count: 3,
        uv_channel_count: 1,
        to_world: identity_mat(),
        local_frame: identity_mat(),
        emitter_scale: [1.0; 3],
        system_rotation: math::QUAT_IDENTITY,
        output_rotation: math::QUAT_IDENTITY,
        view: NativeParticleView {
            position: [0.0, 0.0, -10.0],
            forward: [0.0, 0.0, 1.0],
            right: [1.0, 0.0, 0.0],
            up: [0.0, 1.0, 0.0],
            ..Default::default()
        },
        ..Default::default()
    };
    let quad_cfgs = [cfg];
    let curves = vec![
        NativeCurve {
            mode: CURVE_MODE_CONSTANT,
            scalar: 1.0,
            ..Default::default()
        };
        particle_mesh::MESH_CURVE_SLOTS
    ];
    let grads = vec![particle_mesh::NativeGradient::default(); particle_mesh::MESH_GRADIENT_SLOTS];
    // Position (0), Color (3), UV (4)
    let streams: [u8; 3] = [0, 3, 4];

    // 12 jobs (> 8 threshold -> exercises O(N) FastU64Set duplicate detection!).
    // Pass 1: unique handles to populate `gpu_cache`.
    let make_jobs = |dup_job9: bool| -> Vec<NativeParticleMeshBatchJob> {
        (0..12u64)
            .map(|i| {
                let mh = if dup_job9 && i == 9 { 1002 } else { 1000 + i };
                NativeParticleMeshBatchJob {
                    mesh_handle: mh,
                    material_handle: 0,
                    particles: parts.as_ptr(),
                    custom1: ptr::null(),
                    custom2: ptr::null(),
                    particle_count: parts.len() as u32,
                    custom1_len: 0,
                    custom2_len: 0,
                    needed_verts: 16,
                    needed_indices: 24,
                    cfg_index: 0,
                    curve_offset: 0,
                    curve_count: curves.len() as u32,
                    gradient_offset: 0,
                    gradient_count: grads.len() as u32,
                    sprite_rect_offset: 0,
                    sprite_rect_count: 0,
                    stream_offset: 0,
                    source_mesh_offset: 0,
                    source_mesh_count: 0,
                    trail_input_offset: 0,
                    trail_input_count: 0,
                    kind: BATCH_JOB_QUADS,
                    uv_channel_mask: 1,
                    _pad0: 0,
                    _pad1: 0,
                }
            })
            .collect()
    };

    let make_req = |jobs: &[NativeParticleMeshBatchJob],
                    results: &mut [NativeParticleMeshResult],
                    status: &mut [u8]| NativeParticleMeshBatchRequest {
        struct_size: std::mem::size_of::<NativeParticleMeshBatchRequest>() as u32,
        job_size: std::mem::size_of::<NativeParticleMeshBatchJob>() as u32,
        jobs: jobs.as_ptr(),
        job_count: jobs.len() as u32,
        quad_cfg_count: quad_cfgs.len() as u32,
        quad_cfgs: quad_cfgs.as_ptr(),
        trail_cfgs: ptr::null(),
        trail_cfg_count: 0,
        curve_count: curves.len() as u32,
        curves: curves.as_ptr(),
        keys: ptr::null(),
        key_count: 0,
        gradient_count: grads.len() as u32,
        gradients: grads.as_ptr(),
        color_keys: ptr::null(),
        color_key_count: 0,
        alpha_key_count: 0,
        alpha_keys: ptr::null(),
        sprite_rects: ptr::null(),
        sprite_rect_count: 0,
        stream_count: streams.len() as u32,
        streams: streams.as_ptr(),
        source_meshes: ptr::null(),
        source_mesh_count: 0,
        trail_input_count: 0,
        trail_inputs: ptr::null(),
        trail_points: ptr::null(),
        trail_point_count: 0,
        trail_time_count: 0,
        trail_times: ptr::null(),
        ribbon_widths: ptr::null(),
        ribbon_colors: ptr::null(),
        ribbon_elem_count: 0,
        _pad: 0,
        out_results: results.as_mut_ptr(),
        out_status: status.as_mut_ptr(),
    };

    let mut gpu_cache = ParticleGpuIndexCache::default();
    let jobs_unique = make_jobs(false);
    let mut results = vec![NativeParticleMeshResult::default(); jobs_unique.len()];
    let mut status = vec![0u8; jobs_unique.len()];
    let req1 = make_req(&jobs_unique, &mut results, &mut status);
    let out1 = unsafe {
        build_batch_parallel_cached(
            &req1,
            |_| false,
            Some(&mut gpu_cache),
            |_job_idx, _mh, snap| Some((snap.positions.len(), snap.indices_unchanged)),
        )
    }
    .expect("pass 1 batch must succeed");
    assert_eq!(out1.len(), 12);

    // Pass 2: jobs 2 and 9 share `mesh_handle == 1002` (> 8 jobs -> FastU64Set duplicate guard).
    // Handle 1002 MUST be invalidated (`indices_unchanged == false`), while unique handles stay cached (`true`).
    let jobs_dup = make_jobs(true);
    let req2 = make_req(&jobs_dup, &mut results, &mut status);
    let out2 = unsafe {
        build_batch_parallel_cached(
            &req2,
            |_| false,
            Some(&mut gpu_cache),
            |_job_idx, _mh, snap| Some((snap.positions.len(), snap.indices_unchanged)),
        )
    }
    .expect("pass 2 batch with duplicate handle must succeed");
    assert_eq!(out2.len(), 12);
    for (i, &(mh, (vlen, unchanged))) in out2.iter().enumerate() {
        assert_eq!(status[i], 1, "batch job {i} failed");
        assert_eq!(vlen, 16, "batch job {i} vertex count mismatch");
        if mh == 1002 {
            assert!(
                !unchanged,
                "duplicate mesh_handle 1002 must invalidate GPU index cache in O(N) >8-job path"
            );
        } else {
            assert!(
                unchanged,
                "unique mesh_handle {mh} must preserve GPU index cache hit"
            );
        }
    }
    gpu_cache.clear();
    particle_mesh::staging::ffi_reset_buffers();
}
