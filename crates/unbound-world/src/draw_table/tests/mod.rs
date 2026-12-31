mod emission;
mod lighting;
mod sort_radix;
mod sorting;

use super::emit::emit_sorted_segments;
use super::encode::quantize_opaque_distance;
use super::types::{
    GFX_DRAW_FLAG_CLIP, GFX_DRAW_FLAG_REUSE_PROPERTIES, GFX_OP_DRAW, GFX_OP_DRAW_INDEX_RANGE,
    GFX_OP_DRAW_INDEX_RANGES, GFX_OP_INSTANCED_BATCH, GFX_OP_KEYWORD, GFX_OP_STATE_OVERRIDE,
    IDENTITY_MATRIX,
};
use super::*;
use crate::hierarchy::{
    self, HIERARCHY_FLAG_HAS_RECT, HIERARCHY_FLAG_HAS_RENDER_LINK, NODE_FLAG_WORLD_DIRTY,
};
use crate::render_world::{
    NativeSortLevel, NativeSortingGroupDesc, RENDERER_FLAG_ALIVE, RenderWorld,
};
use std::ptr;
use std::sync::Mutex;

fn make_entry(
    mesh: u64,
    submesh: i32,
    mat: u64,
    mat_id: u32,
    variant: u64,
    sb_start: u32,
    sb_count: u32,
    flags: u32,
    rlm: u32,
) -> NativeDrawEntry {
    NativeDrawEntry {
        mesh_handle: mesh,
        material_handle: mat,
        variant_key: variant,
        high_key: 0,
        state_mat: (mat_id ^ 0x8000_0000) as u64,
        triangles: 12,
        vertices: 24,
        queue_key: 2000u32 ^ 0x8000_0000,
        shader_id_key: 1u32 ^ 0x8000_0000,
        submesh_or_index_start: if sb_count > 0 {
            sb_start
        } else {
            submesh as u32
        },
        submesh,
        sb_index_start: sb_start,
        sb_index_count: sb_count,
        static_batch_root_id: 0,
        rendering_layer_mask: rlm,
        queue: 2000,
        pass_count: 1,
        flags,
        material_slot: 0,
        renderer_slot: 0,
        explicit_pass: -3,
        forward_add_pass: -1,
        sorting_layer: 0,
        sorting_order: 0,
        renderer_priority: 0,
        tagged_block_idx: 0,
        renderer_instance_id: 0,
        model: IDENTITY_MATRIX,
    }
}

fn make_string_ids() -> NativeDrawStringIds {
    NativeDrawStringIds {
        rendering_layer: 1,
        light_data: 2,
        light_indices: 3,
        lightmap: 4,
        lightmap_ind: 5,
        shadow_mask: 6,
        lightmap_st: 7,
        lightmap_hdr: 8,
        sh: [9, 10, 11, 12, 13, 14, 15],
        probes_occlusion: 16,
        spec_cube0: 17,
        spec_cube1: 18,
        spec_hdr0: 19,
        spec_hdr1: 20,
        spec_min0: 21,
        spec_min1: 22,
        spec_max0: 23,
        spec_max1: 24,
        spec_pos0: 25,
        spec_pos1: 26,
        kw_ids: [27, 28, 29, 30, 31, 32, 33, 34, 35],
        world_space_light_pos0: 36,
        light_color0: 37,
        world_to_light: 38,
        light_texture0: 39,
        light_texture_b0: 40,
        occlusion_mask_selector: 41,
        four_light_pos_x0: 42,
        four_light_pos_y0: 43,
        four_light_pos_z0: 44,
        four_light_atten0: 45,
        unity_light_color: 46,
        kw_add_light: [47, 48, 49, 50, 51],
    }
}

#[test]
fn refresh_slot_transform_updates_matrix_and_mirrored_bit_in_place() {
    let header = hierarchy::create_root(false, 1, 4);
    unsafe {
        hierarchy::ensure_world(&mut *header, 0, true);
        let initial_ver = *(*header).versions.add(0);
        let mut dt = DrawTable::default();
        dt.reset(1);
        let mut seq = 1i64;
        let mut entry = make_entry(1, 0, 2, 1, 5, 0, 0, ENTRY_FLAG_HAS_MODEL, 1);
        entry.state_mat |= 5u64 << 34;
        dt.set_slot(
            0,
            1,
            DRAW_SLOT_NATIVE,
            header,
            0,
            initial_ver,
            &[entry],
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
        assert_ne!((*header).flags & HIERARCHY_FLAG_HAS_RENDER_LINK, 0);

        *(*header).local_pos.add(0) = [3.0, 4.0, 5.0];
        *(*header).local_scale.add(0) = [-1.0, 1.0, 1.0];
        *(*header).versions.add(0) = initial_ver + 1;
        *(*header).node_flags.add(0) |= NODE_FLAG_WORLD_DIRTY;
        (*header).flags |= crate::hierarchy::HIERARCHY_FLAG_DIRTY;

        assert!(dt.refresh_slot_transform(0, true));
        let updated = &dt.entries[0];
        assert_eq!(updated.model[12], 3.0);
        assert_eq!(updated.model[13], 4.0);
        assert_eq!(updated.model[14], 5.0);
        assert_eq!(updated.model[0], -1.0);
        assert_eq!((updated.state_mat >> 32) & 1, 1);
        assert_eq!((updated.state_mat >> 34) & 0xFFFF, 5);

        dt.scrub_transform_header(header);
        assert_eq!(dt.slots[0].kind, DRAW_SLOT_UNCACHED);
        assert!(dt.slots[0].model_header.is_null());

        hierarchy::destroy_header(header);
    }
}

static TEST_SINK_LOG: Mutex<Vec<Vec<u8>>> = Mutex::new(Vec::new());
static TEST_SINK_LOCK: Mutex<()> = Mutex::new(());

extern "C" fn mock_direct_sink(bytes: *const u8, len: usize) -> u32 {
    let slice = unsafe { std::slice::from_raw_parts(bytes, len) };
    TEST_SINK_LOG.lock().unwrap().push(slice.to_vec());
    1
}

#[test]
fn direct_rust_to_rust_sink_submits_without_copy_and_preserves_order() {
    let _guard = TEST_SINK_LOCK.lock().unwrap();
    TEST_SINK_LOG.lock().unwrap().clear();
    set_direct_stream_sink(Some(mock_direct_sink));
    assert!(has_direct_stream_sink());

    let mut rw = RenderWorld::default();
    rw.draw_table_mut(5).reset(1);
    let mut seq = 1i64;
    let e = make_entry(10, 0, 20, 1, 1, 0, 0, ENTRY_FLAG_HAS_MODEL, 1);
    rw.draw_table_mut(5).set_slot(
        0,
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
    let params = NativeShadowEmitParams {
        stamp: 1,
        range_low: 0,
        range_high: 5000,
        use_queue: 1,
        optimize_state: 1,
        can_direct_emit: 1,
        direct_submit: 1,
        default_rendering_layer_mask: 1,
        rendering_layer_str_id: 1,
        sequence_start: seq,
        ..Default::default()
    };
    let res = sort_and_emit_mixed(&mut rw, 5, &params, &[], &[]);
    assert_eq!(res.emitted_direct, 1);
    assert_eq!(res.submitted_direct, 1);

    // Also test explicit `submit_segment(0)` for mixed-list segment submission.
    assert!(rw.draw_table_mut(5).submit_segment(0));

    let captured = TEST_SINK_LOG.lock().unwrap().clone();
    set_direct_stream_sink(None);
    assert!(!has_direct_stream_sink());

    assert_eq!(captured.len(), 2);
    assert_eq!(captured[0], rw.draw_table_mut(5).stream_bytes);
    assert_eq!(captured[1], rw.draw_table_mut(5).stream_bytes);
}

#[test]
fn draw_table_ffi_struct_layouts() {
    use std::mem::{offset_of, size_of};
    assert_eq!(size_of::<NativeDrawEntry>(), 200);
    assert_eq!(offset_of!(NativeDrawEntry, state_mat), 32);
    assert_eq!(offset_of!(NativeDrawEntry, triangles), 40);
    assert_eq!(offset_of!(NativeDrawEntry, queue_key), 56);
    assert_eq!(offset_of!(NativeDrawEntry, renderer_slot), 104);
    assert_eq!(offset_of!(NativeDrawEntry, tagged_block_idx), 128);
    assert_eq!(offset_of!(NativeDrawEntry, renderer_instance_id), 132);
    assert_eq!(offset_of!(NativeDrawEntry, model), 136);

    assert_eq!(size_of::<NativeStateOverride>(), 36);
    assert_eq!(offset_of!(NativeStateOverride, offset_units), 4);
    assert_eq!(offset_of!(NativeStateOverride, offset_factor), 8);
    assert_eq!(offset_of!(NativeStateOverride, blend), 12);
    assert_eq!(offset_of!(NativeStateOverride, stencil), 28);

    assert_eq!(size_of::<NativeSortKey>(), 96);
    assert_eq!(offset_of!(NativeSortKey, queue_dist), 8);
    assert_eq!(offset_of!(NativeSortKey, sequence), 40);
    assert_eq!(offset_of!(NativeSortKey, shader_id), 48);
    assert_eq!(offset_of!(NativeSortKey, index), 56);
    assert_eq!(offset_of!(NativeSortKey, distance), 64);
    assert_eq!(offset_of!(NativeSortKey, group_level_count), 84);
    assert_eq!(offset_of!(NativeSortKey, sort_flags), 86);
    assert_eq!(offset_of!(NativeSortKey, renderer_instance_id), 88);

    assert_eq!(size_of::<NativeShadowEmitParams>(), 72);
    assert_eq!(offset_of!(NativeShadowEmitParams, stamp), 8);
    assert_eq!(offset_of!(NativeShadowEmitParams, sorting_criteria), 20);
    assert_eq!(offset_of!(NativeShadowEmitParams, direct_submit), 46);
    assert_eq!(offset_of!(NativeShadowEmitParams, has_scissor), 53);
    assert_eq!(offset_of!(NativeShadowEmitParams, scissor), 56);

    assert_eq!(size_of::<NativeVisibleEmitParams>(), 120);
    assert_eq!(offset_of!(NativeVisibleEmitParams, stamp), 8);
    assert_eq!(offset_of!(NativeVisibleEmitParams, sorting_criteria), 28);
    assert_eq!(offset_of!(NativeVisibleEmitParams, cam_pos), 48);
    assert_eq!(offset_of!(NativeVisibleEmitParams, cam_axis), 60);
    assert_eq!(offset_of!(NativeVisibleEmitParams, distance_axis_mode), 84);
    assert_eq!(offset_of!(NativeVisibleEmitParams, direct_submit), 88);
    assert_eq!(offset_of!(NativeVisibleEmitParams, has_scissor), 90);
    assert_eq!(
        offset_of!(NativeVisibleEmitParams, include_shadows_only),
        91
    );
    assert_eq!(offset_of!(NativeVisibleEmitParams, cull_plane_count), 92);
    assert_eq!(offset_of!(NativeVisibleEmitParams, scissor), 96);
    assert_eq!(offset_of!(NativeVisibleEmitParams, cull_planes), 112);

    assert_eq!(size_of::<NativeEmitSegment>(), 88);
    assert_eq!(offset_of!(NativeEmitSegment, first_material), 48);
    assert_eq!(offset_of!(NativeEmitSegment, first_srp_key), 64);

    assert_eq!(size_of::<NativeShadowEmitResult>(), 136);
    assert_eq!(offset_of!(NativeShadowEmitResult, stream_bytes_ptr), 8);
    assert_eq!(offset_of!(NativeShadowEmitResult, vis_count), 80);
    assert_eq!(offset_of!(NativeShadowEmitResult, submitted_direct), 104);

    assert_eq!(size_of::<NativeSlotLighting>(), 344);
    assert_eq!(offset_of!(NativeSlotLighting, flags), 40);
    assert_eq!(offset_of!(NativeSlotLighting, lightmap_st), 56);
    assert_eq!(offset_of!(NativeSlotLighting, sh), 88);

    assert_eq!(size_of::<NativeDrawStringIds>(), 204);
    assert_eq!(size_of::<NativeBuiltinLight>(), 352);
    assert_eq!(size_of::<NativeSortingGroupDesc>(), 48);
    assert_eq!(size_of::<NativeSortLevel>(), 16);
}

#[test]
fn refresh_rejects_rect_hierarchy_and_compaction_scrubs_cached_slots() {
    let header = crate::world::create_root(false, 100, 4);
    unsafe {
        let child = crate::hierarchy::append_node(
            &mut *header,
            0,
            [1.0, 2.0, 3.0],
            [0.0, 0.0, 0.0, 1.0],
            [1.0, 1.0, 1.0],
            1,
            1,
            0,
            101,
        );
        assert_eq!(child, 1);
        crate::hierarchy::ensure_world(&mut *header, 1, true);

        let mut dt = DrawTable::default();
        let entry = make_entry(10, 20, 2000, 1, 0, 0, 0, ENTRY_FLAG_HAS_MODEL, 1);
        let mut seq = 0i64;
        dt.set_slot(
            0,
            1,
            DRAW_SLOT_NATIVE,
            header,
            1,
            1,
            &[entry],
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
        assert_eq!(dt.slots[0].kind, DRAW_SLOT_NATIVE);
        assert!(dt.refresh_slot_transform(0, true));

        (*header).flags |= HIERARCHY_FLAG_HAS_RECT;
        assert!(!dt.refresh_slot_transform(0, true));
        (*header).flags &= !HIERARCHY_FLAG_HAS_RECT;
        assert!(dt.refresh_slot_transform(0, true));

        dt.scrub_transform_header(header);
        assert_eq!(dt.slots[0].kind, DRAW_SLOT_UNCACHED);
        assert!(dt.slots[0].model_header.is_null());

        crate::world::destroy_hierarchy(header);
    }
}

#[test]
fn fallback_queue_range_filters_out_of_range_visible_slots_and_preserves_unbounded() {
    let mut rw = RenderWorld::default();
    rw.draw_tables.resize_with(1, DrawTable::default);
    let mut seq = 0i64;
    rw.draw_tables[0].set_slot(
        0,
        1,
        DRAW_SLOT_FALLBACK,
        ptr::null_mut(),
        3001,
        3001,
        &[],
        None,
        false,
        0,
        5000,
        true,
        0,
        0.0,
        0,
        0,
        &mut seq,
    );
    rw.draw_tables[0].set_slot(
        1,
        1,
        DRAW_SLOT_FALLBACK,
        ptr::null_mut(),
        2001,
        3001,
        &[],
        None,
        false,
        0,
        5000,
        true,
        0,
        0.0,
        0,
        0,
        &mut seq,
    );
    rw.draw_tables[0].set_slot(
        2,
        1,
        DRAW_SLOT_FALLBACK,
        ptr::null_mut(),
        0,
        0,
        &[],
        None,
        false,
        0,
        5000,
        true,
        0,
        0.0,
        0,
        0,
        &mut seq,
    );
    for _ in 0..3 {
        rw.renderers
            .flags
            .push(RENDERER_FLAG_ALIVE | crate::render_world::RENDERER_FLAG_ACTIVE);
        rw.renderers
            .shadow_modes
            .push(crate::render_world::SHADOW_CASTING_ON);
        rw.renderers.layers.push(0);
        rw.renderers.rendering_layer_masks.push(1);
        rw.renderers.sorting_layer_values.push(0);
        rw.renderers.sorting_group_slots.push(-1);
    }

    let vis = [0u32, 1, 2];
    let opaque_p = NativeVisibleEmitParams {
        stamp: 1,
        layer_mask: u32::MAX,
        rendering_layer_mask: u32::MAX,
        range_low: 0,
        range_high: 2500,
        all_sorting_layers: 1,
        use_queue: 1,
        can_direct_emit: 1,
        pass_mode: PASS_MODE_SRP_TAGGED,
        ..Default::default()
    };
    let res_opaque = unsafe { collect_and_emit_visible(&mut rw, 0, &vis, &opaque_p) };
    assert_eq!(res_opaque.fallback_count, 2);
    assert_eq!(rw.draw_tables[0].fallback_scratch, vec![1, 2]);

    let trans_p = NativeVisibleEmitParams {
        range_low: 2501,
        range_high: 5000,
        ..opaque_p
    };
    let res_trans = unsafe { collect_and_emit_visible(&mut rw, 0, &vis, &trans_p) };
    assert_eq!(res_trans.fallback_count, 3);
    assert_eq!(rw.draw_tables[0].fallback_scratch, vec![0, 1, 2]);
}

#[test]
fn unscaled_model_entry_strips_scale_and_emits_flip_winding_for_mirrored_root() {
    use super::types::{
        ENTRY_FLAG_UNSCALED_MODEL, GFX_DRAW_FLAG_FLIP_WINDING, GFX_OP_DRAW,
        PASS_MODE_BUILTIN_FORWARD, PASS_MODE_EXPLICIT,
    };

    let header = crate::world::create_root(false, 200, 4);
    unsafe {
        let pos = [3.0, -1.5, 2.25];
        let rot = [0.0, 0.38268343, 0.0, 0.9238795]; // 45 deg around Y
        let child =
            crate::hierarchy::append_node(&mut *header, 0, pos, rot, [0.8, 0.4, 0.8], 1, 1, 0, 201);
        assert_eq!(child, 1);
        crate::hierarchy::ensure_world(&mut *header, 1, true);

        let expected_rigid = crate::math::trs(pos, rot, [1.0, 1.0, 1.0], true);
        let mut stamp = 1u32;
        let check_draw_flags = |rw: &mut RenderWorld, pass_mode: u8, cur_stamp: u32| -> u8 {
            let params = NativeShadowEmitParams {
                stamp: cur_stamp,
                range_low: 0,
                range_high: 5000,
                use_queue: 1,
                optimize_state: 1,
                can_direct_emit: 1,
                pass_mode,
                default_rendering_layer_mask: 0,
                rendering_layer_str_id: 0,
                sequence_start: 1,
                ..Default::default()
            };
            let res = sort_and_emit_mixed(rw, 0, &params, &[], &[]);
            assert_eq!(res.emitted_direct, 1);
            let bytes = &rw.draw_table_mut(0).stream_bytes;
            // `GFX_OP_DRAW` (9) header is 114 bytes; byte 113 holds draw flags (`4` = flip_winding).
            assert_eq!(bytes[0], GFX_OP_DRAW, "expected GFX_OP_DRAW at byte 0");
            bytes[113]
        };

        // 1. Positive non-uniform scale with ENTRY_FLAG_UNSCALED_MODEL -> rigid model, no flip flag.
        let mut rw = RenderWorld::default();
        rw.renderers.flags.push(RENDERER_FLAG_ALIVE);
        rw.draw_table_mut(0).reset(stamp);
        let mut seq = 1i64;
        let entry = make_entry(
            10,
            20,
            2000,
            1,
            0,
            0,
            0,
            ENTRY_FLAG_HAS_MODEL | ENTRY_FLAG_UNSCALED_MODEL,
            0,
        );
        rw.draw_table_mut(0).set_slot(
            0,
            stamp,
            DRAW_SLOT_NATIVE,
            header,
            1,
            0, // stale version so refresh_slot_transform runs
            &[entry],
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
        assert!(rw.draw_table_mut(0).refresh_slot_transform(0, true));
        {
            let e = &rw.draw_table_mut(0).entries[0];
            for c in 0..16 {
                assert!(
                    (e.model[c] - expected_rigid[c]).abs() < 1e-5,
                    "col/row {c}: got {} expected {}",
                    e.model[c],
                    expected_rigid[c]
                );
            }
            assert_eq!((e.state_mat >> 32) & 1, 0);
        }
        // Populate sort_keys from the refreshed entry and check both SRP and Built-in Forward emit.
        let refreshed_entry = rw.draw_table_mut(0).entries[0];
        for pass_mode in [
            PASS_MODE_SRP_TAGGED,
            PASS_MODE_BUILTIN_FORWARD,
            PASS_MODE_EXPLICIT,
        ] {
            stamp += 1;
            {
                let dt = rw.draw_table_mut(0);
                dt.reset(stamp);
                dt.sort_keys.clear();
            }
            let mut s = 1i64;
            rw.draw_table_mut(0).set_slot(
                0,
                stamp,
                DRAW_SLOT_NATIVE,
                header,
                1,
                *(*header).versions.add(1),
                &[refreshed_entry],
                None,
                true,
                0,
                5000,
                true,
                0x8000_0000,
                0.0,
                0,
                0,
                &mut s,
            );
            let flags = check_draw_flags(&mut rw, pass_mode, stamp);
            assert_eq!(flags & GFX_DRAW_FLAG_FLIP_WINDING, 0);
        }

        // 2. Negative scale on root -> rigid model (det +1), mirrored bit set, flip_winding stamped!
        *(*header).local_scale.add(1) = [-2.0, 0.5, 3.0];
        *(*header).node_flags.add(1) |= crate::hierarchy::NODE_FLAG_WORLD_DIRTY;
        (*header).flags |= crate::hierarchy::HIERARCHY_FLAG_DIRTY;
        *(*header).versions.add(1) += 1;
        assert!(rw.draw_table_mut(0).refresh_slot_transform(0, true));
        let mirrored_entry = rw.draw_table_mut(0).entries[0];
        for c in 0..16 {
            assert!((mirrored_entry.model[c] - expected_rigid[c]).abs() < 1e-5);
        }
        assert_eq!((mirrored_entry.state_mat >> 32) & 1, 1);
        for pass_mode in [
            PASS_MODE_SRP_TAGGED,
            PASS_MODE_BUILTIN_FORWARD,
            PASS_MODE_EXPLICIT,
        ] {
            stamp += 1;
            {
                let dt = rw.draw_table_mut(0);
                dt.reset(stamp);
                dt.sort_keys.clear();
            }
            let mut s = 1i64;
            rw.draw_table_mut(0).set_slot(
                0,
                stamp,
                DRAW_SLOT_NATIVE,
                header,
                1,
                *(*header).versions.add(1),
                &[mirrored_entry],
                None,
                true,
                0,
                5000,
                true,
                0x8000_0000,
                0.0,
                0,
                0,
                &mut s,
            );
            let flags = check_draw_flags(&mut rw, pass_mode, stamp);
            assert_ne!(flags & GFX_DRAW_FLAG_FLIP_WINDING, 0);
        }

        // 3. Control: regular MeshRenderer (no ENTRY_FLAG_UNSCALED_MODEL) keeps full mirrored model
        //    and does NOT stamp GFX_DRAW_FLAG_FLIP_WINDING (renderer flips winding from det < 0).
        let regular_entry = make_entry(10, 20, 2000, 1, 0, 0, 0, ENTRY_FLAG_HAS_MODEL, 0);
        stamp += 1;
        {
            let dt = rw.draw_table_mut(0);
            dt.reset(stamp);
            dt.sort_keys.clear();
        }
        let mut s = 1i64;
        rw.draw_table_mut(0).set_slot(
            0,
            stamp,
            DRAW_SLOT_NATIVE,
            header,
            1,
            0,
            &[regular_entry],
            None,
            false,
            0,
            5000,
            true,
            0x8000_0000,
            0.0,
            0,
            0,
            &mut s,
        );
        assert!(rw.draw_table_mut(0).refresh_slot_transform(0, true));
        let refreshed_regular = rw.draw_table_mut(0).entries[0];
        assert_eq!((refreshed_regular.state_mat >> 32) & 1, 1);
        assert!(refreshed_regular.model != expected_rigid);
        stamp += 1;
        {
            let dt = rw.draw_table_mut(0);
            dt.reset(stamp);
            dt.sort_keys.clear();
        }
        let mut s = 1i64;
        rw.draw_table_mut(0).set_slot(
            0,
            stamp,
            DRAW_SLOT_NATIVE,
            header,
            1,
            *(*header).versions.add(1),
            &[refreshed_regular],
            None,
            true,
            0,
            5000,
            true,
            0x8000_0000,
            0.0,
            0,
            0,
            &mut s,
        );
        assert_eq!(
            check_draw_flags(&mut rw, PASS_MODE_SRP_TAGGED, stamp) & GFX_DRAW_FLAG_FLIP_WINDING,
            0
        );

        crate::world::destroy_hierarchy(header);
    }
}
