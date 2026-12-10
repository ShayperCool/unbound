//! Native SoA 3D draw table (`DrawTable`) and direct binary `GfxStream` shadow/3D batch emitter.
//!
//! Mirrors eligible `MeshRenderer` draw descriptors per `RendererTable` slot inside `RenderWorld`,
//! refreshes moving world matrices straight from `TransformHierarchyHeader::local_to_world` with
//! zero managed calls, sorts draw keys natively, coalesces contiguous static-batched submeshes
//! (`DrawIndexRange`) and auto-GPU-instanced runs (`InstancedBatch`), and emits pre-encoded
//! `GfxStream` binary command bytes alongside exact `RenderStats` deltas.

use crate::culling::{self, ShadowSplitCullParams};
use crate::hierarchy::{
    self, HIERARCHY_FLAG_HAS_RECT, HIERARCHY_FLAG_HAS_RENDER_LINK, HIERARCHY_FLAG_RELEASED,
    NODE_FLAG_ALIVE, NODE_FLAG_WORLD_DIRTY, TransformHierarchyHeader,
};
use crate::render_world::{
    RENDERER_FLAG_ALIVE, RENDERER_FLAG_BOUNDS_DIRTY, RENDERER_FLAG_MOTION_OBJECT, RenderWorld,
    SHADOW_CASTING_SHADOWS_ONLY,
};
use std::cmp::Ordering;
use std::ptr;

pub const MAX_DRAW_TABLES: usize = 8;

pub const DRAW_SLOT_UNCACHED: u8 = 0;
pub const DRAW_SLOT_SKIP: u8 = 1;
pub const DRAW_SLOT_NATIVE: u8 = 2;
pub const DRAW_SLOT_FALLBACK: u8 = 3;

pub const ENTRY_FLAG_HAS_MODEL: u32 = 1 << 0;
pub const ENTRY_FLAG_IS_STATIC_BATCHED: u32 = 1 << 1;
pub const ENTRY_FLAG_ROOTLESS_STATIC: u32 = 1 << 2;
pub const ENTRY_FLAG_AUTO_INSTANCING: u32 = 1 << 3;

const GFX_OP_DRAW: u8 = 9;
const GFX_OP_INSTANCED_BATCH: u8 = 45;
const GFX_OP_DRAW_INDEX_RANGE: u8 = 46;
const GFX_PROP_VECTOR_KIND: u8 = 1;
const GFX_TAGGED_PASSES: i32 = -3;
const MAX_GPU_INSTANCES_PER_BATCH: usize = 64;
const IDENTITY_MATRIX: [f32; 16] = [
    1.0, 0.0, 0.0, 0.0, // col 0
    0.0, 1.0, 0.0, 0.0, // col 1
    0.0, 0.0, 1.0, 0.0, // col 2
    0.0, 0.0, 0.0, 1.0, // col 3
];

/// Per-renderer-slot cached draw descriptor metadata parallel to `RendererTable`.
#[derive(Clone, Copy)]
pub struct DrawSlotMeta {
    pub stamp: u32,
    pub kind: u8,
    pub entry_count: u16,
    pub first_entry: u32,
    pub model_header: *mut TransformHierarchyHeader,
    pub model_slot: u32,
    pub model_version: i32,
}

impl Default for DrawSlotMeta {
    fn default() -> Self {
        Self {
            stamp: 0,
            kind: DRAW_SLOT_UNCACHED,
            entry_count: 0,
            first_entry: 0,
            model_header: ptr::null_mut(),
            model_slot: 0,
            model_version: 0,
        }
    }
}

/// One resolved submesh draw descriptor stored in `DrawTable::entries`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NativeDrawEntry {
    pub mesh_handle: u64,
    pub material_handle: u64,
    pub variant_key: u64,
    pub high_key: u64,
    pub state_mat: u64,
    pub queue_key: u32,
    pub shader_id_key: u32,
    pub submesh_or_index_start: u32,
    pub submesh: i32,
    pub sb_index_start: u32,
    pub sb_index_count: u32,
    pub static_batch_root_id: i32,
    pub rendering_layer_mask: u32,
    pub queue: i32,
    pub pass_count: i32,
    pub triangles: i64,
    pub vertices: i64,
    pub flags: u32,
    pub material_slot: u32,
    pub model: [f32; 16],
}

/// Sort key matching managed `FrameBuilder.CameraContext.OpaqueStateKey` and `FastShadowKey`
/// ordering identically (`SortingLayer -> SortingOrder -> Queue -> DistBucket -> ShaderId ->
/// VariantKey -> StateBits -> MaterialId -> Mesh -> SubmeshOrIndexStart -> Sequence`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct NativeSortKey {
    pub high_key: u64,
    pub queue_dist: u64,
    pub variant_key: u64,
    pub state_mat: u64,
    pub mesh: u64,
    pub shader_id: u32,
    pub submesh_or_index_start: u32,
    /// `>= 0`: index into `DrawTable::entries`; `< 0`: `~fallback_item_index`.
    pub index: i32,
    pub _pad: i32,
    pub sequence: i64,
}

impl Ord for NativeSortKey {
    #[inline]
    fn cmp(&self, other: &Self) -> Ordering {
        self.high_key
            .cmp(&other.high_key)
            .then_with(|| self.queue_dist.cmp(&other.queue_dist))
            .then_with(|| self.shader_id.cmp(&other.shader_id))
            .then_with(|| self.variant_key.cmp(&other.variant_key))
            .then_with(|| self.state_mat.cmp(&other.state_mat))
            .then_with(|| self.mesh.cmp(&other.mesh))
            .then_with(|| {
                self.submesh_or_index_start
                    .cmp(&other.submesh_or_index_start)
            })
            .then_with(|| self.sequence.cmp(&other.sequence))
    }
}

impl PartialOrd for NativeSortKey {
    #[inline]
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Parameters controlling native non-shadow visible 3D draw collection, sorting, batching, and
/// binary `GfxStream` emission.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NativeVisibleEmitParams {
    pub stamp: u32,
    pub layer_mask: u32,
    pub rendering_layer_mask: u32,
    pub range_low: i32,
    pub range_high: i32,
    pub exclude_motion_object: u8,
    pub use_queue: u8,
    pub use_front_to_back: u8,
    pub optimize_state: u8,
    pub allow_auto_instancing: u8,
    pub srp_batcher_set_pass: u8,
    pub can_direct_emit: u8,
    /// `0` = Perspective (`sqrMagnitude`), `1` = Orthographic or CustomAxis (`dot(p - pos, axis)`).
    pub distance_axis_mode: u8,
    pub transform_measured: u8,
    pub bounds_measured: u8,
    pub _pad0: [u8; 2],
    pub cam_pos: [f32; 3],
    pub cam_axis: [f32; 3],
    pub default_rendering_layer_mask: u32,
    pub rendering_layer_str_id: u32,
    pub sequence_start: i64,
}

/// Parameters controlling native shadow key collection, sorting, batching, and binary emission.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NativeShadowEmitParams {
    pub stamp: u32,
    pub range_low: i32,
    pub range_high: i32,
    pub use_queue: u8,
    pub optimize_state: u8,
    pub allow_auto_instancing: u8,
    pub srp_batcher_set_pass: u8,
    pub can_direct_emit: u8,
    pub _pad0: [u8; 3],
    pub default_rendering_layer_mask: u32,
    /// Interned `GfxStream` string ID for `"unity_RenderingLayer"` (0 if not interned yet).
    pub rendering_layer_str_id: u32,
    pub sequence_start: i64,
}

/// One output segment of a sorted draw list: either a contiguous slice of pre-encoded `GfxStream`
/// bytes for native draws (`fallback_index < 0`) with exact `RenderStats` summary, or a single
/// managed fallback draw item index (`fallback_index >= 0`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NativeEmitSegment {
    pub byte_offset: u32,
    pub byte_len: u32,
    pub fallback_index: i32,
    pub draw_commands: u32,
    pub draws: i64,
    pub internal_set_passes: i64,
    pub triangles: i64,
    pub vertices: i64,
    pub first_material: u64,
    pub first_pass_count: i32,
    pub last_pass_count: i32,
    pub first_srp_key: u64,
    pub last_material: u64,
    pub last_srp_key: u64,
}

/// Result returned to managed `TryDrawShadowListFast` from native cull/collect/sort/emit calls.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct NativeShadowEmitResult {
    pub vis_count: u32,
    pub newly_visible_count: u32,
    pub uncached_count: u32,
    pub fallback_count: u32,
    pub native_key_count: u32,
    pub emitted_direct: u32,
    pub needs_rlm_string_id: u32,
    pub stream_bytes_len: u32,
    pub segment_count: u32,
    pub used_materials_count: u32,
    pub used_meshes_count: u32,
    pub used_mat_slots_count: u32,
    pub next_sequence: i64,
    pub stream_bytes_ptr: *const u8,
    pub segments_ptr: *const NativeEmitSegment,
    pub used_materials_ptr: *const u64,
    pub used_meshes_ptr: *const u64,
    pub used_mat_slots_ptr: *const u32,
    pub vis_ptr: *const u32,
    pub newly_visible_ptr: *const u32,
    pub uncached_ptr: *const u32,
    pub fallback_ptr: *const u32,
}

impl Default for NativeShadowEmitResult {
    fn default() -> Self {
        Self {
            vis_count: 0,
            newly_visible_count: 0,
            uncached_count: 0,
            fallback_count: 0,
            native_key_count: 0,
            emitted_direct: 0,
            needs_rlm_string_id: 0,
            stream_bytes_len: 0,
            segment_count: 0,
            used_materials_count: 0,
            used_meshes_count: 0,
            used_mat_slots_count: 0,
            next_sequence: 0,
            stream_bytes_ptr: ptr::null(),
            segments_ptr: ptr::null(),
            used_materials_ptr: ptr::null(),
            used_meshes_ptr: ptr::null(),
            used_mat_slots_ptr: ptr::null(),
            vis_ptr: ptr::null(),
            newly_visible_ptr: ptr::null(),
            uncached_ptr: ptr::null(),
            fallback_ptr: ptr::null(),
        }
    }
}

/// Native SoA draw table and reusable scratch buffers owned by [`RenderWorld`].
#[derive(Default)]
pub struct DrawTable {
    pub stamp: u32,
    pub slots: Vec<DrawSlotMeta>,
    pub entries: Vec<NativeDrawEntry>,
    pub vis_scratch: Vec<u32>,
    pub new_vis_scratch: Vec<u32>,
    pub uncached_scratch: Vec<u32>,
    pub fallback_scratch: Vec<u32>,
    pub sort_keys: Vec<NativeSortKey>,
    pub stream_bytes: Vec<u8>,
    pub segments: Vec<NativeEmitSegment>,
    pub used_materials: Vec<u64>,
    pub used_meshes: Vec<u64>,
    pub used_mat_slots: Vec<u32>,
    used_mat_slot_marks: Vec<u32>,
    used_mat_slot_gen: u32,
}

// SAFETY: `DrawTable` lives inside `RenderWorld` behind its global `Mutex` and is only accessed
// on the main thread (or synchronized test threads).
unsafe impl Send for DrawTable {}

impl DrawTable {
    /// Resets cached entries for a new structural stamp without freeing backing capacities.
    pub fn reset(&mut self, stamp: u32) {
        self.stamp = stamp;
        self.entries.clear();
        if stamp == 0 {
            self.slots.clear();
        }
    }

    /// Invalidates a single renderer slot (called on `RendererTable::remove`).
    #[inline]
    pub fn invalidate_slot(&mut self, slot: usize) {
        if let Some(meta) = self.slots.get_mut(slot) {
            meta.stamp = 0;
            meta.kind = DRAW_SLOT_UNCACHED;
            meta.entry_count = 0;
            meta.model_header = ptr::null_mut();
        }
    }

    /// Scrubs references to a transform hierarchy header that is about to be destroyed.
    pub fn scrub_transform_header(&mut self, header: *mut TransformHierarchyHeader) {
        for meta in &mut self.slots {
            if meta.model_header == header {
                meta.stamp = 0;
                meta.kind = DRAW_SLOT_UNCACHED;
                meta.entry_count = 0;
                meta.model_header = ptr::null_mut();
            }
        }
    }

    /// Clears all cached slots and entries (called on `RendererTable::compact` / `reset_all`).
    pub fn clear_all(&mut self) {
        self.stamp = 0;
        self.slots.clear();
        self.entries.clear();
        self.sort_keys.clear();
        self.stream_bytes.clear();
        self.segments.clear();
        self.used_materials.clear();
        self.used_meshes.clear();
        self.used_mat_slots.clear();
    }

    /// Updates the GPU material handle across all cached entries referencing `material_slot`
    /// without invalidating the table.
    pub fn update_material_handle(&mut self, material_slot: u32, new_handle: u64) {
        for entry in &mut self.entries {
            if entry.material_slot == material_slot {
                entry.material_handle = new_handle;
            }
        }
    }

    /// Stores one renderer slot's cached state and optional draw entries, and optionally appends
    /// in-range entries to the active `sort_keys` scratch buffer.
    #[allow(clippy::too_many_arguments)]
    pub fn set_slot(
        &mut self,
        slot: u32,
        stamp: u32,
        kind: u8,
        model_header: *mut TransformHierarchyHeader,
        model_slot: u32,
        model_version: i32,
        entries: &[NativeDrawEntry],
        append_keys: bool,
        range_low: i32,
        range_high: i32,
        use_queue: bool,
        dist_bucket_key: u32,
        sequence: &mut i64,
    ) {
        if !model_header.is_null() {
            // SAFETY: `model_header` is live while registered by the caller; setting this bit
            // ensures `TransformWorld::destroy_hierarchy` scrubs `DrawTable` before freeing it.
            unsafe {
                (*model_header).flags |= HIERARCHY_FLAG_HAS_RENDER_LINK;
            }
        }
        let s = slot as usize;
        if s >= self.slots.len() {
            self.slots.resize(s + 1, DrawSlotMeta::default());
        }
        let first_entry = self.entries.len() as u32;
        if kind == DRAW_SLOT_NATIVE && !entries.is_empty() {
            self.entries.extend_from_slice(entries);
            if append_keys {
                for (offset, e) in entries.iter().enumerate() {
                    if e.queue >= range_low && e.queue <= range_high {
                        let seq = *sequence;
                        *sequence += 1;
                        let qk = if use_queue { e.queue_key } else { 0x8000_0000 };
                        self.sort_keys.push(NativeSortKey {
                            high_key: e.high_key,
                            queue_dist: ((qk as u64) << 32) | (dist_bucket_key as u64),
                            variant_key: e.variant_key,
                            state_mat: e.state_mat,
                            mesh: e.mesh_handle,
                            shader_id: e.shader_id_key,
                            submesh_or_index_start: e.submesh_or_index_start,
                            index: (first_entry as i32) + (offset as i32),
                            _pad: 0,
                            sequence: seq,
                        });
                    }
                }
            }
        }
        self.slots[s] = DrawSlotMeta {
            stamp,
            kind,
            entry_count: if kind == DRAW_SLOT_NATIVE {
                entries.len().min(u16::MAX as usize) as u16
            } else {
                0
            },
            first_entry,
            model_header,
            model_slot,
            model_version,
        };
    }

    #[inline]
    fn begin_used_mat_slot_tracking(&mut self) {
        self.used_mat_slots.clear();
        self.used_mat_slot_gen = self.used_mat_slot_gen.wrapping_add(1);
        if self.used_mat_slot_gen == 0 {
            self.used_mat_slot_marks.fill(0);
            self.used_mat_slot_gen = 1;
        }
    }

    #[inline]
    fn mark_used_mat_slot(&mut self, mat_slot: u32) {
        let idx = mat_slot as usize;
        if idx >= self.used_mat_slot_marks.len() {
            self.used_mat_slot_marks.resize(idx + 1, 0);
        }
        if self.used_mat_slot_marks[idx] != self.used_mat_slot_gen {
            self.used_mat_slot_marks[idx] = self.used_mat_slot_gen;
            self.used_mat_slots.push(mat_slot);
        }
    }

    /// Refreshes a slot's cached world matrix directly from `TransformWorld` when its transform
    /// version has changed. Returns `false` if the hierarchy/node was released or destroyed.
    #[inline]
    unsafe fn refresh_slot_transform(&mut self, slot: usize, transform_measured: bool) -> bool {
        let meta = self.slots[slot];
        if meta.model_header.is_null() {
            return true;
        }
        // SAFETY: `model_header` points to a pinned `TransformHierarchyHeader` kept alive while
        // the renderer's transform exists; released headers keep `HIERARCHY_FLAG_RELEASED` set.
        unsafe {
            let header = &mut *meta.model_header;
            if (header.flags & (HIERARCHY_FLAG_RELEASED | HIERARCHY_FLAG_HAS_RECT)) != 0
                || meta.model_slot >= header.count
            {
                return false;
            }
            let tslot = meta.model_slot as usize;
            let nflags = *header.node_flags.add(tslot);
            if (nflags & NODE_FLAG_ALIVE) == 0 {
                return false;
            }
            if (nflags & NODE_FLAG_WORLD_DIRTY) != 0 {
                hierarchy::ensure_world(header, meta.model_slot, transform_measured);
            }
            let ver = *header.versions.add(tslot);
            if ver != meta.model_version {
                let model = *header.local_to_world.add(tslot);
                let mirrored = determinant3(&model) < 0.0;
                self.slots[slot].model_version = ver;
                let start = meta.first_entry as usize;
                let end = start + meta.entry_count as usize;
                for entry in &mut self.entries[start..end] {
                    entry.model = model;
                    let key_mirrored =
                        if entry.sb_index_count > 0 && (entry.flags & ENTRY_FLAG_HAS_MODEL) == 0 {
                            false
                        } else {
                            mirrored
                        };
                    entry.state_mat =
                        (entry.state_mat & !(1u64 << 32)) | ((key_mirrored as u64) << 32);
                }
            }
        }
        true
    }

    fn emit_sorted_segments(
        &mut self,
        params: &NativeShadowEmitParams,
        next_sequence: i64,
        out: &mut NativeShadowEmitResult,
    ) {
        self.stream_bytes.clear();
        self.segments.clear();
        self.used_materials.clear();
        self.used_meshes.clear();
        self.begin_used_mat_slot_tracking();

        let key_count = self.sort_keys.len();
        if key_count == 0 {
            out.next_sequence = next_sequence;
            return;
        }
        if params.optimize_state != 0 && key_count > 1 {
            self.sort_keys.sort_unstable();
        }

        let allow_auto_inst = params.allow_auto_instancing != 0;
        let srp_set_pass = params.srp_batcher_set_pass != 0;
        let default_rlm = params.default_rendering_layer_mask;
        let rlm_str_id = params.rendering_layer_str_id;

        // First check whether any emitted native entry needs a non-default renderingLayerMask
        // property when the caller hasn't interned `"unity_RenderingLayer"` into `GfxStream` yet.
        if rlm_str_id == 0 {
            for k in &self.sort_keys {
                if k.index >= 0 {
                    let e = &self.entries[k.index as usize];
                    if e.rendering_layer_mask != default_rlm {
                        out.needs_rlm_string_id = 1;
                        out.next_sequence = next_sequence;
                        return;
                    }
                }
            }
        }

        let mut last_used_mat = 0u64;
        let mut last_used_mesh = 0u64;
        let mut seg_open = false;
        let mut seg = NativeEmitSegment::default();
        let mut seg_prev_mat = 0u64;
        let mut seg_prev_pass = i32::MIN;
        let mut seg_prev_srp = 0u64;

        let mut i = 0usize;
        while i < key_count {
            let key = self.sort_keys[i];
            if key.index < 0 {
                if seg_open {
                    seg.byte_len = (self.stream_bytes.len() as u32) - seg.byte_offset;
                    self.segments.push(seg);
                    seg_open = false;
                }
                self.segments.push(NativeEmitSegment {
                    fallback_index: !key.index,
                    ..Default::default()
                });
                i += 1;
                continue;
            }

            if !seg_open {
                seg_open = true;
                seg = NativeEmitSegment {
                    byte_offset: self.stream_bytes.len() as u32,
                    byte_len: 0,
                    fallback_index: -1,
                    draw_commands: 0,
                    draws: 0,
                    internal_set_passes: 0,
                    triangles: 0,
                    vertices: 0,
                    first_material: 0,
                    first_pass_count: 0,
                    last_pass_count: 0,
                    first_srp_key: 0,
                    last_material: 0,
                    last_srp_key: 0,
                };
            }

            let head = self.entries[key.index as usize];
            let head_mat = head.material_handle;
            let head_mesh = head.mesh_handle;
            let head_rlm = head.rendering_layer_mask;
            let head_mirrored = ((key.state_mat >> 32) & 1) != 0;

            let mut draw_mode = 0u32;
            let mut total_tris = head.triangles;
            let mut total_verts = head.vertices;
            let mut batch_len = 1usize;

            // Path 1: Coalesce consecutive contiguous static-batched draws.
            if head.sb_index_count > 0 && i + 1 < key_count {
                let mut batch_count = head.sb_index_count;
                let batch_start = head.sb_index_start;
                for j in (i + 1)..key_count {
                    let nk = self.sort_keys[j];
                    if nk.index < 0 {
                        break;
                    }
                    let next = &self.entries[nk.index as usize];
                    if next.material_handle != head_mat
                        || next.mesh_handle != head_mesh
                        || next.sb_index_count == 0
                        || next.sb_index_start != batch_start + batch_count
                        || next.rendering_layer_mask != head_rlm
                        || next.static_batch_root_id != head.static_batch_root_id
                    {
                        break;
                    }
                    batch_count += next.sb_index_count;
                    total_tris += next.triangles;
                    total_verts += next.vertices;
                    batch_len += 1;
                }
                if batch_len >= 2 {
                    encode_draw_index_range(&mut self.stream_bytes, batch_start, batch_count, 0);
                    let model = if (head.flags & ENTRY_FLAG_HAS_MODEL) != 0 {
                        &head.model
                    } else {
                        &IDENTITY_MATRIX
                    };
                    encode_draw(
                        &mut self.stream_bytes,
                        head_mesh,
                        head.submesh,
                        head_mat,
                        model,
                        head_rlm,
                        default_rlm,
                        rlm_str_id,
                    );
                }
            }

            // Path 2: Auto-instance consecutive compatible non-static-batched MeshRenderers.
            if batch_len == 1
                && allow_auto_inst
                && (head.flags & ENTRY_FLAG_IS_STATIC_BATCHED) == 0
                && head.sb_index_count == 0
                && (head.flags & ENTRY_FLAG_AUTO_INSTANCING) != 0
                && i + 1 < key_count
            {
                let max_end = key_count.min(i + MAX_GPU_INSTANCES_PER_BATCH);
                for j in (i + 1)..max_end {
                    let nk = self.sort_keys[j];
                    if nk.index < 0 {
                        break;
                    }
                    let next = &self.entries[nk.index as usize];
                    if next.material_handle != head_mat
                        || next.mesh_handle != head_mesh
                        || next.submesh != head.submesh
                        || (next.flags & ENTRY_FLAG_IS_STATIC_BATCHED) != 0
                        || next.sb_index_count != 0
                        || (((nk.state_mat >> 32) & 1) != 0) != head_mirrored
                        || next.rendering_layer_mask != head_rlm
                    {
                        break;
                    }
                    total_tris += next.triangles;
                    total_verts += next.vertices;
                    batch_len += 1;
                }
                if batch_len >= 2 {
                    draw_mode = 1;
                    encode_instanced_batch_models(
                        &mut self.stream_bytes,
                        &self.entries,
                        &self.sort_keys[i..i + batch_len],
                    );
                    let model = if (head.flags & ENTRY_FLAG_HAS_MODEL) != 0 {
                        &head.model
                    } else {
                        &IDENTITY_MATRIX
                    };
                    encode_draw(
                        &mut self.stream_bytes,
                        head_mesh,
                        head.submesh,
                        head_mat,
                        model,
                        head_rlm,
                        default_rlm,
                        rlm_str_id,
                    );
                }
            }

            // Path 3: Single MeshRenderer draw.
            if batch_len == 1 {
                let model = if (head.flags & ENTRY_FLAG_HAS_MODEL) != 0 {
                    &head.model
                } else {
                    &IDENTITY_MATRIX
                };
                encode_draw(
                    &mut self.stream_bytes,
                    head_mesh,
                    head.submesh,
                    head_mat,
                    model,
                    head_rlm,
                    default_rlm,
                    rlm_str_id,
                );
            }

            // Deduplicate emitted handles for `GfxStream` pending sets and profiler tracking.
            if head_mat != last_used_mat {
                self.used_materials.push(head_mat);
                last_used_mat = head_mat;
            }
            if head_mesh != last_used_mesh {
                self.used_meshes.push(head_mesh);
                last_used_mesh = head_mesh;
            }
            if head.pass_count > 0 {
                self.mark_used_mat_slot(head.material_slot);
            }

            // Exact RenderStats tracking matching `RenderStats.DrawFast`.
            let srp_key = if srp_set_pass {
                mix_srp_set_pass_key(key.variant_key, head_mirrored, draw_mode)
            } else {
                0
            };
            seg.draw_commands += 1;
            let passes = head.pass_count;
            if passes > 0 {
                let p64 = passes as i64;
                if total_tris > 0 {
                    seg.triangles += total_tris * p64;
                }
                if total_verts > 0 {
                    seg.vertices += total_verts * p64;
                }
                seg.draws += p64;
                if seg.first_pass_count == 0 {
                    seg.first_material = head_mat;
                    seg.first_pass_count = passes;
                    seg.first_srp_key = srp_key;
                    if passes > 1 {
                        seg_prev_mat = head_mat;
                        seg_prev_pass = i32::MIN + 1; // SeveralPasses
                        seg_prev_srp = 0;
                    } else {
                        seg_prev_mat = head_mat;
                        seg_prev_pass = GFX_TAGGED_PASSES;
                        seg_prev_srp = srp_key;
                    }
                } else if passes > 1 {
                    seg.internal_set_passes += p64;
                    seg_prev_mat = head_mat;
                    seg_prev_pass = i32::MIN + 1;
                    seg_prev_srp = 0;
                } else {
                    let same_mat = head_mat == seg_prev_mat
                        && GFX_TAGGED_PASSES == seg_prev_pass
                        && (srp_key == 0 || srp_key == seg_prev_srp);
                    let same_srp = srp_key != 0
                        && srp_key == seg_prev_srp
                        && GFX_TAGGED_PASSES == seg_prev_pass;
                    if same_mat {
                        // no SetPass change
                    } else if same_srp {
                        seg_prev_mat = head_mat;
                    } else {
                        seg.internal_set_passes += 1;
                        seg_prev_mat = head_mat;
                        seg_prev_pass = GFX_TAGGED_PASSES;
                        seg_prev_srp = srp_key;
                    }
                }
                seg.last_material = seg_prev_mat;
                seg.last_pass_count = if seg_prev_pass == i32::MIN + 1 { 2 } else { 1 };
                seg.last_srp_key = seg_prev_srp;
            }

            i += batch_len;
        }

        if seg_open {
            seg.byte_len = (self.stream_bytes.len() as u32) - seg.byte_offset;
            self.segments.push(seg);
        }

        out.emitted_direct = 1;
        out.stream_bytes_len = self.stream_bytes.len() as u32;
        out.stream_bytes_ptr = self.stream_bytes.as_ptr();
        out.segment_count = self.segments.len() as u32;
        out.segments_ptr = self.segments.as_ptr();
        out.used_materials_count = self.used_materials.len() as u32;
        out.used_materials_ptr = self.used_materials.as_ptr();
        out.used_meshes_count = self.used_meshes.len() as u32;
        out.used_meshes_ptr = self.used_meshes.as_ptr();
        out.used_mat_slots_count = self.used_mat_slots.len() as u32;
        out.used_mat_slots_ptr = self.used_mat_slots.as_ptr();
        out.next_sequence = next_sequence;
    }
}

/// Culls one shadow split, refreshes cached `TransformWorld` matrices, collects native sort keys,
/// and when pure-native immediately sorts, coalesces, and encodes binary `GfxStream` commands.
pub unsafe fn cull_and_emit_shadow_split(
    rw: &mut RenderWorld,
    table_id: u32,
    cull_params: &ShadowSplitCullParams,
    emit_params: &NativeShadowEmitParams,
) -> NativeShadowEmitResult {
    let mut out = NativeShadowEmitResult {
        next_sequence: emit_params.sequence_start,
        ..Default::default()
    };

    let live_cap = rw.renderers.flags.len().max(1);
    let (mut vis, mut new_vis) = {
        let dt = rw.draw_table_mut(table_id);
        (
            std::mem::take(&mut dt.vis_scratch),
            std::mem::take(&mut dt.new_vis_scratch),
        )
    };
    if vis.len() < live_cap {
        vis.resize(live_cap, 0);
    }
    if new_vis.len() < live_cap {
        new_vis.resize(live_cap, 0);
    }

    let counts = culling::cull_shadow_split(rw, cull_params, &mut vis, &mut new_vis);

    let vis_count = counts.visible_count as usize;
    let new_count = counts.newly_visible_count as usize;
    let dt = rw.draw_table_mut(table_id);
    dt.vis_scratch = vis;
    dt.new_vis_scratch = new_vis;

    out.vis_count = vis_count as u32;
    out.newly_visible_count = new_count as u32;
    out.vis_ptr = dt.vis_scratch.as_ptr();
    out.newly_visible_ptr = dt.new_vis_scratch.as_ptr();

    dt.uncached_scratch.clear();
    dt.fallback_scratch.clear();
    dt.sort_keys.clear();

    // When any renderer became newly visible, caller must deliver `OnBecameVisible` callbacks
    // before reading transforms/materials (callbacks may mutate transforms or trigger nested renders).
    if new_count > 0 || vis_count == 0 {
        return out;
    }

    let stamp = emit_params.stamp;
    let range_low = emit_params.range_low;
    let range_high = emit_params.range_high;
    let use_queue = emit_params.use_queue != 0;
    let transform_measured = cull_params.transform_measured != 0;
    let mut sequence = emit_params.sequence_start;
    const ZERO_DIST_KEY: u32 = 0x8000_0000;

    for idx in 0..vis_count {
        let slot = dt.vis_scratch[idx] as usize;
        if slot >= dt.slots.len() || dt.slots[slot].stamp != stamp {
            dt.uncached_scratch.push(slot as u32);
            continue;
        }
        match dt.slots[slot].kind {
            DRAW_SLOT_NATIVE => {
                // SAFETY: `refresh_slot_transform` validates header released/count/alive flags.
                if !unsafe { dt.refresh_slot_transform(slot, transform_measured) } {
                    dt.uncached_scratch.push(slot as u32);
                    continue;
                }
                let meta = dt.slots[slot];
                let start = meta.first_entry as usize;
                let end = start + meta.entry_count as usize;
                for di in start..end {
                    let e = &dt.entries[di];
                    if e.queue >= range_low && e.queue <= range_high {
                        let seq = sequence;
                        sequence += 1;
                        let qk = if use_queue { e.queue_key } else { 0x8000_0000 };
                        dt.sort_keys.push(NativeSortKey {
                            high_key: e.high_key,
                            queue_dist: ((qk as u64) << 32) | (ZERO_DIST_KEY as u64),
                            variant_key: e.variant_key,
                            state_mat: e.state_mat,
                            mesh: e.mesh_handle,
                            shader_id: e.shader_id_key,
                            submesh_or_index_start: e.submesh_or_index_start,
                            index: di as i32,
                            _pad: 0,
                            sequence: seq,
                        });
                    }
                }
            }
            DRAW_SLOT_SKIP => {}
            DRAW_SLOT_FALLBACK => {
                dt.fallback_scratch.push(slot as u32);
            }
            _ => {
                dt.uncached_scratch.push(slot as u32);
            }
        }
    }

    out.uncached_count = dt.uncached_scratch.len() as u32;
    out.uncached_ptr = dt.uncached_scratch.as_ptr();
    out.fallback_count = dt.fallback_scratch.len() as u32;
    out.fallback_ptr = dt.fallback_scratch.as_ptr();
    out.native_key_count = dt.sort_keys.len() as u32;
    out.next_sequence = sequence;

    if emit_params.can_direct_emit != 0
        && dt.uncached_scratch.is_empty()
        && dt.fallback_scratch.is_empty()
    {
        dt.emit_sorted_segments(emit_params, sequence, &mut out);
    }

    out
}

/// Filters camera-visible `RenderWorld` slots for a non-shadow 3D `DrawRendererList` pass,
/// refreshes moving `TransformWorld` matrices, computes optional quantized front-to-back distance
/// buckets, collects native sort keys, and when pure-native immediately sorts, coalesces, and
/// encodes binary `GfxStream` commands.
pub unsafe fn collect_and_emit_visible(
    rw: &mut RenderWorld,
    table_id: u32,
    visible_slots: &[u32],
    params: &NativeVisibleEmitParams,
) -> NativeShadowEmitResult {
    let mut out = NativeShadowEmitResult {
        next_sequence: params.sequence_start,
        ..Default::default()
    };

    let t_idx = (table_id as usize).min(MAX_DRAW_TABLES - 1);
    if t_idx >= rw.draw_tables.len() {
        rw.draw_tables.resize_with(t_idx + 1, DrawTable::default);
    }

    let renderers = &mut rw.renderers;
    let dt = &mut rw.draw_tables[t_idx];
    dt.uncached_scratch.clear();
    dt.fallback_scratch.clear();
    dt.sort_keys.clear();

    let stamp = params.stamp;
    let layer_mask = params.layer_mask;
    let rlm_mask = params.rendering_layer_mask;
    let exclude_motion = params.exclude_motion_object != 0;
    let range_low = params.range_low;
    let range_high = params.range_high;
    let use_queue = params.use_queue != 0;
    let use_ftb = params.use_front_to_back != 0;
    let axis_mode = params.distance_axis_mode;
    let cam_pos = params.cam_pos;
    let cam_axis = params.cam_axis;
    let transform_measured = params.transform_measured != 0;
    let bounds_measured = params.bounds_measured != 0;
    let mut sequence = params.sequence_start;
    let r_len = renderers.flags.len();
    const ZERO_DIST_KEY: u32 = 0x8000_0000;

    for &raw_slot in visible_slots {
        let slot = raw_slot as usize;
        if slot >= r_len {
            continue;
        }
        let flags = renderers.flags[slot];
        if (flags & RENDERER_FLAG_ALIVE) == 0 {
            continue;
        }
        if renderers.shadow_modes[slot] == SHADOW_CASTING_SHADOWS_ONLY {
            continue;
        }
        let layer = renderers.layers[slot];
        if (layer_mask & (1u32 << (layer & 31))) == 0 {
            continue;
        }
        if (rlm_mask & renderers.rendering_layer_masks[slot]) == 0 {
            continue;
        }
        if exclude_motion && (flags & RENDERER_FLAG_MOTION_OBJECT) != 0 {
            continue;
        }
        if slot >= dt.slots.len() || dt.slots[slot].stamp != stamp {
            dt.uncached_scratch.push(raw_slot);
            continue;
        }
        match dt.slots[slot].kind {
            DRAW_SLOT_NATIVE => {
                // SAFETY: `refresh_slot_transform` validates header released/count/alive flags.
                if !unsafe { dt.refresh_slot_transform(slot, transform_measured) } {
                    dt.uncached_scratch.push(raw_slot);
                    continue;
                }
                let dist_key = if use_ftb {
                    let center = if (renderers.flags[slot] & RENDERER_FLAG_BOUNDS_DIRTY) != 0 {
                        renderers
                            .get_world_bounds(raw_slot, transform_measured, bounds_measured)
                            .map_or(
                                [
                                    renderers.world_cx[slot],
                                    renderers.world_cy[slot],
                                    renderers.world_cz[slot],
                                ],
                                |(c, _)| c,
                            )
                    } else {
                        [
                            renderers.world_cx[slot],
                            renderers.world_cy[slot],
                            renderers.world_cz[slot],
                        ]
                    };
                    let dx = center[0] - cam_pos[0];
                    let dy = center[1] - cam_pos[1];
                    let dz = center[2] - cam_pos[2];
                    let dist = if axis_mode != 0 {
                        dx * cam_axis[0] + dy * cam_axis[1] + dz * cam_axis[2]
                    } else {
                        dx * dx + dy * dy + dz * dz
                    };
                    (quantize_opaque_distance(dist) as u32) ^ 0x8000_0000
                } else {
                    ZERO_DIST_KEY
                };
                let meta = dt.slots[slot];
                let start = meta.first_entry as usize;
                let end = start + meta.entry_count as usize;
                for di in start..end {
                    let e = &dt.entries[di];
                    if e.queue >= range_low && e.queue <= range_high {
                        let seq = sequence;
                        sequence += 1;
                        let qk = if use_queue { e.queue_key } else { 0x8000_0000 };
                        dt.sort_keys.push(NativeSortKey {
                            high_key: e.high_key,
                            queue_dist: ((qk as u64) << 32) | (dist_key as u64),
                            variant_key: e.variant_key,
                            state_mat: e.state_mat,
                            mesh: e.mesh_handle,
                            shader_id: e.shader_id_key,
                            submesh_or_index_start: e.submesh_or_index_start,
                            index: di as i32,
                            _pad: 0,
                            sequence: seq,
                        });
                    }
                }
            }
            DRAW_SLOT_SKIP => {}
            DRAW_SLOT_FALLBACK => {
                dt.fallback_scratch.push(raw_slot);
            }
            _ => {
                dt.uncached_scratch.push(raw_slot);
            }
        }
    }

    out.vis_count = visible_slots.len() as u32;
    out.uncached_count = dt.uncached_scratch.len() as u32;
    out.uncached_ptr = dt.uncached_scratch.as_ptr();
    out.fallback_count = dt.fallback_scratch.len() as u32;
    out.fallback_ptr = dt.fallback_scratch.as_ptr();
    out.native_key_count = dt.sort_keys.len() as u32;
    out.next_sequence = sequence;

    if params.can_direct_emit != 0
        && dt.uncached_scratch.is_empty()
        && dt.fallback_scratch.is_empty()
    {
        let emit_params = NativeShadowEmitParams {
            stamp: params.stamp,
            range_low: params.range_low,
            range_high: params.range_high,
            use_queue: params.use_queue,
            optimize_state: params.optimize_state,
            allow_auto_instancing: params.allow_auto_instancing,
            srp_batcher_set_pass: params.srp_batcher_set_pass,
            can_direct_emit: params.can_direct_emit,
            _pad0: [0; 3],
            default_rendering_layer_mask: params.default_rendering_layer_mask,
            rendering_layer_str_id: params.rendering_layer_str_id,
            sequence_start: sequence,
        };
        dt.emit_sorted_segments(&emit_params, sequence, &mut out);
    }

    out
}

/// Appends optional managed fallback sort keys to the active native `sort_keys`, sorts the
/// combined draw list natively, and emits pre-encoded `GfxStream` segments interleaved with
/// fallback indices.
pub fn sort_and_emit_mixed(
    rw: &mut RenderWorld,
    table_id: u32,
    emit_params: &NativeShadowEmitParams,
    fallback_keys: &[NativeSortKey],
) -> NativeShadowEmitResult {
    let dt = rw.draw_table_mut(table_id);
    if !fallback_keys.is_empty() {
        dt.sort_keys.extend_from_slice(fallback_keys);
    }
    let mut out = NativeShadowEmitResult {
        native_key_count: dt.sort_keys.len() as u32,
        next_sequence: emit_params.sequence_start,
        ..Default::default()
    };
    dt.emit_sorted_segments(emit_params, emit_params.sequence_start, &mut out);
    out
}

#[inline]
fn quantize_opaque_distance(d: f32) -> i32 {
    if d.is_nan() {
        i32::MIN
    } else if d <= 0.0 {
        0
    } else {
        (d.to_bits() as i32) >> 25
    }
}

#[inline]
fn determinant3(m: &[f32; 16]) -> f32 {
    m[0] * (m[5] * m[10] - m[9] * m[6]) - m[4] * (m[1] * m[10] - m[9] * m[2])
        + m[8] * (m[1] * m[6] - m[5] * m[2])
}

#[inline]
fn mix_srp_set_pass_key(variant_key: u64, winding_flip: bool, draw_mode: u32) -> u64 {
    if variant_key == 0 {
        return 0;
    }
    let mix = ((draw_mode << 1) | u32::from(winding_flip)) as u64;
    let h = (variant_key ^ mix).wrapping_mul(1_099_511_628_211);
    if h == 0 { 1 } else { h }
}

#[inline]
fn encode_draw_index_range(
    buf: &mut Vec<u8>,
    first_index: u32,
    index_count: u32,
    base_vertex: i32,
) {
    buf.reserve(13);
    buf.push(GFX_OP_DRAW_INDEX_RANGE);
    buf.extend_from_slice(&first_index.to_le_bytes());
    buf.extend_from_slice(&index_count.to_le_bytes());
    buf.extend_from_slice(&base_vertex.to_le_bytes());
}

#[inline]
fn encode_instanced_batch_models(
    buf: &mut Vec<u8>,
    entries: &[NativeDrawEntry],
    keys: &[NativeSortKey],
) {
    let count = keys.len() as u32;
    buf.reserve(6 + keys.len() * 64);
    buf.push(GFX_OP_INSTANCED_BATCH);
    buf.extend_from_slice(&count.to_le_bytes());
    buf.push(0u8); // flags: matrices only
    for k in keys {
        let e = &entries[k.index as usize];
        let m = if (e.flags & ENTRY_FLAG_HAS_MODEL) != 0 {
            &e.model
        } else {
            &IDENTITY_MATRIX
        };
        for &f in m {
            buf.extend_from_slice(&f.to_le_bytes());
        }
    }
}

#[allow(clippy::too_many_arguments)]
#[inline]
fn encode_draw(
    buf: &mut Vec<u8>,
    mesh: u64,
    submesh: i32,
    material: u64,
    model: &[f32; 16],
    rendering_layer_mask: u32,
    default_rlm: u32,
    rlm_str_id: u32,
) {
    let custom_rlm = rendering_layer_mask != default_rlm;
    let mut raw = [0u8; 155];
    raw[0] = GFX_OP_DRAW;
    raw[1..9].copy_from_slice(&mesh.to_le_bytes());
    raw[9..13].copy_from_slice(&submesh.to_le_bytes());
    raw[13..21].copy_from_slice(&material.to_le_bytes());
    raw[21..25].copy_from_slice(&GFX_TAGGED_PASSES.to_le_bytes());
    for (i, &f) in model.iter().enumerate() {
        let off = 25 + i * 4;
        raw[off..off + 4].copy_from_slice(&f.to_le_bytes());
    }
    // color = Color.white (1, 1, 1, 1)
    let one = 1.0f32.to_le_bytes();
    raw[89..93].copy_from_slice(&one);
    raw[93..97].copy_from_slice(&one);
    raw[97..101].copy_from_slice(&one);
    raw[101..105].copy_from_slice(&one);
    // mainTexture = 0 (105..113), flags = 0 (113), clip = 0 (114..130) are already zeroed.
    if custom_rlm {
        raw[130..134].copy_from_slice(&1u32.to_le_bytes());
        raw[134..138].copy_from_slice(&rlm_str_id.to_le_bytes());
        raw[138] = GFX_PROP_VECTOR_KIND;
        raw[139..143].copy_from_slice(&rendering_layer_mask.to_le_bytes());
        buf.extend_from_slice(&raw);
    } else {
        buf.extend_from_slice(&raw[..134]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hierarchy::{self, NODE_FLAG_WORLD_DIRTY};

    fn make_entry(
        mesh: u64,
        submesh: i32,
        mat: u64,
        mat_id: u32,
        variant: u64,
        sb_start: u32,
        sb_count: u32,
        flags: u32,
        rlm: u32,
    ) -> NativeDrawEntry {
        NativeDrawEntry {
            mesh_handle: mesh,
            material_handle: mat,
            variant_key: variant,
            high_key: 0,
            state_mat: (mat_id ^ 0x8000_0000) as u64,
            queue_key: 2000u32 ^ 0x8000_0000,
            shader_id_key: 1u32 ^ 0x8000_0000,
            submesh_or_index_start: if sb_count > 0 {
                sb_start
            } else {
                submesh as u32
            },
            submesh,
            sb_index_start: sb_start,
            sb_index_count: sb_count,
            static_batch_root_id: 0,
            rendering_layer_mask: rlm,
            queue: 2000,
            pass_count: 1,
            triangles: 12,
            vertices: 24,
            flags,
            material_slot: 0,
            model: IDENTITY_MATRIX,
        }
    }

    #[test]
    fn static_batch_coalescing_and_controls() {
        let mut rw = RenderWorld::default();
        rw.draw_table_mut(0).reset(1);
        let mut seq = 1i64;
        // Two contiguous static-batched draws with same material/mesh/root/rlm -> coalesced into 1 DrawIndexRange + 1 Draw.
        let e0 = make_entry(100, 0, 200, 1, 77, 0, 36, ENTRY_FLAG_IS_STATIC_BATCHED, 1);
        let e1 = make_entry(100, 1, 200, 1, 77, 36, 36, ENTRY_FLAG_IS_STATIC_BATCHED, 1);
        // Control: non-contiguous index start (100 != 72) must NOT coalesce.
        let e2 = make_entry(100, 2, 200, 1, 77, 100, 36, ENTRY_FLAG_IS_STATIC_BATCHED, 1);
        for (slot, entry) in [e0, e1, e2].into_iter().enumerate() {
            rw.draw_table_mut(0).set_slot(
                slot as u32,
                1,
                DRAW_SLOT_NATIVE,
                ptr::null_mut(),
                0,
                0,
                &[entry],
                true,
                0,
                5000,
                true,
                0x8000_0000,
                &mut seq,
            );
        }

        let params = NativeShadowEmitParams {
            stamp: 1,
            range_low: 0,
            range_high: 5000,
            use_queue: 1,
            optimize_state: 1,
            allow_auto_instancing: 1,
            srp_batcher_set_pass: 1,
            can_direct_emit: 1,
            default_rendering_layer_mask: 1,
            rendering_layer_str_id: 5,
            sequence_start: seq,
            ..Default::default()
        };
        let res = sort_and_emit_mixed(&mut rw, 0, &params, &[]);
        assert_eq!(res.emitted_direct, 1);
        assert_eq!(res.segment_count, 1);
        let dt = rw.draw_table_mut(0);
        let seg = dt.segments[0];
        assert_eq!(seg.draw_commands, 2); // 1 coalesced + 1 non-contiguous control
        assert_eq!(seg.draws, 2);
        assert_eq!(seg.internal_set_passes, 0);
        assert_eq!(seg.triangles, 36);
        assert_eq!(seg.vertices, 72);
        // Expected bytes: (13 DrawIndexRange + 134 Draw) + (134 Draw) = 281 bytes.
        assert_eq!(res.stream_bytes_len, 13 + 134 + 134);
        assert_eq!(dt.stream_bytes[0], GFX_OP_DRAW_INDEX_RANGE);
        let coalesced_count = u32::from_le_bytes(dt.stream_bytes[5..9].try_into().unwrap());
        assert_eq!(coalesced_count, 72);
    }

    #[test]
    fn auto_instancing_coalesces_matching_and_splits_on_mirrored_or_rlm() {
        let mut rw = RenderWorld::default();
        rw.draw_table_mut(0).reset(1);
        let mut seq = 1i64;
        let flags = ENTRY_FLAG_HAS_MODEL | ENTRY_FLAG_AUTO_INSTANCING;
        let e0 = make_entry(10, 0, 20, 1, 99, 0, 0, flags, 1);
        let e1 = make_entry(10, 0, 20, 1, 99, 0, 0, flags, 1);
        // Different renderingLayerMask must split and emit custom RLM property.
        let e2 = make_entry(10, 0, 20, 1, 99, 0, 0, flags, 4);
        for (slot, entry) in [e0, e1, e2].into_iter().enumerate() {
            rw.draw_table_mut(0).set_slot(
                slot as u32,
                1,
                DRAW_SLOT_NATIVE,
                ptr::null_mut(),
                0,
                0,
                &[entry],
                true,
                0,
                5000,
                true,
                0x8000_0000,
                &mut seq,
            );
        }

        let params = NativeShadowEmitParams {
            stamp: 1,
            range_low: 0,
            range_high: 5000,
            use_queue: 1,
            optimize_state: 1,
            allow_auto_instancing: 1,
            srp_batcher_set_pass: 1,
            can_direct_emit: 1,
            default_rendering_layer_mask: 1,
            rendering_layer_str_id: 7,
            sequence_start: seq,
            ..Default::default()
        };
        let res = sort_and_emit_mixed(&mut rw, 0, &params, &[]);
        assert_eq!(res.segment_count, 1);
        let dt = rw.draw_table_mut(0);
        let seg = dt.segments[0];
        assert_eq!(seg.draw_commands, 2); // 1 instanced batch of 2 + 1 single custom-RLM draw
        assert_eq!(seg.triangles, 36);
        assert_eq!(dt.stream_bytes[0], GFX_OP_INSTANCED_BATCH);
        let inst_count = u32::from_le_bytes(dt.stream_bytes[1..5].try_into().unwrap());
        assert_eq!(inst_count, 2);
        // (6 + 2*64 InstancedBatch + 134 Draw) + (155 custom-RLM Draw) = 423 bytes.
        assert_eq!(res.stream_bytes_len, 6 + 128 + 134 + 155);
    }

    #[test]
    fn refresh_slot_transform_updates_matrix_and_mirrored_bit_in_place() {
        let header = hierarchy::create_root(false, 1, 4);
        unsafe {
            hierarchy::ensure_world(&mut *header, 0, true);
            let initial_ver = *(*header).versions.add(0);
            let mut dt = DrawTable::default();
            dt.reset(1);
            let mut seq = 1i64;
            let mut entry = make_entry(1, 0, 2, 1, 5, 0, 0, ENTRY_FLAG_HAS_MODEL, 1);
            // Set lightmap bits in upper state_mat (bits 34..49) to verify they are preserved.
            entry.state_mat |= 5u64 << 34;
            dt.set_slot(
                0,
                1,
                DRAW_SLOT_NATIVE,
                header,
                0,
                initial_ver,
                &[entry],
                false,
                0,
                5000,
                true,
                0x8000_0000,
                &mut seq,
            );
            assert_ne!((*header).flags & HIERARCHY_FLAG_HAS_RENDER_LINK, 0);

            // Mutate transform scale to negative X (mirrored) and translation (3, 4, 5).
            *(*header).local_pos.add(0) = [3.0, 4.0, 5.0];
            *(*header).local_scale.add(0) = [-1.0, 1.0, 1.0];
            *(*header).versions.add(0) = initial_ver + 1;
            *(*header).node_flags.add(0) |= NODE_FLAG_WORLD_DIRTY;
            (*header).flags |= crate::hierarchy::HIERARCHY_FLAG_DIRTY;

            assert!(dt.refresh_slot_transform(0, true));
            let updated = &dt.entries[0];
            assert_eq!(updated.model[12], 3.0);
            assert_eq!(updated.model[13], 4.0);
            assert_eq!(updated.model[14], 5.0);
            assert_eq!(updated.model[0], -1.0);
            assert_eq!((updated.state_mat >> 32) & 1, 1);
            assert_eq!((updated.state_mat >> 34) & 0xFFFF, 5);

            // Scrubbing the header invalidates the slot without dereferencing freed memory.
            dt.scrub_transform_header(header);
            assert_eq!(dt.slots[0].kind, DRAW_SLOT_UNCACHED);
            assert!(dt.slots[0].model_header.is_null());

            hierarchy::destroy_header(header);
        }
    }

    #[test]
    fn mixed_native_and_fallback_interleaves_segments_in_exact_sort_order() {
        let mut rw = RenderWorld::default();
        rw.draw_table_mut(0).reset(1);
        let mut seq = 1i64;
        let mut e_low = make_entry(10, 0, 20, 1, 10, 0, 0, ENTRY_FLAG_HAS_MODEL, 1);
        e_low.queue = 2000;
        e_low.queue_key = 2000u32 ^ 0x8000_0000;
        let mut e_high = make_entry(11, 0, 21, 2, 11, 0, 0, ENTRY_FLAG_HAS_MODEL, 1);
        e_high.queue = 2450;
        e_high.queue_key = 2450u32 ^ 0x8000_0000;

        rw.draw_table_mut(0).set_slot(
            0,
            1,
            DRAW_SLOT_NATIVE,
            ptr::null_mut(),
            0,
            0,
            &[e_high],
            true,
            0,
            5000,
            true,
            0x8000_0000,
            &mut seq,
        );
        rw.draw_table_mut(0).set_slot(
            1,
            1,
            DRAW_SLOT_NATIVE,
            ptr::null_mut(),
            0,
            0,
            &[e_low],
            true,
            0,
            5000,
            true,
            0x8000_0000,
            &mut seq,
        );

        let fb_mid = NativeSortKey {
            high_key: 0,
            queue_dist: ((2200u32 ^ 0x8000_0000) as u64) << 32 | 0x8000_0000,
            variant_key: 0,
            state_mat: 0,
            mesh: 0,
            shader_id: 1u32 ^ 0x8000_0000,
            submesh_or_index_start: 0,
            index: !0, // fallback item 0
            _pad: 0,
            sequence: seq,
        };
        let params = NativeShadowEmitParams {
            stamp: 1,
            range_low: 0,
            range_high: 5000,
            use_queue: 1,
            optimize_state: 1,
            allow_auto_instancing: 1,
            srp_batcher_set_pass: 1,
            can_direct_emit: 0,
            default_rendering_layer_mask: 1,
            rendering_layer_str_id: 1,
            sequence_start: seq + 1,
            ..Default::default()
        };
        let res = sort_and_emit_mixed(&mut rw, 0, &params, &[fb_mid]);
        assert_eq!(res.segment_count, 3);
        let dt = rw.draw_table_mut(0);
        assert_eq!(dt.segments[0].fallback_index, -1); // e_low (queue 2000)
        assert_eq!(dt.segments[0].first_material, 20);
        assert_eq!(dt.segments[1].fallback_index, 0); // fallback (queue 2200)
        assert_eq!(dt.segments[2].fallback_index, -1); // e_high (queue 2450)
        assert_eq!(dt.segments[2].first_material, 21);
    }

    #[test]
    fn collect_and_emit_visible_filters_shadows_only_layer_rlm_motion_and_sorts_front_to_back() {
        let mut rw = RenderWorld::default();
        let add_r = |rw: &mut RenderWorld,
                     flags: u32,
                     layer: u8,
                     shadow_mode: u8,
                     rlm: u32,
                     z: f32|
         -> u32 {
            rw.renderers.add(
                flags,
                layer,
                shadow_mode,
                rlm,
                0,
                -1,
                0,
                1,
                ptr::null_mut(),
                0,
                [0.0; 3],
                [1.0; 3],
                [0.0, 0.0, z],
                [1.0; 3],
            )
        };
        // Slot 0: far visible object (z = 100.0)
        let s_far = add_r(&mut rw, RENDERER_FLAG_ALIVE, 0, 1, 1, 100.0);
        // Slot 1: near visible object (z = 2.0) — must sort BEFORE s_far when front-to-back!
        let s_near = add_r(&mut rw, RENDERER_FLAG_ALIVE, 0, 1, 1, 2.0);
        // Slot 2: ShadowsOnly — must be excluded!
        let s_shd_only = add_r(
            &mut rw,
            RENDERER_FLAG_ALIVE,
            0,
            SHADOW_CASTING_SHADOWS_ONLY,
            1,
            1.0,
        );
        // Slot 3: wrong layer (layer 5) — must be excluded!
        let s_layer = add_r(&mut rw, RENDERER_FLAG_ALIVE, 5, 1, 1, 1.0);
        // Slot 4: motion object — must be excluded when exclude_motion_object=1!
        let s_motion = add_r(
            &mut rw,
            RENDERER_FLAG_ALIVE | RENDERER_FLAG_MOTION_OBJECT,
            0,
            1,
            1,
            1.0,
        );

        let table_id = 1u32;
        rw.draw_table_mut(table_id).reset(1);
        let mut seq = 1i64;
        let e_far = make_entry(10, 0, 500, 1, 1, 0, 0, ENTRY_FLAG_HAS_MODEL, 1);
        let e_near = make_entry(11, 0, 501, 2, 2, 0, 0, ENTRY_FLAG_HAS_MODEL, 1);
        for (slot, entry) in [
            (s_far, e_far),
            (s_near, e_near),
            (s_shd_only, e_near),
            (s_layer, e_near),
            (s_motion, e_near),
        ] {
            rw.draw_table_mut(table_id).set_slot(
                slot,
                1,
                DRAW_SLOT_NATIVE,
                ptr::null_mut(),
                0,
                0,
                &[entry],
                false,
                0,
                5000,
                true,
                0x8000_0000,
                &mut seq,
            );
        }

        let vis = [s_far, s_near, s_shd_only, s_layer, s_motion];
        let params = NativeVisibleEmitParams {
            stamp: 1,
            layer_mask: 1u32 << 0,
            rendering_layer_mask: 1,
            range_low: 0,
            range_high: 5000,
            exclude_motion_object: 1,
            use_queue: 1,
            use_front_to_back: 1,
            optimize_state: 1,
            allow_auto_instancing: 0,
            srp_batcher_set_pass: 1,
            can_direct_emit: 1,
            distance_axis_mode: 0,
            transform_measured: 1,
            bounds_measured: 1,
            _pad0: [0; 2],
            cam_pos: [0.0, 0.0, 0.0],
            cam_axis: [0.0, 0.0, 1.0],
            default_rendering_layer_mask: 1,
            rendering_layer_str_id: 1,
            sequence_start: 1,
        };
        let res = unsafe { collect_and_emit_visible(&mut rw, table_id, &vis, &params) };
        assert_eq!(res.emitted_direct, 1);
        assert_eq!(res.segment_count, 1);
        let dt = rw.draw_table_mut(table_id);
        assert_eq!(dt.segments[0].draw_commands, 2); // Only s_near and s_far survived!
        assert_eq!(dt.segments[0].first_material, 501); // s_near sorted before s_far!
        assert_eq!(dt.segments[0].last_material, 500);
    }

    #[test]
    fn draw_table_ffi_struct_layouts() {
        use std::mem::{offset_of, size_of};
        assert_eq!(size_of::<NativeDrawEntry>(), 168);
        assert_eq!(offset_of!(NativeDrawEntry, state_mat), 32);
        assert_eq!(offset_of!(NativeDrawEntry, queue_key), 40);
        assert_eq!(offset_of!(NativeDrawEntry, shader_id_key), 44);
        assert_eq!(offset_of!(NativeDrawEntry, submesh_or_index_start), 48);
        assert_eq!(offset_of!(NativeDrawEntry, triangles), 80);
        assert_eq!(offset_of!(NativeDrawEntry, model), 104);

        assert_eq!(size_of::<NativeSortKey>(), 64);
        assert_eq!(offset_of!(NativeSortKey, queue_dist), 8);
        assert_eq!(offset_of!(NativeSortKey, shader_id), 40);
        assert_eq!(offset_of!(NativeSortKey, index), 48);
        assert_eq!(offset_of!(NativeSortKey, sequence), 56);

        assert_eq!(size_of::<NativeShadowEmitParams>(), 40);
        assert_eq!(
            offset_of!(NativeShadowEmitParams, default_rendering_layer_mask),
            20
        );
        assert_eq!(
            offset_of!(NativeShadowEmitParams, rendering_layer_str_id),
            24
        );
        assert_eq!(offset_of!(NativeShadowEmitParams, sequence_start), 32);

        assert_eq!(size_of::<NativeVisibleEmitParams>(), 72);
        assert_eq!(offset_of!(NativeVisibleEmitParams, distance_axis_mode), 27);
        assert_eq!(offset_of!(NativeVisibleEmitParams, cam_pos), 32);
        assert_eq!(offset_of!(NativeVisibleEmitParams, cam_axis), 44);
        assert_eq!(
            offset_of!(NativeVisibleEmitParams, default_rendering_layer_mask),
            56
        );
        assert_eq!(offset_of!(NativeVisibleEmitParams, sequence_start), 64);

        assert_eq!(size_of::<NativeEmitSegment>(), 88);
        assert_eq!(offset_of!(NativeEmitSegment, first_material), 48);
        assert_eq!(offset_of!(NativeEmitSegment, first_srp_key), 64);

        assert_eq!(size_of::<NativeShadowEmitResult>(), 128);
        assert_eq!(offset_of!(NativeShadowEmitResult, next_sequence), 48);
        assert_eq!(offset_of!(NativeShadowEmitResult, stream_bytes_ptr), 56);
    }

    #[test]
    fn refresh_rejects_rect_hierarchy_and_compaction_scrubs_cached_slots() {
        let header = crate::world::create_root(false, 100, 4);
        unsafe {
            let child = crate::hierarchy::append_node(
                &mut *header,
                0,
                [1.0, 2.0, 3.0],
                [0.0, 0.0, 0.0, 1.0],
                [1.0, 1.0, 1.0],
                1,
                1,
                0,
                101,
            );
            assert_eq!(child, 1);
            crate::hierarchy::ensure_world(&mut *header, 1, true);

            let mut dt = DrawTable::default();
            let entry = make_entry(10, 20, 2000, 1, 0, 0, 0, ENTRY_FLAG_HAS_MODEL, 1);
            let mut seq = 0i64;
            dt.set_slot(
                0,
                1,
                DRAW_SLOT_NATIVE,
                header,
                1,
                1,
                &[entry],
                false,
                0,
                5000,
                true,
                0x8000_0000,
                &mut seq,
            );
            assert_eq!(dt.slots[0].kind, DRAW_SLOT_NATIVE);
            assert!(dt.refresh_slot_transform(0, true));

            // Converting a hierarchy to contain a RectTransform must force re-population.
            (*header).flags |= HIERARCHY_FLAG_HAS_RECT;
            assert!(!dt.refresh_slot_transform(0, true));
            (*header).flags &= !HIERARCHY_FLAG_HAS_RECT;
            assert!(dt.refresh_slot_transform(0, true));

            // Compaction/rebuild scrub must invalidate cached slots referencing `header`.
            dt.scrub_transform_header(header);
            assert_eq!(dt.slots[0].kind, DRAW_SLOT_UNCACHED);
            assert!(dt.slots[0].model_header.is_null());

            crate::world::destroy_hierarchy(header);
        }
    }
}
