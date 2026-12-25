use super::*;
use crate::render_world::RenderWorld;

#[test]
fn static_batch_coalescing_and_controls() {
    let mut rw = RenderWorld::default();
    rw.draw_table_mut(0).reset(1);
    let mut seq = 1i64;
    let e0 = make_entry(100, 0, 200, 1, 77, 0, 36, ENTRY_FLAG_IS_STATIC_BATCHED, 1);
    let e1 = make_entry(100, 1, 200, 1, 77, 36, 36, ENTRY_FLAG_IS_STATIC_BATCHED, 1);
    let e2 = make_entry(100, 2, 200, 1, 77, 100, 36, ENTRY_FLAG_IS_STATIC_BATCHED, 1);
    // Control: different rendering_layer_mask MUST NOT coalesce into the multi-draw batch.
    let e3 = make_entry(100, 3, 200, 1, 77, 136, 36, ENTRY_FLAG_IS_STATIC_BATCHED, 4);
    for (slot, mut entry) in [e0, e1, e2, e3].into_iter().enumerate() {
        entry.renderer_slot = slot as u32;
        rw.draw_table_mut(0).set_slot(
            slot as u32,
            1,
            DRAW_SLOT_NATIVE,
            ptr::null_mut(),
            0,
            0,
            &[entry],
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

    let params = NativeShadowEmitParams {
        stamp: 1,
        range_low: 0,
        range_high: 5000,
        use_queue: 1,
        optimize_state: 1,
        allow_auto_instancing: 1,
        srp_batcher_set_pass: 1,
        can_direct_emit: 1,
        default_rendering_layer_mask: 1,
        rendering_layer_str_id: 5,
        sequence_start: seq,
        ..Default::default()
    };
    let res = sort_and_emit_mixed(&mut rw, 0, &params, &[], &[]);
    assert_eq!(res.emitted_direct, 1);
    assert_eq!(res.segment_count, 1);
    let dt = rw.draw_table_mut(0);
    let seg = dt.segments[0];
    // e0+e1 merge contiguously to [0..72], then coalesce with non-contiguous e2 [100..136]
    // into one DrawIndexRanges multi-draw; e3 has a distinct rendering_layer_mask and stays separate.
    assert_eq!(seg.draw_commands, 2);
    assert_eq!(seg.draws, 2);
    assert_eq!(seg.internal_set_passes, 0);
    assert_eq!(seg.triangles, 48);
    assert_eq!(seg.vertices, 96);
    assert_eq!(dt.stream_bytes[0], GFX_OP_DRAW_INDEX_RANGES);
    let range_count = u32::from_le_bytes(dt.stream_bytes[1..5].try_into().unwrap());
    assert_eq!(range_count, 2);
    assert_eq!(
        u32::from_le_bytes(dt.stream_bytes[5..9].try_into().unwrap()),
        0
    );
    assert_eq!(
        u32::from_le_bytes(dt.stream_bytes[9..13].try_into().unwrap()),
        72
    );
    assert_eq!(
        u32::from_le_bytes(dt.stream_bytes[13..17].try_into().unwrap()),
        100
    );
    assert_eq!(
        u32::from_le_bytes(dt.stream_bytes[17..21].try_into().unwrap()),
        36
    );

    // Control: purely contiguous static-batched entries still emit single-range DrawIndexRange.
    {
        let dt_reset = rw.draw_table_mut(0);
        dt_reset.reset(2);
        dt_reset.sort_keys.clear();
    }
    let mut seq2 = 1i64;
    for (slot, mut entry) in [e0, e1].into_iter().enumerate() {
        entry.renderer_slot = slot as u32;
        rw.draw_table_mut(0).set_slot(
            slot as u32,
            2,
            DRAW_SLOT_NATIVE,
            ptr::null_mut(),
            0,
            0,
            &[entry],
            None,
            true,
            0,
            5000,
            true,
            0x8000_0000,
            0.0,
            0,
            0,
            &mut seq2,
        );
    }
    let params2 = NativeShadowEmitParams {
        stamp: 2,
        sequence_start: seq2,
        ..params
    };
    let res2 = sort_and_emit_mixed(&mut rw, 0, &params2, &[], &[]);
    assert_eq!(res2.emitted_direct, 1);
    let dt2 = rw.draw_table_mut(0);
    assert_eq!(dt2.segments[0].draw_commands, 1);
    assert_eq!(dt2.stream_bytes[0], GFX_OP_DRAW_INDEX_RANGE);
    assert_eq!(
        u32::from_le_bytes(dt2.stream_bytes[1..5].try_into().unwrap()),
        0
    );
    assert_eq!(
        u32::from_le_bytes(dt2.stream_bytes[5..9].try_into().unwrap()),
        72
    );
}

#[test]
fn auto_instancing_coalesces_matching_and_splits_on_mirrored_or_rlm() {
    let mut rw = RenderWorld::default();
    rw.draw_table_mut(0).reset(1);
    let mut seq = 1i64;
    let flags = ENTRY_FLAG_HAS_MODEL | ENTRY_FLAG_AUTO_INSTANCING;
    let e0 = make_entry(10, 0, 20, 1, 99, 0, 0, flags, 1);
    let e1 = make_entry(10, 0, 20, 1, 99, 0, 0, flags, 1);
    let e2 = make_entry(10, 0, 20, 1, 99, 0, 0, flags, 4);
    for (slot, mut entry) in [e0, e1, e2].into_iter().enumerate() {
        entry.renderer_slot = slot as u32;
        rw.draw_table_mut(0).set_slot(
            slot as u32,
            1,
            DRAW_SLOT_NATIVE,
            ptr::null_mut(),
            0,
            0,
            &[entry],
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

    let params = NativeShadowEmitParams {
        stamp: 1,
        range_low: 0,
        range_high: 5000,
        use_queue: 1,
        optimize_state: 1,
        allow_auto_instancing: 1,
        srp_batcher_set_pass: 1,
        can_direct_emit: 1,
        default_rendering_layer_mask: 1,
        rendering_layer_str_id: 7,
        sequence_start: seq,
        ..Default::default()
    };
    let res = sort_and_emit_mixed(&mut rw, 0, &params, &[], &[]);
    assert_eq!(res.segment_count, 1);
    let dt = rw.draw_table_mut(0);
    let seg = dt.segments[0];
    assert_eq!(seg.draw_commands, 2);
    assert_eq!(seg.triangles, 36);
    assert_eq!(dt.stream_bytes[0], GFX_OP_INSTANCED_BATCH);
    let inst_count = u32::from_le_bytes(dt.stream_bytes[1..5].try_into().unwrap());
    assert_eq!(inst_count, 2);
    assert_eq!(res.stream_bytes_len, 6 + 128 + 134 + 155);
}

#[test]
fn mixed_native_and_fallback_interleaves_segments_in_exact_sort_order() {
    let mut rw = RenderWorld::default();
    rw.draw_table_mut(0).reset(1);
    let mut seq = 1i64;
    let mut e_low = make_entry(10, 0, 20, 1, 10, 0, 0, ENTRY_FLAG_HAS_MODEL, 1);
    e_low.queue = 2000;
    e_low.queue_key = 2000u32 ^ 0x8000_0000;
    e_low.renderer_slot = 1;
    let mut e_high = make_entry(11, 0, 21, 2, 11, 0, 0, ENTRY_FLAG_HAS_MODEL, 1);
    e_high.queue = 2450;
    e_high.queue_key = 2450u32 ^ 0x8000_0000;
    e_high.renderer_slot = 0;

    rw.draw_table_mut(0).set_slot(
        0,
        1,
        DRAW_SLOT_NATIVE,
        ptr::null_mut(),
        0,
        0,
        &[e_high],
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
    rw.draw_table_mut(0).set_slot(
        1,
        1,
        DRAW_SLOT_NATIVE,
        ptr::null_mut(),
        0,
        0,
        &[e_low],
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

    let fb_mid = NativeSortKey {
        high_key: 0,
        queue_dist: ((2200u32 ^ 0x8000_0000) as u64) << 32 | 0x8000_0000,
        variant_key: 0,
        state_mat: 0,
        mesh: 0,
        sequence: seq,
        shader_id: 1u32 ^ 0x8000_0000,
        submesh_or_index_start: 0,
        index: !0,
        queue: 2200,
        ..Default::default()
    };
    let params = NativeShadowEmitParams {
        stamp: 1,
        range_low: 0,
        range_high: 5000,
        use_queue: 1,
        optimize_state: 1,
        allow_auto_instancing: 1,
        srp_batcher_set_pass: 1,
        can_direct_emit: 0,
        default_rendering_layer_mask: 1,
        rendering_layer_str_id: 1,
        sequence_start: seq + 1,
        ..Default::default()
    };
    let res = sort_and_emit_mixed(&mut rw, 0, &params, &[fb_mid], &[]);
    assert_eq!(res.segment_count, 3);
    let dt = rw.draw_table_mut(0);
    assert_eq!(dt.segments[0].fallback_index, -1);
    assert_eq!(dt.segments[0].first_material, 20);
    assert_eq!(dt.segments[1].fallback_index, 0);
    assert_eq!(dt.segments[2].fallback_index, -1);
    assert_eq!(dt.segments[2].first_material, 21);
}

#[test]
fn wind_profile_emission_batching_and_reuse_properties() {
    let mut rw = RenderWorld::default();
    rw.wind_profiles.set(
        &[
            NativeWindProfileRange { offset: 0, len: 0 },
            NativeWindProfileRange { offset: 0, len: 2 },
            NativeWindProfileRange { offset: 2, len: 2 },
        ],
        &[
            NativeWindProp {
                str_id: 71,
                value: [1.0, 2.0, 3.0, 4.0],
            },
            NativeWindProp {
                str_id: 72,
                value: [5.0, 6.0, 7.0, 8.0],
            },
            NativeWindProp {
                str_id: 71,
                value: [9.0, 10.0, 11.0, 12.0],
            },
            NativeWindProp {
                str_id: 72,
                value: [13.0, 14.0, 15.0, 16.0],
            },
        ],
    );

    let dt = rw.draw_table_mut(0);
    dt.reset(1);
    let mut seq = 0i64;
    let e0 = make_entry(
        10,
        0,
        20,
        100,
        1,
        0,
        0,
        ENTRY_FLAG_HAS_MODEL | ENTRY_FLAG_AUTO_INSTANCING,
        1,
    );
    let l1 = NativeSlotLighting {
        wind_profile_id: 1,
        ..Default::default()
    };
    let l2 = NativeSlotLighting {
        wind_profile_id: 2,
        ..Default::default()
    };

    // 1. Two compatible trees with wind_profile_id=1 coalesce into one instanced batch,
    //    while a third tree with wind_profile_id=2 splits into its own draw (even in shadow pass).
    dt.set_slot(
        0,
        1,
        DRAW_SLOT_NATIVE,
        ptr::null_mut(),
        0,
        0,
        &[e0],
        Some(&l1),
        true,
        0,
        5000,
        true,
        0,
        0.0,
        0,
        0,
        &mut seq,
    );
    dt.set_slot(
        1,
        1,
        DRAW_SLOT_NATIVE,
        ptr::null_mut(),
        0,
        0,
        &[NativeDrawEntry {
            renderer_slot: 1,
            ..e0
        }],
        Some(&l1),
        true,
        0,
        5000,
        true,
        0,
        0.0,
        0,
        0,
        &mut seq,
    );
    dt.set_slot(
        2,
        1,
        DRAW_SLOT_NATIVE,
        ptr::null_mut(),
        0,
        0,
        &[NativeDrawEntry {
            renderer_slot: 2,
            ..e0
        }],
        Some(&l2),
        true,
        0,
        5000,
        true,
        0,
        0.0,
        0,
        0,
        &mut seq,
    );

    let params = NativeShadowEmitParams {
        sequence_start: 0,
        stamp: 1,
        range_low: 0,
        range_high: 5000,
        sorting_criteria: SORT_CRITERIA_NONE,
        per_object_data: 0,
        global_keyword_bits: 0,
        default_rendering_layer_mask: 1,
        rendering_layer_str_id: 0,
        use_queue: 1,
        optimize_state: 0,
        allow_auto_instancing: 1,
        srp_batcher_set_pass: 0,
        can_direct_emit: 1,
        pass_mode: PASS_MODE_SRP_TAGGED,
        direct_submit: 0,
        all_sorting_layers: 1,
        sorting_layer_min: 0,
        sorting_layer_max: 0,
        is_shadows: 1,
        has_scissor: 0,
        _pad0: [0; 2],
        scissor: [0.0; 4],
    };
    let mut res = NativeShadowEmitResult::default();
    emit_sorted_segments(&mut rw, 0, &params, seq, &mut res);
    assert_eq!(res.segment_count, 1);
    let seg = rw.draw_tables[0].segments[0];
    assert_eq!(
        seg.draw_commands, 2,
        "matching wind profiles coalesce, mismatched split"
    );
    // Batch 1: 6 + 2*64 (InstancedBatch) + 134 (Draw) + 2*21 (2 wind vec4s) = 310
    // Draw 2: 134 (Draw) + 2*21 (2 wind vec4s) = 176 -> total 486
    assert_eq!(res.stream_bytes_len, (6 + 128 + 134 + 42) + (134 + 42));

    // 2. Non-instanced consecutive draws with identical wind profile emit DRAW_FLAG_REUSE_PROPERTIES,
    //    and a fallback segment boundary resets reuse state so the next segment starts fresh.
    let dt = rw.draw_table_mut(0);
    dt.reset(2);
    dt.sort_keys.clear();
    seq = 0;
    let non_inst = make_entry(10, 0, 20, 100, 1, 0, 0, ENTRY_FLAG_HAS_MODEL, 1);
    for slot in 0..3u32 {
        dt.set_slot(
            slot,
            2,
            DRAW_SLOT_NATIVE,
            ptr::null_mut(),
            0,
            0,
            &[NativeDrawEntry {
                renderer_slot: slot,
                ..non_inst
            }],
            Some(&l1),
            true,
            0,
            5000,
            true,
            0,
            0.0,
            0,
            0,
            &mut seq,
        );
    }
    // Insert a fallback key between slot 1 and slot 2 by overriding sequence order.
    dt.sort_keys[2].sequence = 10;
    dt.sort_keys.push(NativeSortKey {
        sequence: 5,
        index: !0i32,
        ..Default::default()
    });
    let params_no_inst = NativeShadowEmitParams {
        allow_auto_instancing: 0,
        stamp: 2,
        ..params
    };
    let mut res2 = NativeShadowEmitResult::default();
    emit_sorted_segments(&mut rw, 0, &params_no_inst, seq, &mut res2);
    assert_eq!(res2.segment_count, 3);
    let bytes = &rw.draw_tables[0].stream_bytes;
    let seg0 = rw.draw_tables[0].segments[0];
    let seg2 = rw.draw_tables[0].segments[2];
    // Segment 0: draw 0 = 134 + 42 = 176 bytes (flags=0), draw 1 = 130 bytes (flags=32, reused!).
    assert_eq!(seg0.byte_len, 176 + 130);
    assert_eq!(bytes[seg0.byte_offset as usize + 113], 0);
    assert_eq!(
        bytes[seg0.byte_offset as usize + 176 + 113],
        GFX_DRAW_FLAG_REUSE_PROPERTIES
    );
    // Segment 2 (after fallback): MUST NOT emit REUSE_PROPERTIES on its first draw!
    assert_eq!(seg2.byte_len, 176);
    assert_eq!(bytes[seg2.byte_offset as usize + 113], 0);
}

#[test]
fn tagged_state_overrides_emit_switch_coalesce_and_reset() {
    let mut rw = RenderWorld::default();
    let table_id = 1u32;
    rw.draw_table_mut(table_id).reset(1);

    let block1 = NativeStateOverride {
        mask: 8, // Stencil
        stencil_enabled: 1,
        stencil_ref: 0x04,
        stencil_read_mask: 0xFF,
        stencil_write_mask: 0x0F,
        stencil: [8, 2, 0, 0, 8, 2, 0, 0],
        ..Default::default()
    };
    let block2 = NativeStateOverride {
        mask: 4, // Depth
        zwrite: 0,
        ztest: 6,
        ..Default::default()
    };
    rw.draw_table_mut(table_id)
        .set_tagged_blocks(&[block1, block2]);

    let make_entry = |slot: u32, start: u32, count: u32, tagged_idx: u32| NativeDrawEntry {
        mesh_handle: 100,
        material_handle: 200,
        material_slot: 0,
        renderer_slot: slot,
        queue: 2000,
        queue_key: 2000u32 ^ 0x8000_0000,
        pass_count: 1,
        triangles: 2,
        vertices: 4,
        sb_index_start: start,
        sb_index_count: count,
        submesh_or_index_start: start,
        flags: ENTRY_FLAG_IS_STATIC_BATCHED | ENTRY_FLAG_ROOTLESS_STATIC,
        rendering_layer_mask: 1,
        tagged_block_idx: tagged_idx,
        model: IDENTITY_MATRIX,
        ..Default::default()
    };

    let mut seq = 1i64;
    // Draws 0 & 1 share tagged_block_idx=1 and same mesh/material -> coalesce into 1 DrawIndexRanges.
    // Draw 2 has tagged_block_idx=2 -> must NOT coalesce with 0 & 1 and must switch override.
    // Draw 3 has tagged_block_idx=0 -> must emit StateOverride(None) when switching from block 2.
    let entries = [
        make_entry(0, 0, 6, 1),
        make_entry(1, 12, 6, 1),
        make_entry(2, 24, 6, 2),
        make_entry(3, 36, 6, 0),
    ];
    for (idx, e) in entries.iter().enumerate() {
        rw.draw_table_mut(table_id).set_slot(
            idx as u32,
            1,
            DRAW_SLOT_NATIVE,
            ptr::null_mut(),
            0,
            0,
            std::slice::from_ref(e),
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

    let params = NativeShadowEmitParams {
        sequence_start: seq,
        stamp: 1,
        range_low: 0,
        range_high: 5000,
        sorting_criteria: SORT_CRITERIA_NONE,
        default_rendering_layer_mask: 1,
        pass_mode: PASS_MODE_SRP_TAGGED,
        srp_batcher_set_pass: 1,
        can_direct_emit: 1,
        ..Default::default()
    };

    // Insert a fallback key between draw 2 (index 2) and draw 3 (index 3) to test segment reset.
    let fb_key = NativeSortKey {
        sequence: rw.draw_table_mut(table_id).sort_keys[2].sequence + 1,
        index: !0,
        ..Default::default()
    };
    rw.draw_table_mut(table_id).sort_keys[3].sequence += 2;
    rw.draw_table_mut(table_id).sort_keys.insert(3, fb_key);

    let mut out = NativeShadowEmitResult::default();
    emit_sorted_segments(&mut rw, table_id as usize, &params, seq + 10, &mut out);

    let dt = &rw.draw_tables[table_id as usize];
    assert_eq!(dt.segments.len(), 3, "expected native + fallback + native");
    assert_eq!(
        dt.segments[0].draw_commands, 2,
        "draws 0+1 coalesce (1) + draw 2 (1)"
    );
    assert_eq!(dt.segments[1].fallback_index, 0);
    assert_eq!(dt.segments[2].draw_commands, 1, "draw 3 alone");

    // Verify Segment 0 starts with StateOverride(Some(block1)), switches to block2, and ends with StateOverride(None).
    let seg0 = &dt.stream_bytes[dt.segments[0].byte_offset as usize
        ..(dt.segments[0].byte_offset + dt.segments[0].byte_len) as usize];
    assert_eq!(seg0[0], GFX_OP_STATE_OVERRIDE);
    assert_eq!(seg0[1], 1);
    assert_eq!(u32::from_le_bytes(seg0[2..6].try_into().unwrap()), 8);
    assert_eq!(seg0[26], 0x04, "stencil_ref must match block1");
    assert_eq!(
        &seg0[seg0.len() - 2..],
        &[GFX_OP_STATE_OVERRIDE, 0],
        "segment closing before fallback must emit StateOverride(None)"
    );

    // Verify block2 appears inside seg0 before draw 2.
    let mut found_block2 = false;
    for w in seg0.windows(6) {
        if w[0] == GFX_OP_STATE_OVERRIDE
            && w[1] == 1
            && u32::from_le_bytes(w[2..6].try_into().unwrap()) == 4
        {
            found_block2 = true;
            break;
        }
    }
    assert!(
        found_block2,
        "expected StateOverride(Some(block2)) before draw 2"
    );

    // Verify Segment 2 (tagged_block_idx == 0) emits NO StateOverride at all.
    let seg2 = &dt.stream_bytes[dt.segments[2].byte_offset as usize
        ..(dt.segments[2].byte_offset + dt.segments[2].byte_len) as usize];
    assert_ne!(seg2[0], GFX_OP_STATE_OVERRIDE);
}

#[test]
fn active_scissor_emits_clip_flag_and_rect_preserving_reuse_properties() {
    let mut rw = RenderWorld::default();
    rw.draw_string_ids.rendering_layer = 9;
    let tid = 0usize;
    rw.draw_tables.resize_with(1, DrawTable::default);

    let e0 = NativeDrawEntry {
        mesh_handle: 101,
        material_handle: 201,
        material_slot: 0,
        submesh: 0,
        explicit_pass: -3,
        forward_add_pass: -1,
        pass_count: 1,
        queue: 2000,
        triangles: 12,
        vertices: 24,
        sb_index_start: 0,
        sb_index_count: 0,
        rendering_layer_mask: 2,
        renderer_slot: 0,
        flags: 0,
        model: IDENTITY_MATRIX,
        ..Default::default()
    };
    let e1 = NativeDrawEntry {
        mesh_handle: 102,
        renderer_slot: 1,
        ..e0
    };
    rw.draw_tables[tid].entries = vec![e0, e1];
    rw.draw_tables[tid].sort_keys = vec![
        NativeSortKey {
            index: 0,
            sequence: 1,
            ..Default::default()
        },
        NativeSortKey {
            index: 1,
            sequence: 2,
            ..Default::default()
        },
    ];

    let scissor = [128.0f32, 256.0, 512.0, 512.0];
    let params = NativeShadowEmitParams {
        can_direct_emit: 1,
        default_rendering_layer_mask: 1,
        rendering_layer_str_id: 9,
        is_shadows: 1,
        has_scissor: 1,
        scissor,
        ..Default::default()
    };
    let mut out = NativeShadowEmitResult::default();
    emit_sorted_segments(&mut rw, tid, &params, 10, &mut out);

    let dt = &rw.draw_tables[tid];
    assert_eq!(dt.segments.len(), 1);
    assert_eq!(dt.segments[0].draw_commands, 2);
    let bytes = &dt.stream_bytes;
    // First draw: header (134) + 1 Vec4 property (4 id + 1 kind + 16 payload = 21) = 155 bytes.
    assert_eq!(bytes[0], GFX_OP_DRAW);
    assert_eq!(bytes[113], GFX_DRAW_FLAG_CLIP);
    for k in 0..4 {
        let v = f32::from_le_bytes(bytes[114 + k * 4..118 + k * 4].try_into().unwrap());
        assert_eq!(v, scissor[k]);
    }
    // Second draw reuses identical property payload and MUST preserve GFX_DRAW_FLAG_CLIP.
    let off2 = 134 + 21;
    assert_eq!(bytes[off2], GFX_OP_DRAW);
    assert_eq!(
        bytes[off2 + 113],
        GFX_DRAW_FLAG_CLIP | GFX_DRAW_FLAG_REUSE_PROPERTIES
    );
    for k in 0..4 {
        let v = f32::from_le_bytes(
            bytes[off2 + 114 + k * 4..off2 + 118 + k * 4]
                .try_into()
                .unwrap(),
        );
        assert_eq!(v, scissor[k]);
    }
}
