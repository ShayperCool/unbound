// Parallel culling and world AABB computation for particle systems

use super::curves::evaluate_curve;
use super::math::{
    inverse_lerp, largest_axis_3, mat4_mul_point3x4, mat4_mul_vector3, vec3_add, vec3_mag,
    vec3_scale, vec3_scale_scalar,
};
use super::sim::particle_age01;
use super::types::{
    BOUNDS_CURVE_NOISE_SIZE_AMOUNT, BOUNDS_CURVE_SIZE_BY_SPEED_X, BOUNDS_CURVE_SIZE_BY_SPEED_Y,
    BOUNDS_CURVE_SIZE_BY_SPEED_Z, BOUNDS_CURVE_SIZE_X, BOUNDS_CURVE_SIZE_Y, BOUNDS_CURVE_SIZE_Z,
    BOUNDS_CURVE_SLOTS_PER_JOB, BOUNDS_FLAG_COMPUTE_CULLING, BOUNDS_FLAG_HAS_NON_UNIFORM_SIZES,
    BOUNDS_FLAG_HIERARCHY_LOCAL_ALIGNED, BOUNDS_FLAG_NOISE_ENABLED,
    BOUNDS_FLAG_SIZE_BY_SPEED_ENABLED, BOUNDS_FLAG_SIZE_BY_SPEED_SEPARATE_AXES,
    BOUNDS_FLAG_SIZE_ENABLED, BOUNDS_FLAG_SIZE_SEPARATE_AXES, BOUNDS_FLAG_SPEED_WORLD_TRANSFORM,
    BOUNDS_FLAG_STORAGE_3D_SIZE, BOUNDS_FLAG_WORLD_SPACE, FLAG_ORPHAN_TRAIL, NOISE_SIZE_SALT,
    NativeCurve, NativeKeyframe, NativeParticle, NativeParticleBoundsBatchRequest,
    NativeParticleBoundsJob, NativeParticleBoundsResult, SIZE_BY_SPEED_SALT,
    SIZE_OVER_LIFETIME_SALT, module_value,
};

#[inline]
fn bounds_current_size_3d(
    p: &NativeParticle,
    flags: u32,
    size_by_speed_range: [f32; 2],
    curves: &[NativeCurve],
    keys: &[NativeKeyframe],
) -> [f32; 3] {
    let mut size = if (flags & BOUNDS_FLAG_STORAGE_3D_SIZE) != 0 {
        p.start_size
    } else {
        [p.start_size[0], p.start_size[0], p.start_size[0]]
    };
    let seed = p.random_seed;
    if (flags & BOUNDS_FLAG_SIZE_ENABLED) != 0 {
        let age = particle_age01(p);
        let r = module_value(seed, SIZE_OVER_LIFETIME_SALT);
        if (flags & BOUNDS_FLAG_SIZE_SEPARATE_AXES) != 0 {
            let sx = evaluate_curve(&curves[BOUNDS_CURVE_SIZE_X], keys, age, r);
            let sy = evaluate_curve(&curves[BOUNDS_CURVE_SIZE_Y], keys, age, r);
            let sz = evaluate_curve(&curves[BOUNDS_CURVE_SIZE_Z], keys, age, r);
            size = vec3_scale(size, [sx, sy, sz]);
        } else {
            let s = evaluate_curve(&curves[BOUNDS_CURVE_SIZE_X], keys, age, r);
            size = vec3_scale_scalar(size, s);
        }
    }
    if (flags & BOUNDS_FLAG_SIZE_BY_SPEED_ENABLED) != 0 {
        let speed = vec3_mag(vec3_add(p.velocity, p.animated_velocity));
        let s = inverse_lerp(size_by_speed_range[0], size_by_speed_range[1], speed);
        let r = module_value(seed, SIZE_BY_SPEED_SALT);
        if (flags & BOUNDS_FLAG_SIZE_BY_SPEED_SEPARATE_AXES) != 0 {
            let sx = evaluate_curve(&curves[BOUNDS_CURVE_SIZE_BY_SPEED_X], keys, s, r);
            let sy = evaluate_curve(&curves[BOUNDS_CURVE_SIZE_BY_SPEED_Y], keys, s, r);
            let sz = evaluate_curve(&curves[BOUNDS_CURVE_SIZE_BY_SPEED_Z], keys, s, r);
            size = vec3_scale(size, [sx, sy, sz]);
        } else {
            let sv = evaluate_curve(&curves[BOUNDS_CURVE_SIZE_BY_SPEED_X], keys, s, r);
            size = vec3_scale_scalar(size, sv);
        }
    }
    if (flags & BOUNDS_FLAG_NOISE_ENABLED) != 0 {
        let amount = 0.5_f32
            * evaluate_curve(
                &curves[BOUNDS_CURVE_NOISE_SIZE_AMOUNT],
                keys,
                particle_age01(p),
                module_value(seed, NOISE_SIZE_SALT),
            );
        let n = p.noise_impulse;
        if (flags & BOUNDS_FLAG_HAS_NON_UNIFORM_SIZES) != 0 {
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

fn compute_particle_bounds_job(
    job: &NativeParticleBoundsJob,
    particles: &[NativeParticle],
    curves: &[NativeCurve],
    keys: &[NativeKeyframe],
) -> NativeParticleBoundsResult {
    const MIN_CULLING_EXTENT: f32 = 1e-4_f32;
    let flags = job.flags;
    let compute_culling = (flags & BOUNDS_FLAG_COMPUTE_CULLING) != 0;
    let world_space = (flags & BOUNDS_FLAG_WORLD_SPACE) != 0;
    let storage_3d = (flags & BOUNDS_FLAG_STORAGE_3D_SIZE) != 0;
    let constant_size = (flags
        & (BOUNDS_FLAG_SIZE_ENABLED
            | BOUNDS_FLAG_SIZE_BY_SPEED_ENABLED
            | BOUNDS_FLAG_NOISE_ENABLED))
        == 0;
    let hierarchy_local_aligned = (flags & BOUNDS_FLAG_HIERARCHY_LOCAL_ALIGNED) != 0;
    let speed_world_transform = (flags & BOUNDS_FLAG_SPEED_WORLD_TRANSFORM) != 0;
    let job_curves = if constant_size {
        &[][..]
    } else {
        let base = job.curve_base as usize;
        &curves[base..base + BOUNDS_CURVE_SLOTS_PER_JOB]
    };

    let mut w_min = [f32::MAX; 3];
    let mut w_max = [-f32::MAX; 3];
    let mut c_min = [f32::MAX; 3];
    let mut c_max = [-f32::MAX; 3];
    let mut any_cull = false;

    for p in particles {
        let w = if world_space {
            p.position
        } else {
            mat4_mul_point3x4(&job.to_world, p.position)
        };
        let largest_size = if constant_size {
            if storage_3d {
                largest_axis_3(p.start_size)
            } else {
                p.start_size[0].abs()
            }
        } else {
            largest_axis_3(bounds_current_size_3d(
                p,
                flags,
                job.size_by_speed_range,
                job_curves,
                keys,
            ))
        };

        let wr = job.half_max_scale * largest_size;
        let wlx = w[0] - wr;
        let wly = w[1] - wr;
        let wlz = w[2] - wr;
        let whx = w[0] + wr;
        let why = w[1] + wr;
        let whz = w[2] + wr;
        if wlx < w_min[0] {
            w_min[0] = wlx;
        }
        if wly < w_min[1] {
            w_min[1] = wly;
        }
        if wlz < w_min[2] {
            w_min[2] = wlz;
        }
        if whx > w_max[0] {
            w_max[0] = whx;
        }
        if why > w_max[1] {
            w_max[1] = why;
        }
        if whz > w_max[2] {
            w_max[2] = whz;
        }

        if compute_culling && (p.flags & FLAG_ORPHAN_TRAIL) == 0 {
            let base_reach = job.reach * largest_size;
            let mut r = base_reach * job.max_scale;
            if job.speed_reach > 0.0_f32 {
                let vel = vec3_add(p.velocity, p.animated_velocity);
                let vmag = if speed_world_transform && !world_space {
                    vec3_mag(mat4_mul_vector3(&job.to_world, vel))
                } else {
                    vec3_mag(vel)
                };
                r += job.speed_reach * vmag;
            }
            let (ex, ey, ez) = if hierarchy_local_aligned {
                (
                    r.max(job.linear_scale[0] * base_reach),
                    r.max(job.linear_scale[1] * base_reach),
                    r.max(job.linear_scale[2] * base_reach),
                )
            } else {
                (r, r, r)
            };
            let clx = w[0] - ex;
            let cly = w[1] - ey;
            let clz = w[2] - ez;
            let chx = w[0] + ex;
            let chy = w[1] + ey;
            let chz = w[2] + ez;
            if clx < c_min[0] {
                c_min[0] = clx;
            }
            if cly < c_min[1] {
                c_min[1] = cly;
            }
            if clz < c_min[2] {
                c_min[2] = clz;
            }
            if chx > c_max[0] {
                c_max[0] = chx;
            }
            if chy > c_max[1] {
                c_max[1] = chy;
            }
            if chz > c_max[2] {
                c_max[2] = chz;
            }
            any_cull = true;
        }
    }

    let has_world = u32::from(!particles.is_empty());
    let (world_center, world_size) = if has_world != 0 {
        (
            [
                (w_min[0] + w_max[0]) * 0.5_f32,
                (w_min[1] + w_max[1]) * 0.5_f32,
                (w_min[2] + w_max[2]) * 0.5_f32,
            ],
            [
                w_max[0] - w_min[0],
                w_max[1] - w_min[1],
                w_max[2] - w_min[2],
            ],
        )
    } else {
        ([0.0; 3], [0.0; 3])
    };

    let (cull_center, cull_size) = if compute_culling {
        if any_cull {
            (
                [
                    (c_min[0] + c_max[0]) * 0.5_f32,
                    (c_min[1] + c_max[1]) * 0.5_f32,
                    (c_min[2] + c_max[2]) * 0.5_f32,
                ],
                [
                    (c_max[0] - c_min[0]).max(MIN_CULLING_EXTENT),
                    (c_max[1] - c_min[1]).max(MIN_CULLING_EXTENT),
                    (c_max[2] - c_min[2]).max(MIN_CULLING_EXTENT),
                ],
            )
        } else {
            (job.emitter, [MIN_CULLING_EXTENT; 3])
        }
    } else {
        ([0.0; 3], [0.0; 3])
    };

    NativeParticleBoundsResult {
        cull_center,
        has_cull: u32::from(compute_culling),
        cull_size,
        has_world,
        world_center,
        _pad0: 0,
        world_size,
        _pad1: 0,
    }
}

/// Computes culling and world AABBs for a batch of particle systems in parallel across
/// `unbound-jobs`, returning `1` on success or `0` on ABI/pointer validation failure.
///
/// # Safety
/// All per-job `particles` slices and shared `jobs`, `curves`, `keys`, `out_results` buffers must
/// remain valid for the duration of the call.
pub unsafe fn compute_particle_bounds_batch_parallel(
    req: &NativeParticleBoundsBatchRequest,
) -> u32 {
    if req.struct_size as usize != std::mem::size_of::<NativeParticleBoundsBatchRequest>()
        || req.job_size as usize != std::mem::size_of::<NativeParticleBoundsJob>()
    {
        return 0;
    }
    let job_count = req.job_count as usize;
    if job_count == 0 {
        return 1;
    }
    if req.jobs.is_null() || req.out_results.is_null() {
        return 0;
    }
    let jobs = unsafe { std::slice::from_raw_parts(req.jobs, job_count) };
    let total_curves = req.curve_count as usize;
    let mut total_particles: usize = 0;
    for job in jobs {
        if job.count > 0 && job.particles.is_null() {
            return 0;
        }
        let needs_curves = (job.flags
            & (BOUNDS_FLAG_SIZE_ENABLED
                | BOUNDS_FLAG_SIZE_BY_SPEED_ENABLED
                | BOUNDS_FLAG_NOISE_ENABLED))
            != 0;
        if needs_curves
            && (req.curves.is_null()
                || (job.curve_base as usize)
                    .checked_add(BOUNDS_CURVE_SLOTS_PER_JOB)
                    .is_none_or(|end| end > total_curves))
        {
            return 0;
        }
        total_particles = total_particles.saturating_add(job.count as usize);
    }

    #[derive(Clone, Copy)]
    struct SyncBoundsReq(*const NativeParticleBoundsBatchRequest);
    impl SyncBoundsReq {
        #[inline(always)]
        fn get(self) -> *const NativeParticleBoundsBatchRequest {
            self.0
        }
    }
    unsafe impl Send for SyncBoundsReq {}
    unsafe impl Sync for SyncBoundsReq {}

    let sync_req = SyncBoundsReq(req as *const NativeParticleBoundsBatchRequest);
    let run_one = |job_idx: usize| {
        let req = unsafe { &*sync_req.get() };
        let job = unsafe { &*req.jobs.add(job_idx) };
        let particles = if job.count == 0 {
            &[]
        } else {
            unsafe { std::slice::from_raw_parts(job.particles, job.count as usize) }
        };
        let curves = if req.curves.is_null() || req.curve_count == 0 {
            &[]
        } else {
            unsafe { std::slice::from_raw_parts(req.curves, req.curve_count as usize) }
        };
        let keys = if req.keys.is_null() || req.key_count == 0 {
            &[]
        } else {
            unsafe { std::slice::from_raw_parts(req.keys, req.key_count as usize) }
        };
        let res = compute_particle_bounds_job(job, particles, curves, keys);
        unsafe {
            *req.out_results.add(job_idx) = res;
        }
    };

    if job_count == 1 || total_particles < 4_096 {
        for j in 0..job_count {
            run_one(j);
        }
        return 1;
    }

    let max_helpers = (total_particles / 4_096).max(1);
    unbound_jobs::parallel_for_with_max_helpers(job_count, max_helpers, run_one);
    1
}
