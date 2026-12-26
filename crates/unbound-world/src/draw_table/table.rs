use super::encode::determinant3;
use super::types::{
    DRAW_SLOT_NATIVE, DRAW_SLOT_UNCACHED, DrawSlotMeta, ENTRY_FLAG_HAS_GRAB_PASS,
    ENTRY_FLAG_HAS_MODEL, NativeDrawEntry, NativeEmitSegment, NativeSlotLighting, NativeSortKey,
    NativeStateOverride, SLOT_LIGHT_USES_PROBE_BLENDING, SORT_KEY_FLAG_GRAB_PASS,
    try_submit_direct_stream,
};
use crate::hierarchy::{
    self, HIERARCHY_FLAG_HAS_RECT, HIERARCHY_FLAG_HAS_RENDER_LINK, HIERARCHY_FLAG_RELEASED,
    NODE_FLAG_ALIVE, NODE_FLAG_WORLD_DIRTY, TransformHierarchyHeader,
};
use crate::render_world::NativeSortLevel;
use std::ptr;

// ---------------------------------------------------------------------------
// DrawTable storage & emission
// ---------------------------------------------------------------------------

/// Native SoA draw table and reusable scratch buffers owned by [`RenderWorld`].
#[derive(Default)]
pub struct DrawTable {
    pub stamp: u32,
    pub slots: Vec<DrawSlotMeta>,
    pub entries: Vec<NativeDrawEntry>,
    pub slot_lighting: Vec<NativeSlotLighting>,
    pub vis_scratch: Vec<u32>,
    pub new_vis_scratch: Vec<u32>,
    pub uncached_scratch: Vec<u32>,
    pub fallback_scratch: Vec<u32>,
    pub sort_keys: Vec<NativeSortKey>,
    pub fallback_group_levels: Vec<NativeSortLevel>,
    pub stream_bytes: Vec<u8>,
    pub segments: Vec<NativeEmitSegment>,
    pub used_materials: Vec<u64>,
    pub used_meshes: Vec<u64>,
    pub used_mat_slots: Vec<u32>,
    used_mat_slot_marks: Vec<u32>,
    used_mat_slot_gen: u32,
    /// Scratch buffer for lightmap STs when emitting lightmapped auto-instanced batches.
    pub(super) instanced_lm_st_scratch: Vec<[f32; 4]>,
    /// Scratch buffer for coalescing contiguous & non-contiguous static-batched index ranges.
    pub(super) sb_ranges_scratch: Vec<(u32, u32)>,
    /// Optional per-tag `RenderStateBlock` overrides for tagged renderer lists (`tagged_block_idx - 1`).
    pub tagged_blocks: Vec<NativeStateOverride>,
}

// SAFETY: `DrawTable` lives inside `RenderWorld` behind its global `Mutex` and is only accessed
// on the main thread (or synchronized test threads).
unsafe impl Send for DrawTable {}

impl DrawTable {
    /// Resets cached entries for a new structural stamp without freeing backing capacities.
    pub fn reset(&mut self, stamp: u32) {
        self.stamp = stamp;
        self.entries.clear();
        self.slot_lighting.clear();
        self.tagged_blocks.clear();
        if stamp == 0 {
            self.slots.clear();
        }
    }

    /// Replaces the table's per-tag `RenderStateBlock` override table.
    pub fn set_tagged_blocks(&mut self, blocks: &[NativeStateOverride]) {
        self.tagged_blocks.clear();
        self.tagged_blocks.extend_from_slice(blocks);
    }

    /// Invalidates a single renderer slot (called on `RendererTable::remove`).
    #[inline]
    pub fn invalidate_slot(&mut self, slot: usize) {
        if let Some(meta) = self.slots.get_mut(slot) {
            meta.stamp = 0;
            meta.kind = DRAW_SLOT_UNCACHED;
            meta.entry_count = 0;
            meta.lighting_index = -1;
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
                meta.lighting_index = -1;
                meta.model_header = ptr::null_mut();
            }
        }
    }

    /// Clears all cached slots and entries (called on `RendererTable::compact` / `reset_all`),
    /// releasing retained heap capacity back to the allocator.
    pub fn clear_all(&mut self) {
        self.stamp = 0;
        self.slots.clear();
        self.slots.shrink_to_fit();
        self.entries.clear();
        self.entries.shrink_to_fit();
        self.slot_lighting.clear();
        self.slot_lighting.shrink_to_fit();
        self.vis_scratch.clear();
        self.vis_scratch.shrink_to_fit();
        self.new_vis_scratch.clear();
        self.new_vis_scratch.shrink_to_fit();
        self.uncached_scratch.clear();
        self.uncached_scratch.shrink_to_fit();
        self.fallback_scratch.clear();
        self.fallback_scratch.shrink_to_fit();
        self.sort_keys.clear();
        self.sort_keys.shrink_to_fit();
        self.fallback_group_levels.clear();
        self.fallback_group_levels.shrink_to_fit();
        self.stream_bytes.clear();
        self.stream_bytes.shrink_to_fit();
        self.segments.clear();
        self.segments.shrink_to_fit();
        self.used_materials.clear();
        self.used_materials.shrink_to_fit();
        self.used_meshes.clear();
        self.used_meshes.shrink_to_fit();
        self.used_mat_slots.clear();
        self.used_mat_slots.shrink_to_fit();
        self.used_mat_slot_marks.clear();
        self.used_mat_slot_marks.shrink_to_fit();
        self.used_mat_slot_gen = 0;
        self.instanced_lm_st_scratch.clear();
        self.instanced_lm_st_scratch.shrink_to_fit();
        self.sb_ranges_scratch.clear();
        self.sb_ranges_scratch.shrink_to_fit();
        self.tagged_blocks.clear();
        self.tagged_blocks.shrink_to_fit();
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

    /// Submits one native segment's pre-encoded `GfxStream` bytes directly to `unbound-runtime`
    /// via the registered direct stream sink (zero managed copy).
    pub fn submit_segment(&self, seg_idx: usize) -> bool {
        let Some(seg) = self.segments.get(seg_idx) else {
            return false;
        };
        if seg.fallback_index >= 0 {
            return false;
        }
        let start = seg.byte_offset as usize;
        let end = start.saturating_add(seg.byte_len as usize);
        if end > self.stream_bytes.len() {
            return false;
        }
        try_submit_direct_stream(&self.stream_bytes[start..end])
    }

    /// Stores one renderer slot's cached state, optional draw entries, and optional lighting
    /// sidecar, and optionally appends in-range entries to the active `sort_keys` scratch buffer.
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
        lighting: Option<&NativeSlotLighting>,
        append_keys: bool,
        range_low: i32,
        range_high: i32,
        use_queue: bool,
        dist_bucket_key: u32,
        exact_distance: f32,
        group_level_start: u32,
        group_level_count: u16,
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
        let lighting_index = if kind == DRAW_SLOT_NATIVE
            && let Some(l) = lighting
            && (l.flags != 0 || l.wind_profile_id != 0)
        {
            let idx = self.slot_lighting.len() as i32;
            self.slot_lighting.push(*l);
            idx
        } else {
            -1
        };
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
                            sequence: seq,
                            shader_id: e.shader_id_key,
                            submesh_or_index_start: e.submesh_or_index_start,
                            index: (first_entry as i32) + (offset as i32),
                            renderer_priority: e.renderer_priority,
                            distance: exact_distance,
                            group_level_start,
                            queue: e.queue,
                            sorting_layer: e.sorting_layer,
                            sorting_order: e.sorting_order,
                            group_level_count,
                            sort_flags: if (e.flags & ENTRY_FLAG_HAS_GRAB_PASS) != 0 {
                                SORT_KEY_FLAG_GRAB_PASS
                            } else {
                                0
                            },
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
            lighting_index,
            model_header,
            model_slot,
            model_version,
        };
    }

    #[inline]
    pub(super) fn begin_used_mat_slot_tracking(&mut self) {
        self.used_mat_slots.clear();
        self.used_mat_slot_gen = self.used_mat_slot_gen.wrapping_add(1);
        if self.used_mat_slot_gen == 0 {
            self.used_mat_slot_marks.fill(0);
            self.used_mat_slot_gen = 1;
        }
    }

    #[inline]
    pub(super) fn mark_used_mat_slot(&mut self, mat_slot: u32) {
        let idx = mat_slot as usize;
        if idx >= self.used_mat_slot_marks.len() {
            self.used_mat_slot_marks.resize(idx + 1, 0);
        }
        if self.used_mat_slot_marks[idx] != self.used_mat_slot_gen {
            self.used_mat_slot_marks[idx] = self.used_mat_slot_gen;
            self.used_mat_slots.push(mat_slot);
        }
    }

    #[inline]
    pub(super) fn slot_lighting_index_for_entry(&self, entry: &NativeDrawEntry) -> i32 {
        self.slots
            .get(entry.renderer_slot as usize)
            .map_or(-1, |meta| meta.lighting_index)
    }

    #[inline]
    #[allow(dead_code)]
    pub(super) fn slot_lighting_for_entry(
        &self,
        entry: &NativeDrawEntry,
    ) -> Option<&NativeSlotLighting> {
        let idx = self.slot_lighting_index_for_entry(entry);
        if idx < 0 {
            None
        } else {
            self.slot_lighting.get(idx as usize)
        }
    }

    /// Refreshes a slot's cached world matrix directly from `TransformWorld` when its transform
    /// version has changed. Returns `false` if the hierarchy/node was released or destroyed.
    #[inline]
    pub(super) unsafe fn refresh_slot_transform(
        &mut self,
        slot: usize,
        transform_measured: bool,
    ) -> bool {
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
                // Moving renderers that blend light probes or reflection probes must re-populate
                // their cached `NativeSlotLighting` at the new world position.
                if meta.lighting_index >= 0
                    && self
                        .slot_lighting
                        .get(meta.lighting_index as usize)
                        .is_some_and(|sl| (sl.flags & SLOT_LIGHT_USES_PROBE_BLENDING) != 0)
                {
                    return false;
                }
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
}
