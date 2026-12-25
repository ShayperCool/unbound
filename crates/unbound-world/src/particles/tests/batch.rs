use std::mem::size_of;

use super::super::ffi::{ffi_compute_particle_bounds_batch, ffi_step_particles_batch};
use super::super::*;

#[test]
fn step_particles_batch_parallel_matches_single_system_and_save_pre_step() {
    assert_eq!(size_of::<NativeParticleStepBatchJob>(), 56);
    assert_eq!(size_of::<NativeWorldCollisionStep>(), 32);

    let sys_count = 6usize;
    let per_sys = 64usize;
    let mut cfgs = Vec::with_capacity(sys_count);
    let mut all_curves = vec![NativeCurve::default(); sys_count * CURVE_SLOTS_PER_SYSTEM];
    let mut seq_particles = Vec::with_capacity(sys_count);
    let mut batch_particles = Vec::with_capacity(sys_count);
    let mut seq_marks = Vec::with_capacity(sys_count);
    let mut batch_marks = Vec::with_capacity(sys_count);
    let mut seq_pts = Vec::with_capacity(sys_count);
    let mut batch_pts = Vec::with_capacity(sys_count);
    let mut seq_ages = Vec::with_capacity(sys_count);
    let mut batch_ages = Vec::with_capacity(sys_count);
    let mut seq_frngs = Vec::with_capacity(sys_count);
    let mut batch_frngs = Vec::with_capacity(sys_count);

    for s in 0..sys_count {
        let base = s * CURVE_SLOTS_PER_SYSTEM;
        all_curves[base + CURVE_GRAVITY].scalar = 1.0;
        all_curves[base + CURVE_FORCE_X].mode = CURVE_MODE_TWO_CONSTANTS;
        all_curves[base + CURVE_FORCE_X].min_scalar = -1.0;
        all_curves[base + CURVE_FORCE_X].scalar = 2.5;
        all_curves[base + CURVE_NOISE_STRENGTH_X].scalar = 1.5;
        all_curves[base + CURVE_NOISE_POS_AMOUNT].scalar = 1.0;
        all_curves[base + CURVE_ROT_Z].scalar = 0.7;

        let save_pre = s % 2 == 0;
        let ring_pause = s == 2;
        let mut flags = CFG_HAS_GRAVITY
            | CFG_FORCE_ENABLED
            | CFG_FORCE_RANDOMIZED
            | CFG_FORCE_RANDOM_MODE
            | CFG_NOISE_ENABLED
            | CFG_ROTATION_ENABLED
            | CFG_DEATH_SUBS;
        if save_pre {
            flags |= CFG_SAVE_PRE_STEP;
        }
        cfgs.push(NativeStepConfig {
            flags,
            dt: 0.02,
            nt: 0.25,
            max_particles: per_sys as i32,
            curve_base: base as u32,
            sim_space: SIM_SPACE_WORLD,
            force_space: SIM_SPACE_WORLD,
            velocity_space: SIM_SPACE_WORLD,
            ring_mode: if ring_pause {
                RING_PAUSE_UNTIL_REPLACED
            } else {
                RING_DISABLED
            },
            gravity: [0.0, -9.81, 0.0],
            world_to_sim: [0.0, 0.0, 0.0, 1.0],
            emitter_rotation: [0.0, 0.0, 0.0, 1.0],
            limit_to_module: [0.0, 0.0, 0.0, 1.0],
            limit_from_module: [0.0, 0.0, 0.0, 1.0],
            noise_frequency: 0.8,
            noise_quality: NOISE_QUALITY_HIGH,
            noise_octave_count: 2,
            noise_octave_scale: 2.0,
            noise_octave_multiplier: 0.5,
            ..Default::default()
        });

        let mut ps = Vec::with_capacity(per_sys);
        for i in 0..per_sys {
            let mut p = NativeParticle::default();
            p.position = [(i as f32) * 0.2, (s as f32) * 0.5, -(i as f32) * 0.1];
            p.velocity = [0.4, 0.2, -0.3];
            p.start_lifetime = 1.0;
            p.lifetime = if i % 16 == 0 { 0.005 } else { 0.75 };
            p.age_percent = (1.0 - p.lifetime / p.start_lifetime) * 100.0;
            p.inv_start_lifetime = 1.0;
            p.flags = FLAG_AGE_INITIALIZED;
            if i == 3 {
                p.flags |= FLAG_ORPHAN_TRAIL;
            }
            p.random_seed = (s as u32 + 1)
                .wrapping_mul(2654435761)
                .wrapping_add(i as u32);
            ps.push(p);
        }
        seq_particles.push(ps.clone());
        batch_particles.push(ps);
        seq_marks.push(vec![0u8; per_sys]);
        batch_marks.push(vec![0u8; per_sys]);
        seq_pts.push(vec![[0.0_f32; 3]; per_sys]);
        batch_pts.push(vec![[0.0_f32; 3]; per_sys]);
        seq_ages.push(vec![0.0_f32; per_sys]);
        batch_ages.push(vec![0.0_f32; per_sys]);
        let rng = [
            UnityRng::from_seed(10 + s as u32),
            UnityRng::from_seed(20 + s as u32),
            UnityRng::from_seed(30 + s as u32),
            UnityRng::from_seed(40 + s as u32),
        ];
        seq_frngs.push(rng);
        batch_frngs.push(rng);
    }

    let mut seq_results = vec![0u32; sys_count];
    for s in 0..sys_count {
        let ages_opt = if (cfgs[s].flags & CFG_SAVE_PRE_STEP) != 0 {
            Some(seq_ages[s].as_mut_slice())
        } else {
            None
        };
        seq_results[s] = step_particles_slice(
            &mut seq_particles[s],
            &cfgs[s],
            &all_curves,
            &[],
            Some(&mut seq_frngs[s]),
            &mut seq_marks[s],
            Some(&mut seq_pts[s]),
            ages_opt,
            None,
            false,
        );
    }

    let mut jobs = Vec::with_capacity(sys_count);
    for s in 0..sys_count {
        let save_pre = (cfgs[s].flags & CFG_SAVE_PRE_STEP) != 0;
        jobs.push(NativeParticleStepBatchJob {
            particles: batch_particles[s].as_mut_ptr(),
            marks: batch_marks[s].as_mut_ptr(),
            slot_points: batch_pts[s].as_mut_ptr(),
            force_random: batch_frngs[s].as_mut_ptr(),
            pre_step_ages: if save_pre {
                batch_ages[s].as_mut_ptr()
            } else {
                std::ptr::null_mut()
            },
            world_collide_out: std::ptr::null_mut(),
            count: per_sys as u32,
            cfg_index: s as u32,
        });
    }
    let mut batch_results = vec![0u32; sys_count];
    let req = NativeParticleStepBatchRequest {
        struct_size: size_of::<NativeParticleStepBatchRequest>() as u32,
        job_size: size_of::<NativeParticleStepBatchJob>() as u32,
        jobs: jobs.as_ptr(),
        job_count: jobs.len() as u32,
        cfg_count: cfgs.len() as u32,
        cfgs: cfgs.as_ptr(),
        curves: all_curves.as_ptr(),
        curve_count: all_curves.len() as u32,
        key_count: 0,
        keys: std::ptr::null(),
        out_results: batch_results.as_mut_ptr(),
    };
    assert_eq!(unsafe { step_particles_batch_parallel(&req) }, 1);
    assert_eq!(seq_results, batch_results);
    for s in 0..sys_count {
        assert_eq!(seq_frngs[s], batch_frngs[s]);
        assert_eq!(seq_marks[s], batch_marks[s]);
        assert_eq!(seq_ages[s], batch_ages[s]);
        for i in 0..per_sys {
            assert_eq!(seq_pts[s][i], batch_pts[s][i]);
            assert_eq!(seq_particles[s][i].position, batch_particles[s][i].position);
            assert_eq!(seq_particles[s][i].velocity, batch_particles[s][i].velocity);
            assert_eq!(seq_particles[s][i].rotation, batch_particles[s][i].rotation);
            assert_eq!(
                seq_particles[s][i].age_percent.to_bits(),
                batch_particles[s][i].age_percent.to_bits()
            );
        }
    }
    // System 2 used RING_PAUSE_UNTIL_REPLACED + CFG_SAVE_PRE_STEP: paused particle at i=0 gets SLOT_MARK_SKIP_BIRTH.
    assert_eq!(batch_marks[2][0], SLOT_MARK_SKIP_BIRTH);

    // Out-of-range or overflowing curve_base must be rejected cleanly without panicking.
    let mut bad_cfgs = cfgs.clone();
    bad_cfgs[0].curve_base = all_curves.len() as u32;
    let bad_req = NativeParticleStepBatchRequest {
        cfgs: bad_cfgs.as_ptr(),
        ..req
    };
    assert_eq!(ffi_step_particles_batch(&bad_req), 0);

    bad_cfgs[0].curve_base = u32::MAX;
    let overflow_req = NativeParticleStepBatchRequest {
        cfgs: bad_cfgs.as_ptr(),
        ..req
    };
    assert_eq!(ffi_step_particles_batch(&overflow_req), 0);
    assert_eq!(batch_marks[2][1], 0);
    assert!((batch_ages[2][1] - 0.25).abs() < 1e-6);

    // Bad ABI struct_size returns 0 cleanly.
    let mut bad_req = req;
    bad_req.struct_size = 0;
    assert_eq!(unsafe { step_particles_batch_parallel(&bad_req) }, 0);
}

#[test]
fn compute_particle_bounds_batch_parallel_handles_curves_trails_and_abi_guards() {
    let mut p0 = NativeParticle::default();
    p0.position = [1.0, 2.0, 3.0];
    p0.start_size = [2.0, 2.0, 2.0];
    p0.start_lifetime = 2.0;
    p0.lifetime = 1.0;
    p0.age_percent = 50.0;
    p0.velocity = [0.0, 4.0, 0.0];

    // Trail carrier must contribute to WorldBounds but be skipped by CullingBounds.
    let mut p1 = NativeParticle::default();
    p1.position = [100.0, 0.0, 0.0];
    p1.start_size = [1.0, 1.0, 1.0];
    p1.flags = FLAG_ORPHAN_TRAIL;

    let particles_a = [p0, p1];
    let mut curves = vec![NativeCurve::default(); BOUNDS_CURVE_SLOTS_PER_JOB];
    // Size-over-lifetime constant multiplier = 2.5 -> effective size for p0 = 2.0 * 2.5 = 5.0.
    curves[BOUNDS_CURVE_SIZE_X] = NativeCurve {
        mode: CURVE_MODE_CONSTANT,
        scalar: 2.5,
        ..Default::default()
    };

    let identity = [
        1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
    ];
    // Translated local-space matrix (+10, 0, 0).
    let mut translated = identity;
    translated[12] = 10.0;

    let jobs = [
        NativeParticleBoundsJob {
            particles: particles_a.as_ptr(),
            count: 2,
            flags: BOUNDS_FLAG_WORLD_SPACE | BOUNDS_FLAG_SIZE_ENABLED | BOUNDS_FLAG_COMPUTE_CULLING,
            curve_base: 0,
            _pad0: 0,
            to_world: identity,
            linear_scale: [0.0; 3],
            reach: 1.0,
            emitter: [0.0; 3],
            speed_reach: 0.5,
            size_by_speed_range: [0.0, 1.0],
            max_scale: 1.0,
            half_max_scale: 0.5,
        },
        NativeParticleBoundsJob {
            particles: particles_a.as_ptr(),
            count: 1,
            flags: BOUNDS_FLAG_COMPUTE_CULLING,
            curve_base: 0,
            _pad0: 0,
            to_world: translated,
            linear_scale: [0.0; 3],
            reach: 0.5,
            emitter: [10.0, 0.0, 0.0],
            speed_reach: 0.0,
            size_by_speed_range: [0.0, 1.0],
            max_scale: 2.0,
            half_max_scale: 1.0,
        },
    ];
    let mut results = [NativeParticleBoundsResult::default(); 2];
    let req = NativeParticleBoundsBatchRequest {
        struct_size: size_of::<NativeParticleBoundsBatchRequest>() as u32,
        job_size: size_of::<NativeParticleBoundsJob>() as u32,
        jobs: jobs.as_ptr(),
        job_count: jobs.len() as u32,
        curve_count: curves.len() as u32,
        curves: curves.as_ptr(),
        keys: std::ptr::null(),
        key_count: 0,
        _pad0: 0,
        out_results: results.as_mut_ptr(),
    };
    assert_eq!(ffi_compute_particle_bounds_batch(&req), 1);

    // Job 0 culling bounds exclude p1 (trail carrier): centered on p0 (1,2,3) with r = 5.0*1.0 + 0.5*4.0 = 7.0 -> size 14.0.
    assert_eq!(results[0].has_cull, 1);
    assert_eq!(results[0].has_world, 1);
    assert!((results[0].cull_center[0] - 1.0).abs() < 1e-5);
    assert!((results[0].cull_size[0] - 14.0).abs() < 1e-5);
    // Job 0 world bounds include p1 at x=100 (r=0.5*2.5=1.25 -> max x = 101.25; p0 min x = 1 - 2.5 = -1.5).
    assert!((results[0].world_center[0] - 49.875).abs() < 1e-4);
    assert!((results[0].world_size[0] - 102.75).abs() < 1e-4);

    // Job 1 translated local space (+10): p0 at (11,2,3), constant start_size=2, reach=0.5, max_scale=2 -> r=2 -> size=4.
    assert!((results[1].cull_center[0] - 11.0).abs() < 1e-5);
    assert!((results[1].cull_size[0] - 4.0).abs() < 1e-5);
    assert!((results[1].world_center[0] - 11.0).abs() < 1e-5);
    assert!((results[1].world_size[0] - 4.0).abs() < 1e-5);

    // Control: out-of-range curve_base and bad struct_size are rejected cleanly.
    let mut bad_jobs = jobs;
    bad_jobs[0].curve_base = u32::MAX;
    let bad_curve_req = NativeParticleBoundsBatchRequest {
        jobs: bad_jobs.as_ptr(),
        ..req
    };
    assert_eq!(ffi_compute_particle_bounds_batch(&bad_curve_req), 0);

    let mut bad_abi = req;
    bad_abi.struct_size = 0;
    assert_eq!(ffi_compute_particle_bounds_batch(&bad_abi), 0);
}

#[test]
fn plane_collision_bounce_dampen_kill_parallel_and_sub_emitters() {
    let mut p0 = NativeParticle::default();
    // Hits y=0 plane from y=0.6 falling at (2, -10, 0) with radius 0.5 (start_size=1, scale=1).
    p0.position = [0.0, 0.6, 0.0];
    p0.velocity = [2.0, -10.0, 0.0];
    p0.start_size = [1.0, 1.0, 1.0];
    p0.start_lifetime = 2.0;
    p0.lifetime = 2.0;

    let mut p1 = p0;
    // Moving parallel to y=0 plane: cosine == 0 < PLANE_PARALLEL_COSINE -> must not collide.
    p1.position = [0.0, 0.2, 0.0];
    p1.velocity = [5.0, 0.0, 0.0];

    let mut p2 = p0;
    // Hits y=0 plane slower than min_kill_speed (sqrt(4) = 2) -> bounced then marked FlagKilled & SkipBirth.
    p2.position = [0.0, 0.55, 0.0];
    p2.velocity = [0.0, -1.0, 0.0];

    let mut particles = [p0, p1, p2];
    let mut marks = [0u8; 3];
    let curves = [NativeCurve::default(); CURVE_SLOTS_PER_SYSTEM];
    let mut planes = [[0.0_f32; 4]; MAX_COLLISION_PLANES];
    planes[0] = [0.0, 1.0, 0.0, 0.0]; // y = 0, normal +Y

    let cfg = NativeStepConfig {
        dt: 0.1,
        max_particles: 100,
        collision_plane_count: 1,
        collision_flags: COLLISION_FLAG_SUB_EMITTERS,
        collision_bounce: 0.5,
        collision_dampen: 0.2,
        collision_lifetime_loss: 0.25,
        collision_radius_scale: 1.0,
        collision_min_kill_speed_sq: 4.0,
        collision_max_kill_speed_sq: 10000.0,
        collision_planes: planes,
        ..Default::default()
    };

    let res = step_particles_slice(
        &mut particles,
        &cfg,
        &curves,
        &[],
        None,
        &mut marks,
        None,
        None,
        None,
        false,
    );
    assert_ne!(res & STEP_RESULT_ANY_COLLISION_HIT, 0);
    // p0 bounced: vel = (2, -10, 0) -> reflected (2, 10, 0) -> *0.8 = (1.6, 8.0, 0) -> normal*(1-0.5) => (1.6, 4.0, 0).
    assert!((particles[0].velocity[0] - 1.6).abs() < 1e-4);
    assert!((particles[0].velocity[1] - 4.0).abs() < 1e-4);
    // p0 age: 0.1/2.0 = 5% + 25% lifetime_loss = 30%.
    assert!((particles[0].age_percent - 30.0).abs() < 1e-4);
    assert_eq!(marks[0], SLOT_MARK_COLLISION_HIT);
    assert_eq!(particles[0].flags & FLAG_KILLED, 0);

    // p1 moved parallel -> no hit, no bounce.
    assert!((particles[1].position[0] - 0.5).abs() < 1e-5);
    assert!((particles[1].position[1] - 0.2).abs() < 1e-5);
    assert_eq!(marks[1], 0);

    // p2 speed^2 = 1 < 4 -> killed in step; with collision sub-emitters active, post-loss
    // lifetime stays intact until FinishNativeStep emits and calls EndLifeInStep.
    assert_eq!(particles[2].flags & FLAG_KILLED, 0);
    assert!(particles[2].lifetime > 0.0);
    assert_eq!(
        marks[2],
        SLOT_MARK_COLLISION_HIT | SLOT_MARK_COLLISION_KILLED | SLOT_MARK_SKIP_BIRTH
    );
    assert_eq!(res & STEP_RESULT_ANY_DEAD, 0);

    // Control without collision sub-emitters: native sets FLAG_KILLED and zeroes lifetime directly.
    let mut p2_no_sub = [p2];
    let mut marks_no_sub = [0u8; 1];
    let cfg_no_sub = NativeStepConfig {
        collision_flags: 0,
        ..cfg
    };
    let res_no_sub = step_particles_slice(
        &mut p2_no_sub,
        &cfg_no_sub,
        &curves,
        &[],
        None,
        &mut marks_no_sub,
        None,
        None,
        None,
        false,
    );
    assert_eq!(res_no_sub & STEP_RESULT_ANY_COLLISION_HIT, 0);
    assert_ne!(p2_no_sub[0].flags & FLAG_KILLED, 0);
    assert_eq!(p2_no_sub[0].lifetime, 0.0);
    assert_eq!(marks_no_sub[0], SLOT_MARK_SKIP_BIRTH);
}

#[test]
fn world_collision_out_records_kinematics_and_skips_inactive_slots() {
    let mut curves = vec![NativeCurve::default(); CURVE_SLOTS_PER_SYSTEM];
    curves[CURVE_VEL_SPEED_MOD].scalar = 2.0;
    let mut p_alive = NativeParticle::default();
    p_alive.position = [1.0, 2.0, 3.0];
    p_alive.velocity = [0.5, -1.0, 0.25];
    p_alive.start_size = [0.6, 0.4, 0.2];
    p_alive.start_lifetime = 2.0;
    p_alive.lifetime = 1.5;
    p_alive.age_percent = 25.0;
    p_alive.inv_start_lifetime = 0.5;
    p_alive.flags = FLAG_AGE_INITIALIZED;

    let mut p_dying = p_alive;
    p_dying.lifetime = 0.01;
    p_dying.age_percent = 99.5;

    let mut p_orphan = p_alive;
    p_orphan.flags |= FLAG_ORPHAN_TRAIL;

    let mut particles = [p_alive, p_dying, p_orphan];
    let mut marks = [0u8; 3];
    let mut pts = [[0.0_f32; 3]; 3];
    let mut ages = [0.0_f32; 3];
    let mut wc = [NativeWorldCollisionStep::default(); 3];
    let cfg = NativeStepConfig {
        flags: CFG_VELOCITY_ENABLED
            | CFG_VEL_LIN_VALID
            | CFG_SAVE_PRE_STEP
            | CFG_STORAGE_3D_SIZE
            | CFG_HAS_NON_UNIFORM_SIZES,
        dt: 0.1,
        collision_flags: COLLISION_FLAG_WORLD_OUT,
        world_to_sim: [0.0, 0.0, 0.0, 1.0],
        emitter_rotation: [0.0, 0.0, 0.0, 1.0],
        limit_to_module: [0.0, 0.0, 0.0, 1.0],
        limit_from_module: [0.0, 0.0, 0.0, 1.0],
        ..Default::default()
    };
    let res = step_particles_slice(
        &mut particles,
        &cfg,
        &curves,
        &[],
        None,
        &mut marks,
        Some(&mut pts),
        Some(&mut ages),
        Some(&mut wc),
        false,
    );
    assert_ne!(res & STEP_RESULT_ANY_DEAD, 0);
    assert_ne!(res & STEP_RESULT_ANY_TRAIL_CARRIER, 0);
    assert_eq!(wc[0].active, 1);
    assert!((wc[0].speed_modifier - 2.0).abs() < 1e-5);
    assert!((wc[0].velocity[0] - 1.0).abs() < 1e-5);
    assert!((wc[0].velocity[1] + 2.0).abs() < 1e-5);
    assert!((wc[0].velocity[2] - 0.5).abs() < 1e-5);
    assert!((wc[0].event_size[0] - 0.6).abs() < 1e-5);
    assert!((wc[0].event_size[1] - 0.4).abs() < 1e-5);
    assert!((wc[0].event_size[2] - 0.2).abs() < 1e-5);
    assert_eq!(pts[0], [1.0, 2.0, 3.0]);
    assert!((ages[0] - 0.5).abs() < 1e-5);
    assert_eq!(wc[1].active, 0);
    assert_eq!(marks[1], SLOT_MARK_DEAD);
    assert_eq!(wc[2].active, 0);
}
