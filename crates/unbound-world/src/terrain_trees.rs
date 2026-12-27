//! Native SoA storage, distance/LOD culling, transform/bounds computation, and prototype batching
//! for Terrain trees. Replaces per-tree managed `TreeRenderer` components with a compact per-terrain
//! native store updated only when `TerrainData.treeInstances` or terrain origin changes.

use std::sync::Mutex;

use crate::fast_hash::FastU32Map;
use crate::render_world::NativeLodParams;

pub const TREE_PART_FLAG_LEGACY: u32 = 1 << 0;
pub const TREE_PART_FLAG_BILLBOARD: u32 = 1 << 1;
pub const TREE_PART_FLAG_HAS_LOD: u32 = 1 << 2;

/// Prototype part metadata uploaded once per `BuildTrees` sync.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct NativeTerrainTreePartDesc {
    pub proto_index: u32,
    pub part_index: u32,
    pub flags: u32,
    pub lod_levels_mask: u32,
    pub lod_count: u32,
    pub lod_forced: i32,
    pub lod_size: f32,
    pub lod_local_ref: [f32; 3],
    pub root_rot: [f32; 4],
    pub root_scale: [f32; 3],
    pub part_to_root: [f32; 16],
    pub mesh_bounds_center: [f32; 3],
    pub mesh_bounds_extents: [f32; 3],
    pub bb_width: f32,
    pub bb_height: f32,
    pub bb_bottom: f32,
    pub lod_thresholds: [f32; 8],
}

/// Compact tree instance uploaded from `TerrainData.treeInstances` on rebuild.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct NativeTerrainTreeInstance {
    pub position: [f32; 3],
    pub width_scale: f32,
    pub height_scale: f32,
    pub rotation: f32,
    pub prototype_index: i32,
}

/// Per-camera culling parameters for `terrain_trees_cull`.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct NativeTerrainTreeCullParams {
    pub cam_pos: [f32; 3],
    pub tree_distance: f32,
    pub mesh_cutoff_sq: f32,
    pub has_atlas: i32,
    pub lod: NativeLodParams,
}

/// Visible tree draw emitted by `terrain_trees_cull`, sorted by `(proto_index, part_index, tree_index)`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NativeTerrainTreeVisibleDraw {
    pub tree_index: u32,
    pub part_index: u32,
    pub proto_index: u32,
    pub flags: u32,
    pub across_dist: f32,
    pub model: [f32; 16],
    pub bounds_center: [f32; 3],
    pub bounds_extents: [f32; 3],
}

/// Visible legacy tree billboard emitted by `terrain_trees_cull`, sorted far-to-near.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NativeTerrainLegacyBillboard {
    pub tree_index: u32,
    pub part_index: u32,
    pub across_sq: f32,
    pub world_pos: [f32; 3],
}

/// Output counts from `terrain_trees_cull`. When `draw_count > draw_cap` or
/// `billboard_count > billboard_cap`, the caller grows its scratch array and retries.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NativeTerrainTreeCullCounts {
    pub draw_count: u32,
    pub billboard_count: u32,
    pub written_draws: u32,
    pub written_billboards: u32,
}

#[derive(Clone, Copy)]
struct PrototypePartData {
    proto_index: u32,
    part_index: u32,
    flags: u32,
    lod_levels_mask: u32,
    lod_count: u32,
    lod_forced: i32,
    lod_size: f32,
    /// `first_part.root_matrix * lod_local_ref` precomputed once at upsert.
    lod_root_ref: [f32; 3],
    root_scale: [f32; 3],
    /// `first_part.root_matrix * part_to_root` precomputed once at upsert.
    root_to_part: [f32; 16],
    root_to_part_affine: bool,
    mesh_bounds_center: [f32; 3],
    mesh_bounds_extents: [f32; 3],
    bb_width: f32,
    bb_height: f32,
    bb_bottom: f32,
    lod_thresholds: [f32; 8],
}

/// Compact SoA tree store for a single Terrain.
struct TerrainTreeSet {
    parts: Vec<PrototypePartData>,
    /// True when every entry in `parts` has a strictly distinct `(proto_index, part_index)`.
    parts_strictly_unique: bool,
    /// Maps `prototype_index -> (start_part, end_part)` in `parts`.
    proto_ranges: Vec<(u32, u32)>,
    // SoA tree columns (only valid instances whose prototype has >= 1 part).
    tree_index: Vec<u32>,
    proto_index: Vec<u32>,
    world_x: Vec<f32>,
    world_y: Vec<f32>,
    world_z: Vec<f32>,
    width_scale: Vec<f32>,
    height_scale: Vec<f32>,
    /// Precomputed `cos(rotation) * width_scale` per tree instance.
    cos_ws: Vec<f32>,
    /// Precomputed `sin(rotation) * width_scale` per tree instance.
    sin_ws: Vec<f32>,
}

struct TerrainTreeStore {
    next_id: u32,
    sets: FastU32Map<TerrainTreeSet>,
    scratch_draws: Vec<NativeTerrainTreeVisibleDraw>,
    scratch_draws_sorted: Vec<NativeTerrainTreeVisibleDraw>,
    scratch_draw_part_slots: Vec<u32>,
    scratch_part_counts: Vec<u32>,
    scratch_billboards: Vec<NativeTerrainLegacyBillboard>,
}

impl TerrainTreeStore {
    fn new() -> Self {
        Self {
            next_id: 1,
            sets: FastU32Map::default(),
            scratch_draws: Vec::new(),
            scratch_draws_sorted: Vec::new(),
            scratch_draw_part_slots: Vec::new(),
            scratch_part_counts: Vec::new(),
            scratch_billboards: Vec::new(),
        }
    }

    fn alloc_id(&mut self) -> u32 {
        loop {
            let id = self.next_id;
            self.next_id = self.next_id.wrapping_add(1);
            if id != 0 && !self.sets.contains_key(&id) {
                return id;
            }
        }
    }
}

static TERRAIN_TREES: Mutex<Option<TerrainTreeStore>> = Mutex::new(None);

fn with_store<R>(f: impl FnOnce(&mut TerrainTreeStore) -> R) -> R {
    let mut guard = TERRAIN_TREES
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    let store = guard.get_or_insert_with(TerrainTreeStore::new);
    f(store)
}

pub(crate) fn reset_all() {
    with_store(|store| {
        store.sets.clear();
        store.sets.shrink_to_fit();
        store.scratch_draws.clear();
        store.scratch_draws.shrink_to_fit();
        store.scratch_draws_sorted.clear();
        store.scratch_draws_sorted.shrink_to_fit();
        store.scratch_draw_part_slots.clear();
        store.scratch_draw_part_slots.shrink_to_fit();
        store.scratch_part_counts.clear();
        store.scratch_part_counts.shrink_to_fit();
        store.scratch_billboards.clear();
        store.scratch_billboards.shrink_to_fit();
        store.next_id = 1;
    });
}

#[cfg(test)]
pub(crate) fn test_global_lock() -> std::sync::MutexGuard<'static, ()> {
    static TEST_LOCK: Mutex<()> = Mutex::new(());
    TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
pub(crate) fn terrain_trees_retained_bytes() -> usize {
    with_store(|store| {
        store.sets.capacity() * std::mem::size_of::<(u32, TerrainTreeSet)>()
            + store.scratch_draws.capacity() * std::mem::size_of::<NativeTerrainTreeVisibleDraw>()
            + store.scratch_draws_sorted.capacity()
                * std::mem::size_of::<NativeTerrainTreeVisibleDraw>()
            + store.scratch_draw_part_slots.capacity() * std::mem::size_of::<u32>()
            + store.scratch_part_counts.capacity() * std::mem::size_of::<u32>()
            + store.scratch_billboards.capacity()
                * std::mem::size_of::<NativeTerrainLegacyBillboard>()
    })
}

// ---------------------------------------------------------------------------
// Column-major 4x4 matrix & AABB math (matching UnityEngine.Matrix4x4)
// ---------------------------------------------------------------------------

#[inline(always)]
fn translation_matrix(t: [f32; 3]) -> [f32; 16] {
    [
        1.0, 0.0, 0.0, 0.0, // col 0
        0.0, 1.0, 0.0, 0.0, // col 1
        0.0, 0.0, 1.0, 0.0, // col 2
        t[0], t[1], t[2], 1.0, // col 3
    ]
}

#[inline(always)]
fn trs_quat_scale_zero_pos(q: [f32; 4], s: [f32; 3]) -> [f32; 16] {
    let x = q[0];
    let y = q[1];
    let z = q[2];
    let w = q[3];
    let x2 = x + x;
    let y2 = y + y;
    let z2 = z + z;
    let xx = x * x2;
    let xy = x * y2;
    let xz = x * z2;
    let yy = y * y2;
    let yz = y * z2;
    let zz = z * z2;
    let wx = w * x2;
    let wy = w * y2;
    let wz = w * z2;

    [
        (1.0 - (yy + zz)) * s[0],
        (xy + wz) * s[0],
        (xz - wy) * s[0],
        0.0,
        (xy - wz) * s[1],
        (1.0 - (xx + zz)) * s[1],
        (yz + wx) * s[1],
        0.0,
        (xz + wy) * s[2],
        (yz - wx) * s[2],
        (1.0 - (xx + yy)) * s[2],
        0.0,
        0.0,
        0.0,
        0.0,
        1.0,
    ]
}

/// Builds `Matrix4x4.TRS(pos, AngleAxis(rotRad * Rad2Deg, Vector3.up), (w, h, w))` from
/// precomputed `(cos * w, sin * w, h)` for the non-affine fallback path.
#[inline(always)]
fn trs_y_rot_scale_precomputed(pos: [f32; 3], cw: f32, sw: f32, height_scale: f32) -> [f32; 16] {
    [
        cw,
        0.0,
        -sw,
        0.0,
        0.0,
        height_scale,
        0.0,
        0.0,
        sw,
        0.0,
        cw,
        0.0,
        pos[0],
        pos[1],
        pos[2],
        1.0,
    ]
}

/// Sparse multiplication `TRS_Y(pos, cw, sw, hs) * b` where `b` is affine (`row3 == [0,0,0,1]`).
/// Uses 18 multiplies + 12 adds instead of two generic 4x4 matrix multiplies (128 muls + 96 adds).
#[inline(always)]
fn trs_y_mul_affine(pos: [f32; 3], cw: f32, sw: f32, hs: f32, b: &[f32; 16]) -> [f32; 16] {
    [
        cw * b[0] + sw * b[2],
        hs * b[1],
        -sw * b[0] + cw * b[2],
        0.0,
        cw * b[4] + sw * b[6],
        hs * b[5],
        -sw * b[4] + cw * b[6],
        0.0,
        cw * b[8] + sw * b[10],
        hs * b[9],
        -sw * b[8] + cw * b[10],
        0.0,
        cw * b[12] + sw * b[14] + pos[0],
        hs * b[13] + pos[1],
        -sw * b[12] + cw * b[14] + pos[2],
        1.0,
    ]
}

#[inline(always)]
fn is_affine_matrix(m: &[f32; 16]) -> bool {
    m[3] == 0.0 && m[7] == 0.0 && m[11] == 0.0 && m[15] == 1.0
}

#[inline(always)]
fn mat_mul_4x4(a: &[f32; 16], b: &[f32; 16]) -> [f32; 16] {
    let mut out = [0.0_f32; 16];
    for col in 0..4 {
        let b0 = b[col * 4];
        let b1 = b[col * 4 + 1];
        let b2 = b[col * 4 + 2];
        let b3 = b[col * 4 + 3];
        out[col * 4] = a[0] * b0 + a[4] * b1 + a[8] * b2 + a[12] * b3;
        out[col * 4 + 1] = a[1] * b0 + a[5] * b1 + a[9] * b2 + a[13] * b3;
        out[col * 4 + 2] = a[2] * b0 + a[6] * b1 + a[10] * b2 + a[14] * b3;
        out[col * 4 + 3] = a[3] * b0 + a[7] * b1 + a[11] * b2 + a[15] * b3;
    }
    out
}

#[inline(always)]
fn mat_mul_point3x4(m: &[f32; 16], p: [f32; 3]) -> [f32; 3] {
    [
        m[0] * p[0] + m[4] * p[1] + m[8] * p[2] + m[12],
        m[1] * p[0] + m[5] * p[1] + m[9] * p[2] + m[13],
        m[2] * p[0] + m[6] * p[1] + m[10] * p[2] + m[14],
    ]
}

/// Exact world AABB of an axis-aligned box `(center, extents)` transformed by `m`.
/// Guarantees non-negative extents even for negative-scale matrices.
#[inline(always)]
fn transform_aabb(m: &[f32; 16], center: [f32; 3], extents: [f32; 3]) -> ([f32; 3], [f32; 3]) {
    let wc = mat_mul_point3x4(m, center);
    let ex = extents[0].abs();
    let ey = extents[1].abs();
    let ez = extents[2].abs();
    let we = [
        m[0].abs() * ex + m[4].abs() * ey + m[8].abs() * ez,
        m[1].abs() * ex + m[5].abs() * ey + m[9].abs() * ez,
        m[2].abs() * ex + m[6].abs() * ey + m[10].abs() * ez,
    ];
    (wc, we)
}

/// Exact match to `LODGroup.LevelFor(in CameraLodParams, Vector3 reference, float worldSize)`.
#[inline(always)]
fn evaluate_lod_level(
    lod_count: u32,
    lod_forced: i32,
    lod_thresholds: &[f32; 8],
    reference: [f32; 3],
    world_size: f32,
    lod: &NativeLodParams,
) -> i32 {
    let count = (lod_count as usize).min(8);
    if count == 0 {
        return -1;
    }
    if lod_forced >= 0 {
        return lod_forced.min((count - 1) as i32);
    }
    if lod.has_camera == 0 {
        return 0;
    }
    let distance = if lod.orthographic != 0 {
        lod.dist_or_scale_sq
    } else {
        let dx = reference[0] - lod.cam_pos[0];
        let dy = reference[1] - lod.cam_pos[1];
        let dz = reference[2] - lod.cam_pos[2];
        ((dz * dz + dy * dy + dx * dx) * lod.dist_or_scale_sq).sqrt()
    };
    let start = lod.min_level.max(0) as usize;
    for i in start..count {
        if distance < world_size / lod_thresholds[i] {
            return i as i32;
        }
    }
    -1
}

// ---------------------------------------------------------------------------
// FFI entry points (all protected by `crate::ffi::ffi_guard!`)
// ---------------------------------------------------------------------------

pub(crate) extern "C" fn rw_terrain_trees_upsert(
    handle: u32,
    origin: *const f32,
    terrain_size: *const f32,
    parts: *const NativeTerrainTreePartDesc,
    part_count: u32,
    instances: *const NativeTerrainTreeInstance,
    instance_count: u32,
) -> u32 {
    crate::ffi::ffi_guard!("rw_terrain_trees_upsert", 0, {
        if origin.is_null() || terrain_size.is_null() {
            return 0;
        }
        if part_count > 0 && parts.is_null() {
            return 0;
        }
        if instance_count > 0 && instances.is_null() {
            return 0;
        }
        let orig = unsafe { [*origin, *origin.add(1), *origin.add(2)] };
        let tsize = unsafe { [*terrain_size, *terrain_size.add(1), *terrain_size.add(2)] };
        let in_parts = if part_count > 0 {
            unsafe { std::slice::from_raw_parts(parts, part_count as usize) }
        } else {
            &[]
        };
        let in_instances = if instance_count > 0 {
            unsafe { std::slice::from_raw_parts(instances, instance_count as usize) }
        } else {
            &[]
        };

        // Cap prototype indices to guard against malformed FFI payloads causing unbounded allocations.
        const MAX_TERRAIN_TREE_PROTOTYPES: u32 = 65_536;
        let mut max_proto = 0usize;
        for p in in_parts {
            if p.proto_index >= MAX_TERRAIN_TREE_PROTOTYPES {
                return 0;
            }
            max_proto = max_proto.max(p.proto_index as usize + 1);
        }

        // Convert and sort parts in O(P log P), then compute per-prototype ranges and
        // pre-multiplied `first_part.root_matrix * part_to_root` in one O(P) pass.
        let mut raw_parts: Vec<&NativeTerrainTreePartDesc> = in_parts.iter().collect();
        raw_parts.sort_unstable_by_key(|p| (p.proto_index, p.part_index));

        let mut sorted_parts: Vec<PrototypePartData> = Vec::with_capacity(raw_parts.len());
        let mut proto_ranges = vec![(0u32, 0u32); max_proto];
        let mut parts_strictly_unique = true;
        let mut cursor = 0usize;
        while cursor < raw_parts.len() {
            let proto = raw_parts[cursor].proto_index as usize;
            let start = cursor as u32;
            let first = raw_parts[cursor];
            let first_root_mat = trs_quat_scale_zero_pos(first.root_rot, first.root_scale);
            let lod_root_ref = mat_mul_point3x4(&first_root_mat, first.lod_local_ref);
            let mut prev_part_index = None;
            while cursor < raw_parts.len() && raw_parts[cursor].proto_index as usize == proto {
                let p = raw_parts[cursor];
                if prev_part_index == Some(p.part_index) {
                    parts_strictly_unique = false;
                }
                prev_part_index = Some(p.part_index);
                let root_to_part = mat_mul_4x4(&first_root_mat, &p.part_to_root);
                let root_to_part_affine = is_affine_matrix(&root_to_part);
                sorted_parts.push(PrototypePartData {
                    proto_index: p.proto_index,
                    part_index: p.part_index,
                    flags: p.flags,
                    lod_levels_mask: p.lod_levels_mask,
                    lod_count: p.lod_count,
                    lod_forced: p.lod_forced,
                    lod_size: p.lod_size,
                    lod_root_ref,
                    root_scale: p.root_scale,
                    root_to_part,
                    root_to_part_affine,
                    mesh_bounds_center: p.mesh_bounds_center,
                    mesh_bounds_extents: p.mesh_bounds_extents,
                    bb_width: p.bb_width,
                    bb_height: p.bb_height,
                    bb_bottom: p.bb_bottom,
                    lod_thresholds: p.lod_thresholds,
                });
                cursor += 1;
            }
            proto_ranges[proto] = (start, cursor as u32);
        }

        // Build compact SoA columns for all tree instances whose prototype has at least one part.
        let cap = in_instances.len();
        let mut tree_index = Vec::with_capacity(cap);
        let mut proto_index = Vec::with_capacity(cap);
        let mut world_x = Vec::with_capacity(cap);
        let mut world_y = Vec::with_capacity(cap);
        let mut world_z = Vec::with_capacity(cap);
        let mut width_scale = Vec::with_capacity(cap);
        let mut height_scale = Vec::with_capacity(cap);
        let mut cos_ws = Vec::with_capacity(cap);
        let mut sin_ws = Vec::with_capacity(cap);

        for (idx, inst) in in_instances.iter().enumerate() {
            if inst.prototype_index < 0 {
                continue;
            }
            let p_idx = inst.prototype_index as usize;
            if p_idx >= proto_ranges.len() {
                continue;
            }
            let (ps, pe) = proto_ranges[p_idx];
            if ps == pe {
                continue;
            }
            let (s, c) = inst.rotation.sin_cos();
            tree_index.push(idx as u32);
            proto_index.push(p_idx as u32);
            world_x.push(orig[0] + inst.position[0] * tsize[0]);
            world_y.push(orig[1] + inst.position[1] * tsize[1]);
            world_z.push(orig[2] + inst.position[2] * tsize[2]);
            width_scale.push(inst.width_scale);
            height_scale.push(inst.height_scale);
            cos_ws.push(c * inst.width_scale);
            sin_ws.push(s * inst.width_scale);
        }

        let set = TerrainTreeSet {
            parts: sorted_parts,
            parts_strictly_unique,
            proto_ranges,
            tree_index,
            proto_index,
            world_x,
            world_y,
            world_z,
            width_scale,
            height_scale,
            cos_ws,
            sin_ws,
        };

        with_store(|store| {
            let id = if handle != 0 && store.sets.contains_key(&handle) {
                handle
            } else {
                store.alloc_id()
            };
            store.sets.insert(id, set);
            id
        })
    })
}

pub(crate) extern "C" fn rw_terrain_trees_destroy(handle: u32) {
    crate::ffi::ffi_guard!("rw_terrain_trees_destroy", (), {
        if handle == 0 {
            return;
        }
        with_store(|store| {
            store.sets.remove(&handle);
        });
    })
}

pub(crate) extern "C" fn rw_terrain_trees_cull(
    handle: u32,
    params: *const NativeTerrainTreeCullParams,
    out_draws: *mut NativeTerrainTreeVisibleDraw,
    draw_cap: u32,
    out_billboards: *mut NativeTerrainLegacyBillboard,
    billboard_cap: u32,
    out_counts: *mut NativeTerrainTreeCullCounts,
) {
    crate::ffi::ffi_guard!("rw_terrain_trees_cull", (), {
        if out_counts.is_null() {
            return;
        }
        let mut counts = NativeTerrainTreeCullCounts::default();
        if handle == 0 || params.is_null() {
            unsafe { *out_counts = counts };
            return;
        }
        let p = unsafe { *params };
        let dist_sq = p.tree_distance * p.tree_distance;
        let mesh_cutoff_sq = p.mesh_cutoff_sq;
        let has_atlas = p.has_atlas != 0;
        let cam_x = p.cam_pos[0];
        let cam_y = p.cam_pos[1];
        let cam_z = p.cam_pos[2];

        with_store(|store| {
            let Some(set) = store.sets.get(&handle) else {
                return;
            };
            store.scratch_draws.clear();
            store.scratch_draw_part_slots.clear();
            store.scratch_billboards.clear();
            let part_len = set.parts.len();
            let use_bucket_scatter = set.parts_strictly_unique && part_len > 0;
            if use_bucket_scatter {
                store.scratch_part_counts.clear();
                store.scratch_part_counts.resize(part_len, 0);
            }

            let n = set.tree_index.len();
            for i in 0..n {
                let p_idx = set.proto_index[i] as usize;
                let (ps, pe) = set.proto_ranges[p_idx];
                if ps == pe {
                    continue;
                }
                let wx = set.world_x[i];
                let wy = set.world_y[i];
                let wz = set.world_z[i];
                let first_part = &set.parts[ps as usize];

                // Legacy tree prototypes always have a single part.
                if (first_part.flags & TREE_PART_FLAG_LEGACY) != 0 {
                    let dx = wx - cam_x;
                    let dz = wz - cam_z;
                    let across_sq = dx * dx + dz * dz;
                    if across_sq >= dist_sq {
                        continue;
                    }
                    let t_idx = set.tree_index[i];
                    if across_sq >= mesh_cutoff_sq && has_atlas {
                        store.scratch_billboards.push(NativeTerrainLegacyBillboard {
                            tree_index: t_idx,
                            part_index: first_part.part_index,
                            across_sq,
                            world_pos: [wx, wy, wz],
                        });
                        continue;
                    }
                    let ws = set.width_scale[i];
                    let hs = set.height_scale[i];
                    let sx = first_part.root_scale[0] * ws;
                    let sy = first_part.root_scale[1] * hs;
                    let sz = first_part.root_scale[2] * ws;
                    let bc = first_part.mesh_bounds_center;
                    let be = first_part.mesh_bounds_extents;
                    store.scratch_draws.push(NativeTerrainTreeVisibleDraw {
                        tree_index: t_idx,
                        part_index: first_part.part_index,
                        proto_index: first_part.proto_index,
                        flags: first_part.flags,
                        across_dist: across_sq.sqrt(),
                        model: translation_matrix([wx, wy, wz]),
                        bounds_center: [bc[0] * sx + wx, bc[1] * sy + wy, bc[2] * sz + wz],
                        bounds_extents: [
                            be[0].abs() * sx.abs(),
                            be[1].abs() * sy.abs(),
                            be[2].abs() * sz.abs(),
                        ],
                    });
                    if use_bucket_scatter {
                        store.scratch_draw_part_slots.push(ps);
                        store.scratch_part_counts[ps as usize] += 1;
                    }
                    continue;
                }

                // Standard / LODGroup / SpeedTree billboard tree: 3D distance check first.
                let dx = wx - cam_x;
                let dy = wy - cam_y;
                let dz = wz - cam_z;
                if dx * dx + dy * dy + dz * dz > dist_sq {
                    continue;
                }

                let ws = set.width_scale[i];
                let hs = set.height_scale[i];
                let cw = set.cos_ws[i];
                let sw = set.sin_ws[i];
                let t_idx = set.tree_index[i];

                // Evaluate LOD level BEFORE computing any 4x4 matrix so LOD-culled trees and
                // billboard-only LOD levels perform zero 4x4 matrix multiplications.
                let has_lod = (first_part.flags & TREE_PART_FLAG_HAS_LOD) != 0;
                let active_lod = if has_lod {
                    let lr = first_part.lod_root_ref;
                    let reference = [
                        cw * lr[0] + sw * lr[2] + wx,
                        hs * lr[1] + wy,
                        -sw * lr[0] + cw * lr[2] + wz,
                    ];
                    let group_size = first_part.lod_size
                        * (first_part.root_scale[0] * ws)
                            .abs()
                            .max((first_part.root_scale[1] * hs).abs());
                    let level = evaluate_lod_level(
                        first_part.lod_count,
                        first_part.lod_forced,
                        &first_part.lod_thresholds,
                        reference,
                        group_size,
                        &p.lod,
                    );
                    if level < 0 || level >= 32 {
                        continue;
                    }
                    level as u32
                } else {
                    0
                };

                for part_slot in ps as usize..pe as usize {
                    let part = &set.parts[part_slot];
                    if has_lod && (part.lod_levels_mask & (1u32 << active_lod)) == 0 {
                        continue;
                    }
                    if (part.flags & TREE_PART_FLAG_BILLBOARD) != 0 {
                        let bws = ws * part.root_scale[0];
                        let bhs = hs * part.root_scale[1];
                        let half_w = (part.bb_width * bws).abs() * 0.5;
                        let half_h = (part.bb_height * bhs).abs() * 0.5;
                        let center_y = wy + (part.bb_bottom + part.bb_height * 0.5) * bhs;
                        store.scratch_draws.push(NativeTerrainTreeVisibleDraw {
                            tree_index: t_idx,
                            part_index: part.part_index,
                            proto_index: part.proto_index,
                            flags: part.flags,
                            across_dist: 0.0,
                            model: translation_matrix([wx, wy, wz]),
                            bounds_center: [wx, center_y, wz],
                            bounds_extents: [half_w, half_h, half_w],
                        });
                    } else {
                        let model = if part.root_to_part_affine {
                            trs_y_mul_affine([wx, wy, wz], cw, sw, hs, &part.root_to_part)
                        } else {
                            let trs = trs_y_rot_scale_precomputed([wx, wy, wz], cw, sw, hs);
                            mat_mul_4x4(&trs, &part.root_to_part)
                        };
                        let (bc, be) = transform_aabb(
                            &model,
                            part.mesh_bounds_center,
                            part.mesh_bounds_extents,
                        );
                        store.scratch_draws.push(NativeTerrainTreeVisibleDraw {
                            tree_index: t_idx,
                            part_index: part.part_index,
                            proto_index: part.proto_index,
                            flags: part.flags,
                            across_dist: 0.0,
                            model,
                            bounds_center: bc,
                            bounds_extents: be,
                        });
                    }
                    if use_bucket_scatter {
                        store.scratch_draw_part_slots.push(part_slot as u32);
                        store.scratch_part_counts[part_slot] += 1;
                    }
                }
            }

            // Sort legacy billboards far-to-near, tie-breaking by tree_index ascending.
            store.scratch_billboards.sort_unstable_by(|a, b| {
                if a.across_sq != b.across_sq {
                    b.across_sq.total_cmp(&a.across_sq)
                } else {
                    a.tree_index.cmp(&b.tree_index)
                }
            });

            let total_draws = store.scratch_draws.len();
            counts.draw_count = total_draws as u32;
            counts.billboard_count = store.scratch_billboards.len() as u32;

            // Batch visible draws by (proto_index, part_index, tree_index) for material/mesh coherence.
            // Because `set.parts` is pre-sorted by `(proto_index, part_index)` and tree instances
            // are visited in strictly ascending `tree_index` order, an O(N + P) counting scatter
            // produces the exact sorted order without O(N log N) sorting of 108-byte structs.
            if use_bucket_scatter && total_draws > 1 {
                let mut offset = 0u32;
                for c in &mut store.scratch_part_counts {
                    let cnt = *c;
                    *c = offset;
                    offset += cnt;
                }
                if !out_draws.is_null() && draw_cap as usize >= total_draws {
                    for (draw, &part_slot) in store
                        .scratch_draws
                        .iter()
                        .zip(store.scratch_draw_part_slots.iter())
                    {
                        let dst = store.scratch_part_counts[part_slot as usize] as usize;
                        store.scratch_part_counts[part_slot as usize] = (dst + 1) as u32;
                        unsafe {
                            *out_draws.add(dst) = *draw;
                        }
                    }
                    counts.written_draws = total_draws as u32;
                } else if !out_draws.is_null() && draw_cap > 0 {
                    store.scratch_draws_sorted.clear();
                    store
                        .scratch_draws_sorted
                        .resize(total_draws, NativeTerrainTreeVisibleDraw::default());
                    for (draw, &part_slot) in store
                        .scratch_draws
                        .iter()
                        .zip(store.scratch_draw_part_slots.iter())
                    {
                        let dst = store.scratch_part_counts[part_slot as usize] as usize;
                        store.scratch_part_counts[part_slot as usize] = (dst + 1) as u32;
                        store.scratch_draws_sorted[dst] = *draw;
                    }
                    let n_copy = total_draws.min(draw_cap as usize);
                    unsafe {
                        std::ptr::copy_nonoverlapping(
                            store.scratch_draws_sorted.as_ptr(),
                            out_draws,
                            n_copy,
                        );
                    }
                    counts.written_draws = n_copy as u32;
                }
            } else {
                if total_draws > 1 {
                    store
                        .scratch_draws
                        .sort_unstable_by_key(|d| (d.proto_index, d.part_index, d.tree_index));
                }
                if !out_draws.is_null() && draw_cap > 0 {
                    let n_copy = total_draws.min(draw_cap as usize);
                    unsafe {
                        std::ptr::copy_nonoverlapping(
                            store.scratch_draws.as_ptr(),
                            out_draws,
                            n_copy,
                        );
                    }
                    counts.written_draws = n_copy as u32;
                }
            }

            if !out_billboards.is_null() && billboard_cap > 0 {
                let n_copy = (store.scratch_billboards.len()).min(billboard_cap as usize);
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        store.scratch_billboards.as_ptr(),
                        out_billboards,
                        n_copy,
                    );
                }
                counts.written_billboards = n_copy as u32;
            }
        });

        unsafe { *out_counts = counts };
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identity_mat() -> [f32; 16] {
        [
            1.0, 0.0, 0.0, 0.0, //
            0.0, 1.0, 0.0, 0.0, //
            0.0, 0.0, 1.0, 0.0, //
            0.0, 0.0, 0.0, 1.0,
        ]
    }

    #[test]
    fn terrain_trees_cull_batches_by_prototype_and_evaluates_lod_and_legacy_billboards() {
        let _guard = test_global_lock();
        let mut parts = Vec::new();
        // Prototype 0: LOD0 mesh + LOD1 billboard
        parts.push(NativeTerrainTreePartDesc {
            proto_index: 0,
            part_index: 0,
            flags: TREE_PART_FLAG_HAS_LOD,
            lod_levels_mask: 1 << 0,
            lod_count: 2,
            lod_forced: -1,
            lod_size: 4.0,
            lod_local_ref: [0.0, 2.0, 0.0],
            root_rot: [0.0, 0.0, 0.0, 1.0],
            root_scale: [1.0, 1.0, 1.0],
            part_to_root: identity_mat(),
            mesh_bounds_center: [0.0, 2.0, 0.0],
            mesh_bounds_extents: [1.0, 2.0, 1.0],
            bb_width: 0.0,
            bb_height: 0.0,
            bb_bottom: 0.0,
            lod_thresholds: [0.2, 0.01, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
        });
        parts.push(NativeTerrainTreePartDesc {
            proto_index: 0,
            part_index: 1,
            flags: TREE_PART_FLAG_HAS_LOD | TREE_PART_FLAG_BILLBOARD,
            lod_levels_mask: 1 << 1,
            lod_count: 2,
            lod_forced: -1,
            lod_size: 4.0,
            lod_local_ref: [0.0, 2.0, 0.0],
            root_rot: [0.0, 0.0, 0.0, 1.0],
            root_scale: [1.0, 1.0, 1.0],
            part_to_root: identity_mat(),
            mesh_bounds_center: [0.0; 3],
            mesh_bounds_extents: [0.0; 3],
            bb_width: 4.0,
            bb_height: 8.0,
            bb_bottom: 0.0,
            lod_thresholds: [0.2, 0.01, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
        });
        // Prototype 1: Legacy tree
        parts.push(NativeTerrainTreePartDesc {
            proto_index: 1,
            part_index: 2,
            flags: TREE_PART_FLAG_LEGACY,
            lod_levels_mask: 0,
            lod_count: 0,
            lod_forced: -1,
            lod_size: 0.0,
            lod_local_ref: [0.0; 3],
            root_rot: [0.0, 0.0, 0.0, 1.0],
            root_scale: [1.0, 1.0, 1.0],
            part_to_root: identity_mat(),
            mesh_bounds_center: [0.0, 1.5, 0.0],
            mesh_bounds_extents: [1.0, 1.5, 1.0],
            bb_width: 0.0,
            bb_height: 0.0,
            bb_bottom: 0.0,
            lod_thresholds: [0.0; 8],
        });

        let instances = [
            // Near proto 0 -> LOD0 mesh
            NativeTerrainTreeInstance {
                position: [0.05, 0.0, 0.0], // x=5
                width_scale: 1.0,
                height_scale: 1.0,
                rotation: 0.0,
                prototype_index: 0,
            },
            // Far proto 0 with negative scale -> LOD1 billboard with non-negative extents
            NativeTerrainTreeInstance {
                position: [0.40, 0.0, 0.0], // x=40
                width_scale: -2.0,
                height_scale: -1.5,
                rotation: 0.5,
                prototype_index: 0,
            },
            // Beyond treeDistance (x=120) -> culled
            NativeTerrainTreeInstance {
                position: [1.20, 0.0, 0.0],
                width_scale: 1.0,
                height_scale: 1.0,
                rotation: 0.0,
                prototype_index: 0,
            },
            // Legacy near (x=10 < cutoff 25) -> mesh draw
            NativeTerrainTreeInstance {
                position: [0.10, 0.0, 0.0],
                width_scale: 1.0,
                height_scale: 1.0,
                rotation: 0.0,
                prototype_index: 1,
            },
            // Legacy billboard closer (x=35) and farther (x=60) -> far-to-near order [5, 4]
            NativeTerrainTreeInstance {
                position: [0.35, 0.0, 0.0],
                width_scale: 1.0,
                height_scale: 1.0,
                rotation: 0.0,
                prototype_index: 1,
            },
            NativeTerrainTreeInstance {
                position: [0.60, 0.0, 0.0],
                width_scale: 1.0,
                height_scale: 1.0,
                rotation: 0.0,
                prototype_index: 1,
            },
        ];

        let origin = [0.0_f32, 0.0, 0.0];
        let terrain_size = [100.0_f32, 10.0, 100.0];
        let handle = rw_terrain_trees_upsert(
            0,
            origin.as_ptr(),
            terrain_size.as_ptr(),
            parts.as_ptr(),
            parts.len() as u32,
            instances.as_ptr(),
            instances.len() as u32,
        );
        assert_ne!(handle, 0);

        let params = NativeTerrainTreeCullParams {
            cam_pos: [0.0, 2.0, 0.0],
            tree_distance: 100.0,
            mesh_cutoff_sq: 25.0 * 25.0,
            has_atlas: 1,
            lod: NativeLodParams {
                cam_pos: [0.0, 2.0, 0.0],
                dist_or_scale_sq: 4.0, // scale = 2.0 -> 90 deg FOV, lodBias = 1
                min_level: 0,
                orthographic: 0,
                has_camera: 1,
                _pad: 0,
            },
        };

        let mut draws = [NativeTerrainTreeVisibleDraw::default(); 8];
        let mut bbs = [NativeTerrainLegacyBillboard::default(); 8];
        let mut counts = NativeTerrainTreeCullCounts::default();
        rw_terrain_trees_cull(
            handle,
            &params,
            draws.as_mut_ptr(),
            draws.len() as u32,
            bbs.as_mut_ptr(),
            bbs.len() as u32,
            &mut counts,
        );

        assert_eq!(counts.draw_count, 3);
        assert_eq!(counts.written_draws, 3);
        // Batched order: (proto=0, part=0, tree=0), (proto=0, part=1, tree=1), (proto=1, part=2, tree=3)
        assert_eq!(
            (
                draws[0].proto_index,
                draws[0].part_index,
                draws[0].tree_index
            ),
            (0, 0, 0)
        );
        assert_eq!(
            (
                draws[1].proto_index,
                draws[1].part_index,
                draws[1].tree_index
            ),
            (0, 1, 1)
        );
        assert_eq!(
            (
                draws[2].proto_index,
                draws[2].part_index,
                draws[2].tree_index
            ),
            (1, 2, 3)
        );
        // Negative-scaled billboard still has non-negative extents.
        assert!(draws[1].bounds_extents[0] >= 0.0);
        assert!(draws[1].bounds_extents[1] >= 0.0);
        assert!(draws[1].bounds_extents[2] >= 0.0);

        // Legacy billboards sorted far-to-near: tree 5 (x=60) before tree 4 (x=35).
        assert_eq!(counts.billboard_count, 2);
        assert_eq!(counts.written_billboards, 2);
        assert_eq!(bbs[0].tree_index, 5);
        assert_eq!(bbs[1].tree_index, 4);

        rw_terrain_trees_destroy(handle);
    }

    #[test]
    fn terrain_trees_abi_sizes_and_malformed_proto_index_guard() {
        assert_eq!(std::mem::size_of::<NativeTerrainTreePartDesc>(), 200);
        assert_eq!(std::mem::size_of::<NativeTerrainTreeInstance>(), 28);
        assert_eq!(std::mem::size_of::<NativeTerrainTreeCullParams>(), 56);
        assert_eq!(std::mem::size_of::<NativeTerrainTreeVisibleDraw>(), 108);
        assert_eq!(std::mem::size_of::<NativeTerrainLegacyBillboard>(), 24);
        assert_eq!(std::mem::size_of::<NativeTerrainTreeCullCounts>(), 16);

        let bad_part = NativeTerrainTreePartDesc {
            proto_index: u32::MAX,
            part_index: 0,
            flags: 0,
            lod_levels_mask: 0,
            lod_count: 0,
            lod_forced: -1,
            lod_size: 0.0,
            lod_local_ref: [0.0; 3],
            root_rot: [0.0, 0.0, 0.0, 1.0],
            root_scale: [1.0; 3],
            part_to_root: identity_mat(),
            mesh_bounds_center: [0.0; 3],
            mesh_bounds_extents: [0.0; 3],
            bb_width: 0.0,
            bb_height: 0.0,
            bb_bottom: 0.0,
            lod_thresholds: [0.0; 8],
        };
        let origin = [0.0_f32; 3];
        let size = [100.0_f32; 3];
        assert_eq!(
            rw_terrain_trees_upsert(
                0,
                origin.as_ptr(),
                size.as_ptr(),
                &bad_part,
                1,
                std::ptr::null(),
                0
            ),
            0
        );
    }
}
