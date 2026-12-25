use super::encode::{
    emit_keyword_diff, emit_tagged_state_diff, encode_builtin_forward_add_draw, encode_draw_ex,
    encode_draw_index_ranges, encode_instanced_batch_models, encode_keyword, encode_state_override,
    mix_srp_set_pass_key,
};
use super::lighting::{
    ResolvedObjectLights, compute_builtin_spherical_sh, lighting_compatible_for_batch,
};
use super::sort_dispatch::{sort_by_sequence_vec, sort_keys_vec_with_scratch};
use super::types::{
    DEFAULT_TEX_ST, ENTRY_FLAG_AUTO_INSTANCING, ENTRY_FLAG_HAS_MODEL, ENTRY_FLAG_IS_LIT,
    ENTRY_FLAG_IS_STATIC_BATCHED, ENTRY_FLAG_RECEIVES_SHADOWS, GFX_FORWARD_PASSES,
    GFX_TAGGED_PASSES, IDENTITY_MATRIX, KW_BIT_SHADOWS_SCREEN, KW_BIT_VERTEXLIGHT_ON,
    MAX_GPU_INSTANCES_PER_BATCH, NativeEmitSegment, NativeShadowEmitParams, NativeShadowEmitResult,
    PASS_MODE_BUILTIN_FORWARD, PASS_MODE_EXPLICIT, PER_OBJECT_LIGHT_DATA, PER_OBJECT_LIGHT_INDICES,
    PER_OBJECT_LIGHT_PROBE, PER_OBJECT_LIGHTMAPS, PER_OBJECT_OCCLUSION_PROBE,
    PER_OBJECT_REFLECTION_PROBE_DATA, PER_OBJECT_REFLECTION_PROBES, SLOT_LIGHT_BAKED_STATIC_ST,
    SLOT_LIGHT_HAS_LIGHTMAP, SORT_CRITERIA_NONE, SORT_CRITERIA_OPTIMIZE_STATE_CHANGES,
    SORT_CRITERIA_RENDER_QUEUE, SORT_CRITERIA_SORTING_LAYER, SORT_FLAG_SKIP_SORT,
    try_submit_direct_stream,
};
use crate::render_world::RenderWorld;

/// Emits sorted segments for `table_id` using `RenderWorld`'s renderer/light/sorting-group/string
/// tables, optionally submitting directly to `unbound-runtime` via the direct stream sink.
#[allow(clippy::too_many_arguments)]
pub(super) fn emit_sorted_segments(
    rw: &mut RenderWorld,
    table_id: usize,
    params: &NativeShadowEmitParams,
    next_sequence: i64,
    out: &mut NativeShadowEmitResult,
) {
    let string_ids = rw.draw_string_ids;
    let per_object = params.per_object_data;
    let pass_mode = params.pass_mode;
    let is_builtin_forward = pass_mode == PASS_MODE_BUILTIN_FORWARD;
    let is_explicit_pass = pass_mode == PASS_MODE_EXPLICIT;

    let need_per_obj_lights = !is_builtin_forward
        && !is_explicit_pass
        && (per_object & (PER_OBJECT_LIGHT_DATA | PER_OBJECT_LIGHT_INDICES)) != 0;
    let need_lightmaps = (per_object & PER_OBJECT_LIGHTMAPS) != 0;
    let need_probes = (per_object & (PER_OBJECT_LIGHT_PROBE | PER_OBJECT_OCCLUSION_PROBE)) != 0;
    let need_reflections =
        (per_object & (PER_OBJECT_REFLECTION_PROBES | PER_OBJECT_REFLECTION_PROBE_DATA)) != 0;

    let dt = &mut rw.draw_tables[table_id];
    dt.stream_bytes.clear();
    dt.segments.clear();
    dt.used_materials.clear();
    dt.used_meshes.clear();
    dt.begin_used_mat_slot_tracking();

    let key_count = dt.sort_keys.len();
    if key_count == 0 {
        out.next_sequence = next_sequence;
        return;
    }

    let skip_sort = (params.sorting_criteria & SORT_FLAG_SKIP_SORT) != 0;
    let raw_criteria = params.sorting_criteria & !SORT_FLAG_SKIP_SORT;
    // Build effective sorting criteria (backwards-compatible when `sorting_criteria == 0`
    // and legacy `optimize_state != 0` was set).
    let criteria = if raw_criteria != 0 {
        raw_criteria
    } else if params.optimize_state != 0 {
        let mut c = SORT_CRITERIA_OPTIMIZE_STATE_CHANGES | SORT_CRITERIA_SORTING_LAYER;
        if params.use_queue != 0 {
            c |= SORT_CRITERIA_RENDER_QUEUE;
        }
        c
    } else {
        SORT_CRITERIA_NONE
    };

    if !skip_sort && key_count > 1 {
        if criteria == SORT_CRITERIA_NONE {
            // Preserve original collection order when native and fallback draws were collected separately.
            sort_by_sequence_vec(&mut dt.sort_keys, &mut rw.draw_sort_scratch);
        } else {
            let levels = if !dt.fallback_group_levels.is_empty() {
                dt.fallback_group_levels.as_slice()
            } else {
                rw.sorting_groups.levels.as_slice()
            };
            sort_keys_vec_with_scratch(
                &mut dt.sort_keys,
                levels,
                criteria,
                &mut rw.draw_sort_scratch,
            );
        }
    }

    let allow_auto_inst = params.allow_auto_instancing != 0 && !is_builtin_forward;
    let allow_static_coalesce = !is_builtin_forward;
    let srp_set_pass = params.srp_batcher_set_pass != 0;
    let clip_rect = (params.has_scissor != 0).then_some(params.scissor);
    let default_rlm = params.default_rendering_layer_mask;
    let rlm_str_id = if params.rendering_layer_str_id != 0 {
        params.rendering_layer_str_id
    } else {
        string_ids.rendering_layer
    };

    // Check if `"unity_RenderingLayer"` string ID is still un-interned while any entry needs it.
    if rlm_str_id == 0 && !is_builtin_forward {
        for k in &dt.sort_keys {
            if k.index >= 0 {
                let e = &dt.entries[k.index as usize];
                if e.rendering_layer_mask != default_rlm {
                    out.needs_rlm_string_id = 1;
                    out.next_sequence = next_sequence;
                    return;
                }
            }
        }
    }

    let global_kw_bits = params.global_keyword_bits;
    let mut current_kw_bits = global_kw_bits;
    let mut current_tagged_block: u32 = 0;
    let mut last_used_mat = 0u64;
    let mut last_used_mesh = 0u64;
    let mut seg_open = false;
    let mut seg = NativeEmitSegment::default();
    let mut seg_prev_mat = 0u64;
    let mut seg_prev_pass = i32::MIN;
    let mut seg_prev_srp = 0u64;
    let mut seg_prev_props: Option<(usize, usize)> = None;

    // Cache last resolved per-object lights for multi-submesh renderers.
    let mut cached_light_slot = u32::MAX;
    let mut cached_light_val = ResolvedObjectLights::default();

    let mut i = 0usize;
    while i < key_count {
        let key = rw.draw_tables[table_id].sort_keys[i];
        if key.index < 0 {
            if seg_open {
                // Restore global keywords and clear any active tagged state override before handing
                // control to a fallback draw.
                emit_keyword_diff(
                    &mut rw.draw_tables[table_id].stream_bytes,
                    &string_ids.kw_ids,
                    &mut current_kw_bits,
                    global_kw_bits,
                );
                if current_tagged_block != 0 {
                    encode_state_override(&mut rw.draw_tables[table_id].stream_bytes, None);
                    current_tagged_block = 0;
                }
                seg.byte_len =
                    (rw.draw_tables[table_id].stream_bytes.len() as u32) - seg.byte_offset;
                rw.draw_tables[table_id].segments.push(seg);
                seg_open = false;
                seg_prev_props = None;
            }
            rw.draw_tables[table_id].segments.push(NativeEmitSegment {
                fallback_index: !key.index,
                ..Default::default()
            });
            i += 1;
            continue;
        }

        if !seg_open {
            seg_open = true;
            current_kw_bits = global_kw_bits;
            current_tagged_block = 0;
            seg_prev_props = None;
            seg = NativeEmitSegment {
                byte_offset: rw.draw_tables[table_id].stream_bytes.len() as u32,
                byte_len: 0,
                fallback_index: -1,
                draw_commands: 0,
                draws: 0,
                internal_set_passes: 0,
                triangles: 0,
                vertices: 0,
                first_material: 0,
                first_pass_count: 0,
                last_pass_count: 0,
                first_srp_key: 0,
                last_material: 0,
                last_srp_key: 0,
            };
        }

        let head = rw.draw_tables[table_id].entries[key.index as usize];
        let head_mat = head.material_handle;
        let head_mesh = head.mesh_handle;
        let head_rlm = head.rendering_layer_mask;
        let head_mirrored = ((key.state_mat >> 32) & 1) != 0;
        let head_lighting = rw.draw_tables[table_id]
            .slot_lighting_for_entry(&head)
            .copied();
        let head_wind_profile_id = head_lighting.as_ref().map_or(0, |sl| sl.wind_profile_id);

        let head_obj_lights = if need_per_obj_lights {
            if head.renderer_slot == cached_light_slot {
                cached_light_val
            } else {
                let resolved = rw.per_object_lights.resolve_for_slot(
                    &rw.renderers,
                    head.renderer_slot as usize,
                    need_lightmaps,
                );
                cached_light_slot = head.renderer_slot;
                cached_light_val = resolved;
                resolved
            }
        } else {
            ResolvedObjectLights::default()
        };

        // Compute draw-scoped keyword bits for this draw.
        let mut target_kw_bits = global_kw_bits;
        if let Some(ref sl) = head_lighting {
            if need_lightmaps && (sl.flags & SLOT_LIGHT_HAS_LIGHTMAP) != 0 {
                target_kw_bits |= sl.keyword_bits;
            }
        }
        if is_builtin_forward
            && rw.builtin_lights.screen_shadows
            && (head.flags & ENTRY_FLAG_IS_LIT) != 0
            && (head.flags & ENTRY_FLAG_RECEIVES_SHADOWS) != 0
        {
            target_kw_bits |= KW_BIT_SHADOWS_SCREEN;
        }

        let head_lightmapped = need_lightmaps
            && head_lighting
                .as_ref()
                .is_some_and(|sl| (sl.flags & SLOT_LIGHT_HAS_LIGHTMAP) != 0);
        let head_lm_idx = if head_lightmapped {
            head_lighting.as_ref().map_or(-1, |sl| sl.lightmap_index)
        } else {
            -1
        };
        let head_baked_static_st = head_lighting
            .as_ref()
            .is_some_and(|sl| (sl.flags & SLOT_LIGHT_BAKED_STATIC_ST) != 0);

        let mut draw_mode = 0u32;
        let mut total_tris = head.triangles;
        let mut total_verts = head.vertices;
        let mut batch_len = 1usize;

        let draw_pass = if is_explicit_pass {
            head.explicit_pass
        } else if is_builtin_forward {
            GFX_FORWARD_PASSES
        } else {
            GFX_TAGGED_PASSES
        };

        // -----------------------------------------------------------------
        // Built-in ForwardBase + ForwardAdd path
        // -----------------------------------------------------------------
        if is_builtin_forward {
            let is_lit = (head.flags & ENTRY_FLAG_IS_LIT) != 0;
            let (pixel_fade, vertex_fade) = if is_lit && !rw.builtin_lights.lights.is_empty() {
                rw.builtin_lights
                    .classify_for_slot(&rw.renderers, head.renderer_slot as usize)
            } else {
                rw.builtin_lights.pixel_indices.clear();
                rw.builtin_lights.vertex_indices.clear();
                rw.builtin_lights.spherical_indices.clear();
                (1.0, 1.0)
            };
            let has_vertex = !rw.builtin_lights.vertex_indices.is_empty();
            if has_vertex {
                target_kw_bits |= KW_BIT_VERTEXLIGHT_ON;
            }
            let has_spherical = !rw.builtin_lights.spherical_indices.is_empty();

            let head_wind_props = rw.wind_profiles.props_for(head_wind_profile_id);
            let dt = &mut rw.draw_tables[table_id];
            emit_keyword_diff(
                &mut dt.stream_bytes,
                &string_ids.kw_ids,
                &mut current_kw_bits,
                target_kw_bits,
            );
            emit_tagged_state_diff(
                &mut dt.stream_bytes,
                &dt.tagged_blocks,
                &mut current_tagged_block,
                head.tagged_block_idx,
                &mut seg_prev_srp,
            );
            let model = if (head.flags & ENTRY_FLAG_HAS_MODEL) != 0 {
                &head.model
            } else {
                &IDENTITY_MATRIX
            };
            let builtin_sh = if has_spherical {
                Some(compute_builtin_spherical_sh(
                    &rw.builtin_lights,
                    &rw.renderers,
                    head.renderer_slot as usize,
                ))
            } else {
                None
            };
            encode_draw_ex(
                &mut dt.stream_bytes,
                head_mesh,
                head.submesh,
                head_mat,
                draw_pass,
                model,
                &string_ids,
                0, // Built-in RP does not attach per-renderer unity_RenderingLayer
                0,
                0,
                None,
                head_lighting.as_ref(),
                need_lightmaps,
                need_probes,
                need_reflections,
                false,
                if has_vertex {
                    Some((&rw.builtin_lights, pixel_fade, vertex_fade))
                } else {
                    None
                },
                builtin_sh.as_ref(),
                head_wind_props,
                clip_rect,
                &mut seg_prev_props,
            );
            record_draw_stats(
                &mut seg,
                &mut seg_prev_mat,
                &mut seg_prev_pass,
                &mut seg_prev_srp,
                head_mat,
                head.pass_count,
                total_tris,
                total_verts,
                0,
            );

            // Emit ForwardAdd draws for each pixel light reaching this object.
            if is_lit && head.forward_add_pass >= 0 && !rw.builtin_lights.pixel_indices.is_empty() {
                // Restore base-pass draw keywords before ForwardAdd passes.
                emit_keyword_diff(
                    &mut dt.stream_bytes,
                    &string_ids.kw_ids,
                    &mut current_kw_bits,
                    global_kw_bits,
                );
                let pixel_count = rw.builtin_lights.pixel_indices.len();
                for p in 0..pixel_count {
                    let bl_idx = rw.builtin_lights.pixel_indices[p];
                    let bl = &rw.builtin_lights.lights[bl_idx];
                    let scale = if p + 1 == pixel_count {
                        pixel_fade
                    } else {
                        1.0
                    };
                    let kw_id = string_ids
                        .kw_add_light
                        .get(bl.kw_kind as usize)
                        .copied()
                        .unwrap_or(0);
                    let already_global = ((global_kw_bits >> (16 + bl.kw_kind as u32)) & 1) != 0;
                    if kw_id != 0 && !already_global {
                        encode_keyword(&mut dt.stream_bytes, kw_id, true);
                    }
                    encode_builtin_forward_add_draw(
                        &mut dt.stream_bytes,
                        head_mesh,
                        head.submesh,
                        head_mat,
                        head.forward_add_pass,
                        model,
                        bl,
                        scale,
                        &string_ids,
                        head_wind_props,
                        clip_rect,
                    );
                    seg_prev_props = None;
                    if kw_id != 0 && !already_global {
                        encode_keyword(&mut dt.stream_bytes, kw_id, false);
                    }
                    // Each ForwardAdd light pass uses a distinct pass/light state (matches `RenderStats.NextDrawLight`).
                    seg_prev_pass = i32::MIN + 1;
                    record_draw_stats(
                        &mut seg,
                        &mut seg_prev_mat,
                        &mut seg_prev_pass,
                        &mut seg_prev_srp,
                        head_mat,
                        1,
                        head.triangles,
                        head.vertices,
                        0,
                    );
                    // Force the next ForwardBase draw on the same material to count a SetPass change.
                    seg_prev_pass = i32::MIN + 1;
                }
            }

            if head_mat != last_used_mat {
                dt.used_materials.push(head_mat);
                last_used_mat = head_mat;
            }
            if head_mesh != last_used_mesh {
                dt.used_meshes.push(head_mesh);
                last_used_mesh = head_mesh;
            }
            if head.pass_count > 0 {
                dt.mark_used_mat_slot(head.material_slot);
            }
            i += 1;
            continue;
        }

        // -----------------------------------------------------------------
        // Path 1: Coalesce consecutive static-batched draws (contiguous ranges merge into one
        // `DrawIndexRange`; non-contiguous gaps coalesce into one `DrawIndexRanges` multi-draw).
        // -----------------------------------------------------------------
        let can_static_head = allow_static_coalesce
            && head.sb_index_count > 0
            && i + 1 < key_count
            && (!head_lightmapped || head_baked_static_st);
        if can_static_head {
            let head_has_model = (head.flags & ENTRY_FLAG_HAS_MODEL) != 0;
            rw.draw_tables[table_id].sb_ranges_scratch.clear();
            rw.draw_tables[table_id]
                .sb_ranges_scratch
                .push((head.sb_index_start, head.sb_index_count));
            for j in (i + 1)..key_count {
                let nk = rw.draw_tables[table_id].sort_keys[j];
                if nk.index < 0 {
                    break;
                }
                let next_mirrored = ((nk.state_mat >> 32) & 1) != 0;
                let next = rw.draw_tables[table_id].entries[nk.index as usize];
                let next_has_model = (next.flags & ENTRY_FLAG_HAS_MODEL) != 0;
                if next.material_handle != head_mat
                    || next.mesh_handle != head_mesh
                    || next.sb_index_count == 0
                    || next.rendering_layer_mask != head_rlm
                    || next.static_batch_root_id != head.static_batch_root_id
                    || next.tagged_block_idx != head.tagged_block_idx
                    || next_has_model != head_has_model
                    || next_mirrored != head_mirrored
                    || (head_has_model && next.model != head.model)
                    || (is_explicit_pass && next.explicit_pass != head.explicit_pass)
                {
                    break;
                }
                let next_lighting = rw.draw_tables[table_id]
                    .slot_lighting_for_entry(&next)
                    .copied();
                if !lighting_compatible_for_batch(
                    head_lighting.as_ref(),
                    next_lighting.as_ref(),
                    need_lightmaps,
                    need_probes,
                    need_reflections,
                    true,
                ) {
                    break;
                }
                if need_per_obj_lights {
                    let next_lights = if next.renderer_slot == cached_light_slot {
                        cached_light_val
                    } else {
                        let r = rw.per_object_lights.resolve_for_slot(
                            &rw.renderers,
                            next.renderer_slot as usize,
                            need_lightmaps,
                        );
                        cached_light_slot = next.renderer_slot;
                        cached_light_val = r;
                        r
                    };
                    if !head_obj_lights.same_bits(&next_lights) {
                        break;
                    }
                }
                let ranges = &mut rw.draw_tables[table_id].sb_ranges_scratch;
                let last = ranges.last_mut().unwrap();
                if next.sb_index_start == last.0.saturating_add(last.1) {
                    last.1 = last.1.saturating_add(next.sb_index_count);
                } else {
                    ranges.push((next.sb_index_start, next.sb_index_count));
                }
                total_tris += next.triangles;
                total_verts += next.vertices;
                batch_len += 1;
            }
            if batch_len >= 2 {
                let head_wind_props = rw.wind_profiles.props_for(head_wind_profile_id);
                let dt = &mut rw.draw_tables[table_id];
                emit_keyword_diff(
                    &mut dt.stream_bytes,
                    &string_ids.kw_ids,
                    &mut current_kw_bits,
                    target_kw_bits,
                );
                emit_tagged_state_diff(
                    &mut dt.stream_bytes,
                    &dt.tagged_blocks,
                    &mut current_tagged_block,
                    head.tagged_block_idx,
                    &mut seg_prev_srp,
                );
                encode_draw_index_ranges(&mut dt.stream_bytes, &dt.sb_ranges_scratch);
                let model = if (head.flags & ENTRY_FLAG_HAS_MODEL) != 0 {
                    &head.model
                } else {
                    &IDENTITY_MATRIX
                };
                encode_draw_ex(
                    &mut dt.stream_bytes,
                    head_mesh,
                    head.submesh,
                    head_mat,
                    draw_pass,
                    model,
                    &string_ids,
                    head_rlm,
                    default_rlm,
                    rlm_str_id,
                    if need_per_obj_lights {
                        Some(&head_obj_lights)
                    } else {
                        None
                    },
                    head_lighting.as_ref(),
                    need_lightmaps,
                    need_probes,
                    need_reflections,
                    false,
                    None,
                    None,
                    head_wind_props,
                    clip_rect,
                    &mut seg_prev_props,
                );
            }
        }

        // -----------------------------------------------------------------
        // Path 2: Auto-instance consecutive compatible non-static-batched MeshRenderers.
        // -----------------------------------------------------------------
        if batch_len == 1
            && allow_auto_inst
            && (head.flags & ENTRY_FLAG_IS_STATIC_BATCHED) == 0
            && head.sb_index_count == 0
            && (head.flags & ENTRY_FLAG_AUTO_INSTANCING) != 0
            && i + 1 < key_count
        {
            let max_end = key_count.min(i + MAX_GPU_INSTANCES_PER_BATCH);
            if head_lightmapped {
                rw.draw_tables[table_id].instanced_lm_st_scratch.clear();
                let st = head_lighting
                    .as_ref()
                    .map_or(DEFAULT_TEX_ST, |sl| sl.lightmap_st);
                rw.draw_tables[table_id].instanced_lm_st_scratch.push(st);
            }
            for j in (i + 1)..max_end {
                let nk = rw.draw_tables[table_id].sort_keys[j];
                if nk.index < 0 {
                    break;
                }
                let next = rw.draw_tables[table_id].entries[nk.index as usize];
                if next.material_handle != head_mat
                    || next.mesh_handle != head_mesh
                    || next.submesh != head.submesh
                    || (next.flags & ENTRY_FLAG_IS_STATIC_BATCHED) != 0
                    || next.sb_index_count != 0
                    || (((nk.state_mat >> 32) & 1) != 0) != head_mirrored
                    || next.rendering_layer_mask != head_rlm
                    || next.tagged_block_idx != head.tagged_block_idx
                    || (is_explicit_pass && next.explicit_pass != head.explicit_pass)
                {
                    break;
                }
                let next_lighting = rw.draw_tables[table_id]
                    .slot_lighting_for_entry(&next)
                    .copied();
                if !lighting_compatible_for_batch(
                    head_lighting.as_ref(),
                    next_lighting.as_ref(),
                    need_lightmaps,
                    need_probes,
                    need_reflections,
                    false,
                ) {
                    break;
                }
                if need_per_obj_lights {
                    let next_lights = if next.renderer_slot == cached_light_slot {
                        cached_light_val
                    } else {
                        let r = rw.per_object_lights.resolve_for_slot(
                            &rw.renderers,
                            next.renderer_slot as usize,
                            need_lightmaps,
                        );
                        cached_light_slot = next.renderer_slot;
                        cached_light_val = r;
                        r
                    };
                    if !head_obj_lights.same_bits(&next_lights) {
                        break;
                    }
                }
                if head_lightmapped {
                    let st = next_lighting
                        .as_ref()
                        .map_or(DEFAULT_TEX_ST, |sl| sl.lightmap_st);
                    rw.draw_tables[table_id].instanced_lm_st_scratch.push(st);
                }
                total_tris += next.triangles;
                total_verts += next.vertices;
                batch_len += 1;
            }
            if batch_len >= 2 {
                draw_mode = 1;
                let head_wind_props = rw.wind_profiles.props_for(head_wind_profile_id);
                let dt = &mut rw.draw_tables[table_id];
                emit_keyword_diff(
                    &mut dt.stream_bytes,
                    &string_ids.kw_ids,
                    &mut current_kw_bits,
                    target_kw_bits,
                );
                emit_tagged_state_diff(
                    &mut dt.stream_bytes,
                    &dt.tagged_blocks,
                    &mut current_tagged_block,
                    head.tagged_block_idx,
                    &mut seg_prev_srp,
                );
                let lm_sts = if head_lightmapped && head_lm_idx >= 0 {
                    dt.instanced_lm_st_scratch.as_slice()
                } else {
                    &[]
                };
                encode_instanced_batch_models(
                    &mut dt.stream_bytes,
                    &dt.entries,
                    &dt.sort_keys[i..i + batch_len],
                    lm_sts,
                );
                let model = if (head.flags & ENTRY_FLAG_HAS_MODEL) != 0 {
                    &head.model
                } else {
                    &IDENTITY_MATRIX
                };
                encode_draw_ex(
                    &mut dt.stream_bytes,
                    head_mesh,
                    head.submesh,
                    head_mat,
                    draw_pass,
                    model,
                    &string_ids,
                    head_rlm,
                    default_rlm,
                    rlm_str_id,
                    if need_per_obj_lights {
                        Some(&head_obj_lights)
                    } else {
                        None
                    },
                    head_lighting.as_ref(),
                    need_lightmaps,
                    need_probes,
                    need_reflections,
                    false,
                    None,
                    None,
                    head_wind_props,
                    clip_rect,
                    &mut seg_prev_props,
                );
            }
        }

        // -----------------------------------------------------------------
        // Path 3: Single draw.
        // -----------------------------------------------------------------
        if batch_len == 1 {
            let head_wind_props = rw.wind_profiles.props_for(head_wind_profile_id);
            let dt = &mut rw.draw_tables[table_id];
            emit_keyword_diff(
                &mut dt.stream_bytes,
                &string_ids.kw_ids,
                &mut current_kw_bits,
                target_kw_bits,
            );
            emit_tagged_state_diff(
                &mut dt.stream_bytes,
                &dt.tagged_blocks,
                &mut current_tagged_block,
                head.tagged_block_idx,
                &mut seg_prev_srp,
            );
            let model = if (head.flags & ENTRY_FLAG_HAS_MODEL) != 0 {
                &head.model
            } else {
                &IDENTITY_MATRIX
            };
            encode_draw_ex(
                &mut dt.stream_bytes,
                head_mesh,
                head.submesh,
                head_mat,
                draw_pass,
                model,
                &string_ids,
                head_rlm,
                default_rlm,
                rlm_str_id,
                if need_per_obj_lights {
                    Some(&head_obj_lights)
                } else {
                    None
                },
                head_lighting.as_ref(),
                need_lightmaps,
                need_probes,
                need_reflections,
                false,
                None,
                None,
                head_wind_props,
                clip_rect,
                &mut seg_prev_props,
            );
        }

        let dt = &mut rw.draw_tables[table_id];
        // Deduplicate emitted handles for `GfxStream` pending sets and profiler tracking.
        if head_mat != last_used_mat {
            dt.used_materials.push(head_mat);
            last_used_mat = head_mat;
        }
        if head_mesh != last_used_mesh {
            dt.used_meshes.push(head_mesh);
            last_used_mesh = head_mesh;
        }
        if head.pass_count > 0 {
            dt.mark_used_mat_slot(head.material_slot);
        }

        // Exact RenderStats tracking matching `RenderStats.DrawFast`.
        let srp_key = if srp_set_pass {
            mix_srp_set_pass_key(key.variant_key, head_mirrored, draw_mode)
        } else {
            0
        };
        record_draw_stats(
            &mut seg,
            &mut seg_prev_mat,
            &mut seg_prev_pass,
            &mut seg_prev_srp,
            head_mat,
            head.pass_count,
            total_tris,
            total_verts,
            srp_key,
        );

        i += batch_len;
    }

    let dt = &mut rw.draw_tables[table_id];
    if seg_open {
        emit_keyword_diff(
            &mut dt.stream_bytes,
            &string_ids.kw_ids,
            &mut current_kw_bits,
            global_kw_bits,
        );
        if current_tagged_block != 0 {
            encode_state_override(&mut dt.stream_bytes, None);
        }
        seg.byte_len = (dt.stream_bytes.len() as u32) - seg.byte_offset;
        dt.segments.push(seg);
    }

    // Direct Rust-to-Rust submission when requested, pure-native, and a direct sink is registered!
    let mut submitted_direct = 0u32;
    if params.direct_submit != 0
        && dt.segments.len() == 1
        && dt.segments[0].fallback_index < 0
        && !dt.stream_bytes.is_empty()
        && try_submit_direct_stream(&dt.stream_bytes)
    {
        submitted_direct = 1;
    }

    out.emitted_direct = 1;
    out.submitted_direct = submitted_direct;
    out.stream_bytes_len = dt.stream_bytes.len() as u32;
    out.stream_bytes_ptr = dt.stream_bytes.as_ptr();
    out.segment_count = dt.segments.len() as u32;
    out.segments_ptr = dt.segments.as_ptr();
    out.used_materials_count = dt.used_materials.len() as u32;
    out.used_materials_ptr = dt.used_materials.as_ptr();
    out.used_meshes_count = dt.used_meshes.len() as u32;
    out.used_meshes_ptr = dt.used_meshes.as_ptr();
    out.used_mat_slots_count = dt.used_mat_slots.len() as u32;
    out.used_mat_slots_ptr = dt.used_mat_slots.as_ptr();
    out.next_sequence = next_sequence;
}

#[inline]
#[allow(clippy::too_many_arguments)]
fn record_draw_stats(
    seg: &mut NativeEmitSegment,
    seg_prev_mat: &mut u64,
    seg_prev_pass: &mut i32,
    seg_prev_srp: &mut u64,
    head_mat: u64,
    passes: i32,
    total_tris: i64,
    total_verts: i64,
    srp_key: u64,
) {
    seg.draw_commands += 1;
    if passes > 0 {
        let p64 = passes as i64;
        if total_tris > 0 {
            seg.triangles += total_tris * p64;
        }
        if total_verts > 0 {
            seg.vertices += total_verts * p64;
        }
        seg.draws += p64;
        if seg.first_pass_count == 0 {
            seg.first_material = head_mat;
            seg.first_pass_count = passes;
            seg.first_srp_key = srp_key;
            if passes > 1 {
                *seg_prev_mat = head_mat;
                *seg_prev_pass = i32::MIN + 1; // SeveralPasses
                *seg_prev_srp = 0;
            } else {
                *seg_prev_mat = head_mat;
                *seg_prev_pass = GFX_TAGGED_PASSES;
                *seg_prev_srp = srp_key;
            }
        } else if passes > 1 {
            seg.internal_set_passes += p64;
            *seg_prev_mat = head_mat;
            *seg_prev_pass = i32::MIN + 1;
            *seg_prev_srp = 0;
        } else {
            let same_mat = head_mat == *seg_prev_mat
                && GFX_TAGGED_PASSES == *seg_prev_pass
                && (srp_key == 0 || srp_key == *seg_prev_srp);
            let same_srp =
                srp_key != 0 && srp_key == *seg_prev_srp && GFX_TAGGED_PASSES == *seg_prev_pass;
            if same_mat {
                // no SetPass change
            } else if same_srp {
                *seg_prev_mat = head_mat;
            } else {
                seg.internal_set_passes += 1;
                *seg_prev_mat = head_mat;
                *seg_prev_pass = GFX_TAGGED_PASSES;
                *seg_prev_srp = srp_key;
            }
        }
        seg.last_material = *seg_prev_mat;
        seg.last_pass_count = if *seg_prev_pass == i32::MIN + 1 { 2 } else { 1 };
        seg.last_srp_key = *seg_prev_srp;
    }
}
