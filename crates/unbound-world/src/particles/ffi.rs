// Batch simulation dispatch and C FFI entry points

use std::cell::RefCell;

use crate::particle_mesh::{self, ParticleMeshApi};

use super::bounds::compute_particle_bounds_batch_parallel;
use super::noise::evaluate_noise_field;
use super::sim::{step_particles_slice, work_per_particle};
use super::types::{
    CURVE_SLOTS_PER_SYSTEM, NativeCurve, NativeKeyframe, NativeParticle,
    NativeParticleBoundsBatchRequest, NativeParticleStepBatchJob, NativeParticleStepBatchRequest,
    NativeStepConfig, NativeWorldCollisionStep, PARTICLE_API_VERSION, ParticleApi, UnityRng,
};

thread_local! {
    static BATCH_SIM_ORDER: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
}

/// Steps all systems in `req` in parallel across `unbound-jobs`, returning `1` on success or `0`
/// on ABI/pointer validation failure.
///
/// # Safety
/// All per-job mutable slices (`particles`, `marks`, `slot_points`, `force_random`,
/// `pre_step_ages`) must be disjoint across jobs and valid for the duration of this call; all
/// shared read-only slices (`jobs`, `cfgs`, `curves`, `keys`) must remain valid and immutable.
pub unsafe fn step_particles_batch_parallel(req: &NativeParticleStepBatchRequest) -> u32 {
    if req.struct_size as usize != std::mem::size_of::<NativeParticleStepBatchRequest>()
        || req.job_size as usize != std::mem::size_of::<NativeParticleStepBatchJob>()
    {
        return 0;
    }
    let job_count = req.job_count as usize;
    if job_count == 0 {
        return 1;
    }
    if req.jobs.is_null() || req.cfgs.is_null() || req.curves.is_null() || req.out_results.is_null()
    {
        return 0;
    }

    #[derive(Clone, Copy)]
    struct SyncReq(*const NativeParticleStepBatchRequest);
    impl SyncReq {
        #[inline(always)]
        fn get(self) -> *const NativeParticleStepBatchRequest {
            self.0
        }
    }
    unsafe impl Send for SyncReq {}
    unsafe impl Sync for SyncReq {}

    let jobs = unsafe { std::slice::from_raw_parts(req.jobs, job_count) };
    let cfgs = unsafe { std::slice::from_raw_parts(req.cfgs, req.cfg_count as usize) };
    let total_curves = req.curve_count as usize;
    for job in jobs {
        let Some(cfg) = cfgs.get(job.cfg_index as usize) else {
            return 0;
        };
        if (cfg.curve_base as usize)
            .checked_add(CURVE_SLOTS_PER_SYSTEM)
            .is_none_or(|end| end > total_curves)
        {
            return 0;
        }
        if job.count > 0 && (job.particles.is_null() || job.marks.is_null()) {
            return 0;
        }
    }

    let sync_req = SyncReq(req as *const NativeParticleStepBatchRequest);
    let run_one = |job_idx: usize, allow_inner_parallel: bool| {
        let req = unsafe { &*sync_req.get() };
        let job = unsafe { &*req.jobs.add(job_idx) };
        let n = job.count as usize;
        if n == 0 {
            unsafe {
                *req.out_results.add(job_idx) = 0;
            }
            return;
        }
        let cfg = unsafe { &*req.cfgs.add(job.cfg_index as usize) };
        let curves = unsafe { std::slice::from_raw_parts(req.curves, req.curve_count as usize) };
        let keys = if req.keys.is_null() || req.key_count == 0 {
            &[]
        } else {
            unsafe { std::slice::from_raw_parts(req.keys, req.key_count as usize) }
        };
        let p_slice = unsafe { std::slice::from_raw_parts_mut(job.particles, n) };
        let marks_slice = unsafe { std::slice::from_raw_parts_mut(job.marks, n) };
        let points_opt = if job.slot_points.is_null() {
            None
        } else {
            Some(unsafe { std::slice::from_raw_parts_mut(job.slot_points, n) })
        };
        let ages_opt = if job.pre_step_ages.is_null() {
            None
        } else {
            Some(unsafe { std::slice::from_raw_parts_mut(job.pre_step_ages, n) })
        };
        let force_rng_opt = if job.force_random.is_null() {
            None
        } else {
            Some(unsafe { &mut *(job.force_random as *mut [UnityRng; 4]) })
        };
        let wc_opt = if job.world_collide_out.is_null() {
            None
        } else {
            Some(unsafe { std::slice::from_raw_parts_mut(job.world_collide_out, n) })
        };
        let res = step_particles_slice(
            p_slice,
            cfg,
            curves,
            keys,
            force_rng_opt,
            marks_slice,
            points_opt,
            ages_opt,
            wc_opt,
            allow_inner_parallel,
        );
        unsafe {
            *req.out_results.add(job_idx) = res;
        }
    };

    if job_count == 1 {
        run_one(0, true);
        return 1;
    }

    let mut total_work: usize = 0;
    for job in jobs {
        let cfg = &cfgs[job.cfg_index as usize];
        total_work =
            total_work.saturating_add((job.count as usize).saturating_mul(work_per_particle(cfg)));
    }
    if total_work < 4_096 {
        for j in 0..job_count {
            run_one(j, false);
        }
        return 1;
    }

    // Schedule heaviest systems first so long noise/large-count systems overlap with smaller ones.
    let mut order = BATCH_SIM_ORDER.with(|cell| {
        cell.try_borrow_mut()
            .map(|mut v| std::mem::take(&mut *v))
            .unwrap_or_default()
    });
    order.clear();
    order.extend(0..job_count);
    order.sort_unstable_by(|&a, &b| {
        let wa = (jobs[a].count as usize)
            .saturating_mul(work_per_particle(&cfgs[jobs[a].cfg_index as usize]));
        let wb = (jobs[b].count as usize)
            .saturating_mul(work_per_particle(&cfgs[jobs[b].cfg_index as usize]));
        wb.cmp(&wa)
    });
    let order_slice = order.as_slice();
    let max_helpers = (total_work / 4_096).max(1);
    unbound_jobs::parallel_for_with_max_helpers(job_count, max_helpers, |ord_idx| {
        run_one(order_slice[ord_idx], false);
    });
    BATCH_SIM_ORDER.with(|cell| {
        if let Ok(mut slot) = cell.try_borrow_mut()
            && order.capacity() > slot.capacity()
        {
            *slot = order;
        }
    });
    1
}

// ---------------------------------------------------------------------------
// FFI entry points
// ---------------------------------------------------------------------------

extern "C" fn ffi_mesh_api() -> *const ParticleMeshApi {
    particle_mesh::api()
}

static PARTICLE_API: ParticleApi = ParticleApi {
    version: PARTICLE_API_VERSION,
    particle_size: std::mem::size_of::<NativeParticle>() as u32,
    step_config_size: std::mem::size_of::<NativeStepConfig>() as u32,
    curve_size: std::mem::size_of::<NativeCurve>() as u32,
    keyframe_size: std::mem::size_of::<NativeKeyframe>() as u32,
    noise_field: ffi_noise_field,
    step_particles: ffi_step_particles,
    mesh_api: ffi_mesh_api,
    step_particles_batch: ffi_step_particles_batch,
    compute_bounds_batch: ffi_compute_particle_bounds_batch,
};

pub fn api() -> &'static ParticleApi {
    &PARTICLE_API
}

extern "C" fn ffi_noise_field(
    qx: f32,
    qy: f32,
    qz: f32,
    scroll: f32,
    frequency: f32,
    quality: i32,
    octave_count: i32,
    octave_scale: f32,
    octave_multiplier: f32,
    out_field: *mut f32,
) {
    if out_field.is_null() {
        return;
    }
    let field = evaluate_noise_field(
        [qx, qy, qz],
        scroll,
        frequency,
        quality,
        octave_count,
        octave_scale,
        octave_multiplier,
    );
    // SAFETY: caller passes a valid pointer to 3 writable floats.
    unsafe {
        *out_field = field[0];
        *out_field.add(1) = field[1];
        *out_field.add(2) = field[2];
    }
}

extern "C" fn ffi_step_particles(
    particles: *mut NativeParticle,
    count: u32,
    config: *const NativeStepConfig,
    curves: *const NativeCurve,
    curve_count: u32,
    keys: *const NativeKeyframe,
    key_count: u32,
    force_random: *mut UnityRng,
    slot_marks: *mut u8,
    slot_points: *mut [f32; 3],
    pre_step_ages: *mut f32,
    world_collide_out: *mut NativeWorldCollisionStep,
) -> u32 {
    if count == 0
        || particles.is_null()
        || config.is_null()
        || curves.is_null()
        || slot_marks.is_null()
    {
        return 0;
    }
    let n = count as usize;
    // SAFETY: caller pins all slices for the duration of this synchronous FFI call.
    unsafe {
        let p_slice = std::slice::from_raw_parts_mut(particles, n);
        let cfg = &*config;
        let curve_slice = std::slice::from_raw_parts(curves, curve_count as usize);
        let key_slice = if keys.is_null() || key_count == 0 {
            &[]
        } else {
            std::slice::from_raw_parts(keys, key_count as usize)
        };
        let marks_slice = std::slice::from_raw_parts_mut(slot_marks, n);
        let points_opt = if slot_points.is_null() {
            None
        } else {
            Some(std::slice::from_raw_parts_mut(slot_points, n))
        };
        let ages_opt = if pre_step_ages.is_null() {
            None
        } else {
            Some(std::slice::from_raw_parts_mut(pre_step_ages, n))
        };
        let wc_opt = if world_collide_out.is_null() {
            None
        } else {
            Some(std::slice::from_raw_parts_mut(world_collide_out, n))
        };
        let force_rng_opt = if force_random.is_null() {
            None
        } else {
            Some(&mut *(force_random as *mut [UnityRng; 4]))
        };
        step_particles_slice(
            p_slice,
            cfg,
            curve_slice,
            key_slice,
            force_rng_opt,
            marks_slice,
            points_opt,
            ages_opt,
            wc_opt,
            true,
        )
    }
}

pub(super) extern "C" fn ffi_step_particles_batch(
    request: *const NativeParticleStepBatchRequest,
) -> u32 {
    crate::ffi::ffi_guard!("ffi_step_particles_batch", 0, {
        if request.is_null() {
            return 0;
        }
        unsafe { step_particles_batch_parallel(&*request) }
    })
}

pub(super) extern "C" fn ffi_compute_particle_bounds_batch(
    request: *const NativeParticleBoundsBatchRequest,
) -> u32 {
    crate::ffi::ffi_guard!("ffi_compute_particle_bounds_batch", 0, {
        if request.is_null() {
            return 0;
        }
        unsafe { compute_particle_bounds_batch_parallel(&*request) }
    })
}
