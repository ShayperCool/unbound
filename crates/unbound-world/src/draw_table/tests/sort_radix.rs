use super::super::sort_dispatch::{
    sort_by_sequence_vec, sort_keys_introsort, sort_keys_vec_with_scratch,
};
use super::super::sort_radix::{SortScratch, f32_to_u32_asc, f32_to_u32_desc, i32_to_u32_asc};
use super::*;
use crate::light_indexing::cmp_f32_csharp;
use crate::render_world::NativeSortLevel;

pub(super) struct Lcg(pub(super) u64);
impl Lcg {
    fn next_u64(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0
    }
    pub(super) fn next_u32(&mut self) -> u32 {
        (self.next_u64() >> 32) as u32
    }
}

pub(super) fn make_fuzz_keys(
    rng: &mut Lcg,
    n: usize,
    realistic_urp: bool,
    shuffled_seq: bool,
    with_edge_floats: bool,
    allow_dup_seq: bool,
) -> Vec<NativeSortKey> {
    const EDGE_FLOATS: [f32; 16] = [
        f32::NEG_INFINITY,
        -f32::MAX,
        -1000.5,
        -1.0,
        -f32::MIN_POSITIVE,
        -f32::from_bits(1),
        -0.0,
        0.0,
        f32::from_bits(1),
        f32::MIN_POSITIVE,
        1.0,
        1000.5,
        f32::MAX,
        f32::INFINITY,
        f32::NAN,
        f32::from_bits(0xFFC0_0007),
    ];
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let (layer, order, queue, prio, shader, variant, state_mat, mesh, submesh, dist) =
            if realistic_urp {
                let q = if (rng.next_u32() % 20) == 0 {
                    2450
                } else {
                    2000
                };
                let d = ((rng.next_u32() % 10000) as f32) * 0.01;
                let sh = (rng.next_u32() % 5) + 1;
                let var_idx = (rng.next_u32() % 15) as u64;
                let var = var_idx.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xA5A5_5A5A_1234_5678;
                let mat_id = (rng.next_u32() % 60) + 1;
                let lm_bits = ((rng.next_u32() % 4) as u64) << 34;
                let sm = lm_bits | ((mat_id ^ 0x8000_0000) as u64);
                let m = ((rng.next_u32() % 300) + 1) as u64;
                let sub = rng.next_u32() % 3;
                (0i32, 0i32, q, 0i32, sh ^ 0x8000_0000, var, sm, m, sub, d)
            } else {
                let layer = match rng.next_u32() % 6 {
                    0 => i32::MIN,
                    1 => -5,
                    2 | 3 => 0,
                    4 => 3,
                    _ => i32::MAX,
                };
                let order = match rng.next_u32() % 5 {
                    0 => i32::MIN,
                    1 => -10,
                    2 => 0,
                    3 => 10,
                    _ => i32::MAX,
                };
                let queue = match rng.next_u32() % 6 {
                    0 => 1000,
                    1 => 2000,
                    2 => 2450,
                    3 => 2500,
                    4 => 3000,
                    _ => 4000,
                };
                let prio = (rng.next_u32() % 7) as i32 - 3;
                let sh = rng.next_u32();
                let var = if (rng.next_u32() % 3) == 0 {
                    (rng.next_u32() % 8) as u64
                } else {
                    rng.next_u64()
                };
                let sm = rng.next_u64();
                let m = if (rng.next_u32() % 2) == 0 {
                    (rng.next_u32() % 16) as u64
                } else {
                    rng.next_u64()
                };
                let sub = rng.next_u32();
                let d = if with_edge_floats && (rng.next_u32() % 4) == 0 {
                    EDGE_FLOATS[(rng.next_u32() as usize) % EDGE_FLOATS.len()]
                } else {
                    ((rng.next_u32() as i32) % 2000) as f32 * 0.125
                };
                (layer, order, queue, prio, sh, var, sm, m, sub, d)
            };
        let seq = if allow_dup_seq {
            (rng.next_u32() % 8) as i64 - 4
        } else if shuffled_seq {
            match rng.next_u32() % 16 {
                0 => i64::MIN + (i as i64),
                1 => i64::MAX - (i as i64),
                _ => (rng.next_u64() as i64) & !0xFFFF | (i as i64 & 0xFFFF),
            }
        } else {
            i as i64
        };
        let high_key = ((i32_to_u32_asc(layer) as u64) << 32) | (i32_to_u32_asc(order) as u64);
        let qk = i32_to_u32_asc(queue);
        let dk = (quantize_opaque_distance(dist) as u32) ^ 0x8000_0000;
        out.push(NativeSortKey {
            high_key,
            queue_dist: ((qk as u64) << 32) | (dk as u64),
            variant_key: variant,
            state_mat,
            mesh,
            sequence: seq,
            shader_id: shader,
            submesh_or_index_start: submesh,
            index: i as i32,
            renderer_priority: prio,
            distance: dist,
            group_level_start: 0,
            queue,
            sorting_layer: layer,
            sorting_order: order,
            group_level_count: 0,
            sort_flags: 0,
            material_instance_id: (rng.next_u32() as i32) % 9 - 4,
            _pad0: 0,
        });
    }
    out
}

#[test]
fn f32_sortable_key_matches_cmp_f32_csharp_exhaustively() {
    let vals = [
        f32::NAN,
        -f32::NAN,
        f32::from_bits(0x7FC0_0001),
        f32::from_bits(0x7F80_0001),
        f32::from_bits(0xFFC0_0005),
        f32::from_bits(0xFF80_0001),
        f32::from_bits(0xFFFF_FFFF),
        f32::NEG_INFINITY,
        -f32::MAX,
        -1e10,
        -1.0,
        -f32::MIN_POSITIVE,
        -f32::from_bits(0x007F_FFFF),
        -f32::from_bits(1),
        -0.0,
        0.0,
        f32::from_bits(1),
        f32::from_bits(0x007F_FFFF),
        f32::MIN_POSITIVE,
        1.0,
        1e10,
        f32::MAX,
        f32::INFINITY,
    ];
    for &a in &vals {
        for &b in &vals {
            assert_eq!(
                f32_to_u32_asc(a).cmp(&f32_to_u32_asc(b)),
                cmp_f32_csharp(a, b),
                "asc mismatch for a={a:?} ({:#010x}) b={b:?} ({:#010x})",
                a.to_bits(),
                b.to_bits()
            );
            assert_eq!(
                f32_to_u32_desc(a).cmp(&f32_to_u32_desc(b)),
                cmp_f32_csharp(b, a),
                "desc mismatch for a={a:?} ({:#010x}) b={b:?} ({:#010x})",
                a.to_bits(),
                b.to_bits()
            );
        }
    }
}

#[test]
fn radix_sort_matches_introsort_across_all_criteria_and_edge_cases() {
    let common_opaque = SORT_CRITERIA_SORTING_LAYER
        | SORT_CRITERIA_RENDER_QUEUE
        | SORT_CRITERIA_QUANTIZED_FRONT_TO_BACK
        | SORT_CRITERIA_OPTIMIZE_STATE_CHANGES;
    let common_transparent = SORT_CRITERIA_SORTING_LAYER
        | SORT_CRITERIA_RENDER_QUEUE
        | SORT_CRITERIA_BACK_TO_FRONT
        | SORT_CRITERIA_OPTIMIZE_STATE_CHANGES;
    let criteria_list = [
        SORT_CRITERIA_NONE,
        common_opaque,
        common_transparent,
        SORT_CRITERIA_BACK_TO_FRONT,
        SORT_CRITERIA_SORTING_LAYER,
        SORT_CRITERIA_RENDER_QUEUE,
        SORT_CRITERIA_QUANTIZED_FRONT_TO_BACK,
        SORT_CRITERIA_OPTIMIZE_STATE_CHANGES,
        SORT_CRITERIA_RENDER_QUEUE | SORT_CRITERIA_OPTIMIZE_STATE_CHANGES,
        SORT_CRITERIA_RENDER_QUEUE | SORT_CRITERIA_QUANTIZED_FRONT_TO_BACK,
        SORT_CRITERIA_RENDER_QUEUE | SORT_CRITERIA_BACK_TO_FRONT,
        SORT_CRITERIA_RENDERER_PRIORITY,
        SORT_CRITERIA_SORTING_LAYER
            | SORT_CRITERIA_RENDER_QUEUE
            | SORT_CRITERIA_RENDERER_PRIORITY
            | SORT_CRITERIA_OPTIMIZE_STATE_CHANGES
            | SORT_CRITERIA_QUANTIZED_FRONT_TO_BACK,
        SORT_CRITERIA_SORTING_LAYER
            | SORT_CRITERIA_RENDER_QUEUE
            | SORT_CRITERIA_RENDERER_PRIORITY
            | SORT_CRITERIA_BACK_TO_FRONT,
        SORT_CRITERIA_SORTING_LAYER
            | SORT_CRITERIA_RENDER_QUEUE
            | SORT_CRITERIA_RENDERER_PRIORITY
            | SORT_CRITERIA_QUANTIZED_FRONT_TO_BACK,
        SORT_CRITERIA_SORTING_LAYER | SORT_CRITERIA_RENDER_QUEUE | SORT_CRITERIA_RENDERER_PRIORITY,
        SORT_MODE_BUILTIN_CAMERA,
    ];

    let mut rng = Lcg(0xDEAD_BEEF_CAFE_BABE);
    let mut scratch = SortScratch::default();

    // 1. Unique-sequence exact identity check across sizes and distributions.
    for &n in &[0usize, 1, 2, 15, 16, 17, 32, 33, 64, 257, 700] {
        for &(realistic, shuffled_seq, edge_floats) in &[
            (true, false, false),
            (false, false, true),
            (false, true, true),
        ] {
            let base = make_fuzz_keys(&mut rng, n, realistic, shuffled_seq, edge_floats, false);
            for &crit in &criteria_list {
                let mut expected = base.clone();
                sort_keys_introsort(&mut expected, &[], crit);

                let mut actual_slice = base.clone();
                sort_keys_in_place(&mut actual_slice, &[], crit);

                let mut actual_vec = base.clone();
                sort_keys_vec_with_scratch(&mut actual_vec, &[], crit, &mut scratch);

                let exp_ids: Vec<i32> = expected.iter().map(|k| k.index).collect();
                let act_slice_ids: Vec<i32> = actual_slice.iter().map(|k| k.index).collect();
                let act_vec_ids: Vec<i32> = actual_vec.iter().map(|k| k.index).collect();
                assert_eq!(
                    act_slice_ids, exp_ids,
                    "sort_keys_in_place mismatch (n={n}, crit={crit:#x}, realistic={realistic}, shuffled={shuffled_seq})"
                );
                assert_eq!(
                    act_vec_ids, exp_ids,
                    "sort_keys_vec_with_scratch mismatch (n={n}, crit={crit:#x}, realistic={realistic}, shuffled={shuffled_seq})"
                );
            }
        }
    }

    // 2. Duplicate-sequence exact tie-break identity check (matches .NET `Array.Sort` IntroSort
    // even when many items tie on every key including `sequence`).
    let dup_base = make_fuzz_keys(&mut rng, 400, false, false, true, true);
    for &crit in &criteria_list {
        if crit == SORT_CRITERIA_NONE {
            continue;
        }
        let mut expected = dup_base.clone();
        sort_keys_introsort(&mut expected, &[], crit);
        let mut actual = dup_base.clone();
        sort_keys_in_place(&mut actual, &[], crit);
        assert_eq!(
            actual.iter().map(|k| k.index).collect::<Vec<_>>(),
            expected.iter().map(|k| k.index).collect::<Vec<_>>(),
            "duplicate-sequence tie-break mismatch for crit={crit:#x}"
        );
    }

    // 3. Built-in camera mixed opaque + grouped transparent parity check.
    let group_levels = [
        NativeSortLevel {
            id: 10,
            sorting_layer: 0,
            sorting_order: 2,
            distance: 15.0,
        },
        NativeSortLevel {
            id: 20,
            sorting_layer: 1,
            sorting_order: -1,
            distance: 5.0,
        },
    ];
    let mut grouped = make_fuzz_keys(&mut rng, 200, false, true, true, false);
    for (i, k) in grouped.iter_mut().enumerate() {
        if k.queue > 2500 && i % 3 == 0 {
            k.group_level_start = (i % 2) as u32;
            k.group_level_count = 1;
        }
    }
    for &crit in &[common_transparent, SORT_MODE_BUILTIN_CAMERA] {
        let mut exp = grouped.clone();
        sort_keys_introsort(&mut exp, &group_levels, crit);
        let mut act = grouped.clone();
        sort_keys_in_place(&mut act, &group_levels, crit);
        let exp_ids: Vec<i32> = exp.iter().map(|k| k.index).collect();
        let act_ids: Vec<i32> = act.iter().map(|k| k.index).collect();
        assert_eq!(act_ids, exp_ids, "grouped mismatch for crit={crit:#x}");
    }

    // 4. Single-field 64-bit full-span (`b_var == 64`), VariantRankTable exact boundary (256 vs
    // 257 distinct hashes including 0), full-span u32 (`b_sub == 32`), and `sort_by_sequence_vec`.
    let mut full64_var = vec![NativeSortKey::default(); 80];
    for (i, k) in full64_var.iter_mut().enumerate() {
        k.index = i as i32;
        k.sequence = i as i64;
        k.variant_key = match i {
            0 => u64::MAX,
            1 => 0,
            _ => rng.next_u64(),
        };
    }
    let mut full64_exp = full64_var.clone();
    sort_keys_introsort(&mut full64_exp, &[], common_opaque);
    sort_keys_vec_with_scratch(&mut full64_var, &[], common_opaque, &mut scratch);
    assert_eq!(
        full64_var.iter().map(|k| k.index).collect::<Vec<_>>(),
        full64_exp.iter().map(|k| k.index).collect::<Vec<_>>()
    );

    for &distinct_vars in &[256usize, 257usize] {
        let mut vkeys = vec![NativeSortKey::default(); 600];
        for (i, k) in vkeys.iter_mut().enumerate() {
            let slot = (i * 73) % distinct_vars;
            k.index = i as i32;
            k.sequence = i as i64;
            k.queue_dist = ((2000u32 ^ 0x8000_0000) as u64) << 32 | ((i % 8) as u64);
            k.variant_key = if slot == 0 {
                0
            } else if slot == 1 {
                u64::MAX
            } else {
                (slot as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
            };
            k.mesh = (i % 100) as u64;
        }
        let mut vexp = vkeys.clone();
        sort_keys_introsort(&mut vexp, &[], common_opaque);
        sort_keys_vec_with_scratch(&mut vkeys, &[], common_opaque, &mut scratch);
        assert_eq!(
            vkeys.iter().map(|k| k.index).collect::<Vec<_>>(),
            vexp.iter().map(|k| k.index).collect::<Vec<_>>(),
            "VariantRankTable boundary failed for distinct_vars={distinct_vars}"
        );
    }

    let mut full32_sub = vec![NativeSortKey::default(); 64];
    for (i, k) in full32_sub.iter_mut().enumerate() {
        k.index = i as i32;
        k.sequence = i as i64;
        k.submesh_or_index_start = match i {
            0 => u32::MAX,
            1 => 0,
            _ => rng.next_u32(),
        };
    }
    let mut full32_exp = full32_sub.clone();
    sort_keys_introsort(&mut full32_exp, &[], common_opaque);
    sort_keys_vec_with_scratch(&mut full32_sub, &[], common_opaque, &mut scratch);
    assert_eq!(
        full32_sub.iter().map(|k| k.index).collect::<Vec<_>>(),
        full32_exp.iter().map(|k| k.index).collect::<Vec<_>>()
    );

    let mut seq_keys = make_fuzz_keys(&mut rng, 200, true, true, false, false);
    let mut seq_exp = seq_keys.clone();
    seq_exp.sort_unstable_by_key(|k| k.sequence);
    sort_by_sequence_vec(&mut seq_keys, &mut scratch);
    assert_eq!(
        seq_keys.iter().map(|k| k.index).collect::<Vec<_>>(),
        seq_exp.iter().map(|k| k.index).collect::<Vec<_>>()
    );
    // Second call hits the already-sorted O(N) fast path.
    let before_ids: Vec<i32> = seq_keys.iter().map(|k| k.index).collect();
    sort_by_sequence_vec(&mut seq_keys, &mut scratch);
    assert_eq!(
        seq_keys.iter().map(|k| k.index).collect::<Vec<_>>(),
        before_ids
    );

    // 5. Explicit bit-packing & control edge cases:
    // (a) `total_bits == 0` in `sort_opaque_state_to_out` (both `seq_sorted == true` and `false`).
    for &shuffled in &[false, true] {
        let mut zero_bits = vec![NativeSortKey::default(); 64];
        for (i, k) in zero_bits.iter_mut().enumerate() {
            k.index = i as i32;
            k.sequence = if shuffled { (64 - i) as i64 } else { i as i64 };
            k.queue_dist = ((2000u32 ^ 0x8000_0000) as u64) << 32;
        }
        let mut zero_exp = zero_bits.clone();
        sort_keys_introsort(&mut zero_exp, &[], common_opaque);
        sort_keys_vec_with_scratch(&mut zero_bits, &[], common_opaque, &mut scratch);
        assert_eq!(
            zero_bits.iter().map(|k| k.index).collect::<Vec<_>>(),
            zero_exp.iter().map(|k| k.index).collect::<Vec<_>>(),
            "total_bits==0 failed (shuffled={shuffled})"
        );
    }

    // (b) Exact bit-packing boundaries: `total_bits == 31`, `b_mesh == 64` (`total_bits == 64`),
    // and `total_bits == 128` (`b_var == 64 && b_mesh == 64`, > 256 distinct variants so raw 64-bit).
    let mut bits31 = vec![NativeSortKey::default(); 64];
    for (i, k) in bits31.iter_mut().enumerate() {
        k.index = i as i32;
        k.sequence = (64 - i) as i64;
        k.submesh_or_index_start = match i {
            0 => (1u32 << 31) - 1,
            1 => 0,
            _ => rng.next_u32() & ((1u32 << 31) - 1),
        };
    }
    let mut bits31_exp = bits31.clone();
    sort_keys_introsort(&mut bits31_exp, &[], common_opaque);
    sort_keys_vec_with_scratch(&mut bits31, &[], common_opaque, &mut scratch);
    assert_eq!(
        bits31.iter().map(|k| k.index).collect::<Vec<_>>(),
        bits31_exp.iter().map(|k| k.index).collect::<Vec<_>>()
    );

    let mut full64_mesh = vec![NativeSortKey::default(); 64];
    for (i, k) in full64_mesh.iter_mut().enumerate() {
        k.index = i as i32;
        k.sequence = (64 - i) as i64;
        k.mesh = match i {
            0 => u64::MAX,
            1 => 0,
            _ => rng.next_u64(),
        };
    }
    let mut full64_mesh_exp = full64_mesh.clone();
    sort_keys_introsort(&mut full64_mesh_exp, &[], common_opaque);
    sort_keys_vec_with_scratch(&mut full64_mesh, &[], common_opaque, &mut scratch);
    assert_eq!(
        full64_mesh.iter().map(|k| k.index).collect::<Vec<_>>(),
        full64_mesh_exp.iter().map(|k| k.index).collect::<Vec<_>>()
    );

    let mut bits128 = vec![NativeSortKey::default(); 300];
    for (i, k) in bits128.iter_mut().enumerate() {
        k.index = i as i32;
        k.sequence = (300 - i) as i64;
        k.variant_key = match i {
            0 => u64::MAX,
            1 => 0,
            _ => (i as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15),
        };
        k.mesh = match i {
            0 => 0,
            1 => u64::MAX,
            _ => rng.next_u64(),
        };
    }
    let mut bits128_exp = bits128.clone();
    sort_keys_introsort(&mut bits128_exp, &[], common_opaque);
    sort_keys_vec_with_scratch(&mut bits128, &[], common_opaque, &mut scratch);
    assert_eq!(
        bits128.iter().map(|k| k.index).collect::<Vec<_>>(),
        bits128_exp.iter().map(|k| k.index).collect::<Vec<_>>()
    );

    // (c) `SORT_CRITERIA_CANVAS_ORDER` (sequence-only fallback in `sort_general_non_state_to_out`).
    for &shuffled in &[false, true] {
        let mut canvas_keys = make_fuzz_keys(&mut rng, 128, false, shuffled, false, false);
        let mut canvas_exp = canvas_keys.clone();
        sort_keys_introsort(&mut canvas_exp, &[], SORT_CRITERIA_CANVAS_ORDER);
        sort_keys_vec_with_scratch(
            &mut canvas_keys,
            &[],
            SORT_CRITERIA_CANVAS_ORDER,
            &mut scratch,
        );
        assert_eq!(
            canvas_keys.iter().map(|k| k.index).collect::<Vec<_>>(),
            canvas_exp.iter().map(|k| k.index).collect::<Vec<_>>(),
            "SORT_CRITERIA_CANVAS_ORDER failed (shuffled={shuffled})"
        );
    }

    // (d) Skewed `SORT_MODE_BUILTIN_CAMERA` partitions (large opaque + small transparent, and
    // small opaque + large transparent, with shuffled sequence).
    for &(opaque_cnt, trans_cnt) in &[(200usize, 5usize), (5usize, 200usize)] {
        let mut skewed = make_fuzz_keys(&mut rng, opaque_cnt + trans_cnt, false, true, true, false);
        for (i, k) in skewed.iter_mut().enumerate() {
            k.queue = if i < opaque_cnt { 2000 } else { 3000 };
        }
        let mut skewed_exp = skewed.clone();
        sort_keys_introsort(&mut skewed_exp, &[], SORT_MODE_BUILTIN_CAMERA);
        sort_keys_vec_with_scratch(&mut skewed, &[], SORT_MODE_BUILTIN_CAMERA, &mut scratch);
        assert_eq!(
            skewed.iter().map(|k| k.index).collect::<Vec<_>>(),
            skewed_exp.iter().map(|k| k.index).collect::<Vec<_>>(),
            "skewed builtin camera failed ({opaque_cnt}/{trans_cnt})"
        );
    }

    // (e) `emit_sorted_segments` followed by `SORT_FLAG_SKIP_SORT` re-encode confirms
    // `dt.sort_keys` preserves exact sorted elements and length across `std::mem::swap`.
    let mut rw = RenderWorld::default();
    rw.draw_table_mut(6).reset(1);
    let mut seq = 1i64;
    for slot in 0..48u32 {
        let mut e = make_entry(
            (slot % 7) as u64 + 1,
            0,
            (slot % 5) as u64 + 10,
            (slot % 5) + 1,
            (slot % 3) as u64 + 1,
            0,
            0,
            ENTRY_FLAG_HAS_MODEL,
            1,
        );
        e.renderer_slot = slot;
        e.queue = if slot % 2 == 0 { 2450 } else { 2000 };
        e.queue_key = i32_to_u32_asc(e.queue);
        rw.draw_table_mut(6).set_slot(
            slot,
            1,
            DRAW_SLOT_NATIVE,
            ptr::null_mut(),
            0,
            0,
            &[e],
            None,
            true,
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
    let emit_p = NativeShadowEmitParams {
        stamp: 1,
        range_low: 0,
        range_high: 5000,
        sorting_criteria: common_opaque,
        use_queue: 1,
        optimize_state: 1,
        can_direct_emit: 1,
        default_rendering_layer_mask: 1,
        rendering_layer_str_id: 1,
        sequence_start: seq,
        ..Default::default()
    };
    let res1 = sort_and_emit_mixed(&mut rw, 6, &emit_p, &[], &[]);
    let bytes1 = rw.draw_table_mut(6).stream_bytes.clone();
    let sorted_indices_1: Vec<i32> = rw
        .draw_table_mut(6)
        .sort_keys
        .iter()
        .map(|k| k.index)
        .collect();
    assert_eq!(sorted_indices_1.len(), 48);

    let replay_p = NativeShadowEmitParams {
        sorting_criteria: common_opaque | SORT_FLAG_SKIP_SORT,
        ..emit_p
    };
    let res2 = sort_and_emit_mixed(&mut rw, 6, &replay_p, &[], &[]);
    let bytes2 = rw.draw_table_mut(6).stream_bytes.clone();
    let sorted_indices_2: Vec<i32> = rw
        .draw_table_mut(6)
        .sort_keys
        .iter()
        .map(|k| k.index)
        .collect();
    assert_eq!(res1.stream_bytes_len, res2.stream_bytes_len);
    assert_eq!(bytes1, bytes2);
    assert_eq!(sorted_indices_1, sorted_indices_2);
}

#[test]
fn radix_sort_has_zero_steady_state_allocations() {
    let mut rng = Lcg(0x1234_5678_9ABC_DEF0);
    let mut scratch = SortScratch::default();
    let common_opaque = SORT_CRITERIA_SORTING_LAYER
        | SORT_CRITERIA_RENDER_QUEUE
        | SORT_CRITERIA_QUANTIZED_FRONT_TO_BACK
        | SORT_CRITERIA_OPTIMIZE_STATE_CHANGES;
    let common_transparent = SORT_CRITERIA_SORTING_LAYER
        | SORT_CRITERIA_RENDER_QUEUE
        | SORT_CRITERIA_BACK_TO_FRONT
        | SORT_CRITERIA_OPTIMIZE_STATE_CHANGES;
    let modes = [
        common_opaque,
        common_transparent,
        SORT_CRITERIA_BACK_TO_FRONT,
        SORT_CRITERIA_SORTING_LAYER
            | SORT_CRITERIA_RENDER_QUEUE
            | SORT_CRITERIA_RENDERER_PRIORITY
            | SORT_CRITERIA_BACK_TO_FRONT,
        SORT_MODE_BUILTIN_CAMERA,
    ];
    let base_keys = make_fuzz_keys(&mut rng, 512, false, true, true, false);
    // Warm all scratch buffers.
    let mut buf = base_keys.clone();
    for &mode in &modes {
        buf.clear();
        buf.extend_from_slice(&base_keys);
        sort_keys_vec_with_scratch(&mut buf, &[], mode, &mut scratch);
    }
    buf.clear();
    buf.extend_from_slice(&base_keys);
    sort_by_sequence_vec(&mut buf, &mut scratch);

    let caps_before = (
        scratch.idx_a.capacity(),
        scratch.idx_b.capacity(),
        scratch.trans_idx.capacity(),
        scratch.word_scratch.capacity(),
        scratch.key32_a.capacity(),
        scratch.key32_b.capacity(),
        scratch.key64_a.capacity(),
        scratch.key64_b.capacity(),
        scratch.key128_a.capacity(),
        scratch.key128_b.capacity(),
        scratch.msd_stack.capacity(),
        scratch.keys_out.capacity(),
    );
    for _ in 0..8 {
        for &mode in &modes {
            buf.clear();
            buf.extend_from_slice(&base_keys);
            sort_keys_vec_with_scratch(&mut buf, &[], mode, &mut scratch);
        }
        buf.clear();
        buf.extend_from_slice(&base_keys);
        sort_by_sequence_vec(&mut buf, &mut scratch);
    }
    let caps_after = (
        scratch.idx_a.capacity(),
        scratch.idx_b.capacity(),
        scratch.trans_idx.capacity(),
        scratch.word_scratch.capacity(),
        scratch.key32_a.capacity(),
        scratch.key32_b.capacity(),
        scratch.key64_a.capacity(),
        scratch.key64_b.capacity(),
        scratch.key128_a.capacity(),
        scratch.key128_b.capacity(),
        scratch.msd_stack.capacity(),
        scratch.keys_out.capacity(),
    );
    assert_eq!(
        caps_before, caps_after,
        "SortScratch must not reallocate in steady state"
    );
}

#[test]
#[ignore]
fn bench_draw_table_sort_before_vs_after() {
    use std::time::Instant;
    let common_opaque = SORT_CRITERIA_SORTING_LAYER
        | SORT_CRITERIA_RENDER_QUEUE
        | SORT_CRITERIA_QUANTIZED_FRONT_TO_BACK
        | SORT_CRITERIA_OPTIMIZE_STATE_CHANGES;
    let common_transparent = SORT_CRITERIA_SORTING_LAYER
        | SORT_CRITERIA_RENDER_QUEUE
        | SORT_CRITERIA_BACK_TO_FRONT
        | SORT_CRITERIA_OPTIMIZE_STATE_CHANGES;
    let cases: &[(&str, u32, bool, bool)] = &[
        ("CommonOpaque (URP realistic)", common_opaque, true, false),
        ("CommonOpaque (high entropy)", common_opaque, false, false),
        (
            "CommonTransparent (ungrouped)",
            common_transparent,
            true,
            false,
        ),
        (
            "CommonTransparent (multi-layer)",
            common_transparent,
            false,
            false,
        ),
        ("BackToFront", SORT_CRITERIA_BACK_TO_FRONT, true, false),
        (
            "QuantizedFrontToBack",
            SORT_CRITERIA_QUANTIZED_FRONT_TO_BACK,
            true,
            false,
        ),
        (
            "BuiltinCamera (opaque+trans)",
            SORT_MODE_BUILTIN_CAMERA,
            true,
            false,
        ),
        ("CommonOpaque (shuffled seq)", common_opaque, true, true),
    ];
    let mut scratch = SortScratch::default();
    for &n in &[1_000usize, 10_000, 20_000] {
        let iters = if n <= 1_000 {
            200
        } else if n <= 10_000 {
            40
        } else {
            20
        };
        println!("=== N = {n} (iters = {iters}) ===");
        for &(name, crit, realistic, shuffled) in cases {
            let mut rng = Lcg(0x517C_C1B7_2722_0A95 ^ (n as u64));
            let template = make_fuzz_keys(&mut rng, n, realistic, shuffled, false, false);
            let mut work = template.clone();

            // Warm both paths.
            sort_keys_introsort(&mut work, &[], crit);
            work.clear();
            work.extend_from_slice(&template);
            sort_keys_vec_with_scratch(&mut work, &[], crit, &mut scratch);

            let mut total_before = std::time::Duration::ZERO;
            for _ in 0..iters {
                work.clear();
                work.extend_from_slice(&template);
                let t0 = Instant::now();
                sort_keys_introsort(&mut work, &[], crit);
                total_before += t0.elapsed();
            }

            let mut total_after = std::time::Duration::ZERO;
            for _ in 0..iters {
                work.clear();
                work.extend_from_slice(&template);
                let t0 = Instant::now();
                sort_keys_vec_with_scratch(&mut work, &[], crit, &mut scratch);
                total_after += t0.elapsed();
            }

            let before_us = total_before.as_secs_f64() * 1e6 / (iters as f64);
            let after_us = total_after.as_secs_f64() * 1e6 / (iters as f64);
            let speedup = before_us / after_us.max(1e-9);
            println!(
                "  {name:<34} before={before_us:8.1} us ({:5.1} ns/item)  after={after_us:8.1} us ({:5.1} ns/item)  speedup={speedup:5.2}x",
                before_us * 1000.0 / (n as f64),
                after_us * 1000.0 / (n as f64),
            );
        }
    }
}
