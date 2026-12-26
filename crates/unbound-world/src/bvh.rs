//! Allocation-reusing, degenerate-safe flat binary BVH with leaf-packed SoA bounds for SIMD culling.
//!
//! Only finite, non-empty renderer AABBs live in the BVH; renderers with non-finite (`NaN`/`Inf`)
//! or non-positive extents (`ex <= 0 && ey <= 0 && ez <= 0`) are tracked in compact side lists so
//! BVH bounds can never be corrupted and culling matches brute-force IEEE-754 semantics bit-for-bit.

/// Sentinel values in `slot_to_leaf_pos` for slots not stored in BVH leaves.
const POS_EXCLUDED: u32 = u32::MAX;
const POS_EMPTY: u32 = u32::MAX - 1;
const POS_NON_FINITE: u32 = u32::MAX - 2;

/// Active finite renderer count above which BVH acceleration is used.
pub const BVH_THRESHOLD: usize = 512;

/// Maximum renderers per leaf node (matches 8-wide AVX2 / 2x4-wide SSE2 & NEON SIMD).
const LEAF_SIZE: usize = 8;

/// Number of SAH histogram bins along the split axis.
const SAH_BINS: usize = 8;

/// Flat BVH node storing center/extents AABB plus subtree layer and shadow-mode masks.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct BvhNode {
    pub cx: f32,
    pub cy: f32,
    pub cz: f32,
    pub ex: f32,
    pub ey: f32,
    pub ez: f32,
    /// When `count == 0`: index of left child (`right = first + 1`).
    /// When `count > 0`: starting offset into `leaf_*` arrays.
    pub first: u32,
    /// `0` for internal nodes, `1..=LEAF_SIZE` for leaf nodes.
    pub count: u32,
    /// Union of `(1u32 << layer)` across all renderers in this subtree.
    pub layer_mask: u32,
    /// Union of `(1u8 << shadow_casting_mode)` across all renderers in this subtree.
    pub shadow_mode_mask: u8,
    /// Union of `(1u8 << shadow_casting_mode)` across all non-lightmapped renderers in this
    /// subtree, allowing `exclude_lightmapped` shadow splits to prune static lightmapped subtrees
    /// in O(1).
    pub dynamic_shadow_mode_mask: u8,
    pub _pad: [u8; 2],
}

impl Default for BvhNode {
    fn default() -> Self {
        Self {
            cx: 0.0,
            cy: 0.0,
            cz: 0.0,
            ex: 0.0,
            ey: 0.0,
            ez: 0.0,
            first: 0,
            count: 0,
            layer_mask: 0,
            shadow_mode_mask: 0,
            dynamic_shadow_mode_mask: 0,
            _pad: [0; 2],
        }
    }
}

/// Persistent BVH accelerator reusing all backing buffers across frames.
#[derive(Default)]
pub struct RendererBvh {
    pub nodes: Vec<BvhNode>,
    pub node_parent: Vec<u32>,

    /// Leaf-packed SoA columns ordered by leaf (`nodes[i].first .. +count`) for contiguous SIMD.
    pub leaf_slots: Vec<u32>,
    pub leaf_cx: Vec<f32>,
    pub leaf_cy: Vec<f32>,
    pub leaf_cz: Vec<f32>,
    pub leaf_ex: Vec<f32>,
    pub leaf_ey: Vec<f32>,
    pub leaf_ez: Vec<f32>,

    /// Side lists outside the BVH so NaN/Inf and zero-extent bounds never corrupt tree AABBs.
    pub empty_slots: Vec<u32>,
    pub non_finite_slots: Vec<u32>,

    /// Reverse map from renderer `slot` -> index in `leaf_slots` (`u32::MAX` if not in BVH).
    slot_to_leaf_pos: Vec<u32>,
    /// Reverse map from renderer `slot` -> leaf node index in `nodes` (`u32::MAX` if not in BVH).
    slot_to_leaf_node: Vec<u32>,

    /// Reusable build scratch buffers.
    build_slots: Vec<u32>,
    build_stack: Vec<(u32, usize, usize)>,
    /// Reusable deferred-refit scratch buffers (always zeroed `dirty_refit_bits`).
    dirty_refit_leaves: Vec<u32>,
    dirty_refit_bits: Vec<u64>,

    /// True whenever structural add/remove/compact or heavy churn requires a full rebuild.
    pub dirty_structure: bool,
    /// Number of incremental refits since the last full build.
    pub(crate) refit_count: usize,
    /// Number of active finite renderers stored in the current BVH.
    pub finite_count: usize,
}

#[derive(Clone, Copy)]
struct Aabb {
    min: [f32; 3],
    max: [f32; 3],
}

impl Aabb {
    #[inline]
    fn empty() -> Self {
        Self {
            min: [f32::INFINITY; 3],
            max: [f32::NEG_INFINITY; 3],
        }
    }

    #[inline]
    fn expand_box(&mut self, cx: f32, cy: f32, cz: f32, ex: f32, ey: f32, ez: f32) {
        // Use abs(extents) so negative-extent bounds are conservatively enclosed by BVH nodes.
        let ax = ex.abs();
        let ay = ey.abs();
        let az = ez.abs();
        let min_x = cx - ax;
        let max_x = cx + ax;
        let min_y = cy - ay;
        let max_y = cy + ay;
        let min_z = cz - az;
        let max_z = cz + az;
        if min_x < self.min[0] {
            self.min[0] = min_x;
        }
        if min_y < self.min[1] {
            self.min[1] = min_y;
        }
        if min_z < self.min[2] {
            self.min[2] = min_z;
        }
        if max_x > self.max[0] {
            self.max[0] = max_x;
        }
        if max_y > self.max[1] {
            self.max[1] = max_y;
        }
        if max_z > self.max[2] {
            self.max[2] = max_z;
        }
    }

    #[inline]
    fn expand_point(&mut self, x: f32, y: f32, z: f32) {
        if x < self.min[0] {
            self.min[0] = x;
        }
        if y < self.min[1] {
            self.min[1] = y;
        }
        if z < self.min[2] {
            self.min[2] = z;
        }
        if x > self.max[0] {
            self.max[0] = x;
        }
        if y > self.max[1] {
            self.max[1] = y;
        }
        if z > self.max[2] {
            self.max[2] = z;
        }
    }

    #[inline]
    fn union(&self, other: &Self) -> Self {
        Self {
            min: [
                self.min[0].min(other.min[0]),
                self.min[1].min(other.min[1]),
                self.min[2].min(other.min[2]),
            ],
            max: [
                self.max[0].max(other.max[0]),
                self.max[1].max(other.max[1]),
                self.max[2].max(other.max[2]),
            ],
        }
    }

    #[inline]
    fn half_area(&self) -> f32 {
        let dx = (self.max[0] - self.min[0]).max(0.0);
        let dy = (self.max[1] - self.min[1]).max(0.0);
        let dz = (self.max[2] - self.min[2]).max(0.0);
        dx * dy + dy * dz + dz * dx
    }

    #[inline]
    fn to_center_extents(&self) -> ([f32; 3], [f32; 3]) {
        // Compute in f64 to avoid overflow when `max - min` spans huge finite coordinates.
        let cx = ((self.min[0] as f64 + self.max[0] as f64) * 0.5) as f32;
        let cy = ((self.min[1] as f64 + self.max[1] as f64) * 0.5) as f32;
        let cz = ((self.min[2] as f64 + self.max[2] as f64) * 0.5) as f32;
        // Inflate slightly to cover rounding from min/max -> center/extents conversion.
        let ex = (((self.max[0] as f64 - self.min[0] as f64) * 0.5) as f32).max(0.0);
        let ey = (((self.max[1] as f64 - self.min[1] as f64) * 0.5) as f32).max(0.0);
        let ez = (((self.max[2] as f64 - self.min[2] as f64) * 0.5) as f32).max(0.0);
        let pad_x = (cx.abs().max(ex) * 1e-5).max(1e-5);
        let pad_y = (cy.abs().max(ey) * 1e-5).max(1e-5);
        let pad_z = (cz.abs().max(ez) * 1e-5).max(1e-5);
        ([cx, cy, cz], [ex + pad_x, ey + pad_y, ez + pad_z])
    }
}

/// Upper magnitude bound for BVH coordinates/extents so `min`/`max` differences and
/// `to_center_extents` padding (`* 1e-5`) can never overflow `f32::MAX` to `+Inf`/`NaN`.
const BVH_MAX_COORD: f32 = 1e36;

/// Classifies whether a renderer's world bounds belong in the BVH, the empty-extent side list,
/// or the non-finite side list. Extreme finite coordinates above `BVH_MAX_COORD` are routed to
/// the non-finite side list so they are still tested via exact scalar IEEE-754 plane checks.
#[inline]
pub fn is_finite_bounds(cx: f32, cy: f32, cz: f32, ex: f32, ey: f32, ez: f32) -> bool {
    cx.is_finite()
        && cy.is_finite()
        && cz.is_finite()
        && ex.is_finite()
        && ey.is_finite()
        && ez.is_finite()
        && cx.abs() <= BVH_MAX_COORD
        && cy.abs() <= BVH_MAX_COORD
        && cz.abs() <= BVH_MAX_COORD
        && ex.abs() <= BVH_MAX_COORD
        && ey.abs() <= BVH_MAX_COORD
        && ez.abs() <= BVH_MAX_COORD
}

#[inline]
pub fn is_empty_extents(ex: f32, ey: f32, ez: f32) -> bool {
    ex <= 0.0 && ey <= 0.0 && ez <= 0.0
}

impl RendererBvh {
    pub fn clear(&mut self) {
        self.nodes.clear();
        self.nodes.shrink_to_fit();
        self.node_parent.clear();
        self.node_parent.shrink_to_fit();
        self.leaf_slots.clear();
        self.leaf_slots.shrink_to_fit();
        self.leaf_cx.clear();
        self.leaf_cx.shrink_to_fit();
        self.leaf_cy.clear();
        self.leaf_cy.shrink_to_fit();
        self.leaf_cz.clear();
        self.leaf_cz.shrink_to_fit();
        self.leaf_ex.clear();
        self.leaf_ex.shrink_to_fit();
        self.leaf_ey.clear();
        self.leaf_ey.shrink_to_fit();
        self.leaf_ez.clear();
        self.leaf_ez.shrink_to_fit();
        self.empty_slots.clear();
        self.empty_slots.shrink_to_fit();
        self.non_finite_slots.clear();
        self.non_finite_slots.shrink_to_fit();
        self.slot_to_leaf_pos.clear();
        self.slot_to_leaf_pos.shrink_to_fit();
        self.slot_to_leaf_node.clear();
        self.slot_to_leaf_node.shrink_to_fit();
        self.build_slots.clear();
        self.build_slots.shrink_to_fit();
        self.build_stack.clear();
        self.build_stack.shrink_to_fit();
        self.dirty_refit_leaves.clear();
        self.dirty_refit_leaves.shrink_to_fit();
        self.dirty_refit_bits.clear();
        self.dirty_refit_bits.shrink_to_fit();
        self.dirty_structure = true;
        self.refit_count = 0;
        self.finite_count = 0;
    }

    #[inline]
    pub fn is_built(&self) -> bool {
        !self.dirty_structure && !self.nodes.is_empty()
    }

    /// Marks structure dirty (add/remove/compact).
    #[inline]
    pub fn mark_structure_dirty(&mut self) {
        self.dirty_structure = true;
    }

    /// Updates a single moved renderer's bounds in the existing BVH, refitting its leaf and
    /// ancestor AABBs if needed. Falls back to scheduling a rebuild if the renderer changed
    /// classification (finite <-> empty/non-finite) or churn exceeded threshold.
    #[allow(clippy::too_many_arguments)]
    pub fn update_slot_bounds(
        &mut self,
        slot: u32,
        cx: f32,
        cy: f32,
        cz: f32,
        ex: f32,
        ey: f32,
        ez: f32,
        layer: u8,
        shadow_mode: u8,
        is_lightmapped: bool,
    ) {
        if self.dirty_structure || self.nodes.is_empty() {
            return;
        }
        let s = slot as usize;
        if s >= self.slot_to_leaf_pos.len() {
            self.dirty_structure = true;
            return;
        }
        let pos = self.slot_to_leaf_pos[s];
        let finite = is_finite_bounds(cx, cy, cz, ex, ey, ez);
        let empty = finite && is_empty_extents(ex, ey, ez);
        let wants_bvh = finite && !empty;

        if pos == POS_EXCLUDED {
            // Excluded from BVH (inactive, forceRenderingOff, or GPU-driven); bounds updates
            // never affect BVH structure.
            return;
        }
        if pos == POS_EMPTY {
            if !empty {
                self.dirty_structure = true;
            }
            return;
        }
        if pos == POS_NON_FINITE {
            if finite {
                self.dirty_structure = true;
            }
            return;
        }
        if !wants_bvh {
            // Moved out of finite non-empty into empty/non-finite side list.
            self.dirty_structure = true;
            return;
        }

        let p = pos as usize;
        self.leaf_cx[p] = cx;
        self.leaf_cy[p] = cy;
        self.leaf_cz[p] = cz;
        self.leaf_ex[p] = ex;
        self.leaf_ey[p] = ey;
        self.leaf_ez[p] = ez;

        let leaf_idx = self.slot_to_leaf_node[s] as usize;
        let leaf = &mut self.nodes[leaf_idx];
        let layer_bit = 1u32 << (layer & 31);
        let shadow_bit = 1u8 << (shadow_mode & 3);
        let dyn_shadow_bit = if is_lightmapped { 0 } else { shadow_bit };
        let meta_expanded = (leaf.layer_mask & layer_bit) == 0
            || (leaf.shadow_mode_mask & shadow_bit) == 0
            || (leaf.dynamic_shadow_mode_mask & dyn_shadow_bit) != dyn_shadow_bit;
        let ax = ex.abs();
        let ay = ey.abs();
        let az = ez.abs();
        let fits_x = (cx - ax) >= (leaf.cx - leaf.ex) && (cx + ax) <= (leaf.cx + leaf.ex);
        let fits_y = (cy - ay) >= (leaf.cy - leaf.ey) && (cy + ay) <= (leaf.cy + leaf.ey);
        let fits_z = (cz - az) >= (leaf.cz - leaf.ez) && (cz + az) <= (leaf.cz + leaf.ez);
        if fits_x && fits_y && fits_z && !meta_expanded {
            return;
        }

        // Recompute this leaf's AABB from its <= LEAF_SIZE items, then propagate up to root.
        let start = leaf.first as usize;
        let end = start + leaf.count as usize;
        let mut aabb = Aabb::empty();
        for i in start..end {
            aabb.expand_box(
                self.leaf_cx[i],
                self.leaf_cy[i],
                self.leaf_cz[i],
                self.leaf_ex[i],
                self.leaf_ey[i],
                self.leaf_ez[i],
            );
        }
        let (nc, ne) = aabb.to_center_extents();
        leaf.cx = nc[0];
        leaf.cy = nc[1];
        leaf.cz = nc[2];
        leaf.ex = ne[0];
        leaf.ey = ne[1];
        leaf.ez = ne[2];
        leaf.layer_mask |= layer_bit;
        leaf.shadow_mode_mask |= shadow_bit;
        leaf.dynamic_shadow_mode_mask |= dyn_shadow_bit;

        let mut cur = leaf_idx;
        while cur != 0 {
            let parent_idx = self.node_parent[cur] as usize;
            let left_idx = self.nodes[parent_idx].first as usize;
            let right_idx = left_idx + 1;
            let l = self.nodes[left_idx];
            let r = self.nodes[right_idx];
            let mut merged = Aabb::empty();
            merged.expand_box(l.cx, l.cy, l.cz, l.ex, l.ey, l.ez);
            merged.expand_box(r.cx, r.cy, r.cz, r.ex, r.ey, r.ez);
            let (pc, pe) = merged.to_center_extents();
            let new_layer = l.layer_mask | r.layer_mask;
            let new_shadow = l.shadow_mode_mask | r.shadow_mode_mask;
            let new_dyn_shadow = l.dynamic_shadow_mode_mask | r.dynamic_shadow_mode_mask;
            let pnode = &mut self.nodes[parent_idx];
            let changed = pnode.cx.to_bits() != pc[0].to_bits()
                || pnode.cy.to_bits() != pc[1].to_bits()
                || pnode.cz.to_bits() != pc[2].to_bits()
                || pnode.ex.to_bits() != pe[0].to_bits()
                || pnode.ey.to_bits() != pe[1].to_bits()
                || pnode.ez.to_bits() != pe[2].to_bits()
                || pnode.layer_mask != new_layer
                || pnode.shadow_mode_mask != new_shadow
                || pnode.dynamic_shadow_mode_mask != new_dyn_shadow;
            if !changed {
                break;
            }
            pnode.cx = pc[0];
            pnode.cy = pc[1];
            pnode.cz = pc[2];
            pnode.ex = pe[0];
            pnode.ey = pe[1];
            pnode.ez = pe[2];
            pnode.layer_mask = new_layer;
            pnode.shadow_mode_mask = new_shadow;
            pnode.dynamic_shadow_mode_mask = new_dyn_shadow;
            cur = parent_idx;
        }

        self.refit_count += 1;
        if self.refit_count > (self.finite_count / 4).max(256) {
            self.dirty_structure = true;
        }
    }

    /// Updates a moved slot's leaf bounds and queues its leaf node for deduplicated bottom-up
    /// refitting via [`flush_dirty_refits`], avoiding redundant root walks when many transforms
    /// move in the same frame.
    #[allow(clippy::too_many_arguments)]
    pub fn update_slot_bounds_deferred(
        &mut self,
        slot: u32,
        cx: f32,
        cy: f32,
        cz: f32,
        ex: f32,
        ey: f32,
        ez: f32,
        layer: u8,
        shadow_mode: u8,
        is_lightmapped: bool,
    ) {
        if self.dirty_structure || self.nodes.is_empty() {
            return;
        }
        let s = slot as usize;
        if s >= self.slot_to_leaf_pos.len() {
            self.dirty_structure = true;
            return;
        }
        let pos = self.slot_to_leaf_pos[s];
        let finite = is_finite_bounds(cx, cy, cz, ex, ey, ez);
        let empty = finite && is_empty_extents(ex, ey, ez);
        let wants_bvh = finite && !empty;

        if pos == POS_EXCLUDED {
            return;
        }
        if pos == POS_EMPTY {
            if !empty {
                self.dirty_structure = true;
            }
            return;
        }
        if pos == POS_NON_FINITE {
            if finite {
                self.dirty_structure = true;
            }
            return;
        }
        if !wants_bvh {
            self.dirty_structure = true;
            return;
        }

        let p = pos as usize;
        self.leaf_cx[p] = cx;
        self.leaf_cy[p] = cy;
        self.leaf_cz[p] = cz;
        self.leaf_ex[p] = ex;
        self.leaf_ey[p] = ey;
        self.leaf_ez[p] = ez;

        let leaf_idx = self.slot_to_leaf_node[s] as usize;
        let leaf = &mut self.nodes[leaf_idx];
        let layer_bit = 1u32 << (layer & 31);
        let shadow_bit = 1u8 << (shadow_mode & 3);
        let dyn_shadow_bit = if is_lightmapped { 0 } else { shadow_bit };
        let meta_expanded = (leaf.layer_mask & layer_bit) == 0
            || (leaf.shadow_mode_mask & shadow_bit) == 0
            || (leaf.dynamic_shadow_mode_mask & dyn_shadow_bit) != dyn_shadow_bit;
        let ax = ex.abs();
        let ay = ey.abs();
        let az = ez.abs();
        let fits_x = (cx - ax) >= (leaf.cx - leaf.ex) && (cx + ax) <= (leaf.cx + leaf.ex);
        let fits_y = (cy - ay) >= (leaf.cy - leaf.ey) && (cy + ay) <= (leaf.cy + leaf.ey);
        let fits_z = (cz - az) >= (leaf.cz - leaf.ez) && (cz + az) <= (leaf.cz + leaf.ez);
        if fits_x && fits_y && fits_z && !meta_expanded {
            return;
        }

        leaf.layer_mask |= layer_bit;
        leaf.shadow_mode_mask |= shadow_bit;
        leaf.dynamic_shadow_mode_mask |= dyn_shadow_bit;

        self.refit_count += 1;
        if self.refit_count > (self.finite_count / 4).max(256) {
            self.dirty_structure = true;
            return;
        }

        let words = self.nodes.len().div_ceil(64);
        if self.dirty_refit_bits.len() < words {
            self.dirty_refit_bits.resize(words, 0);
        }
        let w = leaf_idx >> 6;
        let bit = 1u64 << (leaf_idx & 63);
        if (self.dirty_refit_bits[w] & bit) == 0 {
            self.dirty_refit_bits[w] |= bit;
            self.dirty_refit_leaves.push(leaf_idx as u32);
        }
    }

    /// Flushes all queued deferred leaf refits bottom-up, recomputing each affected leaf and
    /// internal ancestor node at most once (exploiting pre-order `node_parent[c] < c`).
    pub fn flush_dirty_refits(&mut self) {
        if self.dirty_refit_leaves.is_empty() {
            return;
        }
        if self.dirty_structure || self.nodes.is_empty() {
            for &leaf_u32 in &self.dirty_refit_leaves {
                let idx = leaf_u32 as usize;
                let w = idx >> 6;
                if w < self.dirty_refit_bits.len() {
                    self.dirty_refit_bits[w] = 0;
                }
            }
            self.dirty_refit_leaves.clear();
            return;
        }

        let mut max_word = 0usize;
        let mut any_parent = false;
        for i in 0..self.dirty_refit_leaves.len() {
            let leaf_idx = self.dirty_refit_leaves[i] as usize;
            self.dirty_refit_bits[leaf_idx >> 6] &= !(1u64 << (leaf_idx & 63));
            let start = self.nodes[leaf_idx].first as usize;
            let end = start + self.nodes[leaf_idx].count as usize;
            let mut aabb = Aabb::empty();
            for j in start..end {
                aabb.expand_box(
                    self.leaf_cx[j],
                    self.leaf_cy[j],
                    self.leaf_cz[j],
                    self.leaf_ex[j],
                    self.leaf_ey[j],
                    self.leaf_ez[j],
                );
            }
            let (nc, ne) = aabb.to_center_extents();
            let leaf = &mut self.nodes[leaf_idx];
            leaf.cx = nc[0];
            leaf.cy = nc[1];
            leaf.cz = nc[2];
            leaf.ex = ne[0];
            leaf.ey = ne[1];
            leaf.ez = ne[2];

            if leaf_idx != 0 {
                let parent_idx = self.node_parent[leaf_idx] as usize;
                let pw = parent_idx >> 6;
                self.dirty_refit_bits[pw] |= 1u64 << (parent_idx & 63);
                if pw > max_word {
                    max_word = pw;
                }
                any_parent = true;
            }
        }
        self.dirty_refit_leaves.clear();

        if !any_parent {
            return;
        }

        // Sweep internal ancestors in strictly descending index order (parent_idx < child_idx
        // in pre-order BVH layout, so every child is finalized before its parent).
        for w in (0..=max_word).rev() {
            let mut word = self.dirty_refit_bits[w];
            if word == 0 {
                continue;
            }
            self.dirty_refit_bits[w] = 0;
            while word != 0 {
                let bit = 63 - word.leading_zeros() as usize;
                word &= !(1u64 << bit);
                let node_idx = (w << 6) + bit;
                let left_idx = self.nodes[node_idx].first as usize;
                let right_idx = left_idx + 1;
                let l = self.nodes[left_idx];
                let r = self.nodes[right_idx];
                let mut merged = Aabb::empty();
                merged.expand_box(l.cx, l.cy, l.cz, l.ex, l.ey, l.ez);
                merged.expand_box(r.cx, r.cy, r.cz, r.ex, r.ey, r.ez);
                let (pc, pe) = merged.to_center_extents();
                let new_layer = l.layer_mask | r.layer_mask;
                let new_shadow = l.shadow_mode_mask | r.shadow_mode_mask;
                let new_dyn_shadow = l.dynamic_shadow_mode_mask | r.dynamic_shadow_mode_mask;
                let pnode = &mut self.nodes[node_idx];
                let changed = pnode.cx.to_bits() != pc[0].to_bits()
                    || pnode.cy.to_bits() != pc[1].to_bits()
                    || pnode.cz.to_bits() != pc[2].to_bits()
                    || pnode.ex.to_bits() != pe[0].to_bits()
                    || pnode.ey.to_bits() != pe[1].to_bits()
                    || pnode.ez.to_bits() != pe[2].to_bits()
                    || pnode.layer_mask != new_layer
                    || pnode.shadow_mode_mask != new_shadow
                    || pnode.dynamic_shadow_mode_mask != new_dyn_shadow;
                if changed {
                    pnode.cx = pc[0];
                    pnode.cy = pc[1];
                    pnode.cz = pc[2];
                    pnode.ex = pe[0];
                    pnode.ey = pe[1];
                    pnode.ez = pe[2];
                    pnode.layer_mask = new_layer;
                    pnode.shadow_mode_mask = new_shadow;
                    pnode.dynamic_shadow_mode_mask = new_dyn_shadow;
                    if node_idx != 0 {
                        let parent_idx = self.node_parent[node_idx] as usize;
                        let pw = parent_idx >> 6;
                        let pbit = 1u64 << (parent_idx & 63);
                        if pw == w {
                            word |= pbit;
                        } else {
                            self.dirty_refit_bits[pw] |= pbit;
                        }
                    }
                }
            }
        }
    }

    /// Updates layer/shadow metadata masks upward for a single slot when its layer or shadow mode
    /// changed without moving.
    pub fn update_slot_metadata(
        &mut self,
        slot: u32,
        layer: u8,
        shadow_mode: u8,
        is_lightmapped: bool,
    ) {
        if self.dirty_structure || self.nodes.is_empty() {
            return;
        }
        let s = slot as usize;
        if s >= self.slot_to_leaf_node.len() {
            return;
        }
        let leaf_idx = self.slot_to_leaf_node[s];
        if leaf_idx == u32::MAX {
            return;
        }
        let layer_bit = 1u32 << (layer & 31);
        let shadow_bit = 1u8 << (shadow_mode & 3);
        let dyn_shadow_bit = if is_lightmapped { 0 } else { shadow_bit };
        let mut cur = leaf_idx as usize;
        loop {
            let node = &mut self.nodes[cur];
            let changed = (node.layer_mask & layer_bit) == 0
                || (node.shadow_mode_mask & shadow_bit) == 0
                || (node.dynamic_shadow_mode_mask & dyn_shadow_bit) != dyn_shadow_bit;
            node.layer_mask |= layer_bit;
            node.shadow_mode_mask |= shadow_bit;
            node.dynamic_shadow_mode_mask |= dyn_shadow_bit;
            if !changed || cur == 0 {
                break;
            }
            cur = self.node_parent[cur] as usize;
        }
    }

    /// Rebuilds the BVH from the active SoA renderer columns.
    #[allow(clippy::too_many_arguments)]
    pub fn rebuild(
        &mut self,
        slot_count: usize,
        flags: &[u32],
        alive_mask: u32,
        exclude_mask: u32,
        lightmapped_mask: u32,
        layers: &[u8],
        shadow_modes: &[u8],
        world_cx: &[f32],
        world_cy: &[f32],
        world_cz: &[f32],
        world_ex: &[f32],
        world_ey: &[f32],
        world_ez: &[f32],
    ) {
        self.nodes.clear();
        self.node_parent.clear();
        self.leaf_slots.clear();
        self.leaf_cx.clear();
        self.leaf_cy.clear();
        self.leaf_cz.clear();
        self.leaf_ex.clear();
        self.leaf_ey.clear();
        self.leaf_ez.clear();
        self.empty_slots.clear();
        self.non_finite_slots.clear();
        self.build_slots.clear();
        self.build_stack.clear();
        for &leaf_u32 in &self.dirty_refit_leaves {
            let w = (leaf_u32 as usize) >> 6;
            if w < self.dirty_refit_bits.len() {
                self.dirty_refit_bits[w] = 0;
            }
        }
        self.dirty_refit_leaves.clear();
        self.refit_count = 0;

        self.slot_to_leaf_pos.clear();
        self.slot_to_leaf_pos.resize(slot_count, POS_EXCLUDED);
        self.slot_to_leaf_node.clear();
        self.slot_to_leaf_node.resize(slot_count, u32::MAX);

        for slot in 0..slot_count {
            let f = flags[slot];
            if (f & alive_mask) != alive_mask || (f & exclude_mask) != 0 {
                continue;
            }
            let cx = world_cx[slot];
            let cy = world_cy[slot];
            let cz = world_cz[slot];
            let ex = world_ex[slot];
            let ey = world_ey[slot];
            let ez = world_ez[slot];
            if !is_finite_bounds(cx, cy, cz, ex, ey, ez) {
                self.non_finite_slots.push(slot as u32);
                self.slot_to_leaf_pos[slot] = POS_NON_FINITE;
            } else if is_empty_extents(ex, ey, ez) {
                self.empty_slots.push(slot as u32);
                self.slot_to_leaf_pos[slot] = POS_EMPTY;
            } else {
                self.build_slots.push(slot as u32);
            }
        }

        let n = self.build_slots.len();
        self.finite_count = n;
        self.dirty_structure = false;
        if n == 0 {
            return;
        }

        let est_nodes = (n / (LEAF_SIZE / 2)).max(2) * 2;
        if self.nodes.capacity() < est_nodes {
            self.nodes.reserve(est_nodes - self.nodes.len());
            self.node_parent.reserve(est_nodes - self.node_parent.len());
        }
        if self.leaf_slots.capacity() < n {
            let add = n - self.leaf_slots.len();
            self.leaf_slots.reserve(add);
            self.leaf_cx.reserve(add);
            self.leaf_cy.reserve(add);
            self.leaf_cz.reserve(add);
            self.leaf_ex.reserve(add);
            self.leaf_ey.reserve(add);
            self.leaf_ez.reserve(add);
        }

        // Allocate root node 0.
        self.nodes.push(BvhNode::default());
        self.node_parent.push(0);
        self.build_stack.push((0, 0, n));

        while let Some((node_idx, start, end)) = self.build_stack.pop() {
            let count = end - start;
            let mut bounds = Aabb::empty();
            let mut centroid_bounds = Aabb::empty();
            let mut layer_mask = 0u32;
            let mut shadow_mask = 0u8;
            let mut dyn_shadow_mask = 0u8;

            for &slot in &self.build_slots[start..end] {
                let s = slot as usize;
                let cx = world_cx[s];
                let cy = world_cy[s];
                let cz = world_cz[s];
                bounds.expand_box(cx, cy, cz, world_ex[s], world_ey[s], world_ez[s]);
                centroid_bounds.expand_point(cx, cy, cz);
                layer_mask |= 1u32 << (layers[s] & 31);
                let sm_bit = 1u8 << (shadow_modes[s] & 3);
                shadow_mask |= sm_bit;
                if (flags[s] & lightmapped_mask) == 0 {
                    dyn_shadow_mask |= sm_bit;
                }
            }

            let (nc, ne) = bounds.to_center_extents();
            let ni = node_idx as usize;
            self.nodes[ni].cx = nc[0];
            self.nodes[ni].cy = nc[1];
            self.nodes[ni].cz = nc[2];
            self.nodes[ni].ex = ne[0];
            self.nodes[ni].ey = ne[1];
            self.nodes[ni].ez = ne[2];
            self.nodes[ni].layer_mask = layer_mask;
            self.nodes[ni].shadow_mode_mask = shadow_mask;
            self.nodes[ni].dynamic_shadow_mode_mask = dyn_shadow_mask;

            if count <= LEAF_SIZE {
                let leaf_start = self.leaf_slots.len() as u32;
                for &slot in &self.build_slots[start..end] {
                    let s = slot as usize;
                    let pos = self.leaf_slots.len() as u32;
                    self.leaf_slots.push(slot);
                    self.leaf_cx.push(world_cx[s]);
                    self.leaf_cy.push(world_cy[s]);
                    self.leaf_cz.push(world_cz[s]);
                    self.leaf_ex.push(world_ex[s]);
                    self.leaf_ey.push(world_ey[s]);
                    self.leaf_ez.push(world_ez[s]);
                    self.slot_to_leaf_pos[s] = pos;
                    self.slot_to_leaf_node[s] = node_idx;
                }
                self.nodes[ni].first = leaf_start;
                self.nodes[ni].count = count as u32;
                continue;
            }

            // Pick longest centroid axis; binned SAH over 8 bins when extent > 0.
            let ext = [
                centroid_bounds.max[0] - centroid_bounds.min[0],
                centroid_bounds.max[1] - centroid_bounds.min[1],
                centroid_bounds.max[2] - centroid_bounds.min[2],
            ];
            let axis = if ext[0] >= ext[1] && ext[0] >= ext[2] {
                0
            } else if ext[1] >= ext[2] {
                1
            } else {
                2
            };

            let mid = if ext[axis] > 1e-6 && ext[axis].is_finite() {
                let axis_min = centroid_bounds.min[axis];
                let scale = (SAH_BINS as f32) / ext[axis];
                let mut bin_counts = [0u32; SAH_BINS];
                let mut bin_aabbs = [Aabb::empty(); SAH_BINS];
                let coord_slice = match axis {
                    0 => world_cx,
                    1 => world_cy,
                    _ => world_cz,
                };

                for &slot in &self.build_slots[start..end] {
                    let s = slot as usize;
                    let raw = ((coord_slice[s] - axis_min) * scale) as isize;
                    let b = raw.clamp(0, (SAH_BINS - 1) as isize) as usize;
                    bin_counts[b] += 1;
                    bin_aabbs[b].expand_box(
                        world_cx[s],
                        world_cy[s],
                        world_cz[s],
                        world_ex[s],
                        world_ey[s],
                        world_ez[s],
                    );
                }

                // Prefix / suffix SAH sweep.
                let mut left_area = [0.0f32; SAH_BINS - 1];
                let mut left_count = [0u32; SAH_BINS - 1];
                let mut acc_box = Aabb::empty();
                let mut acc_count = 0u32;
                for i in 0..(SAH_BINS - 1) {
                    acc_count += bin_counts[i];
                    if bin_counts[i] > 0 {
                        acc_box = acc_box.union(&bin_aabbs[i]);
                    }
                    left_count[i] = acc_count;
                    left_area[i] = if acc_count > 0 {
                        acc_box.half_area()
                    } else {
                        0.0
                    };
                }

                let mut best_cost = f32::INFINITY;
                let mut best_split = SAH_BINS / 2;
                acc_box = Aabb::empty();
                acc_count = 0;
                for i in (1..SAH_BINS).rev() {
                    acc_count += bin_counts[i];
                    if bin_counts[i] > 0 {
                        acc_box = acc_box.union(&bin_aabbs[i]);
                    }
                    let lc = left_count[i - 1];
                    if lc == 0 || acc_count == 0 {
                        continue;
                    }
                    let cost =
                        (lc as f32) * left_area[i - 1] + (acc_count as f32) * acc_box.half_area();
                    if cost < best_cost {
                        best_cost = cost;
                        best_split = i;
                    }
                }

                // In-place partition around `best_split`.
                let mut i = start;
                let mut j = end;
                while i < j {
                    let s = self.build_slots[i] as usize;
                    let raw = ((coord_slice[s] - axis_min) * scale) as isize;
                    let b = raw.clamp(0, (SAH_BINS - 1) as isize) as usize;
                    if b < best_split {
                        i += 1;
                    } else {
                        j -= 1;
                        self.build_slots.swap(i, j);
                    }
                }
                if i == start || i == end {
                    start + count / 2
                } else {
                    i
                }
            } else {
                // Coincident centroids: split evenly so tree depth stays O(log N).
                start + count / 2
            };

            let left_idx = self.nodes.len() as u32;
            self.nodes.push(BvhNode::default());
            self.nodes.push(BvhNode::default());
            self.node_parent.push(node_idx);
            self.node_parent.push(node_idx);

            self.nodes[ni].first = left_idx;
            self.nodes[ni].count = 0;

            // Push right then left so left is processed first.
            self.build_stack.push((left_idx + 1, mid, end));
            self.build_stack.push((left_idx, start, mid));
        }
    }
}
