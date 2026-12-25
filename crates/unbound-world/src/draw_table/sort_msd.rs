use super::sort_compare::introsort_by;
use super::sort_radix::{
    MSD_INSERTION_CUTOFF, MsdField, MsdTask, RADIX_SMALL_THRESHOLD, SortScratch,
    VARIANT_RANK_MAX_DISTINCT, VARIANT_RANK_TABLE_SIZE, build_and_radix_sort_key64,
    build_and_radix_sort_key64_direct, i32_to_u32_asc, i64_to_u64_asc,
};
use super::types::NativeSortKey;
use std::cmp::Ordering;

/// Result of attempting a zero-allocation radix/MSD sort into `scratch.keys_out`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SortOutcome {
    /// `keys` is already in exact sorted order; no copy or swap needed.
    AlreadySorted,
    /// Sorted result was written into `scratch.keys_out[..keys.len()]`.
    WrittenToOut,
    /// Input contains duplicate `sequence` ties; caller falls back to `sort_keys_introsort`
    /// to preserve exact `.NET Array.Sort` (`IntrospectiveSort`) tie-breaking.
    FallbackIntrosort,
}

/// Populates `scratch.idx_a[..n]` sorted ascending by `sequence` (using `Key64Idx` radix sort).
/// Returns `true` if any two keys share the same `sequence` value.
/// Caller only invokes this when `keys` is not already strictly increasing in `sequence`.
pub(super) fn presort_indices_by_sequence(
    keys: &[NativeSortKey],
    scratch: &mut SortScratch,
) -> bool {
    let n = keys.len();
    let in_b = build_and_radix_sort_key64_direct(n, scratch, |i| i64_to_u64_asc(keys[i].sequence));
    let sorted = if in_b {
        &scratch.key64_b[..n]
    } else {
        &scratch.key64_a[..n]
    };
    scratch.idx_a.clear();
    scratch.idx_a.reserve(n);
    let mut has_dup = false;
    let mut prev_key = sorted[0].key;
    scratch.idx_a.push(sorted[0].idx);
    for item in &sorted[1..] {
        if item.key == prev_key {
            has_dup = true;
        }
        prev_key = item.key;
        scratch.idx_a.push(item.idx);
    }
    has_dup
}

/// Sorts `subset` of indices ascending by `keys[idx].sequence` in place.
/// Returns `true` if any two entries in `subset` share the same `sequence` value.
pub(super) fn presort_subset_by_sequence(
    keys: &[NativeSortKey],
    subset: &mut [u32],
    scratch: &mut SortScratch,
) -> bool {
    let n = subset.len();
    if n <= 1 {
        return false;
    }
    let mut strictly_increasing = true;
    let mut prev = keys[subset[0] as usize].sequence;
    for &idx in &subset[1..] {
        let s = keys[idx as usize].sequence;
        if s <= prev {
            strictly_increasing = false;
            break;
        }
        prev = s;
    }
    if strictly_increasing {
        return false;
    }
    if n <= RADIX_SMALL_THRESHOLD {
        introsort_by(subset, &|&a, &b| {
            keys[a as usize].sequence.cmp(&keys[b as usize].sequence)
        });
        let mut prev_s = keys[subset[0] as usize].sequence;
        for &idx in &subset[1..] {
            let s = keys[idx as usize].sequence;
            if s == prev_s {
                return true;
            }
            prev_s = s;
        }
        return false;
    }
    let in_b = build_and_radix_sort_key64(subset, scratch, |idx| {
        i64_to_u64_asc(keys[idx as usize].sequence)
    });
    let res = if in_b {
        &scratch.key64_b[..n]
    } else {
        &scratch.key64_a[..n]
    };
    let mut has_dup = false;
    let mut prev_key = res[0].key;
    subset[0] = res[0].idx;
    for (dst, item) in subset[1..].iter_mut().zip(res[1..].iter()) {
        if item.key == prev_key {
            has_dup = true;
        }
        prev_key = item.key;
        *dst = item.idx;
    }
    has_dup
}

#[inline(always)]
pub(super) fn msd_field_value(k: &NativeSortKey, field: MsdField) -> u64 {
    match field {
        MsdField::HighKey => k.high_key,
        MsdField::LayerOrder => {
            ((i32_to_u32_asc(k.sorting_layer) as u64) << 32)
                | (i32_to_u32_asc(k.sorting_order) as u64)
        }
        MsdField::Priority => i32_to_u32_asc(k.renderer_priority) as u64,
        MsdField::QueueDist => k.queue_dist,
        MsdField::QueueOnly => i32_to_u32_asc(k.queue) as u64,
        MsdField::QuantizedDist => (k.queue_dist as u32) as u64,
        MsdField::ShaderId => k.shader_id as u64,
        MsdField::VariantKey => k.variant_key,
        MsdField::StateMat => k.state_mat,
        MsdField::Mesh => k.mesh,
        MsdField::SubmeshOrStart => k.submesh_or_index_start as u64,
    }
}

#[inline]
pub(super) fn extract_msd_field(
    keys: &[NativeSortKey],
    indices: &[u32],
    field: MsdField,
    out: &mut [u64],
) -> u64 {
    let mut diff = 0u64;
    match field {
        MsdField::HighKey => {
            let first = keys[indices[0] as usize].high_key;
            for (dst, &idx) in out.iter_mut().zip(indices.iter()) {
                let v = keys[idx as usize].high_key;
                diff |= v ^ first;
                *dst = v;
            }
        }
        MsdField::LayerOrder => {
            let k0 = &keys[indices[0] as usize];
            let first = ((i32_to_u32_asc(k0.sorting_layer) as u64) << 32)
                | (i32_to_u32_asc(k0.sorting_order) as u64);
            for (dst, &idx) in out.iter_mut().zip(indices.iter()) {
                let k = &keys[idx as usize];
                let v = ((i32_to_u32_asc(k.sorting_layer) as u64) << 32)
                    | (i32_to_u32_asc(k.sorting_order) as u64);
                diff |= v ^ first;
                *dst = v;
            }
        }
        MsdField::Priority => {
            let first = i32_to_u32_asc(keys[indices[0] as usize].renderer_priority) as u64;
            for (dst, &idx) in out.iter_mut().zip(indices.iter()) {
                let v = i32_to_u32_asc(keys[idx as usize].renderer_priority) as u64;
                diff |= v ^ first;
                *dst = v;
            }
        }
        MsdField::QueueDist => {
            let first = keys[indices[0] as usize].queue_dist;
            for (dst, &idx) in out.iter_mut().zip(indices.iter()) {
                let v = keys[idx as usize].queue_dist;
                diff |= v ^ first;
                *dst = v;
            }
        }
        MsdField::QueueOnly => {
            let first = i32_to_u32_asc(keys[indices[0] as usize].queue) as u64;
            for (dst, &idx) in out.iter_mut().zip(indices.iter()) {
                let v = i32_to_u32_asc(keys[idx as usize].queue) as u64;
                diff |= v ^ first;
                *dst = v;
            }
        }
        MsdField::QuantizedDist => {
            let first = (keys[indices[0] as usize].queue_dist as u32) as u64;
            for (dst, &idx) in out.iter_mut().zip(indices.iter()) {
                let v = (keys[idx as usize].queue_dist as u32) as u64;
                diff |= v ^ first;
                *dst = v;
            }
        }
        MsdField::ShaderId => {
            let first = keys[indices[0] as usize].shader_id as u64;
            for (dst, &idx) in out.iter_mut().zip(indices.iter()) {
                let v = keys[idx as usize].shader_id as u64;
                diff |= v ^ first;
                *dst = v;
            }
        }
        MsdField::VariantKey => {
            let first = keys[indices[0] as usize].variant_key;
            for (dst, &idx) in out.iter_mut().zip(indices.iter()) {
                let v = keys[idx as usize].variant_key;
                diff |= v ^ first;
                *dst = v;
            }
        }
        MsdField::StateMat => {
            let first = keys[indices[0] as usize].state_mat;
            for (dst, &idx) in out.iter_mut().zip(indices.iter()) {
                let v = keys[idx as usize].state_mat;
                diff |= v ^ first;
                *dst = v;
            }
        }
        MsdField::Mesh => {
            let first = keys[indices[0] as usize].mesh;
            for (dst, &idx) in out.iter_mut().zip(indices.iter()) {
                let v = keys[idx as usize].mesh;
                diff |= v ^ first;
                *dst = v;
            }
        }
        MsdField::SubmeshOrStart => {
            let first = keys[indices[0] as usize].submesh_or_index_start as u64;
            for (dst, &idx) in out.iter_mut().zip(indices.iter()) {
                let v = keys[idx as usize].submesh_or_index_start as u64;
                diff |= v ^ first;
                *dst = v;
            }
        }
    }
    diff
}

#[inline(always)]
pub(super) fn cmp_msd_fields_after(
    a: &NativeSortKey,
    b: &NativeSortKey,
    fields: &[MsdField],
    start_field: usize,
    field_mask: u32,
) -> Ordering {
    let mut mask = field_mask >> start_field;
    let mut f_idx = start_field;
    while mask != 0 {
        let tz = mask.trailing_zeros() as usize;
        f_idx += tz;
        mask = (mask >> tz) >> 1;
        let f = fields[f_idx];
        let va = msd_field_value(a, f);
        let vb = msd_field_value(b, f);
        if va != vb {
            return va.cmp(&vb);
        }
        f_idx += 1;
    }
    Ordering::Equal
}

#[inline]
pub(super) fn insertion_sort_indices_msd(
    keys: &[NativeSortKey],
    indices: &mut [u32],
    fields: &[MsdField],
    start_field: usize,
    field_mask: u32,
) {
    if (field_mask >> start_field) == 0 {
        return;
    }
    for i in 1..indices.len() {
        let idx_t = indices[i];
        let kt = &keys[idx_t as usize];
        let mut j = i;
        while j > 0
            && cmp_msd_fields_after(
                kt,
                &keys[indices[j - 1] as usize],
                fields,
                start_field,
                field_mask,
            ) == Ordering::Less
        {
            indices[j] = indices[j - 1];
            j -= 1;
        }
        indices[j] = idx_t;
    }
}

/// Iterative zero-allocation MSD radix sort on `u32` indices for wide multi-field state-optimized
/// keys (`cmp_opaque_state` and `compare_for_list` with `OptimizeStateChanges`).
///
/// Precondition: `scratch.idx_a[..n]` is already initialized in ascending `sequence` order, and
/// `global_field_mask` has bit `i` set only for fields that vary across `keys`.
/// Postcondition: `scratch.idx_a[..n]` holds the exact sorted permutation (preserving ascending
/// `sequence` on all ties via stable counting scatter and stable insertion sort).
pub(super) fn run_msd_indices(
    keys: &[NativeSortKey],
    fields: &[MsdField],
    global_field_mask: u32,
    scratch: &mut SortScratch,
) {
    let n = keys.len();
    if global_field_mask == 0 || n <= 1 {
        return;
    }
    let first_field = global_field_mask.trailing_zeros() as u8;
    if (first_field as usize) >= fields.len() {
        return;
    }
    scratch.idx_b.resize(n, 0);
    scratch.word_scratch.resize(n, 0);
    scratch.msd_stack.clear();
    scratch.msd_stack.push(MsdTask {
        start: 0,
        end: n as u32,
        field: first_field,
        max_byte: 8,
        from_b: false,
    });

    while let Some(task) = scratch.msd_stack.pop() {
        let start = task.start as usize;
        let end = task.end as usize;
        let len = end - start;
        let mut field = task.field as usize;
        let mut max_byte = task.max_byte;
        let from_b = task.from_b;

        if len <= 1 {
            if from_b && len == 1 {
                scratch.idx_a[start] = scratch.idx_b[start];
            }
            continue;
        }

        if len <= MSD_INSERTION_CUTOFF {
            if from_b {
                scratch.idx_a[start..end].copy_from_slice(&scratch.idx_b[start..end]);
            }
            insertion_sort_indices_msd(
                keys,
                &mut scratch.idx_a[start..end],
                fields,
                field,
                global_field_mask,
            );
            continue;
        }

        let mut split_done = false;
        while field < fields.len() {
            if (global_field_mask & (1u32 << field)) == 0 {
                field += 1;
                max_byte = 8;
                continue;
            }
            let src = if from_b {
                &scratch.idx_b[start..end]
            } else {
                &scratch.idx_a[start..end]
            };
            let words = &mut scratch.word_scratch[..len];
            let raw_diff = extract_msd_field(keys, src, fields[field], words);
            let byte_mask = if max_byte >= 7 {
                u64::MAX
            } else {
                (1u64 << ((max_byte as u32 + 1) * 8)) - 1
            };
            let diff = raw_diff & byte_mask;
            if diff == 0 {
                field += 1;
                max_byte = 8;
                continue;
            }

            let byte_idx = (63 - diff.leading_zeros()) as u8 / 8;
            let shift = (byte_idx as u32) * 8;
            let mut counts = [0u32; 256];
            for &w in words.iter() {
                counts[((w >> shift) & 0xFF) as usize] += 1;
            }

            let mut offsets = [0u32; 256];
            let mut cursor = task.start;
            for b in 0..256usize {
                offsets[b] = cursor;
                cursor += counts[b];
            }

            if from_b {
                let src = &scratch.idx_b[start..end];
                let dst = &mut scratch.idx_a;
                for (&w, &idx) in words.iter().zip(src.iter()) {
                    let b = ((w >> shift) & 0xFF) as usize;
                    let pos = offsets[b] as usize;
                    offsets[b] = (pos + 1) as u32;
                    dst[pos] = idx;
                }
            } else {
                let src = &scratch.idx_a[start..end];
                let dst = &mut scratch.idx_b;
                for (&w, &idx) in words.iter().zip(src.iter()) {
                    let b = ((w >> shift) & 0xFF) as usize;
                    let pos = offsets[b] as usize;
                    offsets[b] = (pos + 1) as u32;
                    dst[pos] = idx;
                }
            }

            let lower_mask = if shift == 0 {
                0u64
            } else {
                (1u64 << shift) - 1
            };
            let (next_field, next_max_byte) = if (diff & lower_mask) == 0 {
                ((field + 1) as u8, 8u8)
            } else {
                (field as u8, byte_idx - 1)
            };
            let next_from_b = !from_b;

            // Push largest bucket first so smaller sub-buckets finish first, bounding stack depth.
            let mut largest_b = 256usize;
            let mut largest_c = 1u32;
            for (b, &c) in counts.iter().enumerate() {
                if c > largest_c {
                    largest_c = c;
                    largest_b = b;
                }
            }
            if largest_b < 256 {
                let b_end = offsets[largest_b];
                let b_start = b_end - counts[largest_b];
                scratch.msd_stack.push(MsdTask {
                    start: b_start,
                    end: b_end,
                    field: next_field,
                    max_byte: next_max_byte,
                    from_b: next_from_b,
                });
            }
            for b in 0..256usize {
                let c = counts[b];
                if c == 0 || b == largest_b {
                    continue;
                }
                let b_end = offsets[b];
                let b_start = b_end - c;
                if c == 1 {
                    if next_from_b {
                        scratch.idx_a[b_start as usize] = scratch.idx_b[b_start as usize];
                    }
                } else {
                    scratch.msd_stack.push(MsdTask {
                        start: b_start,
                        end: b_end,
                        field: next_field,
                        max_byte: next_max_byte,
                        from_b: next_from_b,
                    });
                }
            }

            split_done = true;
            break;
        }

        if !split_done && from_b {
            scratch.idx_a[start..end].copy_from_slice(&scratch.idx_b[start..end]);
        }
    }
}

/// Gathers `keys` in `indices` order into `scratch.keys_out`.
#[inline]
pub(super) fn gather_keys_by_indices(
    keys: &[NativeSortKey],
    indices: &[u32],
    out: &mut Vec<NativeSortKey>,
) {
    out.clear();
    out.reserve(indices.len());
    for &idx in indices {
        out.push(keys[idx as usize]);
    }
}

#[inline(always)]
pub(super) fn bits_for_u32_span(span: u32) -> u32 {
    if span == 0 {
        0
    } else {
        32 - span.leading_zeros()
    }
}

#[inline(always)]
pub(super) fn bits_for_u64_span(span: u64) -> u32 {
    if span == 0 {
        0
    } else {
        64 - span.leading_zeros()
    }
}

/// Stack-allocated open-addressed table mapping up to `VARIANT_RANK_MAX_DISTINCT` 64-bit
/// `variant_key` hashes to compact order-preserving ranks (`0..distinct_len`, <= 8 bits).
pub(super) struct VariantRankTable {
    slots: [u16; VARIANT_RANK_TABLE_SIZE],
    distinct: [u64; VARIANT_RANK_MAX_DISTINCT],
    pub(super) len: usize,
    pub(super) overflowed: bool,
}

impl VariantRankTable {
    #[inline(always)]
    pub(super) fn new(first: u64) -> Self {
        let mut t = Self {
            slots: [0u16; VARIANT_RANK_TABLE_SIZE],
            distinct: [0u64; VARIANT_RANK_MAX_DISTINCT],
            len: 1,
            overflowed: false,
        };
        t.distinct[0] = first;
        t.slots[Self::hash(first)] = 1;
        t
    }

    #[inline(always)]
    fn hash(v: u64) -> usize {
        ((v.wrapping_mul(0x9E37_79B9_7F4A_7C15)) >> 55) as usize
    }

    #[inline(always)]
    pub(super) fn insert(&mut self, v: u64) {
        if self.overflowed {
            return;
        }
        let mut h = Self::hash(v);
        loop {
            let entry = self.slots[h];
            if entry == 0 {
                if self.len >= VARIANT_RANK_MAX_DISTINCT {
                    self.overflowed = true;
                    return;
                }
                self.distinct[self.len] = v;
                self.len += 1;
                self.slots[h] = self.len as u16;
                return;
            }
            if self.distinct[(entry - 1) as usize] == v {
                return;
            }
            h = (h + 1) & (VARIANT_RANK_TABLE_SIZE - 1);
        }
    }

    /// Finalizes order-preserving ranks so `lookup(a) < lookup(b)` iff `a < b`.
    #[inline]
    pub(super) fn finalize_ranks(&mut self) {
        self.distinct[..self.len].sort_unstable();
        self.slots.fill(0);
        for (rank, &v) in self.distinct[..self.len].iter().enumerate() {
            let mut h = Self::hash(v);
            while self.slots[h] != 0 {
                h = (h + 1) & (VARIANT_RANK_TABLE_SIZE - 1);
            }
            self.slots[h] = (rank + 1) as u16;
        }
    }

    #[inline(always)]
    pub(super) fn lookup(&self, v: u64) -> u64 {
        let mut h = Self::hash(v);
        loop {
            let entry = self.slots[h];
            let idx = (entry - 1) as usize;
            if self.distinct[idx] == v {
                return idx as u64;
            }
            h = (h + 1) & (VARIANT_RANK_TABLE_SIZE - 1);
        }
    }
}
