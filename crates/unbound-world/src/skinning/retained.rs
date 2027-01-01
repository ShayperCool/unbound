use crate::fast_hash::{FastU64Map, FastU64Set};
use std::sync::{Arc, Mutex, OnceLock};

use super::dispatch::{shrink_dispatch_scratch, skin_batch, skin_mesh};
use super::types::{
    NativeBlendShapeTerm, NativeBoneWeight, NativeBoneWeight1, NativeRetainedSkinJob,
    NativeSkinBounds, NativeSkinJob, NativeSkinSourceDesc, SKIN_FLAG_CLAMP_BLEND_WEIGHTS,
    SKIN_FLAG_COMPUTE_BOUNDS, SKIN_FLAG_IS_SKINNED, SKIN_FLAG_VARIABLE_WEIGHTS,
    SKIN_SOURCE_FLAG_VARIABLE_WEIGHTS,
};

// ---------------------------------------------------------------------------
// Retained Native Source & Deformed Output Store
// ---------------------------------------------------------------------------

struct RetainedBlendShapeFrame {
    weight: f32,
    verts: Vec<[f32; 3]>,
    norms: Vec<[f32; 3]>,
    tans: Vec<[f32; 3]>,
}

struct RetainedBlendShape {
    frames: Vec<RetainedBlendShapeFrame>,
}

pub(super) struct NativeSkinSource {
    positions: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    tangents: Vec<[f32; 4]>,
    fixed_weights: Vec<NativeBoneWeight>,
    var_counts: Vec<u8>,
    var_offsets: Vec<i32>,
    var_influences: Vec<NativeBoneWeight1>,
    has_variable_weights: bool,
    blend_shapes: Vec<RetainedBlendShape>,
}

/// Immutable snapshot of a skinned mesh's deformed vertex streams handed off zero-copy
/// to the render thread via `Arc`.
#[derive(Debug, Default)]
pub struct DeformedOutputSnapshot {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub tangents: Vec<[f32; 4]>,
}

pub(super) struct NativeSkinOutput {
    /// Active front buffer containing the most recently skinned frame. Shared via `Arc` with
    /// in-flight render-thread uploads (`MAX_IN_FLIGHT_FRAMES = 2`) so uploads read zero-copy
    /// without locking `SKIN_STORE`.
    pub(super) front: Arc<DeformedOutputSnapshot>,
    /// Recycled spare buffers swapped into `front` on the next skin pass whenever the render
    /// thread still holds an `Arc` clone of `front`. Two spares + `front` = 3 slots
    /// (`MAX_IN_FLIGHT_FRAMES + 1`), keeping steady-state skinning allocation-free even with
    /// 2 frames concurrently in flight on the render queue.
    pub(super) spares: [Option<Arc<DeformedOutputSnapshot>>; 2],
    pub(super) bounds: NativeSkinBounds,
}

impl NativeSkinOutput {
    pub(super) fn new() -> Self {
        Self {
            front: Arc::new(DeformedOutputSnapshot::default()),
            spares: [None, None],
            bounds: NativeSkinBounds::default(),
        }
    }

    /// Acquires exclusive mutable access to the active output buffer via Acquire-synchronized
    /// `Arc::get_mut`. If a render thread still holds `front`, swaps in a recycled spare buffer
    /// (or allocates up to 3 total buffers across the first overlapping frames) so Frame N+1 /
    /// Frame N+2 skinning writes never race with in-flight GPU uploads.
    fn acquire_writable_front(&mut self) -> &mut DeformedOutputSnapshot {
        if Arc::get_mut(&mut self.front).is_some() {
            return Arc::get_mut(&mut self.front).expect("front Arc verified unique");
        }
        for slot in &mut self.spares {
            if slot.as_mut().and_then(Arc::get_mut).is_some() {
                let spare = slot.take().expect("spare present");
                let in_flight = std::mem::replace(&mut self.front, spare);
                *slot = Some(in_flight);
                return Arc::get_mut(&mut self.front).expect("swapped spare Arc verified unique");
            }
        }
        let fresh = Arc::new(DeformedOutputSnapshot::default());
        let in_flight = std::mem::replace(&mut self.front, fresh);
        if let Some(empty) = self.spares.iter_mut().find(|s| s.is_none()) {
            *empty = Some(in_flight);
        }
        Arc::get_mut(&mut self.front).expect("fresh Arc is unique")
    }

    fn prepare_for_source(&mut self, src: &NativeSkinSource) -> &mut DeformedOutputSnapshot {
        let vc = src.positions.len();
        let has_normals = src.normals.len() == vc && vc > 0;
        let has_tangents = src.tangents.len() == vc && vc > 0;
        self.bounds = NativeSkinBounds::default();
        let buf = self.acquire_writable_front();
        buf.positions.resize(vc, [0.0; 3]);
        if has_normals {
            buf.normals.resize(vc, [0.0; 3]);
        } else {
            buf.normals.clear();
        }
        if has_tangents {
            buf.tangents.resize(vc, [0.0; 4]);
        } else {
            buf.tangents.clear();
        }
        buf
    }
}

pub(super) struct SkinStore {
    next_source_id: u64,
    pub(super) next_output_id: u64,
    pub(super) sources: FastU64Map<NativeSkinSource>,
    pub(super) outputs: FastU64Map<NativeSkinOutput>,
    // Reusable scratch vectors for zero-allocation steady-state batch skinning.
    scratch_jobs: Vec<NativeSkinJob>,
    scratch_terms: Vec<NativeBlendShapeTerm>,
    scratch_term_ranges: Vec<(usize, usize)>,
    scratch_bounds: Vec<NativeSkinBounds>,
    scratch_output_ids: Vec<u64>,
    scratch_output_seen: FastU64Set,
    scratch_out_ptrs: Vec<*mut NativeSkinBounds>,
}

// SAFETY: `scratch_out_ptrs` is cleared before releasing the `Mutex` guard and never read across calls.
unsafe impl Send for SkinStore {}

impl SkinStore {
    fn new() -> Self {
        Self {
            next_source_id: 1,
            next_output_id: 1,
            sources: FastU64Map::default(),
            outputs: FastU64Map::default(),
            scratch_jobs: Vec::new(),
            scratch_terms: Vec::new(),
            scratch_term_ranges: Vec::new(),
            scratch_bounds: Vec::new(),
            scratch_output_ids: Vec::new(),
            scratch_output_seen: FastU64Set::default(),
            scratch_out_ptrs: Vec::new(),
        }
    }
}

static SKIN_STORE: OnceLock<Mutex<SkinStore>> = OnceLock::new();

pub(super) fn skin_store() -> &'static Mutex<SkinStore> {
    SKIN_STORE.get_or_init(|| Mutex::new(SkinStore::new()))
}

#[inline]
pub(super) fn unity_max(a: f32, b: f32) -> f32 {
    if a > b { a } else { b }
}

#[inline]
pub(super) fn unity_min(a: f32, b: f32) -> f32 {
    if a < b { a } else { b }
}

#[inline]
fn unity_clamp01(v: f32) -> f32 {
    if v < 0.0 {
        0.0
    } else if v > 1.0 {
        1.0
    } else {
        v
    }
}

/// Resolves active blend-shape terms directly from a retained [`NativeSkinSource`] into `out_terms`,
/// matching `Mesh.ResolveBlendShapeTerms` bit-for-bit.
fn resolve_retained_blend_terms(
    src: &NativeSkinSource,
    weights: &[f32],
    clamp_weights: bool,
    need_normals: bool,
    need_tangents: bool,
    out_terms: &mut Vec<NativeBlendShapeTerm>,
) -> usize {
    let vertex_count = src.positions.len();
    let shape_count = src.blend_shapes.len().min(weights.len());
    if shape_count == 0 || vertex_count == 0 {
        return 0;
    }
    let start_len = out_terms.len();
    for s in 0..shape_count {
        let raw_w = weights[s];
        let w = if clamp_weights {
            unity_max(raw_w, 0.0)
        } else {
            raw_w
        };
        let frames = &src.blend_shapes[s].frames;
        if frames.is_empty() || frames[0].verts.len() != vertex_count {
            continue;
        }
        let first = &frames[0];
        let last = &frames[frames.len() - 1];
        let multi_from_negative = frames.len() > 1 && first.weight < 0.0;
        if w == 0.0 && !multi_from_negative {
            continue;
        }
        let make_single = |f: &RetainedBlendShapeFrame, wt: f32| NativeBlendShapeTerm {
            verts_a: f.verts.as_ptr(),
            verts_a_len: f.verts.len() as u32,
            _pad0: 0,
            verts_b: std::ptr::null(),
            verts_b_len: 0,
            _pad1: 0,
            norms_a: if need_normals && !f.norms.is_empty() {
                f.norms.as_ptr()
            } else {
                std::ptr::null()
            },
            norms_a_len: if need_normals {
                f.norms.len() as u32
            } else {
                0
            },
            _pad2: 0,
            norms_b: std::ptr::null(),
            norms_b_len: 0,
            _pad3: 0,
            tans_a: if need_tangents && !f.tans.is_empty() {
                f.tans.as_ptr()
            } else {
                std::ptr::null()
            },
            tans_a_len: if need_tangents {
                f.tans.len() as u32
            } else {
                0
            },
            _pad4: 0,
            tans_b: std::ptr::null(),
            tans_b_len: 0,
            _pad5: 0,
            weight_a: wt,
            weight_b: 0.0,
        };
        if frames.len() == 1 || w <= first.weight {
            if first.weight != 0.0 {
                let mut t = w / first.weight;
                if clamp_weights {
                    t = unity_clamp01(t);
                }
                out_terms.push(make_single(first, t));
            }
            continue;
        }
        if w >= last.weight {
            let before = frames[frames.len() - 2].weight;
            let mut t = (w - before) / (last.weight - before);
            if clamp_weights {
                t = unity_min(t, 1.0);
            }
            out_terms.push(make_single(last, t));
            continue;
        }
        let mut j = 0usize;
        while j + 1 < frames.len() && frames[j + 1].weight < w {
            j += 1;
        }
        if j + 1 >= frames.len() {
            continue;
        }
        let fa = &frames[j];
        let fb = &frames[j + 1];
        let u = (w - fa.weight) / (fb.weight - fa.weight);
        out_terms.push(NativeBlendShapeTerm {
            verts_a: fa.verts.as_ptr(),
            verts_a_len: fa.verts.len() as u32,
            _pad0: 0,
            verts_b: fb.verts.as_ptr(),
            verts_b_len: fb.verts.len() as u32,
            _pad1: 0,
            norms_a: if need_normals && !fa.norms.is_empty() {
                fa.norms.as_ptr()
            } else {
                std::ptr::null()
            },
            norms_a_len: if need_normals {
                fa.norms.len() as u32
            } else {
                0
            },
            _pad2: 0,
            norms_b: if need_normals && !fb.norms.is_empty() {
                fb.norms.as_ptr()
            } else {
                std::ptr::null()
            },
            norms_b_len: if need_normals {
                fb.norms.len() as u32
            } else {
                0
            },
            _pad3: 0,
            tans_a: if need_tangents && !fa.tans.is_empty() {
                fa.tans.as_ptr()
            } else {
                std::ptr::null()
            },
            tans_a_len: if need_tangents {
                fa.tans.len() as u32
            } else {
                0
            },
            _pad4: 0,
            tans_b: if need_tangents && !fb.tans.is_empty() {
                fb.tans.as_ptr()
            } else {
                std::ptr::null()
            },
            tans_b_len: if need_tangents {
                fb.tans.len() as u32
            } else {
                0
            },
            _pad5: 0,
            weight_a: 1.0 - u,
            weight_b: u,
        });
    }
    out_terms.len() - start_len
}

unsafe fn copy_slice<T: Copy>(ptr: *const T, len: usize, dst: &mut Vec<T>) {
    dst.clear();
    if !ptr.is_null() && len > 0 {
        dst.extend_from_slice(unsafe { std::slice::from_raw_parts(ptr, len) });
    }
}

pub(super) unsafe fn upsert_source_inner(id: u64, desc: &NativeSkinSourceDesc) -> u64 {
    let mut store = skin_store().lock().unwrap_or_else(|e| e.into_inner());
    let target_id = if id != 0 && store.sources.contains_key(&id) {
        id
    } else {
        let new_id = store.next_source_id;
        store.next_source_id = store.next_source_id.wrapping_add(1).max(1);
        new_id
    };
    let src = store
        .sources
        .entry(target_id)
        .or_insert_with(|| NativeSkinSource {
            positions: Vec::new(),
            normals: Vec::new(),
            tangents: Vec::new(),
            fixed_weights: Vec::new(),
            var_counts: Vec::new(),
            var_offsets: Vec::new(),
            var_influences: Vec::new(),
            has_variable_weights: false,
            blend_shapes: Vec::new(),
        });

    let vc = desc.vertex_count as usize;
    unsafe {
        copy_slice(desc.positions, vc, &mut src.positions);
        copy_slice(desc.normals, vc, &mut src.normals);
        copy_slice(desc.tangents, vc, &mut src.tangents);
        src.has_variable_weights = (desc.flags & SKIN_SOURCE_FLAG_VARIABLE_WEIGHTS) != 0;
        if src.has_variable_weights {
            src.fixed_weights.clear();
            copy_slice(
                desc.var_counts,
                desc.var_counts_len as usize,
                &mut src.var_counts,
            );
            copy_slice(
                desc.var_offsets,
                desc.var_offsets_len as usize,
                &mut src.var_offsets,
            );
            copy_slice(
                desc.var_influences,
                desc.var_influences_len as usize,
                &mut src.var_influences,
            );
        } else {
            src.var_counts.clear();
            src.var_offsets.clear();
            src.var_influences.clear();
            copy_slice(
                desc.fixed_weights,
                desc.fixed_weights_len as usize,
                &mut src.fixed_weights,
            );
        }

        src.blend_shapes.clear();
        let shape_count = desc.blend_shape_count as usize;
        let frame_total = desc.blend_frame_total as usize;
        if shape_count > 0
            && !desc.blend_shape_frame_counts.is_null()
            && !desc.blend_frames.is_null()
        {
            let counts = std::slice::from_raw_parts(desc.blend_shape_frame_counts, shape_count);
            let all_frames = std::slice::from_raw_parts(desc.blend_frames, frame_total);
            let mut cursor = 0usize;
            src.blend_shapes.reserve(shape_count);
            for &fc in counts {
                let fc = fc as usize;
                let mut frames = Vec::with_capacity(fc);
                for _ in 0..fc {
                    if cursor >= all_frames.len() {
                        break;
                    }
                    let f = &all_frames[cursor];
                    cursor += 1;
                    let mut verts = Vec::new();
                    let mut norms = Vec::new();
                    let mut tans = Vec::new();
                    copy_slice(f.verts, f.verts_len as usize, &mut verts);
                    copy_slice(f.norms, f.norms_len as usize, &mut norms);
                    copy_slice(f.tans, f.tans_len as usize, &mut tans);
                    frames.push(RetainedBlendShapeFrame {
                        weight: f.weight,
                        verts,
                        norms,
                        tans,
                    });
                }
                src.blend_shapes.push(RetainedBlendShape { frames });
            }
        }
    }
    target_id
}

fn build_retained_native_job(
    rj: &NativeRetainedSkinJob,
    src: &NativeSkinSource,
    dst: &mut NativeSkinOutput,
    term_count: usize,
    out_bounds: *mut NativeSkinBounds,
) -> NativeSkinJob {
    let dst_buf = dst.prepare_for_source(src);
    let vc = src.positions.len();
    let has_normals = dst_buf.normals.len() == vc && vc > 0;
    let has_tangents = dst_buf.tangents.len() == vc && vc > 0;

    let is_skinned = (rj.flags & SKIN_FLAG_IS_SKINNED) != 0;
    let variable = is_skinned && src.has_variable_weights;
    let var_len = if variable {
        src.var_counts.len().min(src.var_offsets.len())
    } else {
        0
    };
    let mut flags = (rj.flags & !SKIN_FLAG_VARIABLE_WEIGHTS) | SKIN_FLAG_COMPUTE_BOUNDS;
    if variable {
        flags |= SKIN_FLAG_VARIABLE_WEIGHTS;
    }

    NativeSkinJob {
        vertex_count: vc as u32,
        flags,
        max_bones: rj.max_bones,
        bone_count: rj.bone_count,
        src_positions: if vc > 0 {
            src.positions.as_ptr()
        } else {
            std::ptr::null()
        },
        dst_positions: if vc > 0 {
            dst_buf.positions.as_mut_ptr()
        } else {
            std::ptr::null_mut()
        },
        src_normals: if has_normals {
            src.normals.as_ptr()
        } else {
            std::ptr::null()
        },
        dst_normals: if has_normals {
            dst_buf.normals.as_mut_ptr()
        } else {
            std::ptr::null_mut()
        },
        src_tangents: if has_tangents {
            src.tangents.as_ptr()
        } else {
            std::ptr::null()
        },
        dst_tangents: if has_tangents {
            dst_buf.tangents.as_mut_ptr()
        } else {
            std::ptr::null_mut()
        },
        fixed_weights: if is_skinned && !variable && src.fixed_weights.len() >= vc {
            src.fixed_weights.as_ptr()
        } else {
            std::ptr::null()
        },
        var_counts: if var_len > 0 {
            src.var_counts.as_ptr()
        } else {
            std::ptr::null()
        },
        var_counts_len: var_len as u32,
        var_influences_len: if var_len > 0 {
            src.var_influences.len() as u32
        } else {
            0
        },
        var_offsets: if var_len > 0 {
            src.var_offsets.as_ptr()
        } else {
            std::ptr::null()
        },
        var_influences: if var_len > 0 && !src.var_influences.is_empty() {
            src.var_influences.as_ptr()
        } else {
            std::ptr::null()
        },
        matrices: rj.matrices,
        normal_matrices: rj.normal_matrices,
        fallback: rj.fallback,
        normal_fallback: rj.normal_fallback,
        blend_terms: std::ptr::null(),
        blend_term_count: term_count as u32,
        _pad: 0,
        out_bounds,
    }
}

pub(super) unsafe fn execute_retained_batch(jobs: &[NativeRetainedSkinJob]) -> bool {
    if jobs.is_empty() {
        return true;
    }
    let mut store_guard = skin_store().lock().unwrap_or_else(|e| e.into_inner());
    let store = &mut *store_guard;

    // Validate all handles and detect duplicate outputs in O(n) BEFORE capturing any output pointers.
    store.scratch_output_seen.clear();
    let mut duplicate_output = false;
    for rj in jobs {
        if !store.sources.contains_key(&rj.source_id) || !store.outputs.contains_key(&rj.output_id)
        {
            return false;
        }
        if !store.scratch_output_seen.insert(rj.output_id) {
            duplicate_output = true;
        }
    }

    if duplicate_output {
        // Prepare and execute each job one at a time so reallocating a shared output for a
        // later job can never dangle pointers cached by an earlier job.
        for rj in jobs {
            store.scratch_terms.clear();
            let Some(src) = store.sources.get(&rj.source_id) else {
                return false;
            };
            let Some(dst) = store.outputs.get_mut(&rj.output_id) else {
                return false;
            };
            let vc = src.positions.len();
            let has_normals = src.normals.len() == vc && vc > 0;
            let has_tangents = src.tangents.len() == vc && vc > 0;
            let weights_slice = if !rj.blend_weights.is_null() && rj.blend_weight_count > 0 {
                unsafe {
                    std::slice::from_raw_parts(rj.blend_weights, rj.blend_weight_count as usize)
                }
            } else {
                &[]
            };
            let term_count = resolve_retained_blend_terms(
                src,
                weights_slice,
                (rj.flags & SKIN_FLAG_CLAMP_BLEND_WEIGHTS) != 0,
                has_normals,
                has_tangents,
                &mut store.scratch_terms,
            );
            let mut bounds = NativeSkinBounds::default();
            let mut job = build_retained_native_job(rj, src, dst, term_count, &mut bounds);
            if term_count > 0 {
                job.blend_terms = store.scratch_terms.as_ptr();
            }
            unsafe { skin_mesh(&job) };
            dst.bounds = bounds;
            if !rj.out_bounds.is_null() {
                unsafe { *rj.out_bounds = bounds };
            }
        }
        return true;
    }

    store.scratch_jobs.clear();
    store.scratch_terms.clear();
    store.scratch_term_ranges.clear();
    store.scratch_bounds.clear();
    store.scratch_output_ids.clear();
    store.scratch_out_ptrs.clear();

    let n = jobs.len();
    store.scratch_jobs.reserve(n);
    store.scratch_term_ranges.reserve(n);
    store.scratch_bounds.resize(n, NativeSkinBounds::default());
    store.scratch_output_ids.reserve(n);
    store.scratch_out_ptrs.reserve(n);

    for (idx, rj) in jobs.iter().enumerate() {
        let Some(src) = store.sources.get(&rj.source_id) else {
            store.scratch_out_ptrs.clear();
            return false;
        };
        let Some(dst) = store.outputs.get_mut(&rj.output_id) else {
            store.scratch_out_ptrs.clear();
            return false;
        };
        store.scratch_output_ids.push(rj.output_id);
        store.scratch_out_ptrs.push(rj.out_bounds);

        let vc = src.positions.len();
        let has_normals = src.normals.len() == vc && vc > 0;
        let has_tangents = src.tangents.len() == vc && vc > 0;

        let weights_slice = if !rj.blend_weights.is_null() && rj.blend_weight_count > 0 {
            unsafe { std::slice::from_raw_parts(rj.blend_weights, rj.blend_weight_count as usize) }
        } else {
            &[]
        };
        let term_start = store.scratch_terms.len();
        let term_count = resolve_retained_blend_terms(
            src,
            weights_slice,
            (rj.flags & SKIN_FLAG_CLAMP_BLEND_WEIGHTS) != 0,
            has_normals,
            has_tangents,
            &mut store.scratch_terms,
        );
        store.scratch_term_ranges.push((term_start, term_count));

        let out_bounds_ptr = unsafe { store.scratch_bounds.as_mut_ptr().add(idx) };
        let job = build_retained_native_job(rj, src, dst, term_count, out_bounds_ptr);
        store.scratch_jobs.push(job);
    }

    // Patch `blend_terms` pointers after `scratch_terms` has finished growing.
    let terms_base = store.scratch_terms.as_ptr();
    for (idx, &(term_start, term_count)) in store.scratch_term_ranges.iter().enumerate() {
        if term_count > 0 {
            store.scratch_jobs[idx].blend_terms = unsafe { terms_base.add(term_start) };
        }
    }

    unsafe { skin_batch(&store.scratch_jobs) };

    for idx in 0..n {
        let bounds = store.scratch_bounds[idx];
        let out_id = store.scratch_output_ids[idx];
        if let Some(dst) = store.outputs.get_mut(&out_id) {
            dst.bounds = bounds;
        }
        let out_ptr = store.scratch_out_ptrs[idx];
        if !out_ptr.is_null() {
            unsafe { *out_ptr = bounds };
        }
    }
    store.scratch_out_ptrs.clear();
    true
}

/// Grants `unbound-runtime` zero-copy read access to a retained deformed output buffer so
/// `upload_mesh_deformed_native` can forward it straight to the render backend without managed copies.
pub fn with_deformed_output<R>(
    output_id: u64,
    f: impl FnOnce(&[[f32; 3]], &[[f32; 3]], &[[f32; 4]]) -> R,
) -> Option<R> {
    if output_id == 0 {
        return None;
    }
    let store = skin_store().lock().unwrap_or_else(|e| e.into_inner());
    let output = store.outputs.get(&output_id)?;
    Some(f(
        &output.front.positions,
        &output.front.normals,
        &output.front.tangents,
    ))
}

/// Acquires a zero-copy `Arc` handle to the latest deformed vertex snapshot for `output_id`.
///
/// While this `Arc` is alive on the render thread, the next retained skin pass for `output_id`
/// writes into a recycled back buffer rather than mutating this snapshot, keeping threaded
/// deformed-mesh uploads race-free and allocation-free in steady state.
pub fn snapshot_deformed_output(output_id: u64) -> Option<Arc<DeformedOutputSnapshot>> {
    if output_id == 0 {
        return None;
    }
    let store = skin_store().lock().unwrap_or_else(|e| e.into_inner());
    let output = store.outputs.get(&output_id)?;
    Some(Arc::clone(&output.front))
}

/// Drops all retained native skinning sources and outputs (called on engine/test reset).
pub fn reset_retained_store() {
    let mut store = skin_store().lock().unwrap_or_else(|e| e.into_inner());
    store.sources.clear();
    store.sources.shrink_to_fit();
    store.outputs.clear();
    store.outputs.shrink_to_fit();
    store.scratch_jobs.clear();
    store.scratch_jobs.shrink_to_fit();
    store.scratch_terms.clear();
    store.scratch_terms.shrink_to_fit();
    store.scratch_term_ranges.clear();
    store.scratch_term_ranges.shrink_to_fit();
    store.scratch_bounds.clear();
    store.scratch_bounds.shrink_to_fit();
    store.scratch_output_ids.clear();
    store.scratch_output_ids.shrink_to_fit();
    store.scratch_output_seen.clear();
    store.scratch_output_seen.shrink_to_fit();
    store.scratch_out_ptrs.clear();
    store.scratch_out_ptrs.shrink_to_fit();
    drop(store);
    shrink_dispatch_scratch();
}

#[cfg(test)]
pub(crate) fn test_global_lock() -> std::sync::MutexGuard<'static, ()> {
    static TEST_LOCK: Mutex<()> = Mutex::new(());
    TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
#[allow(dead_code)]
pub(crate) fn retained_store_capacity_bytes() -> usize {
    let store = skin_store().lock().unwrap_or_else(|e| e.into_inner());
    store.sources.capacity() * std::mem::size_of::<(u64, NativeSkinSource)>()
        + store.outputs.capacity() * std::mem::size_of::<(u64, NativeSkinOutput)>()
        + store.scratch_jobs.capacity() * std::mem::size_of::<NativeSkinJob>()
        + store.scratch_terms.capacity() * std::mem::size_of::<NativeBlendShapeTerm>()
        + store.scratch_bounds.capacity() * std::mem::size_of::<NativeSkinBounds>()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_skin_output_three_slot_pool_recycles_with_two_frames_in_flight() {
        let mut out = NativeSkinOutput::new();

        // Frame 1 writes and hands off snapshot 1 to render queue.
        out.acquire_writable_front().positions.push([1.0, 0.0, 0.0]);
        let snap1 = Arc::clone(&out.front);
        let ptr1 = Arc::as_ptr(&snap1) as usize;

        // Frame 2 writes while Frame 1 is still in flight.
        out.acquire_writable_front().positions.push([2.0, 0.0, 0.0]);
        let snap2 = Arc::clone(&out.front);
        let ptr2 = Arc::as_ptr(&snap2) as usize;
        assert_ne!(ptr2, ptr1);

        // Frame 3 writes while BOTH Frame 1 and Frame 2 are in flight (`MAX_IN_FLIGHT_FRAMES = 2`).
        out.acquire_writable_front().positions.push([3.0, 0.0, 0.0]);
        let snap3 = Arc::clone(&out.front);
        let ptr3 = Arc::as_ptr(&snap3) as usize;
        assert_ne!(ptr3, ptr1);
        assert_ne!(ptr3, ptr2);

        // Frame 1 finishes on the render thread while Frames 2 & 3 remain in flight!
        drop(snap1);

        // Frame 4 must recycle Frame 1's exact Arc without allocating a 4th buffer.
        let buf4 = out.acquire_writable_front();
        buf4.positions.clear();
        buf4.positions.push([4.0, 0.0, 0.0]);
        let snap4 = Arc::clone(&out.front);
        let ptr4 = Arc::as_ptr(&snap4) as usize;
        assert_eq!(
            ptr4, ptr1,
            "Frame 4 must recycle Frame 1's buffer while Frames 2 and 3 stay in flight"
        );
        // Frames 2 & 3 snapshots remain completely untouched.
        assert_eq!(snap2.positions, vec![[2.0, 0.0, 0.0]]);
        assert_eq!(snap3.positions, vec![[3.0, 0.0, 0.0]]);

        // Frame 2 finishes while Frames 3 & 4 stay in flight -> Frame 5 recycles Frame 2's buffer.
        drop(snap2);
        out.acquire_writable_front();
        let ptr5 = Arc::as_ptr(&out.front) as usize;
        assert_eq!(
            ptr5, ptr2,
            "Frame 5 must recycle Frame 2's buffer while Frames 3 and 4 stay in flight"
        );
    }
}
