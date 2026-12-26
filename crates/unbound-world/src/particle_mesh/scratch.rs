//! Thread-local reusable scratch buffers and Send-safe output wrappers.

use super::types::NativeParticleMeshOutputs;
use std::cell::RefCell;

// ---------------------------------------------------------------------------
// Thread-local reusable scratch storage (zero per-frame allocations)
// ---------------------------------------------------------------------------

pub(super) struct MeshScratch {
    pub(super) order: Vec<i32>,
    pub(super) sort_keys: Vec<u64>,
    pub(super) chunk_bounds: Vec<([f32; 3], [f32; 3])>,
    pub(super) mesh_vert_offsets: Vec<u32>,
    pub(super) mesh_idx_offsets: Vec<u32>,
    pub(super) mesh_picks: Vec<u32>,
    pub(super) trail_points: Vec<[f32; 3]>,
    pub(super) trail_widths: Vec<f32>,
    pub(super) trail_colors: Vec<[u8; 4]>,
    pub(super) trail_distances: Vec<f32>,
    pub(super) trail_sides: Vec<[f32; 3]>,
}

impl MeshScratch {
    pub(super) fn new() -> Self {
        Self {
            order: Vec::new(),
            sort_keys: Vec::new(),
            chunk_bounds: Vec::new(),
            mesh_vert_offsets: Vec::new(),
            mesh_idx_offsets: Vec::new(),
            mesh_picks: Vec::new(),
            trail_points: Vec::new(),
            trail_widths: Vec::new(),
            trail_colors: Vec::new(),
            trail_distances: Vec::new(),
            trail_sides: Vec::new(),
        }
    }
}

#[derive(Default)]
pub(super) struct TrailParallelScratch {
    pub(super) v_offsets: Vec<usize>,
    pub(super) i_offsets: Vec<usize>,
    pub(super) chunk_bounds: Vec<([f32; 3], [f32; 3])>,
}

thread_local! {
    pub(super) static SCRATCH: RefCell<MeshScratch> = RefCell::new(MeshScratch::new());
    /// Calling-thread scratch for parallel trail fan-out; never borrowed by worker closures.
    pub(super) static TRAIL_PARALLEL_SCRATCH: RefCell<TrailParallelScratch> =
        RefCell::new(TrailParallelScratch::default());
}

// ---------------------------------------------------------------------------
// Send-safe wrappers for parallel chunk dispatch over disjoint output slices
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
pub(super) struct SyncOutputs(pub(super) NativeParticleMeshOutputs);
// SAFETY: parallel workers write strictly to disjoint index ranges `[v0..v1]` / `[i0..i1]` / `[d0..d1]`.
unsafe impl Send for SyncOutputs {}
unsafe impl Sync for SyncOutputs {}

impl SyncOutputs {
    #[inline(always)]
    pub(super) fn get(&self) -> &NativeParticleMeshOutputs {
        &self.0
    }
}

#[derive(Clone, Copy)]
pub(super) struct SyncPtr<T>(pub(super) *const T);
unsafe impl<T> Send for SyncPtr<T> {}
unsafe impl<T> Sync for SyncPtr<T> {}

impl<T> SyncPtr<T> {
    #[inline(always)]
    pub(super) fn get(&self) -> *const T {
        self.0
    }
}
