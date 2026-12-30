use super::color::*;
use super::eval::*;
use super::ffi::*;
use super::math::*;
use super::meshes::*;
use super::quads::*;
use super::scratch::*;
use super::sort::*;
use super::staging::*;
use super::streams::*;
use super::trails::*;
use super::types::*;
use super::*;
use crate::particles::{
    FLAG_AGE_INITIALIZED, NativeCurve, NativeParticle, vec3_add, vec3_scale_scalar,
};

mod batch;

fn identity_mat() -> [f32; 16] {
    [
        1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
    ]
}

fn default_view() -> NativeParticleView {
    NativeParticleView {
        position: [0.0, 0.0, -10.0],
        orthographic: 0,
        right: [1.0, 0.0, 0.0],
        orthographic_size: 5.0,
        up: [0.0, 1.0, 0.0],
        tan_half_fov: 0.57735026,
        forward: [0.0, 0.0, 1.0],
        aspect: 1.5,
        velocity: [0.0, 0.0, 0.0],
        _pad: 0,
    }
}

fn sample_particle(i: usize) -> NativeParticle {
    NativeParticle {
        position: [
            (i as f32) * 0.13 - 5.0,
            ((i * 7) % 19) as f32 * 0.25,
            ((i * 11) % 23) as f32 * 0.3,
        ],
        velocity: [1.5, -0.4 + (i % 5) as f32 * 0.2, 0.8],
        animated_velocity: [0.1, 0.2, -0.1],
        inherited_velocity: [0.0; 3],
        noise_impulse: [0.2, -0.1, 0.3],
        noise_sum: [0.4, 0.5, -0.2],
        axis_of_rotation: [0.0, 1.0, 0.0],
        rotation: [
            0.1 * (i % 7) as f32,
            0.2 * (i % 5) as f32,
            0.3 * (i % 11) as f32,
        ],
        angular_velocity: [0.0, 0.0, 0.5],
        start_size: [0.5 + (i % 4) as f32 * 0.25, 0.6, 0.7],
        start_color: [220, 160, 90, 200],
        random_seed: (i as u32).wrapping_mul(2654435761).wrapping_add(17),
        parent_random_seed: 1,
        lifetime: 2.0,
        start_lifetime: 4.0,
        age_percent: ((i % 99) as f32) + 0.5,
        inv_start_lifetime: 0.25,
        mesh_index: 0,
        emit_accumulator0: 0.0,
        emit_accumulator1: 0.0,
        flags: FLAG_AGE_INITIALIZED,
        trail_id: 0,
        custom_run: 0,
        custom_age: 0.5,
    }
}

#[test]
fn ffi_abi_sizes_and_null_pointer_safety() {
    let a = api();
    assert_eq!(a.version, PARTICLE_MESH_API_VERSION);
    assert_eq!(a.gradient_size, 72);
    assert_eq!(a.result_size, 32);
    assert_eq!(a.trail_input_size, 52);

    // Null pointer safety on every FFI entry point.
    assert_eq!(
        (a.sort_particles)(
            std::ptr::null(),
            4,
            SORT_MODE_DISTANCE,
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null_mut(),
            0
        ),
        0
    );

    let mut res = NativeParticleMeshResult::default();
    assert_eq!(
        (a.build_quads)(
            std::ptr::null(),
            10,
            std::ptr::null(),
            std::ptr::null(),
            0,
            std::ptr::null(),
            0,
            std::ptr::null(),
            0,
            std::ptr::null(),
            0,
            std::ptr::null(),
            0,
            std::ptr::null(),
            0,
            std::ptr::null(),
            std::ptr::null(),
            0,
            std::ptr::null(),
            0,
            std::ptr::null(),
            &mut res
        ),
        0
    );
    assert_eq!(res.vertex_count, 0);

    assert_eq!(
        (a.build_meshes)(
            std::ptr::null(),
            10,
            std::ptr::null(),
            std::ptr::null(),
            0,
            std::ptr::null(),
            0,
            std::ptr::null(),
            0,
            std::ptr::null(),
            0,
            std::ptr::null(),
            0,
            std::ptr::null(),
            0,
            std::ptr::null(),
            std::ptr::null(),
            0,
            std::ptr::null(),
            0,
            std::ptr::null(),
            0,
            std::ptr::null(),
            &mut res
        ),
        0
    );
    assert_eq!(res.vertex_count, 0);

    assert_eq!(
        (a.build_trails)(
            std::ptr::null(),
            2,
            std::ptr::null(),
            0,
            std::ptr::null(),
            0,
            std::ptr::null(),
            std::ptr::null(),
            0,
            std::ptr::null(),
            std::ptr::null(),
            0,
            std::ptr::null(),
            0,
            std::ptr::null(),
            0,
            std::ptr::null(),
            std::ptr::null(),
            &mut res
        ),
        0
    );
    assert_eq!(res.vertex_count, 0);
}

#[test]
fn parallel_quads_match_sequential_bit_for_bit() {
    let n = PARALLEL_QUAD_THRESHOLD + 257;
    let particles: Vec<NativeParticle> = (0..n).map(sample_particle).collect();
    let curves = [NativeCurve::default(); MESH_CURVE_SLOTS];
    let gradients = [NativeGradient::default(); MESH_GRADIENT_SLOTS];
    let streams = [STREAM_POSITION, STREAM_NORMAL, STREAM_COLOR, STREAM_UV];
    let cfg = NativeParticleBuildConfig {
        flags: BUILD_FLAG_MEASURED
            | BUILD_FLAG_STREAM_NORMALS
            | BUILD_FLAG_STREAM_COLORS
            | BUILD_FLAG_FAST_DEFAULT_UV,
        render_mode: RENDER_MODE_BILLBOARD,
        sort_mode: SORT_MODE_DISTANCE,
        alignment: ALIGN_VIEW,
        stream_count: streams.len() as u8,
        uv_channel_count: 1,
        to_world: identity_mat(),
        local_frame: identity_mat(),
        emitter_scale: [1.2, 0.8, 1.0],
        system_rotation: [0.0, 0.0, 0.0, 1.0],
        output_rotation: [0.0, 0.0, 0.0, 1.0],
        max_particle_size: 0.5,
        normal_direction: 0.5,
        length_scale: 2.0,
        view: default_view(),
        ..Default::default()
    };

    let mut par_pos = vec![[0.0_f32; 3]; n * 4];
    let mut par_nrm = vec![[0.0_f32; 3]; n * 4];
    let mut par_col = vec![[0u8; 4]; n * 4];
    let mut par_uv0 = vec![[0.0_f32; 4]; n * 4];
    let mut par_idx = vec![0i32; n * 6];
    let par_out = NativeParticleMeshOutputs {
        positions: par_pos.as_mut_ptr(),
        normals: par_nrm.as_mut_ptr(),
        tangents: std::ptr::null_mut(),
        colors: par_col.as_mut_ptr(),
        uvs: [
            par_uv0.as_mut_ptr(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        ],
        indices: par_idx.as_mut_ptr(),
        vertex_capacity: (n * 4) as u32,
        index_capacity: (n * 6) as u32,
        particle_first: std::ptr::null_mut(),
        particle_first_index: std::ptr::null_mut(),
        particle_centres: std::ptr::null_mut(),
        particle_transforms: std::ptr::null_mut(),
        particle_capacity: 0,
        _pad: 0,
    };
    let mut par_res = NativeParticleMeshResult::default();
    let ok = ffi_build_quads(
        particles.as_ptr(),
        n as u32,
        &cfg,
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
        &par_out,
        &mut par_res,
    );
    assert_eq!(ok, 1);
    assert_eq!(par_res.vertex_count as usize, n * 4);
    assert_eq!(par_res.index_count as usize, n * 6);
    assert_eq!(par_res.particle_count as usize, n);

    // Compute sequential reference via direct emit_quad_particle over the same sorted order.
    let mut order = Vec::new();
    let mut keys = Vec::new();
    let mut sort_scratch = Vec::new();
    let drawn = compute_sort_order(
        &particles,
        cfg.sort_mode,
        &cfg.to_world,
        &cfg.view,
        &mut order,
        &mut keys,
        &mut sort_scratch,
    );
    assert_eq!(drawn, n);
    let mut seq_pos = vec![[0.0_f32; 3]; n * 4];
    let mut seq_nrm = vec![[0.0_f32; 3]; n * 4];
    let mut seq_col = vec![[0u8; 4]; n * 4];
    let mut seq_uv0 = vec![[0.0_f32; 4]; n * 4];
    let mut seq_idx = vec![0i32; n * 6];
    let seq_out = NativeParticleMeshOutputs {
        positions: seq_pos.as_mut_ptr(),
        normals: seq_nrm.as_mut_ptr(),
        tangents: std::ptr::null_mut(),
        colors: seq_col.as_mut_ptr(),
        uvs: [
            seq_uv0.as_mut_ptr(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        ],
        indices: seq_idx.as_mut_ptr(),
        vertex_capacity: (n * 4) as u32,
        index_capacity: (n * 6) as u32,
        particle_first: std::ptr::null_mut(),
        particle_first_index: std::ptr::null_mut(),
        particle_centres: std::ptr::null_mut(),
        particle_transforms: std::ptr::null_mut(),
        particle_capacity: 0,
        _pad: 0,
    };
    let ctx = BuildContext {
        cfg: &cfg,
        curves: &curves,
        keys: &[],
        gradients: &gradients,
        color_keys: &[],
        alpha_keys: &[],
        sprite_rects: &[],
        streams: &streams,
        custom1: &[],
        custom2: &[],
    };
    let pre = QuadPrecomputed::of(&cfg);
    let mut cmin = [f32::MAX; 3];
    let mut cmax = [-f32::MAX; 3];
    for (draw_idx, &pi_i32) in order.iter().enumerate() {
        let pi = pi_i32 as usize;
        let (mn, mx) =
            unsafe { emit_quad_particle(&ctx, &pre, &particles[pi], pi, draw_idx, &seq_out, 0) };
        cmin = vec3_min(cmin, mn);
        cmax = vec3_max(cmax, mx);
    }
    assert_eq!(par_pos, seq_pos);
    assert_eq!(par_nrm, seq_nrm);
    assert_eq!(par_col, seq_col);
    assert_eq!(par_uv0, seq_uv0);
    assert_eq!(par_idx, seq_idx);
    assert_eq!(par_res.center, vec3_scale_scalar(vec3_add(cmin, cmax), 0.5));
}

#[test]
fn pseudo_inverse_transpose_handles_singular_and_zero_matrices() {
    let zero = [0.0_f32; 16];
    let r0 = pseudo_inverse_transpose_3x3(&zero);
    assert_eq!(r0[0], 0.0);
    assert_eq!(r0[5], 0.0);
    assert_eq!(r0[10], 0.0);

    // Rank-2 degenerate matrix (z-scale collapsed to 0): SVD keeps non-zero singular values.
    let mut flat = identity_mat();
    flat[0] = 2.0;
    flat[5] = 4.0;
    flat[10] = 0.0;
    let r_flat = pseudo_inverse_transpose_3x3(&flat);
    assert!((r_flat[0] - 0.5).abs() < 1e-5);
    assert!((r_flat[5] - 0.25).abs() < 1e-5);
    assert!(r_flat[10].abs() < 1e-5);
}

#[test]
fn capacity_guard_rejects_undersized_buffers() {
    let particles = [sample_particle(0), sample_particle(1)];
    let curves = [NativeCurve::default(); MESH_CURVE_SLOTS];
    let gradients = [NativeGradient::default(); MESH_GRADIENT_SLOTS];
    let cfg = NativeParticleBuildConfig {
        to_world: identity_mat(),
        local_frame: identity_mat(),
        emitter_scale: [1.0; 3],
        system_rotation: [0.0, 0.0, 0.0, 1.0],
        output_rotation: [0.0, 0.0, 0.0, 1.0],
        view: default_view(),
        ..Default::default()
    };
    let mut pos = [[0.0_f32; 3]; 4]; // only fits 1 quad, need 2 (8 verts)
    let mut idx = [0i32; 6];
    let out = NativeParticleMeshOutputs {
        positions: pos.as_mut_ptr(),
        normals: std::ptr::null_mut(),
        tangents: std::ptr::null_mut(),
        colors: std::ptr::null_mut(),
        uvs: [std::ptr::null_mut(); 8],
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
        2,
        &cfg,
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
        std::ptr::null(),
        std::ptr::null(),
        0,
        std::ptr::null(),
        0,
        &out,
        &mut res,
    );
    assert_eq!(ok, 0);
    assert_eq!(res.vertex_count, 0);
}

#[test]
fn trail_capacity_exhaustion_returns_failure() {
    let trails = [NativeTrailInput {
        head: [0.0, 0.0, 0.0],
        width: 0.5,
        color: [255, 255, 255, 255],
        lifetime: 2.0,
        head_time: 1.0,
        width_random: 0.5,
        color_random: 0.5,
        point_offset: 0,
        point_count: 3,
        ribbon_offset: 0,
        flags: 0,
    }];
    let pts = [[0.0, 0.0, 1.0], [0.0, 0.0, 2.0], [0.0, 0.0, 3.0]];
    let times = [0.2, 0.5, 0.8];
    let cfg = NativeTrailBuildConfig {
        flags: TRAIL_FLAG_MEASURED | TRAIL_FLAG_FAST_DEFAULT_UV,
        to_world: identity_mat(),
        trail_time: 1.0,
        uniform_scale: 1.0,
        maximum_size: 1.0,
        texture_scale_x: 1.0,
        view: default_view(),
        width_over_trail: NativeCurve {
            scalar: 1.0,
            ..Default::default()
        },
        color_over_trail: NativeGradient {
            color_max: [1.0, 1.0, 1.0, 1.0],
            color_min: [1.0, 1.0, 1.0, 1.0],
            ..Default::default()
        },
        ..Default::default()
    };
    // 4 points => needs 8 vertices and 18 indices; provide capacity for only 4 vertices.
    let mut pos = [[0.0_f32; 3]; 4];
    let mut idx = [0i32; 6];
    let out = NativeParticleMeshOutputs {
        positions: pos.as_mut_ptr(),
        normals: std::ptr::null_mut(),
        tangents: std::ptr::null_mut(),
        colors: std::ptr::null_mut(),
        uvs: [std::ptr::null_mut(); 8],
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
    let ok = ffi_build_trails(
        trails.as_ptr(),
        trails.len() as u32,
        pts.as_ptr(),
        pts.len() as u32,
        times.as_ptr(),
        times.len() as u32,
        std::ptr::null(),
        std::ptr::null(),
        0,
        &cfg,
        std::ptr::null(),
        0,
        std::ptr::null(),
        0,
        std::ptr::null(),
        0,
        std::ptr::null(),
        &out,
        &mut res,
    );
    assert_eq!(ok, 0);
    assert_eq!(res.vertex_count, 0);
}

#[test]
fn mesh_zero_vertex_and_zero_index_edge_cases_and_last_vertex_finite() {
    let mut particles = [sample_particle(0), sample_particle(1)];
    let curves = [NativeCurve::default(); MESH_CURVE_SLOTS];
    let gradients = [NativeGradient::default(); MESH_GRADIENT_SLOTS];
    let cfg = NativeParticleBuildConfig {
        flags: BUILD_FLAG_MEASURED | BUILD_FLAG_FAST_DEFAULT_UV,
        render_mode: RENDER_MODE_MESH,
        to_world: identity_mat(),
        local_frame: identity_mat(),
        emitter_scale: [1.0; 3],
        system_rotation: [0.0, 0.0, 0.0, 1.0],
        output_rotation: [0.0, 0.0, 0.0, 1.0],
        view: default_view(),
        ..Default::default()
    };

    // Case 1: 0-vertex source mesh with non-empty index array must produce 0 vertices & 0 indices.
    let orphan_indices = [0i32, 1, 2];
    let empty_v_mesh = NativeSourceMesh {
        vertices: std::ptr::null(),
        normals: std::ptr::null(),
        tangents: std::ptr::null(),
        colors: std::ptr::null(),
        uvs: [std::ptr::null(); 4],
        uv_lens: [0; 4],
        indices: orphan_indices.as_ptr(),
        vertex_count: 0,
        normal_count: 0,
        tangent_count: 0,
        color_count: 0,
        index_count: orphan_indices.len() as u32,
        bounds_size: [0.0; 3],
    };
    let empty_out = NativeParticleMeshOutputs {
        positions: std::ptr::null_mut(),
        normals: std::ptr::null_mut(),
        tangents: std::ptr::null_mut(),
        colors: std::ptr::null_mut(),
        uvs: [std::ptr::null_mut(); 8],
        indices: std::ptr::null_mut(),
        vertex_capacity: 0,
        index_capacity: 0,
        particle_first: std::ptr::null_mut(),
        particle_first_index: std::ptr::null_mut(),
        particle_centres: std::ptr::null_mut(),
        particle_transforms: std::ptr::null_mut(),
        particle_capacity: 0,
        _pad: 0,
    };
    let mut res = NativeParticleMeshResult::default();
    let ok = ffi_build_meshes(
        particles.as_ptr(),
        particles.len() as u32,
        &cfg,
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
        std::ptr::null(),
        std::ptr::null(),
        0,
        std::ptr::null(),
        0,
        &empty_v_mesh,
        1,
        &empty_out,
        &mut res,
    );
    assert_eq!(ok, 1);
    assert_eq!(res.vertex_count, 0);
    assert_eq!(res.index_count, 0);

    // Case 2: Vertices with 0 triangle indices must succeed even when out.indices is null,
    // and last_vertex_finite reflects finite vs NaN output vertices.
    let src_verts = [[0.0_f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
    let no_idx_mesh = NativeSourceMesh {
        vertices: src_verts.as_ptr(),
        normals: std::ptr::null(),
        tangents: std::ptr::null(),
        colors: std::ptr::null(),
        uvs: [std::ptr::null(); 4],
        uv_lens: [0; 4],
        indices: std::ptr::null(),
        vertex_count: src_verts.len() as u32,
        normal_count: 0,
        tangent_count: 0,
        color_count: 0,
        index_count: 0,
        bounds_size: [1.0, 1.0, 0.0],
    };
    let mut out_pos = [[0.0_f32; 3]; 6];
    let no_idx_out = NativeParticleMeshOutputs {
        positions: out_pos.as_mut_ptr(),
        normals: std::ptr::null_mut(),
        tangents: std::ptr::null_mut(),
        colors: std::ptr::null_mut(),
        uvs: [std::ptr::null_mut(); 8],
        indices: std::ptr::null_mut(),
        vertex_capacity: 6,
        index_capacity: 0,
        particle_first: std::ptr::null_mut(),
        particle_first_index: std::ptr::null_mut(),
        particle_centres: std::ptr::null_mut(),
        particle_transforms: std::ptr::null_mut(),
        particle_capacity: 0,
        _pad: 0,
    };
    let ok2 = ffi_build_meshes(
        particles.as_ptr(),
        particles.len() as u32,
        &cfg,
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
        std::ptr::null(),
        std::ptr::null(),
        0,
        std::ptr::null(),
        0,
        &no_idx_mesh,
        1,
        &no_idx_out,
        &mut res,
    );
    assert_eq!(ok2, 1);
    assert_eq!(res.vertex_count, 6);
    assert_eq!(res.index_count, 0);
    assert_eq!(res.last_vertex_finite, 1);

    // Non-finite last particle position sets last_vertex_finite = 0.
    particles[1].position = [f32::NAN, 0.0, 0.0];
    let ok3 = ffi_build_meshes(
        particles.as_ptr(),
        particles.len() as u32,
        &cfg,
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
        std::ptr::null(),
        std::ptr::null(),
        0,
        std::ptr::null(),
        0,
        &no_idx_mesh,
        1,
        &no_idx_out,
        &mut res,
    );
    assert_eq!(ok3, 1);
    assert_eq!(res.last_vertex_finite, 0);

    // grad_step propagates NaN like C# Math.Min(Math.Max(...)).
    assert!(grad_step(f32::NAN, 0.0, KEY_STEPS).is_nan());
}

#[test]
fn native_staging_buffers_build_quads_meshes_and_trails_and_reset() {
    let _guard = crate::particle_mesh::staging::test_global_lock();
    let particles = [sample_particle(0), sample_particle(1)];
    let curves = [NativeCurve::default(); MESH_CURVE_SLOTS];
    let gradients = [NativeGradient::default(); MESH_GRADIENT_SLOTS];

    let buf_id = ffi_buffer_create();
    assert_ne!(buf_id, 0);

    // 1. Quads native build + snapshot inspection.
    let quad_cfg = NativeParticleBuildConfig {
        flags: BUILD_FLAG_MEASURED
            | BUILD_FLAG_FAST_DEFAULT_UV
            | BUILD_FLAG_STREAM_NORMALS
            | BUILD_FLAG_STREAM_COLORS,
        render_mode: RENDER_MODE_BILLBOARD,
        uv_channel_count: 1,
        to_world: identity_mat(),
        local_frame: identity_mat(),
        emitter_scale: [1.0; 3],
        system_rotation: [0.0, 0.0, 0.0, 1.0],
        output_rotation: [0.0, 0.0, 0.0, 1.0],
        view: default_view(),
        ..Default::default()
    };
    let mut res = NativeParticleMeshResult::default();
    assert_eq!(
        ffi_build_quads_native(
            buf_id,
            8,
            12,
            1,
            particles.as_ptr(),
            particles.len() as u32,
            &quad_cfg,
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
            std::ptr::null(),
            std::ptr::null(),
            0,
            std::ptr::null(),
            0,
            &mut res,
        ),
        1
    );
    assert_eq!(res.vertex_count, 8);
    assert_eq!(res.index_count, 12);
    let snap_ok = with_native_mesh(buf_id, |snap| {
        assert_eq!(snap.positions.len(), 8);
        assert_eq!(snap.normals.len(), 8);
        assert_eq!(snap.colors.len(), 8);
        assert_eq!(snap.uvs[0].len(), 8);
        assert_eq!(snap.indices.len(), 12);
        true
    });
    assert_eq!(snap_ok, Some(true));

    // 2. Meshes native build reusing the same staging buffer.
    let src_verts = [[0.0_f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
    let src_indices = [0i32, 1, 2];
    let src_mesh = NativeSourceMesh {
        vertices: src_verts.as_ptr(),
        normals: std::ptr::null(),
        tangents: std::ptr::null(),
        colors: std::ptr::null(),
        uvs: [std::ptr::null(); 4],
        uv_lens: [0; 4],
        indices: src_indices.as_ptr(),
        vertex_count: 3,
        normal_count: 0,
        tangent_count: 0,
        color_count: 0,
        index_count: 3,
        bounds_size: [1.0, 1.0, 0.0],
    };
    let mut mesh_cfg = quad_cfg;
    mesh_cfg.render_mode = RENDER_MODE_MESH;
    assert_eq!(
        ffi_build_meshes_native(
            buf_id,
            6,
            6,
            1,
            particles.as_ptr(),
            particles.len() as u32,
            &mesh_cfg,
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
            std::ptr::null(),
            std::ptr::null(),
            0,
            std::ptr::null(),
            0,
            &src_mesh,
            1,
            &mut res,
        ),
        1
    );
    assert_eq!(res.vertex_count, 6);
    assert_eq!(res.index_count, 6);
    let mesh_ok = with_native_mesh(buf_id, |snap| {
        assert_eq!(snap.positions.len(), 6);
        assert_eq!(snap.indices.len(), 6);
        true
    });
    assert_eq!(mesh_ok, Some(true));

    // 3. Trails native build reusing the same staging buffer.
    let trails = [NativeTrailInput {
        head: [0.0, 0.0, 0.0],
        width: 0.5,
        color: [255, 255, 255, 255],
        lifetime: 2.0,
        head_time: 1.0,
        width_random: 0.5,
        color_random: 0.5,
        point_offset: 0,
        point_count: 2,
        ribbon_offset: 0,
        flags: 0,
    }];
    let pts = [[0.0, 0.0, 1.0], [0.0, 0.0, 2.0]];
    let times = [0.2, 0.8];
    let trail_cfg = NativeTrailBuildConfig {
        flags: TRAIL_FLAG_MEASURED | TRAIL_FLAG_FAST_DEFAULT_UV | TRAIL_FLAG_STREAM_COLORS,
        uv_channel_count: 1,
        to_world: identity_mat(),
        trail_time: 1.0,
        uniform_scale: 1.0,
        maximum_size: 1.0,
        texture_scale_x: 1.0,
        view: default_view(),
        width_over_trail: NativeCurve {
            scalar: 1.0,
            ..Default::default()
        },
        color_over_trail: NativeGradient {
            color_max: [1.0, 1.0, 1.0, 1.0],
            color_min: [1.0, 1.0, 1.0, 1.0],
            ..Default::default()
        },
        ..Default::default()
    };
    assert_eq!(
        ffi_build_trails_native(
            buf_id,
            6,
            12,
            1,
            trails.as_ptr(),
            trails.len() as u32,
            pts.as_ptr(),
            pts.len() as u32,
            times.as_ptr(),
            times.len() as u32,
            std::ptr::null(),
            std::ptr::null(),
            0,
            &trail_cfg,
            std::ptr::null(),
            0,
            std::ptr::null(),
            0,
            std::ptr::null(),
            0,
            std::ptr::null(),
            &mut res,
        ),
        1
    );
    assert_eq!(res.vertex_count, 6);
    assert_eq!(res.index_count, 12);
    let trail_ok = with_native_mesh(buf_id, |snap| {
        assert_eq!(snap.positions.len(), 6);
        assert_eq!(snap.indices.len(), 12);
        true
    });
    assert_eq!(trail_ok, Some(true));

    // 4. Destroy removes the buffer cleanly.
    ffi_buffer_destroy(buf_id);
    assert_eq!(with_native_mesh(buf_id, |_| true), None);
}

#[test]
fn gamma_u8_to_linear_lut_matches_scalar_exact() {
    for b in 0u8..=255 {
        assert_eq!(
            gamma_u8_to_linear(b).to_bits(),
            gamma_to_linear_space(b as f32 / 255.0_f32).to_bits(),
            "mismatch at byte {b}"
        );
    }
}

#[test]
fn eval_single_gradient_two_key_and_constant_shortcuts_match_general_path() {
    let color_const = [
        NativeGradientColorKey {
            color: [0.4, 0.6, 0.8, 1.0],
            time: 0.0,
        },
        NativeGradientColorKey {
            color: [0.4, 0.6, 0.8, 1.0],
            time: 1.0,
        },
    ];
    let color_const_3 = [
        color_const[0],
        NativeGradientColorKey {
            color: [0.4, 0.6, 0.8, 1.0],
            time: 0.5,
        },
        color_const[1],
    ];
    let alpha_fade = [
        NativeGradientAlphaKey {
            alpha: 1.0,
            time: 0.0,
        },
        NativeGradientAlphaKey {
            alpha: 0.0,
            time: 1.0,
        },
    ];
    let alpha_fade_3 = [
        alpha_fade[0],
        NativeGradientAlphaKey {
            alpha: 0.5,
            time: 0.5,
        },
        alpha_fade[1],
    ];
    let alpha_const = [
        NativeGradientAlphaKey {
            alpha: 0.75,
            time: 0.0,
        },
        NativeGradientAlphaKey {
            alpha: 0.75,
            time: 1.0,
        },
    ];
    for i in 0..=20 {
        let t = i as f32 / 20.0_f32;
        let a = eval_single_gradient(GRAD_INTERP_BLEND, false, &color_const, &alpha_fade, t);
        let b = eval_single_gradient(GRAD_INTERP_BLEND, false, &color_const_3, &alpha_fade_3, t);
        assert_eq!(a[0], b[0]);
        assert_eq!(a[1], b[1]);
        assert_eq!(a[2], b[2]);
        assert!((a[3] - b[3]).abs() <= 1e-4);

        let c = eval_single_gradient(GRAD_INTERP_BLEND, false, &color_const, &alpha_const, t);
        assert_eq!(c, [0.4, 0.6, 0.8, 0.75]);
    }
    // NaN time must not take the 2-key constant shortcut (must match general path NaN propagation).
    let nan_2 = eval_single_gradient(
        GRAD_INTERP_BLEND,
        false,
        &color_const,
        &alpha_const,
        f32::NAN,
    );
    let alpha_const_3 = [
        alpha_const[0],
        NativeGradientAlphaKey {
            alpha: 0.75,
            time: 0.5,
        },
        alpha_const[1],
    ];
    let nan_3 = eval_single_gradient(
        GRAD_INTERP_BLEND,
        false,
        &color_const_3,
        &alpha_const_3,
        f32::NAN,
    );
    for ch in 0..4 {
        assert_eq!(nan_2[ch].is_nan(), nan_3[ch].is_nan());
    }
}

#[test]
fn parallel_trails_match_sequential_bit_for_bit() {
    let mut trails = Vec::new();
    let mut all_points = Vec::new();
    let mut all_times = Vec::new();
    // Mix empty, 1-point, and long trails to exceed both PARALLEL_TRAIL_MIN_TRAILS (16)
    // and PARALLEL_TRAIL_MIN_VERTS (2048).
    for t in 0..24usize {
        let p_off = all_points.len() as u32;
        let p_cnt: usize = match t % 4 {
            0 => 0,
            1 => 1,
            _ => 90,
        };
        for j in 0..p_cnt {
            let fj = j as f32;
            let ft = t as f32;
            all_points.push([ft * 0.5 + fj * 0.1, (fj * 0.2).sin(), ft * 0.3 + fj * 0.05]);
            all_times.push(fj * 0.01);
        }
        trails.push(NativeTrailInput {
            head: [t as f32 * 0.5 + p_cnt as f32 * 0.1, 0.5, t as f32 * 0.3],
            width: 0.2 + (t % 5) as f32 * 0.05,
            color: [200, 120, 80, 255],
            lifetime: 1.0,
            head_time: 1.0,
            width_random: 0.5,
            color_random: 0.5,
            point_offset: p_off,
            point_count: p_cnt as u32,
            ribbon_offset: 0,
            flags: 0,
        });
    }
    let total_v: usize = trails
        .iter()
        .filter(|t| t.point_count > 0)
        .map(|t| (t.point_count as usize + 1) * 2)
        .sum();
    let total_i: usize = trails
        .iter()
        .filter(|t| t.point_count > 0)
        .map(|t| t.point_count as usize * 6)
        .sum();
    assert!(total_v >= PARALLEL_TRAIL_MIN_VERTS);

    let color_keys = [
        NativeGradientColorKey {
            color: [1.0, 0.5, 0.25, 1.0],
            time: 0.0,
        },
        NativeGradientColorKey {
            color: [0.25, 0.75, 1.0, 1.0],
            time: 1.0,
        },
    ];
    let alpha_keys = [
        NativeGradientAlphaKey {
            alpha: 1.0,
            time: 0.0,
        },
        NativeGradientAlphaKey {
            alpha: 0.0,
            time: 1.0,
        },
    ];
    let mut cfg = NativeTrailBuildConfig {
        flags: TRAIL_FLAG_MEASURED
            | TRAIL_FLAG_LINEAR
            | TRAIL_FLAG_STREAM_NORMALS
            | TRAIL_FLAG_STREAM_TANGENTS
            | TRAIL_FLAG_STREAM_COLORS
            | TRAIL_FLAG_FAST_DEFAULT_UV,
        uv_channel_count: 1,
        to_world: identity_mat(),
        trail_time: 1.0,
        uniform_scale: 1.0,
        maximum_size: 1.0,
        texture_scale_x: 1.0,
        view: default_view(),
        width_over_trail: NativeCurve {
            scalar: 1.0,
            ..Default::default()
        },
        color_over_trail: NativeGradient {
            mode: GRADIENT_MODE_GRADIENT,
            color_max: [1.0; 4],
            color_min: [1.0; 4],
            max_color_offset: 0,
            max_color_count: 2,
            max_alpha_offset: 0,
            max_alpha_count: 2,
            ..Default::default()
        },
        ..Default::default()
    };
    let streams = [STREAM_UV];
    cfg.stream_count = streams.len() as u8;

    // Parallel run via build_trails_impl.
    let mut par_pos = vec![[0.0_f32; 3]; total_v];
    let mut par_nrm = vec![[0.0_f32; 3]; total_v];
    let mut par_tan = vec![[0.0_f32; 4]; total_v];
    let mut par_col = vec![[0u8; 4]; total_v];
    let mut par_uv0 = vec![[0.0_f32; 4]; total_v];
    let mut par_idx = vec![0i32; total_i];
    let par_out = NativeParticleMeshOutputs {
        positions: par_pos.as_mut_ptr(),
        normals: par_nrm.as_mut_ptr(),
        tangents: par_tan.as_mut_ptr(),
        colors: par_col.as_mut_ptr(),
        uvs: [
            par_uv0.as_mut_ptr(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        ],
        indices: par_idx.as_mut_ptr(),
        particle_first: std::ptr::null_mut(),
        particle_first_index: std::ptr::null_mut(),
        particle_centres: std::ptr::null_mut(),
        particle_transforms: std::ptr::null_mut(),
        vertex_capacity: total_v as u32,
        index_capacity: total_i as u32,
        particle_capacity: 0,
        _pad: 0,
    };
    let par_res = build_trails_impl(
        &trails,
        &all_points,
        &all_times,
        &[],
        &[],
        &cfg,
        &[],
        &color_keys,
        &alpha_keys,
        &streams,
        &par_out,
        true,
    )
    .expect("parallel trails build");

    // Sequential reference via direct emit_single_trail over all trails.
    let mut seq_pos = vec![[0.0_f32; 3]; total_v];
    let mut seq_nrm = vec![[0.0_f32; 3]; total_v];
    let mut seq_tan = vec![[0.0_f32; 4]; total_v];
    let mut seq_col = vec![[0u8; 4]; total_v];
    let mut seq_uv0 = vec![[0.0_f32; 4]; total_v];
    let mut seq_idx = vec![0i32; total_i];
    let seq_out = NativeParticleMeshOutputs {
        positions: seq_pos.as_mut_ptr(),
        normals: seq_nrm.as_mut_ptr(),
        tangents: seq_tan.as_mut_ptr(),
        colors: seq_col.as_mut_ptr(),
        uvs: [
            seq_uv0.as_mut_ptr(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        ],
        indices: seq_idx.as_mut_ptr(),
        particle_first: std::ptr::null_mut(),
        particle_first_index: std::ptr::null_mut(),
        particle_centres: std::ptr::null_mut(),
        particle_transforms: std::ptr::null_mut(),
        vertex_capacity: total_v as u32,
        index_capacity: total_i as u32,
        particle_capacity: 0,
        _pad: 0,
    };
    let mut s = MeshScratch::new();
    let mut vc = 0usize;
    let mut ic = 0usize;
    let mut cmin = [f32::MAX; 3];
    let mut cmax = [-f32::MAX; 3];
    for trail in &trails {
        assert!(emit_single_trail(
            trail,
            &all_points,
            &all_times,
            &[],
            &[],
            &cfg,
            &[],
            &color_keys,
            &alpha_keys,
            &streams,
            &seq_out,
            &mut s,
            &mut vc,
            &mut ic,
            &mut cmin,
            &mut cmax,
        ));
    }
    assert_eq!(par_res.vertex_count as usize, vc);
    assert_eq!(par_res.index_count as usize, ic);
    assert_eq!(par_pos, seq_pos);
    assert_eq!(par_nrm, seq_nrm);
    assert_eq!(par_tan, seq_tan);
    assert_eq!(par_col, seq_col);
    assert_eq!(par_uv0, seq_uv0);
    assert_eq!(par_idx, seq_idx);
    assert_eq!(par_res.center, vec3_scale_scalar(vec3_add(cmin, cmax), 0.5));
}

#[test]
fn write_particle_streams_fast_paths_match_expected_layout() {
    let cfg = NativeParticleBuildConfig {
        flags: BUILD_FLAG_MEASURED,
        uv_channel_count: 1,
        ..Default::default()
    };
    let mut p = sample_particle(0);
    p.position = [1.0, 2.0, 3.0];
    p.start_lifetime = 2.0;
    p.lifetime = 1.5;
    p.start_size = [2.0, 3.0, 4.0];
    p.rotation = [0.1, 0.2, 0.3];
    p.random_seed = 42;
    p.start_color = [255, 128, 64, 255];
    let corner_uvs = [
        [0.0, 1.0, 0.0, 0.0],
        [1.0, 1.0, 0.0, 0.0],
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 0.0, 0.0, 0.0],
    ];
    let corner_colors = [[255u8, 128, 64, 255]; 4];

    // Fast Path 1: n_varying == 0 (all invariant streams: Center + AgePercent -> packed into UV0).
    let streams_inv = [STREAM_CENTER, STREAM_AGE_PERCENT];
    let ctx_inv = BuildContext {
        cfg: &cfg,
        curves: &[],
        keys: &[],
        gradients: &[],
        color_keys: &[],
        alpha_keys: &[],
        sprite_rects: &[],
        streams: &streams_inv,
        custom1: &[],
        custom2: &[],
    };
    let mut uv0_inv = [[0.0_f32; 4]; 4];
    let ptrs_inv = [
        uv0_inv.as_mut_ptr(),
        std::ptr::null_mut(),
        std::ptr::null_mut(),
        std::ptr::null_mut(),
        std::ptr::null_mut(),
        std::ptr::null_mut(),
        std::ptr::null_mut(),
        std::ptr::null_mut(),
    ];
    unsafe {
        write_particle_streams(
            &ctx_inv,
            &p,
            0,
            0,
            4,
            [1.0, 2.0, 3.0],
            [2.0, 3.0, 4.0],
            [0.5, 0.0, 0.0],
            0.25,
            0.0,
            [0.0, 0.0, 1.0, 1.0],
            [0.0, 0.0, 1.0, 1.0],
            corner_uvs.as_ptr(),
            corner_colors.as_ptr(),
            [255, 128, 64, 255],
            None,
            &ptrs_inv,
        );
    }
    for v in 0..4 {
        assert_eq!(uv0_inv[v], [1.0, 2.0, 3.0, 0.25]);
    }

    // Fast Path 2: single STREAM_UV at slot 0 + invariant AgePercent + InvStartLifetime -> UV0.xy + zw.
    let streams_uv_inv = [STREAM_UV, STREAM_AGE_PERCENT, STREAM_INV_START_LIFETIME];
    let ctx_uv_inv = BuildContext {
        streams: &streams_uv_inv,
        ..ctx_inv
    };
    let mut uv0_fast2 = [[0.0_f32; 4]; 4];
    let ptrs_fast2 = [
        uv0_fast2.as_mut_ptr(),
        std::ptr::null_mut(),
        std::ptr::null_mut(),
        std::ptr::null_mut(),
        std::ptr::null_mut(),
        std::ptr::null_mut(),
        std::ptr::null_mut(),
        std::ptr::null_mut(),
    ];
    unsafe {
        write_particle_streams(
            &ctx_uv_inv,
            &p,
            0,
            0,
            4,
            [1.0, 2.0, 3.0],
            [2.0, 3.0, 4.0],
            [0.5, 0.0, 0.0],
            0.25,
            0.0,
            [0.0, 0.0, 1.0, 1.0],
            [0.0, 0.0, 1.0, 1.0],
            corner_uvs.as_ptr(),
            corner_colors.as_ptr(),
            [255, 128, 64, 255],
            None,
            &ptrs_fast2,
        );
    }
    for v in 0..4 {
        assert_eq!(
            uv0_fast2[v],
            [corner_uvs[v][0], corner_uvs[v][1], 0.25, 0.5]
        );
    }
}

#[test]
fn native_staging_monotonic_index_cache_and_mesh_precomputed_parity() {
    let _guard = crate::particle_mesh::staging::test_global_lock();
    // 1. Native staging buffer preserves quad index prefix across steady/shrink/grow and resets on mode change.
    let buf_id = ffi_buffer_create();
    assert_ne!(buf_id, 0);
    let particles: Vec<NativeParticle> = (0..16).map(sample_particle).collect();
    let curves = [NativeCurve::default(); MESH_CURVE_SLOTS];
    let gradients = [NativeGradient::default(); MESH_GRADIENT_SLOTS];
    let quad_cfg = NativeParticleBuildConfig {
        flags: BUILD_FLAG_MEASURED
            | BUILD_FLAG_STREAM_NORMALS
            | BUILD_FLAG_STREAM_COLORS
            | BUILD_FLAG_FAST_DEFAULT_UV,
        render_mode: RENDER_MODE_BILLBOARD,
        alignment: ALIGN_VIEW,
        normal_direction: 1.0,
        to_world: identity_mat(),
        local_frame: identity_mat(),
        emitter_scale: [1.0; 3],
        system_rotation: [0.0, 0.0, 0.0, 1.0],
        output_rotation: [0.0, 0.0, 0.0, 1.0],
        view: default_view(),
        ..Default::default()
    };
    let mut res = NativeParticleMeshResult::default();
    // Build 8 quads -> 48 indices.
    assert_eq!(
        ffi_build_quads_native(
            buf_id,
            32,
            48,
            1,
            particles.as_ptr(),
            8,
            &quad_cfg,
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
            std::ptr::null(),
            std::ptr::null(),
            0,
            std::ptr::null(),
            0,
            &mut res,
        ),
        1
    );
    assert_eq!(res.vertex_count, 32);
    assert_eq!(res.index_count, 48);

    // Shrink to 4 quads -> reuses prefix cleanly; grow to 16 quads -> extends 48..96 cleanly.
    assert_eq!(
        ffi_build_quads_native(
            buf_id,
            16,
            24,
            1,
            particles.as_ptr(),
            4,
            &quad_cfg,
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
            std::ptr::null(),
            std::ptr::null(),
            0,
            std::ptr::null(),
            0,
            &mut res,
        ),
        1
    );
    assert_eq!(res.index_count, 24);
    assert_eq!(
        ffi_build_quads_native(
            buf_id,
            64,
            96,
            1,
            particles.as_ptr(),
            16,
            &quad_cfg,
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
            std::ptr::null(),
            std::ptr::null(),
            0,
            std::ptr::null(),
            0,
            &mut res,
        ),
        1
    );
    assert_eq!(res.index_count, 96);
    with_native_mesh(buf_id, |snap| {
        assert_eq!(snap.indices.len(), 96);
        for q in 0..16usize {
            let v0 = (q * 4) as i32;
            let i0 = q * 6;
            assert_eq!(
                &snap.indices[i0..i0 + 6],
                &[v0, v0 + 1, v0 + 2, v0, v0 + 2, v0 + 3]
            );
        }
    })
    .unwrap();

    // 2. Switch same buffer to Mesh mode (single source mesh) with an oblique normal so
    //    non-uniform scaling actually rotates the normal, verifying uniform-scale fast path,
    //    negative uniform scale, and non-uniform cofactor fallback.
    let src_verts = [
        [-0.5_f32, -0.5, 0.0],
        [0.5, -0.5, 0.0],
        [0.5, 0.5, 0.0],
        [-0.5, 0.5, 0.0],
    ];
    let oblique = [0.3_f32, 0.6_f32, -(1.0_f32 - 0.09 - 0.36).sqrt()];
    let src_norms = [oblique; 4];
    let src_indices = [0i32, 1, 2, 0, 2, 3];
    let src_mesh = NativeSourceMesh {
        vertices: src_verts.as_ptr(),
        normals: src_norms.as_ptr(),
        tangents: std::ptr::null(),
        colors: std::ptr::null(),
        uvs: [std::ptr::null(); 4],
        uv_lens: [0; 4],
        indices: src_indices.as_ptr(),
        vertex_count: 4,
        normal_count: 4,
        tangent_count: 0,
        color_count: 0,
        index_count: 6,
        bounds_size: [1.0, 1.0, 0.0],
    };
    let mut uniform_particles = particles.clone();
    for p in &mut uniform_particles {
        p.start_size = [0.75, 0.75, 0.75];
    }

    for &emitter_scale in &[[2.0_f32, 2.0, 2.0], [-2.0, -2.0, -2.0]] {
        let mesh_cfg_uniform = NativeParticleBuildConfig {
            flags: BUILD_FLAG_MEASURED
                | BUILD_FLAG_STREAM_NORMALS
                | BUILD_FLAG_STREAM_COLORS
                | BUILD_FLAG_FAST_DEFAULT_UV,
            render_mode: RENDER_MODE_MESH,
            alignment: ALIGN_VIEW,
            to_world: identity_mat(),
            local_frame: identity_mat(),
            emitter_scale,
            system_rotation: [0.0, 0.0, 0.0, 1.0],
            output_rotation: [0.0, 0.0, 0.0, 1.0],
            view: default_view(),
            ..Default::default()
        };
        assert_eq!(
            ffi_build_meshes_native(
                buf_id,
                32,
                48,
                1,
                uniform_particles.as_ptr(),
                8,
                &mesh_cfg_uniform,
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
                std::ptr::null(),
                std::ptr::null(),
                0,
                std::ptr::null(),
                0,
                &src_mesh,
                1,
                &mut res,
            ),
            1
        );
        assert_eq!(res.vertex_count, 32);
        assert_eq!(res.index_count, 48);
        let mut uniform_normals = Vec::new();
        with_native_mesh(buf_id, |snap| {
            uniform_normals.extend_from_slice(snap.normals);
        })
        .unwrap();

        // Control: force cofactor path via BUILD_FLAG_STORAGE_3D_SIZE (with same uniform start_size) -> identical normals!
        let mut mesh_cfg_cofactor = mesh_cfg_uniform;
        mesh_cfg_cofactor.flags |= BUILD_FLAG_STORAGE_3D_SIZE;
        assert_eq!(
            ffi_build_meshes_native(
                buf_id,
                32,
                48,
                1,
                uniform_particles.as_ptr(),
                8,
                &mesh_cfg_cofactor,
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
                std::ptr::null(),
                std::ptr::null(),
                0,
                std::ptr::null(),
                0,
                &src_mesh,
                1,
                &mut res,
            ),
            1
        );
        with_native_mesh(buf_id, |snap| {
            let cofactor_normals = snap.normals;
            assert_eq!(uniform_normals.len(), cofactor_normals.len());
            for i in 0..uniform_normals.len() {
                for k in 0..3 {
                    assert!(
                        (uniform_normals[i][k] - cofactor_normals[i][k]).abs() < 1e-5,
                        "uniform fast normal differed from cofactor (scale={emitter_scale:?}) at v={i} k={k}: {} vs {}",
                        uniform_normals[i][k],
                        cofactor_normals[i][k]
                    );
                }
            }
        })
        .unwrap();

        // Non-uniform control: ensure oblique normal ACTUALLY changes under non-uniform scale
        // (proving the oblique normal test has discriminating power).
        if emitter_scale[0] > 0.0 {
            let mut mesh_cfg_nonuniform = mesh_cfg_uniform;
            mesh_cfg_nonuniform.emitter_scale = [1.0, 4.0, 0.5];
            assert_eq!(
                ffi_build_meshes_native(
                    buf_id,
                    32,
                    48,
                    1,
                    uniform_particles.as_ptr(),
                    8,
                    &mesh_cfg_nonuniform,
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
                    std::ptr::null(),
                    std::ptr::null(),
                    0,
                    std::ptr::null(),
                    0,
                    &src_mesh,
                    1,
                    &mut res,
                ),
                1
            );
            with_native_mesh(buf_id, |snap| {
                let diff: f32 = (0..3)
                    .map(|k| (snap.normals[0][k] - uniform_normals[0][k]).abs())
                    .sum();
                assert!(
                    diff > 0.05,
                    "oblique normal must tilt under non-uniform scale, diff={diff}"
                );
            })
            .unwrap();
        }
    }

    ffi_buffer_destroy(buf_id);
}

#[test]
fn stretched_billboard_pivot_moves_along_velocity_by_2_pivot_y_and_across_by_pivot_x() {
    // Verified against Unity 6000.0.71f1 BakeMesh: for plain StretchedBillboard quads,
    // pivot.y translates by +2 * pivot.y * size.y * scale.y along +velocity (even when
    // lengthScale < 0), while pivot.x translates by +pivot.x * width * scale along screen_side.
    fn bake_single(
        flags: u32,
        pos: [f32; 3],
        vel: [f32; 3],
        size: [f32; 3],
        length_scale: f32,
        pivot: [f32; 3],
        emitter_scale: [f32; 3],
    ) -> [[f32; 3]; 4] {
        let mut p = sample_particle(0);
        p.position = pos;
        p.velocity = vel;
        p.animated_velocity = [0.0; 3];
        p.inherited_velocity = [0.0; 3];
        p.noise_impulse = [0.0; 3];
        p.noise_sum = [0.0; 3];
        p.start_size = size;
        p.rotation = [0.0; 3];
        p.axis_of_rotation = [0.0, 0.0, 1.0];
        p.start_color = [255, 255, 255, 255];
        p.lifetime = 1.5;
        p.start_lifetime = 2.0;
        p.age_percent = 0.25;
        p.inv_start_lifetime = 0.5;
        p.random_seed = 1;
        let curves = [NativeCurve::default(); MESH_CURVE_SLOTS];
        let gradients = [NativeGradient::default(); MESH_GRADIENT_SLOTS];
        let cfg = NativeParticleBuildConfig {
            flags,
            render_mode: RENDER_MODE_STRETCH,
            length_scale,
            velocity_scale: 0.0,
            min_particle_size: 0.0,
            max_particle_size: 2.0,
            pivot,
            to_world: identity_mat(),
            local_frame: identity_mat(),
            emitter_scale,
            system_rotation: [0.0, 0.0, 0.0, 1.0],
            output_rotation: [0.0, 0.0, 0.0, 1.0],
            view: default_view(),
            ..Default::default()
        };
        let mut out_pos = [[0.0_f32; 3]; 4];
        let mut out_idx = [0i32; 6];
        let out = NativeParticleMeshOutputs {
            positions: out_pos.as_mut_ptr(),
            normals: std::ptr::null_mut(),
            tangents: std::ptr::null_mut(),
            colors: std::ptr::null_mut(),
            uvs: [std::ptr::null_mut(); 8],
            indices: out_idx.as_mut_ptr(),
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
        assert_eq!(
            ffi_build_quads(
                &p,
                1,
                &cfg,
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
                std::ptr::null(),
                std::ptr::null(),
                0,
                std::ptr::null(),
                0,
                &out,
                &mut res,
            ),
            1
        );
        assert_eq!(res.vertex_count, 4);
        out_pos
    }

    for flags in [BUILD_FLAG_MEASURED, 0] {
        // 1) pivot=(0, 2.8, 0) with upward velocity: moves +2 * 2.8 * 1.2 = +6.72 along +Y, 0 along X.
        let base = bake_single(
            flags,
            [0.0, 3.5, 0.0],
            [0.0, 14.0, 0.0],
            [1.2, 1.2, 1.2],
            10.0,
            [0.0, 0.0, 0.0],
            [1.0, 1.0, 1.0],
        );
        let piv_y = bake_single(
            flags,
            [0.0, 3.5, 0.0],
            [0.0, 14.0, 0.0],
            [1.2, 1.2, 1.2],
            10.0,
            [0.0, 2.8, 0.0],
            [1.0, 1.0, 1.0],
        );
        assert!((piv_y[0][0] - base[0][0]).abs() < 1e-4);
        assert!(((piv_y[0][1] - base[0][1]) - 6.72).abs() < 1e-4);

        // 2) pivot=(2.8, 0, 0) with upward velocity: moves +2.8 * 1.2 = +3.36 along +X, 0 along Y.
        let piv_x = bake_single(
            flags,
            [0.0, 3.5, 0.0],
            [0.0, 14.0, 0.0],
            [1.2, 1.2, 1.2],
            10.0,
            [2.8, 0.0, 0.0],
            [1.0, 1.0, 1.0],
        );
        assert!(((piv_x[0][0] - base[0][0]) - 3.36).abs() < 1e-4);
        assert!((piv_x[0][1] - base[0][1]).abs() < 1e-4);

        // 3) Separate 3D size (1.2, 3.6, 1.2) with pivot=(0, 2.8, 0): uses size.y=3.6 (+20.16 along +Y).
        let sol_base = bake_single(
            flags | BUILD_FLAG_STORAGE_3D_SIZE | BUILD_FLAG_HAS_NON_UNIFORM_SIZES,
            [0.0, 3.5, 0.0],
            [0.0, 14.0, 0.0],
            [1.2, 3.6, 1.2],
            10.0,
            [0.0, 0.0, 0.0],
            [1.0, 1.0, 1.0],
        );
        let sol_piv = bake_single(
            flags | BUILD_FLAG_STORAGE_3D_SIZE | BUILD_FLAG_HAS_NON_UNIFORM_SIZES,
            [0.0, 3.5, 0.0],
            [0.0, 14.0, 0.0],
            [1.2, 3.6, 1.2],
            10.0,
            [0.0, 2.8, 0.0],
            [1.0, 1.0, 1.0],
        );
        assert!((sol_piv[0][0] - sol_base[0][0]).abs() < 1e-4);
        assert!(((sol_piv[0][1] - sol_base[0][1]) - 20.16).abs() < 1e-4);

        // 4) Non-uniform emitter scale (2, 3, 4): pivot.y scales by scale.y=3 (+20.16), pivot.x by scale.x=2 (+6.72).
        let sc_base = bake_single(
            flags,
            [0.0, 3.5, 0.0],
            [0.0, 14.0, 0.0],
            [1.2, 1.2, 1.2],
            10.0,
            [0.0, 0.0, 0.0],
            [2.0, 3.0, 4.0],
        );
        let sc_piv_y = bake_single(
            flags,
            [0.0, 3.5, 0.0],
            [0.0, 14.0, 0.0],
            [1.2, 1.2, 1.2],
            10.0,
            [0.0, 2.8, 0.0],
            [2.0, 3.0, 4.0],
        );
        let sc_piv_x = bake_single(
            flags,
            [0.0, 3.5, 0.0],
            [0.0, 14.0, 0.0],
            [1.2, 1.2, 1.2],
            10.0,
            [2.8, 0.0, 0.0],
            [2.0, 3.0, 4.0],
        );
        assert!((sc_piv_y[0][0] - sc_base[0][0]).abs() < 1e-4);
        assert!(((sc_piv_y[0][1] - sc_base[0][1]) - 20.16).abs() < 1e-4);
        assert!(((sc_piv_x[0][0] - sc_base[0][0]) - 6.72).abs() < 1e-4);
        assert!((sc_piv_x[0][1] - sc_base[0][1]).abs() < 1e-4);

        // 5) Negative lengthScale (-2.0): pivot.y stays along +velocity (+6.72), pivot.x flips with axis (-3.36).
        let neg_base = bake_single(
            flags,
            [0.0, 3.5, 0.0],
            [0.0, 14.0, 0.0],
            [1.2, 1.2, 1.2],
            -2.0,
            [0.0, 0.0, 0.0],
            [1.0, 1.0, 1.0],
        );
        let neg_piv_y = bake_single(
            flags,
            [0.0, 3.5, 0.0],
            [0.0, 14.0, 0.0],
            [1.2, 1.2, 1.2],
            -2.0,
            [0.0, 2.8, 0.0],
            [1.0, 1.0, 1.0],
        );
        let neg_piv_x = bake_single(
            flags,
            [0.0, 3.5, 0.0],
            [0.0, 14.0, 0.0],
            [1.2, 1.2, 1.2],
            -2.0,
            [2.8, 0.0, 0.0],
            [1.0, 1.0, 1.0],
        );
        assert!((neg_piv_y[0][0] - neg_base[0][0]).abs() < 1e-4);
        assert!(((neg_piv_y[0][1] - neg_base[0][1]) - 6.72).abs() < 1e-4);
        assert!(((neg_piv_x[0][0] - neg_base[0][0]) - (-3.36)).abs() < 1e-4);
        assert!((neg_piv_x[0][1] - neg_base[0][1]).abs() < 1e-4);

        // 6) Forward-stretching negative lengthScale (-1.2) with small +Z velocity stretches +3.6 ahead.
        let fwd = bake_single(
            flags,
            [0.0, 0.0, 0.005],
            [0.0, 0.0, 0.01],
            [3.0, 3.0, 3.0],
            -1.2,
            [0.0, 0.0, 0.0],
            [1.0, 1.0, 1.0],
        );
        assert!((fwd[0][2] - 0.005).abs() < 1e-4);
        assert!((fwd[1][2] - 3.605).abs() < 1e-4);
    }
}
