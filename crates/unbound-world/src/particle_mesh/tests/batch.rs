use super::*;

#[test]
fn parallel_batch_matches_single_system_quads_and_trails() {
    use crate::particles::CURVE_MODE_CONSTANT;
    use std::mem::size_of;
    assert_eq!(size_of::<NativeParticleMeshBatchJob>(), 112);

    let particles: Vec<NativeParticle> = (0..16usize)
        .map(|i| {
            let mut p = sample_particle(i + 100);
            p.position = [i as f32 * 0.5, (i % 4) as f32 * 0.25, -(i as f32)];
            p.rotation = [0.0, 0.0, if i % 2 == 0 { 0.0 } else { 0.35 * i as f32 }];
            p
        })
        .collect();

    let curves = vec![NativeCurve::default(); MESH_CURVE_SLOTS * 2];
    let gradients = vec![NativeGradient::default(); MESH_GRADIENT_SLOTS * 2];
    let streams = [
        STREAM_POSITION,
        STREAM_NORMAL,
        STREAM_COLOR,
        STREAM_UV,
        STREAM_POSITION,
        STREAM_COLOR,
        STREAM_UV,
    ];

    let cfg_quad = NativeParticleBuildConfig {
        flags: BUILD_FLAG_MEASURED
            | BUILD_FLAG_STREAM_NORMALS
            | BUILD_FLAG_STREAM_COLORS
            | BUILD_FLAG_FAST_DEFAULT_UV,
        render_mode: RENDER_MODE_BILLBOARD,
        sort_mode: SORT_MODE_DISTANCE,
        stream_count: 4,
        uv_channel_count: 1,
        to_world: identity_mat(),
        local_frame: identity_mat(),
        emitter_scale: [1.0, 1.0, 1.0],
        system_rotation: [0.0, 0.0, 0.0, 1.0],
        output_rotation: [0.0, 0.0, 0.0, 1.0],
        min_particle_size: 0.0,
        max_particle_size: 0.5,
        normal_direction: 1.0,
        view: default_view(),
        ..Default::default()
    };

    let mut cfg_trail = NativeTrailBuildConfig {
        flags: TRAIL_FLAG_MEASURED | TRAIL_FLAG_STREAM_COLORS | TRAIL_FLAG_FAST_DEFAULT_UV,
        texture_mode: TRAIL_TEX_STRETCH,
        stream_count: 3,
        uv_channel_count: 1,
        _pad0: 0,
        to_world: identity_mat(),
        trail_time: 1.0,
        uniform_scale: 1.0,
        maximum_size: 1.0,
        texture_scale_x: 1.0,
        _pad1: 0,
        view: default_view(),
        width_over_trail: NativeCurve {
            mode: CURVE_MODE_CONSTANT,
            scalar: 1.0,
            ..Default::default()
        },
        color_over_trail: NativeGradient {
            mode: GRADIENT_MODE_COLOR,
            color_max: [1.0, 1.0, 1.0, 1.0],
            ..Default::default()
        },
    };
    let trail_pts = [[0.0_f32, 0.0, 0.0], [1.0, 0.0, 0.0], [2.0, 0.5, 0.0]];
    let trail_times = [0.2_f32, 0.5, 0.8];
    let trail_inputs = [NativeTrailInput {
        head: [3.0, 1.0, 0.0],
        width: 0.5,
        color: [255, 200, 150, 255],
        lifetime: 1.0,
        head_time: 1.0,
        width_random: 0.5,
        color_random: 0.5,
        point_offset: 0,
        point_count: 3,
        ribbon_offset: 0,
        flags: 0,
    }];

    // Reference single-system quad build
    let mut ref_quad_buf = NativeParticleMeshBuffer::new();
    let ref_quad_out = ref_quad_buf.prepare(64, 96, true, false, true, 1);
    let mut ref_quad_res = NativeParticleMeshResult::default();
    assert_eq!(
        ffi_build_quads(
            particles.as_ptr(),
            particles.len() as u32,
            &cfg_quad,
            curves.as_ptr(),
            MESH_CURVE_SLOTS as u32,
            std::ptr::null(),
            0,
            gradients.as_ptr(),
            MESH_GRADIENT_SLOTS as u32,
            std::ptr::null(),
            0,
            std::ptr::null(),
            0,
            std::ptr::null(),
            0,
            streams.as_ptr(),
            std::ptr::null(),
            0,
            std::ptr::null(),
            0,
            &ref_quad_out,
            &mut ref_quad_res,
        ),
        1
    );
    ref_quad_buf.vertex_count = ref_quad_res.vertex_count as usize;
    ref_quad_buf.index_count = ref_quad_res.index_count as usize;

    // Reference single-system trail build
    let mut ref_trail_buf = NativeParticleMeshBuffer::new();
    let ref_trail_out = ref_trail_buf.prepare(8, 18, false, false, true, 1);
    let mut ref_trail_res = NativeParticleMeshResult::default();
    assert_eq!(
        ffi_build_trails(
            trail_inputs.as_ptr(),
            1,
            trail_pts.as_ptr(),
            trail_pts.len() as u32,
            trail_times.as_ptr(),
            trail_times.len() as u32,
            std::ptr::null(),
            std::ptr::null(),
            0,
            &mut cfg_trail,
            std::ptr::null(),
            0,
            std::ptr::null(),
            0,
            std::ptr::null(),
            0,
            unsafe { streams.as_ptr().add(4) },
            &ref_trail_out,
            &mut ref_trail_res,
        ),
        1
    );
    ref_trail_buf.vertex_count = ref_trail_res.vertex_count as usize;
    ref_trail_buf.index_count = ref_trail_res.index_count as usize;

    // Parallel batch: 2 quad jobs + 1 trail job
    let quad_cfgs = [cfg_quad, cfg_quad];
    let trail_cfgs = [cfg_trail];
    let jobs = [
        NativeParticleMeshBatchJob {
            mesh_handle: 101,
            material_handle: 0,
            particles: particles.as_ptr(),
            custom1: std::ptr::null(),
            custom2: std::ptr::null(),
            particle_count: particles.len() as u32,
            custom1_len: 0,
            custom2_len: 0,
            needed_verts: 64,
            needed_indices: 96,
            cfg_index: 0,
            curve_offset: 0,
            curve_count: MESH_CURVE_SLOTS as u32,
            gradient_offset: 0,
            gradient_count: MESH_GRADIENT_SLOTS as u32,
            sprite_rect_offset: 0,
            sprite_rect_count: 0,
            stream_offset: 0,
            source_mesh_offset: 0,
            source_mesh_count: 0,
            trail_input_offset: 0,
            trail_input_count: 0,
            kind: BATCH_JOB_QUADS,
            uv_channel_mask: 1,
            _pad0: 0,
            _pad1: 0,
        },
        NativeParticleMeshBatchJob {
            mesh_handle: 102,
            material_handle: 0,
            particles: std::ptr::null(),
            custom1: std::ptr::null(),
            custom2: std::ptr::null(),
            particle_count: 0,
            custom1_len: 0,
            custom2_len: 0,
            needed_verts: 8,
            needed_indices: 18,
            cfg_index: 0,
            curve_offset: 0,
            curve_count: 0,
            gradient_offset: 0,
            gradient_count: 0,
            sprite_rect_offset: 0,
            sprite_rect_count: 0,
            stream_offset: 4,
            source_mesh_offset: 0,
            source_mesh_count: 0,
            trail_input_offset: 0,
            trail_input_count: 1,
            kind: BATCH_JOB_TRAILS,
            uv_channel_mask: 1,
            _pad0: 0,
            _pad1: 0,
        },
        NativeParticleMeshBatchJob {
            mesh_handle: 103,
            material_handle: 0,
            particles: particles.as_ptr(),
            custom1: std::ptr::null(),
            custom2: std::ptr::null(),
            particle_count: particles.len() as u32,
            custom1_len: 0,
            custom2_len: 0,
            needed_verts: 64,
            needed_indices: 96,
            cfg_index: 1,
            curve_offset: MESH_CURVE_SLOTS as u32,
            curve_count: MESH_CURVE_SLOTS as u32,
            gradient_offset: MESH_GRADIENT_SLOTS as u32,
            gradient_count: MESH_GRADIENT_SLOTS as u32,
            sprite_rect_offset: 0,
            sprite_rect_count: 0,
            stream_offset: 0,
            source_mesh_offset: 0,
            source_mesh_count: 0,
            trail_input_offset: 0,
            trail_input_count: 0,
            kind: BATCH_JOB_QUADS,
            uv_channel_mask: 1,
            _pad0: 0,
            _pad1: 0,
        },
    ];
    let mut out_results = [NativeParticleMeshResult::default(); 3];
    let mut out_status = [0u8; 3];
    let req = NativeParticleMeshBatchRequest {
        struct_size: size_of::<NativeParticleMeshBatchRequest>() as u32,
        job_size: size_of::<NativeParticleMeshBatchJob>() as u32,
        jobs: jobs.as_ptr(),
        job_count: jobs.len() as u32,
        quad_cfg_count: quad_cfgs.len() as u32,
        quad_cfgs: quad_cfgs.as_ptr(),
        trail_cfgs: trail_cfgs.as_ptr(),
        trail_cfg_count: trail_cfgs.len() as u32,
        curve_count: curves.len() as u32,
        curves: curves.as_ptr(),
        keys: std::ptr::null(),
        key_count: 0,
        gradient_count: gradients.len() as u32,
        gradients: gradients.as_ptr(),
        color_keys: std::ptr::null(),
        color_key_count: 0,
        alpha_key_count: 0,
        alpha_keys: std::ptr::null(),
        sprite_rects: std::ptr::null(),
        sprite_rect_count: 0,
        stream_count: streams.len() as u32,
        streams: streams.as_ptr(),
        source_meshes: std::ptr::null(),
        source_mesh_count: 0,
        trail_input_count: trail_inputs.len() as u32,
        trail_inputs: trail_inputs.as_ptr(),
        trail_points: trail_pts.as_ptr(),
        trail_point_count: trail_pts.len() as u32,
        trail_time_count: trail_times.len() as u32,
        trail_times: trail_times.as_ptr(),
        ribbon_widths: std::ptr::null(),
        ribbon_colors: std::ptr::null(),
        ribbon_elem_count: 0,
        _pad: 0,
        out_results: out_results.as_mut_ptr(),
        out_status: out_status.as_mut_ptr(),
    };

    let packed = unsafe {
        build_batch_parallel(&req, |_, _, snap| {
            Some((
                snap.positions.to_vec(),
                snap.normals.to_vec(),
                snap.colors.to_vec(),
                snap.uvs[0].to_vec(),
                snap.indices.to_vec(),
            ))
        })
    }
    .expect("batch build succeeded");

    assert_eq!(out_status, [1, 1, 1]);
    assert_eq!(packed.len(), 3);
    assert_eq!(out_results[0].vertex_count, ref_quad_res.vertex_count);
    assert_eq!(out_results[0].index_count, ref_quad_res.index_count);
    assert_eq!(out_results[1].vertex_count, ref_trail_res.vertex_count);
    assert_eq!(out_results[1].index_count, ref_trail_res.index_count);
    assert_eq!(out_results[2].vertex_count, ref_quad_res.vertex_count);

    let ref_q = ref_quad_buf.snapshot();
    assert_eq!(packed[0].0, 101);
    assert_eq!(packed[0].1.0, ref_q.positions);
    assert_eq!(packed[0].1.1, ref_q.normals);
    assert_eq!(packed[0].1.2, ref_q.colors);
    assert_eq!(packed[0].1.3, ref_q.uvs[0]);
    assert_eq!(packed[0].1.4, ref_q.indices);
    assert_eq!(packed[2].0, 103);
    assert_eq!(packed[2].1, packed[0].1);

    let ref_t = ref_trail_buf.snapshot();
    assert_eq!(packed[1].0, 102);
    assert_eq!(packed[1].1.0, ref_t.positions);
    assert_eq!(packed[1].1.2, ref_t.colors);
    assert_eq!(packed[1].1.3, ref_t.uvs[0]);
    assert_eq!(packed[1].1.4, ref_t.indices);

    // Bad ABI struct size returns None cleanly.
    let mut bad_req = req;
    bad_req.struct_size = 0;
    assert!(unsafe { build_batch_parallel(&bad_req, |_, _, _| Some(())) }.is_none());
}

#[test]
fn parallel_batch_covers_meshes_mixed_streams_and_large_quad_counts() {
    let make_particle = |i: usize| NativeParticle {
        position: [(i % 25) as f32 * 0.4, (i / 25) as f32 * 0.3, 1.0],
        velocity: [0.2, 1.0, 0.0],
        start_size: [0.5, 0.5, 0.5],
        start_color: [(i as u8).wrapping_mul(17), 180, 90, 255],
        random_seed: (i as u32 + 1).wrapping_mul(2654435761),
        lifetime: 0.75,
        start_lifetime: 1.0,
        age_percent: 0.25,
        inv_start_lifetime: 1.0,
        ..Default::default()
    };

    // Job 0: large quad system (>= PARALLEL_QUAD_THRESHOLD) with full normals+tangents+colors+UV0+UV1
    let large_count = PARALLEL_QUAD_THRESHOLD + 88;
    let large_particles: Vec<NativeParticle> = (0..large_count).map(make_particle).collect();
    // Job 1: Mesh mode system with source mesh (normals + tangents + UV0 + UV1)
    let mesh_particles: Vec<NativeParticle> = (0..12).map(make_particle).collect();
    // Job 2: minimal quad system (positions + colors + UV0 only — no normals/tangents/UV1)
    let min_particles: Vec<NativeParticle> = (0..10).map(make_particle).collect();

    let src_verts = [[0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
    let src_norms = [[0.0f32, 0.0, 1.0]; 3];
    let src_tans = [[1.0f32, 0.0, 0.0, 1.0]; 3];
    let src_cols = [[255u8, 255, 255, 255]; 3];
    let src_uv0 = [
        [0.0f32, 0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
    ];
    let src_uv1 = [
        [0.25f32, 0.25, 0.0, 0.0],
        [0.75, 0.25, 0.0, 0.0],
        [0.25, 0.75, 0.0, 0.0],
    ];
    let src_idx = [0i32, 1, 2];
    let source_meshes = [NativeSourceMesh {
        vertices: src_verts.as_ptr(),
        normals: src_norms.as_ptr(),
        tangents: src_tans.as_ptr(),
        colors: src_cols.as_ptr(),
        uvs: [
            src_uv0.as_ptr(),
            src_uv1.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
        ],
        uv_lens: [3, 3, 0, 0],
        indices: src_idx.as_ptr(),
        vertex_count: 3,
        normal_count: 3,
        tangent_count: 3,
        color_count: 3,
        index_count: 3,
        bounds_size: [1.0, 1.0, 0.0],
    }];

    // Stream sets:
    // [0..6]: Pos, Normal, Tangent, Color, UV, UV2 (full)
    // [6..9]: Pos, Color, UV (minimal)
    let streams = [
        STREAM_POSITION,
        STREAM_NORMAL,
        STREAM_TANGENT,
        STREAM_COLOR,
        STREAM_UV,
        STREAM_UV2,
        STREAM_POSITION,
        STREAM_COLOR,
        STREAM_UV,
    ];
    let curves = vec![NativeCurve::default(); MESH_CURVE_SLOTS * 3];
    let gradients = vec![NativeGradient::default(); MESH_GRADIENT_SLOTS * 3];

    let cfg_large_quad = NativeParticleBuildConfig {
        flags: BUILD_FLAG_MEASURED
            | BUILD_FLAG_STREAM_NORMALS
            | BUILD_FLAG_STREAM_TANGENTS
            | BUILD_FLAG_STREAM_COLORS,
        render_mode: RENDER_MODE_BILLBOARD,
        stream_count: 6,
        uv_channel_count: 2,
        to_world: identity_mat(),
        local_frame: identity_mat(),
        emitter_scale: [1.0, 1.0, 1.0],
        system_rotation: [0.0, 0.0, 0.0, 1.0],
        output_rotation: [0.0, 0.0, 0.0, 1.0],
        max_particle_size: 1.0,
        normal_direction: 1.0,
        view: default_view(),
        ..Default::default()
    };
    let cfg_mesh = NativeParticleBuildConfig {
        flags: BUILD_FLAG_MEASURED
            | BUILD_FLAG_STREAM_NORMALS
            | BUILD_FLAG_STREAM_TANGENTS
            | BUILD_FLAG_STREAM_COLORS
            | BUILD_FLAG_MESH_UV1,
        render_mode: RENDER_MODE_MESH,
        stream_count: 6,
        uv_channel_count: 2,
        to_world: identity_mat(),
        local_frame: identity_mat(),
        emitter_scale: [1.0, 1.0, 1.0],
        system_rotation: [0.0, 0.0, 0.0, 1.0],
        output_rotation: [0.0, 0.0, 0.0, 1.0],
        max_particle_size: 1.0,
        normal_direction: 1.0,
        renderer_mesh_count: 1,
        view: default_view(),
        ..Default::default()
    };
    let cfg_min_quad = NativeParticleBuildConfig {
        flags: BUILD_FLAG_MEASURED | BUILD_FLAG_STREAM_COLORS | BUILD_FLAG_FAST_DEFAULT_UV,
        render_mode: RENDER_MODE_BILLBOARD,
        stream_count: 3,
        uv_channel_count: 1,
        to_world: identity_mat(),
        local_frame: identity_mat(),
        emitter_scale: [1.0, 1.0, 1.0],
        system_rotation: [0.0, 0.0, 0.0, 1.0],
        output_rotation: [0.0, 0.0, 0.0, 1.0],
        max_particle_size: 1.0,
        normal_direction: 1.0,
        view: default_view(),
        ..Default::default()
    };

    // Single-system references
    let mut ref_large_buf = NativeParticleMeshBuffer::new();
    let ref_large_out =
        ref_large_buf.prepare(large_count * 4, large_count * 6, true, true, true, 0b11);
    let mut ref_large_res = NativeParticleMeshResult::default();
    assert_eq!(
        ffi_build_quads(
            large_particles.as_ptr(),
            large_particles.len() as u32,
            &cfg_large_quad,
            curves.as_ptr(),
            MESH_CURVE_SLOTS as u32,
            std::ptr::null(),
            0,
            gradients.as_ptr(),
            MESH_GRADIENT_SLOTS as u32,
            std::ptr::null(),
            0,
            std::ptr::null(),
            0,
            std::ptr::null(),
            0,
            streams.as_ptr(),
            std::ptr::null(),
            0,
            std::ptr::null(),
            0,
            &ref_large_out,
            &mut ref_large_res,
        ),
        1
    );
    ref_large_buf.vertex_count = ref_large_res.vertex_count as usize;
    ref_large_buf.index_count = ref_large_res.index_count as usize;

    let mut ref_mesh_buf = NativeParticleMeshBuffer::new();
    let ref_mesh_out = ref_mesh_buf.prepare(
        mesh_particles.len() * 3,
        mesh_particles.len() * 3,
        true,
        true,
        true,
        0b11,
    );
    let mut ref_mesh_res = NativeParticleMeshResult::default();
    assert_eq!(
        ffi_build_meshes(
            mesh_particles.as_ptr(),
            mesh_particles.len() as u32,
            &cfg_mesh,
            curves.as_ptr(),
            MESH_CURVE_SLOTS as u32,
            std::ptr::null(),
            0,
            gradients.as_ptr(),
            MESH_GRADIENT_SLOTS as u32,
            std::ptr::null(),
            0,
            std::ptr::null(),
            0,
            std::ptr::null(),
            0,
            streams.as_ptr(),
            std::ptr::null(),
            0,
            std::ptr::null(),
            0,
            source_meshes.as_ptr(),
            1,
            &ref_mesh_out,
            &mut ref_mesh_res,
        ),
        1
    );
    ref_mesh_buf.vertex_count = ref_mesh_res.vertex_count as usize;
    ref_mesh_buf.index_count = ref_mesh_res.index_count as usize;

    let quad_cfgs = [cfg_large_quad, cfg_mesh, cfg_min_quad];
    // Include an extra job (idx 3) with u32::MAX curve_offset to prove checked_add rejects overflow cleanly.
    let jobs = [
        NativeParticleMeshBatchJob {
            mesh_handle: 201,
            material_handle: 0,
            particles: large_particles.as_ptr(),
            custom1: std::ptr::null(),
            custom2: std::ptr::null(),
            particle_count: large_particles.len() as u32,
            custom1_len: 0,
            custom2_len: 0,
            needed_verts: (large_count * 4) as u32,
            needed_indices: (large_count * 6) as u32,
            cfg_index: 0,
            curve_offset: 0,
            curve_count: MESH_CURVE_SLOTS as u32,
            gradient_offset: 0,
            gradient_count: MESH_GRADIENT_SLOTS as u32,
            sprite_rect_offset: 0,
            sprite_rect_count: 0,
            stream_offset: 0,
            source_mesh_offset: 0,
            source_mesh_count: 0,
            trail_input_offset: 0,
            trail_input_count: 0,
            kind: BATCH_JOB_QUADS,
            uv_channel_mask: 0b11,
            _pad0: 0,
            _pad1: 0,
        },
        NativeParticleMeshBatchJob {
            mesh_handle: 202,
            material_handle: 0,
            particles: mesh_particles.as_ptr(),
            custom1: std::ptr::null(),
            custom2: std::ptr::null(),
            particle_count: mesh_particles.len() as u32,
            custom1_len: 0,
            custom2_len: 0,
            needed_verts: (mesh_particles.len() * 3) as u32,
            needed_indices: (mesh_particles.len() * 3) as u32,
            cfg_index: 1,
            curve_offset: MESH_CURVE_SLOTS as u32,
            curve_count: MESH_CURVE_SLOTS as u32,
            gradient_offset: MESH_GRADIENT_SLOTS as u32,
            gradient_count: MESH_GRADIENT_SLOTS as u32,
            sprite_rect_offset: 0,
            sprite_rect_count: 0,
            stream_offset: 0,
            source_mesh_offset: 0,
            source_mesh_count: 1,
            trail_input_offset: 0,
            trail_input_count: 0,
            kind: BATCH_JOB_MESHES,
            uv_channel_mask: 0b11,
            _pad0: 0,
            _pad1: 0,
        },
        NativeParticleMeshBatchJob {
            mesh_handle: 203,
            material_handle: 0,
            particles: min_particles.as_ptr(),
            custom1: std::ptr::null(),
            custom2: std::ptr::null(),
            particle_count: min_particles.len() as u32,
            custom1_len: 0,
            custom2_len: 0,
            needed_verts: (min_particles.len() * 4) as u32,
            needed_indices: (min_particles.len() * 6) as u32,
            cfg_index: 2,
            curve_offset: (MESH_CURVE_SLOTS * 2) as u32,
            curve_count: MESH_CURVE_SLOTS as u32,
            gradient_offset: (MESH_GRADIENT_SLOTS * 2) as u32,
            gradient_count: MESH_GRADIENT_SLOTS as u32,
            sprite_rect_offset: 0,
            sprite_rect_count: 0,
            stream_offset: 6,
            source_mesh_offset: 0,
            source_mesh_count: 0,
            trail_input_offset: 0,
            trail_input_count: 0,
            kind: BATCH_JOB_QUADS,
            uv_channel_mask: 0b01,
            _pad0: 0,
            _pad1: 0,
        },
        NativeParticleMeshBatchJob {
            mesh_handle: 204,
            material_handle: 0,
            particles: min_particles.as_ptr(),
            custom1: std::ptr::null(),
            custom2: std::ptr::null(),
            particle_count: min_particles.len() as u32,
            custom1_len: 0,
            custom2_len: 0,
            needed_verts: (min_particles.len() * 4) as u32,
            needed_indices: (min_particles.len() * 6) as u32,
            cfg_index: 2,
            curve_offset: u32::MAX,
            curve_count: MESH_CURVE_SLOTS as u32,
            gradient_offset: 0,
            gradient_count: MESH_GRADIENT_SLOTS as u32,
            sprite_rect_offset: 0,
            sprite_rect_count: 0,
            stream_offset: 6,
            source_mesh_offset: 0,
            source_mesh_count: 0,
            trail_input_offset: 0,
            trail_input_count: 0,
            kind: BATCH_JOB_QUADS,
            uv_channel_mask: 0b01,
            _pad0: 0,
            _pad1: 0,
        },
    ];

    let mut out_results = [NativeParticleMeshResult::default(); 4];
    let mut out_status = [0u8; 4];
    let req = NativeParticleMeshBatchRequest {
        struct_size: size_of::<NativeParticleMeshBatchRequest>() as u32,
        job_size: size_of::<NativeParticleMeshBatchJob>() as u32,
        jobs: jobs.as_ptr(),
        job_count: jobs.len() as u32,
        quad_cfg_count: quad_cfgs.len() as u32,
        quad_cfgs: quad_cfgs.as_ptr(),
        trail_cfgs: std::ptr::null(),
        trail_cfg_count: 0,
        curve_count: curves.len() as u32,
        curves: curves.as_ptr(),
        keys: std::ptr::null(),
        key_count: 0,
        gradient_count: gradients.len() as u32,
        gradients: gradients.as_ptr(),
        color_keys: std::ptr::null(),
        color_key_count: 0,
        alpha_key_count: 0,
        alpha_keys: std::ptr::null(),
        sprite_rects: std::ptr::null(),
        sprite_rect_count: 0,
        stream_count: streams.len() as u32,
        streams: streams.as_ptr(),
        source_meshes: source_meshes.as_ptr(),
        source_mesh_count: source_meshes.len() as u32,
        trail_input_count: 0,
        trail_inputs: std::ptr::null(),
        trail_points: std::ptr::null(),
        trail_point_count: 0,
        trail_time_count: 0,
        trail_times: std::ptr::null(),
        ribbon_widths: std::ptr::null(),
        ribbon_colors: std::ptr::null(),
        ribbon_elem_count: 0,
        _pad: 0,
        out_results: out_results.as_mut_ptr(),
        out_status: out_status.as_mut_ptr(),
    };

    let packed = unsafe {
        build_batch_parallel(&req, |_, _, snap| {
            Some((
                snap.positions.to_vec(),
                snap.normals.to_vec(),
                snap.tangents.to_vec(),
                snap.colors.to_vec(),
                snap.uvs[0].to_vec(),
                snap.uvs[1].to_vec(),
                snap.indices.to_vec(),
            ))
        })
    }
    .expect("mixed batch build succeeded");

    assert_eq!(out_status, [1, 1, 1, 0]);
    assert_eq!(packed.len(), 3);

    // Large quad job (>= PARALLEL_QUAD_THRESHOLD) matches single-system parallel reference byte-for-byte.
    let ref_l = ref_large_buf.snapshot();
    assert_eq!(packed[0].0, 201);
    assert_eq!(packed[0].1.0, ref_l.positions);
    assert_eq!(packed[0].1.1, ref_l.normals);
    assert_eq!(packed[0].1.2, ref_l.tangents);
    assert_eq!(packed[0].1.3, ref_l.colors);
    assert_eq!(packed[0].1.4, ref_l.uvs[0]);
    assert_eq!(packed[0].1.5, ref_l.uvs[1]);
    assert_eq!(packed[0].1.6, ref_l.indices);

    // Mesh mode job matches single-system ffi_build_meshes byte-for-byte.
    let ref_m = ref_mesh_buf.snapshot();
    assert_eq!(packed[1].0, 202);
    assert_eq!(packed[1].1.0, ref_m.positions);
    assert_eq!(packed[1].1.1, ref_m.normals);
    assert_eq!(packed[1].1.2, ref_m.tangents);
    assert_eq!(packed[1].1.3, ref_m.colors);
    assert_eq!(packed[1].1.4, ref_m.uvs[0]);
    assert_eq!(packed[1].1.5, ref_m.uvs[1]);
    assert_eq!(packed[1].1.6, ref_m.indices);

    // Minimal quad job reusing WORKER_MESH_BUF does NOT leak normals/tangents/UV1 from earlier jobs.
    assert_eq!(packed[2].0, 203);
    assert_eq!(packed[2].1.0.len(), min_particles.len() * 4);
    assert!(
        packed[2].1.1.is_empty(),
        "minimal stream job must not emit stale normals"
    );
    assert!(
        packed[2].1.2.is_empty(),
        "minimal stream job must not emit stale tangents"
    );
    assert_eq!(packed[2].1.3.len(), min_particles.len() * 4);
    assert_eq!(packed[2].1.4.len(), min_particles.len() * 4);
    assert!(
        packed[2].1.5.is_empty(),
        "minimal stream job must not emit stale UV1"
    );
}

#[test]
fn sheet_uv_channel_mask_gates_quad_and_mesh_uv_channels() {
    let mut curves = [NativeCurve::default(); MESH_CURVE_SLOTS];
    // Constant frame index 1 in a 2x2 sheet -> top-right tile u=[0.5, 1.0], v=[0.5, 1.0].
    curves[MESH_CURVE_SHEET_FRAME] = NativeCurve {
        mode: 0,
        scalar: 0.25,
        ..Default::default()
    };
    let gradients = [NativeGradient::default(); MESH_GRADIENT_SLOTS];
    let p = sample_particle(0);
    let particles = [p];
    let streams = [STREAM_POSITION, STREAM_UV, STREAM_UV2];
    let base_cfg = NativeParticleBuildConfig {
        flags: BUILD_FLAG_MEASURED | BUILD_FLAG_SHEET_ENABLED | BUILD_FLAG_NEED_NEXT_UV,
        render_mode: RENDER_MODE_BILLBOARD,
        sheet_mode: SHEET_MODE_GRID,
        sheet_anim_type: SHEET_ANIM_WHOLE_SHEET,
        sheet_time_mode: SHEET_TIME_LIFETIME,
        sheet_tiles_x: 2,
        sheet_tiles_y: 2,
        sheet_cycle_count: 1,
        stream_count: streams.len() as u8,
        uv_channel_count: 1,
        to_world: identity_mat(),
        local_frame: identity_mat(),
        emitter_scale: [1.0, 1.0, 1.0],
        system_rotation: [0.0, 0.0, 0.0, 1.0],
        output_rotation: [0.0, 0.0, 0.0, 1.0],
        view: default_view(),
        ..Default::default()
    };

    // Quad with UV0 only masked: UV0 (xy) gets tile [0.5..1.0], UV2 (zw) stays full [0..1].
    let cfg_uv0_only = NativeParticleBuildConfig {
        sheet_uv_channel_mask: 0b0001,
        ..base_cfg
    };
    let mut pos = [[0.0_f32; 3]; 4];
    let mut uv0 = [[0.0_f32; 4]; 4];
    let mut idx = [0i32; 6];
    let mut out = NativeParticleMeshOutputs {
        positions: pos.as_mut_ptr(),
        normals: std::ptr::null_mut(),
        tangents: std::ptr::null_mut(),
        colors: std::ptr::null_mut(),
        uvs: [
            uv0.as_mut_ptr(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        ],
        indices: idx.as_mut_ptr(),
        vertex_capacity: 4,
        index_capacity: 6,
        particle_first: std::ptr::null_mut(),
        particle_first_index: std::ptr::null_mut(),
        particle_centres: std::ptr::null_mut(),
        particle_transforms: std::ptr::null_mut(),
        particle_capacity: 0,
        _pad: 0,
    };
    let mut res = NativeParticleMeshResult::default();
    let ok = ffi_build_quads(
        particles.as_ptr(),
        1,
        &cfg_uv0_only,
        curves.as_ptr(),
        curves.len() as u32,
        std::ptr::null(),
        0,
        gradients.as_ptr(),
        gradients.len() as u32,
        std::ptr::null(),
        0,
        std::ptr::null(),
        0,
        std::ptr::null(),
        0,
        streams.as_ptr(),
        std::ptr::null(),
        0,
        std::ptr::null(),
        0,
        &mut out,
        &mut res,
    );
    assert_eq!(ok, 1);
    // Corner 0 has quad corner (0, 1): UV0 -> (0.5, 1.0), UV2 (unmasked) -> (0.0, 1.0).
    assert!(
        (uv0[0][0] - 0.5).abs() < 1e-5,
        "UV0 should be tiled: {:?}",
        uv0[0]
    );
    assert!((uv0[0][1] - 1.0).abs() < 1e-5);
    assert!(
        (uv0[0][2] - 0.0).abs() < 1e-5,
        "UV2 should stay full quad: {:?}",
        uv0[0]
    );
    assert!((uv0[0][3] - 1.0).abs() < 1e-5);

    // Quad with UV1 only masked: UV0 stays full [0..1], UV2 gets next frame tile [0..0.5, 0..0.5].
    let cfg_uv1_only = NativeParticleBuildConfig {
        sheet_uv_channel_mask: 0b0010,
        ..base_cfg
    };
    let ok2 = ffi_build_quads(
        particles.as_ptr(),
        1,
        &cfg_uv1_only,
        curves.as_ptr(),
        curves.len() as u32,
        std::ptr::null(),
        0,
        gradients.as_ptr(),
        gradients.len() as u32,
        std::ptr::null(),
        0,
        std::ptr::null(),
        0,
        std::ptr::null(),
        0,
        streams.as_ptr(),
        std::ptr::null(),
        0,
        std::ptr::null(),
        0,
        &mut out,
        &mut res,
    );
    assert_eq!(ok2, 1);
    assert!(
        (uv0[0][0] - 0.0).abs() < 1e-5,
        "UV0 should stay full quad: {:?}",
        uv0[0]
    );
    assert!((uv0[0][1] - 1.0).abs() < 1e-5);
    // Next frame after frame 1 in 2x2 is frame 2 -> bottom-left tile u=[0, 0.5], v=[0, 0.5].
    assert!(
        (uv0[0][2] - 0.0).abs() < 1e-5,
        "UV2 should be tiled: {:?}",
        uv0[0]
    );
    assert!(
        (uv0[0][3] - 0.5).abs() < 1e-5,
        "UV2 v should be 0.5: {:?}",
        uv0[0]
    );

    // Mesh particle with UV0 + UV1: mask = 0b0010 leaves UV0 raw and tiles UV1.
    let m_verts = [[0.0_f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
    let m_uv0 = [
        [0.0_f32, 0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
    ];
    let m_uv1 = [
        [0.0_f32, 0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
    ];
    let m_idx = [0i32, 1, 2];
    let src_mesh = NativeSourceMesh {
        vertices: m_verts.as_ptr(),
        normals: std::ptr::null(),
        tangents: std::ptr::null(),
        colors: std::ptr::null(),
        uvs: [
            m_uv0.as_ptr(),
            m_uv1.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
        ],
        uv_lens: [3, 3, 0, 0],
        indices: m_idx.as_ptr(),
        vertex_count: 3,
        normal_count: 0,
        tangent_count: 0,
        color_count: 0,
        index_count: 3,
        bounds_size: [1.0, 1.0, 0.0],
    };
    let cfg_mesh = NativeParticleBuildConfig {
        render_mode: RENDER_MODE_MESH,
        renderer_mesh_count: 1,
        sheet_uv_channel_mask: 0b0010,
        ..base_cfg
    };
    let mut m_out_pos = [[0.0_f32; 3]; 3];
    let mut m_out_uv0 = [[0.0_f32; 4]; 3];
    let mut m_out_idx = [0i32; 3];
    let mut m_out = NativeParticleMeshOutputs {
        positions: m_out_pos.as_mut_ptr(),
        normals: std::ptr::null_mut(),
        tangents: std::ptr::null_mut(),
        colors: std::ptr::null_mut(),
        uvs: [
            m_out_uv0.as_mut_ptr(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        ],
        indices: m_out_idx.as_mut_ptr(),
        vertex_capacity: 3,
        index_capacity: 3,
        particle_first: std::ptr::null_mut(),
        particle_first_index: std::ptr::null_mut(),
        particle_centres: std::ptr::null_mut(),
        particle_transforms: std::ptr::null_mut(),
        particle_capacity: 0,
        _pad: 0,
    };
    let ok_m = ffi_build_meshes(
        particles.as_ptr(),
        1,
        &cfg_mesh,
        curves.as_ptr(),
        curves.len() as u32,
        std::ptr::null(),
        0,
        gradients.as_ptr(),
        gradients.len() as u32,
        std::ptr::null(),
        0,
        std::ptr::null(),
        0,
        std::ptr::null(),
        0,
        streams.as_ptr(),
        std::ptr::null(),
        0,
        std::ptr::null(),
        0,
        &src_mesh,
        1,
        &mut m_out,
        &mut res,
    );
    assert_eq!(ok_m, 1);
    // Vertex 0 (uv=(0,0)): UV0 stays (0,0), UV1 gets tile origin (0.5, 0.5).
    assert!(
        (m_out_uv0[0][0] - 0.0).abs() < 1e-5,
        "mesh UV0 must remain raw: {:?}",
        m_out_uv0[0]
    );
    assert!((m_out_uv0[0][1] - 0.0).abs() < 1e-5);
    assert!(
        (m_out_uv0[0][2] - 0.5).abs() < 1e-5,
        "mesh UV1 must be tiled: {:?}",
        m_out_uv0[0]
    );
    assert!((m_out_uv0[0][3] - 0.5).abs() < 1e-5);
}

#[test]
fn batch_parallel_filtered_omits_normals_and_tangents_for_unlit_materials() {
    let mut p = sample_particle(11);
    p.position = [1.0, 2.0, 3.0];
    let particles = [p];
    let cfg = NativeParticleBuildConfig {
        flags: BUILD_FLAG_MEASURED
            | BUILD_FLAG_STREAM_NORMALS
            | BUILD_FLAG_STREAM_TANGENTS
            | BUILD_FLAG_STREAM_COLORS
            | BUILD_FLAG_FAST_DEFAULT_UV,
        render_mode: RENDER_MODE_BILLBOARD,
        alignment: ALIGN_VIEW,
        stream_count: 5,
        uv_channel_count: 1,
        to_world: identity_mat(),
        local_frame: identity_mat(),
        emitter_scale: [1.0, 1.0, 1.0],
        system_rotation: [0.0, 0.0, 0.0, 1.0],
        output_rotation: [0.0, 0.0, 0.0, 1.0],
        min_particle_size: 0.0,
        max_particle_size: 0.5,
        normal_direction: 1.0,
        view: default_view(),
        ..Default::default()
    };
    let curves = vec![NativeCurve::default(); MESH_CURVE_SLOTS];
    let gradients = vec![NativeGradient::default(); MESH_GRADIENT_SLOTS];
    let streams: [u8; 5] = [
        STREAM_POSITION,
        STREAM_NORMAL,
        STREAM_TANGENT,
        STREAM_COLOR,
        STREAM_UV,
    ];
    let quad_cfgs = [cfg];
    let jobs = [
        NativeParticleMeshBatchJob {
            mesh_handle: 301,
            material_handle: 1001, // unlit -> filter omits normals/tangents
            particles: particles.as_ptr(),
            custom1: std::ptr::null(),
            custom2: std::ptr::null(),
            particle_count: 1,
            custom1_len: 0,
            custom2_len: 0,
            needed_verts: 4,
            needed_indices: 6,
            cfg_index: 0,
            curve_offset: 0,
            curve_count: MESH_CURVE_SLOTS as u32,
            gradient_offset: 0,
            gradient_count: MESH_GRADIENT_SLOTS as u32,
            sprite_rect_offset: 0,
            sprite_rect_count: 0,
            stream_offset: 0,
            source_mesh_offset: 0,
            source_mesh_count: 0,
            trail_input_offset: 0,
            trail_input_count: 0,
            kind: BATCH_JOB_QUADS,
            uv_channel_mask: 1,
            _pad0: 0,
            _pad1: 0,
        },
        NativeParticleMeshBatchJob {
            mesh_handle: 302,
            material_handle: 1002, // lit control -> preserves normals/tangents
            particles: particles.as_ptr(),
            custom1: std::ptr::null(),
            custom2: std::ptr::null(),
            particle_count: 1,
            custom1_len: 0,
            custom2_len: 0,
            needed_verts: 4,
            needed_indices: 6,
            cfg_index: 0,
            curve_offset: 0,
            curve_count: MESH_CURVE_SLOTS as u32,
            gradient_offset: 0,
            gradient_count: MESH_GRADIENT_SLOTS as u32,
            sprite_rect_offset: 0,
            sprite_rect_count: 0,
            stream_offset: 0,
            source_mesh_offset: 0,
            source_mesh_count: 0,
            trail_input_offset: 0,
            trail_input_count: 0,
            kind: BATCH_JOB_QUADS,
            uv_channel_mask: 1,
            _pad0: 0,
            _pad1: 0,
        },
    ];
    let mut out_results = [NativeParticleMeshResult::default(); 2];
    let mut out_status = [0u8; 2];
    let req = NativeParticleMeshBatchRequest {
        struct_size: size_of::<NativeParticleMeshBatchRequest>() as u32,
        job_size: size_of::<NativeParticleMeshBatchJob>() as u32,
        jobs: jobs.as_ptr(),
        job_count: jobs.len() as u32,
        quad_cfg_count: quad_cfgs.len() as u32,
        quad_cfgs: quad_cfgs.as_ptr(),
        trail_cfgs: std::ptr::null(),
        trail_cfg_count: 0,
        curve_count: curves.len() as u32,
        curves: curves.as_ptr(),
        keys: std::ptr::null(),
        key_count: 0,
        gradient_count: gradients.len() as u32,
        gradients: gradients.as_ptr(),
        color_keys: std::ptr::null(),
        color_key_count: 0,
        alpha_key_count: 0,
        alpha_keys: std::ptr::null(),
        sprite_rects: std::ptr::null(),
        sprite_rect_count: 0,
        stream_count: streams.len() as u32,
        streams: streams.as_ptr(),
        source_meshes: std::ptr::null(),
        source_mesh_count: 0,
        trail_input_count: 0,
        trail_inputs: std::ptr::null(),
        trail_points: std::ptr::null(),
        trail_point_count: 0,
        trail_time_count: 0,
        trail_times: std::ptr::null(),
        ribbon_widths: std::ptr::null(),
        ribbon_colors: std::ptr::null(),
        ribbon_elem_count: 0,
        _pad: 0,
        out_results: out_results.as_mut_ptr(),
        out_status: out_status.as_mut_ptr(),
    };
    let results = unsafe {
        build_batch_parallel_filtered(
            &req,
            |mat| mat == 1001,
            |_, _, snap| {
                Some((
                    snap.positions.len(),
                    snap.normals.len(),
                    snap.tangents.len(),
                    snap.colors.len(),
                ))
            },
        )
    }
    .expect("filtered batch build succeeded");
    assert_eq!(out_status, [1, 1]);
    assert_eq!(results.len(), 2);
    let unlit = results.iter().find(|r| r.0 == 301).unwrap().1;
    let lit = results.iter().find(|r| r.0 == 302).unwrap().1;
    assert_eq!(unlit.0, 4);
    assert_eq!(unlit.1, 0, "filtered unlit job must omit normals");
    assert_eq!(unlit.2, 0, "filtered unlit job must omit tangents");
    assert_eq!(unlit.3, 4, "filtered unlit job must preserve colors");
    assert_eq!(lit.0, 4);
    assert_eq!(lit.1, 4, "unfiltered lit control job must preserve normals");
    assert_eq!(
        lit.2, 4,
        "unfiltered lit control job must preserve tangents"
    );
    assert_eq!(lit.3, 4);
}

#[test]
fn batch_monotonic_index_cache_skips_steady_and_reuploads_on_grow_or_mesh_change() {
    let mut p0 = sample_particle(1);
    let mut p1 = sample_particle(2);
    let mut p2 = sample_particle(3);
    p0.position = [0.0, 0.0, 0.0];
    p1.position = [1.0, 0.0, 0.0];
    p2.position = [2.0, 0.0, 0.0];
    let particles = [p0, p1, p2];
    let quad_cfg = NativeParticleBuildConfig {
        flags: BUILD_FLAG_MEASURED | BUILD_FLAG_STREAM_COLORS | BUILD_FLAG_FAST_DEFAULT_UV,
        render_mode: RENDER_MODE_BILLBOARD,
        alignment: ALIGN_VIEW,
        stream_count: 3,
        uv_channel_count: 1,
        to_world: identity_mat(),
        local_frame: identity_mat(),
        emitter_scale: [1.0, 1.0, 1.0],
        system_rotation: [0.0, 0.0, 0.0, 1.0],
        output_rotation: [0.0, 0.0, 0.0, 1.0],
        min_particle_size: 0.0,
        max_particle_size: 0.5,
        normal_direction: 1.0,
        view: default_view(),
        ..Default::default()
    };
    let curves = [NativeCurve::default(); MESH_CURVE_SLOTS];
    let gradients = [NativeGradient::default(); MESH_GRADIENT_SLOTS];
    let streams = [STREAM_POSITION, STREAM_COLOR, STREAM_UV];

    let sm_verts = [[0.0_f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
    let sm_idx_a = [0i32, 1, 2];
    let sm_idx_b = [0i32, 2, 1];
    let sm_a = NativeSourceMesh {
        vertices: sm_verts.as_ptr(),
        normals: std::ptr::null(),
        tangents: std::ptr::null(),
        colors: std::ptr::null(),
        uvs: [std::ptr::null(); 4],
        uv_lens: [0; 4],
        indices: sm_idx_a.as_ptr(),
        vertex_count: 3,
        normal_count: 0,
        tangent_count: 0,
        color_count: 0,
        index_count: 3,
        bounds_size: [1.0; 3],
    };
    let sm_b = NativeSourceMesh {
        indices: sm_idx_b.as_ptr(),
        ..sm_a
    };

    let mut gpu_cache = ParticleGpuIndexCache::default();
    let run_step = |q_cnt: u32,
                    m_cnt: u32,
                    sm: &NativeSourceMesh,
                    q_handle: u64,
                    cache: &mut ParticleGpuIndexCache| {
        let jobs = [
            NativeParticleMeshBatchJob {
                mesh_handle: q_handle,
                material_handle: 10,
                particles: particles.as_ptr(),
                custom1: std::ptr::null(),
                custom2: std::ptr::null(),
                particle_count: q_cnt,
                custom1_len: 0,
                custom2_len: 0,
                needed_verts: q_cnt * 4,
                needed_indices: q_cnt * 6,
                cfg_index: 0,
                curve_offset: 0,
                curve_count: MESH_CURVE_SLOTS as u32,
                gradient_offset: 0,
                gradient_count: MESH_GRADIENT_SLOTS as u32,
                sprite_rect_offset: 0,
                sprite_rect_count: 0,
                stream_offset: 0,
                source_mesh_offset: 0,
                source_mesh_count: 0,
                trail_input_offset: 0,
                trail_input_count: 0,
                kind: BATCH_JOB_QUADS,
                uv_channel_mask: 1,
                _pad0: 0,
                _pad1: 0,
            },
            NativeParticleMeshBatchJob {
                mesh_handle: 502,
                material_handle: 11,
                particles: particles.as_ptr(),
                custom1: std::ptr::null(),
                custom2: std::ptr::null(),
                particle_count: m_cnt,
                custom1_len: 0,
                custom2_len: 0,
                needed_verts: m_cnt * 3,
                needed_indices: m_cnt * 3,
                cfg_index: 0,
                curve_offset: 0,
                curve_count: MESH_CURVE_SLOTS as u32,
                gradient_offset: 0,
                gradient_count: MESH_GRADIENT_SLOTS as u32,
                sprite_rect_offset: 0,
                sprite_rect_count: 0,
                stream_offset: 0,
                source_mesh_offset: 0,
                source_mesh_count: 1,
                trail_input_offset: 0,
                trail_input_count: 0,
                kind: BATCH_JOB_MESHES,
                uv_channel_mask: 1,
                _pad0: 0,
                _pad1: 0,
            },
        ];
        let mut out_results = [NativeParticleMeshResult::default(); 2];
        let mut out_status = [0u8; 2];
        let req = NativeParticleMeshBatchRequest {
            struct_size: size_of::<NativeParticleMeshBatchRequest>() as u32,
            job_size: size_of::<NativeParticleMeshBatchJob>() as u32,
            jobs: jobs.as_ptr(),
            job_count: 2,
            quad_cfg_count: 1,
            quad_cfgs: &quad_cfg,
            trail_cfgs: std::ptr::null(),
            trail_cfg_count: 0,
            curve_count: curves.len() as u32,
            curves: curves.as_ptr(),
            keys: std::ptr::null(),
            key_count: 0,
            gradient_count: gradients.len() as u32,
            gradients: gradients.as_ptr(),
            color_keys: std::ptr::null(),
            color_key_count: 0,
            alpha_key_count: 0,
            alpha_keys: std::ptr::null(),
            sprite_rects: std::ptr::null(),
            sprite_rect_count: 0,
            stream_count: streams.len() as u32,
            streams: streams.as_ptr(),
            source_meshes: sm,
            source_mesh_count: 1,
            trail_input_count: 0,
            trail_inputs: std::ptr::null(),
            trail_points: std::ptr::null(),
            trail_point_count: 0,
            trail_time_count: 0,
            trail_times: std::ptr::null(),
            ribbon_widths: std::ptr::null(),
            ribbon_colors: std::ptr::null(),
            ribbon_elem_count: 0,
            _pad: 0,
            out_results: out_results.as_mut_ptr(),
            out_status: out_status.as_mut_ptr(),
        };
        let res = unsafe {
            build_batch_parallel_cached(
                &req,
                |_| false,
                Some(cache),
                |_, _, snap| {
                    Some((
                        snap.index_pattern_tag,
                        snap.indices_unchanged,
                        snap.indices.to_vec(),
                    ))
                },
            )
        }
        .unwrap();
        assert_eq!(out_status, [1, 1]);
        res
    };

    // 1. Initial upload (2 quads, 2 meshes): must upload indices.
    let r1 = run_step(2, 2, &sm_a, 501, &mut gpu_cache);
    let q1 = &r1.iter().find(|x| x.0 == 501).unwrap().1;
    let m1 = &r1.iter().find(|x| x.0 == 502).unwrap().1;
    assert_eq!(q1.0, INDEX_PATTERN_QUADS);
    assert!(!q1.1);
    assert_eq!(q1.2, vec![0, 1, 2, 0, 2, 3, 4, 5, 6, 4, 6, 7]);
    assert_ne!(m1.0, 0);
    assert!(!m1.1);
    assert_eq!(m1.2, vec![0, 1, 2, 3, 4, 5]);

    // 2. Shrink (1 quad, 1 mesh): indices_unchanged MUST be true and prefix intact.
    let r2 = run_step(1, 1, &sm_a, 501, &mut gpu_cache);
    let q2 = &r2.iter().find(|x| x.0 == 501).unwrap().1;
    let m2 = &r2.iter().find(|x| x.0 == 502).unwrap().1;
    assert!(q2.1, "shrunk quad mesh must reuse GPU index buffer");
    assert_eq!(q2.2, vec![0, 1, 2, 0, 2, 3]);
    assert!(
        m2.1,
        "shrunk single-source mesh must reuse GPU index buffer"
    );
    assert_eq!(m2.2, vec![0, 1, 2]);

    // 3. Grow past high-water mark (3 quads, 3 meshes): must re-upload and fill suffix accurately.
    let r3 = run_step(3, 3, &sm_a, 501, &mut gpu_cache);
    let q3 = &r3.iter().find(|x| x.0 == 501).unwrap().1;
    let m3 = &r3.iter().find(|x| x.0 == 502).unwrap().1;
    assert!(!q3.1, "grown quad mesh must upload new suffix");
    assert_eq!(
        q3.2,
        vec![0, 1, 2, 0, 2, 3, 4, 5, 6, 4, 6, 7, 8, 9, 10, 8, 10, 11]
    );
    assert!(!m3.1, "grown single-source mesh must upload new suffix");
    assert_eq!(m3.2, vec![0, 1, 2, 3, 4, 5, 6, 7, 8]);

    // 4. Control: invalidating a handle, changing handle, or changing source mesh winding MUST re-upload.
    gpu_cache.invalidate(501);
    let r4 = run_step(2, 2, &sm_b, 501, &mut gpu_cache);
    let q4 = &r4.iter().find(|x| x.0 == 501).unwrap().1;
    let m4 = &r4.iter().find(|x| x.0 == 502).unwrap().1;
    assert!(!q4.1, "invalidated mesh handle must re-upload indices");
    assert!(!m4.1, "changed source mesh indices must re-upload");
    assert_ne!(m4.0, m1.0);
    assert_eq!(m4.2, vec![0, 2, 1, 3, 5, 4]);
}
