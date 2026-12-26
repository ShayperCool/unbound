use std::mem::{offset_of, size_of};

use super::noise::{NOISE_GRAD2, NOISE_GRAD3, noise_hash, noise_z_pair};
use super::sim::initialize_age;
use super::types::{SQRT2_F32_AS_F64, WEIGHTED_IN, WEIGHTED_OUT};
use super::*;

mod batch;

/// Direct reference transcription of `ParticleSystem.Noise.cs::PerlinDerivative` (3-loop form).
fn reference_perlin_derivative(q: [f32; 3], frequency: f32, dimensions: i32) -> [f32; 3] {
    if dimensions == 1 {
        return [perlin_derivative_1d(q[0], frequency), 0.0, 0.0];
    }
    let qs = [q[0] * frequency, q[1] * frequency, q[2] * frequency];
    let mut lattice = [0i32; 3];
    let mut t = [0.0f64; 3];
    let mut fade = [0.0f64; 3];
    let mut derivative = [0.0f64; 3];
    for j in 0..(dimensions as usize) {
        lattice[j] = qs[j].floor() as i32;
        let v = (qs[j] as f64) - (lattice[j] as f64);
        t[j] = v;
        fade[j] = v * v * v * (v * (v * 6.0 - 15.0) + 10.0);
        derivative[j] = 30.0 * v * v * (v * (v - 2.0) + 1.0);
    }
    let mut result = [0.0f64; 3];
    let mut weight = [0.0f64; 3];
    for corner in 0..(1 << dimensions) {
        let mut hash = noise_hash(lattice[0].wrapping_add(corner & 1));
        for j in 1..(dimensions as usize) {
            hash = noise_hash(
                hash.wrapping_add(lattice[j])
                    .wrapping_add((corner >> j) & 1),
            );
        }
        let grad = if dimensions == 2 {
            let g = NOISE_GRAD2[(hash & 7) as usize];
            [g[0], g[1], 0.0]
        } else {
            NOISE_GRAD3[(hash & 15) as usize]
        };
        let mut dot = 0.0f64;
        let mut product = 1.0f64;
        for j in 0..(dimensions as usize) {
            let bit = (corner >> j) & 1;
            dot += grad[j] * (t[j] - (bit as f64));
            weight[j] = if bit != 0 { fade[j] } else { 1.0 - fade[j] };
            product *= weight[j];
        }
        for j in 0..(dimensions as usize) {
            let mut other = 1.0f64;
            for k in 0..(dimensions as usize) {
                if k != j {
                    other *= weight[k];
                }
            }
            let d_sign = if ((corner >> j) & 1) != 0 {
                derivative[j]
            } else {
                -derivative[j]
            };
            result[j] += grad[j] * product + dot * d_sign * other;
        }
    }
    let scale = (frequency as f64)
        * if dimensions == 2 {
            SQRT2_F32_AS_F64
        } else {
            1.0
        };
    [
        (result[0] * scale) as f32,
        (result[1] * scale) as f32,
        (result[2] * scale) as f32,
    ]
}

#[test]
fn native_particle_layout_matches_managed() {
    assert_eq!(size_of::<NativeParticle>(), 176);
    assert_eq!(offset_of!(NativeParticle, position), 0);
    assert_eq!(offset_of!(NativeParticle, velocity), 12);
    assert_eq!(offset_of!(NativeParticle, animated_velocity), 24);
    assert_eq!(offset_of!(NativeParticle, inherited_velocity), 36);
    assert_eq!(offset_of!(NativeParticle, noise_impulse), 48);
    assert_eq!(offset_of!(NativeParticle, noise_sum), 60);
    assert_eq!(offset_of!(NativeParticle, axis_of_rotation), 72);
    assert_eq!(offset_of!(NativeParticle, rotation), 84);
    assert_eq!(offset_of!(NativeParticle, angular_velocity), 96);
    assert_eq!(offset_of!(NativeParticle, start_size), 108);
    assert_eq!(offset_of!(NativeParticle, start_color), 120);
    assert_eq!(offset_of!(NativeParticle, random_seed), 124);
    assert_eq!(offset_of!(NativeParticle, parent_random_seed), 128);
    assert_eq!(offset_of!(NativeParticle, lifetime), 132);
    assert_eq!(offset_of!(NativeParticle, start_lifetime), 136);
    assert_eq!(offset_of!(NativeParticle, age_percent), 140);
    assert_eq!(offset_of!(NativeParticle, inv_start_lifetime), 144);
    assert_eq!(offset_of!(NativeParticle, mesh_index), 148);
    assert_eq!(offset_of!(NativeParticle, emit_accumulator0), 152);
    assert_eq!(offset_of!(NativeParticle, emit_accumulator1), 156);
    assert_eq!(offset_of!(NativeParticle, flags), 160);
    assert_eq!(offset_of!(NativeParticle, trail_id), 164);
    assert_eq!(offset_of!(NativeParticle, custom_run), 168);
    assert_eq!(offset_of!(NativeParticle, custom_age), 172);

    // NativeKeyframe layout
    assert_eq!(size_of::<NativeKeyframe>(), 28);
    assert_eq!(offset_of!(NativeKeyframe, time), 0);
    assert_eq!(offset_of!(NativeKeyframe, value), 4);
    assert_eq!(offset_of!(NativeKeyframe, in_tangent), 8);
    assert_eq!(offset_of!(NativeKeyframe, out_tangent), 12);
    assert_eq!(offset_of!(NativeKeyframe, in_weight), 16);
    assert_eq!(offset_of!(NativeKeyframe, out_weight), 20);
    assert_eq!(offset_of!(NativeKeyframe, weighted_mode), 24);

    // NativeCurve layout
    assert_eq!(size_of::<NativeCurve>(), 32);
    assert_eq!(offset_of!(NativeCurve, scalar), 0);
    assert_eq!(offset_of!(NativeCurve, min_scalar), 4);
    assert_eq!(offset_of!(NativeCurve, max_offset), 8);
    assert_eq!(offset_of!(NativeCurve, max_count), 12);
    assert_eq!(offset_of!(NativeCurve, min_offset), 16);
    assert_eq!(offset_of!(NativeCurve, min_count), 20);
    assert_eq!(offset_of!(NativeCurve, mode), 24);
    assert_eq!(offset_of!(NativeCurve, max_pre_wrap), 25);
    assert_eq!(offset_of!(NativeCurve, max_post_wrap), 26);
    assert_eq!(offset_of!(NativeCurve, min_pre_wrap), 27);
    assert_eq!(offset_of!(NativeCurve, min_post_wrap), 28);

    // NativeStepConfig layout
    assert_eq!(size_of::<NativeStepConfig>(), 348);
    assert_eq!(offset_of!(NativeStepConfig, flags), 0);
    assert_eq!(offset_of!(NativeStepConfig, dt), 4);
    assert_eq!(offset_of!(NativeStepConfig, nt), 8);
    assert_eq!(offset_of!(NativeStepConfig, max_particles), 12);
    assert_eq!(offset_of!(NativeStepConfig, curve_base), 16);
    assert_eq!(offset_of!(NativeStepConfig, sim_space), 20);
    assert_eq!(offset_of!(NativeStepConfig, force_space), 21);
    assert_eq!(offset_of!(NativeStepConfig, velocity_space), 22);
    assert_eq!(offset_of!(NativeStepConfig, ring_mode), 23);
    assert_eq!(offset_of!(NativeStepConfig, ring_loop_start), 24);
    assert_eq!(offset_of!(NativeStepConfig, ring_loop_end), 28);
    assert_eq!(offset_of!(NativeStepConfig, gravity), 32);
    assert_eq!(offset_of!(NativeStepConfig, center), 44);
    assert_eq!(offset_of!(NativeStepConfig, emitter_velocity), 56);
    assert_eq!(offset_of!(NativeStepConfig, world_to_sim), 68);
    assert_eq!(offset_of!(NativeStepConfig, emitter_rotation), 84);
    assert_eq!(offset_of!(NativeStepConfig, limit_to_module), 100);
    assert_eq!(offset_of!(NativeStepConfig, limit_from_module), 116);
    assert_eq!(offset_of!(NativeStepConfig, limit_dampen), 132);
    assert_eq!(offset_of!(NativeStepConfig, noise_offset), 136);
    assert_eq!(offset_of!(NativeStepConfig, noise_scroll), 148);
    assert_eq!(offset_of!(NativeStepConfig, noise_frequency), 152);
    assert_eq!(offset_of!(NativeStepConfig, noise_quality), 156);
    assert_eq!(offset_of!(NativeStepConfig, noise_octave_count), 160);
    assert_eq!(offset_of!(NativeStepConfig, noise_octave_scale), 164);
    assert_eq!(offset_of!(NativeStepConfig, noise_octave_multiplier), 168);
    assert_eq!(offset_of!(NativeStepConfig, size_by_speed_range), 172);
    assert_eq!(offset_of!(NativeStepConfig, rot_by_speed_range), 180);
    assert_eq!(offset_of!(NativeStepConfig, collision_plane_count), 188);
    assert_eq!(offset_of!(NativeStepConfig, collision_flags), 192);
    assert_eq!(offset_of!(NativeStepConfig, collision_bounce), 196);
    assert_eq!(offset_of!(NativeStepConfig, collision_dampen), 200);
    assert_eq!(offset_of!(NativeStepConfig, collision_lifetime_loss), 204);
    assert_eq!(offset_of!(NativeStepConfig, collision_radius_scale), 208);
    assert_eq!(
        offset_of!(NativeStepConfig, collision_min_kill_speed_sq),
        212
    );
    assert_eq!(
        offset_of!(NativeStepConfig, collision_max_kill_speed_sq),
        216
    );
    assert_eq!(offset_of!(NativeStepConfig, collision_planes), 220);
}

#[test]
fn adjacent_noise_gradients_preserve_wrapping_lattice_hashes() {
    for hash in 0..256 {
        for z in [i32::MIN, -257, -1, 0, 1, 255, i32::MAX] {
            let (lo, hi) = noise_z_pair(hash, z);
            let cell = hash.wrapping_add(z);
            assert_eq!(lo, NOISE_GRAD3[(noise_hash(cell) & 15) as usize]);
            assert_eq!(
                hi,
                NOISE_GRAD3[(noise_hash(cell.wrapping_add(1)) & 15) as usize]
            );
        }
    }
}

#[test]
fn unrolled_perlin_derivative_matches_reference_within_1_ulp() {
    let mut rng = UnityRng::from_seed(0x1234_5678);
    let freqs = [0.001_f32, 0.25, 0.5, 1.37, 4.2, 13.7];
    for &freq in &freqs {
        for _ in 0..500 {
            let q = [
                (rng.next_value() - 0.5) * 400.0,
                (rng.next_value() - 0.5) * 400.0,
                (rng.next_value() - 0.5) * 400.0,
            ];
            // 2D parity (exact to <=1 ULP or <1e-12 near zero cancellation)
            let r2 = reference_perlin_derivative(q, freq, 2);
            let (f2x, f2y) = perlin_derivative_2d_xy(q[0], q[1], freq);
            assert!(
                (r2[0].to_bits() as i64 - f2x.to_bits() as i64).abs() <= 1
                    || (r2[0] - f2x).abs() < 1e-12,
                "2D x mismatch at q={q:?} freq={freq}: ref={} fast={f2x}",
                r2[0]
            );
            assert!(
                (r2[1].to_bits() as i64 - f2y.to_bits() as i64).abs() <= 1
                    || (r2[1] - f2y).abs() < 1e-12,
                "2D y mismatch at q={q:?} freq={freq}: ref={} fast={f2y}",
                r2[1]
            );
            // 3D parity
            let r3 = reference_perlin_derivative(q, freq, 3);
            let (f3x, f3y) = perlin_derivative_3d_xy(q[0], q[1], q[2], freq);
            assert!(
                (r3[0].to_bits() as i64 - f3x.to_bits() as i64).abs() <= 1
                    || (r3[0] - f3x).abs() < 1e-12,
                "3D x mismatch at q={q:?} freq={freq}: ref={} fast={f3x}",
                r3[0]
            );
            assert!(
                (r3[1].to_bits() as i64 - f3y.to_bits() as i64).abs() <= 1
                    || (r3[1] - f3y).abs() < 1e-12,
                "3D y mismatch at q={q:?} freq={freq}: ref={} fast={f3y}",
                r3[1]
            );
        }
    }
}

#[test]
fn animation_curve_hermite_bezier_stepped_and_wrap_modes() {
    // Linear 2-key curve: (0, 0) -> (1, 2)
    let linear = [
        NativeKeyframe {
            time: 0.0,
            value: 0.0,
            in_tangent: 0.0,
            out_tangent: 2.0,
            in_weight: 1.0 / 3.0,
            out_weight: 1.0 / 3.0,
            weighted_mode: 0,
        },
        NativeKeyframe {
            time: 1.0,
            value: 2.0,
            in_tangent: 2.0,
            out_tangent: 0.0,
            in_weight: 1.0 / 3.0,
            out_weight: 1.0 / 3.0,
            weighted_mode: 0,
        },
    ];
    assert!(
        (evaluate_animation_curve(&linear, WRAP_CLAMP_FOREVER, WRAP_CLAMP_FOREVER, 0.25) - 0.5)
            .abs()
            < 1e-6
    );
    assert_eq!(
        evaluate_animation_curve(&linear, WRAP_CLAMP_FOREVER, WRAP_CLAMP_FOREVER, -1.0),
        0.0
    );
    assert_eq!(
        evaluate_animation_curve(&linear, WRAP_CLAMP_FOREVER, WRAP_CLAMP_FOREVER, 2.0),
        2.0
    );
    assert!((evaluate_animation_curve(&linear, WRAP_LOOP, WRAP_LOOP, 1.25) - 0.5).abs() < 1e-6);
    assert!(
        (evaluate_animation_curve(&linear, WRAP_PING_PONG, WRAP_PING_PONG, 1.25) - 1.5).abs()
            < 1e-6
    );
    assert!(
        evaluate_animation_curve(&linear, WRAP_CLAMP_FOREVER, WRAP_CLAMP_FOREVER, f32::NAN)
            .is_nan()
    );

    // Stepped curve (+inf holds k0, -inf holds k1)
    let stepped_pos = [
        NativeKeyframe {
            time: 0.0,
            value: 3.0,
            in_tangent: 0.0,
            out_tangent: f32::INFINITY,
            in_weight: 0.0,
            out_weight: 0.0,
            weighted_mode: 0,
        },
        NativeKeyframe {
            time: 1.0,
            value: 7.0,
            in_tangent: 0.0,
            out_tangent: 0.0,
            in_weight: 0.0,
            out_weight: 0.0,
            weighted_mode: 0,
        },
    ];
    assert_eq!(
        evaluate_animation_curve(&stepped_pos, WRAP_CLAMP_FOREVER, WRAP_CLAMP_FOREVER, 0.5),
        3.0
    );

    // Weighted Bezier with weights (1/3, 1/3) matches unweighted Hermite
    let unweighted = [
        NativeKeyframe {
            time: 0.0,
            value: 0.0,
            in_tangent: 0.0,
            out_tangent: 3.0,
            in_weight: 1.0 / 3.0,
            out_weight: 1.0 / 3.0,
            weighted_mode: 0,
        },
        NativeKeyframe {
            time: 1.0,
            value: 1.0,
            in_tangent: -1.0,
            out_tangent: 0.0,
            in_weight: 1.0 / 3.0,
            out_weight: 1.0 / 3.0,
            weighted_mode: 0,
        },
    ];
    let mut weighted = unweighted;
    weighted[0].weighted_mode = WEIGHTED_OUT;
    weighted[1].weighted_mode = WEIGHTED_IN;
    for step in 1..10 {
        let t = step as f32 * 0.1;
        let a = evaluate_animation_curve(&unweighted, WRAP_CLAMP_FOREVER, WRAP_CLAMP_FOREVER, t);
        let b = evaluate_animation_curve(&weighted, WRAP_CLAMP_FOREVER, WRAP_CLAMP_FOREVER, t);
        assert!(
            (a - b).abs() < 1e-5,
            "weighted/unweighted mismatch at t={t}: {a} vs {b}"
        );
    }
}

#[test]
fn parallel_step_is_bit_exact_with_single_threaded_step() {
    let n = 1024usize;
    let mut rng = UnityRng::from_seed(42);
    let mut base = Vec::with_capacity(n);
    for i in 0..n {
        let mut p = NativeParticle {
            position: [
                (rng.next_value() - 0.5) * 20.0,
                (rng.next_value() - 0.5) * 20.0,
                (rng.next_value() - 0.5) * 20.0,
            ],
            velocity: [
                rng.next_value() * 3.0,
                rng.next_value() * 3.0,
                rng.next_value() * 3.0,
            ],
            animated_velocity: [0.0; 3],
            inherited_velocity: [0.5, -0.25, 0.75],
            noise_impulse: [0.0; 3],
            noise_sum: [0.0; 3],
            axis_of_rotation: [0.0, 0.0, 1.0],
            rotation: [0.1, 0.2, 0.3],
            angular_velocity: [0.0; 3],
            start_size: [1.0, 1.2, 0.8],
            start_color: [255, 200, 150, 255],
            random_seed: (i as u32).wrapping_mul(2654435761).wrapping_add(17),
            parent_random_seed: 0,
            lifetime: 0.01 + (i % 20) as f32 * 0.1,
            start_lifetime: 2.0,
            age_percent: 0.0,
            inv_start_lifetime: 0.0,
            mesh_index: 0,
            emit_accumulator0: 0.0,
            emit_accumulator1: 0.0,
            flags: (if i % 7 == 0 { FLAG_FLIP_ROTATION } else { 0 })
                | (if i == 11 { FLAG_KILLED } else { 0 })
                | (if i == 23 { FLAG_ORPHAN_TRAIL } else { 0 }),
            trail_id: 0,
            custom_run: 0,
            custom_age: 0.0,
        };
        initialize_age(&mut p);
        base.push(p);
    }

    let mut curves = [NativeCurve::default(); CURVE_SLOTS_PER_SYSTEM];
    curves[CURVE_GRAVITY] = NativeCurve {
        mode: CURVE_MODE_CONSTANT,
        scalar: 1.0,
        ..Default::default()
    };
    curves[CURVE_FORCE_X] = NativeCurve {
        mode: CURVE_MODE_TWO_CONSTANTS,
        min_scalar: -1.0,
        scalar: 1.0,
        ..Default::default()
    };
    curves[CURVE_FORCE_Y] = NativeCurve {
        mode: CURVE_MODE_TWO_CONSTANTS,
        min_scalar: 0.0,
        scalar: 2.0,
        ..Default::default()
    };
    curves[CURVE_FORCE_Z] = NativeCurve {
        mode: CURVE_MODE_TWO_CONSTANTS,
        min_scalar: -0.5,
        scalar: 0.5,
        ..Default::default()
    };
    curves[CURVE_VEL_X] = NativeCurve {
        mode: CURVE_MODE_CONSTANT,
        scalar: 0.2,
        ..Default::default()
    };
    curves[CURVE_VEL_SPEED_MOD] = NativeCurve {
        mode: CURVE_MODE_TWO_CONSTANTS,
        min_scalar: 0.8,
        scalar: 1.2,
        ..Default::default()
    };
    curves[CURVE_VEL_ORB_Y] = NativeCurve {
        mode: CURVE_MODE_CONSTANT,
        scalar: 0.4,
        ..Default::default()
    };
    curves[CURVE_VEL_RADIAL] = NativeCurve {
        mode: CURVE_MODE_CONSTANT,
        scalar: 0.15,
        ..Default::default()
    };
    curves[CURVE_NOISE_STRENGTH_X] = NativeCurve {
        mode: CURVE_MODE_CONSTANT,
        scalar: 1.5,
        ..Default::default()
    };
    curves[CURVE_NOISE_POS_AMOUNT] = NativeCurve {
        mode: CURVE_MODE_CONSTANT,
        scalar: 1.0,
        ..Default::default()
    };
    curves[CURVE_NOISE_ROT_AMOUNT] = NativeCurve {
        mode: CURVE_MODE_CONSTANT,
        scalar: 0.5,
        ..Default::default()
    };
    curves[CURVE_NOISE_SIZE_AMOUNT] = NativeCurve {
        mode: CURVE_MODE_CONSTANT,
        scalar: 0.25,
        ..Default::default()
    };
    curves[CURVE_INHERIT_VELOCITY] = NativeCurve {
        mode: CURVE_MODE_CONSTANT,
        scalar: 0.3,
        ..Default::default()
    };
    curves[CURVE_LIMIT_SCALAR] = NativeCurve {
        mode: CURVE_MODE_CONSTANT,
        scalar: 5.0,
        ..Default::default()
    };
    curves[CURVE_LIMIT_DRAG] = NativeCurve {
        mode: CURVE_MODE_CONSTANT,
        scalar: 0.2,
        ..Default::default()
    };
    curves[CURVE_SIZE_X] = NativeCurve {
        mode: CURVE_MODE_CONSTANT,
        scalar: 1.1,
        ..Default::default()
    };
    curves[CURVE_ROT_Z] = NativeCurve {
        mode: CURVE_MODE_CONSTANT,
        scalar: 0.75,
        ..Default::default()
    };

    let cfg = NativeStepConfig {
        flags: CFG_HAS_GRAVITY
            | CFG_FORCE_ENABLED
            | CFG_FORCE_RANDOMIZED
            | CFG_FORCE_RANDOM_MODE
            | CFG_VELOCITY_ENABLED
            | CFG_VEL_LIN_VALID
            | CFG_VEL_ORB_VALID
            | CFG_NOISE_ENABLED
            | CFG_NOISE_DAMPING
            | CFG_NOISE_SUM_ENABLED
            | CFG_HAS_3D_ROTATIONS
            | CFG_INHERIT_INITIAL_OVER_LIFETIME
            | CFG_LIMIT_VELOCITY_ENABLED
            | CFG_LIMIT_DRAG_BY_SIZE
            | CFG_LIMIT_DRAG_BY_VELOCITY
            | CFG_SIZE_ENABLED
            | CFG_ROTATION_ENABLED
            | CFG_DEATH_SUBS,
        dt: 0.025,
        nt: 0.3,
        max_particles: 2000,
        curve_base: 0,
        sim_space: SIM_SPACE_LOCAL,
        force_space: SIM_SPACE_LOCAL,
        velocity_space: SIM_SPACE_LOCAL,
        ring_mode: RING_DISABLED,
        ring_loop_start: 0.0,
        ring_loop_end: 1.0,
        gravity: [0.0, -9.81, 0.0],
        center: [0.0, 0.0, 0.0],
        emitter_velocity: [0.0; 3],
        world_to_sim: [0.0, 0.0, 0.0, 1.0],
        emitter_rotation: [0.0, 0.0, 0.0, 1.0],
        limit_to_module: [0.0, 0.0, 0.0, 1.0],
        limit_from_module: [0.0, 0.0, 0.0, 1.0],
        limit_dampen: 0.5,
        noise_offset: [12.3, 45.6, 78.9],
        noise_scroll: 0.5,
        noise_frequency: 0.75,
        noise_quality: NOISE_QUALITY_HIGH,
        noise_octave_count: 3,
        noise_octave_scale: 2.0,
        noise_octave_multiplier: 0.5,
        size_by_speed_range: [0.0, 1.0],
        rot_by_speed_range: [0.0, 1.0],
        ..Default::default()
    };

    let mut single = base.clone();
    let mut parallel = base;
    let mut marks_s = vec![0u8; n];
    let mut marks_p = vec![0u8; n];
    let mut pts_s = vec![[0.0_f32; 3]; n];
    let mut pts_p = vec![[0.0_f32; 3]; n];
    let mut frng_s = [
        UnityRng::from_seed(100),
        UnityRng::from_seed(200),
        UnityRng::from_seed(300),
        UnityRng::from_seed(400),
    ];
    let mut frng_p = frng_s;

    let res_s = step_particles_slice(
        &mut single,
        &cfg,
        &curves,
        &[],
        Some(&mut frng_s),
        &mut marks_s,
        Some(&mut pts_s),
        None,
        None,
        false,
    );
    let res_p = step_particles_slice(
        &mut parallel,
        &cfg,
        &curves,
        &[],
        Some(&mut frng_p),
        &mut marks_p,
        Some(&mut pts_p),
        None,
        None,
        true,
    );

    assert_eq!(res_s, res_p);
    assert_eq!(res_s & STEP_RESULT_ANY_DEAD, STEP_RESULT_ANY_DEAD);
    assert_eq!(frng_s, frng_p);
    assert_eq!(marks_s, marks_p);
    for i in 0..n {
        for k in 0..3 {
            assert_eq!(
                single[i].position[k].to_bits(),
                parallel[i].position[k].to_bits()
            );
            assert_eq!(
                single[i].velocity[k].to_bits(),
                parallel[i].velocity[k].to_bits()
            );
            assert_eq!(
                single[i].animated_velocity[k].to_bits(),
                parallel[i].animated_velocity[k].to_bits()
            );
            assert_eq!(
                single[i].noise_impulse[k].to_bits(),
                parallel[i].noise_impulse[k].to_bits()
            );
            assert_eq!(
                single[i].noise_sum[k].to_bits(),
                parallel[i].noise_sum[k].to_bits()
            );
            assert_eq!(
                single[i].rotation[k].to_bits(),
                parallel[i].rotation[k].to_bits()
            );
            assert_eq!(
                single[i].angular_velocity[k].to_bits(),
                parallel[i].angular_velocity[k].to_bits()
            );
            assert_eq!(pts_s[i][k].to_bits(), pts_p[i][k].to_bits());
        }
        assert_eq!(single[i].lifetime.to_bits(), parallel[i].lifetime.to_bits());
        assert_eq!(
            single[i].age_percent.to_bits(),
            parallel[i].age_percent.to_bits()
        );
    }
}

#[test]
fn step_precomputed_invariants_and_two_key_unit_curve_match_reference() {
    // 1. Two-key [0, 1] Hermite fast path matches equivalent 3-key curve at every interior sample.
    let two_key = [
        NativeKeyframe {
            time: 0.0,
            value: 0.4,
            in_tangent: 0.0,
            out_tangent: 1.5,
            in_weight: 1.0 / 3.0,
            out_weight: 1.0 / 3.0,
            weighted_mode: 0,
        },
        NativeKeyframe {
            time: 1.0,
            value: 1.3,
            in_tangent: -0.6,
            out_tangent: 0.0,
            in_weight: 1.0 / 3.0,
            out_weight: 1.0 / 3.0,
            weighted_mode: 0,
        },
    ];
    let three_key = [
        two_key[0],
        two_key[1],
        NativeKeyframe {
            time: 2.0,
            value: 1.3,
            in_tangent: 0.0,
            out_tangent: 0.0,
            in_weight: 1.0 / 3.0,
            out_weight: 1.0 / 3.0,
            weighted_mode: 0,
        },
    ];
    for step in 0..=20 {
        let t = step as f32 * 0.05;
        let a = evaluate_animation_curve(&two_key, WRAP_CLAMP_FOREVER, WRAP_CLAMP_FOREVER, t);
        let b = evaluate_animation_curve(&three_key, WRAP_CLAMP_FOREVER, WRAP_CLAMP_FOREVER, t);
        assert_eq!(
            a.to_bits(),
            b.to_bits(),
            "2-key fast path differed at t={t}"
        );
    }
    // Edge controls on the 2-key [0, 1] curve: out-of-range clamping, NaN, Loop, PingPong, stepped tangent.
    assert_eq!(
        evaluate_animation_curve(&two_key, WRAP_CLAMP_FOREVER, WRAP_CLAMP_FOREVER, -0.25),
        two_key[0].value
    );
    assert_eq!(
        evaluate_animation_curve(&two_key, WRAP_CLAMP_FOREVER, WRAP_CLAMP_FOREVER, 1.35),
        two_key[1].value
    );
    assert!(
        evaluate_animation_curve(&two_key, WRAP_CLAMP_FOREVER, WRAP_CLAMP_FOREVER, f32::NAN)
            .is_nan()
    );
    assert_eq!(
        evaluate_animation_curve(&two_key, WRAP_LOOP, WRAP_LOOP, 1.25).to_bits(),
        evaluate_animation_curve(&two_key, WRAP_CLAMP_FOREVER, WRAP_CLAMP_FOREVER, 0.25).to_bits()
    );
    assert_eq!(
        evaluate_animation_curve(&two_key, WRAP_PING_PONG, WRAP_PING_PONG, 1.25).to_bits(),
        evaluate_animation_curve(&two_key, WRAP_CLAMP_FOREVER, WRAP_CLAMP_FOREVER, 0.75).to_bits()
    );
    let mut stepped_two = two_key;
    stepped_two[0].out_tangent = f32::INFINITY;
    assert_eq!(
        evaluate_animation_curve(&stepped_two, WRAP_CLAMP_FOREVER, WRAP_CLAMP_FOREVER, 0.5),
        stepped_two[0].value
    );
    assert_eq!(
        evaluate_animation_curve(&stepped_two, WRAP_CLAMP_FOREVER, WRAP_CLAMP_FOREVER, 1.0),
        stepped_two[1].value
    );

    // 2. Radial-only velocity with a RANDOM orbital offset must still consume orbit_random
    //    (verifies StepPrecomputed.vel_orb_random includes CURVE_VEL_ORB_OFF_* when radial is active).
    let mut p_a = NativeParticle {
        position: [1.0, 2.0, 0.5],
        velocity: [0.0, 0.0, 0.0],
        start_size: [1.0; 3],
        start_color: [255; 4],
        random_seed: 0x1234_5678,
        lifetime: 1.5,
        start_lifetime: 2.0,
        ..Default::default()
    };
    initialize_age(&mut p_a);
    let mut p_b = p_a;
    p_b.random_seed = 0x8765_4321;

    let mut curves = [NativeCurve::default(); CURVE_SLOTS_PER_SYSTEM];
    curves[CURVE_VEL_SPEED_MOD] = NativeCurve {
        mode: CURVE_MODE_CONSTANT,
        scalar: 1.0,
        ..Default::default()
    };
    curves[CURVE_VEL_RADIAL] = NativeCurve {
        mode: CURVE_MODE_CONSTANT,
        scalar: 2.0,
        ..Default::default()
    };
    // Orbital = 0, but orbital offset X is TwoConstants [-5, 5] -> different seeds produce different offsets!
    curves[CURVE_VEL_ORB_OFF_X] = NativeCurve {
        mode: CURVE_MODE_TWO_CONSTANTS,
        min_scalar: -5.0,
        scalar: 5.0,
        ..Default::default()
    };
    let cfg = NativeStepConfig {
        flags: CFG_VELOCITY_ENABLED | CFG_VEL_ORB_VALID | CFG_HAS_GRAVITY,
        dt: 0.05,
        nt: 0.3,
        gravity: [0.0, -9.81, 0.0],
        ..Default::default()
    };
    curves[CURVE_GRAVITY] = NativeCurve {
        mode: CURVE_MODE_CONSTANT,
        scalar: 0.5,
        ..Default::default()
    };

    let mut batch = [p_a, p_b];
    let mut marks = [0u8; 2];
    step_particles_slice(
        &mut batch,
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
    assert_ne!(
        batch[0].position, batch[1].position,
        "radial velocity with random orbital offset must vary by particle seed"
    );
    // Constant gravity dv = -9.81 * 0.5 * 0.05 applied identically to both particles.
    let expected_vy = -9.81_f32 * (0.5_f32 * 0.05_f32);
    assert_eq!(batch[0].velocity[1].to_bits(), expected_vy.to_bits());
    assert_eq!(batch[1].velocity[1].to_bits(), expected_vy.to_bits());
}
