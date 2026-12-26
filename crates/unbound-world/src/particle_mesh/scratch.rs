//! Thread-local reusable scratch buffers and Send-safe output wrappers.

use super::types::NativeParticleMeshOutputs;
use std::cell::RefCell;

// ---------------------------------------------------------------------------
// Thread-local reusable scratch storage (zero per-frame allocations)
// ---------------------------------------------------------------------------

pub(super) struct MeshScratch {
    pub(super) order: Vec<i32>,
    pub(super) sort_keys: Vec<u64>,
    pub(super) sort_scratch: Vec<u64>,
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
            sort_scratch: Vec::new(),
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

    fn shrink_to_fit(&mut self) {
        self.order.clear();
        self.order.shrink_to_fit();
        self.sort_keys.clear();
        self.sort_keys.shrink_to_fit();
        self.sort_scratch.clear();
        self.sort_scratch.shrink_to_fit();
        self.chunk_bounds.clear();
        self.chunk_bounds.shrink_to_fit();
        self.mesh_vert_offsets.clear();
        self.mesh_vert_offsets.shrink_to_fit();
        self.mesh_idx_offsets.clear();
        self.mesh_idx_offsets.shrink_to_fit();
        self.mesh_picks.clear();
        self.mesh_picks.shrink_to_fit();
        self.trail_points.clear();
        self.trail_points.shrink_to_fit();
        self.trail_widths.clear();
        self.trail_widths.shrink_to_fit();
        self.trail_colors.clear();
        self.trail_colors.shrink_to_fit();
        self.trail_distances.clear();
        self.trail_distances.shrink_to_fit();
        self.trail_sides.clear();
        self.trail_sides.shrink_to_fit();
    }
}

#[derive(Default)]
pub(super) struct TrailParallelScratch {
    pub(super) v_offsets: Vec<usize>,
    pub(super) i_offsets: Vec<usize>,
    pub(super) chunk_bounds: Vec<([f32; 3], [f32; 3])>,
}

impl TrailParallelScratch {
    fn shrink_to_fit(&mut self) {
        self.v_offsets.clear();
        self.v_offsets.shrink_to_fit();
        self.i_offsets.clear();
        self.i_offsets.shrink_to_fit();
        self.chunk_bounds.clear();
        self.chunk_bounds.shrink_to_fit();
    }
}

thread_local! {
    pub(super) static SCRATCH: RefCell<MeshScratch> = RefCell::new(MeshScratch::new());
    /// Calling-thread scratch for parallel trail fan-out; never borrowed by worker closures.
    pub(super) static TRAIL_PARALLEL_SCRATCH: RefCell<TrailParallelScratch> =
        RefCell::new(TrailParallelScratch::default());
}

/// Releases retained thread-local scratch capacities (called on scene reset).
pub(super) fn shrink_thread_scratch() {
    let _ = SCRATCH.try_with(|cell| {
        if let Ok(mut s) = cell.try_borrow_mut() {
            s.shrink_to_fit();
        }
    });
    let _ = TRAIL_PARALLEL_SCRATCH.try_with(|cell| {
        if let Ok(mut s) = cell.try_borrow_mut() {
            s.shrink_to_fit();
        }
    });
}

#[cfg(test)]
#[allow(dead_code)]
pub(super) fn scratch_allocated_bytes() -> usize {
    let main = SCRATCH.with(|cell| {
        let s = cell.borrow();
        s.order.capacity() * std::mem::size_of::<i32>()
            + (s.sort_keys.capacity() + s.sort_scratch.capacity()) * std::mem::size_of::<u64>()
            + s.chunk_bounds.capacity() * std::mem::size_of::<([f32; 3], [f32; 3])>()
            + (s.mesh_vert_offsets.capacity()
                + s.mesh_idx_offsets.capacity()
                + s.mesh_picks.capacity())
                * std::mem::size_of::<u32>()
            + (s.trail_points.capacity() + s.trail_sides.capacity())
                * std::mem::size_of::<[f32; 3]>()
            + (s.trail_widths.capacity() + s.trail_distances.capacity())
                * std::mem::size_of::<f32>()
            + s.trail_colors.capacity() * std::mem::size_of::<[u8; 4]>()
    });
    let trail = TRAIL_PARALLEL_SCRATCH.with(|cell| {
        let s = cell.borrow();
        (s.v_offsets.capacity() + s.i_offsets.capacity()) * std::mem::size_of::<usize>()
            + s.chunk_bounds.capacity() * std::mem::size_of::<([f32; 3], [f32; 3])>()
    });
    main + trail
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
