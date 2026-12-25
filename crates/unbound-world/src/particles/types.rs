use crate::particle_mesh::ParticleMeshApi;

/// Version of [`ParticleApi`]; both Rust and managed sides verify this before installing.
pub const PARTICLE_API_VERSION: u32 = 5;

// Particle flag bits (mirrored in `managed/UnityEngine/Particles/ParticleTypes.cs`).
pub const FLAG_FLIP_ROTATION: u32 = 2;
pub const FLAG_AGE_INITIALIZED: u32 = 16;
pub const FLAG_ORPHAN_TRAIL: u32 = 32;
pub const FLAG_KILLED: u32 = 64;

// Slot mark bits (mirrored in `managed/UnityEngine/Particles/ParticleSystem.cs`).
pub const SLOT_MARK_DEAD: u8 = 1;
pub const SLOT_MARK_SKIP_BIRTH: u8 = 2;
pub const SLOT_MARK_COLLISION_HIT: u8 = 4;
pub const SLOT_MARK_COLLISION_KILLED: u8 = 8;

// Return bitmask from `step_particles`.
pub const STEP_RESULT_ANY_DEAD: u32 = 1 << 0;
pub const STEP_RESULT_ANY_TRAIL_CARRIER: u32 = 1 << 1;
pub const STEP_RESULT_ANY_COLLISION_HIT: u32 = 1 << 2;

// Collision flags (`NativeStepConfig.collision_flags`).
pub const COLLISION_FLAG_SUB_EMITTERS: u32 = 1 << 0;
pub const COLLISION_FLAG_WORLD_OUT: u32 = 1 << 1;
pub const MAX_COLLISION_PLANES: usize = 8;

pub(super) const MIN_COLLISION_STEP: f32 = 1e-6_f32;
pub(super) const PLANE_PARALLEL_COSINE: f32 = 1e-4_f32;
pub(super) const MIN_SPEED_MODIFIER: f32 = 1e-6_f32;

// Config feature flags (`NativeStepConfig.flags`).
pub const CFG_HAS_GRAVITY: u32 = 1 << 0;
pub const CFG_FORCE_ENABLED: u32 = 1 << 1;
pub const CFG_FORCE_RANDOMIZED: u32 = 1 << 2;
pub const CFG_FORCE_RANDOM_MODE: u32 = 1 << 3;
pub const CFG_VELOCITY_ENABLED: u32 = 1 << 4;
pub const CFG_VEL_LIN_VALID: u32 = 1 << 5;
pub const CFG_VEL_ORB_VALID: u32 = 1 << 6;
pub const CFG_NOISE_ENABLED: u32 = 1 << 7;
pub const CFG_NOISE_SEPARATE_AXES: u32 = 1 << 8;
pub const CFG_NOISE_DAMPING: u32 = 1 << 9;
pub const CFG_NOISE_REMAP_ENABLED: u32 = 1 << 10;
pub const CFG_NOISE_SUM_ENABLED: u32 = 1 << 11;
pub const CFG_HAS_3D_ROTATIONS: u32 = 1 << 12;
pub const CFG_HAS_NON_UNIFORM_SIZES: u32 = 1 << 13;
pub const CFG_INHERIT_CURRENT: u32 = 1 << 14;
pub const CFG_INHERIT_INITIAL_OVER_LIFETIME: u32 = 1 << 15;
pub const CFG_LIMIT_VELOCITY_ENABLED: u32 = 1 << 16;
pub const CFG_LIMIT_SEPARATE_AXES: u32 = 1 << 17;
pub const CFG_LIMIT_CONVERT: u32 = 1 << 18;
pub const CFG_LIMIT_DRAG_BY_SIZE: u32 = 1 << 19;
pub const CFG_LIMIT_DRAG_BY_VELOCITY: u32 = 1 << 20;
pub const CFG_SIZE_ENABLED: u32 = 1 << 21;
pub const CFG_SIZE_SEPARATE_AXES: u32 = 1 << 22;
pub const CFG_SIZE_BY_SPEED_ENABLED: u32 = 1 << 23;
pub const CFG_SIZE_BY_SPEED_SEPARATE_AXES: u32 = 1 << 24;
pub const CFG_ROTATION_ENABLED: u32 = 1 << 25;
pub const CFG_ROTATION_SEPARATE_AXES: u32 = 1 << 26;
pub const CFG_ROTATION_BY_SPEED_ENABLED: u32 = 1 << 27;
pub const CFG_ROTATION_BY_SPEED_SEPARATE_AXES: u32 = 1 << 28;
pub const CFG_DEATH_SUBS: u32 = 1 << 29;
pub const CFG_STORAGE_3D_SIZE: u32 = 1 << 30;
pub const CFG_SAVE_PRE_STEP: u32 = 1 << 31;

// Curve mode enum values (`ParticleSystemCurveMode`).
pub const CURVE_MODE_CONSTANT: u8 = 0;
pub const CURVE_MODE_CURVE: u8 = 1;
pub const CURVE_MODE_TWO_CURVES: u8 = 2;
pub const CURVE_MODE_TWO_CONSTANTS: u8 = 3;

// Wrap mode values packed from `UnityEngine.WrapMode`.
pub const WRAP_CLAMP_FOREVER: u8 = 0;
pub const WRAP_LOOP: u8 = 1;
pub const WRAP_PING_PONG: u8 = 2;

// WeightedMode bits (`UnityEngine.WeightedMode`).
pub(super) const WEIGHTED_IN: i32 = 1;
pub(super) const WEIGHTED_OUT: i32 = 2;

// Simulation space values (`ParticleSystemSimulationSpace`).
pub const SIM_SPACE_LOCAL: u8 = 0;
pub const SIM_SPACE_WORLD: u8 = 1;
pub const SIM_SPACE_CUSTOM: u8 = 2;

// Ring buffer modes (`ParticleSystemRingBufferMode`).
pub const RING_DISABLED: u8 = 0;
pub const RING_PAUSE_UNTIL_REPLACED: u8 = 1;
pub const RING_LOOP_UNTIL_REPLACED: u8 = 2;

// Noise quality (`ParticleSystemNoiseQuality`).
pub const NOISE_QUALITY_LOW: i32 = 0;
pub const NOISE_QUALITY_MEDIUM: i32 = 1;
pub const NOISE_QUALITY_HIGH: i32 = 2;

// Module salts matching Unity 6000.0.71f1 (`tests/projects/particlerandom`, `particlenoise`).
pub(super) const GRAVITY_SALT: u32 = 3803694019;
pub(super) const FORCE_SALT: u32 = 306581307;
pub(super) const VEL_LINEAR_SALT: u32 = 3774601268;
pub(super) const VEL_SPEED_MOD_SALT: u32 = 3129089844;
pub(super) const VEL_ORBITAL_SALT: u32 = 3509140396;
pub(super) const VEL_RADIAL_SALT: u32 = 3400765981;
pub(super) const NOISE_STRENGTH_SALT: u32 = 0x3edc_ba94;
pub(super) const NOISE_ROTATION_SALT: u32 = 0xa92b_edcb;
pub(super) const NOISE_POSITION_SALT: u32 = 0xb77c_e39a;
pub(super) const NOISE_SIZE_SALT: u32 = 0x3868_3aaf;
pub(super) const INHERIT_VELOCITY_SALT: u32 = 3401255;
pub(super) const LIMIT_VEL_SALT: u32 = 322376503;
pub(super) const LIMIT_DRAG_SALT: u32 = 2792948374;
pub(super) const SIZE_OVER_LIFETIME_SALT: u32 = 2368504881;
pub(super) const SIZE_BY_SPEED_SALT: u32 = 4085612399;
pub(super) const ROTATION_OVER_LIFETIME_SALT: u32 = 1793934638;
pub(super) const ROTATION_BY_SPEED_SALT: u32 = 3737431713;

/// Age percent ceiling matching Unity's stored percent clock (`100.00000762939453f`).
pub(super) const AGE_PERCENT_CAP: f32 = 100.00000762939453_f32;
/// Noise rotation factor (`0.5 * Deg2Rad`).
pub(super) const NOISE_ROT_FACTOR: f32 = 0.008726646192371845_f32;
pub(super) const DEG_TO_RAD: f32 = std::f32::consts::PI / 180.0_f32;
pub(super) const RAD_TO_DEG: f32 = 180.0_f32 / std::f32::consts::PI;
pub(super) const VEC3_EPSILON: f32 = 0.00001_f32;
pub(super) const DEFAULT_WEIGHT: f64 = (1.0_f32 / 3.0_f32) as f64;
pub(super) const SQRT2_F32_AS_F64: f64 = 1.4142135381698608_f64;

/// Fixed curve slot indices inside `curves[curve_base + slot]`.
pub const CURVE_GRAVITY: usize = 0;
pub const CURVE_FORCE_X: usize = 1;
pub const CURVE_FORCE_Y: usize = 2;
pub const CURVE_FORCE_Z: usize = 3;
pub const CURVE_VEL_X: usize = 4;
pub const CURVE_VEL_Y: usize = 5;
pub const CURVE_VEL_Z: usize = 6;
pub const CURVE_VEL_SPEED_MOD: usize = 7;
pub const CURVE_VEL_ORB_X: usize = 8;
pub const CURVE_VEL_ORB_Y: usize = 9;
pub const CURVE_VEL_ORB_Z: usize = 10;
pub const CURVE_VEL_ORB_OFF_X: usize = 11;
pub const CURVE_VEL_ORB_OFF_Y: usize = 12;
pub const CURVE_VEL_ORB_OFF_Z: usize = 13;
pub const CURVE_VEL_RADIAL: usize = 14;
pub const CURVE_NOISE_STRENGTH_X: usize = 15;
pub const CURVE_NOISE_STRENGTH_Y: usize = 16;
pub const CURVE_NOISE_STRENGTH_Z: usize = 17;
pub const CURVE_NOISE_REMAP_X: usize = 18;
pub const CURVE_NOISE_REMAP_Y: usize = 19;
pub const CURVE_NOISE_REMAP_Z: usize = 20;
pub const CURVE_NOISE_POS_AMOUNT: usize = 21;
pub const CURVE_NOISE_ROT_AMOUNT: usize = 22;
pub const CURVE_NOISE_SIZE_AMOUNT: usize = 23;
pub const CURVE_INHERIT_VELOCITY: usize = 24;
pub const CURVE_LIMIT_SCALAR: usize = 25;
pub const CURVE_LIMIT_X: usize = 26;
pub const CURVE_LIMIT_Y: usize = 27;
pub const CURVE_LIMIT_Z: usize = 28;
pub const CURVE_LIMIT_DRAG: usize = 29;
pub const CURVE_SIZE_X: usize = 30;
pub const CURVE_SIZE_Y: usize = 31;
pub const CURVE_SIZE_Z: usize = 32;
pub const CURVE_SIZE_BY_SPEED_X: usize = 33;
pub const CURVE_SIZE_BY_SPEED_Y: usize = 34;
pub const CURVE_SIZE_BY_SPEED_Z: usize = 35;
pub const CURVE_ROT_X: usize = 36;
pub const CURVE_ROT_Y: usize = 37;
pub const CURVE_ROT_Z: usize = 38;
pub const CURVE_ROT_BY_SPEED_X: usize = 39;
pub const CURVE_ROT_BY_SPEED_Y: usize = 40;
pub const CURVE_ROT_BY_SPEED_Z: usize = 41;
pub const CURVE_SLOTS_PER_SYSTEM: usize = 42;

/// Zero-copy mirror of `UnityEngine.ParticleSystem.Particle` (176 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NativeParticle {
    pub position: [f32; 3],
    pub velocity: [f32; 3],
    pub animated_velocity: [f32; 3],
    pub inherited_velocity: [f32; 3],
    pub noise_impulse: [f32; 3],
    pub noise_sum: [f32; 3],
    pub axis_of_rotation: [f32; 3],
    pub rotation: [f32; 3],
    pub angular_velocity: [f32; 3],
    pub start_size: [f32; 3],
    pub start_color: [u8; 4],
    pub random_seed: u32,
    pub parent_random_seed: u32,
    pub lifetime: f32,
    pub start_lifetime: f32,
    pub age_percent: f32,
    pub inv_start_lifetime: f32,
    pub mesh_index: i32,
    pub emit_accumulator0: f32,
    pub emit_accumulator1: f32,
    pub flags: u32,
    pub trail_id: i32,
    pub custom_run: u32,
    pub custom_age: f32,
}

/// Mirror of `UnityEngine.Random.State` (xorshift128).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UnityRng {
    pub s0: u32,
    pub s1: u32,
    pub s2: u32,
    pub s3: u32,
}

impl UnityRng {
    #[inline]
    pub fn from_seed(seed: u32) -> Self {
        let x = seed;
        let y = x.wrapping_mul(1812433253).wrapping_add(1);
        let z = y.wrapping_mul(1812433253).wrapping_add(1);
        let w = z.wrapping_mul(1812433253).wrapping_add(1);
        Self {
            s0: x,
            s1: y,
            s2: z,
            s3: w,
        }
    }

    #[inline]
    pub fn next_value(&mut self) -> f32 {
        let t = self.s0 ^ (self.s0 << 11);
        let w = self.s3 ^ (self.s3 >> 19) ^ t ^ (t >> 8);
        self.s0 = self.s1;
        self.s1 = self.s2;
        self.s2 = self.s3;
        self.s3 = w;
        ((w & 0x007F_FFFF) as f32) * (1.0_f32 / 8388607.0_f32)
    }

    #[inline]
    pub fn next_vector(&mut self) -> [f32; 3] {
        [self.next_value(), self.next_value(), self.next_value()]
    }
}

#[inline]
pub(super) fn module_value(seed: u32, salt: u32) -> f32 {
    let mut rng = UnityRng::from_seed(seed.wrapping_add(salt));
    rng.next_value()
}

#[inline]
pub(super) fn module_vector(seed: u32, salt: u32) -> [f32; 3] {
    let mut rng = UnityRng::from_seed(seed.wrapping_add(salt));
    rng.next_vector()
}

/// Packed `UnityEngine.Keyframe` for native `AnimationCurve` evaluation.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct NativeKeyframe {
    pub time: f32,
    pub value: f32,
    pub in_tangent: f32,
    pub out_tangent: f32,
    pub in_weight: f32,
    pub out_weight: f32,
    pub weighted_mode: i32,
}

/// Packed `ParticleSystem.ModuleCurve` referencing slices in a flat `NativeKeyframe` buffer.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NativeCurve {
    pub scalar: f32,
    pub min_scalar: f32,
    pub max_offset: u32,
    pub max_count: u32,
    pub min_offset: u32,
    pub min_count: u32,
    pub mode: u8,
    pub max_pre_wrap: u8,
    pub max_post_wrap: u8,
    pub min_pre_wrap: u8,
    pub min_post_wrap: u8,
    pub _pad0: u8,
    pub _pad1: u8,
    pub _pad2: u8,
}

/// Per-step system parameters passed from managed `ParticleSystem` to native Rust.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NativeStepConfig {
    pub flags: u32,
    pub dt: f32,
    pub nt: f32,
    pub max_particles: i32,
    pub curve_base: u32,
    pub sim_space: u8,
    pub force_space: u8,
    pub velocity_space: u8,
    pub ring_mode: u8,
    pub ring_loop_start: f32,
    pub ring_loop_end: f32,
    pub gravity: [f32; 3],
    pub center: [f32; 3],
    pub emitter_velocity: [f32; 3],
    pub world_to_sim: [f32; 4],
    pub emitter_rotation: [f32; 4],
    pub limit_to_module: [f32; 4],
    pub limit_from_module: [f32; 4],
    pub limit_dampen: f32,
    pub noise_offset: [f32; 3],
    pub noise_scroll: f32,
    pub noise_frequency: f32,
    pub noise_quality: i32,
    pub noise_octave_count: i32,
    pub noise_octave_scale: f32,
    pub noise_octave_multiplier: f32,
    pub size_by_speed_range: [f32; 2],
    pub rot_by_speed_range: [f32; 2],
    pub collision_plane_count: u32,
    pub collision_flags: u32,
    pub collision_bounce: f32,
    pub collision_dampen: f32,
    pub collision_lifetime_loss: f32,
    pub collision_radius_scale: f32,
    pub collision_min_kill_speed_sq: f32,
    pub collision_max_kill_speed_sq: f32,
    pub collision_planes: [[f32; 4]; MAX_COLLISION_PLANES],
}

/// Per-particle post-kinematic collision inputs emitted by native stepping when World-3D
/// collisions run on the main thread after parallel integration.
/// Mirrored in `managed/UnityEngine/Particles/ParticleNative.cs`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NativeWorldCollisionStep {
    pub velocity: [f32; 3],
    pub speed_modifier: f32,
    pub event_size: [f32; 3],
    pub active: u32,
}

/// Descriptor for one particle system step inside a cross-system parallel simulation batch.
/// Mirrored in `managed/UnityEngine/Particles/ParticleNative.cs`.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct NativeParticleStepBatchJob {
    pub particles: *mut NativeParticle,
    pub marks: *mut u8,
    pub slot_points: *mut [f32; 3],
    pub force_random: *mut UnityRng,
    pub pre_step_ages: *mut f32,
    pub world_collide_out: *mut NativeWorldCollisionStep,
    pub count: u32,
    pub cfg_index: u32,
}

/// Request payload for stepping a batch of active particle systems in parallel across `unbound-jobs`.
/// Mirrored in `managed/UnityEngine/Particles/ParticleNative.cs`.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct NativeParticleStepBatchRequest {
    pub struct_size: u32,
    pub job_size: u32,
    pub jobs: *const NativeParticleStepBatchJob,
    pub job_count: u32,
    pub cfg_count: u32,
    pub cfgs: *const NativeStepConfig,
    pub curves: *const NativeCurve,
    pub curve_count: u32,
    pub key_count: u32,
    pub keys: *const NativeKeyframe,
    pub out_results: *mut u32,
}

/// Fixed curve slot indices inside a bounds job (`curves[curve_base + slot]`).
pub const BOUNDS_CURVE_SIZE_X: usize = 0;
pub const BOUNDS_CURVE_SIZE_Y: usize = 1;
pub const BOUNDS_CURVE_SIZE_Z: usize = 2;
pub const BOUNDS_CURVE_SIZE_BY_SPEED_X: usize = 3;
pub const BOUNDS_CURVE_SIZE_BY_SPEED_Y: usize = 4;
pub const BOUNDS_CURVE_SIZE_BY_SPEED_Z: usize = 5;
pub const BOUNDS_CURVE_NOISE_SIZE_AMOUNT: usize = 6;
pub const BOUNDS_CURVE_SLOTS_PER_JOB: usize = 7;

// Bounds job flags (`NativeParticleBoundsJob.flags`).
pub const BOUNDS_FLAG_WORLD_SPACE: u32 = 1 << 0;
pub const BOUNDS_FLAG_STORAGE_3D_SIZE: u32 = 1 << 1;
pub const BOUNDS_FLAG_HAS_NON_UNIFORM_SIZES: u32 = 1 << 2;
pub const BOUNDS_FLAG_SIZE_ENABLED: u32 = 1 << 3;
pub const BOUNDS_FLAG_SIZE_SEPARATE_AXES: u32 = 1 << 4;
pub const BOUNDS_FLAG_SIZE_BY_SPEED_ENABLED: u32 = 1 << 5;
pub const BOUNDS_FLAG_SIZE_BY_SPEED_SEPARATE_AXES: u32 = 1 << 6;
pub const BOUNDS_FLAG_NOISE_ENABLED: u32 = 1 << 7;
pub const BOUNDS_FLAG_HIERARCHY_LOCAL_ALIGNED: u32 = 1 << 8;
pub const BOUNDS_FLAG_SPEED_WORLD_TRANSFORM: u32 = 1 << 9;
pub const BOUNDS_FLAG_COMPUTE_CULLING: u32 = 1 << 10;

/// Per-system culling + world bounds job mirroring `NativeParticleBoundsJob` in
/// `managed/UnityEngine/Particles/ParticleNative.cs`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct NativeParticleBoundsJob {
    pub particles: *const NativeParticle,
    pub count: u32,
    pub flags: u32,
    pub curve_base: u32,
    pub _pad0: u32,
    pub to_world: [f32; 16],
    pub linear_scale: [f32; 3],
    pub reach: f32,
    pub emitter: [f32; 3],
    pub speed_reach: f32,
    pub size_by_speed_range: [f32; 2],
    pub max_scale: f32,
    pub half_max_scale: f32,
}

/// Output culling + world bounds for one particle system.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NativeParticleBoundsResult {
    pub cull_center: [f32; 3],
    pub has_cull: u32,
    pub cull_size: [f32; 3],
    pub has_world: u32,
    pub world_center: [f32; 3],
    pub _pad0: u32,
    pub world_size: [f32; 3],
    pub _pad1: u32,
}

/// Parallel bounds batch request mirroring `NativeParticleBoundsBatchRequest` in
/// `managed/UnityEngine/Particles/ParticleNative.cs`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct NativeParticleBoundsBatchRequest {
    pub struct_size: u32,
    pub job_size: u32,
    pub jobs: *const NativeParticleBoundsJob,
    pub job_count: u32,
    pub curve_count: u32,
    pub curves: *const NativeCurve,
    pub keys: *const NativeKeyframe,
    pub key_count: u32,
    pub _pad0: u32,
    pub out_results: *mut NativeParticleBoundsResult,
}

/// C API table for native particle simulation (`WorldApi.particle_api`).
#[repr(C)]
pub struct ParticleApi {
    pub version: u32,
    pub particle_size: u32,
    pub step_config_size: u32,
    pub curve_size: u32,
    pub keyframe_size: u32,
    pub noise_field: extern "C" fn(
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
    ),
    pub step_particles: extern "C" fn(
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
    ) -> u32,
    pub mesh_api: extern "C" fn() -> *const ParticleMeshApi,
    pub step_particles_batch: extern "C" fn(request: *const NativeParticleStepBatchRequest) -> u32,
    pub compute_bounds_batch:
        extern "C" fn(request: *const NativeParticleBoundsBatchRequest) -> u32,
}
