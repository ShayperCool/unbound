use super::encode::quantize_opaque_distance;
use super::types::{
    NativeSortKey, SORT_CRITERIA_BACK_TO_FRONT, SORT_CRITERIA_OPTIMIZE_STATE_CHANGES,
    SORT_CRITERIA_QUANTIZED_FRONT_TO_BACK, SORT_CRITERIA_RENDER_QUEUE,
    SORT_CRITERIA_RENDERER_PRIORITY, SORT_CRITERIA_SORTING_LAYER, SORT_KEY_FLAG_GRAB_PASS,
    SORT_MODE_BUILTIN_NO_DISTANCE_SORT,
};
use crate::light_indexing::cmp_f32_csharp;
use crate::render_world::NativeSortLevel;
use std::cmp::Ordering;

// ---------------------------------------------------------------------------
// Unified Rust sorter (replaces duplicated C# IntroSort / Key structs)
// ---------------------------------------------------------------------------

/// Transparent order matching `FrameBuilder.CompareTransparent`:
/// `SortingGroup` hierarchy outermost-first -> `SortingLayer` -> `SortingOrder` ->
/// (`Queue` when neither side is grouped at this level) -> `Distance` descending ->
/// (`Group.Id` when both sides are grouped, ungrouped before grouped when only one side is
/// grouped so `SortingGroup` stays atomic and strict weak ordering holds, or signed `Renderer`
/// instance ID ascending when neither side is grouped) -> `Sequence` ascending.
///
/// Unity's documentation leaves tie-breaking between equal-distance transparent renderers
/// unspecified; ordering equal-distance ungrouped ties by ascending renderer instance ID gives
/// deterministic overlap order without breaking strict weak ordering.
#[inline]
pub(crate) fn compare_transparent(
    a: &NativeSortKey,
    b: &NativeSortKey,
    group_levels: &[NativeSortLevel],
) -> Ordering {
    let depth_a = a.group_level_count as usize;
    let depth_b = b.group_level_count as usize;
    let base_a = a.group_level_start as usize;
    let base_b = b.group_level_start as usize;
    let mut level = 0usize;
    loop {
        let group_a = level < depth_a && base_a + level < group_levels.len();
        let group_b = level < depth_b && base_b + level < group_levels.len();
        if group_a && group_b {
            let la = &group_levels[base_a + level];
            let lb = &group_levels[base_b + level];
            if la.id == lb.id {
                level += 1;
                continue;
            }
            let c = la.sorting_layer.cmp(&lb.sorting_layer);
            if c != Ordering::Equal {
                return c;
            }
            let c = la.sorting_order.cmp(&lb.sorting_order);
            if c != Ordering::Equal {
                return c;
            }
            let c = cmp_f32_csharp(lb.distance, la.distance);
            if c != Ordering::Equal {
                return c;
            }
            return la.id.cmp(&lb.id);
        }
        let layer_a = if group_a {
            group_levels[base_a + level].sorting_layer
        } else {
            a.sorting_layer
        };
        let layer_b = if group_b {
            group_levels[base_b + level].sorting_layer
        } else {
            b.sorting_layer
        };
        let c = layer_a.cmp(&layer_b);
        if c != Ordering::Equal {
            return c;
        }
        let order_a = if group_a {
            group_levels[base_a + level].sorting_order
        } else {
            a.sorting_order
        };
        let order_b = if group_b {
            group_levels[base_b + level].sorting_order
        } else {
            b.sorting_order
        };
        let c = order_a.cmp(&order_b);
        if c != Ordering::Equal {
            return c;
        }
        if !group_a && !group_b {
            let c = a.queue.cmp(&b.queue);
            if c != Ordering::Equal {
                return c;
            }
        }
        let dist_a = if group_a {
            group_levels[base_a + level].distance
        } else {
            a.distance
        };
        let dist_b = if group_b {
            group_levels[base_b + level].distance
        } else {
            b.distance
        };
        let c = cmp_f32_csharp(dist_b, dist_a);
        if c != Ordering::Equal {
            return c;
        }
        if group_a != group_b {
            return group_a.cmp(&group_b);
        }
        let c = a.renderer_instance_id.cmp(&b.renderer_instance_id);
        if c != Ordering::Equal {
            return c;
        }
        return a.sequence.cmp(&b.sequence);
    }
}

/// Full Unity `SortingCriteria` comparator matching `FrameBuilder.CompareForList` bit-for-bit.
#[inline]
pub(crate) fn compare_for_list(
    a: &NativeSortKey,
    b: &NativeSortKey,
    criteria: u32,
    group_levels: &[NativeSortLevel],
) -> Ordering {
    let layer = (criteria & SORT_CRITERIA_SORTING_LAYER) != 0;
    let queue = (criteria & SORT_CRITERIA_RENDER_QUEUE) != 0;
    let back_to_front = (criteria & SORT_CRITERIA_BACK_TO_FRONT) != 0;
    let priority = (criteria & SORT_CRITERIA_RENDERER_PRIORITY) != 0;
    if back_to_front && layer && queue && !priority {
        return compare_transparent(a, b, group_levels);
    }
    if layer {
        let c = a.sorting_layer.cmp(&b.sorting_layer);
        if c != Ordering::Equal {
            return c;
        }
        let c = a.sorting_order.cmp(&b.sorting_order);
        if c != Ordering::Equal {
            return c;
        }
    }
    if priority {
        let c = a.renderer_priority.cmp(&b.renderer_priority);
        if c != Ordering::Equal {
            return c;
        }
    }
    if queue {
        let c = a.queue.cmp(&b.queue);
        if c != Ordering::Equal {
            return c;
        }
    }
    if back_to_front {
        let c = cmp_f32_csharp(b.distance, a.distance);
        if c != Ordering::Equal {
            return c;
        }
    } else if (criteria & SORT_CRITERIA_OPTIMIZE_STATE_CHANGES) != 0 {
        if (criteria & SORT_CRITERIA_QUANTIZED_FRONT_TO_BACK) != 0 {
            let c = (a.queue_dist as u32).cmp(&(b.queue_dist as u32));
            if c != Ordering::Equal {
                return c;
            }
        }
        let c = a
            .shader_id
            .cmp(&b.shader_id)
            .then_with(|| a.variant_key.cmp(&b.variant_key))
            .then_with(|| a.state_mat.cmp(&b.state_mat))
            .then_with(|| a.mesh.cmp(&b.mesh))
            .then_with(|| a.submesh_or_index_start.cmp(&b.submesh_or_index_start));
        if c != Ordering::Equal {
            return c;
        }
    } else if (criteria & SORT_CRITERIA_QUANTIZED_FRONT_TO_BACK) != 0 {
        let c = cmp_f32_csharp(a.distance, b.distance);
        if c != Ordering::Equal {
            return c;
        }
    }
    a.sequence.cmp(&b.sequence)
}

/// Built-in opaque comparator matching Unity 6000.0.71f1's opaque draw ordering:
/// `SortingGroup` hierarchy outermost-first -> `SortingLayer` -> `SortingOrder` ->
/// `Queue` -> non-`GrabPass` before `GrabPass` -> `[quantized distance asc unless NoDistanceSort]`
/// -> shader/material state -> `[exact distance asc unless NoDistanceSort]` -> mesh/submesh ->
/// sequence. Measured on Unity 6000.0.71f1 for both `Geometry` and `AlphaTest` queues and both
/// `MeshRenderer` and `SpriteRenderer`: `SortingGroup`, `sortingLayer`, and `sortingOrder`
/// precede `renderQueue`, `GrabPass`, and `FrontToBack` distance, while `rendererPriority` is
/// unused in the Built-in RP.
#[inline]
pub(super) fn compare_builtin_camera_opaque(
    a: &NativeSortKey,
    b: &NativeSortKey,
    no_dist: bool,
    group_levels: &[NativeSortLevel],
) -> Ordering {
    let depth_a = a.group_level_count as usize;
    let depth_b = b.group_level_count as usize;
    let base_a = a.group_level_start as usize;
    let base_b = b.group_level_start as usize;
    let mut level = 0usize;
    loop {
        let group_a = level < depth_a && base_a + level < group_levels.len();
        let group_b = level < depth_b && base_b + level < group_levels.len();
        if group_a && group_b {
            let la = &group_levels[base_a + level];
            let lb = &group_levels[base_b + level];
            if la.id == lb.id {
                level += 1;
                continue;
            }
            let c = la.sorting_layer.cmp(&lb.sorting_layer);
            if c != Ordering::Equal {
                return c;
            }
            let c = la.sorting_order.cmp(&lb.sorting_order);
            if c != Ordering::Equal {
                return c;
            }
            if !no_dist {
                let c = cmp_f32_csharp(la.distance, lb.distance);
                if c != Ordering::Equal {
                    return c;
                }
            }
            return la.id.cmp(&lb.id);
        }
        let layer_a = if group_a {
            group_levels[base_a + level].sorting_layer
        } else {
            a.sorting_layer
        };
        let layer_b = if group_b {
            group_levels[base_b + level].sorting_layer
        } else {
            b.sorting_layer
        };
        let c = layer_a.cmp(&layer_b);
        if c != Ordering::Equal {
            return c;
        }
        let order_a = if group_a {
            group_levels[base_a + level].sorting_order
        } else {
            a.sorting_order
        };
        let order_b = if group_b {
            group_levels[base_b + level].sorting_order
        } else {
            b.sorting_order
        };
        let c = order_a.cmp(&order_b);
        if c != Ordering::Equal {
            return c;
        }
        if group_a || group_b {
            if !no_dist {
                let dist_a = if group_a {
                    group_levels[base_a + level].distance
                } else {
                    a.distance
                };
                let dist_b = if group_b {
                    group_levels[base_b + level].distance
                } else {
                    b.distance
                };
                let c = cmp_f32_csharp(dist_a, dist_b);
                if c != Ordering::Equal {
                    return c;
                }
            }
            // Keep each SortingGroup contiguous and preserve strict weak ordering across
            // equal-(layer, order[, dist]) ungrouped draws and distinct groups (where two
            // groups tie-break by `id`).
            return group_a.cmp(&group_b);
        }
        break;
    }

    let c = a.queue.cmp(&b.queue);
    if c != Ordering::Equal {
        return c;
    }
    let a_grab = (a.sort_flags & SORT_KEY_FLAG_GRAB_PASS) != 0;
    let b_grab = (b.sort_flags & SORT_KEY_FLAG_GRAB_PASS) != 0;
    if a_grab != b_grab {
        return if a_grab {
            Ordering::Greater
        } else {
            Ordering::Less
        };
    }
    if !no_dist {
        let c = quantize_opaque_distance(a.distance).cmp(&quantize_opaque_distance(b.distance));
        if c != Ordering::Equal {
            return c;
        }
    }
    let c = a
        .shader_id
        .cmp(&b.shader_id)
        .then_with(|| (a.state_mat as u32).cmp(&(b.state_mat as u32)));
    if c != Ordering::Equal {
        return c;
    }
    if !no_dist {
        let c = cmp_f32_csharp(a.distance, b.distance);
        if c != Ordering::Equal {
            return c;
        }
    }
    a.mesh
        .cmp(&b.mesh)
        .then_with(|| a.submesh_or_index_start.cmp(&b.submesh_or_index_start))
        .then_with(|| a.sequence.cmp(&b.sequence))
}

/// Built-in camera comparator matching `FrameBuilder.SortForCamera`:
/// opaque (`queue <= 2500`) before transparent (`queue > 2500`);
/// opaque by `SortingGroup / sortingLayer / sortingOrder asc -> queue asc -> grab-pass asc ->
/// [quantized distance asc unless SORT_MODE_BUILTIN_NO_DISTANCE_SORT] -> shader/material state asc ->
/// [exact distance asc unless SORT_MODE_BUILTIN_NO_DISTANCE_SORT] -> mesh/submesh asc -> sequence asc`;
/// transparent by `compare_transparent`.
#[inline]
pub(crate) fn compare_builtin_camera(
    a: &NativeSortKey,
    b: &NativeSortKey,
    criteria: u32,
    group_levels: &[NativeSortLevel],
) -> Ordering {
    let a_trans = a.queue > 2500;
    let b_trans = b.queue > 2500;
    if a_trans != b_trans {
        return if a_trans {
            Ordering::Greater
        } else {
            Ordering::Less
        };
    }
    if !a_trans {
        let no_dist = (criteria & SORT_MODE_BUILTIN_NO_DISTANCE_SORT) != 0;
        return compare_builtin_camera_opaque(a, b, no_dist, group_levels);
    }
    compare_transparent(a, b, group_levels)
}

/// Deterministic zero-allocation introsort matching .NET's `Array.Sort` (`IntrospectiveSort`)
/// tie-breaking and staying strictly in-bounds even on non-transitive comparators.
pub(super) fn introsort_by<T: Copy, F: Fn(&T, &T) -> Ordering>(slice: &mut [T], cmp: &F) {
    let n = slice.len();
    if n <= 1 {
        return;
    }
    let depth_limit = 2 * ((usize::BITS - n.leading_zeros()) as usize);
    introsort_core(slice, cmp, depth_limit);
}

fn introsort_core<T: Copy, F: Fn(&T, &T) -> Ordering>(
    mut slice: &mut [T],
    cmp: &F,
    mut depth_limit: usize,
) {
    while slice.len() > 16 {
        if depth_limit == 0 {
            heapsort_by(slice, cmp);
            return;
        }
        depth_limit -= 1;
        let p = partition_by(slice, cmp);
        let right_len = slice.len() - p - 1;
        if p < right_len {
            let (left, rest) = slice.split_at_mut(p);
            introsort_core(left, cmp, depth_limit);
            slice = &mut rest[1..];
        } else {
            let (left, rest) = slice.split_at_mut(p);
            introsort_core(&mut rest[1..], cmp, depth_limit);
            slice = left;
        }
    }
    insertion_sort_by(slice, cmp);
}

fn partition_by<T: Copy, F: Fn(&T, &T) -> Ordering>(slice: &mut [T], cmp: &F) -> usize {
    let hi = slice.len() - 1;
    let mid = hi >> 1;
    if cmp(&slice[mid], &slice[0]) == Ordering::Less {
        slice.swap(0, mid);
    }
    if cmp(&slice[hi], &slice[0]) == Ordering::Less {
        slice.swap(0, hi);
    }
    if cmp(&slice[hi], &slice[mid]) == Ordering::Less {
        slice.swap(mid, hi);
    }
    let pivot = slice[mid];
    let mut right = hi - 1;
    slice.swap(mid, right);
    let mut left = 0usize;
    while left < right {
        while {
            left += 1;
            left < hi - 1 && cmp(&slice[left], &pivot) == Ordering::Less
        } {}
        while {
            right -= 1;
            right > 0 && cmp(&pivot, &slice[right]) == Ordering::Less
        } {}
        if left >= right {
            break;
        }
        slice.swap(left, right);
    }
    if left != hi - 1 {
        slice.swap(left, hi - 1);
    }
    left
}

fn insertion_sort_by<T: Copy, F: Fn(&T, &T) -> Ordering>(slice: &mut [T], cmp: &F) {
    for i in 1..slice.len() {
        let t = slice[i];
        let mut j = i;
        while j > 0 && cmp(&t, &slice[j - 1]) == Ordering::Less {
            slice[j] = slice[j - 1];
            j -= 1;
        }
        slice[j] = t;
    }
}

fn heapsort_by<T: Copy, F: Fn(&T, &T) -> Ordering>(slice: &mut [T], cmp: &F) {
    let n = slice.len();
    for i in (0..(n >> 1)).rev() {
        down_heap_by(slice, cmp, i, n);
    }
    for i in (1..n).rev() {
        slice.swap(0, i);
        down_heap_by(slice, cmp, 0, i);
    }
}

fn down_heap_by<T: Copy, F: Fn(&T, &T) -> Ordering>(
    slice: &mut [T],
    cmp: &F,
    mut i: usize,
    n: usize,
) {
    let d = slice[i];
    let half = n >> 1;
    while i < half {
        let mut child = (i << 1) + 1;
        if child + 1 < n && cmp(&slice[child], &slice[child + 1]) == Ordering::Less {
            child += 1;
        }
        if cmp(&d, &slice[child]) != Ordering::Less {
            break;
        }
        slice[i] = slice[child];
        i = child;
    }
    slice[i] = d;
}
