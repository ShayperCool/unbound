use super::super::sort_compare::{compare_builtin_camera_opaque, compare_transparent};
use super::super::sort_dispatch::{sort_keys_introsort, sort_keys_vec_with_scratch};
use super::super::sort_radix::RADIX_SMALL_THRESHOLD;
use super::sort_radix::{Lcg, make_fuzz_keys};
use super::*;
use crate::render_world::{NativeSortLevel, NativeSortingGroupDesc, RenderWorld};

#[test]
fn back_to_front_vs_front_to_back_and_transparency_sort_modes() {
    let mut rw = RenderWorld::default();
    let add_at = |rw: &mut RenderWorld, pos: [f32; 3]| -> u32 {
        rw.renderers.add(
            RENDERER_FLAG_ALIVE,
            0,
            1,
            1,
            0,
            -1,
            0,
            1,
            ptr::null_mut(),
            0,
            [0.0; 3],
            [1.0; 3],
            pos,
            [1.0; 3],
        )
    };
    // A: (10, 0, 2) -> Perspective sqrDist = 104, Ortho(+Z) = 2, Custom(+X) = 10
    let s_a = add_at(&mut rw, [10.0, 0.0, 2.0]);
    // B: (0, 0, 8)  -> Perspective sqrDist = 64,  Ortho(+Z) = 8, Custom(+X) = 0
    let s_b = add_at(&mut rw, [0.0, 0.0, 8.0]);
    // C: (5, 0, 5)  -> Perspective sqrDist = 50,  Ortho(+Z) = 5, Custom(+X) = 5
    let s_c = add_at(&mut rw, [5.0, 0.0, 5.0]);

    let table_id = 1u32;
    rw.draw_table_mut(table_id).reset(1);
    let mut seq = 1i64;
    for (slot, mat) in [(s_a, 100u64), (s_b, 200), (s_c, 300)] {
        let mut e = make_entry(
            slot as u64 + 1,
            0,
            mat,
            slot + 1,
            1,
            0,
            0,
            ENTRY_FLAG_HAS_MODEL,
            1,
        );
        e.renderer_slot = slot;
        e.queue = 3000;
        e.queue_key = 3000u32 ^ 0x8000_0000;
        rw.draw_table_mut(table_id).set_slot(
            slot,
            1,
            DRAW_SLOT_NATIVE,
            ptr::null_mut(),
            0,
            0,
            &[e],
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
    }

    let vis = [s_a, s_b, s_c];
    let common_transparent = SORT_CRITERIA_SORTING_LAYER
        | SORT_CRITERIA_RENDER_QUEUE
        | SORT_CRITERIA_BACK_TO_FRONT
        | SORT_CRITERIA_OPTIMIZE_STATE_CHANGES;

    // 1. Perspective BackToFront: A(104) -> B(64) -> C(50)
    let mut p = NativeVisibleEmitParams {
        stamp: 1,
        layer_mask: 1,
        rendering_layer_mask: 1,
        range_low: 0,
        range_high: 5000,
        sorting_criteria: common_transparent,
        use_queue: 1,
        can_direct_emit: 1,
        all_sorting_layers: 1,
        distance_axis_mode: 0, // Perspective
        cam_pos: [0.0, 0.0, 0.0],
        cam_axis: [0.0, 0.0, 1.0],
        default_rendering_layer_mask: 1,
        rendering_layer_str_id: 1,
        sequence_start: 1,
        ..Default::default()
    };
    let res = unsafe { collect_and_emit_visible(&mut rw, table_id, &vis, &p) };
    assert_eq!(res.emitted_direct, 1);
    let seg = rw.draw_table_mut(table_id).segments[0];
    assert_eq!((seg.first_material, seg.last_material), (100, 300));

    // 2. Orthographic (+Z) BackToFront: B(8) -> C(5) -> A(2)
    p.distance_axis_mode = 1;
    p.cam_axis = [0.0, 0.0, 1.0];
    let _ = unsafe { collect_and_emit_visible(&mut rw, table_id, &vis, &p) };
    let seg = rw.draw_table_mut(table_id).segments[0];
    assert_eq!((seg.first_material, seg.last_material), (200, 100));

    // 3. CustomAxis (+X) BackToFront: A(10) -> C(5) -> B(0)
    p.cam_axis = [1.0, 0.0, 0.0];
    let _ = unsafe { collect_and_emit_visible(&mut rw, table_id, &vis, &p) };
    let seg = rw.draw_table_mut(table_id).segments[0];
    assert_eq!((seg.first_material, seg.last_material), (100, 200));

    // 4. FrontToBack (QuantizedFrontToBack without OptimizeStateChanges) along +Z: A(2) -> C(5) -> B(8)
    p.cam_axis = [0.0, 0.0, 1.0];
    p.sorting_criteria = SORT_CRITERIA_RENDER_QUEUE | SORT_CRITERIA_QUANTIZED_FRONT_TO_BACK;
    p.use_front_to_back = 1;
    let _ = unsafe { collect_and_emit_visible(&mut rw, table_id, &vis, &p) };
    let seg = rw.draw_table_mut(table_id).segments[0];
    assert_eq!((seg.first_material, seg.last_material), (100, 200));
}

#[test]
fn sorting_group_nested_sort_at_root_disabled_and_layer_filtering() {
    let mut rw = RenderWorld::default();
    // Group 0: outer (layer 1, order 10, pos z=5)
    // Group 1: inner child of 0 (layer 0, order 1, pos z=2)
    // Group 2: inner child of 0 WITH sort_at_root=1 (layer 0, order -5, pos z=2) -> breaks out of Group 0!
    // Group 3: disabled child of 0 (must be skipped, inheriting Group 0!)
    rw.sorting_groups.sync(&[
        NativeSortingGroupDesc {
            instance_id: 100,
            sorting_layer_value: 1,
            sorting_order: 10,
            parent_group_slot: -1,
            fallback_pos: [0.0, 0.0, 5.0],
            sort_at_root: 0,
            enabled: 1,
            ..Default::default()
        },
        NativeSortingGroupDesc {
            instance_id: 101,
            sorting_layer_value: 0,
            sorting_order: 1,
            parent_group_slot: 0,
            fallback_pos: [0.0, 0.0, 2.0],
            sort_at_root: 0,
            enabled: 1,
            ..Default::default()
        },
        NativeSortingGroupDesc {
            instance_id: 102,
            sorting_layer_value: 0,
            sorting_order: -5,
            parent_group_slot: 0,
            fallback_pos: [0.0, 0.0, 2.0],
            sort_at_root: 1,
            enabled: 1,
            ..Default::default()
        },
        NativeSortingGroupDesc {
            instance_id: 103,
            sorting_layer_value: 5,
            sorting_order: 99,
            parent_group_slot: 0,
            fallback_pos: [0.0, 0.0, 1.0],
            sort_at_root: 0,
            enabled: 0,
            ..Default::default()
        },
    ]);

    rw.draw_table_mut(2).reset(1);
    let mut add_r = |sorting_order: i32, group_slot: i32, mat: u64| -> u32 {
        let s = rw.renderers.add(
            RENDERER_FLAG_ALIVE,
            0,
            1,
            1,
            0,
            -1,
            0,
            1,
            ptr::null_mut(),
            0,
            [0.0; 3],
            [1.0; 3],
            [0.0, 0.0, 1.0],
            [1.0; 3],
        );
        rw.renderers.set_sorting(s, sorting_order, 0, group_slot);
        let mut e = make_entry(
            s as u64 + 1,
            0,
            mat,
            s + 1,
            1,
            0,
            0,
            ENTRY_FLAG_HAS_MODEL,
            1,
        );
        e.renderer_slot = s;
        e.queue = 3000;
        e.queue_key = 3000u32 ^ 0x8000_0000;
        e.sorting_order = sorting_order;
        let mut seq = 1i64;
        rw.draw_table_mut(2).set_slot(
            s,
            1,
            DRAW_SLOT_NATIVE,
            ptr::null_mut(),
            0,
            0,
            &[e],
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
        s
    };
    // s_in_inner: inside Group 0 -> Group 1 (effective outer layer 1, order 10)
    let s_in_inner = add_r(-100, 1, 1000);
    // s_root_break: inside Group 2 (sortAtRoot=1 -> effective layer 0, order -5) -> MUST sort BEFORE ungrouped (layer 0, order 0)!
    let s_root_break = add_r(500, 2, 2000);
    // s_ungrouped: layer 0, order 0 -> sorts after s_root_break, before Group 0!
    let s_ungrouped = add_r(0, -1, 3000);
    // s_disabled_child: inside disabled Group 3 -> inherits Group 0 (layer 1, order 10);
    // inside Group 0 it compares directly against Group 1 (layer 0, order 1) with its own order 50 -> sorts AFTER s_in_inner!
    let s_disabled_child = add_r(50, 3, 4000);

    let vis = [s_in_inner, s_root_break, s_ungrouped, s_disabled_child];
    let p = NativeVisibleEmitParams {
        stamp: 1,
        layer_mask: 1,
        rendering_layer_mask: 1,
        range_low: 0,
        range_high: 5000,
        sorting_criteria: SORT_CRITERIA_SORTING_LAYER
            | SORT_CRITERIA_RENDER_QUEUE
            | SORT_CRITERIA_BACK_TO_FRONT,
        use_queue: 1,
        can_direct_emit: 1,
        all_sorting_layers: 1,
        cam_pos: [0.0; 3],
        cam_axis: [0.0, 0.0, 1.0],
        default_rendering_layer_mask: 1,
        rendering_layer_str_id: 1,
        sequence_start: 1,
        ..Default::default()
    };
    let res = unsafe { collect_and_emit_visible(&mut rw, 2, &vis, &p) };
    assert_eq!(res.emitted_direct, 1);
    let dt = rw.draw_table_mut(2);
    let mats: Vec<u64> = dt
        .sort_keys
        .iter()
        .map(|k| dt.entries[k.index as usize].material_handle)
        .collect();
    // Exact order: s_root_break (2000) -> s_ungrouped (3000) -> s_in_inner (1000) -> s_disabled_child (4000)
    assert_eq!(mats, vec![2000, 3000, 1000, 4000]);

    // Layer filtering: only sorting layer 1 -> keeps Group 0 members (s_in_inner, s_disabled_child) and excludes s_root_break (layer 0) & s_ungrouped (layer 0)!
    let mut p_filtered = p;
    p_filtered.all_sorting_layers = 0;
    p_filtered.sorting_layer_min = 1;
    p_filtered.sorting_layer_max = 1;
    let _ = unsafe { collect_and_emit_visible(&mut rw, 2, &vis, &p_filtered) };
    let dt = rw.draw_table_mut(2);
    let filtered_mats: Vec<u64> = dt
        .sort_keys
        .iter()
        .map(|k| dt.entries[k.index as usize].material_handle)
        .collect();
    assert_eq!(filtered_mats, vec![1000, 4000]);
}

#[test]
fn non_transitive_transparent_sort_stays_safe_and_complete() {
    let levels = [NativeSortLevel {
        id: 300,
        sorting_layer: 0,
        sorting_order: 0,
        distance: 5.0,
    }];
    let mut keys = Vec::with_capacity(20);
    for i in 0..20 {
        let mut k = NativeSortKey {
            index: i,
            ..Default::default()
        };
        if i == 0 {
            k.queue = 3000;
            k.distance = 5.0;
            k.sequence = 0;
        } else if i == 9 {
            k.queue = 2500;
            k.distance = 5.0;
            k.sequence = 0;
            k.group_level_start = 0;
            k.group_level_count = 1;
        } else if i == 19 {
            k.queue = 2000;
            k.distance = 5.0;
            k.sequence = 1;
        } else {
            k.queue = 3000;
            k.distance = 1.0;
            k.sequence = (i + 10) as i64;
        }
        keys.push(k);
    }
    sort_keys_in_place(
        &mut keys,
        &levels,
        SORT_CRITERIA_SORTING_LAYER | SORT_CRITERIA_RENDER_QUEUE | SORT_CRITERIA_BACK_TO_FRONT,
    );
    let mut idxs: Vec<i32> = keys.iter().map(|k| k.index).collect();
    idxs.sort_unstable();
    assert_eq!(idxs, (0..20).collect::<Vec<i32>>());
}

#[test]
fn builtin_camera_opaque_sort_honors_quantized_distance_and_no_distance_sort() {
    let mut scratch = SortScratch::default();
    // Same queue (2000), same quantized distance bucket (160.27 vs 167.96), different shaders:
    // lower shader_id draws first even though the higher shader_id item is slightly closer.
    let mut same_bucket = vec![
        NativeSortKey {
            queue: 2000,
            distance: 160.27,
            shader_id: 20,
            state_mat: 200,
            sequence: 1,
            index: 1,
            ..Default::default()
        },
        NativeSortKey {
            queue: 2000,
            distance: 167.96,
            shader_id: 10,
            state_mat: 100,
            sequence: 2,
            index: 2,
            ..Default::default()
        },
    ];
    sort_keys_vec_with_scratch(
        &mut same_bucket,
        &[],
        SORT_MODE_BUILTIN_CAMERA,
        &mut scratch,
    );
    assert_eq!(
        same_bucket.iter().map(|k| k.index).collect::<Vec<_>>(),
        vec![2, 1]
    );

    // Different quantized distance buckets (25.0 vs 250_000.0):
    // FrontToBack draws nearer bucket first; NoDistanceSort skips distance and sorts by shader.
    let base_diff = vec![
        NativeSortKey {
            queue: 2000,
            distance: 25.0,
            shader_id: 20,
            state_mat: 200,
            sequence: 1,
            index: 1,
            ..Default::default()
        },
        NativeSortKey {
            queue: 2000,
            distance: 250_000.0,
            shader_id: 10,
            state_mat: 100,
            sequence: 2,
            index: 2,
            ..Default::default()
        },
    ];
    let mut ftb = base_diff.clone();
    sort_keys_vec_with_scratch(&mut ftb, &[], SORT_MODE_BUILTIN_CAMERA, &mut scratch);
    assert_eq!(ftb.iter().map(|k| k.index).collect::<Vec<_>>(), vec![1, 2]);

    let mut no_dist = base_diff;
    let crit_no_dist = SORT_MODE_BUILTIN_CAMERA | SORT_MODE_BUILTIN_NO_DISTANCE_SORT;
    sort_keys_vec_with_scratch(&mut no_dist, &[], crit_no_dist, &mut scratch);
    assert_eq!(
        no_dist.iter().map(|k| k.index).collect::<Vec<_>>(),
        vec![2, 1]
    );

    // Verify introsort reference matches radix fast path for large opaque partitions across
    // FrontToBack and NoDistanceSort, duplicate sequences, and mirrored state_mat bit 32.
    let mut rng = Lcg(0x5eed_cafe_1234_5678);
    for &crit in &[SORT_MODE_BUILTIN_CAMERA, crit_no_dist] {
        for &dup_seq in &[false, true] {
            let mut skewed = make_fuzz_keys(&mut rng, 520, dup_seq, true, true, false);
            for (i, k) in skewed.iter_mut().enumerate() {
                k.queue = if i < 500 { 2000 } else { 3000 };
                if i % 3 == 0 {
                    // Set key_mirrored bit 32 to verify it never shifts the opaque sort bucket.
                    k.state_mat |= 1u64 << 32;
                }
                if i % 5 == 0 {
                    k.sort_flags = SORT_KEY_FLAG_GRAB_PASS;
                }
            }
            let mut skewed_exp = skewed.clone();
            sort_keys_introsort(&mut skewed_exp, &[], crit);
            sort_keys_vec_with_scratch(&mut skewed, &[], crit, &mut scratch);
            assert_eq!(
                skewed.iter().map(|k| k.index).collect::<Vec<_>>(),
                skewed_exp.iter().map(|k| k.index).collect::<Vec<_>>()
            );
        }
    }

    // Control: same shader and material inside one quantized distance bucket must sort
    // front-to-back by exact distance before mesh handle under FrontToBack, while
    // NoDistanceSort ignores distance and groups by mesh handle.
    let same_mat_diff_mesh = vec![
        NativeSortKey {
            queue: 2000,
            distance: 167.96,
            shader_id: 10,
            state_mat: 100,
            mesh: 1,
            sequence: 1,
            index: 1,
            ..Default::default()
        },
        NativeSortKey {
            queue: 2000,
            distance: 160.27,
            shader_id: 10,
            state_mat: 100,
            mesh: 99,
            sequence: 2,
            index: 2,
            ..Default::default()
        },
    ];
    let mut same_mat_ftb = same_mat_diff_mesh.clone();
    sort_keys_vec_with_scratch(
        &mut same_mat_ftb,
        &[],
        SORT_MODE_BUILTIN_CAMERA,
        &mut scratch,
    );
    assert_eq!(
        same_mat_ftb.iter().map(|k| k.index).collect::<Vec<_>>(),
        vec![2, 1]
    );
    let mut same_mat_no_dist = same_mat_diff_mesh;
    sort_keys_vec_with_scratch(&mut same_mat_no_dist, &[], crit_no_dist, &mut scratch);
    assert_eq!(
        same_mat_no_dist.iter().map(|k| k.index).collect::<Vec<_>>(),
        vec![1, 2]
    );

    // Exercise the <=31 and <=64 radix fast paths (> RADIX_SMALL_THRESHOLD) with same
    // shader/material, tight quantized bucket, and distinct exact distances + mesh handles.
    for &(mesh_step, label) in &[(1u64, "radix32"), (1u64 << 20, "radix64")] {
        let n = RADIX_SMALL_THRESHOLD + 24;
        let base: Vec<NativeSortKey> = (0..n)
            .map(|i| NativeSortKey {
                queue: 2000,
                // Decreasing distance within one quantized bucket while mesh increases.
                distance: 160.27 + ((n - 1 - i) as f32) * 0.001,
                shader_id: 10,
                state_mat: 100,
                mesh: 1 + (i as u64) * mesh_step,
                sequence: (i + 1) as i64,
                index: i as i32,
                ..Default::default()
            })
            .collect();
        let mut ftb = base.clone();
        let mut ftb_exp = base.clone();
        sort_keys_introsort(&mut ftb_exp, &[], SORT_MODE_BUILTIN_CAMERA);
        sort_keys_vec_with_scratch(&mut ftb, &[], SORT_MODE_BUILTIN_CAMERA, &mut scratch);
        assert_eq!(
            ftb.iter().map(|k| k.index).collect::<Vec<_>>(),
            ftb_exp.iter().map(|k| k.index).collect::<Vec<_>>(),
            "{label} FrontToBack mismatch"
        );
        assert_eq!(
            ftb.first().unwrap().index,
            (n - 1) as i32,
            "{label} FrontToBack nearest first"
        );

        let mut nd = base.clone();
        let mut nd_exp = base;
        sort_keys_introsort(&mut nd_exp, &[], crit_no_dist);
        sort_keys_vec_with_scratch(&mut nd, &[], crit_no_dist, &mut scratch);
        assert_eq!(
            nd.iter().map(|k| k.index).collect::<Vec<_>>(),
            nd_exp.iter().map(|k| k.index).collect::<Vec<_>>(),
            "{label} NoDistanceSort mismatch"
        );
        assert_eq!(
            nd.first().unwrap().index,
            0,
            "{label} NoDistanceSort lowest mesh first"
        );
    }

    // Control: bit 32 (key_mirrored) in state_mat must not change opaque sort order.
    let mut mirrored = vec![
        NativeSortKey {
            queue: 2000,
            distance: 10.0,
            shader_id: 10,
            state_mat: 100 | (1u64 << 32),
            mesh: 1,
            sequence: 1,
            index: 1,
            ..Default::default()
        },
        NativeSortKey {
            queue: 2000,
            distance: 10.0,
            shader_id: 10,
            state_mat: 200,
            mesh: 1,
            sequence: 2,
            index: 2,
            ..Default::default()
        },
    ];
    sort_keys_vec_with_scratch(&mut mirrored, &[], SORT_MODE_BUILTIN_CAMERA, &mut scratch);
    assert_eq!(
        mirrored.iter().map(|k| k.index).collect::<Vec<_>>(),
        vec![1, 2]
    );
}

#[test]
fn builtin_opaque_grab_pass_sorts_after_non_grab_in_same_queue() {
    let mut scratch = SortScratch::default();
    let crit_no_dist = SORT_MODE_BUILTIN_CAMERA | SORT_MODE_BUILTIN_NO_DISTANCE_SORT;
    for &crit in &[SORT_MODE_BUILTIN_CAMERA, crit_no_dist] {
        // GrabPass object is closer (z=3), lower shader_id, and earlier sequence than
        // plain opaque background (z=5), both at queue 2000; plus a queue-2001 non-grab
        // object that must still draw after queue-2000 GrabPass (measured on Unity 6000.0.71f1).
        let mut keys = vec![
            NativeSortKey {
                queue: 2000,
                distance: 3.0,
                shader_id: 1,
                state_mat: 1,
                mesh: 1,
                sequence: 1,
                index: 10, // GrabPass q=2000
                sort_flags: SORT_KEY_FLAG_GRAB_PASS,
                ..Default::default()
            },
            NativeSortKey {
                queue: 2001,
                distance: 4.0,
                shader_id: 2,
                state_mat: 2,
                mesh: 2,
                sequence: 2,
                index: 20, // Plain opaque q=2001
                sort_flags: 0,
                ..Default::default()
            },
            NativeSortKey {
                queue: 2000,
                distance: 5.0,
                shader_id: 99,
                state_mat: 99,
                mesh: 99,
                sequence: 3,
                index: 30, // Plain opaque q=2000
                sort_flags: 0,
                ..Default::default()
            },
        ];
        let mut expected = keys.clone();
        sort_keys_introsort(&mut expected, &[], crit);
        sort_keys_vec_with_scratch(&mut keys, &[], crit, &mut scratch);
        assert_eq!(
            keys.iter().map(|k| k.index).collect::<Vec<_>>(),
            vec![30, 10, 20],
            "crit={crit:#x}: non-grab q=2000 must precede grab q=2000, which precedes q=2001"
        );
        assert_eq!(
            keys.iter().map(|k| k.index).collect::<Vec<_>>(),
            expected.iter().map(|k| k.index).collect::<Vec<_>>(),
            "radix fast path must match introsort comparator"
        );

        // Large partitions (n = 96 > RADIX_SMALL_THRESHOLD) spanning Key32 (total_bits <= 31),
        // Key64 (32..=64), and Key128 (65..=128) radix fast paths.
        for (tier, (mesh_step, shader_step, mat_step, dist_scale)) in [
            ("key32", (1u64, 1u32, 1u64, 0.0f32)),
            ("key64", (1u64 << 18, 1u32 << 10, 1u64 << 10, 1.0f32)),
            ("key128", (1u64 << 42, 1u32 << 20, 1u64 << 20, 13.7f32)),
        ] {
            let mut rng = Lcg(0x00ab_cd12_3456_7890 ^ (mesh_step.wrapping_mul(31)));
            let mut large = Vec::with_capacity(96);
            for i in 0..96u32 {
                let queue = match rng.next_u32() % 3 {
                    0 => 2000,
                    1 => 2001,
                    _ => 2450,
                };
                let is_grab = (rng.next_u32() & 1) != 0;
                // Make grab draws intentionally closer / lower shader_id so any missing
                // grab bit in Key32/Key64/Key128 packing immediately mis-orders them.
                let dist = if dist_scale == 0.0 {
                    10.0
                } else if is_grab {
                    1.0 + (rng.next_u32() % 5) as f32 * dist_scale
                } else {
                    500.0 + (rng.next_u32() % 50) as f32 * dist_scale
                };
                let sh =
                    ((rng.next_u32() % 7) + if is_grab { 1 } else { 8 }).wrapping_mul(shader_step);
                let mat = (((rng.next_u32() % 11) + 1) as u64).wrapping_mul(mat_step);
                let mesh = (((rng.next_u32() % 13) + 1) as u64).wrapping_mul(mesh_step);
                large.push(NativeSortKey {
                    queue,
                    distance: dist,
                    shader_id: sh,
                    state_mat: mat,
                    mesh,
                    submesh_or_index_start: rng.next_u32() % 3,
                    sequence: (96 - i) as i64,
                    index: i as i32,
                    sort_flags: if is_grab { SORT_KEY_FLAG_GRAB_PASS } else { 0 },
                    ..Default::default()
                });
            }
            let mut expected_large = large.clone();
            sort_keys_introsort(&mut expected_large, &[], crit);
            sort_keys_vec_with_scratch(&mut large, &[], crit, &mut scratch);
            assert_eq!(
                large.iter().map(|k| k.index).collect::<Vec<_>>(),
                expected_large.iter().map(|k| k.index).collect::<Vec<_>>(),
                "tier={tier} crit={crit:#x}: radix fast path must match introsort"
            );
            // Verify monotonic (sorting_layer, sorting_order, queue, grab) ordering across the entire sorted output.
            for w in large.windows(2) {
                let a_key = (
                    w[0].sorting_layer,
                    w[0].sorting_order,
                    w[0].queue,
                    (w[0].sort_flags & SORT_KEY_FLAG_GRAB_PASS) != 0,
                );
                let b_key = (
                    w[1].sorting_layer,
                    w[1].sorting_order,
                    w[1].queue,
                    (w[1].sort_flags & SORT_KEY_FLAG_GRAB_PASS) != 0,
                );
                assert!(
                    a_key <= b_key,
                    "tier={tier} crit={crit:#x}: out-of-order (layer, order, queue, grab): {a_key:?} > {b_key:?}"
                );
            }
        }
    }
}

#[test]
fn builtin_opaque_sorts_by_sorting_layer_order_and_sorting_group() {
    let mut scratch = SortScratch::default();
    let crit_no_dist = SORT_MODE_BUILTIN_CAMERA | SORT_MODE_BUILTIN_NO_DISTANCE_SORT;
    for &crit in &[SORT_MODE_BUILTIN_CAMERA, crit_no_dist] {
        // Coplanar AlphaTest (2450) and Geometry (2000) draws: sortingLayer beats sortingOrder,
        // sortingOrder beats renderQueue, GrabPass, FrontToBack distance, and rendererPriority,
        // while transparent (> 2500) still always draws after opaque (<= 2500).
        let mut keys = vec![
            // Index 1: Transparent Q3000, layer 0, order 0 -> must still sort LAST.
            NativeSortKey {
                queue: 3000,
                sorting_layer: 0,
                sorting_order: 0,
                distance: 100.0,
                shader_id: 1,
                state_mat: 1,
                sequence: 1,
                index: 1,
                ..Default::default()
            },
            // Index 2: AlphaTest Q2450, layer 1, order 0 -> beats layer 0 order 10.
            NativeSortKey {
                queue: 2450,
                sorting_layer: 1,
                sorting_order: 0,
                distance: 1.0,
                shader_id: 1,
                state_mat: 1,
                sequence: 2,
                index: 2,
                ..Default::default()
            },
            // Index 3: Geometry Q2000, layer 0, order 10 -> beats AlphaTest Q2450 order 1.
            NativeSortKey {
                queue: 2000,
                sorting_layer: 0,
                sorting_order: 10,
                distance: 1.0,
                shader_id: 1,
                state_mat: 1,
                sequence: 3,
                index: 3,
                ..Default::default()
            },
            // Index 4: AlphaTest Q2450, layer 0, order 1 (closer than order 0, non-grab).
            NativeSortKey {
                queue: 2450,
                sorting_layer: 0,
                sorting_order: 1,
                distance: 1.0,
                shader_id: 1,
                state_mat: 1,
                renderer_priority: 0,
                sequence: 4,
                index: 4,
                ..Default::default()
            },
            // Index 5: AlphaTest Q2450, layer 0, order 0 (farther, GrabPass, higher rendererPriority).
            NativeSortKey {
                queue: 2450,
                sorting_layer: 0,
                sorting_order: 0,
                distance: 50.0,
                shader_id: 99,
                state_mat: 99,
                renderer_priority: 100,
                sort_flags: SORT_KEY_FLAG_GRAB_PASS,
                sequence: 5,
                index: 5,
                ..Default::default()
            },
        ];
        let mut expected = keys.clone();
        sort_keys_introsort(&mut expected, &[], crit);
        sort_keys_vec_with_scratch(&mut keys, &[], crit, &mut scratch);
        assert_eq!(
            keys.iter().map(|k| k.index).collect::<Vec<_>>(),
            vec![5, 4, 3, 2, 1],
            "crit={crit:#x}: expected layer->order->queue within opaque, then transparent"
        );
        assert_eq!(
            keys.iter().map(|k| k.index).collect::<Vec<_>>(),
            expected.iter().map(|k| k.index).collect::<Vec<_>>(),
        );

        // SortingGroup hierarchy in opaque: Group 10 (order 5) sorts after Group 20 (order 1)
        // regardless of child order/queue; children inside Group 10 sort by child sorting_order.
        let levels = [
            NativeSortLevel {
                id: 10,
                sorting_layer: 0,
                sorting_order: 5,
                distance: 2.0,
            },
            NativeSortLevel {
                id: 20,
                sorting_layer: 0,
                sorting_order: 1,
                distance: 10.0,
            },
        ];
        let mut grouped = vec![
            // Index 10: Group 10 (order 5), child order 1
            NativeSortKey {
                queue: 2450,
                sorting_layer: 0,
                sorting_order: 1,
                group_level_start: 0,
                group_level_count: 1,
                distance: 2.0,
                sequence: 1,
                index: 10,
                ..Default::default()
            },
            // Index 11: Group 20 (order 1), child order 99
            NativeSortKey {
                queue: 2450,
                sorting_layer: 0,
                sorting_order: 99,
                group_level_start: 1,
                group_level_count: 1,
                distance: 10.0,
                sequence: 2,
                index: 11,
                ..Default::default()
            },
            // Index 12: Group 10 (order 5), child order 0
            NativeSortKey {
                queue: 2450,
                sorting_layer: 0,
                sorting_order: 0,
                group_level_start: 0,
                group_level_count: 1,
                distance: 2.0,
                sequence: 3,
                index: 12,
                ..Default::default()
            },
            // Index 13: Ungrouped order 3 -> sorts between Group 20 (1) and Group 10 (5)
            NativeSortKey {
                queue: 2000,
                sorting_layer: 0,
                sorting_order: 3,
                distance: 1.0,
                sequence: 4,
                index: 13,
                ..Default::default()
            },
        ];
        let mut grouped_exp = grouped.clone();
        sort_keys_introsort(&mut grouped_exp, &levels, crit);
        sort_keys_vec_with_scratch(&mut grouped, &levels, crit, &mut scratch);
        assert_eq!(
            grouped.iter().map(|k| k.index).collect::<Vec<_>>(),
            vec![11, 13, 12, 10],
            "crit={crit:#x}: opaque SortingGroup order and inner child order mismatch"
        );
        assert_eq!(
            grouped.iter().map(|k| k.index).collect::<Vec<_>>(),
            grouped_exp.iter().map(|k| k.index).collect::<Vec<_>>(),
        );

        // Regression: two equal-(layer, order[, dist]) opaque SortingGroups plus an
        // interleaved-sequence ungrouped opaque draw must satisfy strict weak ordering
        // (antisymmetry + transitivity across all triples) and keep each group's children
        // contiguous (never split by an ungrouped draw).
        let tie_levels = vec![
            NativeSortLevel {
                id: 20,
                sorting_layer: 0,
                sorting_order: 0,
                distance: 5.0,
            },
            NativeSortLevel {
                id: 10,
                sorting_layer: 0,
                sorting_order: 0,
                distance: 5.0,
            },
        ];
        let mut tie_items = vec![
            NativeSortKey {
                queue: 2450,
                sorting_layer: 0,
                sorting_order: 1,
                distance: 5.0,
                group_level_start: 0,
                group_level_count: 1,
                sequence: 1,
                index: 101,
                ..Default::default()
            },
            NativeSortKey {
                queue: 2450,
                sorting_layer: 0,
                sorting_order: 0,
                distance: 5.0,
                sequence: 2,
                index: 200,
                ..Default::default()
            },
            NativeSortKey {
                queue: 2450,
                sorting_layer: 0,
                sorting_order: 0,
                distance: 5.0,
                group_level_start: 0,
                group_level_count: 1,
                sequence: 3,
                index: 100,
                ..Default::default()
            },
            NativeSortKey {
                queue: 2450,
                sorting_layer: 0,
                sorting_order: 1,
                distance: 5.0,
                group_level_start: 1,
                group_level_count: 1,
                sequence: 4,
                index: 301,
                ..Default::default()
            },
            NativeSortKey {
                queue: 2450,
                sorting_layer: 0,
                sorting_order: 0,
                distance: 5.0,
                group_level_start: 1,
                group_level_count: 1,
                sequence: 5,
                index: 300,
                ..Default::default()
            },
        ];
        let no_dist = (crit & SORT_MODE_BUILTIN_NO_DISTANCE_SORT) != 0;
        for a in &tie_items {
            assert_eq!(
                compare_builtin_camera_opaque(a, a, no_dist, &tie_levels),
                std::cmp::Ordering::Equal
            );
            for b in &tie_items {
                let ab = compare_builtin_camera_opaque(a, b, no_dist, &tie_levels);
                let ba = compare_builtin_camera_opaque(b, a, no_dist, &tie_levels);
                assert_eq!(ab, ba.reverse(), "antisymmetry violated for crit={crit:#x}");
                for c in &tie_items {
                    let bc = compare_builtin_camera_opaque(b, c, no_dist, &tie_levels);
                    let ac = compare_builtin_camera_opaque(a, c, no_dist, &tie_levels);
                    if ab == std::cmp::Ordering::Less && bc == std::cmp::Ordering::Less {
                        assert_eq!(
                            ac,
                            std::cmp::Ordering::Less,
                            "transitivity violated for crit={crit:#x}"
                        );
                    }
                }
            }
        }
        let mut tie_exp = tie_items.clone();
        sort_keys_introsort(&mut tie_exp, &tie_levels, crit);
        sort_keys_vec_with_scratch(&mut tie_items, &tie_levels, crit, &mut scratch);
        // Ungrouped (200) precedes Group id=10 (300, 301) precedes Group id=20 (100, 101).
        assert_eq!(
            tie_items.iter().map(|k| k.index).collect::<Vec<_>>(),
            vec![200, 300, 301, 100, 101],
            "crit={crit:#x}: equal-(layer,order) ungrouped draw must not split SortingGroups"
        );
        assert_eq!(
            tie_items.iter().map(|k| k.index).collect::<Vec<_>>(),
            tie_exp.iter().map(|k| k.index).collect::<Vec<_>>(),
        );

        // Large ungrouped opaque partitions (> RADIX_SMALL_THRESHOLD) spanning Key32, Key64,
        // and Key128 radix tiers with varying negative/positive sorting_layer & sorting_order.
        for (tier, (layer_span, order_span, mesh_step, shader_step, vary_dist)) in [
            ("key32", (3i32, 7i32, 1u64, 1u32, false)),
            ("key64", (17i32, 500i32, 1u64 << 18, 1u32 << 8, true)),
            ("key128", (1000i32, 30000i32, 1u64 << 42, 1u32 << 20, true)),
        ] {
            let mut rng = Lcg(0x9e37_79b9_7f4a_7c15 ^ (order_span as u64));
            let mut large = Vec::with_capacity(96);
            for i in 0..96u32 {
                let layer = (rng.next_u32() % (layer_span as u32)) as i32 - (layer_span / 2);
                let order = (rng.next_u32() % (order_span as u32)) as i32 - (order_span / 2);
                let queue = if (rng.next_u32() & 1) == 0 {
                    2000
                } else {
                    2450
                };
                large.push(NativeSortKey {
                    queue,
                    sorting_layer: layer,
                    sorting_order: order,
                    distance: if vary_dist {
                        1.0 + (rng.next_u32() % 500) as f32
                    } else {
                        5.0
                    },
                    shader_id: ((rng.next_u32() % 7) + 1).wrapping_mul(shader_step),
                    state_mat: ((rng.next_u32() % 11) + 1) as u64,
                    mesh: (((rng.next_u32() % 13) + 1) as u64).wrapping_mul(mesh_step),
                    submesh_or_index_start: rng.next_u32() % 3,
                    sequence: (96 - i) as i64,
                    index: i as i32,
                    sort_flags: if (rng.next_u32() & 3) == 0 {
                        SORT_KEY_FLAG_GRAB_PASS
                    } else {
                        0
                    },
                    ..Default::default()
                });
            }
            let mut expected_large = large.clone();
            sort_keys_introsort(&mut expected_large, &[], crit);
            sort_keys_vec_with_scratch(&mut large, &[], crit, &mut scratch);
            assert_eq!(
                large.iter().map(|k| k.index).collect::<Vec<_>>(),
                expected_large.iter().map(|k| k.index).collect::<Vec<_>>(),
                "tier={tier} crit={crit:#x}: radix fast path must match introsort"
            );
            for w in large.windows(2) {
                let a_key = (
                    w[0].sorting_layer,
                    w[0].sorting_order,
                    w[0].queue,
                    (w[0].sort_flags & SORT_KEY_FLAG_GRAB_PASS) != 0,
                );
                let b_key = (
                    w[1].sorting_layer,
                    w[1].sorting_order,
                    w[1].queue,
                    (w[1].sort_flags & SORT_KEY_FLAG_GRAB_PASS) != 0,
                );
                assert!(
                    a_key <= b_key,
                    "tier={tier} crit={crit:#x}: out-of-order: {a_key:?} > {b_key:?}"
                );
            }
        }
    }
}

#[test]
fn transparent_tie_breaks_by_signed_material_instance_id_then_sequence_across_small_and_radix_paths()
 {
    let transparent_crit =
        SORT_CRITERIA_SORTING_LAYER | SORT_CRITERIA_RENDER_QUEUE | SORT_CRITERIA_BACK_TO_FRONT;

    for crit in [transparent_crit, SORT_MODE_BUILTIN_CAMERA] {
        // 1. Small slice (introsort path): equal layer/order/queue/distance, sequence opposite to
        //    signed material_instance_id (including negative runtime instance IDs vs positive
        //    asset IDs), plus shared-material tie falling back to sequence ascending.
        let mut small = vec![
            NativeSortKey {
                queue: 3000,
                distance: 10.0,
                material_instance_id: 200,
                sequence: 1,
                index: 0,
                ..Default::default()
            },
            NativeSortKey {
                queue: 3000,
                distance: 10.0,
                material_instance_id: -50,
                sequence: 4,
                index: 1,
                ..Default::default()
            },
            NativeSortKey {
                queue: 3000,
                distance: 10.0,
                material_instance_id: -50,
                sequence: 2,
                index: 2,
                ..Default::default()
            },
            NativeSortKey {
                queue: 3000,
                distance: 10.0,
                material_instance_id: 50,
                sequence: 3,
                index: 3,
                ..Default::default()
            },
        ];
        sort_keys_in_place(&mut small, &[], crit);
        assert_eq!(
            small.iter().map(|k| k.index).collect::<Vec<_>>(),
            vec![2, 1, 3, 0],
            "crit={crit:#x}: small transparent ties must order by signed material_instance_id asc then sequence asc"
        );

        // 2. Large slice (> RADIX_SMALL_THRESHOLD, radix fast path): exercise all 3 key widths
        //    (distance-only Key32, queue+distance Key64, layer+order+queue+distance Key128) and
        //    verify exact equivalence with introsort reference.
        for (tier, vary_queue, vary_layer) in [
            ("key32", false, false),
            ("key64", true, false),
            ("key128", true, true),
        ] {
            let n = 80usize;
            let mut keys = Vec::with_capacity(n);
            for i in 0..n {
                // Intentionally cluster distances/queues/layers so many draws tie on all primary
                // keys while having reversed sequence vs signed material_instance_id.
                let bucket = (i % 4) as i32;
                let mid = if i % 2 == 0 {
                    -((i as i32) * 3 + 1)
                } else {
                    (n as i32 - i as i32) * 5
                };
                keys.push(NativeSortKey {
                    sorting_layer: if vary_layer { bucket % 2 } else { 0 },
                    sorting_order: if vary_layer { (i % 3) as i32 - 1 } else { 0 },
                    queue: if vary_queue {
                        3000 + (bucket % 2)
                    } else {
                        3000
                    },
                    distance: 25.0 + (bucket as f32) * 5.0,
                    material_instance_id: mid,
                    sequence: (i as i64) * 2 + 1,
                    index: i as i32,
                    ..Default::default()
                });
            }
            let mut expected = keys.clone();
            sort_keys_introsort(&mut expected, &[], crit);
            let mut scratch = SortScratch::default();
            sort_keys_vec_with_scratch(&mut keys, &[], crit, &mut scratch);
            assert_eq!(
                keys.iter().map(|k| k.index).collect::<Vec<_>>(),
                expected.iter().map(|k| k.index).collect::<Vec<_>>(),
                "tier={tier} crit={crit:#x}: radix transparent tie-break must match introsort"
            );
        }
    }

    // 3. Control: distinct SortingGroups still tie-break by group.id (not material_instance_id),
    //    while members of the SAME SortingGroup tie-break by signed material_instance_id.
    let levels = vec![
        NativeSortLevel {
            id: 10,
            sorting_layer: 0,
            sorting_order: 0,
            distance: 10.0,
        },
        NativeSortLevel {
            id: 20,
            sorting_layer: 0,
            sorting_order: 0,
            distance: 10.0,
        },
    ];
    let mut grouped = vec![
        NativeSortKey {
            queue: 3000,
            distance: 10.0,
            group_level_start: 1,
            group_level_count: 1,
            material_instance_id: -999, // lower material ID, but higher group ID (20 > 10)
            sequence: 1,
            index: 0,
            ..Default::default()
        },
        NativeSortKey {
            queue: 3000,
            distance: 10.0,
            group_level_start: 0,
            group_level_count: 1,
            material_instance_id: 500, // higher material ID inside group 10
            sequence: 2,
            index: 1,
            ..Default::default()
        },
        NativeSortKey {
            queue: 3000,
            distance: 10.0,
            group_level_start: 0,
            group_level_count: 1,
            material_instance_id: 100, // lower material ID inside group 10
            sequence: 3,
            index: 2,
            ..Default::default()
        },
    ];
    sort_keys_in_place(&mut grouped, &levels, transparent_crit);
    assert_eq!(
        grouped.iter().map(|k| k.index).collect::<Vec<_>>(),
        vec![2, 1, 0],
        "group 10 (members ordered by material_instance_id 100 < 500) must precede group 20"
    );

    // 4. Strict weak ordering & SortingGroup atomicity when grouped and ungrouped draws share
    //    identical (sorting_layer, sorting_order, queue, distance) with reversed
    //    material_instance_id vs sequence.
    let mixed_levels = vec![NativeSortLevel {
        id: 5,
        sorting_layer: 0,
        sorting_order: 0,
        distance: 10.0,
    }];
    let mixed = vec![
        NativeSortKey {
            queue: 3000,
            distance: 10.0,
            material_instance_id: 300,
            sequence: 1,
            index: 0, // ungrouped, higher instance ID, earliest sequence
            ..Default::default()
        },
        NativeSortKey {
            queue: 3000,
            distance: 10.0,
            group_level_start: 0,
            group_level_count: 1,
            material_instance_id: 250,
            sequence: 2,
            index: 1, // group 5, member A
            ..Default::default()
        },
        NativeSortKey {
            queue: 3000,
            distance: 10.0,
            material_instance_id: 100,
            sequence: 3,
            index: 2, // ungrouped, lower instance ID, middle sequence
            ..Default::default()
        },
        NativeSortKey {
            queue: 3000,
            distance: 10.0,
            group_level_start: 0,
            group_level_count: 1,
            material_instance_id: 50,
            sequence: 4,
            index: 3, // group 5, member B
            ..Default::default()
        },
    ];
    // Verify reflexivity, antisymmetry, and transitivity on all triples.
    for i in 0..mixed.len() {
        assert_eq!(
            compare_transparent(&mixed[i], &mixed[i], &mixed_levels),
            std::cmp::Ordering::Equal,
            "reflexivity failed for i={i}"
        );
        for j in 0..mixed.len() {
            let ij = compare_transparent(&mixed[i], &mixed[j], &mixed_levels);
            let ji = compare_transparent(&mixed[j], &mixed[i], &mixed_levels);
            assert_eq!(ij, ji.reverse(), "antisymmetry failed for ({i}, {j})");
            for k in 0..mixed.len() {
                let jk = compare_transparent(&mixed[j], &mixed[k], &mixed_levels);
                let ik = compare_transparent(&mixed[i], &mixed[k], &mixed_levels);
                if ij == std::cmp::Ordering::Less && jk == std::cmp::Ordering::Less {
                    assert_eq!(
                        ik,
                        std::cmp::Ordering::Less,
                        "transitivity failed for ({i}, {j}, {k})"
                    );
                }
            }
        }
    }
    let mut sorted_mixed = mixed;
    sort_keys_in_place(&mut sorted_mixed, &mixed_levels, transparent_crit);
    // Ungrouped (rid 100 then 300) precede group 5 (rid 50 then 250); group 5 stays contiguous.
    assert_eq!(
        sorted_mixed.iter().map(|k| k.index).collect::<Vec<_>>(),
        vec![2, 0, 3, 1],
        "ungrouped must precede grouped at equal distance and SortingGroup 5 must remain atomic"
    );
}
