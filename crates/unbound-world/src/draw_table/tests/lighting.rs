use super::super::lighting::compute_builtin_spherical_sh;
use super::super::types::{LIGHT_TYPE_DIRECTIONAL, RENDER_MODE_FORCE_PIXEL};
use super::*;
use crate::light_indexing::NativePreparedLight;
use crate::render_world::{RENDERER_FLAG_LIGHTMAPPED, RenderWorld};

#[test]
fn per_object_data_emits_lights_lightmaps_probes_and_reflections() {
    let mut rw = RenderWorld::default();
    rw.draw_string_ids = make_string_ids();
    let s0 = rw.renderers.add(
        RENDERER_FLAG_ALIVE | RENDERER_FLAG_LIGHTMAPPED,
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
        [0.0, 0.0, 2.0],
        [1.0; 3],
    );
    let s1 = rw.renderers.add(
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
        [0.0, 0.0, 50.0], // outside point light range!
        [1.0; 3],
    );

    let point_light = NativePreparedLight {
        mapped_index: 3,
        light_type: 2, // Point
        culling_mask: !0,
        in_lightmap: 0,
        position: [0.0, 0.0, 2.0],
        range_sq: 25.0,
        falloff_factor: 1.0,
        brightness: 2.0,
        ..Default::default()
    };
    rw.per_object_lights
        .set(true, true, false, !0, false, &[point_light], &[], &[], &[]);

    rw.draw_table_mut(3).reset(1);
    let mut seq = 1i64;
    let mut e0 = make_entry(10, 0, 20, 1, 1, 0, 0, ENTRY_FLAG_HAS_MODEL, 1);
    e0.renderer_slot = s0;
    let lm_lighting = NativeSlotLighting {
        flags: SLOT_LIGHT_HAS_LIGHTMAP | SLOT_LIGHT_ZERO_SH | SLOT_LIGHT_HAS_REFLECTION,
        lightmap_index: 0,
        keyword_bits: KW_BIT_LIGHTMAP_ON,
        lightmap_color: 901,
        lightmap_st: [0.5, 0.5, 0.25, 0.25],
        lightmap_hdr: [1.0, 1.0, 0.0, 0.0],
        spec_cube0: 902,
        spec_cube1: 903,
        ..Default::default()
    };
    rw.draw_table_mut(3).set_slot(
        s0,
        1,
        DRAW_SLOT_NATIVE,
        ptr::null_mut(),
        0,
        0,
        &[e0],
        Some(&lm_lighting),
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

    let mut e1 = make_entry(11, 0, 21, 2, 2, 0, 0, ENTRY_FLAG_HAS_MODEL, 1);
    e1.renderer_slot = s1;
    let sh_lighting = NativeSlotLighting {
        flags: SLOT_LIGHT_HAS_SH | SLOT_LIGHT_HAS_OCCLUSION,
        lightmap_index: -1,
        sh: [[0.1, 0.2, 0.3, 0.4]; 7],
        probes_occlusion: [1.0, 0.5, 1.0, 1.0],
        ..Default::default()
    };
    rw.draw_table_mut(3).set_slot(
        s1,
        1,
        DRAW_SLOT_NATIVE,
        ptr::null_mut(),
        0,
        0,
        &[e1],
        Some(&sh_lighting),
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

    let p = NativeVisibleEmitParams {
        stamp: 1,
        layer_mask: 1,
        rendering_layer_mask: 1,
        range_low: 0,
        range_high: 5000,
        sorting_criteria: SORT_CRITERIA_RENDER_QUEUE | SORT_CRITERIA_OPTIMIZE_STATE_CHANGES,
        per_object_data: PER_OBJECT_LIGHT_DATA
            | PER_OBJECT_LIGHT_INDICES
            | PER_OBJECT_LIGHTMAPS
            | PER_OBJECT_LIGHT_PROBE
            | PER_OBJECT_OCCLUSION_PROBE
            | PER_OBJECT_REFLECTION_PROBES,
        use_queue: 1,
        optimize_state: 1,
        can_direct_emit: 1,
        all_sorting_layers: 1,
        default_rendering_layer_mask: 1,
        rendering_layer_str_id: 1,
        sequence_start: 1,
        ..Default::default()
    };
    let res = unsafe { collect_and_emit_visible(&mut rw, 3, &[s0, s1], &p) };
    assert_eq!(res.emitted_direct, 1);
    let dt = rw.draw_table_mut(3);
    assert_eq!(dt.segments[0].draw_commands, 2);
    // Must have toggled LIGHTMAP_ON (kw_ids[1] = 28) ON before s0 and OFF before s1!
    let bytes = &dt.stream_bytes;
    let kw_on = [GFX_OP_KEYWORD, 28, 0, 0, 0, 1];
    let kw_off = [GFX_OP_KEYWORD, 28, 0, 0, 0, 0];
    assert!(bytes.windows(6).any(|w| w == kw_on));
    assert!(bytes.windows(6).any(|w| w == kw_off));
}

#[test]
fn builtin_rp_forward_base_add_and_shadow_caster_passes() {
    let mut rw = RenderWorld::default();
    rw.draw_string_ids = make_string_ids();
    let s0 = rw.renderers.add(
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
        [0.0, 0.0, 2.0],
        [1.0; 3],
    );
    let point = NativeBuiltinLight {
        tex0: 777,
        tex_b0: 0,
        prepared: NativePreparedLight {
            mapped_index: 0,
            light_type: 2, // Point
            culling_mask: !0,
            position: [0.0, 0.0, 2.0],
            range_sq: 100.0,
            falloff_factor: 0.25,
            brightness: 2.0,
            ..Default::default()
        },
        world_to_light: IDENTITY_MATRIX,
        color: [1.0, 0.5, 0.25, 1.0],
        occlusion_selector: [1.0, 0.0, 0.0, 0.0],
        range: 10.0,
        render_mode: RENDER_MODE_FORCE_PIXEL,
        kw_kind: 0, // POINT
        is_main: 0,
        ..Default::default()
    };
    rw.builtin_lights.set(4, true, [[0.0; 4]; 7], &[point]);

    rw.draw_table_mut(4).reset(1);
    let mut seq = 1i64;
    let mut e = make_entry(
        10,
        0,
        20,
        1,
        1,
        0,
        0,
        ENTRY_FLAG_HAS_MODEL | ENTRY_FLAG_IS_LIT | ENTRY_FLAG_RECEIVES_SHADOWS,
        1,
    );
    e.renderer_slot = s0;
    e.explicit_pass = 2; // e.g., ShadowCaster pass index 2
    e.forward_add_pass = 1;
    rw.draw_table_mut(4).set_slot(
        s0,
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

    // 1. Built-in ForwardBase + ForwardAdd: must emit 2 draws (ForwardBase=-1 + ForwardAdd=1)
    // with SHADOWS_SCREEN (kw_ids[7]=34) on ForwardBase and POINT (kw_add_light[0]=47) on ForwardAdd!
    let p_fwd = NativeVisibleEmitParams {
        stamp: 1,
        layer_mask: 1,
        rendering_layer_mask: 1,
        range_low: 0,
        range_high: 2500,
        sorting_criteria: SORT_MODE_BUILTIN_CAMERA,
        pass_mode: PASS_MODE_BUILTIN_FORWARD,
        use_queue: 1,
        can_direct_emit: 1,
        all_sorting_layers: 1,
        sequence_start: 1,
        ..Default::default()
    };
    let res = unsafe { collect_and_emit_visible(&mut rw, 4, &[s0], &p_fwd) };
    assert_eq!(res.emitted_direct, 1);
    let dt = rw.draw_table_mut(4);
    assert_eq!(dt.segments[0].draw_commands, 2);
    assert_eq!(dt.segments[0].draws, 2);
    let shadows_on = [GFX_OP_KEYWORD, 34, 0, 0, 0, 1];
    let point_on = [GFX_OP_KEYWORD, 47, 0, 0, 0, 1];
    let point_off = [GFX_OP_KEYWORD, 47, 0, 0, 0, 0];
    assert!(dt.stream_bytes.windows(6).any(|w| w == shadows_on));
    assert!(dt.stream_bytes.windows(6).any(|w| w == point_on));
    assert!(dt.stream_bytes.windows(6).any(|w| w == point_off));

    // 2. Built-in Explicit pass (ShadowCaster / Deferred / DepthNormals): emits 1 draw with explicit_pass=2!
    let p_exp = NativeVisibleEmitParams {
        pass_mode: PASS_MODE_EXPLICIT,
        ..p_fwd
    };
    let res2 = unsafe { collect_and_emit_visible(&mut rw, 4, &[s0], &p_exp) };
    assert_eq!(res2.emitted_direct, 1);
    let dt = rw.draw_table_mut(4);
    assert_eq!(dt.segments[0].draw_commands, 1);
    assert_eq!(dt.stream_bytes[0], GFX_OP_DRAW);
    let pass_written = i32::from_le_bytes(dt.stream_bytes[21..25].try_into().unwrap());
    assert_eq!(pass_written, 2);
}

#[test]
fn builtin_forward_transparent_queue_does_not_enable_screen_shadows() {
    let mut rw = RenderWorld::default();
    rw.draw_string_ids = make_string_ids();
    let s_opaque = rw.renderers.add(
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
        [0.0, 0.0, 2.0],
        [1.0; 3],
    );
    let s_transparent = rw.renderers.add(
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
        [0.0, 0.0, 3.0],
        [1.0; 3],
    );
    let s_transparent_boundary = rw.renderers.add(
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
        [0.0, 0.0, 4.0],
        [1.0; 3],
    );
    rw.builtin_lights.set(5, true, [[0.0; 4]; 7], &[]);

    rw.draw_table_mut(5).reset(3);
    let mut seq = 1i64;
    let mut e_opaque = make_entry(
        10,
        0,
        20,
        1,
        1,
        0,
        0,
        ENTRY_FLAG_HAS_MODEL | ENTRY_FLAG_IS_LIT | ENTRY_FLAG_RECEIVES_SHADOWS,
        1,
    );
    e_opaque.renderer_slot = s_opaque;
    e_opaque.queue = 2500;
    rw.draw_table_mut(5).set_slot(
        s_opaque,
        1,
        DRAW_SLOT_NATIVE,
        ptr::null_mut(),
        0,
        0,
        &[e_opaque],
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

    let mut e_transparent = make_entry(
        11,
        0,
        21,
        1,
        1,
        0,
        0,
        ENTRY_FLAG_HAS_MODEL | ENTRY_FLAG_IS_LIT | ENTRY_FLAG_RECEIVES_SHADOWS,
        1,
    );
    e_transparent.renderer_slot = s_transparent;
    e_transparent.queue = 3001;
    rw.draw_table_mut(5).set_slot(
        s_transparent,
        1,
        DRAW_SLOT_NATIVE,
        ptr::null_mut(),
        0,
        0,
        &[e_transparent],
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

    let mut e_transparent_boundary = make_entry(
        12,
        0,
        22,
        1,
        1,
        0,
        0,
        ENTRY_FLAG_HAS_MODEL | ENTRY_FLAG_IS_LIT | ENTRY_FLAG_RECEIVES_SHADOWS,
        1,
    );
    e_transparent_boundary.renderer_slot = s_transparent_boundary;
    e_transparent_boundary.queue = 2501;
    rw.draw_table_mut(5).set_slot(
        s_transparent_boundary,
        1,
        DRAW_SLOT_NATIVE,
        ptr::null_mut(),
        0,
        0,
        &[e_transparent_boundary],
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

    let shadows_on = [GFX_OP_KEYWORD, 34, 0, 0, 0, 1];

    // Control: opaque queue cutoff (2500 == RenderQueue.GeometryLast) enables SHADOWS_SCREEN.
    let p_opaque = NativeVisibleEmitParams {
        stamp: 1,
        layer_mask: 1,
        rendering_layer_mask: 1,
        range_low: 0,
        range_high: 2500,
        sorting_criteria: SORT_MODE_BUILTIN_CAMERA,
        pass_mode: PASS_MODE_BUILTIN_FORWARD,
        use_queue: 1,
        can_direct_emit: 1,
        all_sorting_layers: 1,
        sequence_start: 1,
        ..Default::default()
    };
    let res_opaque = unsafe { collect_and_emit_visible(&mut rw, 5, &[s_opaque], &p_opaque) };
    assert_eq!(res_opaque.emitted_direct, 1);
    assert!(
        rw.draw_table_mut(5)
            .stream_bytes
            .windows(6)
            .any(|w| w == shadows_on),
        "opaque Built-in Forward receiver (queue 2500) must enable SHADOWS_SCREEN"
    );

    // Transparent boundary (2501) and transparent queue (3001) must NOT enable SHADOWS_SCREEN
    // because Built-in RP transparent renderers do not write _CameraDepthTexture.
    let p_transparent = NativeVisibleEmitParams {
        range_low: 2501,
        range_high: 5000,
        ..p_opaque
    };
    for (slot, queue_label) in [(s_transparent_boundary, 2501), (s_transparent, 3001)] {
        let res_transparent =
            unsafe { collect_and_emit_visible(&mut rw, 5, &[slot], &p_transparent) };
        assert_eq!(res_transparent.emitted_direct, 1);
        assert!(
            !rw.draw_table_mut(5)
                .stream_bytes
                .windows(6)
                .any(|w| w == shadows_on),
            "transparent-queue Built-in Forward receiver (queue {queue_label}) must not enable SHADOWS_SCREEN"
        );
    }
}

#[test]
fn builtin_spherical_sh_matches_unity_irradiance_and_probe_blending_invalidates_on_move() {
    // 1. Verify directional spherical harmonic light matches Unity's `SphericalHarmonicsL2`
    // (16/17 irradiance normalization + L2 zonal `(z^2 - 1/3)` offset).
    let mut rw = RenderWorld::default();
    let slot = rw.renderers.add(
        0,
        0,
        1,
        1,
        0,
        -1,
        0,
        0,
        ptr::null_mut(),
        0,
        [0.0; 3],
        [0.5; 3],
        [0.0; 3],
        [0.5; 3],
    );
    let dir_light = NativeBuiltinLight {
        tex0: 0,
        tex_b0: 0,
        prepared: crate::light_indexing::NativePreparedLight {
            light_type: LIGHT_TYPE_DIRECTIONAL,
            culling_mask: -1,
            ..Default::default()
        },
        world_to_light: IDENTITY_MATRIX,
        color: [1.0, 0.5, 0.25, 1.0],
        occlusion_selector: [0.0; 4],
        // Light forward = (0, 0, -1) => direction to light = (0, 0, +1).
        forward: [0.0, 0.0, -1.0],
        range: 10.0,
        render_mode: 0,
        kw_kind: 2,
        is_main: 0,
        color_is_gamma: 0,
        _pad0: 0,
    };
    let mut store = BuiltinLightStore::default();
    store.set(0, false, [[0.0; 4]; 7], &[dir_light]);
    store.spherical_indices.push((0, 1.0));
    let sh = compute_builtin_spherical_sh(&store, &rw.renderers, slot as usize);
    // For dir = (0, 0, 1), col = (1, 0.5, 0.25), intensity = 0.5 (scale = 1.0):
    // c0 = 2.956793 * 0.2820948 * 0.28209478 = 0.23529412 (= 4/17)
    // c2 = 2.956793 * 0.48860252 * 0.32573497 = 0.47058824 (= 8/17)
    // c6 = 2.956793 * (2/3 * 0.9461747) * 0.07884789 = 0.14705883 (= 5/34)
    // SHAr = (0, 0, c2, c0 - c6), SHBr = (0, 0, 3*c6, 0), SHC = (0, 0, 0, 0)
    assert!(
        (sh[0][2] - (8.0 / 17.0)).abs() < 1e-5,
        "SHAr.z={}",
        sh[0][2]
    );
    assert!(
        (sh[0][3] - ((4.0 / 17.0) - (5.0 / 34.0))).abs() < 1e-5,
        "SHAr.w={}",
        sh[0][3]
    );
    assert!(
        (sh[3][2] - (15.0 / 34.0)).abs() < 1e-5,
        "SHBr.z={}",
        sh[3][2]
    );
    // Control at z = 0 (dir = (1, 0, 0)): SHAr.w MUST be positive (~0.30882353), NOT negative!
    store.lights[0].forward = [-1.0, 0.0, 0.0];
    let sh_x = compute_builtin_spherical_sh(&store, &rw.renderers, slot as usize);
    assert!(
        (sh_x[0][3] - (21.0 / 68.0)).abs() < 1e-5,
        "SHAr.w(x)={}",
        sh_x[0][3]
    );
    assert!(
        (sh_x[3][2] - (-15.0 / 68.0)).abs() < 1e-5,
        "SHBr.z(x)={}",
        sh_x[3][2]
    );

    // 2. Verify `SLOT_LIGHT_USES_PROBE_BLENDING` invalidates cached slot on transform move.
    unsafe {
        let header = crate::world::create_root(false, 200, 4);
        let child = crate::hierarchy::append_node(
            &mut *header,
            0,
            [0.0, 0.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
            [1.0, 1.0, 1.0],
            1,
            1,
            0,
            201,
        ) as u32;
        crate::hierarchy::ensure_world(&mut *header, child, true);
        let ver0 = *(*header).versions.add(child as usize);

        let mut dt = DrawTable::default();
        let entry = make_entry(10, 20, 2000, 1, 0, 0, 0, ENTRY_FLAG_HAS_MODEL, 1);
        let mut seq = 0i64;
        let probe_light = NativeSlotLighting {
            flags: SLOT_LIGHT_USES_PROBE_BLENDING | SLOT_LIGHT_HAS_SH,
            ..Default::default()
        };
        // Slot 0: uses probe blending; Slot 1 (control): static/no probe blending.
        dt.set_slot(
            0,
            1,
            DRAW_SLOT_NATIVE,
            header,
            child,
            ver0,
            &[entry],
            Some(&probe_light),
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
        dt.set_slot(
            1,
            1,
            DRAW_SLOT_NATIVE,
            header,
            child,
            ver0,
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
        // Stationary: both stay cached.
        assert!(dt.refresh_slot_transform(0, true));
        assert!(dt.refresh_slot_transform(1, true));

        // Move node -> version increments: probe-blended slot invalidates (false), control updates in-place (true).
        *(*header).local_pos.add(child as usize) = [5.0, 0.0, 0.0];
        crate::hierarchy::mark_subtree_dirty(&mut *header, child, true);
        assert!(!dt.refresh_slot_transform(0, true));
        assert!(dt.refresh_slot_transform(1, true));
        crate::world::destroy_hierarchy(header);
    }

    // 3. Verify `SortingGroupTable::sync` clears stale `level_ranges` on shrink.
    let mut sgt = crate::render_world::SortingGroupTable::default();
    let g = crate::render_world::NativeSortingGroupDesc {
        instance_id: 1,
        sorting_layer_value: 2,
        sorting_order: 3,
        parent_group_slot: -1,
        enabled: 1,
        ..Default::default()
    };
    sgt.sync(&[g, g]);
    sgt.prepare_for_camera([0.0; 3], [0.0, 0.0, 1.0], 0, true);
    assert_eq!(sgt.level_range(0), (0, 1));
    sgt.sync(&[g]);
    assert_eq!(sgt.level_range(0), (0, 0));
}

#[test]
fn builtin_spherical_sh_converts_gamma_colors_to_linear_and_preserves_linear_control() {
    let mut rw = RenderWorld::default();
    let slot = rw.renderers.add(
        0,
        0,
        1,
        1,
        0,
        -1,
        0,
        0,
        ptr::null_mut(),
        0,
        [0.0; 3],
        [0.5; 3],
        [0.0; 3],
        [0.5; 3],
    );

    // 1. Gamma directional light spanning sRGB above knee (0.5), below knee (0.02), and HDR (1.5).
    let gamma_color = [0.5f32, 0.02f32, 1.5f32, 1.0f32];
    let expected_linear = [
        crate::particle_mesh::color::gamma_to_linear_space(gamma_color[0]),
        crate::particle_mesh::color::gamma_to_linear_space(gamma_color[1]),
        crate::particle_mesh::color::gamma_to_linear_space(gamma_color[2]),
    ];
    let dir_gamma = NativeBuiltinLight {
        prepared: NativePreparedLight {
            light_type: LIGHT_TYPE_DIRECTIONAL,
            culling_mask: -1,
            ..Default::default()
        },
        world_to_light: IDENTITY_MATRIX,
        color: gamma_color,
        // forward = (0, 0, -1) => direction toward light = (0, 0, +1).
        forward: [0.0, 0.0, -1.0],
        range: 10.0,
        kw_kind: 2,
        color_is_gamma: 1,
        ..Default::default()
    };
    let mut store = BuiltinLightStore::default();
    store.set(0, false, [[0.0; 4]; 7], &[dir_gamma]);
    store.spherical_indices.push((0, 1.0));
    let sh_gamma = compute_builtin_spherical_sh(&store, &rw.renderers, slot as usize);

    // For dir = (0, 0, 1), unit linear color yields:
    // SHAr.z = 8/17, SHAr.w = 4/17 - 5/34 = 3/34, SHBr.z = 15/34.
    // Evaluating ShadeSH9 at normal n = (0, 0, 1) gives:
    //   n.z * SHAr.z + SHAr.w + n.z^2 * SHBr.z = 8/17 + 3/34 + 15/34 = 34/34 = 1.0 * linear_color.
    for ch in 0..3 {
        let lin = expected_linear[ch];
        assert!(
            (sh_gamma[ch][2] - (8.0 / 17.0) * lin).abs() < 1e-5,
            "gamma ch={ch} SHA.z={} expected={}",
            sh_gamma[ch][2],
            (8.0 / 17.0) * lin
        );
        assert!(
            (sh_gamma[ch][3] - (3.0 / 34.0) * lin).abs() < 1e-5,
            "gamma ch={ch} SHA.w={} expected={}",
            sh_gamma[ch][3],
            (3.0 / 34.0) * lin
        );
        assert!(
            (sh_gamma[3 + ch][2] - (15.0 / 34.0) * lin).abs() < 1e-5,
            "gamma ch={ch} SHB.z={} expected={}",
            sh_gamma[3 + ch][2],
            (15.0 / 34.0) * lin
        );
        // ShadeSH9 at n=(0,0,1) returns exact linear radiance so shader LinearToGammaSpace recovers
        // the gamma light color without double-gamma brightening.
        let sh_eval = sh_gamma[ch][2] + sh_gamma[ch][3] + sh_gamma[3 + ch][2];
        assert!(
            (sh_eval - lin).abs() < 1e-5,
            "gamma ch={ch} ShadeSH9 linear eval={sh_eval} expected={lin}"
        );
    }

    // 2. Gamma point light with distance attenuation: attenuation scales the linear color,
    // not pre-linearized gamma values (and share scales linearly too).
    let point_gamma = NativeBuiltinLight {
        prepared: NativePreparedLight {
            light_type: 2, // Point
            culling_mask: -1,
            position: [0.0, 0.0, 2.0],
            ..Default::default()
        },
        world_to_light: IDENTITY_MATRIX,
        color: [0.5, 0.5, 0.5, 1.0],
        range: 10.0,
        color_is_gamma: 1,
        ..Default::default()
    };
    store.set(0, false, [[0.0; 4]; 7], &[point_gamma]);
    store.spherical_indices.clear();
    store.spherical_indices.push((0, 0.6));
    let sh_point = compute_builtin_spherical_sh(&store, &rw.renderers, slot as usize);
    // d = 2 / 10 = 0.2 => atten = 1 / (1 + 25 * 0.04) = 0.5; total scale = 0.6 * 0.5 = 0.3.
    let expected_pt_lin = crate::particle_mesh::color::gamma_to_linear_space(0.5) * 0.3;
    let pt_eval = sh_point[0][2] + sh_point[0][3] + sh_point[3][2];
    assert!(
        (pt_eval - expected_pt_lin).abs() < 1e-5,
        "point gamma eval={pt_eval} expected={expected_pt_lin}"
    );

    // 3. Linear color space control (`color_is_gamma == 0`): color is already linear and MUST NOT
    // be converted again.
    let mut dir_linear = dir_gamma;
    dir_linear.color_is_gamma = 0;
    store.set(0, false, [[0.0; 4]; 7], &[dir_linear]);
    store.spherical_indices.clear();
    store.spherical_indices.push((0, 1.0));
    let sh_linear = compute_builtin_spherical_sh(&store, &rw.renderers, slot as usize);
    for ch in 0..3 {
        let raw = gamma_color[ch];
        let sh_eval = sh_linear[ch][2] + sh_linear[ch][3] + sh_linear[3 + ch][2];
        assert!(
            (sh_eval - raw).abs() < 1e-5,
            "linear control ch={ch} eval={sh_eval} expected={raw}"
        );
    }
}

#[test]
fn explicit_shadow_casters_include_shadows_only_and_cull_by_split_planes() {
    use crate::culling::NativePlane;
    use crate::render_world::{RENDERER_FLAG_TRUSTS_BOUNDS, SHADOW_CASTING_SHADOWS_ONLY};

    let mut rw = RenderWorld::default();
    let flags = RENDERER_FLAG_ALIVE | RENDERER_FLAG_TRUSTS_BOUNDS;
    // Slot 0: ShadowsOnly caster inside split plane (x >= 0).
    let s_in = rw.renderers.add(
        flags,
        0,
        SHADOW_CASTING_SHADOWS_ONLY,
        1,
        0,
        -1,
        0,
        1,
        ptr::null_mut(),
        0,
        [0.0; 3],
        [1.0; 3],
        [5.0, 0.0, 0.0],
        [1.0; 3],
    );
    // Slot 1: Normal caster outside split plane (x = -10, extent 1 => max x = -9 < 0).
    let s_out = rw.renderers.add(
        flags,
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
        [-10.0, 0.0, 0.0],
        [1.0; 3],
    );
    // Slot 2: Untrusted-bounds caster at x = -10 (must survive plane cull).
    let s_untrusted = rw.renderers.add(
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
        [-10.0, 0.0, 0.0],
        [1.0; 3],
    );

    rw.draw_table_mut(0).reset(1);
    let mut seq = 1i64;
    for (slot, mesh_h, mat_h) in [
        (s_in, 100u64, 200u64),
        (s_out, 101, 201),
        (s_untrusted, 102, 202),
    ] {
        let mut entry = make_entry(mesh_h, 0, mat_h, 1, 1, 0, 0, ENTRY_FLAG_HAS_MODEL, 1);
        entry.renderer_slot = slot;
        entry.explicit_pass = 2;
        entry.rendering_layer_mask = 0;
        rw.draw_table_mut(0).set_slot(
            slot,
            1,
            DRAW_SLOT_NATIVE,
            ptr::null_mut(),
            0,
            0,
            &[entry],
            None,
            false,
            i32::MIN,
            i32::MAX,
            false,
            0x8000_0000,
            0.0,
            0,
            0,
            &mut seq,
        );
    }

    let plane = NativePlane {
        nx: 1.0,
        ny: 0.0,
        nz: 0.0,
        distance: 0.0,
    };
    let params = NativeVisibleEmitParams {
        sequence_start: 1,
        stamp: 1,
        layer_mask: u32::MAX,
        rendering_layer_mask: u32::MAX,
        range_low: i32::MIN,
        range_high: i32::MAX,
        sorting_criteria: SORT_CRITERIA_NONE,
        can_direct_emit: 1,
        all_sorting_layers: 1,
        pass_mode: PASS_MODE_EXPLICIT,
        include_shadows_only: 1,
        cull_plane_count: 1,
        cull_planes: &plane,
        ..Default::default()
    };
    let res = unsafe { collect_and_emit_visible(&mut rw, 0, &[s_in, s_out, s_untrusted], &params) };
    assert_eq!(res.emitted_direct, 1);
    let dt = rw.draw_table_mut(0);
    assert_eq!(dt.segments.len(), 1);
    // s_in (ShadowsOnly inside) and s_untrusted survive; s_out is plane-culled.
    assert_eq!(dt.segments[0].draw_commands, 2);
    assert_eq!(dt.used_meshes, vec![100, 102]);
}
