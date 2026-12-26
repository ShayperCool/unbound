//! Pinned per-root topologically ordered SoA `TransformHierarchy` storage and propagation.

use crate::math;
use std::alloc::{Layout, alloc_zeroed, dealloc};
use std::cell::RefCell;
use std::ptr;
use std::sync::atomic::{AtomicU32, Ordering};

// Per-node flags stored in `TransformHierarchyHeader::node_flags`.
pub const NODE_FLAG_WORLD_DIRTY: u32 = 1 << 0;
pub const NODE_FLAG_HAS_CHANGED: u32 = 1 << 1;
pub const NODE_FLAG_IS_RECT: u32 = 1 << 2;
pub const NODE_FLAG_ALIVE: u32 = 1 << 3;
pub const NODE_FLAG_HAS_CHILDREN: u32 = 1 << 4;
pub const NODE_FLAG_JOB_WRITTEN: u32 = 1 << 5;

// Per-hierarchy flags stored in `TransformHierarchyHeader::flags`.
pub const HIERARCHY_FLAG_DIRTY: u32 = 1 << 0;
pub const HIERARCHY_FLAG_HAS_RECT: u32 = 1 << 1;
pub const HIERARCHY_FLAG_RELEASED: u32 = 1 << 2;
pub const HIERARCHY_FLAG_MANAGED_FALLBACK: u32 = 1 << 3;
pub const HIERARCHY_FLAG_PARTIAL_READ: u32 = 1 << 4;
pub const HIERARCHY_FLAG_JOB_WRITTEN: u32 = 1 << 5;
pub const HIERARCHY_FLAG_PROPAGATING: u32 = 1 << 6;
pub const HIERARCHY_FLAG_HAS_RENDER_LINK: u32 = 1 << 7;

const SLAB_ALIGN: usize = 16;

/// Pinned `#[repr(C)]` header for one root transform hierarchy.
///
/// The header's address stays fixed for the lifetime of the hierarchy so managed `Transform`
/// instances and `TransformAccess` structs can hold `(header*, slot)` directly. Reallocating
/// the backing SoA slab updates the column pointers in place without invalidating header pointers.
///
/// Mirrored identically in `managed/UnityEngine/Core/TransformWorld.cs`.
#[repr(C)]
pub struct TransformHierarchyHeader {
    /// Total occupied slots (`0..count`), including tombstones until compacted.
    pub count: u32,
    /// Allocated slot capacity of every SoA column array.
    pub capacity: u32,
    /// Live (non-tombstone) transform count in this hierarchy (`<= count`).
    pub live_count: u32,
    /// Hierarchy-level flags (`HIERARCHY_FLAG_*`).
    pub flags: u32,
    /// Monotonic structural version bumped whenever topology or slot indices change.
    pub hierarchy_version: u32,
    /// Index of this header in `TransformWorld::headers` (`u32::MAX` if unregistered).
    pub world_index: u32,

    pub local_pos: *mut [f32; 3],
    pub local_rot: *mut [f32; 4],
    pub local_scale: *mut [f32; 3],
    pub parent_idx: *mut i32,
    pub world_pos: *mut [f32; 3],
    pub world_rot: *mut [f32; 4],
    pub world_lossy_scale: *mut [f32; 3],
    pub local_to_world: *mut [f32; 16],
    pub versions: *mut i32,
    pub pose_versions: *mut i32,
    pub node_flags: *mut u32,
    pub instance_ids: *mut i32,
}

#[derive(Clone, Copy)]
struct SlabLayout {
    layout: Layout,
    off_local_pos: usize,
    off_local_rot: usize,
    off_local_scale: usize,
    off_parent_idx: usize,
    off_world_pos: usize,
    off_world_rot: usize,
    off_world_lossy_scale: usize,
    off_local_to_world: usize,
    off_versions: usize,
    off_pose_versions: usize,
    off_node_flags: usize,
    off_instance_ids: usize,
}

#[inline]
fn align_up(offset: usize, align: usize) -> Option<usize> {
    let rem = offset % align;
    if rem == 0 {
        Some(offset)
    } else {
        offset.checked_add(align - rem)
    }
}

fn compute_slab_layout(capacity: usize) -> Option<SlabLayout> {
    let cap = capacity.max(1);
    let mut off = 0usize;

    let mut next = |elem_size: usize| -> Option<usize> {
        off = align_up(off, SLAB_ALIGN)?;
        let start = off;
        let bytes = cap.checked_mul(elem_size)?;
        off = off.checked_add(bytes)?;
        Some(start)
    };

    let off_local_pos = next(size_of::<[f32; 3]>())?;
    let off_local_rot = next(size_of::<[f32; 4]>())?;
    let off_local_scale = next(size_of::<[f32; 3]>())?;
    let off_parent_idx = next(size_of::<i32>())?;
    let off_world_pos = next(size_of::<[f32; 3]>())?;
    let off_world_rot = next(size_of::<[f32; 4]>())?;
    let off_world_lossy_scale = next(size_of::<[f32; 3]>())?;
    let off_local_to_world = next(size_of::<[f32; 16]>())?;
    let off_versions = next(size_of::<i32>())?;
    let off_pose_versions = next(size_of::<i32>())?;
    let off_node_flags = next(size_of::<u32>())?;
    let off_instance_ids = next(size_of::<i32>())?;

    let total = align_up(off, SLAB_ALIGN)?;
    let layout = Layout::from_size_align(total, SLAB_ALIGN).ok()?;
    Some(SlabLayout {
        layout,
        off_local_pos,
        off_local_rot,
        off_local_scale,
        off_parent_idx,
        off_world_pos,
        off_world_rot,
        off_world_lossy_scale,
        off_local_to_world,
        off_versions,
        off_pose_versions,
        off_node_flags,
        off_instance_ids,
    })
}

/// Allocates a single contiguous 16-byte-aligned SoA slab and wires every column pointer.
///
/// # Safety
/// Caller must eventually release the slab via `free_slab` with the same `capacity`.
unsafe fn alloc_slab(header: &mut TransformHierarchyHeader, capacity: u32) {
    let cap = capacity.max(1) as usize;
    let spec =
        compute_slab_layout(cap).expect("unbound-world: TransformHierarchy capacity overflow");
    // SAFETY: `spec.layout.size() > 0` and alignment is a power of two.
    let base = unsafe { alloc_zeroed(spec.layout) };
    if base.is_null() {
        std::alloc::handle_alloc_error(spec.layout);
    }
    // SAFETY: offsets are aligned and within `base..base + spec.layout.size()`.
    unsafe {
        header.local_pos = base.add(spec.off_local_pos).cast();
        header.local_rot = base.add(spec.off_local_rot).cast();
        header.local_scale = base.add(spec.off_local_scale).cast();
        header.parent_idx = base.add(spec.off_parent_idx).cast();
        header.world_pos = base.add(spec.off_world_pos).cast();
        header.world_rot = base.add(spec.off_world_rot).cast();
        header.world_lossy_scale = base.add(spec.off_world_lossy_scale).cast();
        header.local_to_world = base.add(spec.off_local_to_world).cast();
        header.versions = base.add(spec.off_versions).cast();
        header.pose_versions = base.add(spec.off_pose_versions).cast();
        header.node_flags = base.add(spec.off_node_flags).cast();
        header.instance_ids = base.add(spec.off_instance_ids).cast();
    }
    header.capacity = cap as u32;
}

/// Frees the backing slab of `header` if allocated.
///
/// # Safety
/// `header.local_pos` must be the base pointer returned by `alloc_slab` with `header.capacity`.
unsafe fn free_slab(header: &mut TransformHierarchyHeader) {
    if header.local_pos.is_null() || header.capacity == 0 {
        return;
    }
    let spec = compute_slab_layout(header.capacity as usize)
        .expect("unbound-world: invalid TransformHierarchy capacity on free");
    // SAFETY: `off_local_pos == 0`, so `header.local_pos` is the exact allocation base.
    unsafe { dealloc(header.local_pos.cast::<u8>(), spec.layout) };
    header.local_pos = ptr::null_mut();
    header.local_rot = ptr::null_mut();
    header.local_scale = ptr::null_mut();
    header.parent_idx = ptr::null_mut();
    header.world_pos = ptr::null_mut();
    header.world_rot = ptr::null_mut();
    header.world_lossy_scale = ptr::null_mut();
    header.local_to_world = ptr::null_mut();
    header.versions = ptr::null_mut();
    header.pose_versions = ptr::null_mut();
    header.node_flags = ptr::null_mut();
    header.instance_ids = ptr::null_mut();
    header.capacity = 0;
}

/// Allocates a new pinned `TransformHierarchyHeader` with one root node at slot 0.
pub fn create_root(
    is_rect: bool,
    instance_id: i32,
    capacity: u32,
) -> *mut TransformHierarchyHeader {
    let mut boxed = Box::new(TransformHierarchyHeader {
        count: 1,
        capacity: 0,
        live_count: 1,
        flags: HIERARCHY_FLAG_DIRTY | if is_rect { HIERARCHY_FLAG_HAS_RECT } else { 0 },
        hierarchy_version: 1,
        world_index: u32::MAX,
        local_pos: ptr::null_mut(),
        local_rot: ptr::null_mut(),
        local_scale: ptr::null_mut(),
        parent_idx: ptr::null_mut(),
        world_pos: ptr::null_mut(),
        world_rot: ptr::null_mut(),
        world_lossy_scale: ptr::null_mut(),
        local_to_world: ptr::null_mut(),
        versions: ptr::null_mut(),
        pose_versions: ptr::null_mut(),
        node_flags: ptr::null_mut(),
        instance_ids: ptr::null_mut(),
    });
    // SAFETY: fresh header with null slab.
    unsafe {
        alloc_slab(&mut boxed, capacity.max(1));
        *boxed.local_pos = [0.0, 0.0, 0.0];
        *boxed.local_rot = math::QUAT_IDENTITY;
        *boxed.local_scale = [1.0, 1.0, 1.0];
        *boxed.parent_idx = -1;
        *boxed.world_pos = [0.0, 0.0, 0.0];
        *boxed.world_rot = math::QUAT_IDENTITY;
        *boxed.world_lossy_scale = [1.0, 1.0, 1.0];
        *boxed.local_to_world = math::MAT4_IDENTITY;
        *boxed.versions = 0;
        *boxed.pose_versions = 0;
        *boxed.node_flags = NODE_FLAG_ALIVE
            | NODE_FLAG_WORLD_DIRTY
            | NODE_FLAG_HAS_CHANGED
            | if is_rect { NODE_FLAG_IS_RECT } else { 0 };
        *boxed.instance_ids = instance_id;
    }
    Box::into_raw(boxed)
}

/// Frees a pinned `TransformHierarchyHeader` and its backing SoA slab.
///
/// # Safety
/// `header` must be a valid pointer from [`create_root`] that is no longer accessed anywhere.
pub unsafe fn destroy_header(header: *mut TransformHierarchyHeader) {
    if header.is_null() {
        return;
    }
    // SAFETY: caller transfers exclusive ownership back to Rust.
    let mut boxed = unsafe { Box::from_raw(header) };
    unsafe { free_slab(&mut boxed) };
}

/// Reallocates the SoA slab of `header` to hold `new_capacity` slots (`>= header.count`).
///
/// # Safety
/// Caller holds exclusive access to `header`.
pub unsafe fn reserve(header: &mut TransformHierarchyHeader, new_capacity: u32) {
    let target = new_capacity.max(header.count).max(1);
    if target == header.capacity {
        return;
    }
    let count = header.count as usize;
    let old_cap = header.capacity as usize;

    let mut fresh = TransformHierarchyHeader {
        count: header.count,
        capacity: 0,
        live_count: header.live_count,
        flags: header.flags,
        hierarchy_version: header.hierarchy_version.wrapping_add(1),
        world_index: header.world_index,
        local_pos: ptr::null_mut(),
        local_rot: ptr::null_mut(),
        local_scale: ptr::null_mut(),
        parent_idx: ptr::null_mut(),
        world_pos: ptr::null_mut(),
        world_rot: ptr::null_mut(),
        world_lossy_scale: ptr::null_mut(),
        local_to_world: ptr::null_mut(),
        versions: ptr::null_mut(),
        pose_versions: ptr::null_mut(),
        node_flags: ptr::null_mut(),
        instance_ids: ptr::null_mut(),
    };
    unsafe {
        alloc_slab(&mut fresh, target);
        if count > 0 && old_cap > 0 {
            ptr::copy_nonoverlapping(header.local_pos, fresh.local_pos, count);
            ptr::copy_nonoverlapping(header.local_rot, fresh.local_rot, count);
            ptr::copy_nonoverlapping(header.local_scale, fresh.local_scale, count);
            ptr::copy_nonoverlapping(header.parent_idx, fresh.parent_idx, count);
            ptr::copy_nonoverlapping(header.world_pos, fresh.world_pos, count);
            ptr::copy_nonoverlapping(header.world_rot, fresh.world_rot, count);
            ptr::copy_nonoverlapping(header.world_lossy_scale, fresh.world_lossy_scale, count);
            ptr::copy_nonoverlapping(header.local_to_world, fresh.local_to_world, count);
            ptr::copy_nonoverlapping(header.versions, fresh.versions, count);
            ptr::copy_nonoverlapping(header.pose_versions, fresh.pose_versions, count);
            ptr::copy_nonoverlapping(header.node_flags, fresh.node_flags, count);
            ptr::copy_nonoverlapping(header.instance_ids, fresh.instance_ids, count);
        }
        free_slab(header);
        *header = fresh;
    }
}

/// Appends one live node under `parent_slot` (preserving topological order since `parent_slot < count`).
/// Grows capacity to `2 * (live_count + 1)` if needed. Returns the new slot index.
///
/// # Safety
/// Caller holds exclusive access to `header`.
#[allow(clippy::too_many_arguments)]
pub unsafe fn append_node(
    header: &mut TransformHierarchyHeader,
    parent_slot: i32,
    local_pos: [f32; 3],
    local_rot: [f32; 4],
    local_scale: [f32; 3],
    version: i32,
    pose_version: i32,
    node_flags: u32,
    instance_id: i32,
) -> i32 {
    if header.count == header.capacity {
        let next_cap = (header.live_count.saturating_add(1))
            .saturating_mul(2)
            .max(header.count.saturating_add(1));
        unsafe { reserve(header, next_cap) };
    }
    let slot = header.count as usize;
    if (header.flags & HIERARCHY_FLAG_HAS_RENDER_LINK) != 0 {
        crate::render_world::bump_transform_epoch();
    }
    unsafe {
        *header.local_pos.add(slot) = local_pos;
        *header.local_rot.add(slot) = local_rot;
        *header.local_scale.add(slot) = local_scale;
        *header.parent_idx.add(slot) = parent_slot;
        *header.world_pos.add(slot) = local_pos;
        *header.world_rot.add(slot) = local_rot;
        *header.world_lossy_scale.add(slot) = local_scale;
        *header.local_to_world.add(slot) = math::MAT4_IDENTITY;
        *header.versions.add(slot) = version;
        *header.pose_versions.add(slot) = pose_version;
        *header.node_flags.add(slot) = node_flags | NODE_FLAG_ALIVE | NODE_FLAG_WORLD_DIRTY;
        *header.instance_ids.add(slot) = instance_id;
        if parent_slot >= 0 && (parent_slot as u32) < header.count {
            *header.node_flags.add(parent_slot as usize) |= NODE_FLAG_HAS_CHILDREN;
        }
    }
    header.count += 1;
    header.live_count += 1;
    header.flags |= HIERARCHY_FLAG_DIRTY
        | if (node_flags & NODE_FLAG_IS_RECT) != 0 {
            HIERARCHY_FLAG_HAS_RECT
        } else {
            0
        };
    header.flags &= !HIERARCHY_FLAG_PARTIAL_READ;
    header.hierarchy_version = header.hierarchy_version.wrapping_add(1);
    slot as i32
}

/// Marks `slot` and all of its descendants as tombstones (`NODE_FLAG_ALIVE` cleared, `parent_idx = -2`),
/// decrementing `header.live_count`. Returns the number of nodes tombstoned.
///
/// # Safety
/// Caller holds exclusive access to `header`.
pub unsafe fn tombstone_subtree(header: &mut TransformHierarchyHeader, slot: u32) -> u32 {
    let count = header.count as usize;
    let start = slot as usize;
    if start >= count {
        return 0;
    }
    let flags = unsafe { std::slice::from_raw_parts_mut(header.node_flags, count) };
    if (flags[start] & NODE_FLAG_ALIVE) == 0 {
        return 0;
    }
    let parents = unsafe { std::slice::from_raw_parts_mut(header.parent_idx, count) };

    let mut removed = 0u32;
    if start == 0 {
        for i in 0..count {
            if (flags[i] & NODE_FLAG_ALIVE) != 0 {
                flags[i] = 0;
                parents[i] = -2;
                removed += 1;
            }
        }
        header.live_count = 0;
        header.flags &= !HIERARCHY_FLAG_HAS_RECT;
    } else {
        SUBTREE_MARK.with(|cell| {
            let mut marks = cell.borrow_mut();
            if marks.len() < count {
                marks.resize(count, 0);
            }
            marks[start..count].fill(0);
            marks[start] = 1;
            flags[start] = 0;
            parents[start] = -2;
            removed = 1;
            for i in (start + 1)..count {
                if (flags[i] & NODE_FLAG_ALIVE) == 0 {
                    continue;
                }
                let p = parents[i];
                if p >= start as i32 && marks[p as usize] != 0 {
                    marks[i] = 1;
                    flags[i] = 0;
                    parents[i] = -2;
                    removed += 1;
                }
            }
        });
        header.live_count = header.live_count.saturating_sub(removed);
        if (header.flags & HIERARCHY_FLAG_HAS_RECT) != 0 {
            let mut has_rect = false;
            for &f in flags.iter() {
                if (f & (NODE_FLAG_ALIVE | NODE_FLAG_IS_RECT))
                    == (NODE_FLAG_ALIVE | NODE_FLAG_IS_RECT)
                {
                    has_rect = true;
                    break;
                }
            }
            if !has_rect {
                header.flags &= !HIERARCHY_FLAG_HAS_RECT;
            }
        }
    }
    header.hierarchy_version = header.hierarchy_version.wrapping_add(1);
    removed
}

/// Compacts out tombstones while preserving topological and relative sibling order, and resizes
/// the backing slab to `new_capacity` (`>= live_count`).
///
/// Writes `old_slot -> new_slot` (or `-1` for tombstones) into `out_slot_map` if non-null
/// (must have room for `old_count` `i32`s).
///
/// # Safety
/// Caller holds exclusive access to `header`, and `out_slot_map` (if non-null) points to at least
/// `header.count` writable `i32`s.
pub unsafe fn compact_and_reserve(
    header: &mut TransformHierarchyHeader,
    new_capacity: u32,
    out_slot_map: *mut i32,
) {
    let old_count = header.count as usize;
    let live = header.live_count as usize;
    let target_cap = (new_capacity as usize).max(live).max(1) as u32;

    if old_count == live && target_cap == header.capacity {
        if !out_slot_map.is_null() {
            for i in 0..old_count {
                unsafe { *out_slot_map.add(i) = i as i32 };
            }
        }
        return;
    }

    if old_count == live {
        unsafe { reserve(header, target_cap) };
        if !out_slot_map.is_null() {
            for i in 0..old_count {
                unsafe { *out_slot_map.add(i) = i as i32 };
            }
        }
        return;
    }

    let mut fresh = TransformHierarchyHeader {
        count: 0,
        capacity: 0,
        live_count: 0,
        flags: header.flags & !HIERARCHY_FLAG_HAS_RECT,
        hierarchy_version: header.hierarchy_version.wrapping_add(1),
        world_index: header.world_index,
        local_pos: ptr::null_mut(),
        local_rot: ptr::null_mut(),
        local_scale: ptr::null_mut(),
        parent_idx: ptr::null_mut(),
        world_pos: ptr::null_mut(),
        world_rot: ptr::null_mut(),
        world_lossy_scale: ptr::null_mut(),
        local_to_world: ptr::null_mut(),
        versions: ptr::null_mut(),
        pose_versions: ptr::null_mut(),
        node_flags: ptr::null_mut(),
        instance_ids: ptr::null_mut(),
    };
    COMPACT_MAP_SCRATCH.with(|cell| {
        let mut map = cell.borrow_mut();
        map.clear();
        map.resize(old_count, -1i32);
        unsafe {
            alloc_slab(&mut fresh, target_cap);
            let mut write = 0usize;
            for read in 0..old_count {
                let nf = *header.node_flags.add(read);
                if (nf & NODE_FLAG_ALIVE) == 0 {
                    continue;
                }
                let old_p = *header.parent_idx.add(read);
                let new_p = if old_p >= 0 && (old_p as usize) < old_count {
                    map[old_p as usize]
                } else {
                    -1
                };
                map[read] = write as i32;
                *fresh.local_pos.add(write) = *header.local_pos.add(read);
                *fresh.local_rot.add(write) = *header.local_rot.add(read);
                *fresh.local_scale.add(write) = *header.local_scale.add(read);
                *fresh.parent_idx.add(write) = new_p;
                *fresh.world_pos.add(write) = *header.world_pos.add(read);
                *fresh.world_rot.add(write) = *header.world_rot.add(read);
                *fresh.world_lossy_scale.add(write) = *header.world_lossy_scale.add(read);
                *fresh.local_to_world.add(write) = *header.local_to_world.add(read);
                *fresh.versions.add(write) = *header.versions.add(read);
                *fresh.pose_versions.add(write) = *header.pose_versions.add(read);
                let cleaned_flags = nf & !NODE_FLAG_HAS_CHILDREN;
                *fresh.node_flags.add(write) = cleaned_flags;
                *fresh.instance_ids.add(write) = *header.instance_ids.add(read);
                if new_p >= 0 {
                    *fresh.node_flags.add(new_p as usize) |= NODE_FLAG_HAS_CHILDREN;
                }
                if (cleaned_flags & NODE_FLAG_IS_RECT) != 0 {
                    fresh.flags |= HIERARCHY_FLAG_HAS_RECT;
                }
                write += 1;
            }
            fresh.count = write as u32;
            fresh.live_count = write as u32;
            if !out_slot_map.is_null() {
                ptr::copy_nonoverlapping(map.as_ptr(), out_slot_map, old_count);
            }
            free_slab(header);
            *header = fresh;
        }
    });
}

/// Resets `header` to hold a freshly rebuilt hierarchy with `capacity` slots.
///
/// # Safety
/// Caller holds exclusive access to `header`.
pub unsafe fn reset_for_rebuild(header: &mut TransformHierarchyHeader, capacity: u32) {
    let target = capacity.max(1);
    header.count = 0;
    header.live_count = 0;
    header.flags = HIERARCHY_FLAG_DIRTY
        | (header.flags & (HIERARCHY_FLAG_MANAGED_FALLBACK | HIERARCHY_FLAG_HAS_RENDER_LINK));
    header.hierarchy_version = header.hierarchy_version.wrapping_add(1);
    crate::render_world::bump_transform_epoch();
    if target != header.capacity {
        unsafe {
            free_slab(header);
            alloc_slab(header, target);
        }
    }
}

struct LocalTrsScratch {
    epoch: u32,
    stamp: Vec<u32>,
    local_trs: Vec<[f32; 16]>,
    rot_delta: Vec<[f32; 9]>,
    scale_sign: Vec<[f32; 3]>,
}

impl LocalTrsScratch {
    const fn new() -> Self {
        Self {
            epoch: 0,
            stamp: Vec::new(),
            local_trs: Vec::new(),
            rot_delta: Vec::new(),
            scale_sign: Vec::new(),
        }
    }

    fn prepare(&mut self, count: usize) -> u32 {
        if self.stamp.len() < count {
            self.stamp.resize(count, 0);
            self.local_trs.resize(count, math::MAT4_IDENTITY);
            self.rot_delta.resize(count, [0.0; 9]);
            self.scale_sign.resize(count, [1.0; 3]);
        }
        self.epoch = self.epoch.wrapping_add(1);
        if self.epoch == 0 {
            self.stamp.fill(0);
            self.epoch = 1;
        }
        self.epoch
    }
}

thread_local! {
    static SUBTREE_MARK: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    static COMPACT_MAP_SCRATCH: RefCell<Vec<i32>> = const { RefCell::new(Vec::new()) };
    static LOCAL_TRS_SCRATCH: RefCell<LocalTrsScratch> = const { RefCell::new(LocalTrsScratch::new()) };
}

/// Shrinks thread-local hierarchy scratch buffers on world reset.
pub(crate) fn shrink_thread_scratch() {
    SUBTREE_MARK.with(|c| {
        let mut v = c.borrow_mut();
        v.clear();
        v.shrink_to_fit();
    });
    COMPACT_MAP_SCRATCH.with(|c| {
        let mut v = c.borrow_mut();
        v.clear();
        v.shrink_to_fit();
    });
    LOCAL_TRS_SCRATCH.with(|c| {
        let mut s = c.borrow_mut();
        s.epoch = 0;
        s.stamp.clear();
        s.stamp.shrink_to_fit();
        s.local_trs.clear();
        s.local_trs.shrink_to_fit();
        s.rot_delta.clear();
        s.rot_delta.shrink_to_fit();
        s.scale_sign.clear();
        s.scale_sign.shrink_to_fit();
    });
}

#[cfg(test)]
pub(crate) fn thread_scratch_allocated_bytes() -> usize {
    let a = SUBTREE_MARK.with(|c| c.borrow().capacity());
    let b = COMPACT_MAP_SCRATCH.with(|c| c.borrow().capacity() * std::mem::size_of::<i32>());
    let c = LOCAL_TRS_SCRATCH.with(|cell| {
        let s = cell.borrow();
        s.stamp.capacity() * std::mem::size_of::<u32>()
            + s.local_trs.capacity() * std::mem::size_of::<[f32; 16]>()
            + s.rot_delta.capacity() * std::mem::size_of::<[f32; 9]>()
            + s.scale_sign.capacity() * std::mem::size_of::<[f32; 3]>()
    });
    a + b + c
}

/// Marks `slot` and every descendant in `header` dirty (`NODE_FLAG_WORLD_DIRTY | NODE_FLAG_HAS_CHANGED`),
/// incrementing `versions` (and `pose_versions` when `pose_changed`).
///
/// # Safety
/// Caller has exclusive write access to `header`.
pub unsafe fn mark_subtree_dirty(
    header: &mut TransformHierarchyHeader,
    slot: u32,
    pose_changed: bool,
) {
    let count = header.count as usize;
    let start = slot as usize;
    if start >= count {
        return;
    }
    let flags = unsafe { std::slice::from_raw_parts_mut(header.node_flags, count) };
    let versions = unsafe { std::slice::from_raw_parts_mut(header.versions, count) };
    let pose_versions = unsafe { std::slice::from_raw_parts_mut(header.pose_versions, count) };

    if (flags[start] & NODE_FLAG_ALIVE) == 0 {
        return;
    }

    if (header.flags & HIERARCHY_FLAG_HAS_RENDER_LINK) != 0 {
        crate::render_world::bump_transform_epoch();
    }
    let pose_inc = i32::from(pose_changed);
    if (flags[start] & NODE_FLAG_HAS_CHILDREN) == 0 {
        flags[start] |= NODE_FLAG_WORLD_DIRTY | NODE_FLAG_HAS_CHANGED;
        versions[start] = versions[start].wrapping_add(1);
        pose_versions[start] = pose_versions[start].wrapping_add(pose_inc);
    } else if start == 0 {
        for i in 0..count {
            if (flags[i] & NODE_FLAG_ALIVE) != 0 {
                flags[i] |= NODE_FLAG_WORLD_DIRTY | NODE_FLAG_HAS_CHANGED;
                versions[i] = versions[i].wrapping_add(1);
                pose_versions[i] = pose_versions[i].wrapping_add(pose_inc);
            }
        }
    } else {
        let parents = unsafe { std::slice::from_raw_parts(header.parent_idx, count) };
        SUBTREE_MARK.with(|cell| {
            let mut marks = cell.borrow_mut();
            if marks.len() < count {
                marks.resize(count, 0);
            }
            marks[start..count].fill(0);
            marks[start] = 1;
            flags[start] |= NODE_FLAG_WORLD_DIRTY | NODE_FLAG_HAS_CHANGED;
            versions[start] = versions[start].wrapping_add(1);
            pose_versions[start] = pose_versions[start].wrapping_add(pose_inc);

            for i in (start + 1)..count {
                if (flags[i] & NODE_FLAG_ALIVE) == 0 {
                    continue;
                }
                let p = parents[i];
                if p >= start as i32 && marks[p as usize] != 0 {
                    marks[i] = 1;
                    flags[i] |= NODE_FLAG_WORLD_DIRTY | NODE_FLAG_HAS_CHANGED;
                    versions[i] = versions[i].wrapping_add(1);
                    pose_versions[i] = pose_versions[i].wrapping_add(pose_inc);
                }
            }
        });
    }

    header.flags = (header.flags | HIERARCHY_FLAG_DIRTY) & !HIERARCHY_FLAG_PARTIAL_READ;
}

/// Propagates world transforms for every dirty live node in `header` in a single topologically
/// ordered pass, reusing local TRS matrices across descendants with bit-exact Unity 6000.0 rounding.
///
/// Safe to call concurrently from multiple read-only transform job workers targeting the same
/// hierarchy: serializes via `HIERARCHY_FLAG_PROPAGATING` with acquire/release ordering before
/// mutating any column and never forms an aliased `&mut TransformHierarchyHeader`.
///
/// # Safety
/// `header` must point to a live `TransformHierarchyHeader` whose structure (slab pointers and
/// `count`) is immutable for the duration of the call, and no writer job may concurrently mutate
/// its local/world columns.
pub unsafe fn propagate_hierarchy_concurrent(
    header: *mut TransformHierarchyHeader,
    measured: bool,
) {
    if header.is_null() {
        return;
    }
    // SAFETY: `header` is valid and `flags` is a 4-byte-aligned `u32`.
    let flags_atomic = unsafe { &*ptr::addr_of!((*header).flags).cast::<AtomicU32>() };
    let mut cur = flags_atomic.load(Ordering::Acquire);
    if (cur & (HIERARCHY_FLAG_DIRTY | HIERARCHY_FLAG_PROPAGATING)) == 0 {
        return;
    }
    loop {
        if (cur & HIERARCHY_FLAG_PROPAGATING) != 0 {
            std::hint::spin_loop();
            cur = flags_atomic.load(Ordering::Acquire);
            continue;
        }
        if (cur & HIERARCHY_FLAG_DIRTY) == 0 {
            return;
        }
        match flags_atomic.compare_exchange_weak(
            cur,
            cur | HIERARCHY_FLAG_PROPAGATING,
            Ordering::Acquire,
            Ordering::Acquire,
        ) {
            Ok(_) => break,
            Err(observed) => cur = observed,
        }
    }

    struct PropagateGuard<'a> {
        flags: &'a AtomicU32,
        completed: bool,
    }
    impl Drop for PropagateGuard<'_> {
        fn drop(&mut self) {
            let mask = if self.completed {
                !(HIERARCHY_FLAG_DIRTY | HIERARCHY_FLAG_PARTIAL_READ | HIERARCHY_FLAG_PROPAGATING)
            } else {
                !HIERARCHY_FLAG_PROPAGATING
            };
            self.flags.fetch_and(mask, Ordering::Release);
        }
    }

    let mut guard = PropagateGuard {
        flags: flags_atomic,
        completed: false,
    };
    unsafe { propagate_hierarchy_locked(header, measured) };
    guard.completed = true;
}

/// Propagates world transforms for every dirty live node in `header` in a single topologically
/// ordered pass, reusing local TRS matrices across descendants with bit-exact Unity 6000.0 rounding.
///
/// Routes through [`propagate_hierarchy_concurrent`] so `flags` mutations always synchronize
/// atomically with `HIERARCHY_FLAG_PROPAGATING`.
///
/// # Safety
/// `header` must point to a live `TransformHierarchyHeader` whose structure is immutable for the
/// duration of the call.
pub unsafe fn propagate_hierarchy(header: &mut TransformHierarchyHeader, measured: bool) {
    unsafe { propagate_hierarchy_concurrent(header as *mut TransformHierarchyHeader, measured) };
}

/// Performs the topological propagation pass while the caller holds exclusive access to `header`'s
/// columns via `HIERARCHY_FLAG_PROPAGATING`. Never forms `&mut` to `header` itself or `&mut`
/// slices over already-clean slots so concurrent readers of clean slots and atomic loads on
/// `header.flags` never alias.
unsafe fn propagate_hierarchy_locked(header: *mut TransformHierarchyHeader, measured: bool) {
    let count = unsafe { (*header).count } as usize;
    if count == 0 {
        return;
    }

    let local_pos = unsafe { std::slice::from_raw_parts((*header).local_pos, count) };
    let local_rot = unsafe { std::slice::from_raw_parts((*header).local_rot, count) };
    let local_scale = unsafe { std::slice::from_raw_parts((*header).local_scale, count) };
    let parents = unsafe { std::slice::from_raw_parts((*header).parent_idx, count) };
    let world_pos = unsafe { (*header).world_pos };
    let world_rot = unsafe { (*header).world_rot };
    let world_lossy_scale = unsafe { (*header).world_lossy_scale };
    let local_to_world = unsafe { (*header).local_to_world };
    let flags = unsafe { (*header).node_flags };

    LOCAL_TRS_SCRATCH.with(|cell| {
        let mut scratch = cell.borrow_mut();
        let epoch = scratch.prepare(count);
        let LocalTrsScratch {
            stamp,
            local_trs,
            rot_delta,
            scale_sign,
            ..
        } = &mut *scratch;

        // Lazily compute `(local_trs, rot_delta, scale_sign)` only for ancestors actually visited
        // by at least one dirty node, reusing them across all descendants while preserving exact
        // Unity 6000.0 bottom-up multiplication order and rounding.
        #[inline(always)]
        #[allow(clippy::too_many_arguments)]
        unsafe fn ensure_ancestor(
            au: usize,
            epoch: u32,
            measured: bool,
            parents: &[i32],
            local_pos: &[[f32; 3]],
            local_rot: &[[f32; 4]],
            local_scale: &[[f32; 3]],
            local_to_world: *mut [f32; 16],
            flags: *mut u32,
            stamp: &mut [u32],
            local_trs: &mut [[f32; 16]],
            rot_delta: &mut [[f32; 9]],
            scale_sign: &mut [[f32; 3]],
        ) {
            if stamp[au] == epoch {
                return;
            }
            let anf = unsafe { *flags.add(au) };
            let adirty = (anf & NODE_FLAG_WORLD_DIRTY) != 0;
            if !adirty && parents[au] < 0 {
                local_trs[au] = unsafe { *local_to_world.add(au) };
                rot_delta[au] = math::rotate_hierarchy_delta(local_rot[au]);
            } else {
                let (m, rd) = math::trs_and_rot_delta(
                    local_pos[au],
                    local_rot[au],
                    local_scale[au],
                    measured,
                );
                local_trs[au] = m;
                rot_delta[au] = rd;
            }
            scale_sign[au] = math::reflect_rotation_signs(local_scale[au]);
            stamp[au] = epoch;
        }

        const ALIVE_DIRTY: u32 = NODE_FLAG_ALIVE | NODE_FLAG_WORLD_DIRTY;

        for i in 0..count {
            let nf = unsafe { *flags.add(i) };
            if (nf & ALIVE_DIRTY) != ALIVE_DIRTY {
                continue;
            }
            let p = parents[i];
            let has_children = (nf & NODE_FLAG_HAS_CHILDREN) != 0;

            let local_mat = if has_children {
                let (m, rd) =
                    math::trs_and_rot_delta(local_pos[i], local_rot[i], local_scale[i], measured);
                local_trs[i] = m;
                rot_delta[i] = rd;
                scale_sign[i] = math::reflect_rotation_signs(local_scale[i]);
                stamp[i] = epoch;
                m
            } else {
                math::trs(local_pos[i], local_rot[i], local_scale[i], measured)
            };

            let (mat, rot, pos) = if p < 0 {
                (local_mat, local_rot[i], local_pos[i])
            } else {
                let pu = p as usize;
                unsafe {
                    ensure_ancestor(
                        pu,
                        epoch,
                        measured,
                        parents,
                        local_pos,
                        local_rot,
                        local_scale,
                        local_to_world,
                        flags,
                        stamp,
                        local_trs,
                        rot_delta,
                        scale_sign,
                    );
                }
                let gp = parents[pu];
                if gp < 0 {
                    (
                        math::multiply_affine(&local_trs[pu], &local_mat),
                        math::multiply_hierarchy_rotation(
                            local_rot[pu],
                            math::reflect_rotation_with_signs(local_rot[i], scale_sign[pu]),
                        ),
                        math::transform_local_point_with_delta(
                            local_pos[pu],
                            &rot_delta[pu],
                            local_scale[pu],
                            local_pos[i],
                        ),
                    )
                } else {
                    let mut mat = math::multiply_affine(&local_trs[pu], &local_mat);
                    let mut rot = math::multiply_hierarchy_rotation(
                        local_rot[pu],
                        math::reflect_rotation_with_signs(local_rot[i], scale_sign[pu]),
                    );
                    let mut pos = math::transform_local_point_with_delta(
                        local_pos[pu],
                        &rot_delta[pu],
                        local_scale[pu],
                        local_pos[i],
                    );
                    let mut anc = gp;
                    while anc >= 0 {
                        let au = anc as usize;
                        unsafe {
                            ensure_ancestor(
                                au,
                                epoch,
                                measured,
                                parents,
                                local_pos,
                                local_rot,
                                local_scale,
                                local_to_world,
                                flags,
                                stamp,
                                local_trs,
                                rot_delta,
                                scale_sign,
                            );
                        }
                        mat = math::multiply_affine(&local_trs[au], &mat);
                        rot = math::multiply_hierarchy_rotation(
                            local_rot[au],
                            math::reflect_rotation_with_signs(rot, scale_sign[au]),
                        );
                        pos = math::transform_local_point_with_delta(
                            local_pos[au],
                            &rot_delta[au],
                            local_scale[au],
                            pos,
                        );
                        anc = parents[au];
                    }
                    (mat, rot, pos)
                }
            };

            unsafe {
                *local_to_world.add(i) = mat;
                *world_rot.add(i) = rot;
                *world_pos.add(i) = pos;
                *world_lossy_scale.add(i) = math::lossy_scale_from_world(rot, &mat);
                *flags.add(i) = nf & !NODE_FLAG_WORLD_DIRTY;
            }
        }
    });
}

/// Ensures `slot` has up-to-date cached world state (`world_pos`, `world_rot`, `world_lossy_scale`,
/// `local_to_world`).
///
/// Safe to call concurrently from multiple read-only threads/jobs targeting the same hierarchy:
/// fast-paths clean hierarchies with a single atomic acquire load on `flags`, serializes dirty
/// updates via `HIERARCHY_FLAG_PROPAGATING` with acquire/release ordering, and never forms an
/// aliased `&mut TransformHierarchyHeader`.
///
/// # Safety
/// `header` must point to a live `TransformHierarchyHeader` whose structure (slab pointers and
/// `count`) is immutable for the duration of the call, and no writer job may concurrently mutate
/// its local columns.
pub unsafe fn ensure_world_concurrent(
    header: *mut TransformHierarchyHeader,
    slot: u32,
    measured: bool,
) {
    if header.is_null() {
        return;
    }
    let count = unsafe { (*header).count } as usize;
    let idx = slot as usize;
    if idx >= count {
        return;
    }

    // SAFETY: `header` is valid and `flags` is a 4-byte-aligned `u32`.
    let flags_atomic = unsafe { &*ptr::addr_of!((*header).flags).cast::<AtomicU32>() };
    let mut cur = flags_atomic.load(Ordering::Acquire);
    if (cur & (HIERARCHY_FLAG_DIRTY | HIERARCHY_FLAG_PROPAGATING)) == 0 {
        return;
    }

    let acquired_flags = loop {
        if (cur & HIERARCHY_FLAG_PROPAGATING) != 0 {
            std::hint::spin_loop();
            cur = flags_atomic.load(Ordering::Acquire);
            continue;
        }
        if (cur & HIERARCHY_FLAG_DIRTY) == 0 {
            return;
        }
        match flags_atomic.compare_exchange_weak(
            cur,
            cur | HIERARCHY_FLAG_PROPAGATING,
            Ordering::Acquire,
            Ordering::Acquire,
        ) {
            Ok(_) => break cur,
            Err(observed) => cur = observed,
        }
    };

    enum FinishAction {
        ReleaseOnly,
        ClearDirty,
        MarkPartial,
    }
    struct EnsureGuard<'a> {
        flags: &'a AtomicU32,
        action: FinishAction,
    }
    impl Drop for EnsureGuard<'_> {
        fn drop(&mut self) {
            match self.action {
                FinishAction::ReleaseOnly => {
                    self.flags
                        .fetch_and(!HIERARCHY_FLAG_PROPAGATING, Ordering::Release);
                }
                FinishAction::ClearDirty => {
                    self.flags.fetch_and(
                        !(HIERARCHY_FLAG_DIRTY
                            | HIERARCHY_FLAG_PARTIAL_READ
                            | HIERARCHY_FLAG_PROPAGATING),
                        Ordering::Release,
                    );
                }
                FinishAction::MarkPartial => {
                    self.flags
                        .fetch_or(HIERARCHY_FLAG_PARTIAL_READ, Ordering::Relaxed);
                    self.flags
                        .fetch_and(!HIERARCHY_FLAG_PROPAGATING, Ordering::Release);
                }
            }
        }
    }

    let mut guard = EnsureGuard {
        flags: flags_atomic,
        action: FinishAction::ReleaseOnly,
    };

    let nf = unsafe { *(*header).node_flags.add(idx) };
    if (nf & NODE_FLAG_WORLD_DIRTY) == 0 {
        return;
    }

    let live_count = unsafe { (*header).live_count };
    if idx == 0 {
        unsafe {
            let lp = *(*header).local_pos;
            let lr = *(*header).local_rot;
            let ls = *(*header).local_scale;
            let mat = math::trs(lp, lr, ls, measured);
            *(*header).local_to_world = mat;
            *(*header).world_pos = lp;
            *(*header).world_rot = lr;
            *(*header).world_lossy_scale = math::lossy_scale_from_world(lr, &mat);
            *(*header).node_flags = nf & !NODE_FLAG_WORLD_DIRTY;
        }
        if live_count <= 1 {
            guard.action = FinishAction::ClearDirty;
        }
        return;
    }

    // IK alternates local writes and individual bone reads even on small rigs.
    // Read just the requested path until a second dirty read without a write
    // indicates a batch. With only a root and its child there is no other branch.
    if live_count <= 2 || (acquired_flags & HIERARCHY_FLAG_PARTIAL_READ) != 0 {
        unsafe { propagate_hierarchy_locked(header, measured) };
        guard.action = FinishAction::ClearDirty;
        return;
    }

    unsafe {
        let local_pos = std::slice::from_raw_parts((*header).local_pos, count);
        let local_rot = std::slice::from_raw_parts((*header).local_rot, count);
        let local_scale = std::slice::from_raw_parts((*header).local_scale, count);
        let parents = std::slice::from_raw_parts((*header).parent_idx, count);

        let mut mat = math::trs(local_pos[idx], local_rot[idx], local_scale[idx], measured);
        let mut rot = local_rot[idx];
        let mut pos = local_pos[idx];
        let mut anc = parents[idx];
        while anc >= 0 {
            let au = anc as usize;
            let pmat = math::trs(local_pos[au], local_rot[au], local_scale[au], measured);
            mat = math::multiply_affine(&pmat, &mat);
            rot = math::multiply_hierarchy_rotation(
                local_rot[au],
                math::reflect_rotation(rot, local_scale[au]),
            );
            pos = math::transform_local_point(local_pos[au], local_rot[au], local_scale[au], pos);
            anc = parents[au];
        }
        *(*header).local_to_world.add(idx) = mat;
        *(*header).world_rot.add(idx) = rot;
        *(*header).world_pos.add(idx) = pos;
        *(*header).world_lossy_scale.add(idx) = math::lossy_scale_from_world(rot, &mat);
        *(*header).node_flags.add(idx) = nf & !NODE_FLAG_WORLD_DIRTY;
    }
    guard.action = FinishAction::MarkPartial;
}

/// Ensures `slot` has up-to-date cached world state (`world_pos`, `world_rot`, `world_lossy_scale`,
/// `local_to_world`).
///
/// Routes through [`ensure_world_concurrent`] so `flags` updates always synchronize atomically.
///
/// # Safety
/// `header` must point to a live `TransformHierarchyHeader` whose structure is immutable for the
/// duration of the call.
pub unsafe fn ensure_world(header: &mut TransformHierarchyHeader, slot: u32, measured: bool) {
    unsafe { ensure_world_concurrent(header as *mut TransformHierarchyHeader, slot, measured) };
}

/// Computes `worldToLocalMatrix` for `slot` in exact Unity 6000.0 order.
///
/// # Safety
/// `header` must be valid and `slot < header.count`.
pub unsafe fn world_to_local_matrix(header: &TransformHierarchyHeader, slot: u32) -> [f32; 16] {
    let count = header.count as usize;
    let idx = slot as usize;
    if idx >= count {
        return math::MAT4_IDENTITY;
    }
    let local_pos = unsafe { std::slice::from_raw_parts(header.local_pos, count) };
    let local_rot = unsafe { std::slice::from_raw_parts(header.local_rot, count) };
    let local_scale = unsafe { std::slice::from_raw_parts(header.local_scale, count) };
    let parents = unsafe { std::slice::from_raw_parts(header.parent_idx, count) };

    let mut inv = math::inverse_trs(local_pos[idx], local_rot[idx], local_scale[idx], true);
    let mut anc = parents[idx];
    while anc >= 0 {
        let au = anc as usize;
        let p_inv = math::inverse_trs(local_pos[au], local_rot[au], local_scale[au], true);
        inv = math::multiply_affine(&inv, &p_inv);
        anc = parents[au];
    }
    inv
}

/// Transforms `point` from `slot`'s local space to world space (`Transform.TransformPoint`).
///
/// # Safety
/// `header` must be valid and `slot < header.count`.
pub unsafe fn transform_point(
    header: &TransformHierarchyHeader,
    slot: u32,
    mut point: [f32; 3],
) -> [f32; 3] {
    let count = header.count as usize;
    let idx = slot as usize;
    if idx >= count {
        return point;
    }
    let local_pos = unsafe { std::slice::from_raw_parts(header.local_pos, count) };
    let local_rot = unsafe { std::slice::from_raw_parts(header.local_rot, count) };
    let local_scale = unsafe { std::slice::from_raw_parts(header.local_scale, count) };
    let parents = unsafe { std::slice::from_raw_parts(header.parent_idx, count) };

    let mut anc = idx as i32;
    while anc >= 0 {
        let au = anc as usize;
        point = math::transform_local_point(local_pos[au], local_rot[au], local_scale[au], point);
        anc = parents[au];
    }
    point
}

#[inline]
fn walk_root_to_slot(parents: &[i32], slot: usize, mut f: impl FnMut(usize)) {
    let mut stack = [0usize; 64];
    let mut depth = 0usize;
    let mut cur = slot as i32;
    while cur >= 0 && depth < stack.len() {
        stack[depth] = cur as usize;
        depth += 1;
        cur = parents[cur as usize];
    }
    if cur < 0 {
        for i in (0..depth).rev() {
            f(stack[i]);
        }
    } else {
        let mut heap = Vec::with_capacity(depth + 32);
        heap.extend_from_slice(&stack[..depth]);
        while cur >= 0 {
            heap.push(cur as usize);
            cur = parents[cur as usize];
        }
        for &idx in heap.iter().rev() {
            f(idx);
        }
    }
}

/// Transforms a world-space point into `slot`'s local space (`Transform.InverseTransformPoint`).
///
/// # Safety
/// `header` must be valid and `slot < header.count`.
pub unsafe fn inverse_transform_point(
    header: &TransformHierarchyHeader,
    slot: u32,
    mut point: [f32; 3],
) -> [f32; 3] {
    let count = header.count as usize;
    let idx = slot as usize;
    if idx >= count {
        return point;
    }
    let local_pos = unsafe { std::slice::from_raw_parts(header.local_pos, count) };
    let local_rot = unsafe { std::slice::from_raw_parts(header.local_rot, count) };
    let local_scale = unsafe { std::slice::from_raw_parts(header.local_scale, count) };
    let parents = unsafe { std::slice::from_raw_parts(header.parent_idx, count) };

    walk_root_to_slot(parents, idx, |au| {
        let lp = local_pos[au];
        let diff = [point[0] - lp[0], point[1] - lp[1], point[2] - lp[2]];
        let rot = math::rotate_hierarchy_point(math::quat_inverse(local_rot[au]), diff);
        let ls = local_scale[au];
        point = [
            rot[0] * math::reciprocal_scale(ls[0]),
            rot[1] * math::reciprocal_scale(ls[1]),
            rot[2] * math::reciprocal_scale(ls[2]),
        ];
    });
    point
}

/// Transforms a world-space rotation into `slot`'s local space (`Transform.InverseHierarchyRotation`).
///
/// # Safety
/// `header` must be valid and `slot < header.count`.
pub unsafe fn inverse_hierarchy_rotation(
    header: &TransformHierarchyHeader,
    slot: u32,
    mut rotation: [f32; 4],
) -> [f32; 4] {
    let count = header.count as usize;
    let idx = slot as usize;
    if idx >= count {
        return rotation;
    }
    let local_rot = unsafe { std::slice::from_raw_parts(header.local_rot, count) };
    let local_scale = unsafe { std::slice::from_raw_parts(header.local_scale, count) };
    let parents = unsafe { std::slice::from_raw_parts(header.parent_idx, count) };

    walk_root_to_slot(parents, idx, |au| {
        let inv = math::multiply_hierarchy_rotation(math::quat_inverse(local_rot[au]), rotation);
        rotation = math::reflect_rotation(inv, local_scale[au]);
    });
    rotation
}
