//! Native SIMD + parallel CPU skinning, blend-shape delta accumulation, bone-matrix assembly,
//! and affine mesh baking kernels for `SkinnedMeshRenderer`.
//!
//! Matches Unity 6000.0.71f1 skinning semantics (`tests/projects/renderapi`, `builtinfx`, `urp`,
//! `blendshapes`, `blendshapebuffers`, `meshskinweights`, `skinnedbounds`, `vfx`, `cloth`,
//! `particlemeshshape`, `animoptimize`):
//! - Direct `TransformWorld` bone-matrix reads with lazy `ensure_world` propagation.
//! - L1-cache-tiled blend-shape + linear-blend skinning (1/2/4-bone `BoneWeight` and variable
//!   `BoneWeight1` influences) with tight AABB reduction in the same pass.
//! - Runtime-dispatched AVX2 SIMD on x86_64 (without FMA contraction for deterministic rounding),
//!   explicit AArch64 NEON 128-bit FMA SIMD (`mod neon`) on arm64, and 4-wide portable
//!   column-vector math on other targets.
//! - Chunked parallel fan-out over `unbound-jobs` above `PARALLEL_VERTEX_THRESHOLD` and
//!   single-dispatch multi-mesh `skin_batch` to avoid thread-pool wakeup overhead on small meshes.

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
mod avx2;
#[cfg(test)]
pub(crate) mod blend;
#[cfg(not(test))]
mod blend;
mod bones;
mod dispatch;
mod ffi;
#[cfg(target_arch = "aarch64")]
mod neon;
mod portable;
#[cfg(test)]
pub(crate) mod retained;
#[cfg(not(test))]
mod retained;
mod types;

#[cfg(test)]
mod tests;

pub use bones::{
    assemble_bone_matrices_batch, assemble_bone_matrices_from_skeleton,
    assemble_bone_matrices_from_transforms, mat4_mul,
};
pub use dispatch::{
    recalculate_normals_submesh, recalculate_tangents_submesh, skin_batch, skin_mesh,
    transform_vertices,
};
pub use ffi::api;
pub use retained::{
    DeformedOutputSnapshot, reset_retained_store, snapshot_deformed_output, with_deformed_output,
};
pub use types::{
    BONE_ASSEMBLY_FLAG_RESOLVE_RENDERER, BONE_ASSEMBLY_FLAG_ROOTED, NativeBlendShapeTerm,
    NativeBoneAssemblyJob, NativeBoneTransform, NativeBoneWeight, NativeBoneWeight1,
    NativeRetainedSkinJob, NativeSkinBounds, NativeSkinJob, NativeSkinOutputInfo,
    NativeSkinSourceBlendFrame, NativeSkinSourceDesc, PARALLEL_VERTEX_THRESHOLD,
    RECALC_NORMALS_FLAG_CLEAR, RECALC_NORMALS_FLAG_FORCE_SINGLE_THREAD,
    RECALC_NORMALS_FLAG_NORMALIZE, SKIN_FLAG_CLAMP_BLEND_WEIGHTS, SKIN_FLAG_COMPUTE_BOUNDS,
    SKIN_FLAG_FORCE_SINGLE_THREAD, SKIN_FLAG_IS_SKINNED, SKIN_FLAG_SAME_NORMAL_MAT,
    SKIN_FLAG_VARIABLE_WEIGHTS, SKIN_SOURCE_FLAG_VARIABLE_WEIGHTS, SKINNING_API_VERSION,
    SkinningApi,
};
