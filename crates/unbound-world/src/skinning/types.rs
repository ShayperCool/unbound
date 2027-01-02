use crate::hierarchy::TransformHierarchyHeader;

/// Version of [`SkinningApi`]; both Rust and managed sides verify this before installing.
pub const SKINNING_API_VERSION: u32 = 5;

/// Flags for [`SkinningApi::recalculate_normals_submesh`].
pub const RECALC_NORMALS_FLAG_CLEAR: u32 = 1 << 0;
pub const RECALC_NORMALS_FLAG_NORMALIZE: u32 = 1 << 1;
pub const RECALC_NORMALS_FLAG_FORCE_SINGLE_THREAD: u32 = 1 << 2;

/// Vertex chunk size sized to keep positions + normals + tangents (~20 KiB) resident in L1d cache.
pub(super) const CHUNK_VERTS: usize = 512;

/// Minimum vertex count before a single mesh fans out onto the `unbound-jobs` Rayon pool.
/// Small/typical character meshes (< 4,096 verts) run single-threaded AVX2/SIMD in tens of
/// microseconds without thread-pool wakeup overhead; larger meshes (>= 4,096 verts) fan out across
/// `unbound-jobs` in 512-vertex L1-resident chunks.
pub const PARALLEL_VERTEX_THRESHOLD: usize = 4096;

/// Minimum total vertex count across multiple jobs before `skin_batch` fans out onto Rayon.
pub(super) const BATCH_PARALLEL_VERTEX_THRESHOLD: usize = 2048;

/// Flags for [`NativeSkinJob::flags`].
pub const SKIN_FLAG_IS_SKINNED: u32 = 1 << 0;
pub const SKIN_FLAG_VARIABLE_WEIGHTS: u32 = 1 << 1;
pub const SKIN_FLAG_SAME_NORMAL_MAT: u32 = 1 << 2;
pub const SKIN_FLAG_COMPUTE_BOUNDS: u32 = 1 << 3;
pub const SKIN_FLAG_FORCE_SINGLE_THREAD: u32 = 1 << 4;
pub const SKIN_FLAG_CLAMP_BLEND_WEIGHTS: u32 = 1 << 5;

/// Flags for [`NativeSkinSourceDesc::flags`].
pub const SKIN_SOURCE_FLAG_VARIABLE_WEIGHTS: u32 = 1 << 0;

/// Fixed 4-bone influence matching `UnityEngine.BoneWeight` (32 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NativeBoneWeight {
    pub weight0: f32,
    pub weight1: f32,
    pub weight2: f32,
    pub weight3: f32,
    pub bone_index0: i32,
    pub bone_index1: i32,
    pub bone_index2: i32,
    pub bone_index3: i32,
}

/// Variable bone influence matching `UnityEngine.BoneWeight1` (8 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NativeBoneWeight1 {
    pub weight: f32,
    pub bone_index: i32,
}

/// Direct bone reference into `TransformWorld` (`header == null` denotes a missing/destroyed bone).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct NativeBoneTransform {
    pub header: *mut TransformHierarchyHeader,
    pub slot: u32,
    pub _pad: u32,
}

/// One transform-based bone-matrix assembly job for parallel batch dispatch.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct NativeBoneAssemblyJob {
    pub bones: *const NativeBoneTransform,
    pub bindposes: *const [f32; 16],
    pub out_matrices: *mut [f32; 16],
    pub out_normal_matrices: *mut [f32; 16],
    pub out_fallback: *mut [f32; 16],
    pub out_normal_fallback: *mut [f32; 16],
    pub renderer_transform: NativeBoneTransform,
    pub renderer_to_world: [f32; 16],
    pub to_root: [f32; 16],
    pub normal_to_root: [f32; 16],
    pub bone_count: u32,
    pub flags: u32,
}

/// Flags for [`NativeBoneAssemblyJob::flags`].
pub const BONE_ASSEMBLY_FLAG_ROOTED: u32 = 1 << 0;
pub const BONE_ASSEMBLY_FLAG_RESOLVE_RENDERER: u32 = 1 << 1;

// SAFETY: Every pointer inside `NativeBoneAssemblyJob` is pinned by the caller for the synchronous
// duration of `assemble_bone_matrices_batch`, and each job writes disjoint output slices.
unsafe impl Send for NativeBoneAssemblyJob {}
unsafe impl Sync for NativeBoneAssemblyJob {}

/// One resolved active blend-shape contribution (single frame or linear interpolation of two).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct NativeBlendShapeTerm {
    pub verts_a: *const [f32; 3],
    pub verts_a_len: u32,
    pub _pad0: u32,
    pub verts_b: *const [f32; 3],
    pub verts_b_len: u32,
    pub _pad1: u32,
    pub norms_a: *const [f32; 3],
    pub norms_a_len: u32,
    pub _pad2: u32,
    pub norms_b: *const [f32; 3],
    pub norms_b_len: u32,
    pub _pad3: u32,
    pub tans_a: *const [f32; 3],
    pub tans_a_len: u32,
    pub _pad4: u32,
    pub tans_b: *const [f32; 3],
    pub tans_b_len: u32,
    pub _pad5: u32,
    pub weight_a: f32,
    pub weight_b: f32,
}

/// Min/max AABB output from skinning, blend-shape evaluation, or vertex transformation.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NativeSkinBounds {
    pub min: [f32; 3],
    pub max: [f32; 3],
}

/// Complete self-contained deformation job (blend shapes and/or bone skinning) for one mesh.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct NativeSkinJob {
    pub vertex_count: u32,
    pub flags: u32,
    pub max_bones: u32,
    pub bone_count: u32,

    pub src_positions: *const [f32; 3],
    pub dst_positions: *mut [f32; 3],
    pub src_normals: *const [f32; 3],
    pub dst_normals: *mut [f32; 3],
    pub src_tangents: *const [f32; 4],
    pub dst_tangents: *mut [f32; 4],

    pub fixed_weights: *const NativeBoneWeight,

    pub var_counts: *const u8,
    pub var_counts_len: u32,
    pub var_influences_len: u32,
    pub var_offsets: *const i32,
    pub var_influences: *const NativeBoneWeight1,

    pub matrices: *const [f32; 16],
    pub normal_matrices: *const [f32; 16],
    pub fallback: [f32; 16],
    pub normal_fallback: [f32; 16],

    pub blend_terms: *const NativeBlendShapeTerm,
    pub blend_term_count: u32,
    pub _pad: u32,

    pub out_bounds: *mut NativeSkinBounds,
}

// SAFETY: Every pointer inside `NativeSkinJob` is pinned by the caller for the synchronous
// duration of `skin_mesh` / `skin_batch`, and disjoint chunks/jobs write disjoint output slices.
unsafe impl Send for NativeSkinJob {}
unsafe impl Sync for NativeSkinJob {}

/// One blend-shape frame uploaded into a retained native skin source mesh.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct NativeSkinSourceBlendFrame {
    pub weight: f32,
    pub verts_len: u32,
    pub norms_len: u32,
    pub tans_len: u32,
    pub verts: *const [f32; 3],
    pub norms: *const [f32; 3],
    pub tans: *const [f32; 3],
}

/// Immutable/versioned bind-pose mesh description uploaded once per source mesh.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct NativeSkinSourceDesc {
    pub vertex_count: u32,
    pub flags: u32,
    pub positions: *const [f32; 3],
    pub normals: *const [f32; 3],
    pub tangents: *const [f32; 4],
    pub fixed_weights: *const NativeBoneWeight,
    pub fixed_weights_len: u32,
    pub var_counts_len: u32,
    pub var_counts: *const u8,
    pub var_offsets: *const i32,
    pub var_offsets_len: u32,
    pub var_influences_len: u32,
    pub var_influences: *const NativeBoneWeight1,
    pub blend_shape_frame_counts: *const u32,
    pub blend_shape_count: u32,
    pub blend_frame_total: u32,
    pub blend_frames: *const NativeSkinSourceBlendFrame,
}

/// Retained deformation job referencing native source & output buffers with zero managed array pins.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct NativeRetainedSkinJob {
    pub source_id: u64,
    pub output_id: u64,
    pub flags: u32,
    pub max_bones: u32,
    pub bone_count: u32,
    pub blend_weight_count: u32,
    pub matrices: *const [f32; 16],
    pub normal_matrices: *const [f32; 16],
    pub blend_weights: *const f32,
    pub fallback: [f32; 16],
    pub normal_fallback: [f32; 16],
    pub out_bounds: *mut NativeSkinBounds,
}

/// Summary of a native deformed output buffer returned by readback.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NativeSkinOutputInfo {
    pub vertex_count: u32,
    pub has_normals: u32,
    pub has_tangents: u32,
    pub _pad: u32,
    pub bounds: NativeSkinBounds,
}

/// C API table for native skinning (`WorldApi.skinning_api`).
#[repr(C)]
pub struct SkinningApi {
    pub version: u32,
    pub bone_weight_size: u32,
    pub bone_weight1_size: u32,
    pub bone_transform_size: u32,
    pub blend_term_size: u32,
    pub skin_job_size: u32,
    pub bounds_size: u32,
    pub retained_job_size: u32,
    pub source_desc_size: u32,
    pub source_blend_frame_size: u32,
    pub output_info_size: u32,
    pub bone_assembly_job_size: u32,

    /// Assembles bone skin matrices directly from `TransformWorld` headers/slots + bindposes.
    /// Returns 1 if any matrix differed bit-for-bit (or `check_changed == 0`), else 0.
    pub assemble_bone_matrices_from_transforms: extern "C" fn(
        bones: *const NativeBoneTransform,
        bindposes: *const [f32; 16],
        bone_count: u32,
        renderer_to_world: *const [f32; 16],
        to_root: *const [f32; 16],
        normal_to_root: *const [f32; 16],
        measured_transform: i32,
        out_matrices: *mut [f32; 16],
        out_normal_matrices: *mut [f32; 16],
        check_changed: i32,
    ) -> i32,

    /// Assembles bone skin matrices from an `AnimatorSkeleton` global matrix array + bindposes.
    /// Returns 1 if any matrix differed bit-for-bit (or `check_changed == 0`), else 0.
    pub assemble_bone_matrices_from_skeleton: extern "C" fn(
        skeleton_matrices: *const [f32; 16],
        skeleton_count: u32,
        skin_nodes: *const i32,
        bindposes: *const [f32; 16],
        bone_count: u32,
        to_world: *const [f32; 16],
        renderer_to_world: *const [f32; 16],
        to_root: *const [f32; 16],
        normal_to_root: *const [f32; 16],
        out_matrices: *mut [f32; 16],
        out_normal_matrices: *mut [f32; 16],
        check_changed: i32,
    ) -> i32,

    /// Executes a single fused blend-shape + skinning + AABB job.
    pub skin_mesh: extern "C" fn(job: *const NativeSkinJob),

    /// Executes a batch of independent `NativeSkinJob`s in one parallel dispatch.
    pub skin_batch: extern "C" fn(jobs: *const NativeSkinJob, job_count: u32),

    /// Applies resolved blend-shape terms in-place onto existing vertex/normal/tangent buffers.
    pub apply_blend_shapes: extern "C" fn(
        vertex_count: u32,
        dst_positions: *mut [f32; 3],
        dst_normals: *mut [f32; 3],
        dst_tangents: *mut [f32; 4],
        terms: *const NativeBlendShapeTerm,
        term_count: u32,
        force_single_thread: i32,
    ),

    /// Applies an affine 4x4 matrix to positions (`MulPoint3x4`), optional normals (`MulVec`),
    /// and optional tangents (`MulVec`, preserving `w`), used by `SkinnedMeshRenderer.BakeMesh`.
    pub transform_vertices: extern "C" fn(
        vertex_count: u32,
        matrix: *const [f32; 16],
        src_positions: *const [f32; 3],
        dst_positions: *mut [f32; 3],
        src_normals: *const [f32; 3],
        dst_normals: *mut [f32; 3],
        src_tangents: *const [f32; 4],
        dst_tangents: *mut [f32; 4],
        out_bounds: *mut NativeSkinBounds,
        force_single_thread: i32,
    ),

    /// Creates or updates a retained bind-pose source mesh in native memory.
    pub source_upsert: extern "C" fn(id: u64, desc: *const NativeSkinSourceDesc) -> u64,

    /// Destroys a retained source mesh handle.
    pub source_destroy: extern "C" fn(id: u64),

    /// Allocates a reusable native deformed output buffer handle.
    pub output_create: extern "C" fn() -> u64,

    /// Destroys a reusable native deformed output buffer handle.
    pub output_destroy: extern "C" fn(id: u64),

    /// Skins one retained job directly from `source_id` into `output_id` (returns 1 on success).
    pub skin_mesh_retained: extern "C" fn(job: *const NativeRetainedSkinJob) -> i32,

    /// Skins a batch of retained jobs in one parallel dispatch (returns 1 on success).
    pub skin_batch_retained:
        extern "C" fn(jobs: *const NativeRetainedSkinJob, job_count: u32) -> i32,

    /// Copies a native deformed output buffer into caller-provided arrays on lazy CPU readback.
    pub output_readback: extern "C" fn(
        output_id: u64,
        dst_positions: *mut [f32; 3],
        dst_normals: *mut [f32; 3],
        dst_tangents: *mut [f32; 4],
        vertex_capacity: u32,
        out_info: *mut NativeSkinOutputInfo,
    ) -> i32,

    /// Drops all retained skin source and output buffers (clean teardown/reset).
    pub reset_retained: extern "C" fn(),

    /// Assembles bone skin matrices (and optional renderer fallback matrices) for a batch of
    /// transform-skinned renderers in parallel across `unbound-jobs`.
    pub assemble_bone_matrices_batch: extern "C" fn(
        jobs: *const NativeBoneAssemblyJob,
        job_count: u32,
        measured_transform: i32,
        force_single_thread: i32,
    ) -> i32,

    /// Accumulates unnormalized area-weighted face normals for one triangle submesh into
    /// `out_normals`, optionally clearing beforehand (`RECALC_NORMALS_FLAG_CLEAR`) and/or
    /// normalizing afterward (`RECALC_NORMALS_FLAG_NORMALIZE`) using Unity's `1e-5` threshold.
    /// Returns 1 on success, 0 on invalid arguments.
    pub recalculate_normals_submesh: extern "C" fn(
        vertex_count: u32,
        positions: *const [f32; 3],
        indices: *const i32,
        index_count: u32,
        base_vertex: i32,
        out_normals: *mut [f32; 3],
        flags: u32,
    ) -> i32,

    /// Accumulates Lengyel tangent/bitangent sums for one triangle submesh and optionally clears
    /// (`RECALC_NORMALS_FLAG_CLEAR`) and/or orthonormalizes into `out_tangents`
    /// (`RECALC_NORMALS_FLAG_NORMALIZE`) with Unity's perpendicular fallback and handedness.
    /// Returns 1 on success, 0 on invalid arguments.
    pub recalculate_tangents_submesh: extern "C" fn(
        vertex_count: u32,
        positions: *const [f32; 3],
        normals: *const [f32; 3],
        uvs: *const [f32; 4],
        indices: *const i32,
        index_count: u32,
        base_vertex: i32,
        out_tangents: *mut [f32; 4],
        flags: u32,
    ) -> i32,
}
