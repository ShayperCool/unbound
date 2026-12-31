use super::encode::quantize_opaque_distance;
use super::sort_compare::{
    compare_builtin_camera, compare_builtin_camera_opaque, compare_for_list, compare_transparent,
    introsort_by,
};
use super::sort_msd::{
    SortOutcome, VariantRankTable, bits_for_u32_span, bits_for_u64_span, gather_keys_by_indices,
    msd_field_value, presort_indices_by_sequence, presort_subset_by_sequence, run_msd_indices,
};
use super::sort_radix::{
    MsdField, RADIX_SMALL_THRESHOLD, SortScratch, append_key32_to_out, append_key64_to_out,
    append_key128_to_out, build_and_radix_sort_key32, build_and_radix_sort_key32_direct,
    build_and_radix_sort_key64, build_and_radix_sort_key64_bits,
    build_and_radix_sort_key64_direct_bits, build_and_radix_sort_key128,
    build_and_radix_sort_key128_direct, f32_to_u32_asc, f32_to_u32_desc, i32_to_u32_asc,
};
use super::types::{
    NativeSortKey, SORT_CRITERIA_BACK_TO_FRONT, SORT_CRITERIA_NONE,
    SORT_CRITERIA_OPTIMIZE_STATE_CHANGES, SORT_CRITERIA_QUANTIZED_FRONT_TO_BACK,
    SORT_CRITERIA_RENDER_QUEUE, SORT_CRITERIA_RENDERER_PRIORITY, SORT_CRITERIA_SORTING_LAYER,
    SORT_KEY_FLAG_GRAB_PASS, SORT_MODE_BUILTIN_CAMERA, SORT_MODE_BUILTIN_NO_DISTANCE_SORT,
};
use crate::render_world::NativeSortLevel;
use std::cell::RefCell;

thread_local! {
    static TLS_SORT_SCRATCH: RefCell<SortScratch> = RefCell::new(SortScratch::default());
}

/// Sorts `keys` by `cmp_opaque_state` into `scratch.keys_out`.
///
/// Computes exact per-subfield value ranges (and order-preserving ranks for up to 256 distinct
/// 64-bit `variant_key` hashes) in a single sequential scan, then bit-packs active subfields into:
/// - `Key32Idx` (`<= 31` bits): 8-byte fused 11-11-10 LSD radix sort,
/// - `Key64Idx` (`<= 64` bits, the common URP opaque case): 16-byte fused LSD radix sort,
/// - `Key128Idx` (`<= 128` bits): 24-byte fused 8-bit LSD radix sort,
///
/// falling back to index-based iterative MSD when total active width exceeds 128 bits.
///
/// Returns `true` if `scratch.keys_out` contains the sorted result, `false` if `keys` was already sorted.
fn sort_opaque_state_to_out(keys: &[NativeSortKey], scratch: &mut SortScratch) -> SortOutcome {
    const OPAQUE_FIELDS: [MsdField; 7] = [
        MsdField::HighKey,
        MsdField::QueueDist,
        MsdField::ShaderId,
        MsdField::VariantKey,
        MsdField::StateMat,
        MsdField::Mesh,
        MsdField::SubmeshOrStart,
    ];
    let n = keys.len();
    let f = &keys[0];
    let mut min_hhi = (f.high_key >> 32) as u32;
    let mut max_hhi = min_hhi;
    let mut min_hlo = f.high_key as u32;
    let mut max_hlo = min_hlo;
    let mut min_qk = (f.queue_dist >> 32) as u32;
    let mut max_qk = min_qk;
    let mut min_dk = f.queue_dist as u32;
    let mut max_dk = min_dk;
    let mut min_sh = f.shader_id;
    let mut max_sh = min_sh;
    let mut min_var = f.variant_key;
    let mut max_var = min_var;
    let mut min_st = (f.state_mat >> 32) as u32;
    let mut max_st = min_st;
    let mut min_mat = f.state_mat as u32;
    let mut max_mat = min_mat;
    let mut min_mesh = f.mesh;
    let mut max_mesh = min_mesh;
    let mut min_sub = f.submesh_or_index_start;
    let mut max_sub = min_sub;

    let mut var_table = VariantRankTable::new(f.variant_key);
    let mut last_var = f.variant_key;

    let mut seq_strict = true;
    let mut prev_seq = f.sequence;
    for k in &keys[1..] {
        let hhi = (k.high_key >> 32) as u32;
        let hlo = k.high_key as u32;
        let qk = (k.queue_dist >> 32) as u32;
        let dk = k.queue_dist as u32;
        let st = (k.state_mat >> 32) as u32;
        let mat = k.state_mat as u32;

        min_hhi = min_hhi.min(hhi);
        max_hhi = max_hhi.max(hhi);
        min_hlo = min_hlo.min(hlo);
        max_hlo = max_hlo.max(hlo);
        min_qk = min_qk.min(qk);
        max_qk = max_qk.max(qk);
        min_dk = min_dk.min(dk);
        max_dk = max_dk.max(dk);
        min_sh = min_sh.min(k.shader_id);
        max_sh = max_sh.max(k.shader_id);
        min_var = min_var.min(k.variant_key);
        max_var = max_var.max(k.variant_key);
        if k.variant_key != last_var {
            last_var = k.variant_key;
            var_table.insert(last_var);
        }
        min_st = min_st.min(st);
        max_st = max_st.max(st);
        min_mat = min_mat.min(mat);
        max_mat = max_mat.max(mat);
        min_mesh = min_mesh.min(k.mesh);
        max_mesh = max_mesh.max(k.mesh);
        min_sub = min_sub.min(k.submesh_or_index_start);
        max_sub = max_sub.max(k.submesh_or_index_start);

        if k.sequence <= prev_seq {
            seq_strict = false;
        }
        prev_seq = k.sequence;
    }

    let b_hhi = bits_for_u32_span(max_hhi - min_hhi);
    let b_hlo = bits_for_u32_span(max_hlo - min_hlo);
    let b_qk = bits_for_u32_span(max_qk - min_qk);
    let b_dk = bits_for_u32_span(max_dk - min_dk);
    let b_sh = bits_for_u32_span(max_sh - min_sh);
    let b_st = bits_for_u32_span(max_st - min_st);
    let b_mat = bits_for_u32_span(max_mat - min_mat);
    let b_mesh = bits_for_u64_span(max_mesh - min_mesh);
    let b_sub = bits_for_u32_span(max_sub - min_sub);

    let raw_b_var = bits_for_u64_span(max_var - min_var);
    let use_var_rank = !var_table.overflowed && var_table.len > 1 && raw_b_var > 8;
    let b_var = if use_var_rank {
        var_table.finalize_ranks();
        bits_for_u32_span((var_table.len - 1) as u32)
    } else {
        raw_b_var
    };

    let total_bits = b_hhi + b_hlo + b_qk + b_dk + b_sh + b_var + b_st + b_mat + b_mesh + b_sub;
    if total_bits == 0 {
        if seq_strict {
            return SortOutcome::AlreadySorted;
        }
        if presort_indices_by_sequence(keys, scratch) {
            return SortOutcome::FallbackIntrosort;
        }
        gather_keys_by_indices(keys, &scratch.idx_a[..n], &mut scratch.keys_out);
        return SortOutcome::WrittenToOut;
    }

    if !seq_strict && presort_indices_by_sequence(keys, scratch) {
        return SortOutcome::FallbackIntrosort;
    }

    // Precompute independent right-to-left bit offsets for all subfields.
    // Whenever a subfield has `b_x > 0`, `raw_s_x + b_x <= total_bits`, so clamping to `31` (or
    // `63`) never alters any active field's shift and guarantees shift-safe `0 << shift == 0`
    // for zero-width fields while eliminating serial shift dependencies and `checked_shl`.
    let raw_s_mesh = b_sub;
    let raw_s_mat = raw_s_mesh + b_mesh;
    let raw_s_st = raw_s_mat + b_mat;
    let raw_s_var = raw_s_st + b_st;
    let raw_s_sh = raw_s_var + b_var;
    let raw_s_dk = raw_s_sh + b_sh;
    let raw_s_qk = raw_s_dk + b_dk;
    let raw_s_hlo = raw_s_qk + b_qk;
    let raw_s_hhi = raw_s_hlo + b_hlo;

    // Fast Path A: active subfields fit in <= 32 bits -> 8-byte `Key32Idx` fused 11-11-10 LSD!
    if total_bits <= 32 {
        let s_mesh = raw_s_mesh.min(31);
        let s_mat = raw_s_mat.min(31);
        let s_st = raw_s_st.min(31);
        let s_var = raw_s_var.min(31);
        let s_sh = raw_s_sh.min(31);
        let s_dk = raw_s_dk.min(31);
        let s_qk = raw_s_qk.min(31);
        let s_hlo = raw_s_hlo.min(31);
        let s_hhi = raw_s_hhi.min(31);
        let mut cache_v = f.variant_key;
        let mut cache_r = if use_var_rank {
            var_table.lookup(cache_v) as u32
        } else {
            0
        };
        let mut pack32 = |k: &NativeSortKey| -> u32 {
            let var_part = if b_var == 0 {
                0u32
            } else if use_var_rank {
                if k.variant_key != cache_v {
                    cache_v = k.variant_key;
                    cache_r = var_table.lookup(cache_v) as u32;
                }
                cache_r
            } else {
                (k.variant_key - min_var) as u32
            };
            let t0 = (((k.high_key >> 32) as u32 - min_hhi) << s_hhi)
                | ((k.high_key as u32 - min_hlo) << s_hlo);
            let t1 = ((((k.queue_dist >> 32) as u32) - min_qk) << s_qk)
                | ((k.queue_dist as u32 - min_dk) << s_dk);
            let t2 = ((k.shader_id - min_sh) << s_sh) | (var_part << s_var);
            let t3 = ((((k.state_mat >> 32) as u32) - min_st) << s_st)
                | ((k.state_mat as u32 - min_mat) << s_mat);
            let t4 =
                (((k.mesh - min_mesh) as u32) << s_mesh) | (k.submesh_or_index_start - min_sub);
            (t0 | t1) | (t2 | t3) | t4
        };
        scratch.keys_out.clear();
        if !seq_strict {
            let indices = std::mem::take(&mut scratch.idx_a);
            let in_b =
                build_and_radix_sort_key32(&indices, scratch, |idx| pack32(&keys[idx as usize]));
            append_key32_to_out(keys, scratch, n, in_b);
            scratch.idx_a = indices;
        } else {
            let in_b = build_and_radix_sort_key32_direct(n, scratch, |i| pack32(&keys[i]));
            append_key32_to_out(keys, scratch, n, in_b);
        }
        return SortOutcome::WrittenToOut;
    }

    // Fast Path B: active subfields fit in <= 64 bits -> 16-byte `Key64Idx` fused LSD radix sort!
    if total_bits <= 64 {
        let s_mesh = raw_s_mesh.min(63);
        let s_mat = raw_s_mat.min(63);
        let s_st = raw_s_st.min(63);
        let s_var = raw_s_var.min(63);
        let s_sh = raw_s_sh.min(63);
        let s_dk = raw_s_dk.min(63);
        let s_qk = raw_s_qk.min(63);
        let s_hlo = raw_s_hlo.min(63);
        let s_hhi = raw_s_hhi.min(63);
        let mut cache_v = f.variant_key;
        let mut cache_r = if use_var_rank {
            var_table.lookup(cache_v)
        } else {
            0
        };
        let mut pack64 = |k: &NativeSortKey| -> u64 {
            let var_part = if b_var == 0 {
                0u64
            } else if use_var_rank {
                if k.variant_key != cache_v {
                    cache_v = k.variant_key;
                    cache_r = var_table.lookup(cache_v);
                }
                cache_r
            } else {
                k.variant_key - min_var
            };
            let t0 = ((((k.high_key >> 32) as u32 - min_hhi) as u64) << s_hhi)
                | (((k.high_key as u32 - min_hlo) as u64) << s_hlo);
            let t1 = ((((k.queue_dist >> 32) as u32 - min_qk) as u64) << s_qk)
                | (((k.queue_dist as u32 - min_dk) as u64) << s_dk);
            let t2 = (((k.shader_id - min_sh) as u64) << s_sh) | (var_part << s_var);
            let t3 = ((((k.state_mat >> 32) as u32 - min_st) as u64) << s_st)
                | (((k.state_mat as u32 - min_mat) as u64) << s_mat);
            let t4 =
                ((k.mesh - min_mesh) << s_mesh) | ((k.submesh_or_index_start - min_sub) as u64);
            (t0 | t1) | (t2 | t3) | t4
        };
        scratch.keys_out.clear();
        if !seq_strict {
            let indices = std::mem::take(&mut scratch.idx_a);
            let in_b = build_and_radix_sort_key64_bits(&indices, scratch, total_bits, |idx| {
                pack64(&keys[idx as usize])
            });
            append_key64_to_out(keys, scratch, n, in_b);
            scratch.idx_a = indices;
        } else {
            let in_b = build_and_radix_sort_key64_direct_bits(n, scratch, total_bits, |i| {
                pack64(&keys[i])
            });
            append_key64_to_out(keys, scratch, n, in_b);
        }
        return SortOutcome::WrittenToOut;
    }

    // Fast Path C: active subfields fit in <= 128 bits -> 24-byte `Key128Idx` fused LSD radix sort!
    if total_bits <= 128 {
        let mut cache_v = f.variant_key;
        let mut cache_r = if use_var_rank {
            var_table.lookup(cache_v)
        } else {
            0
        };
        let mut pack128 = |k: &NativeSortKey| -> (u64, u64) {
            let var_part = if b_var == 0 {
                0u128
            } else if use_var_rank {
                if k.variant_key != cache_v {
                    cache_v = k.variant_key;
                    cache_r = var_table.lookup(cache_v);
                }
                cache_r as u128
            } else {
                (k.variant_key - min_var) as u128
            };
            let mut acc = ((k.high_key >> 32) as u32 - min_hhi) as u128;
            acc = (acc << b_hlo) | ((k.high_key as u32 - min_hlo) as u128);
            acc = (acc << b_qk) | (((k.queue_dist >> 32) as u32 - min_qk) as u128);
            acc = (acc << b_dk) | ((k.queue_dist as u32 - min_dk) as u128);
            acc = (acc << b_sh) | ((k.shader_id - min_sh) as u128);
            acc = (acc << b_var) | var_part;
            acc = (acc << b_st) | (((k.state_mat >> 32) as u32 - min_st) as u128);
            acc = (acc << b_mat) | ((k.state_mat as u32 - min_mat) as u128);
            acc = (acc << b_mesh) | ((k.mesh - min_mesh) as u128);
            acc = (acc << b_sub) | ((k.submesh_or_index_start - min_sub) as u128);
            (acc as u64, (acc >> 64) as u64)
        };
        scratch.keys_out.clear();
        if !seq_strict {
            let indices = std::mem::take(&mut scratch.idx_a);
            let in_b =
                build_and_radix_sort_key128(&indices, scratch, |idx| pack128(&keys[idx as usize]));
            append_key128_to_out(keys, scratch, n, in_b);
            scratch.idx_a = indices;
        } else {
            let in_b = build_and_radix_sort_key128_direct(n, scratch, |i| pack128(&keys[i]));
            append_key128_to_out(keys, scratch, n, in_b);
        }
        return SortOutcome::WrittenToOut;
    }

    // Fallback Path D (> 128 active bits): iterative MSD on u32 indices.
    let mut mask = 0u32;
    if (b_hhi | b_hlo) != 0 {
        mask |= 1 << 0;
    }
    if (b_qk | b_dk) != 0 {
        mask |= 1 << 1;
    }
    if b_sh != 0 {
        mask |= 1 << 2;
    }
    if b_var != 0 {
        mask |= 1 << 3;
    }
    if (b_st | b_mat) != 0 {
        mask |= 1 << 4;
    }
    if b_mesh != 0 {
        mask |= 1 << 5;
    }
    if b_sub != 0 {
        mask |= 1 << 6;
    }

    if seq_strict {
        scratch.idx_a.clear();
        scratch.idx_a.reserve(n);
        for i in 0..n {
            scratch.idx_a.push(i as u32);
        }
    }

    run_msd_indices(keys, &OPAQUE_FIELDS, mask, scratch);
    gather_keys_by_indices(keys, &scratch.idx_a[..n], &mut scratch.keys_out);
    SortOutcome::WrittenToOut
}

/// Sorts `keys` by `compare_for_list` when `OptimizeStateChanges` is enabled (including `RendererPriority`).
fn sort_optimize_state_list_to_out(
    keys: &[NativeSortKey],
    criteria: u32,
    scratch: &mut SortScratch,
) -> SortOutcome {
    let layer = (criteria & SORT_CRITERIA_SORTING_LAYER) != 0;
    let queue = (criteria & SORT_CRITERIA_RENDER_QUEUE) != 0;
    let priority = (criteria & SORT_CRITERIA_RENDERER_PRIORITY) != 0;
    let quantized_ftb = (criteria & SORT_CRITERIA_QUANTIZED_FRONT_TO_BACK) != 0;

    let mut fields = [MsdField::ShaderId; 9];
    let mut fc = 0usize;
    if layer {
        fields[fc] = MsdField::LayerOrder;
        fc += 1;
    }
    if priority {
        fields[fc] = MsdField::Priority;
        fc += 1;
    }
    if queue {
        fields[fc] = MsdField::QueueOnly;
        fc += 1;
    }
    if quantized_ftb {
        fields[fc] = MsdField::QuantizedDist;
        fc += 1;
    }
    fields[fc] = MsdField::ShaderId;
    fc += 1;
    fields[fc] = MsdField::VariantKey;
    fc += 1;
    fields[fc] = MsdField::StateMat;
    fc += 1;
    fields[fc] = MsdField::Mesh;
    fc += 1;
    fields[fc] = MsdField::SubmeshOrStart;
    fc += 1;

    let active_fields = &fields[..fc];
    let n = keys.len();
    let f = &keys[0];
    let mut seq_strict = true;
    let mut prev_seq = f.sequence;
    let mut diffs = [0u64; 9];
    let mut firsts = [0u64; 9];
    for (dst, &field) in firsts[..fc].iter_mut().zip(active_fields.iter()) {
        *dst = msd_field_value(f, field);
    }
    for k in &keys[1..] {
        for ((diff, &first), &field) in diffs[..fc]
            .iter_mut()
            .zip(firsts[..fc].iter())
            .zip(active_fields.iter())
        {
            *diff |= msd_field_value(k, field) ^ first;
        }
        if k.sequence <= prev_seq {
            seq_strict = false;
        }
        prev_seq = k.sequence;
    }
    let mut mask = 0u32;
    for (i, &d) in diffs[..fc].iter().enumerate() {
        if d != 0 {
            mask |= 1u32 << i;
        }
    }
    if mask == 0 && seq_strict {
        return SortOutcome::AlreadySorted;
    }
    if !seq_strict {
        if presort_indices_by_sequence(keys, scratch) {
            return SortOutcome::FallbackIntrosort;
        }
    } else {
        scratch.idx_a.clear();
        scratch.idx_a.reserve(n);
        for i in 0..n {
            scratch.idx_a.push(i as u32);
        }
    }
    run_msd_indices(keys, active_fields, mask, scratch);
    gather_keys_by_indices(keys, &scratch.idx_a[..n], &mut scratch.keys_out);
    SortOutcome::WrittenToOut
}

/// Sorts an ungrouped transparent subset `subset` (indices into `keys`) by
/// `(sorting_layer asc, sorting_order asc, queue asc, distance desc, material_instance_id asc, sequence asc)`,
/// appending the sorted `NativeSortKey`s to `scratch.keys_out`.
/// Returns `false` if duplicate `sequence` ties require falling back to `introsort_by`.
fn sort_ungrouped_transparent_subset_append(
    keys: &[NativeSortKey],
    subset: &mut [u32],
    scratch: &mut SortScratch,
) -> bool {
    let n = subset.len();
    if n == 0 {
        return true;
    }
    if n == 1 {
        scratch.keys_out.push(keys[subset[0] as usize]);
        return true;
    }
    if n <= RADIX_SMALL_THRESHOLD {
        let start = scratch.keys_out.len();
        scratch.keys_out.reserve(n);
        for &idx in subset.iter() {
            scratch.keys_out.push(keys[idx as usize]);
        }
        introsort_by(&mut scratch.keys_out[start..], &|a, b| {
            compare_transparent(a, b, &[])
        });
        return true;
    }
    if presort_subset_by_sequence(keys, subset, scratch) {
        return false;
    }

    let first_mid = keys[subset[0] as usize].material_instance_id;
    let mut mid_varies = false;
    for &idx in &subset[1..] {
        if keys[idx as usize].material_instance_id != first_mid {
            mid_varies = true;
            break;
        }
    }
    if mid_varies {
        let in_b = build_and_radix_sort_key32(subset, scratch, |idx| {
            i32_to_u32_asc(keys[idx as usize].material_instance_id)
        });
        let res = if in_b {
            &scratch.key32_b[..n]
        } else {
            &scratch.key32_a[..n]
        };
        for (dst, item) in subset.iter_mut().zip(res.iter()) {
            *dst = item.idx;
        }
    }

    let k0 = &keys[subset[0] as usize];
    let first_hi = ((i32_to_u32_asc(k0.sorting_layer) as u64) << 32)
        | (i32_to_u32_asc(k0.sorting_order) as u64);
    let first_q = k0.queue;
    let mut hi_varies = false;
    let mut q_varies = false;
    for &idx in &subset[1..] {
        let k = &keys[idx as usize];
        let hi = ((i32_to_u32_asc(k.sorting_layer) as u64) << 32)
            | (i32_to_u32_asc(k.sorting_order) as u64);
        if hi != first_hi {
            hi_varies = true;
            break;
        }
        if k.queue != first_q {
            q_varies = true;
        }
    }

    if !hi_varies && !q_varies {
        // Common 3D case: all transparent items share (layer, order, queue) -> 8-byte Key32Idx!
        let in_b = build_and_radix_sort_key32(subset, scratch, |idx| {
            f32_to_u32_desc(keys[idx as usize].distance)
        });
        append_key32_to_out(keys, scratch, n, in_b);
    } else if !hi_varies {
        // Layer/order constant, queue + distance vary -> 16-byte Key64Idx!
        let in_b = build_and_radix_sort_key64(subset, scratch, |idx| {
            let k = &keys[idx as usize];
            ((i32_to_u32_asc(k.queue) as u64) << 32) | (f32_to_u32_desc(k.distance) as u64)
        });
        append_key64_to_out(keys, scratch, n, in_b);
    } else {
        // Full 128-bit key: (layer, order) + (queue, dist_desc).
        let in_b = build_and_radix_sort_key128(subset, scratch, |idx| {
            let k = &keys[idx as usize];
            let lo =
                ((i32_to_u32_asc(k.queue) as u64) << 32) | (f32_to_u32_desc(k.distance) as u64);
            let hi = ((i32_to_u32_asc(k.sorting_layer) as u64) << 32)
                | (i32_to_u32_asc(k.sorting_order) as u64);
            (lo, hi)
        });
        append_key128_to_out(keys, scratch, n, in_b);
    }
    true
}

/// Sorts an ungrouped opaque built-in camera subset by `compare_builtin_camera_opaque` and appends
/// to `scratch.keys_out`. Returns `false` if duplicate sequence numbers require `FallbackIntrosort`.
fn sort_builtin_camera_opaque_subset_append(
    keys: &[NativeSortKey],
    subset: &mut Vec<u32>,
    no_dist: bool,
    scratch: &mut SortScratch,
) -> bool {
    let n = subset.len();
    if n <= RADIX_SMALL_THRESHOLD {
        if presort_subset_by_sequence(keys, subset, scratch) {
            return false;
        }
        let start = scratch.keys_out.len();
        for &idx in subset.iter() {
            scratch.keys_out.push(keys[idx as usize]);
        }
        introsort_by(&mut scratch.keys_out[start..], &|a, b| {
            compare_builtin_camera_opaque(a, b, no_dist, &[])
        });
        return true;
    }

    let f = &keys[subset[0] as usize];
    let mut min_layer = i32_to_u32_asc(f.sorting_layer);
    let mut max_layer = min_layer;
    let mut min_order = i32_to_u32_asc(f.sorting_order);
    let mut max_order = min_order;
    let mut min_q = i32_to_u32_asc(f.queue);
    let mut max_q = min_q;
    let mut min_grab = u32::from((f.sort_flags & SORT_KEY_FLAG_GRAB_PASS) != 0);
    let mut max_grab = min_grab;
    let mut min_qd = if no_dist {
        0u32
    } else {
        i32_to_u32_asc(quantize_opaque_distance(f.distance))
    };
    let mut max_qd = min_qd;
    let mut min_sh = f.shader_id;
    let mut max_sh = min_sh;
    let mut min_mat = f.state_mat as u32;
    let mut max_mat = min_mat;
    let mut min_mesh = f.mesh;
    let mut max_mesh = min_mesh;
    let mut min_sub = f.submesh_or_index_start;
    let mut max_sub = min_sub;
    let mut min_ed = if no_dist {
        0u32
    } else {
        f32_to_u32_asc(f.distance)
    };
    let mut max_ed = min_ed;

    let mut seq_strict = true;
    let mut prev_seq = f.sequence;
    for &idx in &subset[1..] {
        let k = &keys[idx as usize];
        let layer = i32_to_u32_asc(k.sorting_layer);
        let order = i32_to_u32_asc(k.sorting_order);
        let q = i32_to_u32_asc(k.queue);
        let grab = u32::from((k.sort_flags & SORT_KEY_FLAG_GRAB_PASS) != 0);
        let qd = if no_dist {
            0u32
        } else {
            i32_to_u32_asc(quantize_opaque_distance(k.distance))
        };
        let ed = if no_dist {
            0u32
        } else {
            f32_to_u32_asc(k.distance)
        };
        let mat = k.state_mat as u32;
        min_layer = min_layer.min(layer);
        max_layer = max_layer.max(layer);
        min_order = min_order.min(order);
        max_order = max_order.max(order);
        min_q = min_q.min(q);
        max_q = max_q.max(q);
        min_grab = min_grab.min(grab);
        max_grab = max_grab.max(grab);
        min_qd = min_qd.min(qd);
        max_qd = max_qd.max(qd);
        min_sh = min_sh.min(k.shader_id);
        max_sh = max_sh.max(k.shader_id);
        min_mat = min_mat.min(mat);
        max_mat = max_mat.max(mat);
        min_mesh = min_mesh.min(k.mesh);
        max_mesh = max_mesh.max(k.mesh);
        min_sub = min_sub.min(k.submesh_or_index_start);
        max_sub = max_sub.max(k.submesh_or_index_start);
        min_ed = min_ed.min(ed);
        max_ed = max_ed.max(ed);
        if k.sequence <= prev_seq {
            seq_strict = false;
        }
        prev_seq = k.sequence;
    }

    if !seq_strict && presort_subset_by_sequence(keys, subset, scratch) {
        return false;
    }

    let b_layer = bits_for_u32_span(max_layer - min_layer);
    let b_order = bits_for_u32_span(max_order - min_order);
    let b_q = bits_for_u32_span(max_q - min_q);
    let b_grab = bits_for_u32_span(max_grab - min_grab);
    let b_qd = bits_for_u32_span(max_qd - min_qd);
    let b_sh = bits_for_u32_span(max_sh - min_sh);
    let b_mat = bits_for_u32_span(max_mat - min_mat);
    let b_mesh = bits_for_u64_span(max_mesh - min_mesh);
    let b_sub = bits_for_u32_span(max_sub - min_sub);
    let b_ed = bits_for_u32_span(max_ed - min_ed);
    let total_bits = b_layer + b_order + b_q + b_grab + b_qd + b_sh + b_mat + b_mesh + b_sub + b_ed;

    if total_bits == 0 {
        for &idx in subset.iter() {
            scratch.keys_out.push(keys[idx as usize]);
        }
        return true;
    }

    if total_bits <= 31 {
        let in_b = build_and_radix_sort_key32(subset, scratch, |idx| {
            let k = &keys[idx as usize];
            let grab = u32::from((k.sort_flags & SORT_KEY_FLAG_GRAB_PASS) != 0);
            let qd = if no_dist {
                0u32
            } else {
                i32_to_u32_asc(quantize_opaque_distance(k.distance))
            };
            let ed = if no_dist {
                0u32
            } else {
                f32_to_u32_asc(k.distance)
            };
            let mut acc = i32_to_u32_asc(k.sorting_layer) - min_layer;
            acc = (acc << b_order) | (i32_to_u32_asc(k.sorting_order) - min_order);
            acc = (acc << b_q) | (i32_to_u32_asc(k.queue) - min_q);
            acc = (acc << b_grab) | (grab - min_grab);
            acc = (acc << b_qd) | (qd - min_qd);
            acc = (acc << b_sh) | (k.shader_id - min_sh);
            acc = (acc << b_mat) | (k.state_mat as u32 - min_mat);
            acc = (acc << b_ed) | (ed - min_ed);
            acc = (acc << b_mesh) | ((k.mesh - min_mesh) as u32);
            acc = (acc << b_sub) | (k.submesh_or_index_start - min_sub);
            acc
        });
        append_key32_to_out(keys, scratch, n, in_b);
        return true;
    }

    if total_bits <= 64 {
        let in_b = build_and_radix_sort_key64_bits(subset, scratch, total_bits, |idx| {
            let k = &keys[idx as usize];
            let grab = u32::from((k.sort_flags & SORT_KEY_FLAG_GRAB_PASS) != 0);
            let qd = if no_dist {
                0u32
            } else {
                i32_to_u32_asc(quantize_opaque_distance(k.distance))
            };
            let ed = if no_dist {
                0u32
            } else {
                f32_to_u32_asc(k.distance)
            };
            let mut acc = (i32_to_u32_asc(k.sorting_layer) - min_layer) as u64;
            acc = (acc << b_order) | ((i32_to_u32_asc(k.sorting_order) - min_order) as u64);
            acc = (acc << b_q) | ((i32_to_u32_asc(k.queue) - min_q) as u64);
            acc = (acc << b_grab) | ((grab - min_grab) as u64);
            acc = (acc << b_qd) | ((qd - min_qd) as u64);
            acc = (acc << b_sh) | ((k.shader_id - min_sh) as u64);
            acc = (acc << b_mat) | ((k.state_mat as u32 - min_mat) as u64);
            acc = (acc << b_ed) | ((ed - min_ed) as u64);
            acc = acc.checked_shl(b_mesh).unwrap_or(0) | (k.mesh - min_mesh);
            acc = (acc << b_sub) | ((k.submesh_or_index_start - min_sub) as u64);
            acc
        });
        append_key64_to_out(keys, scratch, n, in_b);
        return true;
    }

    if total_bits <= 128 {
        let in_b = build_and_radix_sort_key128(subset, scratch, |idx| {
            let k = &keys[idx as usize];
            let grab = u32::from((k.sort_flags & SORT_KEY_FLAG_GRAB_PASS) != 0);
            let qd = if no_dist {
                0u32
            } else {
                i32_to_u32_asc(quantize_opaque_distance(k.distance))
            };
            let ed = if no_dist {
                0u32
            } else {
                f32_to_u32_asc(k.distance)
            };
            let mut acc = (i32_to_u32_asc(k.sorting_layer) - min_layer) as u128;
            acc = (acc << b_order) | ((i32_to_u32_asc(k.sorting_order) - min_order) as u128);
            acc = (acc << b_q) | ((i32_to_u32_asc(k.queue) - min_q) as u128);
            acc = (acc << b_grab) | ((grab - min_grab) as u128);
            acc = (acc << b_qd) | ((qd - min_qd) as u128);
            acc = (acc << b_sh) | ((k.shader_id - min_sh) as u128);
            acc = (acc << b_mat) | ((k.state_mat as u32 - min_mat) as u128);
            acc = (acc << b_ed) | ((ed - min_ed) as u128);
            acc = (acc << b_mesh) | ((k.mesh - min_mesh) as u128);
            acc = (acc << b_sub) | ((k.submesh_or_index_start - min_sub) as u128);
            (acc as u64, (acc >> 64) as u64)
        });
        append_key128_to_out(keys, scratch, n, in_b);
        return true;
    }

    let start = scratch.keys_out.len();
    for &idx in subset.iter() {
        scratch.keys_out.push(keys[idx as usize]);
    }
    introsort_by(&mut scratch.keys_out[start..], &|a, b| {
        compare_builtin_camera_opaque(a, b, no_dist, &[])
    });
    true
}

/// Sorts `keys` by `compare_builtin_camera` into `scratch.keys_out`.
fn sort_builtin_camera_to_out(
    keys: &[NativeSortKey],
    criteria: u32,
    group_levels: &[NativeSortLevel],
    scratch: &mut SortScratch,
) -> SortOutcome {
    let n = keys.len();
    let gl_len = group_levels.len();
    let no_dist = (criteria & SORT_MODE_BUILTIN_NO_DISTANCE_SORT) != 0;
    scratch.idx_a.clear();
    scratch.trans_idx.clear();
    let mut opaque_any_grouped = false;
    let mut trans_any_grouped = false;
    for (i, k) in keys.iter().enumerate() {
        if k.queue <= 2500 {
            if k.group_level_count > 0 && (k.group_level_start as usize) < gl_len {
                opaque_any_grouped = true;
            }
            scratch.idx_a.push(i as u32);
        } else {
            if k.group_level_count > 0 && (k.group_level_start as usize) < gl_len {
                trans_any_grouped = true;
            }
            scratch.trans_idx.push(i as u32);
        }
    }

    let opaque_n = scratch.idx_a.len();
    let trans_n = scratch.trans_idx.len();
    scratch.keys_out.clear();
    scratch.keys_out.reserve(n);

    // 1. Opaque partition: `compare_builtin_camera_opaque` via fused radix fast path when ungrouped.
    if opaque_n == 1 {
        scratch.keys_out.push(keys[scratch.idx_a[0] as usize]);
    } else if opaque_n > 1 {
        let mut opaque_idx = std::mem::take(&mut scratch.idx_a);
        if opaque_any_grouped || opaque_n <= RADIX_SMALL_THRESHOLD {
            if !opaque_any_grouped && presort_subset_by_sequence(keys, &mut opaque_idx, scratch) {
                scratch.idx_a = opaque_idx;
                return SortOutcome::FallbackIntrosort;
            }
            let opaque_start = scratch.keys_out.len();
            for &idx in &opaque_idx {
                scratch.keys_out.push(keys[idx as usize]);
            }
            introsort_by(&mut scratch.keys_out[opaque_start..], &|a, b| {
                compare_builtin_camera_opaque(a, b, no_dist, group_levels)
            });
        } else if !sort_builtin_camera_opaque_subset_append(keys, &mut opaque_idx, no_dist, scratch)
        {
            scratch.idx_a = opaque_idx;
            return SortOutcome::FallbackIntrosort;
        }
        scratch.idx_a = opaque_idx;
    }

    // 2. Transparent partition: `compare_transparent`.
    if trans_n == 1 {
        scratch.keys_out.push(keys[scratch.trans_idx[0] as usize]);
    } else if trans_n > 1 {
        let mut trans_idx = std::mem::take(&mut scratch.trans_idx);
        if trans_any_grouped || trans_n <= RADIX_SMALL_THRESHOLD {
            if !trans_any_grouped && presort_subset_by_sequence(keys, &mut trans_idx, scratch) {
                scratch.trans_idx = trans_idx;
                return SortOutcome::FallbackIntrosort;
            }
            let trans_start = scratch.keys_out.len();
            for &idx in &trans_idx {
                scratch.keys_out.push(keys[idx as usize]);
            }
            introsort_by(&mut scratch.keys_out[trans_start..], &|a, b| {
                compare_transparent(a, b, group_levels)
            });
        } else if !sort_ungrouped_transparent_subset_append(keys, &mut trans_idx, scratch) {
            scratch.trans_idx = trans_idx;
            return SortOutcome::FallbackIntrosort;
        }
        scratch.trans_idx = trans_idx;
    }
    SortOutcome::WrittenToOut
}

/// Sorts `keys` by `compare_for_list` when `OptimizeStateChanges` is NOT set.
fn sort_general_non_state_to_out(
    keys: &[NativeSortKey],
    criteria: u32,
    scratch: &mut SortScratch,
) -> SortOutcome {
    let layer = (criteria & SORT_CRITERIA_SORTING_LAYER) != 0;
    let queue = (criteria & SORT_CRITERIA_RENDER_QUEUE) != 0;
    let back_to_front = (criteria & SORT_CRITERIA_BACK_TO_FRONT) != 0;
    let priority = (criteria & SORT_CRITERIA_RENDERER_PRIORITY) != 0;
    let quantized_ftb = !back_to_front && (criteria & SORT_CRITERIA_QUANTIZED_FRONT_TO_BACK) != 0;
    let has_dist = back_to_front || quantized_ftb;
    let n = keys.len();

    let mut seq_strict = true;
    let mut prev_seq = keys[0].sequence;
    let k0 = &keys[0];
    let first_lo = if layer {
        ((i32_to_u32_asc(k0.sorting_layer) as u64) << 32)
            | (i32_to_u32_asc(k0.sorting_order) as u64)
    } else {
        0
    };
    let first_prio = if priority { k0.renderer_priority } else { 0 };
    let first_q = if queue { k0.queue } else { 0 };
    let first_d = if back_to_front {
        f32_to_u32_desc(k0.distance)
    } else if quantized_ftb {
        f32_to_u32_asc(k0.distance)
    } else {
        0
    };

    let mut d_layer = 0u64;
    let mut d_prio = 0u32;
    let mut d_q = 0u32;
    let mut d_dist = 0u32;
    for k in &keys[1..] {
        if layer {
            let lo = ((i32_to_u32_asc(k.sorting_layer) as u64) << 32)
                | (i32_to_u32_asc(k.sorting_order) as u64);
            d_layer |= lo ^ first_lo;
        }
        if priority {
            d_prio |= (k.renderer_priority ^ first_prio) as u32;
        }
        if queue {
            d_q |= (k.queue ^ first_q) as u32;
        }
        if has_dist {
            let d = if back_to_front {
                f32_to_u32_desc(k.distance)
            } else {
                f32_to_u32_asc(k.distance)
            };
            d_dist |= d ^ first_d;
        }
        if k.sequence <= prev_seq {
            seq_strict = false;
        }
        prev_seq = k.sequence;
    }

    if d_layer == 0 && d_prio == 0 && d_q == 0 && d_dist == 0 && seq_strict {
        return SortOutcome::AlreadySorted;
    }

    if !seq_strict {
        if presort_indices_by_sequence(keys, scratch) {
            return SortOutcome::FallbackIntrosort;
        }
    } else {
        scratch.idx_a.clear();
        scratch.idx_a.reserve(n);
        for i in 0..n {
            scratch.idx_a.push(i as u32);
        }
    }

    let mut indices = std::mem::take(&mut scratch.idx_a);

    // Stage 1: if all three groups (layer, prio+queue, dist) vary, sort by dist (32-bit) first.
    let need_dist_pass = d_dist != 0;
    let need_pq_pass = d_prio != 0 || d_q != 0;
    let need_layer_pass = d_layer != 0;

    if !need_layer_pass && d_prio == 0 && d_q == 0 && need_dist_pass {
        // Pure 32-bit distance sort (`Key32Idx`).
        let in_b = build_and_radix_sort_key32(&indices, scratch, |idx| {
            if back_to_front {
                f32_to_u32_desc(keys[idx as usize].distance)
            } else {
                f32_to_u32_asc(keys[idx as usize].distance)
            }
        });
        scratch.keys_out.clear();
        append_key32_to_out(keys, scratch, n, in_b);
        scratch.idx_a = indices;
        return SortOutcome::WrittenToOut;
    }

    if !need_layer_pass && d_prio == 0 && (d_q != 0 || need_dist_pass) {
        // `(queue << 32) | dist` fits in a single `Key64Idx`.
        let in_b = build_and_radix_sort_key64(&indices, scratch, |idx| {
            let k = &keys[idx as usize];
            let q = if queue {
                i32_to_u32_asc(k.queue) as u64
            } else {
                0
            };
            let d = if back_to_front {
                f32_to_u32_desc(k.distance) as u64
            } else if quantized_ftb {
                f32_to_u32_asc(k.distance) as u64
            } else {
                0
            };
            (q << 32) | d
        });
        scratch.keys_out.clear();
        append_key64_to_out(keys, scratch, n, in_b);
        scratch.idx_a = indices;
        return SortOutcome::WrittenToOut;
    }

    // General path (handles any combination of layer, priority, queue, distance):
    // Sort by dist first if needed, then by `(layer_order, priority_queue)` via `Key128Idx`.
    if need_dist_pass {
        let in_b = build_and_radix_sort_key32(&indices, scratch, |idx| {
            if back_to_front {
                f32_to_u32_desc(keys[idx as usize].distance)
            } else {
                f32_to_u32_asc(keys[idx as usize].distance)
            }
        });
        let res = if in_b {
            &scratch.key32_b[..n]
        } else {
            &scratch.key32_a[..n]
        };
        for (dst, item) in indices.iter_mut().zip(res.iter()) {
            *dst = item.idx;
        }
    }

    if need_layer_pass || need_pq_pass {
        let in_b = build_and_radix_sort_key128(&indices, scratch, |idx| {
            let k = &keys[idx as usize];
            let lo = (if priority {
                (i32_to_u32_asc(k.renderer_priority) as u64) << 32
            } else {
                0
            }) | (if queue {
                i32_to_u32_asc(k.queue) as u64
            } else {
                0
            });
            let hi = if layer {
                ((i32_to_u32_asc(k.sorting_layer) as u64) << 32)
                    | (i32_to_u32_asc(k.sorting_order) as u64)
            } else {
                0
            };
            (lo, hi)
        });
        scratch.keys_out.clear();
        append_key128_to_out(keys, scratch, n, in_b);
    } else {
        gather_keys_by_indices(keys, &indices, &mut scratch.keys_out);
    }

    scratch.idx_a = indices;
    SortOutcome::WrittenToOut
}

/// Sorts `keys` by ascending `sequence` (used for `SORT_CRITERIA_NONE` in `emit_sorted_segments`),
/// swapping `keys` with `scratch.keys_out` to avoid a copy-back.
pub(super) fn sort_by_sequence_vec(keys: &mut Vec<NativeSortKey>, scratch: &mut SortScratch) {
    let n = keys.len();
    if n <= 1 {
        return;
    }
    let mut sorted = true;
    let mut prev = keys[0].sequence;
    for k in &keys[1..] {
        if k.sequence < prev {
            sorted = false;
            break;
        }
        prev = k.sequence;
    }
    if sorted {
        return;
    }
    if n <= RADIX_SMALL_THRESHOLD || n > u32::MAX as usize {
        keys.sort_unstable_by_key(|k| k.sequence);
        return;
    }
    let _ = presort_indices_by_sequence(keys, scratch);
    gather_keys_by_indices(keys, &scratch.idx_a[..n], &mut scratch.keys_out);
    std::mem::swap(keys, &mut scratch.keys_out);
}

/// Core sorter dispatching into zero-alloc radix/MSD paths (returning `true` when sorted output
/// was written into `scratch.keys_out`, or `false` when `keys` was already sorted or sorted in place).
pub(super) fn sort_keys_core(
    keys: &mut [NativeSortKey],
    group_levels: &[NativeSortLevel],
    criteria: u32,
    scratch: &mut SortScratch,
) -> bool {
    let n = keys.len();
    if n <= 1 || criteria == SORT_CRITERIA_NONE {
        return false;
    }
    if n <= RADIX_SMALL_THRESHOLD || n > u32::MAX as usize {
        sort_keys_introsort(keys, group_levels, criteria);
        return false;
    }
    let outcome = if (criteria & SORT_MODE_BUILTIN_CAMERA) != 0 {
        sort_builtin_camera_to_out(keys, criteria, group_levels, scratch)
    } else {
        let layer = (criteria & SORT_CRITERIA_SORTING_LAYER) != 0;
        let queue = (criteria & SORT_CRITERIA_RENDER_QUEUE) != 0;
        let back_to_front = (criteria & SORT_CRITERIA_BACK_TO_FRONT) != 0;
        let priority = (criteria & SORT_CRITERIA_RENDERER_PRIORITY) != 0;
        let optimize_state =
            !back_to_front && (criteria & SORT_CRITERIA_OPTIMIZE_STATE_CHANGES) != 0;

        if optimize_state && !priority {
            sort_opaque_state_to_out(keys, scratch)
        } else if back_to_front && layer && queue && !priority {
            let gl_len = group_levels.len();
            let any_grouped = gl_len > 0
                && keys
                    .iter()
                    .any(|k| k.group_level_count > 0 && (k.group_level_start as usize) < gl_len);
            if any_grouped {
                SortOutcome::FallbackIntrosort
            } else {
                scratch.idx_a.clear();
                scratch.idx_a.reserve(n);
                for i in 0..n {
                    scratch.idx_a.push(i as u32);
                }
                let mut all_idx = std::mem::take(&mut scratch.idx_a);
                scratch.keys_out.clear();
                let ok = sort_ungrouped_transparent_subset_append(keys, &mut all_idx, scratch);
                scratch.idx_a = all_idx;
                if ok {
                    SortOutcome::WrittenToOut
                } else {
                    SortOutcome::FallbackIntrosort
                }
            }
        } else if optimize_state {
            sort_optimize_state_list_to_out(keys, criteria, scratch)
        } else {
            sort_general_non_state_to_out(keys, criteria, scratch)
        }
    };

    match outcome {
        SortOutcome::WrittenToOut => true,
        SortOutcome::AlreadySorted => false,
        SortOutcome::FallbackIntrosort => {
            sort_keys_introsort(keys, group_levels, criteria);
            false
        }
    }
}

/// Reference introsort dispatch (used for small slices `<= RADIX_SMALL_THRESHOLD`, grouped
/// transparent hierarchies, and unit-test equivalence verification).
pub(super) fn sort_keys_introsort(
    keys: &mut [NativeSortKey],
    group_levels: &[NativeSortLevel],
    criteria: u32,
) {
    if keys.len() <= 1 || criteria == SORT_CRITERIA_NONE {
        return;
    }
    if (criteria & SORT_MODE_BUILTIN_CAMERA) != 0 {
        introsort_by(keys, &|a, b| {
            compare_builtin_camera(a, b, criteria, group_levels)
        });
        return;
    }
    let layer = (criteria & SORT_CRITERIA_SORTING_LAYER) != 0;
    let queue = (criteria & SORT_CRITERIA_RENDER_QUEUE) != 0;
    let back_to_front = (criteria & SORT_CRITERIA_BACK_TO_FRONT) != 0;
    let priority = (criteria & SORT_CRITERIA_RENDERER_PRIORITY) != 0;
    let optimize_state = !back_to_front && (criteria & SORT_CRITERIA_OPTIMIZE_STATE_CHANGES) != 0;

    if optimize_state && !priority {
        introsort_by(keys, &NativeSortKey::cmp_opaque_state);
        return;
    }
    if back_to_front && layer && queue && !priority {
        introsort_by(keys, &|a, b| compare_transparent(a, b, group_levels));
        return;
    }
    introsort_by(keys, &|a, b| compare_for_list(a, b, criteria, group_levels));
}

/// Sorts a `Vec<NativeSortKey>` using `scratch` with zero copy-back via `std::mem::swap`.
pub(super) fn sort_keys_vec_with_scratch(
    keys: &mut Vec<NativeSortKey>,
    group_levels: &[NativeSortLevel],
    criteria: u32,
    scratch: &mut SortScratch,
) {
    if sort_keys_core(keys.as_mut_slice(), group_levels, criteria, scratch) {
        std::mem::swap(keys, &mut scratch.keys_out);
    }
}

/// Sorts `keys` in place under `criteria` (any Unity `SortingCriteria` bitmask or
/// `SORT_MODE_BUILTIN_CAMERA`) using `group_levels` for `SortingGroup` hierarchies.
pub fn sort_keys_in_place(
    keys: &mut [NativeSortKey],
    group_levels: &[NativeSortLevel],
    criteria: u32,
) {
    if keys.len() <= 1 || criteria == SORT_CRITERIA_NONE {
        return;
    }
    TLS_SORT_SCRATCH.with(|cell| {
        let mut scratch = cell.borrow_mut();
        if sort_keys_core(keys, group_levels, criteria, &mut scratch) {
            keys.copy_from_slice(&scratch.keys_out[..keys.len()]);
        }
    });
}
