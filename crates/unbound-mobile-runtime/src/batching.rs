//! Native zero-allocation mobile draw-list partitioning and opaque/transparent sorting (with
//! nested `SortingGroup` hierarchy).
//!
//! Replaces duplicated C# sorting loops in `AndroidEntry.cs` and `IosRenderBridge.cs` so per-frame
//! sorting executes in native Rust across both Android and iOS.

use std::cmp::Ordering;

/// Render queue threshold separating opaque (`<= 2500`) from transparent (`> 2500`) passes.
pub const OPAQUE_QUEUE_MAX: i32 = 2500;

/// Single nested `SortingGroup` level packed inline inside `DrawSortKey` (16 bytes, blittable).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SortGroupLevel {
    pub id: i32,
    pub sorting_layer: i32,
    pub sorting_order: i32,
    pub distance: f32,
}

/// Blittable per-draw sort key submitted from `Unbound.MobileHost` for native Rust sorting.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct DrawSortKey {
    pub entry_index: u32,
    pub queue: i32,
    pub sorting_layer: i32,
    pub sorting_order: i32,
    pub distance: f32,
    pub sequence: i32,
    pub group_depth: i32,
    pub _pad: i32,
    pub group0: SortGroupLevel,
    pub group1: SortGroupLevel,
}

const _: () = assert!(std::mem::size_of::<SortGroupLevel>() == 16);
const _: () = assert!(std::mem::size_of::<DrawSortKey>() == 64);

/// Compares two opaque draw keys front-to-back: `(queue ASC, distance ASC, sequence ASC)`.
#[inline]
pub fn compare_opaque(a: &DrawSortKey, b: &DrawSortKey) -> Ordering {
    a.queue
        .cmp(&b.queue)
        .then_with(|| a.distance.total_cmp(&b.distance))
        .then_with(|| a.sequence.cmp(&b.sequence))
}

/// Compares two transparent draw keys back-to-front honoring nested `SortingGroup` scopes,
/// `(sorting_layer ASC, sorting_order ASC, distance DESC, group_id ASC, queue ASC, sequence ASC)`.
#[inline]
pub fn compare_transparent(a: &DrawSortKey, b: &DrawSortKey) -> Ordering {
    let depth_a = a.group_depth.clamp(0, 2);
    let depth_b = b.group_depth.clamp(0, 2);
    let mut level = 0i32;
    loop {
        let group_a = level < depth_a;
        let group_b = level < depth_b;
        let g_a = if level == 0 { a.group0 } else { a.group1 };
        let g_b = if level == 0 { b.group0 } else { b.group1 };
        if group_a && group_b && g_a.id == g_b.id {
            level += 1;
            continue;
        }

        let layer_a = if group_a {
            g_a.sorting_layer
        } else {
            a.sorting_layer
        };
        let layer_b = if group_b {
            g_b.sorting_layer
        } else {
            b.sorting_layer
        };
        let ord = layer_a.cmp(&layer_b);
        if ord != Ordering::Equal {
            return ord;
        }

        let order_a = if group_a {
            g_a.sorting_order
        } else {
            a.sorting_order
        };
        let order_b = if group_b {
            g_b.sorting_order
        } else {
            b.sorting_order
        };
        let ord = order_a.cmp(&order_b);
        if ord != Ordering::Equal {
            return ord;
        }

        let dist_a = if group_a { g_a.distance } else { a.distance };
        let dist_b = if group_b { g_b.distance } else { b.distance };
        // Back-to-front (larger distance draws first).
        let ord = dist_b.total_cmp(&dist_a);
        if ord != Ordering::Equal {
            return ord;
        }

        // Total-order tie-breaker across both grouped and ungrouped draws (`None < Some(id)`).
        let group_key_a = group_a.then_some(g_a.id);
        let group_key_b = group_b.then_some(g_b.id);
        let ord = group_key_a.cmp(&group_key_b);
        if ord != Ordering::Equal {
            return ord;
        }

        break;
    }

    a.queue
        .cmp(&b.queue)
        .then_with(|| a.sequence.cmp(&b.sequence))
}

/// Partitions `keys` into opaque (`queue <= 2500`) and transparent (`queue > 2500`) entry-index
/// lists, sorting opaque front-to-back and transparent back-to-front directly in caller-provided
/// output slices (zero heap allocation).
///
/// `out_opaque` and `out_transparent` must each be at least `keys.len()` elements long.
/// Returns `(opaque_count, transparent_count)`.
pub fn partition_and_sort_draw_keys(
    keys: &[DrawSortKey],
    out_opaque: &mut [u32],
    out_transparent: &mut [u32],
) -> (usize, usize) {
    let mut opq_len = 0usize;
    let mut trn_len = 0usize;
    let max_opq = out_opaque.len();
    let max_trn = out_transparent.len();

    for (idx, k) in keys.iter().enumerate() {
        if k.queue <= OPAQUE_QUEUE_MAX {
            if opq_len < max_opq {
                out_opaque[opq_len] = idx as u32;
                opq_len += 1;
            }
        } else if trn_len < max_trn {
            out_transparent[trn_len] = idx as u32;
            trn_len += 1;
        }
    }

    if opq_len > 1 {
        out_opaque[..opq_len]
            .sort_unstable_by(|&ia, &ib| compare_opaque(&keys[ia as usize], &keys[ib as usize]));
    }
    if trn_len > 1 {
        out_transparent[..trn_len].sort_unstable_by(|&ia, &ib| {
            compare_transparent(&keys[ia as usize], &keys[ib as usize])
        });
    }

    // Remap internal slice indices to caller-supplied `entry_index`.
    for slot in &mut out_opaque[..opq_len] {
        *slot = keys[*slot as usize].entry_index;
    }
    for slot in &mut out_transparent[..trn_len] {
        *slot = keys[*slot as usize].entry_index;
    }

    (opq_len, trn_len)
}

/// C-ABI helper called by `unbound_android_sort_draw_keys` and `unbound_ios_sort_draw_keys`.
///
/// # Safety
/// `keys` must point to `count` valid `DrawSortKey` entries; `out_opaque` and `out_transparent`
/// must each point to writable buffers of at least `count` `u32` elements.
pub unsafe fn sort_draw_keys_ffi(
    keys: *const DrawSortKey,
    count: i32,
    out_opaque: *mut u32,
    out_opaque_count: *mut i32,
    out_transparent: *mut u32,
    out_transparent_count: *mut i32,
) {
    if !out_opaque_count.is_null() {
        unsafe { *out_opaque_count = 0 };
    }
    if !out_transparent_count.is_null() {
        unsafe { *out_transparent_count = 0 };
    }
    if keys.is_null() || out_opaque.is_null() || out_transparent.is_null() || count <= 0 {
        return;
    }
    let n = count as usize;
    let key_slice = unsafe { std::slice::from_raw_parts(keys, n) };
    let opq_slice = unsafe { std::slice::from_raw_parts_mut(out_opaque, n) };
    let trn_slice = unsafe { std::slice::from_raw_parts_mut(out_transparent, n) };
    let (opq_len, trn_len) = partition_and_sort_draw_keys(key_slice, opq_slice, trn_slice);
    if !out_opaque_count.is_null() {
        unsafe { *out_opaque_count = opq_len as i32 };
    }
    if !out_transparent_count.is_null() {
        unsafe { *out_transparent_count = trn_len as i32 };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partitions_and_sorts_opaque_front_to_back_and_transparent_back_to_front() {
        let keys = [
            DrawSortKey {
                entry_index: 10,
                queue: 2000,
                distance: 15.0,
                sequence: 0,
                ..Default::default()
            },
            DrawSortKey {
                entry_index: 11,
                queue: 3000,
                distance: 5.0,
                sequence: 1,
                ..Default::default()
            },
            DrawSortKey {
                entry_index: 12,
                queue: 2000,
                distance: 3.0,
                sequence: 2,
                ..Default::default()
            },
            DrawSortKey {
                entry_index: 13,
                queue: 3000,
                distance: 20.0,
                sequence: 3,
                ..Default::default()
            },
            DrawSortKey {
                entry_index: 14,
                queue: 2450,
                distance: 1.0,
                sequence: 4,
                ..Default::default()
            },
        ];
        let mut opq = [0u32; 5];
        let mut trn = [0u32; 5];
        let (on, tn) = partition_and_sort_draw_keys(&keys, &mut opq, &mut trn);
        assert_eq!(&opq[..on], &[12, 10, 14]);
        assert_eq!(&trn[..tn], &[13, 11]);
    }

    #[test]
    fn transparent_sort_honors_nested_sorting_groups() {
        let g_outer_a = SortGroupLevel {
            id: 1,
            sorting_layer: 0,
            sorting_order: 2,
            distance: 10.0,
        };
        let g_outer_b = SortGroupLevel {
            id: 2,
            sorting_layer: 0,
            sorting_order: 1,
            distance: 1.0,
        };
        let keys = [
            DrawSortKey {
                entry_index: 0,
                queue: 3000,
                sorting_order: 100,
                group_depth: 1,
                group0: g_outer_a,
                sequence: 0,
                ..Default::default()
            },
            DrawSortKey {
                entry_index: 1,
                queue: 3000,
                sorting_order: 5,
                group_depth: 1,
                group0: g_outer_a,
                sequence: 1,
                ..Default::default()
            },
            DrawSortKey {
                entry_index: 2,
                queue: 3000,
                sorting_order: 999,
                group_depth: 1,
                group0: g_outer_b,
                sequence: 2,
                ..Default::default()
            },
        ];
        let mut opq = [0u32; 3];
        let mut trn = [0u32; 3];
        let (on, tn) = partition_and_sort_draw_keys(&keys, &mut opq, &mut trn);
        assert_eq!(on, 0);
        // Group B (order 1) renders before Group A (order 2); inside Group A, order 5 < order 100.
        assert_eq!(&trn[..tn], &[2, 1, 0]);
    }

    #[test]
    fn transparent_sort_preserves_total_order_across_mixed_grouped_ties_and_clamps_depth() {
        let g1 = SortGroupLevel {
            id: 1,
            sorting_layer: 0,
            sorting_order: 0,
            distance: 5.0,
        };
        let g2 = SortGroupLevel {
            id: 2,
            sorting_layer: 0,
            sorting_order: 0,
            distance: 5.0,
        };
        let a = DrawSortKey {
            entry_index: 0,
            queue: 3000,
            distance: 5.0,
            group_depth: 99, // out-of-range depth must clamp to 2 without hanging
            group0: g1,
            group1: g1,
            sequence: 2,
            ..Default::default()
        };
        let b = DrawSortKey {
            entry_index: 1,
            queue: 3000,
            distance: 5.0,
            group_depth: 0,
            sequence: 1,
            ..Default::default()
        };
        let c = DrawSortKey {
            entry_index: 2,
            queue: 3000,
            distance: 5.0,
            group_depth: 1,
            group0: g2,
            sequence: 0,
            ..Default::default()
        };
        let items = [a, b, c];
        // Verify antisymmetry & transitivity across all triples.
        for x in &items {
            for y in &items {
                assert_eq!(
                    compare_transparent(x, y),
                    compare_transparent(y, x).reverse()
                );
                for z in &items {
                    if compare_transparent(x, y) == Ordering::Less
                        && compare_transparent(y, z) == Ordering::Less
                    {
                        assert_eq!(compare_transparent(x, z), Ordering::Less);
                    }
                }
            }
        }
        // Ungrouped (None) < G1 (Some(1)) < G2 (Some(2)).
        let mut opq = [0u32; 3];
        let mut trn = [0u32; 3];
        let (on, tn) = partition_and_sort_draw_keys(&items, &mut opq, &mut trn);
        assert_eq!(on, 0);
        assert_eq!(&trn[..tn], &[1, 0, 2]);
    }
}
