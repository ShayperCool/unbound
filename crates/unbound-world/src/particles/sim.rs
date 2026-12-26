// Per-particle simulation step (exact mirror of ParticleSystem.Simulation.cs)

use std::cell::RefCell;
use std::sync::atomic::{AtomicU32, Ordering};

use super::curves::{curve_is_random, evaluate_curve};
use super::math::{
    clamp01, inverse_lerp, module_to_simulation, quat_from_euler_rad, quat_mul_vec3, unity_sign,
    vec3_add, vec3_dot, vec3_mag, vec3_normalize, vec3_scale, vec3_scale_scalar, vec3_sqr_mag,
    vec3_sub,
};
use super::noise::noise_velocity;
use super::types::{
    AGE_PERCENT_CAP, CFG_DEATH_SUBS, CFG_FORCE_ENABLED, CFG_FORCE_RANDOM_MODE,
    CFG_FORCE_RANDOMIZED, CFG_HAS_GRAVITY, CFG_HAS_NON_UNIFORM_SIZES, CFG_INHERIT_CURRENT,
    CFG_INHERIT_INITIAL_OVER_LIFETIME, CFG_LIMIT_CONVERT, CFG_LIMIT_DRAG_BY_SIZE,
    CFG_LIMIT_DRAG_BY_VELOCITY, CFG_LIMIT_SEPARATE_AXES, CFG_LIMIT_VELOCITY_ENABLED,
    CFG_NOISE_ENABLED, CFG_ROTATION_BY_SPEED_ENABLED, CFG_ROTATION_BY_SPEED_SEPARATE_AXES,
    CFG_ROTATION_ENABLED, CFG_ROTATION_SEPARATE_AXES, CFG_SAVE_PRE_STEP, CFG_SIZE_BY_SPEED_ENABLED,
    CFG_SIZE_BY_SPEED_SEPARATE_AXES, CFG_SIZE_ENABLED, CFG_SIZE_SEPARATE_AXES, CFG_STORAGE_3D_SIZE,
    CFG_VEL_LIN_VALID, CFG_VEL_ORB_VALID, CFG_VELOCITY_ENABLED, COLLISION_FLAG_SUB_EMITTERS,
    COLLISION_FLAG_WORLD_OUT, CURVE_FORCE_X, CURVE_FORCE_Y, CURVE_FORCE_Z, CURVE_GRAVITY,
    CURVE_INHERIT_VELOCITY, CURVE_LIMIT_DRAG, CURVE_LIMIT_SCALAR, CURVE_LIMIT_X, CURVE_LIMIT_Y,
    CURVE_LIMIT_Z, CURVE_MODE_CONSTANT, CURVE_NOISE_SIZE_AMOUNT, CURVE_ROT_BY_SPEED_X,
    CURVE_ROT_BY_SPEED_Y, CURVE_ROT_BY_SPEED_Z, CURVE_ROT_X, CURVE_ROT_Y, CURVE_ROT_Z,
    CURVE_SIZE_BY_SPEED_X, CURVE_SIZE_BY_SPEED_Y, CURVE_SIZE_BY_SPEED_Z, CURVE_SIZE_X,
    CURVE_SIZE_Y, CURVE_SIZE_Z, CURVE_SLOTS_PER_SYSTEM, CURVE_VEL_ORB_OFF_X, CURVE_VEL_ORB_OFF_Y,
    CURVE_VEL_ORB_OFF_Z, CURVE_VEL_ORB_X, CURVE_VEL_ORB_Y, CURVE_VEL_ORB_Z, CURVE_VEL_RADIAL,
    CURVE_VEL_SPEED_MOD, CURVE_VEL_X, CURVE_VEL_Y, CURVE_VEL_Z, DEG_TO_RAD, FLAG_AGE_INITIALIZED,
    FLAG_FLIP_ROTATION, FLAG_KILLED, FLAG_ORPHAN_TRAIL, FORCE_SALT, GRAVITY_SALT,
    INHERIT_VELOCITY_SALT, LIMIT_DRAG_SALT, LIMIT_VEL_SALT, MAX_COLLISION_PLANES,
    MIN_COLLISION_STEP, MIN_SPEED_MODIFIER, NOISE_QUALITY_HIGH, NOISE_QUALITY_MEDIUM,
    NOISE_SIZE_SALT, NativeCurve, NativeKeyframe, NativeParticle, NativeStepConfig,
    NativeWorldCollisionStep, PLANE_PARALLEL_COSINE, RAD_TO_DEG, RING_LOOP_UNTIL_REPLACED,
    RING_PAUSE_UNTIL_REPLACED, ROTATION_BY_SPEED_SALT, ROTATION_OVER_LIFETIME_SALT,
    SIZE_BY_SPEED_SALT, SIZE_OVER_LIFETIME_SALT, SLOT_MARK_COLLISION_HIT,
    SLOT_MARK_COLLISION_KILLED, SLOT_MARK_DEAD, SLOT_MARK_SKIP_BIRTH,
    STEP_RESULT_ANY_COLLISION_HIT, STEP_RESULT_ANY_DEAD, STEP_RESULT_ANY_TRAIL_CARRIER, UnityRng,
    VEL_LINEAR_SALT, VEL_ORBITAL_SALT, VEL_RADIAL_SALT, VEL_SPEED_MOD_SALT, module_value,
    module_vector,
};

#[inline]
pub(super) fn particle_age01(p: &NativeParticle) -> f32 {
    if (p.flags & FLAG_AGE_INITIALIZED) != 0 {
        clamp01(p.age_percent * 0.01_f32)
    } else if p.start_lifetime > 0.0 {
        clamp01(1.0_f32 - p.lifetime / p.start_lifetime)
    } else {
        1.0_f32
    }
}

#[inline]
fn export_lifetime(p: &mut NativeParticle) {
    p.start_lifetime = 1.0_f32 / p.inv_start_lifetime;
    p.lifetime = (1.0_f32 + p.age_percent * -0.01_f32) * p.start_lifetime;
}

#[inline]
pub(super) fn initialize_age(p: &mut NativeParticle) {
    p.inv_start_lifetime = 1.0_f32 / p.start_lifetime;
    p.age_percent = if p.start_lifetime == 0.0 || p.start_lifetime == f32::INFINITY {
        0.0
    } else if p.lifetime <= 0.0 {
        AGE_PERCENT_CAP
    } else {
        ((p.start_lifetime - p.lifetime) / p.start_lifetime) * 100.0_f32
    };
    p.flags |= FLAG_AGE_INITIALIZED;
    export_lifetime(p);
}

/// Per-system invariants hoisted once per step chunk so non-random curves and inactive
/// sub-features skip per-particle `UnityRng` draws and redundant curve evaluations.
struct StepPrecomputed {
    const_gravity_dv: Option<[f32; 3]>,
    force_random: bool,
    vel_lin_random: bool,
    vel_speed_mod_const: Option<f32>,
    vel_speed_mod_random: bool,
    vel_orb_active: bool,
    vel_orb_random: bool,
    vel_radial_active: bool,
    vel_radial_random: bool,
    inherit_random: bool,
    limit_vel_random: bool,
    limit_drag_const_zero: bool,
    limit_drag_random: bool,
    rot_random: bool,
    rot_by_speed_random: bool,
    size_random: bool,
    size_by_speed_random: bool,
    noise_size_random: bool,
}

impl StepPrecomputed {
    #[inline]
    fn of(cfg: &NativeStepConfig, curves: &[NativeCurve], keys: &[NativeKeyframe]) -> Self {
        let f = cfg.flags;
        let is_const_zero = |c: &NativeCurve| c.mode == CURVE_MODE_CONSTANT && c.scalar == 0.0_f32;

        let const_gravity_dv =
            if (f & CFG_HAS_GRAVITY) != 0 && !curve_is_random(&curves[CURVE_GRAVITY]) {
                let gmod = evaluate_curve(&curves[CURVE_GRAVITY], keys, cfg.nt, 0.0_f32);
                let scale = gmod * cfg.dt;
                Some([
                    cfg.gravity[0] * scale,
                    cfg.gravity[1] * scale,
                    cfg.gravity[2] * scale,
                ])
            } else {
                None
            };

        let force_random = (f & CFG_FORCE_ENABLED) != 0
            && (f & CFG_FORCE_RANDOMIZED) == 0
            && (curve_is_random(&curves[CURVE_FORCE_X])
                || curve_is_random(&curves[CURVE_FORCE_Y])
                || curve_is_random(&curves[CURVE_FORCE_Z]));

        let vel_enabled = (f & CFG_VELOCITY_ENABLED) != 0;
        let vel_lin_random = vel_enabled
            && (f & CFG_VEL_LIN_VALID) != 0
            && (curve_is_random(&curves[CURVE_VEL_X])
                || curve_is_random(&curves[CURVE_VEL_Y])
                || curve_is_random(&curves[CURVE_VEL_Z]));

        let (vel_speed_mod_const, vel_speed_mod_random) = if vel_enabled {
            let c = &curves[CURVE_VEL_SPEED_MOD];
            if c.mode == CURVE_MODE_CONSTANT {
                (Some(c.scalar), false)
            } else {
                (None, curve_is_random(c))
            }
        } else {
            (Some(1.0_f32), false)
        };

        let vel_orb_active = vel_enabled
            && (f & CFG_VEL_ORB_VALID) != 0
            && !(is_const_zero(&curves[CURVE_VEL_ORB_X])
                && is_const_zero(&curves[CURVE_VEL_ORB_Y])
                && is_const_zero(&curves[CURVE_VEL_ORB_Z]));
        let vel_radial_active = vel_enabled && !is_const_zero(&curves[CURVE_VEL_RADIAL]);
        let vel_orb_random = (vel_orb_active
            && (curve_is_random(&curves[CURVE_VEL_ORB_X])
                || curve_is_random(&curves[CURVE_VEL_ORB_Y])
                || curve_is_random(&curves[CURVE_VEL_ORB_Z])))
            || ((vel_orb_active || vel_radial_active)
                && (curve_is_random(&curves[CURVE_VEL_ORB_OFF_X])
                    || curve_is_random(&curves[CURVE_VEL_ORB_OFF_Y])
                    || curve_is_random(&curves[CURVE_VEL_ORB_OFF_Z])));
        let vel_radial_random = vel_radial_active && curve_is_random(&curves[CURVE_VEL_RADIAL]);

        let inherit_random = (f & (CFG_INHERIT_CURRENT | CFG_INHERIT_INITIAL_OVER_LIFETIME)) != 0
            && curve_is_random(&curves[CURVE_INHERIT_VELOCITY]);

        let limit_enabled = (f & CFG_LIMIT_VELOCITY_ENABLED) != 0;
        let limit_vel_random = limit_enabled
            && if (f & CFG_LIMIT_SEPARATE_AXES) != 0 {
                curve_is_random(&curves[CURVE_LIMIT_X])
                    || curve_is_random(&curves[CURVE_LIMIT_Y])
                    || curve_is_random(&curves[CURVE_LIMIT_Z])
            } else {
                curve_is_random(&curves[CURVE_LIMIT_SCALAR])
            };
        let limit_drag_const_zero = limit_enabled
            && curves[CURVE_LIMIT_DRAG].mode == CURVE_MODE_CONSTANT
            && curves[CURVE_LIMIT_DRAG].scalar <= 0.0_f32;
        let limit_drag_random =
            limit_enabled && !limit_drag_const_zero && curve_is_random(&curves[CURVE_LIMIT_DRAG]);

        let rot_random = (f & CFG_ROTATION_ENABLED) != 0
            && if (f & CFG_ROTATION_SEPARATE_AXES) != 0 {
                curve_is_random(&curves[CURVE_ROT_X])
                    || curve_is_random(&curves[CURVE_ROT_Y])
                    || curve_is_random(&curves[CURVE_ROT_Z])
            } else {
                curve_is_random(&curves[CURVE_ROT_Z])
            };
        let rot_by_speed_random = (f & CFG_ROTATION_BY_SPEED_ENABLED) != 0
            && if (f & CFG_ROTATION_BY_SPEED_SEPARATE_AXES) != 0 {
                curve_is_random(&curves[CURVE_ROT_BY_SPEED_X])
                    || curve_is_random(&curves[CURVE_ROT_BY_SPEED_Y])
                    || curve_is_random(&curves[CURVE_ROT_BY_SPEED_Z])
            } else {
                curve_is_random(&curves[CURVE_ROT_BY_SPEED_Z])
            };

        let size_random = (f & CFG_SIZE_ENABLED) != 0
            && if (f & CFG_SIZE_SEPARATE_AXES) != 0 {
                curve_is_random(&curves[CURVE_SIZE_X])
                    || curve_is_random(&curves[CURVE_SIZE_Y])
                    || curve_is_random(&curves[CURVE_SIZE_Z])
            } else {
                curve_is_random(&curves[CURVE_SIZE_X])
            };
        let size_by_speed_random = (f & CFG_SIZE_BY_SPEED_ENABLED) != 0
            && if (f & CFG_SIZE_BY_SPEED_SEPARATE_AXES) != 0 {
                curve_is_random(&curves[CURVE_SIZE_BY_SPEED_X])
                    || curve_is_random(&curves[CURVE_SIZE_BY_SPEED_Y])
                    || curve_is_random(&curves[CURVE_SIZE_BY_SPEED_Z])
            } else {
                curve_is_random(&curves[CURVE_SIZE_BY_SPEED_X])
            };
        let noise_size_random =
            (f & CFG_NOISE_ENABLED) != 0 && curve_is_random(&curves[CURVE_NOISE_SIZE_AMOUNT]);

        Self {
            const_gravity_dv,
            force_random,
            vel_lin_random,
            vel_speed_mod_const,
            vel_speed_mod_random,
            vel_orb_active,
            vel_orb_random,
            vel_radial_active,
            vel_radial_random,
            inherit_random,
            limit_vel_random,
            limit_drag_const_zero,
            limit_drag_random,
            rot_random,
            rot_by_speed_random,
            size_random,
            size_by_speed_random,
            noise_size_random,
        }
    }
}

#[inline]
fn current_size_3d(
    p: &NativeParticle,
    cfg: &NativeStepConfig,
    pre: &StepPrecomputed,
    curves: &[NativeCurve],
    keys: &[NativeKeyframe],
) -> [f32; 3] {
    let f = cfg.flags;
    let mut size = if (f & CFG_STORAGE_3D_SIZE) != 0 {
        p.start_size
    } else {
        [p.start_size[0], p.start_size[0], p.start_size[0]]
    };
    let seed = p.random_seed;
    if (f & CFG_SIZE_ENABLED) != 0 {
        let age = particle_age01(p);
        let r = if pre.size_random {
            module_value(seed, SIZE_OVER_LIFETIME_SALT)
        } else {
            0.0_f32
        };
        if (f & CFG_SIZE_SEPARATE_AXES) != 0 {
            let sx = evaluate_curve(&curves[CURVE_SIZE_X], keys, age, r);
            let sy = evaluate_curve(&curves[CURVE_SIZE_Y], keys, age, r);
            let sz = evaluate_curve(&curves[CURVE_SIZE_Z], keys, age, r);
            size = vec3_scale(size, [sx, sy, sz]);
        } else {
            let s = evaluate_curve(&curves[CURVE_SIZE_X], keys, age, r);
            size = vec3_scale_scalar(size, s);
        }
    }
    if (f & CFG_SIZE_BY_SPEED_ENABLED) != 0 {
        let speed = vec3_mag(vec3_add(p.velocity, p.animated_velocity));
        let s = inverse_lerp(
            cfg.size_by_speed_range[0],
            cfg.size_by_speed_range[1],
            speed,
        );
        let r = if pre.size_by_speed_random {
            module_value(seed, SIZE_BY_SPEED_SALT)
        } else {
            0.0_f32
        };
        if (f & CFG_SIZE_BY_SPEED_SEPARATE_AXES) != 0 {
            let sx = evaluate_curve(&curves[CURVE_SIZE_BY_SPEED_X], keys, s, r);
            let sy = evaluate_curve(&curves[CURVE_SIZE_BY_SPEED_Y], keys, s, r);
            let sz = evaluate_curve(&curves[CURVE_SIZE_BY_SPEED_Z], keys, s, r);
            size = vec3_scale(size, [sx, sy, sz]);
        } else {
            let sv = evaluate_curve(&curves[CURVE_SIZE_BY_SPEED_X], keys, s, r);
            size = vec3_scale_scalar(size, sv);
        }
    }
    if (f & CFG_NOISE_ENABLED) != 0 {
        let nr = if pre.noise_size_random {
            module_value(seed, NOISE_SIZE_SALT)
        } else {
            0.0_f32
        };
        let amount = 0.5_f32
            * evaluate_curve(
                &curves[CURVE_NOISE_SIZE_AMOUNT],
                keys,
                particle_age01(p),
                nr,
            );
        let n = p.noise_impulse;
        if (f & CFG_HAS_NON_UNIFORM_SIZES) != 0 {
            size = vec3_scale(
                size,
                [
                    (1.0_f32 + amount * n[0]).max(0.0_f32),
                    (1.0_f32 + amount * n[1]).max(0.0_f32),
                    (1.0_f32 + amount * n[2]).max(0.0_f32),
                ],
            );
        } else {
            let factor = (1.0_f32 + amount * n[0]).max(0.0_f32);
            size = vec3_scale_scalar(size, factor);
        }
    }
    size
}

#[inline]
#[allow(clippy::too_many_arguments)]
fn limit_velocity(
    v: &mut [f32; 3],
    animated: [f32; 3],
    p: &NativeParticle,
    age: f32,
    keep: f32,
    cfg: &NativeStepConfig,
    pre: &StepPrecomputed,
    curves: &[NativeCurve],
    keys: &[NativeKeyframe],
) {
    let f = cfg.flags;
    let seed = p.random_seed;
    let mut total = vec3_add(*v, animated);
    if (f & CFG_LIMIT_SEPARATE_AXES) != 0 {
        let random = if pre.limit_vel_random {
            module_vector(seed, LIMIT_VEL_SALT)
        } else {
            [0.0_f32; 3]
        };
        let limits = [
            evaluate_curve(&curves[CURVE_LIMIT_X], keys, age, random[0]),
            evaluate_curve(&curves[CURVE_LIMIT_Y], keys, age, random[1]),
            evaluate_curve(&curves[CURVE_LIMIT_Z], keys, age, random[2]),
        ];
        let convert = (f & CFG_LIMIT_CONVERT) != 0;
        let mut local = if convert {
            quat_mul_vec3(cfg.limit_to_module, total)
        } else {
            total
        };
        for a in 0..3 {
            let lim = limits[a].abs();
            let comp = local[a];
            let abs_c = comp.abs();
            if abs_c > lim {
                local[a] = unity_sign(comp) * (lim + (abs_c - lim) * keep);
            }
        }
        total = if convert {
            quat_mul_vec3(cfg.limit_from_module, local)
        } else {
            local
        };
    } else {
        let r = if pre.limit_vel_random {
            module_value(seed, LIMIT_VEL_SALT)
        } else {
            0.0_f32
        };
        let lim = evaluate_curve(&curves[CURVE_LIMIT_SCALAR], keys, age, r).abs();
        let speed = vec3_mag(total);
        if speed > lim && speed > 0.0_f32 {
            total = vec3_scale_scalar(total, (lim + (speed - lim) * keep) / speed);
        }
    }
    if !pre.limit_drag_const_zero {
        let dr = if pre.limit_drag_random {
            module_value(seed, LIMIT_DRAG_SALT)
        } else {
            0.0_f32
        };
        let mut drag = evaluate_curve(&curves[CURVE_LIMIT_DRAG], keys, age, dr);
        if drag > 0.0_f32 {
            if (f & CFG_LIMIT_DRAG_BY_SIZE) != 0 {
                let size = current_size_3d(p, cfg, pre, curves, keys);
                let radius = size[0].max(size[1].max(size[2])) * 0.5_f32;
                drag *= std::f32::consts::PI * radius * radius;
            }
            if (f & CFG_LIMIT_DRAG_BY_VELOCITY) != 0 {
                drag *= vec3_mag(total);
            }
            total = vec3_scale_scalar(total, (1.0_f32 - drag * cfg.dt).max(0.0_f32));
        }
    }
    *v = vec3_sub(total, animated);
}

#[inline]
#[allow(clippy::too_many_arguments)]
fn move_particle(
    p: &mut NativeParticle,
    age: f32,
    group_seed: u32,
    force_sample: [f32; 3],
    limit_keep: f32,
    cfg: &NativeStepConfig,
    pre: &StepPrecomputed,
    curves: &[NativeCurve],
    keys: &[NativeKeyframe],
) -> (f32, [f32; 3]) {
    let f = cfg.flags;
    let dt = cfg.dt;
    let seed = p.random_seed;
    let mut v = p.velocity;

    if let Some(dv) = pre.const_gravity_dv {
        v[0] += dv[0];
        v[1] += dv[1];
        v[2] += dv[2];
    } else if (f & CFG_HAS_GRAVITY) != 0 {
        let gmod = evaluate_curve(
            &curves[CURVE_GRAVITY],
            keys,
            cfg.nt,
            module_value(seed, GRAVITY_SALT),
        );
        let scale = gmod * dt;
        v[0] += cfg.gravity[0] * scale;
        v[1] += cfg.gravity[1] * scale;
        v[2] += cfg.gravity[2] * scale;
    }

    if (f & CFG_FORCE_ENABLED) != 0 {
        let random = if (f & CFG_FORCE_RANDOMIZED) != 0 {
            force_sample
        } else if pre.force_random {
            module_vector(seed, FORCE_SALT)
        } else {
            [0.0_f32; 3]
        };
        let force = [
            evaluate_curve(&curves[CURVE_FORCE_X], keys, age, random[0]),
            evaluate_curve(&curves[CURVE_FORCE_Y], keys, age, random[1]),
            evaluate_curve(&curves[CURVE_FORCE_Z], keys, age, random[2]),
        ];
        let sim_force = module_to_simulation(
            force,
            cfg.force_space,
            cfg.sim_space,
            cfg.world_to_sim,
            cfg.emitter_rotation,
        );
        v[0] += sim_force[0] * dt;
        v[1] += sim_force[1] * dt;
        v[2] += sim_force[2] * dt;
    }

    let mut animated = [0.0_f32; 3];
    let mut speed_modifier = 1.0_f32;
    if (f & CFG_VELOCITY_ENABLED) != 0 {
        if (f & CFG_VEL_LIN_VALID) != 0 {
            let random = if pre.vel_lin_random {
                module_vector(seed, VEL_LINEAR_SALT)
            } else {
                [0.0_f32; 3]
            };
            let lin = [
                evaluate_curve(&curves[CURVE_VEL_X], keys, age, random[0]),
                evaluate_curve(&curves[CURVE_VEL_Y], keys, age, random[1]),
                evaluate_curve(&curves[CURVE_VEL_Z], keys, age, random[2]),
            ];
            if lin[0] != 0.0 || lin[1] != 0.0 || lin[2] != 0.0 {
                let sim_lin = module_to_simulation(
                    lin,
                    cfg.velocity_space,
                    cfg.sim_space,
                    cfg.world_to_sim,
                    cfg.emitter_rotation,
                );
                animated = vec3_add(animated, sim_lin);
            }
        }
        speed_modifier = if let Some(sm) = pre.vel_speed_mod_const {
            sm
        } else {
            let sm_r = if pre.vel_speed_mod_random {
                module_value(group_seed, VEL_SPEED_MOD_SALT)
            } else {
                0.0_f32
            };
            evaluate_curve(&curves[CURVE_VEL_SPEED_MOD], keys, age, sm_r)
        };
        if pre.vel_orb_active || pre.vel_radial_active {
            let orbit_random = if pre.vel_orb_random {
                module_vector(seed, VEL_ORBITAL_SALT)
            } else {
                [0.0_f32; 3]
            };
            let orbital = if pre.vel_orb_active {
                [
                    evaluate_curve(&curves[CURVE_VEL_ORB_X], keys, age, orbit_random[0]),
                    evaluate_curve(&curves[CURVE_VEL_ORB_Y], keys, age, orbit_random[1]),
                    evaluate_curve(&curves[CURVE_VEL_ORB_Z], keys, age, orbit_random[2]),
                ]
            } else {
                [0.0; 3]
            };
            let radial = if pre.vel_radial_active {
                let rr = if pre.vel_radial_random {
                    module_value(seed, VEL_RADIAL_SALT)
                } else {
                    0.0_f32
                };
                evaluate_curve(&curves[CURVE_VEL_RADIAL], keys, age, rr)
            } else {
                0.0_f32
            };
            let has_orbital = orbital[0] != 0.0 || orbital[1] != 0.0 || orbital[2] != 0.0;
            if (has_orbital || radial != 0.0) && dt > 1e-5_f32 {
                let offset = [
                    evaluate_curve(&curves[CURVE_VEL_ORB_OFF_X], keys, age, orbit_random[0]),
                    evaluate_curve(&curves[CURVE_VEL_ORB_OFF_Y], keys, age, orbit_random[1]),
                    evaluate_curve(&curves[CURVE_VEL_ORB_OFF_Z], keys, age, orbit_random[2]),
                ];
                let rel = vec3_sub(p.position, vec3_add(cfg.center, offset));
                let scaled = dt * speed_modifier;
                let mut turned = if has_orbital {
                    // Match `Quaternion.Euler(orbital * (scaled * Rad2Deg))` -> `FromEulerRad(deg * Deg2Rad)`.
                    let deg_scale = scaled * RAD_TO_DEG;
                    let euler_deg = vec3_scale_scalar(orbital, deg_scale);
                    let euler_rad = vec3_scale_scalar(euler_deg, DEG_TO_RAD);
                    quat_mul_vec3(quat_from_euler_rad(euler_rad), rel)
                } else {
                    rel
                };
                if radial != 0.0 && vec3_sqr_mag(turned) > 1e-12_f32 {
                    let norm = vec3_normalize(turned);
                    turned = vec3_add(turned, vec3_scale_scalar(norm, radial * scaled));
                }
                if speed_modifier != 0.0 {
                    let delta = vec3_sub(turned, rel);
                    animated[0] += delta[0] / scaled;
                    animated[1] += delta[1] / scaled;
                    animated[2] += delta[2] / scaled;
                }
            }
        }
    }

    if (f & CFG_NOISE_ENABLED) != 0 {
        let nv = noise_velocity(p, age, cfg, curves, keys);
        animated = vec3_add(animated, nv);
    }

    if (f & CFG_INHERIT_CURRENT) != 0 {
        let ir = if pre.inherit_random {
            module_value(seed, INHERIT_VELOCITY_SALT)
        } else {
            0.0_f32
        };
        let factor = evaluate_curve(&curves[CURVE_INHERIT_VELOCITY], keys, age, ir);
        animated = vec3_add(animated, vec3_scale_scalar(cfg.emitter_velocity, factor));
    } else if (f & CFG_INHERIT_INITIAL_OVER_LIFETIME) != 0 {
        let ir = if pre.inherit_random {
            module_value(seed, INHERIT_VELOCITY_SALT)
        } else {
            0.0_f32
        };
        let factor = evaluate_curve(&curves[CURVE_INHERIT_VELOCITY], keys, age, ir);
        animated = vec3_add(animated, vec3_scale_scalar(p.inherited_velocity, factor));
    }

    if (f & CFG_LIMIT_VELOCITY_ENABLED) != 0 {
        limit_velocity(&mut v, animated, p, age, limit_keep, cfg, pre, curves, keys);
    }

    p.velocity = v;
    p.animated_velocity = animated;
    let moving = vec3_add(v, animated);
    let step_scale = speed_modifier * dt;
    p.position[0] += moving[0] * step_scale;
    p.position[1] += moving[1] * step_scale;
    p.position[2] += moving[2] * step_scale;
    (speed_modifier, moving)
}

#[inline]
fn angular_velocity(
    p: &NativeParticle,
    age: f32,
    moving: [f32; 3],
    cfg: &NativeStepConfig,
    pre: &StepPrecomputed,
    curves: &[NativeCurve],
    keys: &[NativeKeyframe],
) -> [f32; 3] {
    let f = cfg.flags;
    let seed = p.random_seed;
    let mut w = [0.0_f32; 3];
    if (f & CFG_ROTATION_ENABLED) != 0 {
        let r = if pre.rot_random {
            module_value(seed, ROTATION_OVER_LIFETIME_SALT)
        } else {
            0.0_f32
        };
        if (f & CFG_ROTATION_SEPARATE_AXES) != 0 {
            w[0] += evaluate_curve(&curves[CURVE_ROT_X], keys, age, r);
            w[1] += evaluate_curve(&curves[CURVE_ROT_Y], keys, age, r);
            w[2] += evaluate_curve(&curves[CURVE_ROT_Z], keys, age, r);
        } else {
            w[2] += evaluate_curve(&curves[CURVE_ROT_Z], keys, age, r);
        }
    }
    if (f & CFG_ROTATION_BY_SPEED_ENABLED) != 0 {
        let s = inverse_lerp(
            cfg.rot_by_speed_range[0],
            cfg.rot_by_speed_range[1],
            vec3_mag(moving),
        );
        let r = if pre.rot_by_speed_random {
            module_value(seed, ROTATION_BY_SPEED_SALT)
        } else {
            0.0_f32
        };
        if (f & CFG_ROTATION_BY_SPEED_SEPARATE_AXES) != 0 {
            w[0] += evaluate_curve(&curves[CURVE_ROT_BY_SPEED_X], keys, s, r);
            w[1] += evaluate_curve(&curves[CURVE_ROT_BY_SPEED_Y], keys, s, r);
            w[2] += evaluate_curve(&curves[CURVE_ROT_BY_SPEED_Z], keys, s, r);
        } else {
            w[2] += evaluate_curve(&curves[CURVE_ROT_BY_SPEED_Z], keys, s, r);
        }
    }
    if (p.flags & FLAG_FLIP_ROTATION) != 0 {
        [-w[0], -w[1], -w[2]]
    } else {
        w
    }
}

#[inline(always)]
fn bounce_vec(mut x: [f32; 3], normal: [f32; 3], bounce: f32, dampen: f32) -> [f32; 3] {
    let d1 = vec3_dot(x, normal) * -2.0_f32;
    x = vec3_add(x, vec3_scale_scalar(normal, d1));
    x = vec3_scale_scalar(x, 1.0_f32 - dampen);
    let d2 = vec3_dot(x, normal);
    let n_part = vec3_scale_scalar(vec3_scale_scalar(normal, d2), 1.0_f32 - bounce);
    vec3_sub(x, n_part)
}

#[inline]
fn plane_contact(
    end: [f32; 3],
    velocity: [f32; 3],
    radius: f32,
    cfg: &NativeStepConfig,
) -> Option<([f32; 3], [f32; 3])> {
    let count = (cfg.collision_plane_count as usize).min(MAX_COLLISION_PLANES);
    let speed = vec3_mag(velocity);
    let direction = if speed > 0.0_f32 {
        [
            velocity[0] / speed,
            velocity[1] / speed,
            velocity[2] / speed,
        ]
    } else {
        [0.0; 3]
    };
    for i in 0..count {
        let plane = cfg.collision_planes[i];
        let n = [plane[0], plane[1], plane[2]];
        let distance = vec3_dot(n, end) + plane[3];
        if distance > radius || vec3_dot(n, direction).abs() < PLANE_PARALLEL_COSINE {
            continue;
        }
        let t = (radius - distance) / vec3_dot(velocity, n);
        let contact = vec3_add(end, vec3_scale_scalar(velocity, t));
        return Some((contact, n));
    }
    None
}

/// Steps one 4-lane-aligned slice `[base_idx .. base_idx + particles.len())`.
/// When `inline_force_rng` is `Some`, draws each 4-lane group's randomized force samples
/// directly on the stack with zero heap allocation (single-threaded path). Otherwise reads
/// pre-generated samples from `force_samples` (parallel path).
/// Returns a bitmask of `STEP_RESULT_*`.
fn step_chunk(
    base_idx: usize,
    particles: &mut [NativeParticle],
    marks: &mut [u8],
    mut slot_points: Option<&mut [[f32; 3]]>,
    mut pre_step_ages: Option<&mut [f32]>,
    mut world_collide_out: Option<&mut [NativeWorldCollisionStep]>,
    force_samples: Option<&[[f32; 3]]>,
    mut inline_force_rng: Option<&mut [UnityRng; 4]>,
    cfg: &NativeStepConfig,
    curves: &[NativeCurve],
    keys: &[NativeKeyframe],
) -> u32 {
    debug_assert_eq!(base_idx & 3, 0);
    let flags = cfg.flags;
    let death_subs = (flags & CFG_DEATH_SUBS) != 0;
    let save_pre_step = (flags & CFG_SAVE_PRE_STEP) != 0;
    let has_rot = (flags & (CFG_ROTATION_ENABLED | CFG_ROTATION_BY_SPEED_ENABLED)) != 0;
    let dt = cfg.dt;
    let has_plane_collision = cfg.collision_plane_count > 0 && dt >= MIN_COLLISION_STEP;
    let has_world_collide_out =
        (cfg.collision_flags & COLLISION_FLAG_WORLD_OUT) != 0 && world_collide_out.is_some();
    let need_event_size = has_plane_collision || has_world_collide_out;
    let has_collision_subs = (cfg.collision_flags & COLLISION_FLAG_SUB_EMITTERS) != 0;
    let limit_keep = if (flags & CFG_LIMIT_VELOCITY_ENABLED) != 0 {
        let dampen = clamp01(cfg.limit_dampen);
        if dampen >= 1.0_f32 {
            0.0_f32
        } else {
            ((1.0_f32 - dampen) as f64).powf((dt * 30.0_f32) as f64) as f32
        }
    } else {
        1.0_f32
    };
    let mut result_bits = 0u32;
    let mut group_seed = 0u32;
    let mut inline_samples = [[0.0_f32; 3]; 4];
    let pre = StepPrecomputed::of(cfg, curves, keys);

    for local_i in 0..particles.len() {
        let p = &mut particles[local_i];
        let global_i = base_idx + local_i;
        let lane = local_i & 3;
        if lane == 0 {
            group_seed = p.random_seed;
            if let Some(ref mut rng) = inline_force_rng {
                for l in 0..4 {
                    inline_samples[l] = rng[l].next_vector();
                }
            }
        }
        if let Some(ref mut wc) = world_collide_out {
            wc[local_i].active = 0;
        }
        if (p.flags & FLAG_ORPHAN_TRAIL) != 0 {
            result_bits |= STEP_RESULT_ANY_TRAIL_CARRIER;
            continue;
        }

        let killed = (p.flags & FLAG_KILLED) != 0;
        let age_before = if death_subs {
            if !killed && (p.flags & FLAG_AGE_INITIALIZED) == 0 {
                initialize_age(p);
            }
            particle_age01(p)
        } else {
            0.0_f32
        };

        let force_sample = if inline_force_rng.is_some() {
            inline_samples[lane]
        } else if let Some(samples) = force_samples {
            samples[global_i]
        } else {
            [0.0; 3]
        };

        if killed {
            marks[local_i] = SLOT_MARK_DEAD;
            result_bits |= STEP_RESULT_ANY_DEAD;
            if death_subs {
                let mut end = *p;
                move_particle(
                    &mut end,
                    age_before,
                    group_seed,
                    force_sample,
                    limit_keep,
                    cfg,
                    &pre,
                    curves,
                    keys,
                );
                if let Some(ref mut pts) = slot_points {
                    pts[local_i] = end.position;
                }
            }
            continue;
        }

        // Integrate existing particle.
        if (p.flags & FLAG_AGE_INITIALIZED) == 0 {
            initialize_age(p);
        }
        let age = particle_age01(p);
        p.custom_age = age;
        let pre_age_seconds = if save_pre_step {
            p.start_lifetime - p.lifetime
        } else {
            0.0_f32
        };
        // Collisions see the size a particle had where its previous step ended.
        let event_size = if need_event_size {
            current_size_3d(p, cfg, &pre, curves, keys)
        } else {
            [0.0; 3]
        };

        if p.age_percent <= 100.0_f32 {
            p.age_percent =
                (p.age_percent + p.inv_start_lifetime * (dt * 100.0_f32)).min(AGE_PERCENT_CAP);
        }
        export_lifetime(p);

        if cfg.ring_mode == RING_LOOP_UNTIL_REPLACED
            && p.start_lifetime > 0.0_f32
            && (global_i as i32) < cfg.max_particles
            && cfg.ring_loop_end > cfg.ring_loop_start
            && particle_age01(p) >= cfg.ring_loop_end
        {
            p.age_percent = cfg.ring_loop_start * 100.0_f32;
            export_lifetime(p);
        }

        if p.age_percent > 100.0_f32 {
            if cfg.ring_mode == RING_PAUSE_UNTIL_REPLACED {
                p.age_percent = 100.0_f32;
                p.lifetime = 0.0_f32;
                if save_pre_step {
                    marks[local_i] = SLOT_MARK_SKIP_BIRTH;
                }
                continue;
            }
            marks[local_i] = SLOT_MARK_DEAD;
            result_bits |= STEP_RESULT_ANY_DEAD;
            if death_subs {
                let mut end = *p;
                move_particle(
                    &mut end,
                    age_before,
                    group_seed,
                    force_sample,
                    limit_keep,
                    cfg,
                    &pre,
                    curves,
                    keys,
                );
                if let Some(ref mut pts) = slot_points {
                    pts[local_i] = end.position;
                }
            }
            continue;
        }

        if save_pre_step {
            if let Some(ref mut pts) = slot_points {
                pts[local_i] = p.position;
            }
            if let Some(ref mut ages) = pre_step_ages {
                ages[local_i] = pre_age_seconds;
            }
        }

        let (speed_mod, moving) = move_particle(
            p,
            age,
            group_seed,
            force_sample,
            limit_keep,
            cfg,
            &pre,
            curves,
            keys,
        );
        if has_rot {
            p.angular_velocity = angular_velocity(p, age, moving, cfg, &pre, curves, keys);
        }
        p.rotation[0] += p.angular_velocity[0] * dt;
        p.rotation[1] += p.angular_velocity[1] * dt;
        p.rotation[2] += p.angular_velocity[2] * dt;

        if has_world_collide_out && let Some(ref mut wc) = world_collide_out {
            wc[local_i] = NativeWorldCollisionStep {
                velocity: [
                    moving[0] * speed_mod,
                    moving[1] * speed_mod,
                    moving[2] * speed_mod,
                ],
                speed_modifier: speed_mod,
                event_size,
                active: 1,
            };
        }

        if has_plane_collision {
            let radius = event_size[0].max(event_size[1].max(event_size[2]))
                * (cfg.collision_radius_scale * 0.5_f32);
            let vel = [
                moving[0] * speed_mod,
                moving[1] * speed_mod,
                moving[2] * speed_mod,
            ];
            if let Some((contact, normal)) = plane_contact(p.position, vel, radius, cfg) {
                let end = p.position;
                p.position = vec3_add(
                    contact,
                    bounce_vec(
                        vec3_sub(end, contact),
                        normal,
                        cfg.collision_bounce,
                        cfg.collision_dampen,
                    ),
                );
                let bounced = bounce_vec(vel, normal, cfg.collision_bounce, cfg.collision_dampen);
                p.velocity = if speed_mod.abs() > MIN_SPEED_MODIFIER {
                    [
                        bounced[0] / speed_mod - p.animated_velocity[0],
                        bounced[1] / speed_mod - p.animated_velocity[1],
                        bounced[2] / speed_mod - p.animated_velocity[2],
                    ]
                } else {
                    [0.0; 3]
                };
                p.age_percent += cfg.collision_lifetime_loss * 100.0_f32;
                export_lifetime(p);
                if has_collision_subs {
                    marks[local_i] |= SLOT_MARK_COLLISION_HIT;
                    result_bits |= STEP_RESULT_ANY_COLLISION_HIT;
                }
                let speed2 = vec3_sqr_mag(vel);
                let alive = !(speed2 < cfg.collision_min_kill_speed_sq
                    || speed2 > cfg.collision_max_kill_speed_sq)
                    && p.age_percent <= 100.0_f32;
                if !alive {
                    marks[local_i] |= SLOT_MARK_SKIP_BIRTH;
                    if has_collision_subs {
                        // Preserve post-loss lifetime until FinishNativeStep fires Collision
                        // sub-emitters (which may inherit it), then FinishNativeStep ends life.
                        marks[local_i] |= SLOT_MARK_COLLISION_KILLED;
                    } else {
                        p.age_percent = 100.0_f32;
                        p.lifetime = 0.0_f32;
                        p.flags |= FLAG_KILLED;
                    }
                }
            }
        }
    }

    result_bits
}

thread_local! {
    /// Reusable per-thread scratch buffer for pre-generated 4-lane randomized force samples
    /// on the parallel path (avoids per-step Rust heap allocations in steady state).
    static FORCE_SAMPLES_SCRATCH: RefCell<Vec<[f32; 3]>> = const { RefCell::new(Vec::new()) };
}

/// Guard that returns a rented scratch `Vec` to `FORCE_SAMPLES_SCRATCH` on drop.
struct ForceSamplesGuard(Vec<[f32; 3]>);

impl Drop for ForceSamplesGuard {
    fn drop(&mut self) {
        let buf = std::mem::take(&mut self.0);
        FORCE_SAMPLES_SCRATCH.with(|cell| {
            if let Ok(mut slot) = cell.try_borrow_mut() {
                if buf.capacity() > slot.capacity() {
                    *slot = buf;
                }
            }
        });
    }
}

/// Pre-generates randomized 4-lane force samples sequentially into a reused scratch buffer so
/// parallel chunks remain 100% deterministic and steady-state stepping performs zero allocations.
fn generate_force_samples(count: usize, force_random: &mut [UnityRng; 4]) -> ForceSamplesGuard {
    let groups = count.div_ceil(4);
    let total = groups * 4;
    let mut samples = FORCE_SAMPLES_SCRATCH.with(|cell| {
        cell.try_borrow_mut()
            .map(|mut v| std::mem::take(&mut *v))
            .unwrap_or_default()
    });
    samples.clear();
    if samples.capacity() < total {
        samples.reserve(total - samples.len());
    }
    for _ in 0..groups {
        for lane in 0..4 {
            samples.push(force_random[lane].next_vector());
        }
    }
    ForceSamplesGuard(samples)
}

#[inline(always)]
pub(super) fn work_per_particle(cfg: &NativeStepConfig) -> usize {
    let base = if (cfg.flags & CFG_NOISE_ENABLED) != 0 {
        let oct = cfg.noise_octave_count.max(1) as usize;
        match cfg.noise_quality {
            NOISE_QUALITY_HIGH => oct * 12,
            NOISE_QUALITY_MEDIUM => oct * 6,
            _ => oct * 3,
        }
    } else {
        1
    };
    if cfg.collision_plane_count > 0 {
        base + 1
    } else {
        base
    }
}

/// Steps `particles[..count]` using `cfg`, `curves`, `keys`, parallelizing over 4-lane-aligned
/// chunks on `unbound-jobs` when the workload exceeds the parallel dispatch threshold.
pub fn step_particles_slice(
    particles: &mut [NativeParticle],
    cfg: &NativeStepConfig,
    all_curves: &[NativeCurve],
    keys: &[NativeKeyframe],
    force_random: Option<&mut [UnityRng; 4]>,
    marks: &mut [u8],
    slot_points: Option<&mut [[f32; 3]]>,
    pre_step_ages: Option<&mut [f32]>,
    world_collide_out: Option<&mut [NativeWorldCollisionStep]>,
    allow_parallel: bool,
) -> u32 {
    let count = particles.len();
    if count == 0 {
        return 0;
    }
    let curve_base = cfg.curve_base as usize;
    if curve_base + CURVE_SLOTS_PER_SYSTEM > all_curves.len() {
        return 0;
    }
    let curves = &all_curves[curve_base..curve_base + CURVE_SLOTS_PER_SYSTEM];

    let need_force_samples = (cfg.flags & CFG_FORCE_ENABLED) != 0
        && (cfg.flags & CFG_FORCE_RANDOMIZED) != 0
        && (cfg.flags & CFG_FORCE_RANDOM_MODE) != 0;

    let noise_enabled = (cfg.flags & CFG_NOISE_ENABLED) != 0;
    // Dispatch to `unbound-jobs` only when single-core work exceeds ~120-150us so small systems
    // stay on-thread with zero thread-pool wakeup or scheduling latency.
    let total_work = count.saturating_mul(work_per_particle(cfg));
    if !allow_parallel || total_work < 12_000 {
        let inline_rng = if need_force_samples {
            force_random
        } else {
            None
        };
        return step_chunk(
            0,
            particles,
            marks,
            slot_points,
            pre_step_ages,
            world_collide_out,
            None,
            inline_rng,
            cfg,
            curves,
            keys,
        );
    }

    let force_samples_guard = if need_force_samples {
        force_random.map(|rng| generate_force_samples(count, rng))
    } else {
        None
    };

    // Chunk size is a multiple of 4 so every chunk aligns cleanly on 4-lane group boundaries.
    let raw_chunk = if noise_enabled {
        (count / 16).max(128)
    } else {
        (count / 16).max(512)
    };
    let chunk_size: usize = (raw_chunk + 3) & !3;
    let result_bits = AtomicU32::new(0);
    let force_samples_ref = force_samples_guard.as_ref().map(|g| g.0.as_slice());

    let num_chunks = count.div_ceil(chunk_size);
    #[derive(Clone, Copy)]
    struct MutPtr<T>(*mut T);
    impl<T> MutPtr<T> {
        #[inline(always)]
        fn get(self) -> *mut T {
            self.0
        }
    }
    unsafe impl<T> Send for MutPtr<T> {}
    unsafe impl<T> Sync for MutPtr<T> {}
    let p_ptr = MutPtr(particles.as_mut_ptr());
    let m_ptr = MutPtr(marks.as_mut_ptr());
    let pt_ptr = slot_points.map(|pts| MutPtr(pts.as_mut_ptr()));
    let age_ptr = pre_step_ages.map(|ages| MutPtr(ages.as_mut_ptr()));
    let wc_ptr = world_collide_out.map(|wc| MutPtr(wc.as_mut_ptr()));

    unbound_jobs::parallel_for(num_chunks, |chunk_idx| {
        let start = chunk_idx * chunk_size;
        let len = (count - start).min(chunk_size);
        // SAFETY: each `chunk_idx` operates on a disjoint `[start..start+len)` range.
        let p_chunk = unsafe { std::slice::from_raw_parts_mut(p_ptr.get().add(start), len) };
        let m_chunk = unsafe { std::slice::from_raw_parts_mut(m_ptr.get().add(start), len) };
        let pt_chunk =
            pt_ptr.map(|ptr| unsafe { std::slice::from_raw_parts_mut(ptr.get().add(start), len) });
        let age_chunk =
            age_ptr.map(|ptr| unsafe { std::slice::from_raw_parts_mut(ptr.get().add(start), len) });
        let wc_chunk =
            wc_ptr.map(|ptr| unsafe { std::slice::from_raw_parts_mut(ptr.get().add(start), len) });
        let bits = step_chunk(
            start,
            p_chunk,
            m_chunk,
            pt_chunk,
            age_chunk,
            wc_chunk,
            force_samples_ref,
            None,
            cfg,
            curves,
            keys,
        );
        if bits != 0 {
            result_bits.fetch_or(bits, Ordering::Relaxed);
        }
    });

    result_bits.load(Ordering::Relaxed)
}
