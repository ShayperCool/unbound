//! Constants and `#[repr(C)]` FFI structs for native particle mesh builders.

use crate::particles::{NativeCurve, NativeKeyframe, NativeParticle};

/// Version of [`ParticleMeshApi`]; both Rust and managed sides verify this before installing.
pub const PARTICLE_MESH_API_VERSION: u32 = 2;

// Particle flag bit for explicit per-particle mesh index (`ParticleTypes.cs`).
pub(super) const FLAG_MESH_INDEX_SET: u32 = 1;

// Build config bitflags (`NativeParticleBuildConfig.flags`).
pub const BUILD_FLAG_MEASURED: u32 = 1 << 0;
pub const BUILD_FLAG_LINEAR: u32 = 1 << 1;
pub const BUILD_FLAG_BAKING: u32 = 1 << 2;
pub const BUILD_FLAG_HIERARCHY_LOCAL: u32 = 1 << 3;
pub const BUILD_FLAG_FREEFORM_STRETCH: u32 = 1 << 4;
pub const BUILD_FLAG_ROTATE_WITH_STRETCH: u32 = 1 << 5;
pub const BUILD_FLAG_STORAGE_3D_SIZE: u32 = 1 << 6;
pub const BUILD_FLAG_HAS_NON_UNIFORM_SIZES: u32 = 1 << 7;
pub const BUILD_FLAG_HAS_3D_ROTATIONS: u32 = 1 << 8;
pub const BUILD_FLAG_SIZE_ENABLED: u32 = 1 << 9;
pub const BUILD_FLAG_SIZE_SEPARATE_AXES: u32 = 1 << 10;
pub const BUILD_FLAG_SIZE_BY_SPEED_ENABLED: u32 = 1 << 11;
pub const BUILD_FLAG_SIZE_BY_SPEED_SEPARATE_AXES: u32 = 1 << 12;
pub const BUILD_FLAG_NOISE_ENABLED: u32 = 1 << 13;
pub const BUILD_FLAG_COLOR_ENABLED: u32 = 1 << 14;
pub const BUILD_FLAG_COLOR_BY_SPEED_ENABLED: u32 = 1 << 15;
pub const BUILD_FLAG_SHEET_ENABLED: u32 = 1 << 16;
pub const BUILD_FLAG_CUSTOM_START_RUN: u32 = 1 << 17;
pub const BUILD_FLAG_STREAM_NORMALS: u32 = 1 << 18;
pub const BUILD_FLAG_STREAM_TANGENTS: u32 = 1 << 19;
pub const BUILD_FLAG_STREAM_COLORS: u32 = 1 << 20;
pub const BUILD_FLAG_FAST_DEFAULT_UV: u32 = 1 << 21;
pub const BUILD_FLAG_NEED_NEXT_UV: u32 = 1 << 22;
pub const BUILD_FLAG_NEED_CUSTOM1: u32 = 1 << 23;
pub const BUILD_FLAG_NEED_CUSTOM2: u32 = 1 << 24;
pub const BUILD_FLAG_MESH_UV1: u32 = 1 << 25;
pub const BUILD_FLAG_WRITE_BAKE_META: u32 = 1 << 26;

// Trail build config bitflags (`NativeTrailBuildConfig.flags`).
pub const TRAIL_FLAG_MEASURED: u32 = 1 << 0;
pub const TRAIL_FLAG_LINEAR: u32 = 1 << 1;
pub const TRAIL_FLAG_WORLD_SPACE: u32 = 1 << 2;
pub const TRAIL_FLAG_SIM_WORLD: u32 = 1 << 3;
pub const TRAIL_FLAG_SIZE_AFFECTS_WIDTH: u32 = 1 << 4;
pub const TRAIL_FLAG_STREAM_NORMALS: u32 = 1 << 5;
pub const TRAIL_FLAG_STREAM_TANGENTS: u32 = 1 << 6;
pub const TRAIL_FLAG_STREAM_COLORS: u32 = 1 << 7;
pub const TRAIL_FLAG_FAST_DEFAULT_UV: u32 = 1 << 8;

// Per-trail input bitflags (`NativeTrailInput.flags`).
pub const TRAIL_INPUT_RIBBON: u32 = 1 << 0;
pub const TRAIL_INPUT_ORPHAN: u32 = 1 << 1;

// Render mode enum values (`ParticleSystemRenderMode`).
pub const RENDER_MODE_BILLBOARD: u8 = 0;
pub const RENDER_MODE_STRETCH: u8 = 1;
pub const RENDER_MODE_HORIZONTAL: u8 = 2;
pub const RENDER_MODE_VERTICAL: u8 = 3;
pub const RENDER_MODE_MESH: u8 = 4;

// Sort mode enum values (`ParticleSystemSortMode`).
pub const SORT_MODE_NONE: u8 = 0;
pub const SORT_MODE_DISTANCE: u8 = 1;
pub const SORT_MODE_OLDEST_IN_FRONT: u8 = 2;
pub const SORT_MODE_YOUNGEST_IN_FRONT: u8 = 3;
pub const SORT_MODE_DEPTH: u8 = 4;
pub const SORT_MODE_DISTANCE_REVERSE: u8 = 5;
pub const SORT_MODE_DEPTH_REVERSE: u8 = 6;

// Alignment enum values (`ParticleSystemRenderSpace`).
pub const ALIGN_VIEW: u8 = 0;
pub const ALIGN_WORLD: u8 = 1;
pub const ALIGN_LOCAL: u8 = 2;
pub const ALIGN_FACING: u8 = 3;
pub const ALIGN_VELOCITY: u8 = 4;

// Texture sheet enums.
pub const SHEET_MODE_GRID: u8 = 0;
pub const SHEET_MODE_SPRITES: u8 = 1;
pub const SHEET_ANIM_WHOLE_SHEET: u8 = 0;
pub const SHEET_ANIM_SINGLE_ROW: u8 = 1;
pub const SHEET_TIME_LIFETIME: u8 = 0;
pub const SHEET_TIME_SPEED: u8 = 1;
pub const SHEET_TIME_FPS: u8 = 2;
pub const SHEET_ROW_CUSTOM: u8 = 0;
pub const SHEET_ROW_RANDOM: u8 = 1;
pub const SHEET_ROW_MESH_INDEX: u8 = 2;

// Custom data modes (`ParticleSystemCustomDataMode`).
pub const CUSTOM_MODE_DISABLED: u8 = 0;
pub const CUSTOM_MODE_VECTOR: u8 = 1;
pub const CUSTOM_MODE_COLOR: u8 = 2;

// Gradient modes (`ParticleSystemGradientMode` & `GradientMode`).
pub const GRADIENT_MODE_COLOR: u8 = 0;
pub const GRADIENT_MODE_GRADIENT: u8 = 1;
pub const GRADIENT_MODE_TWO_COLORS: u8 = 2;
pub const GRADIENT_MODE_TWO_GRADIENTS: u8 = 3;
pub const GRADIENT_MODE_RANDOM_COLOR: u8 = 4;

pub const GRAD_INTERP_BLEND: u8 = 0;
pub const GRAD_INTERP_FIXED: u8 = 1;
pub const GRAD_INTERP_PERCEPTUAL: u8 = 2;

// Trail texture modes (`ParticleSystemTrailTextureMode`).
pub const TRAIL_TEX_STRETCH: u8 = 0;
pub const TRAIL_TEX_TILE: u8 = 1;
pub const TRAIL_TEX_DISTRIBUTE_PER_SEGMENT: u8 = 2;
pub const TRAIL_TEX_REPEAT_PER_SEGMENT: u8 = 3;

// Curve slot indices for mesh building (`MESH_CURVE_SLOTS = 17`).
pub const MESH_CURVE_SIZE_X: usize = 0;
pub const MESH_CURVE_SIZE_Y: usize = 1;
pub const MESH_CURVE_SIZE_Z: usize = 2;
pub const MESH_CURVE_SIZE_BY_SPEED_X: usize = 3;
pub const MESH_CURVE_SIZE_BY_SPEED_Y: usize = 4;
pub const MESH_CURVE_SIZE_BY_SPEED_Z: usize = 5;
pub const MESH_CURVE_NOISE_SIZE_AMOUNT: usize = 6;
pub const MESH_CURVE_SHEET_FRAME: usize = 7;
pub const MESH_CURVE_SHEET_START_FRAME: usize = 8;
pub const MESH_CURVE_CUSTOM1_BASE: usize = 9; // 9..13
pub const MESH_CURVE_CUSTOM2_BASE: usize = 13; // 13..17
pub const MESH_CURVE_SLOTS: usize = 17;

// Gradient slot indices for mesh building (`MESH_GRADIENT_SLOTS = 4`).
pub const MESH_GRAD_COLOR_OVER_LIFETIME: usize = 0;
pub const MESH_GRAD_COLOR_BY_SPEED: usize = 1;
pub const MESH_GRAD_CUSTOM1_COLOR: usize = 2;
pub const MESH_GRAD_CUSTOM2_COLOR: usize = 3;
pub const MESH_GRADIENT_SLOTS: usize = 4;

// Vertex stream enum IDs (`ParticleSystemVertexStream` in `Enums.Generated.cs`).
pub(super) const STREAM_POSITION: u8 = 0;
pub(super) const STREAM_NORMAL: u8 = 1;
pub(super) const STREAM_TANGENT: u8 = 2;
pub(super) const STREAM_COLOR: u8 = 3;
pub(super) const STREAM_UV: u8 = 4;
pub(super) const STREAM_UV2: u8 = 5;
pub(super) const STREAM_UV3: u8 = 6;
pub(super) const STREAM_UV4: u8 = 7;
pub(super) const STREAM_ANIM_BLEND: u8 = 8;
pub(super) const STREAM_ANIM_FRAME: u8 = 9;
pub(super) const STREAM_CENTER: u8 = 10;
pub(super) const STREAM_VERTEX_ID: u8 = 11;
pub(super) const STREAM_SIZE_X: u8 = 12;
pub(super) const STREAM_SIZE_XY: u8 = 13;
pub(super) const STREAM_SIZE_XYZ: u8 = 14;
pub(super) const STREAM_ROTATION: u8 = 15;
pub(super) const STREAM_ROTATION_3D: u8 = 16;
pub(super) const STREAM_ROTATION_SPEED: u8 = 17;
pub(super) const STREAM_ROTATION_SPEED_3D: u8 = 18;
pub(super) const STREAM_VELOCITY: u8 = 19;
pub(super) const STREAM_SPEED: u8 = 20;
pub(super) const STREAM_AGE_PERCENT: u8 = 21;
pub(super) const STREAM_INV_START_LIFETIME: u8 = 22;
pub(super) const STREAM_STABLE_RANDOM_X: u8 = 23;
pub(super) const STREAM_VARYING_RANDOM_X: u8 = 27;
pub(super) const STREAM_VARYING_RANDOM_XYZW: u8 = 30;
pub(super) const STREAM_CUSTOM1_X: u8 = 31;
pub(super) const STREAM_CUSTOM1_XYZW: u8 = 34;
pub(super) const STREAM_CUSTOM2_X: u8 = 35;
pub(super) const STREAM_CUSTOM2_XYZW: u8 = 38;
pub(super) const STREAM_NOISE_SUM_X: u8 = 39;
pub(super) const STREAM_NOISE_SUM_XY: u8 = 40;
pub(super) const STREAM_NOISE_SUM_XYZ: u8 = 41;
pub(super) const STREAM_NOISE_IMPULSE_X: u8 = 42;
pub(super) const STREAM_NOISE_IMPULSE_XY: u8 = 43;
pub(super) const STREAM_NOISE_IMPULSE_XYZ: u8 = 44;
pub(super) const STREAM_MESH_INDEX: u8 = 45;
pub(super) const STREAM_PARTICLE_INDEX: u8 = 46;
pub(super) const STREAM_COLOR_PACKED_TWO_FLOATS: u8 = 47;
pub(super) const STREAM_MESH_AXIS_OF_ROTATION: u8 = 48;
pub(super) const STREAM_NEXT_TRAIL_CENTER: u8 = 49;
pub(super) const STREAM_PREV_TRAIL_CENTER: u8 = 50;
pub(super) const STREAM_PERCENTAGE_ALONG_TRAIL: u8 = 51;
pub(super) const STREAM_TRAIL_WIDTH: u8 = 52;

// Module random salts matching Unity 6000.0.71f1 (`tests/projects/particlerandom`, `particlerender`,
// `particletrailsbake`, `particlestreams`).
pub(super) const SIZE_OVER_LIFETIME_SALT: u32 = 2368504881;
pub(super) const SIZE_BY_SPEED_SALT: u32 = 4085612399;
pub(super) const NOISE_SIZE_SALT: u32 = 0x3868_3aaf;
pub(super) const COLOR_OVER_LIFETIME_SALT: u32 = 1494990940;
pub(super) const COLOR_BY_SPEED_SALT: u32 = 1089181156;
pub(super) const MESH_INDEX_SALT: u32 = 3159510623;
pub(super) const MESH_FLIP_SALT: u32 = 0xee4f_2bc1;
pub(super) const BILLBOARD_FLIP_U_SALT: u32 = 0x294f_b5c7;
pub(super) const BILLBOARD_FLIP_V_SALT: u32 = 0x00d4_cb82;
pub(super) const SHEET_FRAME_SALT: u32 = 326370691;
pub(super) const SHEET_START_FRAME_SALT: u32 = 1454627760;
pub(super) const SHEET_ROW_SALT: u32 = 2941263940;
pub(super) const STREAM_RANDOM_SALT: u32 = 0x3fb0_9a55;
pub(super) const CUSTOM_COLOR_SALT_BASE: u32 = 1940387770;
pub(super) const CUSTOM_VECTOR_SALT_BASE: u32 = 1940387771;

// Unmeasured fallback salts (`ParticleRandom` in `MinMaxCurve.cs`).
pub(super) const UNMEASURED_FLIP_U: u32 = 21;
pub(super) const UNMEASURED_FLIP_V: u32 = 22;
pub(super) const UNMEASURED_FLIP_W: u32 = 23;

pub(super) const RAD_TO_DEG: f32 = 180.0_f32 / std::f32::consts::PI;
pub(super) const DEG_TO_RAD: f32 = std::f32::consts::PI / 180.0_f32;
pub(super) const INV_SQRT2: f32 = 0.70710678_f32;
pub(super) const HALF_PI: f32 = std::f32::consts::PI * 0.5_f32;
pub(super) const KEY_STEPS: f32 = 65535.0_f32;
pub(super) const MIN_KEY_SPAN: f32 = 1e-6_f32;

// Parallel thresholds (keeps small systems strictly single-threaded with zero pool overhead).
pub(super) const PARALLEL_QUAD_THRESHOLD: usize = 2048;
pub(super) const QUAD_CHUNK_SIZE: usize = 256;
pub(super) const PARALLEL_MESH_VERTEX_THRESHOLD: usize = 8192;
pub(super) const MESH_VERTICES_PER_CHUNK: usize = 1024;
pub(super) const PARALLEL_TRAIL_MIN_TRAILS: usize = 16;
pub(super) const PARALLEL_TRAIL_MIN_VERTS: usize = 2048;
pub(super) const TRAIL_CHUNK_SIZE: usize = 16;

// Measured byte-to-linear LUT (`ParticleSystemRenderer.Streams.cs`, `tests/projects/particlestreams`).
pub(super) const LINEAR_PARTICLE_COLORS: [u8; 256] = [
    0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 2, 2, 2, 2, 2, 2, 2, 2, 3, 3, 3, 3, 3, 4,
    4, 4, 4, 4, 5, 5, 5, 5, 5, 6, 6, 6, 6, 7, 7, 7, 8, 8, 8, 8, 9, 9, 9, 10, 10, 10, 11, 11, 12,
    12, 12, 13, 13, 14, 14, 14, 15, 15, 16, 16, 17, 17, 17, 18, 18, 19, 19, 20, 21, 21, 22, 22, 23,
    23, 24, 24, 25, 26, 26, 27, 27, 28, 29, 29, 30, 30, 31, 32, 32, 33, 34, 34, 35, 36, 37, 37, 38,
    39, 40, 40, 41, 42, 43, 44, 45, 45, 46, 47, 48, 49, 50, 51, 52, 53, 53, 54, 55, 56, 57, 58, 59,
    60, 61, 62, 63, 64, 65, 66, 67, 68, 69, 70, 71, 72, 73, 75, 76, 77, 78, 79, 80, 82, 83, 84, 85,
    86, 88, 89, 90, 91, 93, 94, 95, 97, 98, 99, 101, 102, 103, 105, 106, 107, 109, 110, 111, 113,
    114, 116, 117, 118, 120, 121, 123, 124, 125, 127, 128, 130, 131, 133, 134, 136, 137, 139, 141,
    142, 144, 145, 147, 149, 150, 152, 154, 156, 157, 159, 161, 163, 164, 166, 168, 170, 171, 173,
    175, 177, 179, 181, 183, 184, 186, 188, 190, 192, 194, 196, 198, 200, 202, 204, 206, 208, 210,
    212, 214, 216, 218, 220, 222, 224, 227, 229, 231, 233, 235, 237, 239, 242, 244, 246, 248, 250,
    253, 255,
];

pub(super) const QUAD_CORNER_UVS: [[f32; 2]; 4] = [[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]];

// ---------------------------------------------------------------------------
// FFI structs
// ---------------------------------------------------------------------------

/// Mirror of `UnityEngine.GradientColorKey` (20 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NativeGradientColorKey {
    pub color: [f32; 4],
    pub time: f32,
}

/// Mirror of `UnityEngine.GradientAlphaKey` (8 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NativeGradientAlphaKey {
    pub alpha: f32,
    pub time: f32,
}

/// Packed `ParticleSystem.MinMaxGradient` referencing slices in flat color/alpha key arrays (72 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NativeGradient {
    pub color_min: [f32; 4],
    pub color_max: [f32; 4],
    pub max_color_offset: u32,
    pub max_color_count: u32,
    pub max_alpha_offset: u32,
    pub max_alpha_count: u32,
    pub min_color_offset: u32,
    pub min_color_count: u32,
    pub min_alpha_offset: u32,
    pub min_alpha_count: u32,
    pub mode: u8,
    pub max_grad_mode: u8,
    pub min_grad_mode: u8,
    pub max_linear: u8,
    pub min_linear: u8,
    pub _pad: [u8; 3],
}

/// Camera view parameters for particle and trail geometry (80 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NativeParticleView {
    pub position: [f32; 3],
    pub orthographic: u32,
    pub right: [f32; 3],
    pub orthographic_size: f32,
    pub up: [f32; 3],
    pub tan_half_fov: f32,
    pub forward: [f32; 3],
    pub aspect: f32,
    pub velocity: [f32; 3],
    pub _pad: u32,
}

/// Full configuration for `build_quads` and `build_meshes`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NativeParticleBuildConfig {
    pub flags: u32,
    pub render_mode: u8,
    pub sort_mode: u8,
    pub alignment: u8,
    pub sheet_mode: u8,
    pub sheet_anim_type: u8,
    pub sheet_time_mode: u8,
    pub sheet_row_mode: u8,
    pub custom1_mode: u8,
    pub custom2_mode: u8,
    pub custom1_comp_count: u8,
    pub custom2_comp_count: u8,
    pub stream_count: u8,
    pub uv_channel_count: u8,
    pub sheet_uv_channel_mask: u8,
    pub _pad0: [u8; 2],
    pub to_world: [f32; 16],
    pub local_frame: [f32; 16],
    pub emitter_scale: [f32; 3],
    pub min_particle_size: f32,
    pub system_rotation: [f32; 4],
    pub output_rotation: [f32; 4],
    pub pivot: [f32; 3],
    pub max_particle_size: f32,
    pub flip: [f32; 3],
    pub length_scale: f32,
    pub velocity_scale: f32,
    pub camera_velocity_scale: f32,
    pub normal_direction: f32,
    pub renderer_mesh_count: i32,
    pub size_by_speed_range: [f32; 2],
    pub color_by_speed_range: [f32; 2],
    pub sheet_speed_range: [f32; 2],
    pub sheet_tiles_x: i32,
    pub sheet_tiles_y: i32,
    pub sheet_cycle_count: i32,
    pub sheet_row_index: i32,
    pub sheet_fps: f32,
    pub custom_run: u32,
    pub view: NativeParticleView,
}

/// Caller-provided pinned vertex/index/metadata output pointers.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct NativeParticleMeshOutputs {
    pub positions: *mut [f32; 3],
    pub normals: *mut [f32; 3],
    pub tangents: *mut [f32; 4],
    pub colors: *mut [u8; 4],
    pub uvs: [*mut [f32; 4]; 8],
    pub indices: *mut i32,
    pub vertex_capacity: u32,
    pub index_capacity: u32,
    pub particle_first: *mut i32,
    pub particle_first_index: *mut i32,
    pub particle_centres: *mut [f32; 3],
    pub particle_transforms: *mut [f32; 16],
    pub particle_capacity: u32,
    pub _pad: u32,
}

/// Summary returned by native particle/trail mesh builds (32 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NativeParticleMeshResult {
    pub vertex_count: u32,
    pub index_count: u32,
    pub particle_count: u32,
    pub last_vertex_finite: u32,
    pub center: [f32; 3],
    pub _pad: u32,
}

/// Source mesh descriptor for `build_meshes` (pinned per-mesh arrays).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct NativeSourceMesh {
    pub vertices: *const [f32; 3],
    pub normals: *const [f32; 3],
    pub tangents: *const [f32; 4],
    pub colors: *const [u8; 4],
    pub uvs: [*const [f32; 4]; 4],
    pub uv_lens: [u32; 4],
    pub indices: *const i32,
    pub vertex_count: u32,
    pub normal_count: u32,
    pub tangent_count: u32,
    pub color_count: u32,
    pub index_count: u32,
    pub bounds_size: [f32; 3],
}

/// One trail or ribbon input descriptor referencing flat pinned point/time/width/color buffers.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NativeTrailInput {
    pub head: [f32; 3],
    pub width: f32,
    pub color: [u8; 4],
    pub lifetime: f32,
    pub head_time: f32,
    pub width_random: f32,
    pub color_random: f32,
    pub point_offset: u32,
    pub point_count: u32,
    pub ribbon_offset: u32,
    pub flags: u32,
}

/// Configuration for `build_trails`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NativeTrailBuildConfig {
    pub flags: u32,
    pub texture_mode: u8,
    pub stream_count: u8,
    pub uv_channel_count: u8,
    pub _pad0: u8,
    pub to_world: [f32; 16],
    pub trail_time: f64,
    pub uniform_scale: f32,
    pub maximum_size: f32,
    pub texture_scale_x: f32,
    pub _pad1: u32,
    pub view: NativeParticleView,
    pub width_over_trail: NativeCurve,
    pub color_over_trail: NativeGradient,
}

/// C API table for native particle sorting, quad/mesh builders, and trail builders.
#[repr(C)]
pub struct ParticleMeshApi {
    pub version: u32,
    pub build_config_size: u32,
    pub outputs_size: u32,
    pub result_size: u32,
    pub gradient_size: u32,
    pub source_mesh_size: u32,
    pub trail_config_size: u32,
    pub trail_input_size: u32,
    pub sort_particles: extern "C" fn(
        particles: *const NativeParticle,
        count: u32,
        sort_mode: u8,
        to_world: *const f32,
        view: *const NativeParticleView,
        out_order: *mut i32,
        out_order_cap: u32,
    ) -> u32,
    pub build_quads: extern "C" fn(
        particles: *const NativeParticle,
        count: u32,
        config: *const NativeParticleBuildConfig,
        curves: *const NativeCurve,
        curve_count: u32,
        keys: *const NativeKeyframe,
        key_count: u32,
        gradients: *const NativeGradient,
        gradient_count: u32,
        color_keys: *const NativeGradientColorKey,
        color_key_count: u32,
        alpha_keys: *const NativeGradientAlphaKey,
        alpha_key_count: u32,
        sprite_rects: *const [f32; 4],
        sprite_rect_count: u32,
        streams: *const u8,
        custom1: *const [f32; 4],
        custom1_len: u32,
        custom2: *const [f32; 4],
        custom2_len: u32,
        outputs: *const NativeParticleMeshOutputs,
        out_result: *mut NativeParticleMeshResult,
    ) -> u32,
    pub build_meshes: extern "C" fn(
        particles: *const NativeParticle,
        count: u32,
        config: *const NativeParticleBuildConfig,
        curves: *const NativeCurve,
        curve_count: u32,
        keys: *const NativeKeyframe,
        key_count: u32,
        gradients: *const NativeGradient,
        gradient_count: u32,
        color_keys: *const NativeGradientColorKey,
        color_key_count: u32,
        alpha_keys: *const NativeGradientAlphaKey,
        alpha_key_count: u32,
        sprite_rects: *const [f32; 4],
        sprite_rect_count: u32,
        streams: *const u8,
        custom1: *const [f32; 4],
        custom1_len: u32,
        custom2: *const [f32; 4],
        custom2_len: u32,
        source_meshes: *const NativeSourceMesh,
        source_mesh_count: u32,
        outputs: *const NativeParticleMeshOutputs,
        out_result: *mut NativeParticleMeshResult,
    ) -> u32,
    pub build_trails: extern "C" fn(
        trails: *const NativeTrailInput,
        trail_count: u32,
        points: *const [f32; 3],
        point_count: u32,
        times: *const f32,
        time_count: u32,
        ribbon_widths: *const f32,
        ribbon_colors: *const [u8; 4],
        ribbon_elem_count: u32,
        config: *const NativeTrailBuildConfig,
        keys: *const NativeKeyframe,
        key_count: u32,
        color_keys: *const NativeGradientColorKey,
        color_key_count: u32,
        alpha_keys: *const NativeGradientAlphaKey,
        alpha_key_count: u32,
        streams: *const u8,
        outputs: *const NativeParticleMeshOutputs,
        out_result: *mut NativeParticleMeshResult,
    ) -> u32,
    // Version 2: Retained native staging mesh buffers avoiding C# array round-trips.
    pub buffer_create: extern "C" fn() -> u64,
    pub buffer_destroy: extern "C" fn(id: u64),
    pub build_quads_native: extern "C" fn(
        buffer_id: u64,
        needed_verts: u32,
        needed_indices: u32,
        uv_channel_mask: u8,
        particles: *const NativeParticle,
        count: u32,
        config: *const NativeParticleBuildConfig,
        curves: *const NativeCurve,
        curve_count: u32,
        keys: *const NativeKeyframe,
        key_count: u32,
        gradients: *const NativeGradient,
        gradient_count: u32,
        color_keys: *const NativeGradientColorKey,
        color_key_count: u32,
        alpha_keys: *const NativeGradientAlphaKey,
        alpha_key_count: u32,
        sprite_rects: *const [f32; 4],
        sprite_rect_count: u32,
        streams: *const u8,
        custom1: *const [f32; 4],
        custom1_len: u32,
        custom2: *const [f32; 4],
        custom2_len: u32,
        out_result: *mut NativeParticleMeshResult,
    ) -> u32,
    pub build_meshes_native: extern "C" fn(
        buffer_id: u64,
        needed_verts: u32,
        needed_indices: u32,
        uv_channel_mask: u8,
        particles: *const NativeParticle,
        count: u32,
        config: *const NativeParticleBuildConfig,
        curves: *const NativeCurve,
        curve_count: u32,
        keys: *const NativeKeyframe,
        key_count: u32,
        gradients: *const NativeGradient,
        gradient_count: u32,
        color_keys: *const NativeGradientColorKey,
        color_key_count: u32,
        alpha_keys: *const NativeGradientAlphaKey,
        alpha_key_count: u32,
        sprite_rects: *const [f32; 4],
        sprite_rect_count: u32,
        streams: *const u8,
        custom1: *const [f32; 4],
        custom1_len: u32,
        custom2: *const [f32; 4],
        custom2_len: u32,
        source_meshes: *const NativeSourceMesh,
        source_mesh_count: u32,
        out_result: *mut NativeParticleMeshResult,
    ) -> u32,
    pub build_trails_native: extern "C" fn(
        buffer_id: u64,
        needed_verts: u32,
        needed_indices: u32,
        uv_channel_mask: u8,
        trails: *const NativeTrailInput,
        trail_count: u32,
        points: *const [f32; 3],
        point_count: u32,
        times: *const f32,
        time_count: u32,
        ribbon_widths: *const f32,
        ribbon_colors: *const [u8; 4],
        ribbon_elem_count: u32,
        config: *const NativeTrailBuildConfig,
        keys: *const NativeKeyframe,
        key_count: u32,
        color_keys: *const NativeGradientColorKey,
        color_key_count: u32,
        alpha_keys: *const NativeGradientAlphaKey,
        alpha_key_count: u32,
        streams: *const u8,
        out_result: *mut NativeParticleMeshResult,
    ) -> u32,
    pub reset_buffers: extern "C" fn(),
}
