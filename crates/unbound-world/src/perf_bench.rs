//! Comprehensive Release microbenchmarks for `unbound-world` hot paths:
//! culling/BVH, DrawTable collect/sort/batch/emit, sprite_batch, transform hierarchy,
//! light_indexing, skinning (blend + fixed4), and particles/particle_mesh.
//!
//! Run with:
//! `cargo test --release -p unbound-world bench_world_hot_paths -- --ignored --nocapture --test-threads=1`

use std::ptr;
use std::time::Instant;

use crate::culling::{self, BuiltinCullParams, NativePlane, ShadowSplitCullParams, SrpCullParams};
use crate::draw_table::{
    self, DRAW_SLOT_NATIVE, ENTRY_FLAG_AUTO_INSTANCING, ENTRY_FLAG_HAS_MODEL, NativeDrawEntry,
    NativeSlotLighting, NativeSortKey, NativeVisibleEmitParams, SLOT_LIGHT_HAS_SH,
    SORT_CRITERIA_BACK_TO_FRONT, SORT_CRITERIA_OPTIMIZE_STATE_CHANGES,
    SORT_CRITERIA_QUANTIZED_FRONT_TO_BACK, SORT_CRITERIA_RENDER_QUEUE, SORT_CRITERIA_SORTING_LAYER,
};
use crate::hierarchy::{self, TransformHierarchyHeader};
use crate::light_indexing::{self, NativeLightObject, NativeObjectIndexRange, NativePreparedLight};
use crate::math;
use crate::particle_mesh::{
    self, BUILD_FLAG_FAST_DEFAULT_UV, BUILD_FLAG_STREAM_COLORS, BUILD_FLAG_STREAM_NORMALS,
    BUILD_FLAG_STREAM_TANGENTS, NativeParticleBuildConfig, NativeParticleMeshOutputs,
    NativeParticleMeshResult, NativeParticleView, RENDER_MODE_BILLBOARD, SORT_MODE_DISTANCE,
};
use crate::particles::{
    self, CFG_FORCE_ENABLED, CFG_HAS_GRAVITY, CFG_NOISE_ENABLED, CURVE_MODE_CONSTANT,
    CURVE_SLOTS_PER_SYSTEM, NativeCurve, NativeParticle, NativeStepConfig, SIM_SPACE_WORLD,
    UnityRng,
};
use crate::render_world::{
    NativeLodParams, RENDERER_FLAG_ACTIVE, RENDERER_FLAG_TRUSTS_BOUNDS,
    RENDERER_FLAG_TRUSTS_SHADOW_BOUNDS, RenderWorld, SHADOW_CASTING_ON,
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

fn print_row(name: &str, us: f64, allocs: usize, bytes: usize, extra: &str) {
    println!(
        "BENCH | {name:<34} | {us:9.2} us/frame | allocs={allocs:<6} | bytes={bytes:<8} | {extra}"
    );
}

fn bench_culling() {
    let mut rng = Rng(0xC011_1E57_1234_5678);

    let mut rw = RenderWorld::default();
    let count = 5_000usize;
    let headers: Vec<*mut TransformHierarchyHeader> = (0..50)
        .map(|g| {
            let h = hierarchy::create_root(false, 1000 + g as i32, 104);
            unsafe {
                *(*h).local_pos = [rng.range(-50.0, 50.0), 0.0, rng.range(-50.0, 50.0)];
                for c in 1..100 {
                    let parent = if c < 20 { 0 } else { (c % 19) as i32 };
                    hierarchy::append_node(
                        &mut *h,
                        parent,
                        [
                            rng.range(-40.0, 40.0),
                            rng.range(-10.0, 20.0),
                            rng.range(-40.0, 40.0),
                        ],
                        math::QUAT_IDENTITY,
                        [1.0, 1.0, 1.0],
                        0,
                        0,
                        0,
                        10000 + (g * 100 + c) as i32,
                    );
                }
                hierarchy::propagate_hierarchy(&mut *h, true);
            }
            h
        })
        .collect();

    for i in 0..count {
        let h = headers[i / 100];
        let slot = (i % 100) as u32;
        let wp = unsafe { *(*h).world_pos.add(slot as usize) };
        let ext = [
            rng.range(0.5, 3.0),
            rng.range(0.5, 3.0),
            rng.range(0.5, 3.0),
        ];
        rw.renderers.add(
            RENDERER_FLAG_ACTIVE | RENDERER_FLAG_TRUSTS_BOUNDS | RENDERER_FLAG_TRUSTS_SHADOW_BOUNDS,
            (i % 8) as u8,
            SHADOW_CASTING_ON,
            1,
            0,
            -1,
            0,
            0,
            h,
            slot,
            [0.0, 0.0, 0.0],
            ext,
            wp,
            ext,
        );
    }

    let planes = make_box_planes(0.0, 5.0, 0.0, 38.0, 20.0, 38.0);
    let srp_params = SrpCullParams {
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

    let mut out_vis = vec![0u32; count];
    let mut out_new = vec![0u32; count];
    let mut out_gpu = vec![0u32; count];
    let mut out_probe = vec![0u32; count];

    // Warmup
    for f in 1..=5 {
        let mut p = srp_params;
        p.frame_count = f;
        culling::cull_camera_srp(
            &mut rw,
            &p,
            &mut out_vis,
            &mut out_new,
            &mut out_gpu,
            &mut out_probe,
        );
    }

    // 1a. SRP 5k static
    let iters = 200;
    let (_, alloc_static) = test_alloc::measure(|| {
        let mut p = srp_params;
        p.frame_count = 10;
        culling::cull_camera_srp(
            &mut rw,
            &p,
            &mut out_vis,
            &mut out_new,
            &mut out_gpu,
            &mut out_probe,
        )
    });
    let t0 = Instant::now();
    let mut last_vis = 0u32;
    for it in 0..iters {
        let mut p = srp_params;
        p.frame_count = 20 + it as i32;
        let c = culling::cull_camera_srp(
            &mut rw,
            &p,
            &mut out_vis,
            &mut out_new,
            &mut out_gpu,
            &mut out_probe,
        );
        last_vis = c.visible_count;
    }
    print_row(
        "cull_srp_5k_static",
        t0.elapsed().as_secs_f64() * 1e6 / (iters as f64),
        alloc_static.allocs,
        alloc_static.bytes,
        &format!("vis={last_vis}"),
    );

    // 1b. SRP 5k with 1% (50) moving transforms per frame
    let iters_mov = 120;
    let mut total_mov_1pct = std::time::Duration::ZERO;
    let mut alloc_mov1 = test_alloc::AllocStats::default();
    for it in 0..iters_mov {
        unsafe {
            for k in 0..50usize {
                let h = headers[k % 5];
                let slot = 1 + (k / 5) * 3;
                (*(*h).local_pos.add(slot))[0] += if it % 2 == 0 { 0.1 } else { -0.1 };
                hierarchy::mark_subtree_dirty(&mut *h, slot as u32, true);
            }
            for &h in &headers[..5] {
                hierarchy::propagate_hierarchy(&mut *h, true);
            }
            let epoch = crate::render_world::transform_epoch_ptr();
            *epoch = (*epoch).wrapping_add(1);
        }
        let mut p = srp_params;
        p.frame_count = 500 + it as i32;
        if it == iters_mov - 1 {
            let (c, a) = test_alloc::measure(|| {
                culling::cull_camera_srp(
                    &mut rw,
                    &p,
                    &mut out_vis,
                    &mut out_new,
                    &mut out_gpu,
                    &mut out_probe,
                )
            });
            alloc_mov1 = a;
            last_vis = c.visible_count;
        } else {
            let t = Instant::now();
            let c = culling::cull_camera_srp(
                &mut rw,
                &p,
                &mut out_vis,
                &mut out_new,
                &mut out_gpu,
                &mut out_probe,
            );
            total_mov_1pct += t.elapsed();
            last_vis = c.visible_count;
        }
    }
    print_row(
        "cull_srp_5k_moving_1pct",
        total_mov_1pct.as_secs_f64() * 1e6 / ((iters_mov - 1) as f64),
        alloc_mov1.allocs,
        alloc_mov1.bytes,
        &format!("vis={last_vis}"),
    );

    // 1c. SRP 5k with 10% (500) moving transforms per frame
    let iters_mov10 = 80;
    let mut total_mov_10pct = std::time::Duration::ZERO;
    for it in 0..iters_mov10 {
        unsafe {
            for &h in &headers[..5] {
                (*(*h).local_pos)[0] += if it % 2 == 0 { 0.05 } else { -0.05 };
                hierarchy::mark_subtree_dirty(&mut *h, 0, true);
                hierarchy::propagate_hierarchy(&mut *h, true);
            }
            let epoch = crate::render_world::transform_epoch_ptr();
            *epoch = (*epoch).wrapping_add(1);
        }
        let mut p = srp_params;
        p.frame_count = 900 + it as i32;
        let t = Instant::now();
        let c = culling::cull_camera_srp(
            &mut rw,
            &p,
            &mut out_vis,
            &mut out_new,
            &mut out_gpu,
            &mut out_probe,
        );
        total_mov_10pct += t.elapsed();
        last_vis = c.visible_count;
    }
    print_row(
        "cull_srp_5k_moving_10pct",
        total_mov_10pct.as_secs_f64() * 1e6 / (iters_mov10 as f64),
        0,
        0,
        &format!("vis={last_vis}"),
    );

    // 1d. Builtin camera culling 5k
    let builtin_params = BuiltinCullParams {
        vp_matrix: ortho_vp_matrix(0.0, 5.0, 0.0, 38.0, 20.0, 38.0),
        culling_mask: u32::MAX,
        cam_pos: [0.0, 5.0, -40.0],
        cam_forward: [0.0, 0.0, 1.0],
        layer_distances: [0.0; 32],
        has_layer_distances: 0,
        layer_cull_spherical: 0,
        rendering_measured: 1,
        lod: NativeLodParams::default(),
        frame_count: 1000,
        mark_visible: 1,
        include_untrusted: 0,
        transform_measured: 1,
        bounds_measured: 1,
        force_brute_force: 0,
        scene_culling_mask: u64::MAX,
    };
    let (_, alloc_bi) = test_alloc::measure(|| {
        culling::cull_camera_builtin(&mut rw, &builtin_params, &mut out_vis, &mut out_new)
    });
    let t_bi = Instant::now();
    for it in 0..iters {
        let mut p = builtin_params;
        p.frame_count = 1200 + it as i32;
        let c = culling::cull_camera_builtin(&mut rw, &p, &mut out_vis, &mut out_new);
        last_vis = c.visible_count;
    }
    print_row(
        "cull_builtin_5k_static",
        t_bi.elapsed().as_secs_f64() * 1e6 / (iters as f64),
        alloc_bi.allocs,
        alloc_bi.bytes,
        &format!("vis={last_vis}"),
    );

    // 1e. Shadow split culling (4 cascades x 5k renderers)
    let split_planes = [
        make_box_planes(0.0, 5.0, 0.0, 12.0, 12.0, 12.0),
        make_box_planes(0.0, 5.0, 0.0, 25.0, 16.0, 25.0),
        make_box_planes(0.0, 5.0, 0.0, 42.0, 20.0, 42.0),
        make_box_planes(0.0, 5.0, 0.0, 65.0, 25.0, 65.0),
    ];
    let shadow_base = ShadowSplitCullParams {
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
        planes: split_planes[0],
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
        cam_pos: [0.0, 5.0, -40.0],
        cam_forward: [0.0, 0.0, 1.0],
        frame_count: 2000,
        mark_visible: 1,
        transform_measured: 1,
        bounds_measured: 1,
        force_brute_force: 0,
        hull_plane_count: 0,
        hull_planes: [NativePlane::default(); 18],
        is_point: 0,
        is_spot: 0,
        light_pos: [0.0; 3],
        range_sq: 0.0,
        exclude_lightmapped: 0,
        scene_culling_mask: u64::MAX,
    };
    // Warmup shadow split
    for sp in &split_planes {
        let mut p = shadow_base;
        p.planes = *sp;
        culling::cull_shadow_split(&mut rw, &p, &mut out_vis, &mut out_new);
    }
    let (_, alloc_sh) = test_alloc::measure(|| {
        for sp in &split_planes {
            let mut p = shadow_base;
            p.planes = *sp;
            culling::cull_shadow_split(&mut rw, &p, &mut out_vis, &mut out_new);
        }
    });
    let iters_sh = 100;
    let t_sh = Instant::now();
    let mut sum_sh = 0u32;
    for it in 0..iters_sh {
        sum_sh = 0;
        for sp in &split_planes {
            let mut p = shadow_base;
            p.planes = *sp;
            p.frame_count = 2200 + it as i32;
            let c = culling::cull_shadow_split(&mut rw, &p, &mut out_vis, &mut out_new);
            sum_sh += c.visible_count;
        }
    }
    print_row(
        "cull_shadow_4splits_5k",
        t_sh.elapsed().as_secs_f64() * 1e6 / (iters_sh as f64),
        alloc_sh.allocs,
        alloc_sh.bytes,
        &format!("vis_sum={sum_sh}"),
    );

    // 1f. Linear path (500 renderers <= 512)
    let mut rw_small = RenderWorld::default();
    for i in 0..500usize {
        let h = headers[i / 100];
        let slot = (i % 100) as u32;
        let wp = unsafe { *(*h).world_pos.add(slot as usize) };
        rw_small.renderers.add(
            RENDERER_FLAG_ACTIVE | RENDERER_FLAG_TRUSTS_BOUNDS,
            (i % 8) as u8,
            SHADOW_CASTING_ON,
            1,
            0,
            -1,
            0,
            0,
            h,
            slot,
            [0.0; 3],
            [1.5, 1.5, 1.5],
            wp,
            [1.5, 1.5, 1.5],
        );
    }
    culling::cull_camera_srp(
        &mut rw_small,
        &srp_params,
        &mut out_vis[..500],
        &mut out_new[..500],
        &mut out_gpu[..500],
        &mut out_probe[..500],
    );
    let iters_lin = 500;
    let t_lin = Instant::now();
    for it in 0..iters_lin {
        let mut p = srp_params;
        p.frame_count = 3000 + it as i32;
        let c = culling::cull_camera_srp(
            &mut rw_small,
            &p,
            &mut out_vis[..500],
            &mut out_new[..500],
            &mut out_gpu[..500],
            &mut out_probe[..500],
        );
        last_vis = c.visible_count;
    }
    print_row(
        "cull_srp_500_linear",
        t_lin.elapsed().as_secs_f64() * 1e6 / (iters_lin as f64),
        0,
        0,
        &format!("vis={last_vis}"),
    );

    // Retained memory check on RendererTable::clear
    let r_cap_before = rw.renderers.flags.capacity() * 4
        + rw.renderers.world_cx.capacity() * 24
        + rw.renderers.bvh.nodes.capacity() * std::mem::size_of::<crate::bvh::BvhNode>();
    rw.renderers.clear();
    let r_cap_after = rw.renderers.flags.capacity() * 4
        + rw.renderers.world_cx.capacity() * 24
        + rw.renderers.bvh.nodes.capacity() * std::mem::size_of::<crate::bvh::BvhNode>();
    println!(
        "RETAINED | renderers_clear                    | before={r_cap_before} B -> after={r_cap_after} B"
    );

    for h in headers {
        unsafe { hierarchy::destroy_header(h) };
    }
}

fn bench_draw_table() {
    let mut rng = Rng(0xD8A0_7AB1_E123_4567);
    let mut rw = RenderWorld::default();
    let count = 2_000usize;
    let mut visible_slots: Vec<u32> = Vec::with_capacity(count);
    let mut lighting_vec = Vec::with_capacity(count);

    for i in 0..count {
        let x = rng.range(-50.0, 50.0);
        let y = rng.range(-10.0, 20.0);
        let z = rng.range(1.0, 120.0);
        let slot = rw.renderers.add(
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
            [x, y, z],
            [1.0; 3],
        );
        visible_slots.push(slot);

        let mut model = identity_mat();
        model[12] = x;
        model[13] = y;
        model[14] = z;

        let mat_group = (i % 40) as u64 + 1;
        let mesh_id = (i % 80) as u64 + 1;
        let inst_eligible = if i % 2 == 0 {
            ENTRY_FLAG_AUTO_INSTANCING
        } else {
            0
        };
        let mut entry = NativeDrawEntry {
            mesh_handle: mesh_id,
            material_handle: mat_group,
            variant_key: (i % 8) as u64 + 1,
            high_key: 0x8000_0000_8000_0000,
            state_mat: mat_group ^ 0x8000_0000,
            triangles: 120,
            vertices: 96,
            queue_key: 2000u32 ^ 0x8000_0000,
            shader_id_key: ((i % 4) as u32 + 1) ^ 0x8000_0000,
            submesh_or_index_start: 0,
            submesh: 0,
            sb_index_start: 0,
            sb_index_count: 0,
            static_batch_root_id: -1,
            rendering_layer_mask: 1,
            queue: 2000,
            pass_count: 1,
            flags: ENTRY_FLAG_HAS_MODEL | inst_eligible,
            material_slot: mat_group as u32,
            renderer_slot: slot,
            model,
            sorting_layer: 0,
            sorting_order: 0,
            renderer_priority: 0,
            tagged_block_idx: u32::MAX,
            ..Default::default()
        };
        if i % 3 == 0 {
            entry.material_handle = (i / 10) as u64 + 100;
            entry.mesh_handle = (i / 10) as u64 + 200;
            entry.state_mat = entry.material_handle ^ 0x8000_0000;
            entry.flags |= ENTRY_FLAG_AUTO_INSTANCING;
        }
        let mut light = NativeSlotLighting::default();
        light.flags = SLOT_LIGHT_HAS_SH;
        light.sh[0] = [0.2, 0.25, 0.3, 1.0];
        lighting_vec.push(light);

        let mut seq = (i + 1) as i64;
        rw.draw_table_mut(0).set_slot(
            slot,
            1,
            DRAW_SLOT_NATIVE,
            ptr::null_mut(),
            0,
            0,
            &[entry],
            Some(&lighting_vec[i]),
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
    }

    let common_opaque = SORT_CRITERIA_SORTING_LAYER
        | SORT_CRITERIA_RENDER_QUEUE
        | SORT_CRITERIA_QUANTIZED_FRONT_TO_BACK
        | SORT_CRITERIA_OPTIMIZE_STATE_CHANGES;
    let vis_params = NativeVisibleEmitParams {
        sequence_start: 1,
        stamp: 1,
        layer_mask: u32::MAX,
        rendering_layer_mask: u32::MAX,
        range_low: 0,
        range_high: 5000,
        sorting_criteria: common_opaque,
        per_object_data: 0,
        global_keyword_bits: 0,
        default_rendering_layer_mask: 1,
        rendering_layer_str_id: 1,
        cam_pos: [0.0, 5.0, -10.0],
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

    for _ in 0..5 {
        unsafe { draw_table::collect_and_emit_visible(&mut rw, 0, &visible_slots, &vis_params) };
    }

    let (res_a, alloc_op) = test_alloc::measure(|| unsafe {
        draw_table::collect_and_emit_visible(&mut rw, 0, &visible_slots, &vis_params)
    });
    let iters = 150;
    let t0 = Instant::now();
    for _ in 0..iters {
        std::hint::black_box(unsafe {
            draw_table::collect_and_emit_visible(&mut rw, 0, &visible_slots, &vis_params)
        });
    }
    print_row(
        "draw_table_opaque_2k_emit",
        t0.elapsed().as_secs_f64() * 1e6 / (iters as f64),
        alloc_op.allocs,
        alloc_op.bytes,
        &format!("bytes_out={}", res_a.stream_bytes_len),
    );

    // Opaque 2,000 lit draws with SH probes (exercises property-reuse fast path)
    let mut lit_params = vis_params;
    lit_params.per_object_data = draw_table::PER_OBJECT_LIGHT_PROBE;
    rw.draw_string_ids.sh = [10, 11, 12, 13, 14, 15, 16];
    for _ in 0..5 {
        unsafe { draw_table::collect_and_emit_visible(&mut rw, 0, &visible_slots, &lit_params) };
    }
    let (res_l, alloc_lit) = test_alloc::measure(|| unsafe {
        draw_table::collect_and_emit_visible(&mut rw, 0, &visible_slots, &lit_params)
    });
    let t_lit = Instant::now();
    for _ in 0..iters {
        std::hint::black_box(unsafe {
            draw_table::collect_and_emit_visible(&mut rw, 0, &visible_slots, &lit_params)
        });
    }
    print_row(
        "draw_table_lit_2k_sh_emit",
        t_lit.elapsed().as_secs_f64() * 1e6 / (iters as f64),
        alloc_lit.allocs,
        alloc_lit.bytes,
        &format!("bytes_out={}", res_l.stream_bytes_len),
    );

    // Transparent 1,000 draws
    let trans_criteria = SORT_CRITERIA_SORTING_LAYER
        | SORT_CRITERIA_RENDER_QUEUE
        | SORT_CRITERIA_BACK_TO_FRONT
        | SORT_CRITERIA_OPTIMIZE_STATE_CHANGES;
    let mut trans_params = vis_params;
    trans_params.sorting_criteria = trans_criteria;
    trans_params.use_front_to_back = 0;
    let trans_slots = &visible_slots[..1000];
    for _ in 0..5 {
        unsafe { draw_table::collect_and_emit_visible(&mut rw, 0, trans_slots, &trans_params) };
    }
    let (res_t, alloc_tr) = test_alloc::measure(|| unsafe {
        draw_table::collect_and_emit_visible(&mut rw, 0, trans_slots, &trans_params)
    });
    let t1 = Instant::now();
    for _ in 0..iters {
        std::hint::black_box(unsafe {
            draw_table::collect_and_emit_visible(&mut rw, 0, trans_slots, &trans_params)
        });
    }
    print_row(
        "draw_table_trans_1k_emit",
        t1.elapsed().as_secs_f64() * 1e6 / (iters as f64),
        alloc_tr.allocs,
        alloc_tr.bytes,
        &format!("bytes_out={}", res_t.stream_bytes_len),
    );

    // Pure sort microbench (3,000 opaque keys)
    let keys_tpl: Vec<NativeSortKey> = (0..3_000)
        .map(|i| NativeSortKey {
            high_key: 0x8000_0000_8000_0000,
            queue_dist: ((2000u32 ^ 0x8000_0000) as u64) << 32 | ((rng.next_u32() % 16) as u64),
            variant_key: ((rng.next_u32() % 16) as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15),
            state_mat: ((rng.next_u32() % 64) as u64 + 1) ^ 0x8000_0000,
            mesh: (rng.next_u32() % 200) as u64 + 1,
            sequence: i as i64,
            shader_id: ((rng.next_u32() % 6) as u32 + 1) ^ 0x8000_0000,
            submesh_or_index_start: rng.next_u32() % 3,
            index: i as i32,
            renderer_priority: 0,
            distance: rng.range(1.0, 100.0),
            group_level_start: 0,
            queue: 2000,
            sorting_layer: 0,
            sorting_order: 0,
            group_level_count: 0,
            sort_flags: 0,
            renderer_instance_id: 0,
            _pad0: 0,
        })
        .collect();
    let mut work = keys_tpl.clone();
    draw_table::sort_keys_in_place(&mut work, &[], common_opaque);
    let (_, alloc_s) = test_alloc::measure(|| {
        work.copy_from_slice(&keys_tpl);
        draw_table::sort_keys_in_place(&mut work, &[], common_opaque);
    });
    let t2 = Instant::now();
    for _ in 0..200 {
        work.copy_from_slice(&keys_tpl);
        draw_table::sort_keys_in_place(&mut work, &[], common_opaque);
    }
    print_row(
        "draw_table_sort_3k_opaque",
        t2.elapsed().as_secs_f64() * 1e6 / 200.0,
        alloc_s.allocs,
        alloc_s.bytes,
        "n=3000",
    );

    let cap_before = rw.draw_table_mut(0).stream_bytes.capacity()
        + rw.draw_table_mut(0).entries.capacity() * std::mem::size_of::<NativeDrawEntry>();
    rw.clear_all_draw_tables();
    let cap_after = rw.draw_table_mut(0).stream_bytes.capacity()
        + rw.draw_table_mut(0).entries.capacity() * std::mem::size_of::<NativeDrawEntry>();
    println!(
        "RETAINED | draw_table_clear_all               | before={cap_before} B -> after={cap_after} B"
    );
}

fn bench_sprite_batch() {
    let mut cache = SpriteMeshCache::new();
    let mut pool = SpriteBatchPool::default();
    let mut rng = Rng(0x5B21_7EBA_7C40_1234);

    let pos: [[f32; 3]; 4] = [
        [-0.5, -0.5, 0.0],
        [0.5, -0.5, 0.0],
        [0.5, 0.5, 0.0],
        [-0.5, 0.5, 0.0],
    ];
    let norm: [[f32; 3]; 4] = [[0.0, 0.0, -1.0]; 4];
    let tan: [[f32; 4]; 4] = [[1.0, 0.0, 0.0, -1.0]; 4];
    let col: [[f32; 4]; 4] = [[1.0, 1.0, 1.0, 1.0]; 4];
    let idx: [u32; 6] = [0, 1, 2, 0, 2, 3];

    for m in 0..64u64 {
        let u0 = (m % 8) as f32 * 0.125;
        let v0 = (m / 8) as f32 * 0.125;
        let uv0: [[f32; 4]; 4] = [
            [u0, v0, 0.0, 0.0],
            [u0 + 0.125, v0, 0.0, 0.0],
            [u0 + 0.125, v0 + 0.125, 0.0, 0.0],
            [u0, v0 + 0.125, 0.0, 0.0],
        ];
        cache.cache_mesh(
            m + 1,
            &pos,
            &norm,
            &tan,
            &col,
            &uv0,
            &[],
            &[],
            &[],
            false,
            &idx,
            true,
        );
    }

    let n = 1_500usize;
    let mut items = Vec::with_capacity(n);
    for i in 0..n {
        let ang = rng.range(0.0, std::f32::consts::TAU);
        let (s, c) = ang.sin_cos();
        let sx = rng.range(0.5, 2.0);
        let sy = rng.range(0.5, 2.0);
        let model = [
            c * sx,
            s * sx,
            0.0,
            0.0,
            -s * sy,
            c * sy,
            0.0,
            0.0,
            0.0,
            0.0,
            1.0,
            0.0,
            rng.range(-50.0, 50.0),
            rng.range(-30.0, 30.0),
            (i as f32) * 0.001,
            1.0,
        ];
        items.push(NativeSpriteBatchItem {
            mesh_handle: ((i % 64) + 1) as u64,
            model,
            color: [1.0, 0.9, 0.8, 1.0],
            bake_color: 1,
            mirrored: 0,
            _pad: [0; 2],
        });
    }

    let mut out_chunks = vec![NativeSpriteBatchChunk::default(); 64];
    let mut scratch_vb = vec![0u8; SoaSections::of((n * 4) as u32).total_bytes as usize];
    let mut scratch_ib = Vec::<u32>::with_capacity(n * 6);

    let mut retired = Vec::<u64>::with_capacity(64);
    let mut run_batch = |p: &mut SpriteBatchPool, it: &[NativeSpriteBatchItem]| -> usize {
        retired.clear();
        p.end_frame(&mut retired);
        sprite_batch::build_sprite_batch(
            &cache,
            p,
            it,
            &mut out_chunks,
            |_handle, verts, _indices, pack_fn| {
                let bytes = SoaSections::of(verts).total_bytes as usize;
                if scratch_vb.len() < bytes {
                    scratch_vb.resize(bytes, 0);
                }
                scratch_ib.clear();
                std::hint::black_box(pack_fn(&mut scratch_vb[..bytes], &mut scratch_ib));
            },
        )
    };

    // Warmup cached path
    for _ in 0..4 {
        run_batch(&mut pool, &items);
    }

    // 3a. Cached steady-state (1,500 sprites)
    let (_, alloc_cached) = test_alloc::measure(|| run_batch(&mut pool, &items));
    let iters_c = 400;
    let t0 = Instant::now();
    let mut last_chunks = 0usize;
    for _ in 0..iters_c {
        last_chunks = run_batch(&mut pool, &items);
    }
    print_row(
        "sprite_batch_1500_cached",
        t0.elapsed().as_secs_f64() * 1e6 / (iters_c as f64),
        alloc_cached.allocs,
        alloc_cached.bytes,
        &format!("chunks={last_chunks}"),
    );

    // 3b. Dynamic moving sprites (1,500 sprites changing every frame -> full SoA repack)
    // Warm up past CACHED_BATCH_IDLE_FRAMES (8) with distinct frames so the in-flight batch
    // retention ring is filled and steady-state frames recycle retired cache entries with 0 allocs.
    for step in 0..12 {
        items[0].model[12] += 0.25;
        let _ = step;
        run_batch(&mut pool, &items);
    }
    let (_, alloc_dyn) = test_alloc::measure(|| {
        items[0].model[12] += 0.123;
        run_batch(&mut pool, &items)
    });
    let iters_d = 200;
    let t1 = Instant::now();
    for step in 0..iters_d {
        items[0].model[12] = (step as f32) * 0.17;
        last_chunks = run_batch(&mut pool, &items);
    }
    print_row(
        "sprite_batch_1500_dynamic",
        t1.elapsed().as_secs_f64() * 1e6 / (iters_d as f64),
        alloc_dyn.allocs,
        alloc_dyn.bytes,
        &format!("chunks={last_chunks}"),
    );

    // 3c. Identity-transform 1,500 sprites dynamic repack
    let mut items_id = items.clone();
    for item in &mut items_id {
        item.model = identity_mat();
    }
    for step in 0..12 {
        items_id[0].color[0] = 0.5 + (step as f32) * 0.1;
        run_batch(&mut pool, &items_id);
    }
    let (_, alloc_id) = test_alloc::measure(|| {
        items_id[0].color[0] = 0.77;
        run_batch(&mut pool, &items_id)
    });
    let iters_id = 200;
    let t2 = Instant::now();
    for step in 0..iters_id {
        items_id[0].color[0] = ((step % 100) as f32) * 0.01;
        last_chunks = run_batch(&mut pool, &items_id);
    }
    print_row(
        "sprite_batch_1500_identity_dyn",
        t2.elapsed().as_secs_f64() * 1e6 / (iters_id as f64),
        alloc_id.allocs,
        alloc_id.bytes,
        &format!("chunks={last_chunks}"),
    );

    let sb_before = pool.pool_retained_bytes() + cache.total_bytes();
    retired.clear();
    pool.release_all(&mut retired);
    cache.clear();
    let sb_after = pool.pool_retained_bytes() + cache.total_bytes();
    println!(
        "RETAINED | sprite_batch_clear                 | before={sb_before} B -> after={sb_after} B"
    );
}

fn bench_hierarchy_lighting_skinning_particles() {
    let mut rng = Rng(0xA11_7A26_E750_9999);

    // 4a. Hierarchy propagation (2,000 nodes, depth 4, partial 5% dirty vs full dirty)
    let h = hierarchy::create_root(false, 1, 2_048);
    unsafe {
        *(*h).local_pos = [1.0, 2.0, 3.0];
        *(*h).local_rot = math::normalize_parenting_rotation([0.1, 0.2, 0.3, 0.9]);
        for i in 1..2_000usize {
            let parent = if i <= 20 {
                0
            } else if i <= 200 {
                (i % 20) as i32
            } else if i <= 800 {
                (21 + (i % 179)) as i32
            } else {
                (201 + (i % 599)) as i32
            };
            hierarchy::append_node(
                &mut *h,
                parent,
                [
                    rng.range(-5.0, 5.0),
                    rng.range(-5.0, 5.0),
                    rng.range(-5.0, 5.0),
                ],
                math::normalize_parenting_rotation([
                    rng.range(-0.3, 0.3),
                    rng.range(-0.3, 0.3),
                    rng.range(-0.3, 0.3),
                    1.0,
                ]),
                [1.0, 1.0, 1.0],
                0,
                0,
                0,
                (i + 1) as i32,
            );
        }
        hierarchy::propagate_hierarchy(&mut *h, true);

        let iters_p = 300;
        let mut total_part = std::time::Duration::ZERO;
        let mut alloc_hp = test_alloc::AllocStats::default();
        for it in 0..iters_p {
            for k in 0..100usize {
                let slot = 1800 + k;
                (*(*h).local_pos.add(slot))[0] += if it % 2 == 0 { 0.01 } else { -0.01 };
                hierarchy::mark_subtree_dirty(&mut *h, slot as u32, true);
            }
            if it == iters_p - 1 {
                let (_, a) = test_alloc::measure(|| hierarchy::propagate_hierarchy(&mut *h, true));
                alloc_hp = a;
            } else {
                let t = Instant::now();
                hierarchy::propagate_hierarchy(&mut *h, true);
                total_part += t.elapsed();
            }
        }
        print_row(
            "hierarchy_2k_partial_5pct",
            total_part.as_secs_f64() * 1e6 / ((iters_p - 1) as f64),
            alloc_hp.allocs,
            alloc_hp.bytes,
            "dirty=100/2000",
        );

        let iters_f = 200;
        let mut total_full = std::time::Duration::ZERO;
        for it in 0..iters_f {
            (*(*h).local_pos)[0] += if it % 2 == 0 { 0.01 } else { -0.01 };
            hierarchy::mark_subtree_dirty(&mut *h, 0, true);
            let t = Instant::now();
            hierarchy::propagate_hierarchy(&mut *h, true);
            total_full += t.elapsed();
        }
        print_row(
            "hierarchy_2k_full",
            total_full.as_secs_f64() * 1e6 / (iters_f as f64),
            0,
            0,
            "dirty=2000/2000",
        );

        hierarchy::destroy_header(h);
    }

    // 4b. Light indexing (2,000 objects x 48 lights: 2 dir, 30 point, 16 spot)
    let mut lights = Vec::with_capacity(48);
    for l in 0..48usize {
        let ltype = if l < 2 {
            1 // directional
        } else if l < 32 {
            2 // point
        } else {
            0 // spot
        };
        let pos = [
            rng.range(-40.0, 40.0),
            rng.range(0.0, 15.0),
            rng.range(-40.0, 40.0),
        ];
        let range = rng.range(10.0, 30.0);
        let planes = make_box_planes(
            pos[0],
            pos[1],
            pos[2],
            range * 0.5,
            range * 0.5,
            range * 0.5,
        );
        let mut pn = [[0.0f32; 3]; 6];
        let mut pan = [[0.0f32; 3]; 6];
        let mut pd = [0.0f32; 6];
        for k in 0..6 {
            pn[k] = [planes[k].nx, planes[k].ny, planes[k].nz];
            pan[k] = [planes[k].nx.abs(), planes[k].ny.abs(), planes[k].nz.abs()];
            pd[k] = planes[k].distance;
        }
        lights.push(NativePreparedLight {
            mapped_index: l as i32,
            light_type: ltype,
            culling_mask: -1,
            in_lightmap: 0,
            position: pos,
            range_sq: range * range,
            falloff_factor: 25.0 / (range * range),
            brightness: rng.range(0.5, 4.0),
            directional_importance: 100.0,
            render_mode_bias: 0.0,
            plane_n: pn,
            plane_abs_n: pan,
            plane_d: pd,
        });
    }
    let objects: Vec<NativeLightObject> = (0..2_000)
        .map(|_| NativeLightObject {
            bounds_center: [
                rng.range(-45.0, 45.0),
                rng.range(0.0, 12.0),
                rng.range(-45.0, 45.0),
            ],
            bounds_extents: [1.5, 1.5, 1.5],
            layer_bit: 1,
            flags: 0,
        })
        .collect();
    let mut ranges = vec![NativeObjectIndexRange::default(); objects.len()];
    let mut out_indices = vec![0i32; objects.len() * 8];
    let mut out_lm = vec![0u8; objects.len() * 8];
    let mut out_total = 0u32;
    let run_lights = |ranges: &mut [NativeObjectIndexRange],
                      indices: &mut [i32],
                      lm: &mut [u8],
                      total: &mut u32| {
        light_indexing::rw_assign_object_lights(
            lights.as_ptr(),
            lights.len() as u32,
            objects.as_ptr(),
            objects.len() as u32,
            8,
            1,
            ranges.as_mut_ptr(),
            indices.as_mut_ptr(),
            lm.as_mut_ptr(),
            indices.len() as u32,
            total,
        )
    };
    run_lights(&mut ranges, &mut out_indices, &mut out_lm, &mut out_total);
    let (_, alloc_li) = test_alloc::measure(|| {
        run_lights(&mut ranges, &mut out_indices, &mut out_lm, &mut out_total)
    });
    let iters_li = 100;
    let t_li = Instant::now();
    for _ in 0..iters_li {
        std::hint::black_box(run_lights(
            &mut ranges,
            &mut out_indices,
            &mut out_lm,
            &mut out_total,
        ));
    }
    print_row(
        "light_indexing_2k_x_48",
        t_li.elapsed().as_secs_f64() * 1e6 / (iters_li as f64),
        alloc_li.allocs,
        alloc_li.bytes,
        &format!("assigned={out_total}"),
    );

    // 4c. Skinning blend shapes (4,096 verts x 8 active blend shapes, pos+norm+tan)
    let v_blend = 4_096usize;
    let src_p: Vec<[f32; 3]> = (0..v_blend).map(|i| [i as f32 * 0.01, 1.0, -0.5]).collect();
    let src_n: Vec<[f32; 3]> = vec![[0.0, 1.0, 0.0]; v_blend];
    let src_t: Vec<[f32; 4]> = vec![[1.0, 0.0, 0.0, 1.0]; v_blend];
    let dp: Vec<[f32; 3]> = vec![[0.01, 0.02, -0.01]; v_blend];
    let dn: Vec<[f32; 3]> = vec![[0.005, 0.0, 0.005]; v_blend];
    let dt: Vec<[f32; 3]> = vec![[0.0, 0.005, -0.005]; v_blend];
    let terms: Vec<NativeBlendShapeTerm> = (0..8)
        .map(|k| NativeBlendShapeTerm {
            verts_a: dp.as_ptr(),
            verts_a_len: v_blend as u32,
            _pad0: 0,
            verts_b: ptr::null(),
            verts_b_len: 0,
            _pad1: 0,
            norms_a: dn.as_ptr(),
            norms_a_len: v_blend as u32,
            _pad2: 0,
            norms_b: ptr::null(),
            norms_b_len: 0,
            _pad3: 0,
            tans_a: dt.as_ptr(),
            tans_a_len: v_blend as u32,
            _pad4: 0,
            tans_b: ptr::null(),
            tans_b_len: 0,
            _pad5: 0,
            weight_a: 0.1 + 0.05 * k as f32,
            weight_b: 0.0,
        })
        .collect();
    let mut dst_p = vec![[0.0f32; 3]; v_blend];
    let mut dst_n = vec![[0.0f32; 3]; v_blend];
    let mut dst_t = vec![[0.0f32; 4]; v_blend];
    let mats: Vec<[f32; 16]> = (0..32).map(|_| identity_mat()).collect();
    let weights: Vec<NativeBoneWeight> = (0..v_blend)
        .map(|i| NativeBoneWeight {
            weight0: 0.5,
            weight1: 0.3,
            weight2: 0.15,
            weight3: 0.05,
            bone_index0: (i % 32) as i32,
            bone_index1: ((i + 1) % 32) as i32,
            bone_index2: ((i + 2) % 32) as i32,
            bone_index3: ((i + 3) % 32) as i32,
        })
        .collect();
    let mut bounds = NativeSkinBounds::default();
    let skin_job = NativeSkinJob {
        vertex_count: v_blend as u32,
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
        out_bounds: &mut bounds,
    };
    unsafe { skinning::skin_mesh(&skin_job) };
    let (_, alloc_sk) = test_alloc::measure(|| unsafe {
        skinning::skin_mesh(&skin_job);
    });
    let iters_sk = 200;
    let t_sk = Instant::now();
    for _ in 0..iters_sk {
        unsafe { skinning::skin_mesh(&skin_job) };
    }
    print_row(
        "skinning_4k_8blends_fixed4",
        t_sk.elapsed().as_secs_f64() * 1e6 / (iters_sk as f64),
        alloc_sk.allocs,
        alloc_sk.bytes,
        "verts=4096,blends=8",
    );

    // 4d. Particle sim + sorted quad mesh build (2,500 particles)
    let p_count = 2_500usize;
    let mut parts: Vec<NativeParticle> = (0..p_count)
        .map(|i| NativeParticle {
            position: [
                rng.range(-20.0, 20.0),
                rng.range(0.0, 15.0),
                rng.range(-20.0, 20.0),
            ],
            velocity: [
                rng.range(-2.0, 2.0),
                rng.range(0.5, 4.0),
                rng.range(-2.0, 2.0),
            ],
            animated_velocity: [0.0; 3],
            noise_impulse: [0.0; 3],
            rotation: [0.0, 0.0, rng.range(0.0, 6.28)],
            angular_velocity: [0.0, 0.0, 1.0],
            start_size: [0.5, 0.5, 0.5],
            axis_of_rotation: [0.0, 0.0, 1.0],
            start_color: [255, 220, 180, 255],
            lifetime: rng.range(1.0, 5.0),
            start_lifetime: 5.0,
            inv_start_lifetime: 0.2,
            random_seed: (i as u32).wrapping_mul(2654435761) | 1,
            flags: 0,
            mesh_index: 0,
            age_percent: rng.range(0.0, 80.0),
            ..Default::default()
        })
        .collect();
    let mut marks = vec![0u8; p_count];
    let mut slot_pts = vec![[0.0f32; 3]; p_count];
    let mut force_rng = [UnityRng::from_seed(42); 4];
    let curves = vec![
        NativeCurve {
            scalar: 1.0,
            mode: CURVE_MODE_CONSTANT,
            ..Default::default()
        };
        CURVE_SLOTS_PER_SYSTEM.max(32)
    ];
    let step_cfg = NativeStepConfig {
        flags: CFG_HAS_GRAVITY | CFG_FORCE_ENABLED | CFG_NOISE_ENABLED,
        dt: 1.0 / 60.0,
        nt: 0.5,
        max_particles: p_count as i32,
        curve_base: 0,
        sim_space: SIM_SPACE_WORLD,
        gravity: [0.0, -9.81, 0.0],
        world_to_sim: math::QUAT_IDENTITY,
        emitter_rotation: math::QUAT_IDENTITY,
        limit_to_module: math::QUAT_IDENTITY,
        limit_from_module: math::QUAT_IDENTITY,
        noise_frequency: 1.0,
        noise_quality: 1,
        noise_octave_count: 1,
        noise_octave_scale: 2.0,
        noise_octave_multiplier: 0.5,
        ..Default::default()
    };
    let parts_tpl = parts.clone();
    particles::step_particles_slice(
        &mut parts,
        &step_cfg,
        &curves,
        &[],
        Some(&mut force_rng),
        &mut marks,
        Some(&mut slot_pts),
        None,
        None,
        false,
    );
    parts.copy_from_slice(&parts_tpl);
    let (_, alloc_psim) = test_alloc::measure(|| {
        particles::step_particles_slice(
            &mut parts,
            &step_cfg,
            &curves,
            &[],
            Some(&mut force_rng),
            &mut marks,
            Some(&mut slot_pts),
            None,
            None,
            false,
        );
    });
    let iters_ps = 120;
    let mut total_ps = std::time::Duration::ZERO;
    for _ in 0..iters_ps {
        parts.copy_from_slice(&parts_tpl);
        let t = Instant::now();
        particles::step_particles_slice(
            &mut parts,
            &step_cfg,
            &curves,
            &[],
            Some(&mut force_rng),
            &mut marks,
            Some(&mut slot_pts),
            None,
            None,
            false,
        );
        total_ps += t.elapsed();
    }
    print_row(
        "particles_sim_2500_noise",
        total_ps.as_secs_f64() * 1e6 / (iters_ps as f64),
        alloc_psim.allocs,
        alloc_psim.bytes,
        "n=2500",
    );

    // 4e. Particle sorted quad mesh build (2,500 particles, SORT_MODE_DISTANCE)
    let build_cfg = NativeParticleBuildConfig {
        flags: BUILD_FLAG_STREAM_NORMALS
            | BUILD_FLAG_STREAM_TANGENTS
            | BUILD_FLAG_STREAM_COLORS
            | BUILD_FLAG_FAST_DEFAULT_UV,
        render_mode: RENDER_MODE_BILLBOARD,
        sort_mode: SORT_MODE_DISTANCE,
        to_world: identity_mat(),
        local_frame: identity_mat(),
        emitter_scale: [1.0, 1.0, 1.0],
        system_rotation: math::QUAT_IDENTITY,
        output_rotation: math::QUAT_IDENTITY,
        stream_count: 5,
        uv_channel_count: 1,
        view: NativeParticleView {
            position: [0.0, 5.0, -30.0],
            orthographic: 0,
            right: [1.0, 0.0, 0.0],
            orthographic_size: 10.0,
            up: [0.0, 1.0, 0.0],
            tan_half_fov: 0.577,
            forward: [0.0, 0.0, 1.0],
            aspect: 1.77,
            velocity: [0.0; 3],
            _pad: 0,
        },
        ..Default::default()
    };
    let mut out_pos = vec![[0.0f32; 3]; p_count * 4];
    let mut out_nrm = vec![[0.0f32; 3]; p_count * 4];
    let mut out_tan = vec![[0.0f32; 4]; p_count * 4];
    let mut out_col = vec![[0u8; 4]; p_count * 4];
    let mut out_uv0 = vec![[0.0f32; 4]; p_count * 4];
    let mut out_idx = vec![0i32; p_count * 6];
    let mut uvs = [ptr::null_mut(); 8];
    uvs[0] = out_uv0.as_mut_ptr();
    let outputs = NativeParticleMeshOutputs {
        positions: out_pos.as_mut_ptr(),
        normals: out_nrm.as_mut_ptr(),
        tangents: out_tan.as_mut_ptr(),
        colors: out_col.as_mut_ptr(),
        uvs,
        indices: out_idx.as_mut_ptr(),
        vertex_capacity: (p_count * 4) as u32,
        index_capacity: (p_count * 6) as u32,
        particle_first: ptr::null_mut(),
        particle_first_index: ptr::null_mut(),
        particle_centres: ptr::null_mut(),
        particle_transforms: ptr::null_mut(),
        particle_capacity: 0,
        _pad: 0,
    };
    let streams: [u8; 5] = [0, 1, 2, 3, 4];
    let gradients = [particle_mesh::NativeGradient::default(); particle_mesh::MESH_GRADIENT_SLOTS];
    let pm_api = particle_mesh::api();
    let mut pm_res = NativeParticleMeshResult::default();
    let run_quads = |res: &mut NativeParticleMeshResult| {
        (pm_api.build_quads)(
            parts_tpl.as_ptr(),
            p_count as u32,
            &build_cfg,
            curves.as_ptr(),
            curves.len() as u32,
            ptr::null(),
            0,
            gradients.as_ptr(),
            gradients.len() as u32,
            ptr::null(),
            0,
            ptr::null(),
            0,
            ptr::null(),
            0,
            streams.as_ptr(),
            ptr::null(),
            0,
            ptr::null(),
            0,
            &outputs,
            res,
        )
    };
    let ok_q = run_quads(&mut pm_res);
    assert_eq!(ok_q, 1, "build_quads must succeed");
    assert_eq!(pm_res.particle_count, p_count as u32);
    let (_, alloc_pq) = test_alloc::measure(|| run_quads(&mut pm_res));
    let iters_pq = 150;
    let t_pq = Instant::now();
    for _ in 0..iters_pq {
        std::hint::black_box(run_quads(&mut pm_res));
    }
    print_row(
        "particle_quads_2500_sorted",
        t_pq.elapsed().as_secs_f64() * 1e6 / (iters_pq as f64),
        alloc_pq.allocs,
        alloc_pq.bytes,
        "n=2500,dist_sort",
    );

    // 4f. Pure particle distance sort (2,500 particles)
    let mut out_order = vec![0i32; p_count];
    (pm_api.sort_particles)(
        parts_tpl.as_ptr(),
        p_count as u32,
        SORT_MODE_DISTANCE,
        build_cfg.to_world.as_ptr(),
        &build_cfg.view,
        out_order.as_mut_ptr(),
        p_count as u32,
    );
    let (_, alloc_psort) = test_alloc::measure(|| {
        (pm_api.sort_particles)(
            parts_tpl.as_ptr(),
            p_count as u32,
            SORT_MODE_DISTANCE,
            build_cfg.to_world.as_ptr(),
            &build_cfg.view,
            out_order.as_mut_ptr(),
            p_count as u32,
        )
    });
    let iters_pso = 500;
    let t_pso = Instant::now();
    for _ in 0..iters_pso {
        std::hint::black_box((pm_api.sort_particles)(
            parts_tpl.as_ptr(),
            p_count as u32,
            SORT_MODE_DISTANCE,
            build_cfg.to_world.as_ptr(),
            &build_cfg.view,
            out_order.as_mut_ptr(),
            p_count as u32,
        ));
    }
    print_row(
        "particle_sort_2500_dist",
        t_pso.elapsed().as_secs_f64() * 1e6 / (iters_pso as f64),
        alloc_psort.allocs,
        alloc_psort.bytes,
        "n=2500",
    );

    let li_before = light_indexing::scratch_allocated_bytes();
    light_indexing::reset_all();
    let li_after = light_indexing::scratch_allocated_bytes();
    println!(
        "RETAINED | light_indexing_reset               | before={li_before} B -> after={li_after} B"
    );

    let pm_before = particle_mesh::staging::staging_and_scratch_allocated_bytes();
    particle_mesh::staging::ffi_reset_buffers();
    let pm_after = particle_mesh::staging::staging_and_scratch_allocated_bytes();
    println!(
        "RETAINED | particle_mesh_reset                | before={pm_before} B -> after={pm_after} B"
    );
}

fn bench_terrain_trees() {
    use crate::terrain_trees::{
        self, NativeTerrainLegacyBillboard, NativeTerrainTreeCullCounts,
        NativeTerrainTreeCullParams, NativeTerrainTreeInstance, NativeTerrainTreePartDesc,
        NativeTerrainTreeVisibleDraw, TREE_PART_FLAG_BILLBOARD, TREE_PART_FLAG_HAS_LOD,
    };

    let _guard = terrain_trees::test_global_lock();
    let mut rng = Rng(0x7EE_BE4C_0001);
    let mut parts = Vec::new();
    for p in 0..4u32 {
        parts.push(NativeTerrainTreePartDesc {
            proto_index: p,
            part_index: p * 2,
            flags: TREE_PART_FLAG_HAS_LOD,
            lod_levels_mask: 1 << 0,
            lod_count: 2,
            lod_forced: -1,
            lod_size: 4.0,
            lod_local_ref: [0.0, 2.0, 0.0],
            root_rot: [0.0, 0.0, 0.0, 1.0],
            root_scale: [1.0; 3],
            part_to_root: identity_mat(),
            mesh_bounds_center: [0.0, 2.0, 0.0],
            mesh_bounds_extents: [1.5, 2.0, 1.5],
            bb_width: 0.0,
            bb_height: 0.0,
            bb_bottom: 0.0,
            lod_thresholds: [0.18, 0.015, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
        });
        parts.push(NativeTerrainTreePartDesc {
            proto_index: p,
            part_index: p * 2 + 1,
            flags: TREE_PART_FLAG_HAS_LOD | TREE_PART_FLAG_BILLBOARD,
            lod_levels_mask: 1 << 1,
            lod_count: 2,
            lod_forced: -1,
            lod_size: 4.0,
            lod_local_ref: [0.0, 2.0, 0.0],
            root_rot: [0.0, 0.0, 0.0, 1.0],
            root_scale: [1.0; 3],
            part_to_root: identity_mat(),
            mesh_bounds_center: [0.0; 3],
            mesh_bounds_extents: [0.0; 3],
            bb_width: 4.0,
            bb_height: 7.0,
            bb_bottom: 0.0,
            lod_thresholds: [0.18, 0.015, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
        });
    }
    let n = 4_000usize;
    let mut instances = Vec::with_capacity(n);
    for i in 0..n {
        instances.push(NativeTerrainTreeInstance {
            position: [rng.range(0.0, 1.0), 0.0, rng.range(0.0, 1.0)],
            width_scale: rng.range(0.8, 1.4),
            height_scale: rng.range(0.8, 1.5),
            rotation: rng.range(0.0, std::f32::consts::TAU),
            prototype_index: (i % 4) as i32,
        });
    }
    let origin = [0.0f32; 3];
    let size = [200.0f32, 20.0, 200.0];
    let handle = terrain_trees::rw_terrain_trees_upsert(
        0,
        origin.as_ptr(),
        size.as_ptr(),
        parts.as_ptr(),
        parts.len() as u32,
        instances.as_ptr(),
        instances.len() as u32,
    );
    let params = NativeTerrainTreeCullParams {
        cam_pos: [100.0, 5.0, 100.0],
        tree_distance: 110.0,
        mesh_cutoff_sq: 40.0 * 40.0,
        has_atlas: 1,
        lod: NativeLodParams {
            cam_pos: [100.0, 5.0, 100.0],
            dist_or_scale_sq: 4.0,
            min_level: 0,
            orthographic: 0,
            has_camera: 1,
            _pad: 0,
        },
    };
    let mut draws = vec![NativeTerrainTreeVisibleDraw::default(); n * 2];
    let mut bbs = vec![NativeTerrainLegacyBillboard::default(); n];
    let mut counts = NativeTerrainTreeCullCounts::default();
    for _ in 0..5 {
        terrain_trees::rw_terrain_trees_cull(
            handle,
            &params,
            draws.as_mut_ptr(),
            draws.len() as u32,
            bbs.as_mut_ptr(),
            bbs.len() as u32,
            &mut counts,
        );
    }
    let (_, alloc_tt) = test_alloc::measure(|| {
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
    let iters = 200;
    let t0 = Instant::now();
    for _ in 0..iters {
        terrain_trees::rw_terrain_trees_cull(
            handle,
            &params,
            draws.as_mut_ptr(),
            draws.len() as u32,
            bbs.as_mut_ptr(),
            bbs.len() as u32,
            &mut counts,
        );
    }
    print_row(
        "terrain_trees_4k_cull_lod",
        t0.elapsed().as_secs_f64() * 1e6 / (iters as f64),
        alloc_tt.allocs,
        alloc_tt.bytes,
        &format!("draws={}", counts.draw_count),
    );
    let tt_before = terrain_trees::terrain_trees_retained_bytes();
    terrain_trees::reset_all();
    let tt_after = terrain_trees::terrain_trees_retained_bytes();
    println!(
        "RETAINED | terrain_trees_reset                | before={tt_before} B -> after={tt_after} B"
    );
}

#[test]
#[ignore]
fn bench_world_hot_paths() {
    // Warm up CPU frequency / P-core scheduling before timing short microbenchmarks.
    let warm_start = Instant::now();
    let mut spin = 1u64;
    while warm_start.elapsed().as_millis() < 100 {
        for _ in 0..10_000 {
            spin = spin.wrapping_mul(6364136223846793005).wrapping_add(1);
        }
    }
    std::hint::black_box(spin);
    println!("=== unbound-world Release Hot-Path Microbenchmarks ===");
    bench_culling();
    bench_draw_table();
    bench_sprite_batch();
    bench_hierarchy_lighting_skinning_particles();
    bench_terrain_trees();
    println!("=== done ===");
}
