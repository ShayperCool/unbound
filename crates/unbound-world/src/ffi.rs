//! The native world C API table (`WorldApi`), mirrored in `managed/UnityEngine/Core/TransformWorld.cs`.

use crate::hierarchy::{self, TransformHierarchyHeader};
use crate::particles::{self, ParticleApi};
use crate::world;

/// Version of [`WorldApi`]; both Rust and managed sides verify this before installing.
pub const WORLD_API_VERSION: u32 = 2;

#[repr(C)]
pub struct WorldApi {
    pub version: u32,
    /// `(is_rect, instance_id, capacity) -> *mut TransformHierarchyHeader`
    pub create_root: extern "C" fn(i32, i32, u32) -> *mut TransformHierarchyHeader,
    /// `(header)` — unregisters and frees the pinned header and its backing SoA slab.
    pub destroy_hierarchy: extern "C" fn(*mut TransformHierarchyHeader),
    /// `(header, new_capacity)` — reallocates the backing SoA slab to `new_capacity` (`>= count`).
    pub reserve: extern "C" fn(*mut TransformHierarchyHeader, u32),
    /// `(header, parent_slot, local_pos*, local_rot*, local_scale*, version, pose_version, node_flags, instance_id) -> slot`
    pub append_node: extern "C" fn(
        *mut TransformHierarchyHeader,
        i32,
        *const f32,
        *const f32,
        *const f32,
        i32,
        i32,
        u32,
        i32,
    ) -> i32,
    /// `(header, slot) -> tombstoned count`
    pub tombstone_subtree: extern "C" fn(*mut TransformHierarchyHeader, u32) -> u32,
    /// `(header, new_capacity, out_slot_map_or_null)`
    pub compact_and_reserve: extern "C" fn(*mut TransformHierarchyHeader, u32, *mut i32),
    /// `(header, capacity)` — resets `header` for a bulk pre-order rebuild.
    pub reset_for_rebuild: extern "C" fn(*mut TransformHierarchyHeader, u32),
    /// `(header, slot, pose_changed)` — marks `slot` and its descendants dirty (leaf-fast, lock-free).
    pub mark_subtree_dirty: extern "C" fn(*mut TransformHierarchyHeader, u32, i32),
    /// `(header, slot, measured)` — ensures `slot` has clean world pose/matrix (lock-free).
    pub ensure_world: extern "C" fn(*mut TransformHierarchyHeader, u32, i32),
    /// `(header, measured)` — propagates all dirty nodes in `header` (lock-free).
    pub propagate_hierarchy: extern "C" fn(*mut TransformHierarchyHeader, i32),
    /// `(measured, include_rect) -> dirty hierarchies propagated` (parallel over `unbound-jobs`).
    pub propagate_all: extern "C" fn(i32, i32) -> u32,
    /// `(header, slot, out_matrix16)` — computes `worldToLocalMatrix` (lock-free).
    pub world_to_local_matrix: extern "C" fn(*const TransformHierarchyHeader, u32, *mut f32),
    /// `(header, slot, in_point3, out_point3)` — `Transform.TransformPoint` (lock-free).
    pub transform_point: extern "C" fn(*const TransformHierarchyHeader, u32, *const f32, *mut f32),
    /// `(header, slot, in_point3, out_point3)` — `Transform.InverseTransformPoint` (lock-free).
    pub inverse_transform_point:
        extern "C" fn(*const TransformHierarchyHeader, u32, *const f32, *mut f32),
    /// `(header, slot, in_quat4, out_quat4)` — `Transform.InverseHierarchyRotation` (lock-free).
    pub inverse_hierarchy_rotation:
        extern "C" fn(*const TransformHierarchyHeader, u32, *const f32, *mut f32),
    /// Frees all registered hierarchies (clean teardown/reset).
    pub reset_all: extern "C" fn(),
    /// Native particle simulation and noise API (`ParticleApi`).
    pub particle_api: extern "C" fn() -> *const ParticleApi,
}

static API: WorldApi = WorldApi {
    version: WORLD_API_VERSION,
    create_root,
    destroy_hierarchy,
    reserve,
    append_node,
    tombstone_subtree,
    compact_and_reserve,
    reset_for_rebuild,
    mark_subtree_dirty,
    ensure_world,
    propagate_hierarchy,
    propagate_all,
    world_to_local_matrix,
    transform_point,
    inverse_transform_point,
    inverse_hierarchy_rotation,
    reset_all,
    particle_api,
};

/// Returns the static `WorldApi` table for `unbound-runtime`.
pub fn api() -> &'static WorldApi {
    &API
}

/// Returns the static `WorldApi` table when loaded as a shared library (e.g. managed tests).
#[unsafe(no_mangle)]
pub extern "C" fn unbound_world_api() -> *const WorldApi {
    &API
}

extern "C" fn create_root(
    is_rect: i32,
    instance_id: i32,
    capacity: u32,
) -> *mut TransformHierarchyHeader {
    world::create_root(is_rect != 0, instance_id, capacity)
}

extern "C" fn destroy_hierarchy(header: *mut TransformHierarchyHeader) {
    // SAFETY: caller ensures `header` came from `create_root` and is no longer referenced.
    unsafe { world::destroy_hierarchy(header) };
}

extern "C" fn reserve(header: *mut TransformHierarchyHeader, new_capacity: u32) {
    if header.is_null() {
        return;
    }
    // SAFETY: caller holds exclusive access to `header`.
    unsafe { hierarchy::reserve(&mut *header, new_capacity) };
}

extern "C" fn append_node(
    header: *mut TransformHierarchyHeader,
    parent_slot: i32,
    local_pos: *const f32,
    local_rot: *const f32,
    local_scale: *const f32,
    version: i32,
    pose_version: i32,
    node_flags: u32,
    instance_id: i32,
) -> i32 {
    if header.is_null() || local_pos.is_null() || local_rot.is_null() || local_scale.is_null() {
        return -1;
    }
    // SAFETY: caller passes valid non-null pointers to 3, 4, 3 floats respectively.
    unsafe {
        let pos = [*local_pos, *local_pos.add(1), *local_pos.add(2)];
        let rot = [
            *local_rot,
            *local_rot.add(1),
            *local_rot.add(2),
            *local_rot.add(3),
        ];
        let scale = [*local_scale, *local_scale.add(1), *local_scale.add(2)];
        hierarchy::append_node(
            &mut *header,
            parent_slot,
            pos,
            rot,
            scale,
            version,
            pose_version,
            node_flags,
            instance_id,
        )
    }
}

extern "C" fn tombstone_subtree(header: *mut TransformHierarchyHeader, slot: u32) -> u32 {
    if header.is_null() {
        return 0;
    }
    // SAFETY: caller holds exclusive access to `header`.
    unsafe { hierarchy::tombstone_subtree(&mut *header, slot) }
}

extern "C" fn compact_and_reserve(
    header: *mut TransformHierarchyHeader,
    new_capacity: u32,
    out_slot_map: *mut i32,
) {
    if header.is_null() {
        return;
    }
    // SAFETY: caller holds exclusive access to `header` and sized `out_slot_map`.
    unsafe { hierarchy::compact_and_reserve(&mut *header, new_capacity, out_slot_map) };
}

extern "C" fn reset_for_rebuild(header: *mut TransformHierarchyHeader, capacity: u32) {
    if header.is_null() {
        return;
    }
    // SAFETY: caller holds exclusive access to `header`.
    unsafe { hierarchy::reset_for_rebuild(&mut *header, capacity) };
}

extern "C" fn mark_subtree_dirty(
    header: *mut TransformHierarchyHeader,
    slot: u32,
    pose_changed: i32,
) {
    if header.is_null() {
        return;
    }
    // SAFETY: caller has exclusive write access to `header`.
    unsafe { hierarchy::mark_subtree_dirty(&mut *header, slot, pose_changed != 0) };
}

extern "C" fn ensure_world(header: *mut TransformHierarchyHeader, slot: u32, measured: i32) {
    if header.is_null() {
        return;
    }
    // SAFETY: caller has exclusive write access to `header`.
    unsafe { hierarchy::ensure_world(&mut *header, slot, measured != 0) };
}

extern "C" fn propagate_hierarchy(header: *mut TransformHierarchyHeader, measured: i32) {
    if header.is_null() {
        return;
    }
    // SAFETY: `header` is live and structurally immutable; concurrent callers serialize via
    // `HIERARCHY_FLAG_PROPAGATING` with acquire/release ordering.
    unsafe { hierarchy::propagate_hierarchy_concurrent(header, measured != 0) };
}

extern "C" fn propagate_all(measured: i32, include_rect: i32) -> u32 {
    world::propagate_all(measured != 0, include_rect != 0)
}

extern "C" fn world_to_local_matrix(
    header: *const TransformHierarchyHeader,
    slot: u32,
    out_mat: *mut f32,
) {
    if header.is_null() || out_mat.is_null() {
        return;
    }
    // SAFETY: `header` is valid and `out_mat` points to 16 writable floats.
    unsafe {
        let mat = hierarchy::world_to_local_matrix(&*header, slot);
        std::ptr::copy_nonoverlapping(mat.as_ptr(), out_mat, 16);
    }
}

extern "C" fn transform_point(
    header: *const TransformHierarchyHeader,
    slot: u32,
    in_point: *const f32,
    out_point: *mut f32,
) {
    if header.is_null() || in_point.is_null() || out_point.is_null() {
        return;
    }
    // SAFETY: `in_point` and `out_point` point to 3 floats.
    unsafe {
        let p = [*in_point, *in_point.add(1), *in_point.add(2)];
        let r = hierarchy::transform_point(&*header, slot, p);
        *out_point = r[0];
        *out_point.add(1) = r[1];
        *out_point.add(2) = r[2];
    }
}

extern "C" fn inverse_transform_point(
    header: *const TransformHierarchyHeader,
    slot: u32,
    in_point: *const f32,
    out_point: *mut f32,
) {
    if header.is_null() || in_point.is_null() || out_point.is_null() {
        return;
    }
    // SAFETY: `in_point` and `out_point` point to 3 floats.
    unsafe {
        let p = [*in_point, *in_point.add(1), *in_point.add(2)];
        let r = hierarchy::inverse_transform_point(&*header, slot, p);
        *out_point = r[0];
        *out_point.add(1) = r[1];
        *out_point.add(2) = r[2];
    }
}

extern "C" fn inverse_hierarchy_rotation(
    header: *const TransformHierarchyHeader,
    slot: u32,
    in_quat: *const f32,
    out_quat: *mut f32,
) {
    if header.is_null() || in_quat.is_null() || out_quat.is_null() {
        return;
    }
    // SAFETY: `in_quat` and `out_quat` point to 4 floats.
    unsafe {
        let q = [*in_quat, *in_quat.add(1), *in_quat.add(2), *in_quat.add(3)];
        let r = hierarchy::inverse_hierarchy_rotation(&*header, slot, q);
        *out_quat = r[0];
        *out_quat.add(1) = r[1];
        *out_quat.add(2) = r[2];
        *out_quat.add(3) = r[3];
    }
}

extern "C" fn reset_all() {
    // SAFETY: caller ensures no active references remain.
    unsafe { world::reset_all() };
}

extern "C" fn particle_api() -> *const ParticleApi {
    particles::api()
}
