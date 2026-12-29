use super::emit::emit_sorted_segments;
use super::encode::quantize_opaque_distance;
use super::table::DrawTable;
use super::types::{
    BUILTIN_SLOT_MASK, DRAW_SLOT_FALLBACK, DRAW_SLOT_NATIVE, DRAW_SLOT_SKIP,
    ENTRY_FLAG_HAS_GRAB_PASS, MAX_DRAW_TABLES, NativeShadowEmitParams, NativeShadowEmitResult,
    NativeSortKey, NativeVisibleEmitParams, SORT_CRITERIA_BACK_TO_FRONT, SORT_KEY_FLAG_GRAB_PASS,
    SORT_MODE_BUILTIN_CAMERA,
};
use crate::bvh::is_empty_extents;
use crate::culling::{self, PlaneSet, ShadowSplitCullParams};
use crate::render_world::{
    NativeSortLevel, RENDERER_FLAG_ALIVE, RENDERER_FLAG_BOUNDS_DIRTY, RENDERER_FLAG_MOTION_OBJECT,
    RENDERER_FLAG_TRUSTS_BOUNDS, RenderWorld, SHADOW_CASTING_SHADOWS_ONLY,
};

/// Culls one shadow split, refreshes cached `TransformWorld` matrices, collects native sort keys,
/// and when pure-native immediately sorts, coalesces, and encodes (or direct-submits) binary
/// `GfxStream` commands.
pub unsafe fn cull_and_emit_shadow_split(
    rw: &mut RenderWorld,
    table_id: u32,
    cull_params: &ShadowSplitCullParams,
    emit_params: &NativeShadowEmitParams,
) -> NativeShadowEmitResult {
    let mut out = NativeShadowEmitResult {
        next_sequence: emit_params.sequence_start,
        ..Default::default()
    };

    let t_idx = (table_id as usize).min(MAX_DRAW_TABLES - 1);
    if t_idx >= rw.draw_tables.len() {
        rw.draw_tables.resize_with(t_idx + 1, DrawTable::default);
    }

    let live_cap = rw.renderers.flags.len().max(1);
    let (mut vis, mut new_vis) = {
        let dt = &mut rw.draw_tables[t_idx];
        (
            std::mem::take(&mut dt.vis_scratch),
            std::mem::take(&mut dt.new_vis_scratch),
        )
    };
    if vis.len() < live_cap {
        vis.resize(live_cap, 0);
    }
    if new_vis.len() < live_cap {
        new_vis.resize(live_cap, 0);
    }

    let counts = culling::cull_shadow_split(rw, cull_params, &mut vis, &mut new_vis);

    let vis_count = counts.visible_count as usize;
    let new_count = counts.newly_visible_count as usize;
    {
        let dt = &mut rw.draw_tables[t_idx];
        dt.vis_scratch = vis;
        dt.new_vis_scratch = new_vis;

        out.vis_count = vis_count as u32;
        out.newly_visible_count = new_count as u32;
        out.vis_ptr = dt.vis_scratch.as_ptr();
        out.newly_visible_ptr = dt.new_vis_scratch.as_ptr();

        dt.uncached_scratch.clear();
        dt.fallback_scratch.clear();
        dt.sort_keys.clear();
        dt.fallback_group_levels.clear();
    }

    // When any renderer became newly visible, caller must deliver `OnBecameVisible` callbacks
    // before reading transforms/materials (callbacks may mutate transforms or trigger nested renders).
    if new_count > 0 || vis_count == 0 {
        return out;
    }

    let stamp = emit_params.stamp;
    let range_low = emit_params.range_low;
    let range_high = emit_params.range_high;
    let use_queue = emit_params.use_queue != 0;
    let all_sort_layers = emit_params.all_sorting_layers != 0;
    let sort_layer_min = emit_params.sorting_layer_min as i32;
    let sort_layer_max = emit_params.sorting_layer_max as i32;
    let transform_measured = cull_params.transform_measured != 0;
    let seq_base = emit_params.sequence_start;
    const SLOT_SEQ_STRIDE: i64 = 1 << 16;
    const ZERO_DIST_KEY: u32 = 0x8000_0000;

    if !all_sort_layers && !rw.sorting_groups.is_empty() {
        rw.sorting_groups
            .prepare_for_camera([0.0; 3], [0.0, 0.0, 1.0], 0, transform_measured);
    }

    {
        let renderers = &rw.renderers;
        let sorting_groups = &rw.sorting_groups;
        let dt = &mut rw.draw_tables[t_idx];
        dt.sort_keys.reserve(vis_count);

        for idx in 0..vis_count {
            let slot = dt.vis_scratch[idx] as usize;
            if !all_sort_layers && slot < renderers.sorting_layer_values.len() {
                let own_layer = renderers.sorting_layer_values[slot] as i32;
                let gslot = renderers
                    .sorting_group_slots
                    .get(slot)
                    .copied()
                    .unwrap_or(-1);
                let eff_layer = sorting_groups.outermost_layer_value(gslot, own_layer);
                if eff_layer < sort_layer_min || eff_layer > sort_layer_max {
                    continue;
                }
            }
            if slot >= dt.slots.len() || dt.slots[slot].stamp != stamp {
                dt.uncached_scratch.push(slot as u32);
                continue;
            }
            match dt.slots[slot].kind {
                DRAW_SLOT_NATIVE => {
                    // SAFETY: `refresh_slot_transform` validates header released/count/alive flags.
                    if !unsafe { dt.refresh_slot_transform(slot, transform_measured) } {
                        dt.uncached_scratch.push(slot as u32);
                        continue;
                    }
                    let meta = dt.slots[slot];
                    let start = meta.first_entry as usize;
                    let end = start + meta.entry_count as usize;
                    let slot_seq = seq_base + (idx as i64) * SLOT_SEQ_STRIDE;
                    let mut entry_seq = 0i64;
                    for di in start..end {
                        let e = &dt.entries[di];
                        if e.queue >= range_low && e.queue <= range_high {
                            let seq = slot_seq + entry_seq;
                            entry_seq += 1;
                            let qk = if use_queue { e.queue_key } else { 0x8000_0000 };
                            dt.sort_keys.push(NativeSortKey {
                                high_key: e.high_key,
                                queue_dist: ((qk as u64) << 32) | (ZERO_DIST_KEY as u64),
                                variant_key: e.variant_key,
                                state_mat: e.state_mat,
                                mesh: e.mesh_handle,
                                sequence: seq,
                                shader_id: e.shader_id_key,
                                submesh_or_index_start: e.submesh_or_index_start,
                                index: di as i32,
                                renderer_priority: e.renderer_priority,
                                distance: 0.0,
                                group_level_start: 0,
                                queue: e.queue,
                                sorting_layer: e.sorting_layer,
                                sorting_order: e.sorting_order,
                                group_level_count: 0,
                                sort_flags: if (e.flags & ENTRY_FLAG_HAS_GRAB_PASS) != 0 {
                                    SORT_KEY_FLAG_GRAB_PASS
                                } else {
                                    0
                                },
                                renderer_instance_id: e.renderer_instance_id,
                                _pad0: 0,
                            });
                        }
                    }
                }
                DRAW_SLOT_SKIP => {}
                DRAW_SLOT_FALLBACK => {
                    let meta = dt.slots[slot];
                    if meta.model_version == 0
                        || ((meta.model_slot as i32) - 1 <= range_high
                            && (meta.model_version - 1) >= range_low)
                    {
                        dt.fallback_scratch.push(slot as u32);
                    }
                }
                _ => {
                    dt.uncached_scratch.push(slot as u32);
                }
            }
        }

        out.uncached_count = dt.uncached_scratch.len() as u32;
        out.uncached_ptr = dt.uncached_scratch.as_ptr();
        out.fallback_count = dt.fallback_scratch.len() as u32;
        out.fallback_ptr = dt.fallback_scratch.as_ptr();
        out.native_key_count = dt.sort_keys.len() as u32;
        out.next_sequence = seq_base + (vis_count as i64) * SLOT_SEQ_STRIDE;
    }

    if emit_params.can_direct_emit != 0
        && rw.draw_tables[t_idx].uncached_scratch.is_empty()
        && rw.draw_tables[t_idx].fallback_scratch.is_empty()
    {
        let next_seq = out.next_sequence;
        emit_sorted_segments(rw, t_idx, emit_params, next_seq, &mut out);
    }

    out
}

/// Filters camera-visible `RenderWorld` slots for a non-shadow 3D or Built-in RP pass, refreshes
/// moving `TransformWorld` matrices, evaluates `SortingGroup` hierarchies, computes exact and
/// quantized distances under `TransparencySortMode`, collects native sort keys, and when
/// pure-native immediately sorts, coalesces, and encodes (or direct-submits) binary `GfxStream`
/// commands.
pub unsafe fn collect_and_emit_visible(
    rw: &mut RenderWorld,
    table_id: u32,
    visible_slots: &[u32],
    params: &NativeVisibleEmitParams,
) -> NativeShadowEmitResult {
    let mut out = NativeShadowEmitResult {
        next_sequence: params.sequence_start,
        ..Default::default()
    };

    let t_idx = (table_id as usize).min(MAX_DRAW_TABLES - 1);
    if t_idx >= rw.draw_tables.len() {
        rw.draw_tables.resize_with(t_idx + 1, DrawTable::default);
    }

    let transform_measured = params.transform_measured != 0;
    let bounds_measured = params.bounds_measured != 0;
    let axis_mode = params.distance_axis_mode;
    let cam_pos = params.cam_pos;
    let cam_axis = params.cam_axis;

    // Prepare active `SortingGroup` world positions, distances, and outermost-first chains once.
    if !rw.sorting_groups.is_empty() {
        rw.sorting_groups
            .prepare_for_camera(cam_pos, cam_axis, axis_mode, transform_measured);
    }

    let stamp = params.stamp;
    let layer_mask = params.layer_mask;
    let rlm_mask = params.rendering_layer_mask;
    let exclude_motion = params.exclude_motion_object != 0;
    let range_low = params.range_low;
    let range_high = params.range_high;
    let criteria = params.sorting_criteria;
    let use_queue = params.use_queue != 0;
    let use_ftb = params.use_front_to_back != 0;
    let use_btf = (criteria & SORT_CRITERIA_BACK_TO_FRONT) != 0;
    let is_builtin_sort = (criteria & SORT_MODE_BUILTIN_CAMERA) != 0;
    let need_distance = use_ftb || use_btf || is_builtin_sort;
    let all_sort_layers = params.all_sorting_layers != 0;
    let sort_layer_min = params.sorting_layer_min as i32;
    let sort_layer_max = params.sorting_layer_max as i32;
    let strip_bits = params.strip_slot_bits != 0;
    let include_shadows_only = params.include_shadows_only != 0;
    let cull_planes = if params.cull_plane_count > 0 && !params.cull_planes.is_null() {
        let count = (params.cull_plane_count as usize).min(10);
        // SAFETY: caller provides at least `cull_plane_count` valid `NativePlane`s.
        let slice = unsafe { std::slice::from_raw_parts(params.cull_planes, count) };
        Some(PlaneSet::<10>::from_planes(slice))
    } else {
        None
    };
    let seq_base = params.sequence_start;
    const SLOT_SEQ_STRIDE: i64 = 1 << 16;
    const ZERO_DIST_KEY: u32 = 0x8000_0000;

    {
        let renderers = &mut rw.renderers;
        let sorting_groups = &rw.sorting_groups;
        let dt = &mut rw.draw_tables[t_idx];
        dt.uncached_scratch.clear();
        dt.fallback_scratch.clear();
        dt.sort_keys.clear();
        dt.sort_keys.reserve(visible_slots.len());
        dt.fallback_group_levels.clear();

        let r_len = renderers.flags.len();
        let has_groups = !sorting_groups.is_empty();
        let check_shadows_only = renderers.has_shadows_only;
        let check_layer = layer_mask != u32::MAX;
        let check_rlm = rlm_mask != u32::MAX || renderers.has_zero_rendering_layer;

        for (vis_idx, &raw) in visible_slots.iter().enumerate() {
            let raw_slot = if strip_bits {
                raw & BUILTIN_SLOT_MASK
            } else {
                raw
            };
            let slot = raw_slot as usize;
            if slot >= r_len {
                continue;
            }
            let flags = renderers.flags[slot];
            if (flags & RENDERER_FLAG_ALIVE) == 0 {
                continue;
            }
            if check_shadows_only
                && !include_shadows_only
                && renderers.shadow_modes[slot] == SHADOW_CASTING_SHADOWS_ONLY
            {
                continue;
            }
            if check_layer && (layer_mask & (1u32 << (renderers.layers[slot] & 31))) == 0 {
                continue;
            }
            if check_rlm && (rlm_mask & renderers.rendering_layer_masks[slot]) == 0 {
                continue;
            }
            if exclude_motion && (flags & RENDERER_FLAG_MOTION_OBJECT) != 0 {
                continue;
            }
            if let Some(ref planes) = cull_planes {
                if (flags & RENDERER_FLAG_TRUSTS_BOUNDS) != 0 {
                    let (c, e) = if (flags & RENDERER_FLAG_BOUNDS_DIRTY) != 0 {
                        renderers
                            .get_world_bounds(raw_slot, transform_measured, bounds_measured)
                            .unwrap_or((
                                [
                                    renderers.world_cx[slot],
                                    renderers.world_cy[slot],
                                    renderers.world_cz[slot],
                                ],
                                [
                                    renderers.world_ex[slot],
                                    renderers.world_ey[slot],
                                    renderers.world_ez[slot],
                                ],
                            ))
                    } else {
                        (
                            [
                                renderers.world_cx[slot],
                                renderers.world_cy[slot],
                                renderers.world_cz[slot],
                            ],
                            [
                                renderers.world_ex[slot],
                                renderers.world_ey[slot],
                                renderers.world_ez[slot],
                            ],
                        )
                    };
                    if !is_empty_extents(e[0], e[1], e[2])
                        && !planes.inside_plus_scalar(c[0], c[1], c[2], e[0], e[1], e[2])
                    {
                        continue;
                    }
                }
            }
            let gslot = if has_groups {
                renderers
                    .sorting_group_slots
                    .get(slot)
                    .copied()
                    .unwrap_or(-1)
            } else {
                -1
            };
            if !all_sort_layers {
                let own_layer = renderers.sorting_layer_values[slot] as i32;
                let eff_layer = sorting_groups.outermost_layer_value(gslot, own_layer);
                if eff_layer < sort_layer_min || eff_layer > sort_layer_max {
                    continue;
                }
            }
            if slot >= dt.slots.len() || dt.slots[slot].stamp != stamp {
                dt.uncached_scratch.push(raw_slot);
                continue;
            }
            match dt.slots[slot].kind {
                DRAW_SLOT_NATIVE => {
                    // SAFETY: `refresh_slot_transform` validates header released/count/alive flags.
                    if !unsafe { dt.refresh_slot_transform(slot, transform_measured) } {
                        dt.uncached_scratch.push(raw_slot);
                        continue;
                    }
                    let (exact_dist, dist_key) = if need_distance {
                        let center = if (flags & RENDERER_FLAG_BOUNDS_DIRTY) != 0 {
                            renderers
                                .get_world_bounds(raw_slot, transform_measured, bounds_measured)
                                .map_or(
                                    [
                                        renderers.world_cx[slot],
                                        renderers.world_cy[slot],
                                        renderers.world_cz[slot],
                                    ],
                                    |(c, _)| c,
                                )
                        } else {
                            [
                                renderers.world_cx[slot],
                                renderers.world_cy[slot],
                                renderers.world_cz[slot],
                            ]
                        };
                        let dx = center[0] - cam_pos[0];
                        let dy = center[1] - cam_pos[1];
                        let dz = center[2] - cam_pos[2];
                        let dist = if axis_mode != 0 {
                            dx * cam_axis[0] + dy * cam_axis[1] + dz * cam_axis[2]
                        } else {
                            dx * dx + dy * dy + dz * dz
                        };
                        let dk = if use_ftb {
                            (quantize_opaque_distance(dist) as u32) ^ 0x8000_0000
                        } else {
                            ZERO_DIST_KEY
                        };
                        (dist, dk)
                    } else {
                        (0.0, ZERO_DIST_KEY)
                    };
                    let (gl_start, gl_count) = if has_groups && gslot >= 0 {
                        sorting_groups.level_range(gslot)
                    } else {
                        (0, 0)
                    };
                    let meta = dt.slots[slot];
                    let start = meta.first_entry as usize;
                    let end = start + meta.entry_count as usize;
                    let slot_seq = seq_base + (vis_idx as i64) * SLOT_SEQ_STRIDE;
                    let mut entry_seq = 0i64;
                    for di in start..end {
                        let e = &dt.entries[di];
                        if e.queue >= range_low && e.queue <= range_high {
                            let seq = slot_seq + entry_seq;
                            entry_seq += 1;
                            let qk = if use_queue { e.queue_key } else { 0x8000_0000 };
                            dt.sort_keys.push(NativeSortKey {
                                high_key: e.high_key,
                                queue_dist: ((qk as u64) << 32) | (dist_key as u64),
                                variant_key: e.variant_key,
                                state_mat: e.state_mat,
                                mesh: e.mesh_handle,
                                sequence: seq,
                                shader_id: e.shader_id_key,
                                submesh_or_index_start: e.submesh_or_index_start,
                                index: di as i32,
                                renderer_priority: e.renderer_priority,
                                distance: exact_dist,
                                group_level_start: gl_start,
                                queue: e.queue,
                                sorting_layer: e.sorting_layer,
                                sorting_order: e.sorting_order,
                                group_level_count: gl_count,
                                sort_flags: if (e.flags & ENTRY_FLAG_HAS_GRAB_PASS) != 0 {
                                    SORT_KEY_FLAG_GRAB_PASS
                                } else {
                                    0
                                },
                                renderer_instance_id: e.renderer_instance_id,
                                _pad0: 0,
                            });
                        }
                    }
                }
                DRAW_SLOT_SKIP => {}
                DRAW_SLOT_FALLBACK => {
                    let meta = dt.slots[slot];
                    if meta.model_version == 0
                        || ((meta.model_slot as i32) - 1 <= range_high
                            && (meta.model_version - 1) >= range_low)
                    {
                        dt.fallback_scratch.push(raw_slot);
                    }
                }
                _ => {
                    dt.uncached_scratch.push(raw_slot);
                }
            }
        }

        out.vis_count = visible_slots.len() as u32;
        out.uncached_count = dt.uncached_scratch.len() as u32;
        out.uncached_ptr = dt.uncached_scratch.as_ptr();
        out.fallback_count = dt.fallback_scratch.len() as u32;
        out.fallback_ptr = dt.fallback_scratch.as_ptr();
        out.native_key_count = dt.sort_keys.len() as u32;
        out.next_sequence = seq_base + (visible_slots.len() as i64) * SLOT_SEQ_STRIDE;
    }

    if params.can_direct_emit != 0
        && rw.draw_tables[t_idx].uncached_scratch.is_empty()
        && rw.draw_tables[t_idx].fallback_scratch.is_empty()
    {
        let next_seq = out.next_sequence;
        let emit_params = NativeShadowEmitParams {
            sequence_start: next_seq,
            stamp: params.stamp,
            range_low: params.range_low,
            range_high: params.range_high,
            sorting_criteria: params.sorting_criteria,
            per_object_data: params.per_object_data,
            global_keyword_bits: params.global_keyword_bits,
            default_rendering_layer_mask: params.default_rendering_layer_mask,
            rendering_layer_str_id: params.rendering_layer_str_id,
            use_queue: params.use_queue,
            optimize_state: params.optimize_state,
            allow_auto_instancing: params.allow_auto_instancing,
            srp_batcher_set_pass: params.srp_batcher_set_pass,
            can_direct_emit: params.can_direct_emit,
            pass_mode: params.pass_mode,
            direct_submit: params.direct_submit,
            all_sorting_layers: params.all_sorting_layers,
            sorting_layer_min: params.sorting_layer_min,
            sorting_layer_max: params.sorting_layer_max,
            is_shadows: if include_shadows_only { 1 } else { 0 },
            has_scissor: params.has_scissor,
            _pad0: [0; 2],
            scissor: params.scissor,
        };
        emit_sorted_segments(rw, t_idx, &emit_params, next_seq, &mut out);
    }

    out
}

/// Appends optional managed fallback sort keys (and optional fallback `NativeSortLevel`s) to the
/// active native `sort_keys`, sorts the combined draw list natively, and emits pre-encoded
/// `GfxStream` segments interleaved with fallback indices.
pub fn sort_and_emit_mixed(
    rw: &mut RenderWorld,
    table_id: u32,
    emit_params: &NativeShadowEmitParams,
    fallback_keys: &[NativeSortKey],
    fallback_group_levels: &[NativeSortLevel],
) -> NativeShadowEmitResult {
    let t_idx = (table_id as usize).min(MAX_DRAW_TABLES - 1);
    if t_idx >= rw.draw_tables.len() {
        rw.draw_tables.resize_with(t_idx + 1, DrawTable::default);
    }
    let key_count = {
        let base_levels = &rw.sorting_groups.levels;
        let dt = &mut rw.draw_tables[t_idx];
        if !fallback_group_levels.is_empty() {
            dt.fallback_group_levels.clear();
            dt.fallback_group_levels.extend_from_slice(base_levels);
            let fb_offset = dt.fallback_group_levels.len() as u32;
            dt.fallback_group_levels
                .extend_from_slice(fallback_group_levels);
            for k in fallback_keys {
                let mut adjusted = *k;
                if adjusted.group_level_count > 0 {
                    adjusted.group_level_start = adjusted.group_level_start.wrapping_add(fb_offset);
                }
                dt.sort_keys.push(adjusted);
            }
        } else if !fallback_keys.is_empty() {
            dt.sort_keys.extend_from_slice(fallback_keys);
        }
        dt.sort_keys.len() as u32
    };
    let mut out = NativeShadowEmitResult {
        native_key_count: key_count,
        next_sequence: emit_params.sequence_start,
        ..Default::default()
    };
    emit_sorted_segments(rw, t_idx, emit_params, emit_params.sequence_start, &mut out);
    out
}
