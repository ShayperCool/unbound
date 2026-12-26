//! Native zero-allocation per-object light and reflection probe indexing for `SrpContext`
//! (`CullingResults` light/probe index lists).
//!
//! Matches `LightImportance` (sphere-AABB, 6-plane spot pyramid, brightness/falloff/render-mode
//! ranking, visible-light tie-breaking) and `ReflectionProbe.Touches` (AABB overlap) bit-for-bit.

use std::cmp::Ordering;
use std::sync::Mutex;

const LIGHT_TYPE_SPOT: i32 = 0;
const LIGHT_TYPE_DIRECTIONAL: i32 = 1;

/// Precomputed per-light culling and importance state (already mapped through
/// `CullingData.MapLightIndex`; unmapped lights `< 0` are omitted by the caller).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NativePreparedLight {
    pub mapped_index: i32,
    pub light_type: i32,
    pub culling_mask: i32,
    pub in_lightmap: u32,
    pub position: [f32; 3],
    pub range_sq: f32,
    pub falloff_factor: f32,
    pub brightness: f32,
    pub directional_importance: f32,
    pub render_mode_bias: f32,
    pub plane_n: [[f32; 3]; 6],
    pub plane_abs_n: [[f32; 3]; 6],
    pub plane_d: [f32; 6],
}

/// Per-object bounds and layer bitmask input for `assign_object_lights`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NativeLightObject {
    pub bounds_center: [f32; 3],
    pub bounds_extents: [f32; 3],
    pub layer_bit: i32,
    pub flags: u32,
}

/// Output `(offset, count)` slice in the flat index list for each object.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NativeObjectIndexRange {
    pub offset: u32,
    pub count: u32,
}

/// Precomputed reflection probe AABB (already mapped through `CullingData.MapProbeIndex`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NativePreparedProbe {
    pub mapped_index: i32,
    pub min: [f32; 3],
    pub max: [f32; 3],
}

/// Per-object probe test AABB (either `probeAnchor.position` point-box or `renderer.bounds`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NativeProbeObject {
    pub min: [f32; 3],
    pub max: [f32; 3],
}

#[derive(Clone, Copy)]
pub(crate) struct LightCandidate {
    pub(crate) mapped_index: i32,
    #[allow(dead_code)]
    pub(crate) in_lightmap: u8,
    pub(crate) importance: f32,
    pub(crate) order: u32,
}

#[derive(Clone, Copy)]
struct RankedCandidate {
    sort_key: u64,
    mapped_index: i32,
    in_lightmap: u8,
}

#[derive(Clone, Copy)]
struct CompactDirLight {
    sort_key: u64,
    mapped_index: i32,
    culling_mask: i32,
    in_lightmap: u8,
}

#[derive(Clone, Copy)]
struct SpotPlanes {
    // Planes 0..4 packed in SoA-4 for single-vector NEON evaluation; planes 4..6 in SoA-2.
    nx03: [f32; 4],
    ny03: [f32; 4],
    nz03: [f32; 4],
    ax03: [f32; 4],
    ay03: [f32; 4],
    az03: [f32; 4],
    d03: [f32; 4],
    nx45: [f32; 2],
    ny45: [f32; 2],
    nz45: [f32; 2],
    ax45: [f32; 2],
    ay45: [f32; 2],
    az45: [f32; 2],
    d45: [f32; 2],
}

impl SpotPlanes {
    #[inline]
    fn from_light(l: &NativePreparedLight) -> Self {
        Self {
            nx03: [
                l.plane_n[0][0],
                l.plane_n[1][0],
                l.plane_n[2][0],
                l.plane_n[3][0],
            ],
            ny03: [
                l.plane_n[0][1],
                l.plane_n[1][1],
                l.plane_n[2][1],
                l.plane_n[3][1],
            ],
            nz03: [
                l.plane_n[0][2],
                l.plane_n[1][2],
                l.plane_n[2][2],
                l.plane_n[3][2],
            ],
            ax03: [
                l.plane_abs_n[0][0],
                l.plane_abs_n[1][0],
                l.plane_abs_n[2][0],
                l.plane_abs_n[3][0],
            ],
            ay03: [
                l.plane_abs_n[0][1],
                l.plane_abs_n[1][1],
                l.plane_abs_n[2][1],
                l.plane_abs_n[3][1],
            ],
            az03: [
                l.plane_abs_n[0][2],
                l.plane_abs_n[1][2],
                l.plane_abs_n[2][2],
                l.plane_abs_n[3][2],
            ],
            d03: [l.plane_d[0], l.plane_d[1], l.plane_d[2], l.plane_d[3]],
            nx45: [l.plane_n[4][0], l.plane_n[5][0]],
            ny45: [l.plane_n[4][1], l.plane_n[5][1]],
            nz45: [l.plane_n[4][2], l.plane_n[5][2]],
            ax45: [l.plane_abs_n[4][0], l.plane_abs_n[5][0]],
            ay45: [l.plane_abs_n[4][1], l.plane_abs_n[5][1]],
            az45: [l.plane_abs_n[4][2], l.plane_abs_n[5][2]],
            d45: [l.plane_d[4], l.plane_d[5]],
        }
    }
}

#[derive(Clone, Copy)]
struct BoundedLightMeta {
    mapped_index: i32,
    order: u32,
    in_lightmap: u8,
    /// Guaranteed lower bound on this light's `sort_key` for any finite object position (`0` if
    /// unbounded/non-finite/negative brightness or falloff so pruning never skips it).
    min_possible_key: u64,
}

#[derive(Default)]
struct BoundedLightSoA {
    count: usize,
    all_mask: i32,
    px: Vec<f32>,
    py: Vec<f32>,
    pz: Vec<f32>,
    range_sq: Vec<f32>,
    falloff_factor: Vec<f32>,
    brightness: Vec<f32>,
    render_mode_bias: Vec<f32>,
    culling_mask: Vec<u32>,
    meta: Vec<BoundedLightMeta>,
    /// Minimum `min_possible_key` across each 4-light SIMD group `[g*4 .. g*4+4]` (monotonically
    /// non-decreasing after sorting by `min_possible_key`, enabling instant loop break).
    group_min_key: Vec<u64>,
}

impl BoundedLightSoA {
    fn clear(&mut self) {
        self.count = 0;
        self.all_mask = 0;
        self.px.clear();
        self.py.clear();
        self.pz.clear();
        self.range_sq.clear();
        self.falloff_factor.clear();
        self.brightness.clear();
        self.render_mode_bias.clear();
        self.culling_mask.clear();
        self.meta.clear();
        self.group_min_key.clear();
    }

    fn shrink_to_fit(&mut self) {
        self.px.shrink_to_fit();
        self.py.shrink_to_fit();
        self.pz.shrink_to_fit();
        self.range_sq.shrink_to_fit();
        self.falloff_factor.shrink_to_fit();
        self.brightness.shrink_to_fit();
        self.render_mode_bias.shrink_to_fit();
        self.culling_mask.shrink_to_fit();
        self.meta.shrink_to_fit();
        self.group_min_key.shrink_to_fit();
    }

    #[inline(always)]
    fn push(&mut self, light: &NativePreparedLight, order: u32, min_possible_key: u64) {
        self.count += 1;
        self.all_mask |= light.culling_mask;
        self.px.push(light.position[0]);
        self.py.push(light.position[1]);
        self.pz.push(light.position[2]);
        self.range_sq.push(light.range_sq);
        self.falloff_factor.push(light.falloff_factor);
        self.brightness.push(light.brightness);
        self.render_mode_bias.push(light.render_mode_bias);
        self.culling_mask.push(light.culling_mask as u32);
        self.meta.push(BoundedLightMeta {
            mapped_index: light.mapped_index,
            order,
            in_lightmap: if light.in_lightmap != 0 { 1 } else { 0 },
            min_possible_key,
        });
    }

    /// Pads SIMD-read columns to a multiple of 4 with `culling_mask = 0` so 4-wide SIMD loops
    /// never read out of bounds and padded lanes never pass the layer mask test, and builds
    /// `group_min_key` per 4-light group.
    #[inline]
    fn finalize(&mut self) {
        let rem = self.count & 3;
        if rem != 0 {
            let pad = 4 - rem;
            for _ in 0..pad {
                self.px.push(0.0);
                self.py.push(0.0);
                self.pz.push(0.0);
                self.range_sq.push(0.0);
                self.falloff_factor.push(0.0);
                self.brightness.push(0.0);
                self.render_mode_bias.push(0.0);
                self.culling_mask.push(0);
            }
        }
        let groups = self.count.div_ceil(4);
        self.group_min_key.clear();
        for g in 0..groups {
            // Because lights are inserted in non-decreasing `min_possible_key` order, lane 0 is
            // the minimum of the group (and of all subsequent groups).
            self.group_min_key.push(self.meta[g * 4].min_possible_key);
        }
    }
}

#[derive(Clone, Copy)]
struct HotBoundedLight {
    px: f32,
    py: f32,
    pz: f32,
    range_sq: f32,
}

#[derive(Clone, Copy)]
struct ColdBoundedLight {
    falloff_factor: f32,
    brightness: f32,
    render_mode_bias: f32,
    culling_mask: u32,
    mapped_index: i32,
    order: u32,
    min_possible_key: u64,
    /// `u16::MAX` for point lights; index into `spot_planes` for spot lights.
    spot_plane_idx: u16,
    in_lightmap: u8,
}

#[derive(Clone, Copy)]
struct SyncMutPtr<T>(*mut T);
unsafe impl<T> Send for SyncMutPtr<T> {}
unsafe impl<T> Sync for SyncMutPtr<T> {}

impl<T> SyncMutPtr<T> {
    #[inline(always)]
    fn get(self) -> *mut T {
        self.0
    }
}

struct LightIndexScratch {
    candidates: Vec<RankedCandidate>,
    indices: Vec<i32>,
    in_lightmap: Vec<u8>,
    parallel_indices: Vec<i32>,
    parallel_in_lightmap: Vec<u8>,
    dir_lights: Vec<CompactDirLight>,
    dir_all_mask: i32,
    bounded_order: Vec<(u64, u32)>,
    hot_bounded: Vec<HotBoundedLight>,
    cold_bounded: Vec<ColdBoundedLight>,
    point_order: Vec<(u64, u32)>,
    spot_order: Vec<(u64, u32)>,
    point_soa: BoundedLightSoA,
    spot_soa: BoundedLightSoA,
    spot_planes: Vec<SpotPlanes>,
}

impl LightIndexScratch {
    fn new() -> Self {
        Self {
            candidates: Vec::with_capacity(64),
            indices: Vec::with_capacity(1024),
            in_lightmap: Vec::with_capacity(1024),
            parallel_indices: Vec::new(),
            parallel_in_lightmap: Vec::new(),
            dir_lights: Vec::with_capacity(8),
            dir_all_mask: 0,
            bounded_order: Vec::with_capacity(64),
            hot_bounded: Vec::with_capacity(64),
            cold_bounded: Vec::with_capacity(64),
            point_order: Vec::with_capacity(64),
            spot_order: Vec::with_capacity(32),
            point_soa: BoundedLightSoA::default(),
            spot_soa: BoundedLightSoA::default(),
            spot_planes: Vec::new(),
        }
    }
}

static SCRATCH: Mutex<Option<LightIndexScratch>> = Mutex::new(None);

fn with_scratch<R>(f: impl FnOnce(&mut LightIndexScratch) -> R) -> R {
    let mut guard = SCRATCH.lock().unwrap_or_else(|poison| poison.into_inner());
    let scratch = guard.get_or_insert_with(LightIndexScratch::new);
    f(scratch)
}

#[cfg(test)]
pub(crate) fn test_global_lock() -> std::sync::MutexGuard<'static, ()> {
    static TEST_LOCK: Mutex<()> = Mutex::new(());
    TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

pub(crate) fn reset_all() {
    with_scratch(|s| {
        s.candidates.clear();
        s.candidates.shrink_to_fit();
        s.indices.clear();
        s.indices.shrink_to_fit();
        s.in_lightmap.clear();
        s.in_lightmap.shrink_to_fit();
        s.parallel_indices.clear();
        s.parallel_indices.shrink_to_fit();
        s.parallel_in_lightmap.clear();
        s.parallel_in_lightmap.shrink_to_fit();
        s.dir_lights.clear();
        s.dir_lights.shrink_to_fit();
        s.dir_all_mask = 0;
        s.bounded_order.clear();
        s.bounded_order.shrink_to_fit();
        s.hot_bounded.clear();
        s.hot_bounded.shrink_to_fit();
        s.cold_bounded.clear();
        s.cold_bounded.shrink_to_fit();
        s.point_order.clear();
        s.point_order.shrink_to_fit();
        s.spot_order.clear();
        s.spot_order.shrink_to_fit();
        s.point_soa.clear();
        s.point_soa.shrink_to_fit();
        s.spot_soa.clear();
        s.spot_soa.shrink_to_fit();
        s.spot_planes.clear();
        s.spot_planes.shrink_to_fit();
    });
}

#[cfg(test)]
#[allow(dead_code)]
pub(crate) fn scratch_allocated_bytes() -> usize {
    with_scratch(|s| {
        s.candidates.capacity() * std::mem::size_of::<RankedCandidate>()
            + (s.indices.capacity() + s.parallel_indices.capacity()) * std::mem::size_of::<i32>()
            + (s.in_lightmap.capacity() + s.parallel_in_lightmap.capacity())
                * std::mem::size_of::<u8>()
            + s.dir_lights.capacity() * std::mem::size_of::<CompactDirLight>()
            + s.hot_bounded.capacity() * std::mem::size_of::<HotBoundedLight>()
            + s.cold_bounded.capacity() * std::mem::size_of::<ColdBoundedLight>()
            + s.spot_planes.capacity() * std::mem::size_of::<SpotPlanes>()
            + (s.point_soa.px.capacity() + s.spot_soa.px.capacity()) * std::mem::size_of::<f32>()
    })
}

/// Converts `f32` into a `u32` key whose ascending integer order matches C# `float.CompareTo`
/// descending (`+Inf < +1 < +0 == -0 < -1 < -Inf < NaN`), branchlessly.
#[inline(always)]
fn f32_to_csharp_desc_key(f: f32) -> u32 {
    let raw = f.to_bits();
    let abs_raw = raw & 0x7FFF_FFFF;
    let is_nan = abs_raw > 0x7F80_0000;
    let bits = if abs_raw == 0 { 0u32 } else { raw };
    let sign_mask = ((bits as i32) >> 31) as u32;
    let key = (bits & sign_mask) | ((!bits & 0x7FFF_FFFF) & !sign_mask);
    if is_nan { u32::MAX } else { key }
}

#[inline(always)]
fn pack_candidate_key(importance: f32, order: u32) -> u64 {
    ((f32_to_csharp_desc_key(importance) as u64) << 32) | (order as u64)
}

/// Exact match to C# `Mathf.Max(a, b)` (`a > b ? a : b`; returns `b` if either operand is NaN).
#[inline(always)]
fn max_f32_unity(a: f32, b: f32) -> f32 {
    if a > b { a } else { b }
}

/// Exact match to `Bounds.SqrDistanceUnchecked(Vector3 point)`.
#[inline(always)]
fn sqr_distance_unchecked(c: [f32; 3], e: [f32; 3], p: [f32; 3]) -> f32 {
    let dx = max_f32_unity((p[0] - c[0]).abs(), e[0]) - e[0];
    let dy = max_f32_unity((p[1] - c[1]).abs(), e[1]) - e[1];
    let dz = max_f32_unity((p[2] - c[2]).abs(), e[2]) - e[2];
    dx * dx + dy * dy + dz * dz
}

#[inline(always)]
fn inside_prepared(c: [f32; 3], e: [f32; 3], n: [f32; 3], a: [f32; 3], d: f32) -> bool {
    (n[0] * c[0] + n[1] * c[1] + n[2] * c[2] - d) + (a[0] * e[0] + a[1] * e[1] + a[2] * e[2]) >= 0.0
}

#[inline(always)]
pub(crate) fn reaches_prepared(light: &NativePreparedLight, c: [f32; 3], e: [f32; 3]) -> bool {
    if light.light_type == LIGHT_TYPE_DIRECTIONAL {
        return true;
    }
    if sqr_distance_unchecked(c, e, light.position) > light.range_sq {
        return false;
    }
    if light.light_type != LIGHT_TYPE_SPOT {
        return true;
    }
    inside_prepared(
        c,
        e,
        light.plane_n[0],
        light.plane_abs_n[0],
        light.plane_d[0],
    ) && inside_prepared(
        c,
        e,
        light.plane_n[1],
        light.plane_abs_n[1],
        light.plane_d[1],
    ) && inside_prepared(
        c,
        e,
        light.plane_n[2],
        light.plane_abs_n[2],
        light.plane_d[2],
    ) && inside_prepared(
        c,
        e,
        light.plane_n[3],
        light.plane_abs_n[3],
        light.plane_d[3],
    ) && inside_prepared(
        c,
        e,
        light.plane_n[4],
        light.plane_abs_n[4],
        light.plane_d[4],
    ) && inside_prepared(
        c,
        e,
        light.plane_n[5],
        light.plane_abs_n[5],
        light.plane_d[5],
    )
}

#[inline(always)]
pub(crate) fn importance_prepared(light: &NativePreparedLight, c: [f32; 3]) -> f32 {
    if light.light_type == LIGHT_TYPE_DIRECTIONAL {
        return light.directional_importance;
    }
    let dx = c[0] - light.position[0];
    let dy = c[1] - light.position[1];
    let dz = c[2] - light.position[2];
    let d2 = dx * dx + dy * dy + dz * dz;
    light.brightness * (1.0 / (light.falloff_factor * d2 + 1.0)) + light.render_mode_bias
}

/// Exact match to C# `float.CompareTo`: `NaN < any non-NaN`, `-0.0 == +0.0`.
#[inline(always)]
pub(crate) fn cmp_f32_csharp(a: f32, b: f32) -> Ordering {
    if a < b {
        Ordering::Less
    } else if a > b {
        Ordering::Greater
    } else if a == b {
        Ordering::Equal
    } else {
        // At least one is NaN.
        match (a.is_nan(), b.is_nan()) {
            (true, true) => Ordering::Equal,
            (true, false) => Ordering::Less,
            (false, true) => Ordering::Greater,
            (false, false) => Ordering::Equal,
        }
    }
}

/// Descending importance, tie-breaking by ascending original light order.
#[inline(always)]
fn compare_candidates(a: &LightCandidate, b: &LightCandidate) -> Ordering {
    let c = cmp_f32_csharp(b.importance, a.importance);
    if c != Ordering::Equal {
        c
    } else {
        a.order.cmp(&b.order)
    }
}

#[inline]
pub(crate) fn sort_candidates(candidates: &mut [LightCandidate]) {
    let n = candidates.len();
    if n <= 1 {
        return;
    }
    if n <= 16 {
        for i in 1..n {
            let key = candidates[i];
            let mut j = i;
            while j > 0 && compare_candidates(&candidates[j - 1], &key) == Ordering::Greater {
                candidates[j] = candidates[j - 1];
                j -= 1;
            }
            candidates[j] = key;
        }
        return;
    }
    candidates.sort_unstable_by(compare_candidates);
}

const TOP_K_STACK_CAP: usize = 16;

/// Stack-resident lazy top-K accumulator for `1 <= max_per_obj <= 16` (the common Unity
/// URP / Built-in case of 4 or 8 per-object lights). Appends unsorted while `len < cap` (zero
/// shifts in the common case of `<= cap` hits), tracks `(worst_idx, worst_key)` once full to
/// reject inferior candidates in one integer compare without shifting, and sorts once on finish.
struct TopKStack {
    buf: [RankedCandidate; TOP_K_STACK_CAP],
    len: usize,
    cap: usize,
    worst_idx: usize,
    worst_key: u64,
}

impl TopKStack {
    #[inline(always)]
    fn new(cap: usize) -> Self {
        Self {
            buf: [RankedCandidate {
                sort_key: u64::MAX,
                mapped_index: 0,
                in_lightmap: 0,
            }; TOP_K_STACK_CAP],
            len: 0,
            cap,
            worst_idx: 0,
            worst_key: u64::MAX,
        }
    }

    #[inline(always)]
    fn reset(&mut self) {
        self.len = 0;
        self.worst_idx = 0;
        self.worst_key = u64::MAX;
    }

    #[inline(always)]
    fn recompute_worst(&mut self) {
        let mut wi = 0usize;
        let mut wk = self.buf[0].sort_key;
        let mut j = 1usize;
        while j < self.cap {
            let k = self.buf[j].sort_key;
            if k > wk {
                wk = k;
                wi = j;
            }
            j += 1;
        }
        self.worst_idx = wi;
        self.worst_key = wk;
    }

    #[inline(always)]
    fn can_reject(&self, sort_key: u64) -> bool {
        self.len == self.cap && sort_key >= self.worst_key
    }

    #[inline(always)]
    fn insert(&mut self, cand: RankedCandidate) {
        let len = self.len;
        if len < self.cap {
            self.buf[len] = cand;
            self.len = len + 1;
            if self.len == self.cap {
                self.recompute_worst();
            }
        } else if cand.sort_key < self.worst_key {
            self.buf[self.worst_idx] = cand;
            self.recompute_worst();
        }
    }

    #[inline(always)]
    fn sort_in_place(&mut self) {
        let n = self.len;
        for i in 1..n {
            let key = self.buf[i];
            let mut j = i;
            while j > 0 && self.buf[j - 1].sort_key > key.sort_key {
                self.buf[j] = self.buf[j - 1];
                j -= 1;
            }
            self.buf[j] = key;
        }
    }
}

#[inline(always)]
fn inside_spot_planes(sp: &SpotPlanes, c: [f32; 3], e: [f32; 3]) -> bool {
    #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
    {
        use std::arch::aarch64::*;
        // Non-FMA 4-plane + 2-plane NEON evaluation preserving exact scalar evaluation order:
        // `(nx*cx + ny*cy + nz*cz - d) + (ax*ex + ay*ey + az*ez) >= 0.0`.
        unsafe {
            let cx = vdupq_n_f32(c[0]);
            let cy = vdupq_n_f32(c[1]);
            let cz = vdupq_n_f32(c[2]);
            let ex = vdupq_n_f32(e[0]);
            let ey = vdupq_n_f32(e[1]);
            let ez = vdupq_n_f32(e[2]);
            let zero = vdupq_n_f32(0.0);

            let dot = vaddq_f32(
                vaddq_f32(
                    vmulq_f32(vld1q_f32(sp.nx03.as_ptr()), cx),
                    vmulq_f32(vld1q_f32(sp.ny03.as_ptr()), cy),
                ),
                vmulq_f32(vld1q_f32(sp.nz03.as_ptr()), cz),
            );
            let dist = vsubq_f32(dot, vld1q_f32(sp.d03.as_ptr()));
            let rad = vaddq_f32(
                vaddq_f32(
                    vmulq_f32(vld1q_f32(sp.ax03.as_ptr()), ex),
                    vmulq_f32(vld1q_f32(sp.ay03.as_ptr()), ey),
                ),
                vmulq_f32(vld1q_f32(sp.az03.as_ptr()), ez),
            );
            if vminvq_u32(vcgeq_f32(vaddq_f32(dist, rad), zero)) == 0 {
                return false;
            }
        }
    }
    #[cfg(not(all(target_arch = "aarch64", target_endian = "little")))]
    {
        for k in 0..4 {
            if !inside_prepared(
                c,
                e,
                [sp.nx03[k], sp.ny03[k], sp.nz03[k]],
                [sp.ax03[k], sp.ay03[k], sp.az03[k]],
                sp.d03[k],
            ) {
                return false;
            }
        }
    }
    inside_prepared(
        c,
        e,
        [sp.nx45[0], sp.ny45[0], sp.nz45[0]],
        [sp.ax45[0], sp.ay45[0], sp.az45[0]],
        sp.d45[0],
    ) && inside_prepared(
        c,
        e,
        [sp.nx45[1], sp.ny45[1], sp.nz45[1]],
        [sp.ax45[1], sp.ay45[1], sp.az45[1]],
        sp.d45[1],
    )
}

/// Guaranteed lower bound on `pack_candidate_key(importance_prepared(light, c), order)` for any
/// finite object center `c`. Returns `0` when parameters are non-finite or negative so pruning
/// conservatively never skips the light.
#[inline(always)]
fn bounded_min_possible_key(light: &NativePreparedLight, order: u32) -> u64 {
    if light.falloff_factor >= 0.0
        && light.falloff_factor.is_finite()
        && light.brightness >= 0.0
        && light.brightness.is_finite()
        && light.render_mode_bias.is_finite()
        && light.position[0].is_finite()
        && light.position[1].is_finite()
        && light.position[2].is_finite()
    {
        let max_imp = light.brightness + light.render_mode_bias;
        if max_imp.is_finite() {
            return pack_candidate_key(max_imp, order);
        }
    }
    0
}

#[inline(always)]
fn eval_bounded_importance(soa: &BoundedLightSoA, idx: usize, c: [f32; 3]) -> f32 {
    let dx = c[0] - soa.px[idx];
    let dy = c[1] - soa.py[idx];
    let dz = c[2] - soa.pz[idx];
    let d2 = dx * dx + dy * dy + dz * dz;
    soa.brightness[idx] * (1.0 / (soa.falloff_factor[idx] * d2 + 1.0)) + soa.render_mode_bias[idx]
}

#[inline]
#[allow(clippy::too_many_arguments)]
fn filter_bounded_soa<const IS_SPOT: bool, const USE_TOPK: bool>(
    soa: &BoundedLightSoA,
    spot_planes: &[SpotPlanes],
    c: [f32; 3],
    e: [f32; 3],
    layer_bit: u32,
    allow_prune: bool,
    top_k: &mut TopKStack,
    candidates: &mut Vec<RankedCandidate>,
) {
    if soa.count == 0 || ((soa.all_mask as u32) & layer_bit) == 0 {
        return;
    }

    #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
    {
        use std::arch::aarch64::*;
        let groups = soa.group_min_key.len();
        unsafe {
            let vcx = vdupq_n_f32(c[0]);
            let vcy = vdupq_n_f32(c[1]);
            let vcz = vdupq_n_f32(c[2]);
            let vex = vdupq_n_f32(e[0]);
            let vey = vdupq_n_f32(e[1]);
            let vez = vdupq_n_f32(e[2]);
            let vlayer = vdupq_n_u32(layer_bit);

            let px_ptr = soa.px.as_ptr();
            let py_ptr = soa.py.as_ptr();
            let pz_ptr = soa.pz.as_ptr();
            let rsq_ptr = soa.range_sq.as_ptr();
            let mask_ptr = soa.culling_mask.as_ptr();
            let meta_ptr = soa.meta.as_ptr();
            let sp_ptr = spot_planes.as_ptr();
            let gmk_ptr = soa.group_min_key.as_ptr();

            let mut g = 0usize;
            while g < groups {
                // Exact upper-bound break: lights are sorted by ascending `min_possible_key`,
                // so once `top_k` is full and this group's best possible key cannot beat
                // `top_k.worst_key`, no remaining light in this SoA can enter `top_k`.
                if USE_TOPK && allow_prune && top_k.can_reject(*gmk_ptr.add(g)) {
                    break;
                }
                let i = g * 4;
                let mask_ok = vtstq_u32(vld1q_u32(mask_ptr.add(i)), vlayer);
                let dxc = vsubq_f32(vcx, vld1q_f32(px_ptr.add(i)));
                let dyc = vsubq_f32(vcy, vld1q_f32(py_ptr.add(i)));
                let dzc = vsubq_f32(vcz, vld1q_f32(pz_ptr.add(i)));
                let adx = vabsq_f32(dxc);
                let ady = vabsq_f32(dyc);
                let adz = vabsq_f32(dzc);
                let dx = vsubq_f32(vbslq_f32(vcgtq_f32(adx, vex), adx, vex), vex);
                let dy = vsubq_f32(vbslq_f32(vcgtq_f32(ady, vey), ady, vey), vey);
                let dz = vsubq_f32(vbslq_f32(vcgtq_f32(adz, vez), adz, vez), vez);
                let d2_aabb = vaddq_f32(
                    vaddq_f32(vmulq_f32(dx, dx), vmulq_f32(dy, dy)),
                    vmulq_f32(dz, dz),
                );
                let in_range = vmvnq_u32(vcgtq_f32(d2_aabb, vld1q_f32(rsq_ptr.add(i))));
                // Single-instruction 4x32->4x16 narrow into a 64-bit mask (zero ADDV stall,
                // and scalar importance division runs ONLY for hitting lanes).
                let hit = vandq_u32(mask_ok, in_range);
                let mut packed = vget_lane_u64(vreinterpret_u64_u16(vshrn_n_u32::<16>(hit)), 0);
                while packed != 0 {
                    let lane = (packed.trailing_zeros() >> 4) as usize;
                    packed &= !(0xFFFFu64 << (lane << 4));
                    let idx = i + lane;
                    let meta = *meta_ptr.add(idx);
                    let imp = eval_bounded_importance(soa, idx, c);
                    let sort_key = pack_candidate_key(imp, meta.order);
                    if USE_TOPK && top_k.can_reject(sort_key) {
                        continue;
                    }
                    if IS_SPOT && !inside_spot_planes(&*sp_ptr.add(idx), c, e) {
                        continue;
                    }
                    let cand = RankedCandidate {
                        sort_key,
                        mapped_index: meta.mapped_index,
                        in_lightmap: meta.in_lightmap,
                    };
                    if USE_TOPK {
                        top_k.insert(cand);
                    } else {
                        candidates.push(cand);
                    }
                }
                g += 1;
            }
        }
        return;
    }

    #[cfg(not(all(target_arch = "aarch64", target_endian = "little")))]
    {
        for idx in 0..soa.count {
            let meta = soa.meta[idx];
            if USE_TOPK && allow_prune && top_k.can_reject(meta.min_possible_key) {
                break;
            }
            if (soa.culling_mask[idx] & layer_bit) == 0 {
                continue;
            }
            if sqr_distance_unchecked(c, e, [soa.px[idx], soa.py[idx], soa.pz[idx]])
                > soa.range_sq[idx]
            {
                continue;
            }
            let sort_key = pack_candidate_key(eval_bounded_importance(soa, idx, c), meta.order);
            if USE_TOPK && top_k.can_reject(sort_key) {
                continue;
            }
            if IS_SPOT && !inside_spot_planes(&spot_planes[idx], c, e) {
                continue;
            }
            let cand = RankedCandidate {
                sort_key,
                mapped_index: meta.mapped_index,
                in_lightmap: meta.in_lightmap,
            };
            if USE_TOPK {
                top_k.insert(cand);
            } else {
                candidates.push(cand);
            }
        }
    }
}

#[inline]
fn sort_ranked_candidates(candidates: &mut [RankedCandidate], max_per_obj: usize) -> usize {
    let n = candidates.len();
    if n <= 1 {
        return n;
    }
    let take = if max_per_obj > 0 && n > max_per_obj {
        max_per_obj
    } else {
        n
    };
    if n <= 16 {
        for i in 1..n {
            let key = candidates[i];
            let mut j = i;
            while j > 0 && candidates[j - 1].sort_key > key.sort_key {
                candidates[j] = candidates[j - 1];
                j -= 1;
            }
            candidates[j] = key;
        }
        return take;
    }
    if take < n {
        candidates.select_nth_unstable_by_key(take, |c| c.sort_key);
        candidates[..take].sort_unstable_by_key(|c| c.sort_key);
    } else {
        candidates.sort_unstable_by_key(|c| c.sort_key);
    }
    take
}

const XZ_GRID_DIM: usize = 16;

/// Conservative 16x16 XZ bitmask grid bounded to the objects' finite XZ AABB for up to 64 bounded
/// (point + spot) lights. Fits in ~2.3 KB on the stack (L1-resident), rasterizes each light's
/// conservative 2D circle into cells, and precomputes per-layer light masks so single-bit layer
/// filtering costs one bitwise AND. Guarantees zero false negatives.
struct BoundedLightXzGrid {
    cells: [u64; XZ_GRID_DIM * XZ_GRID_DIM],
    layer_masks: [u64; 32],
    always_mask: u64,
    all_mask: u64,
    min_x: f64,
    max_x: f64,
    min_z: f64,
    max_z: f64,
    inv_cell_x: f64,
    inv_cell_z: f64,
    active: bool,
}

impl BoundedLightXzGrid {
    fn build(
        hot: &[HotBoundedLight],
        cold: &[ColdBoundedLight],
        objects: &[NativeLightObject],
    ) -> Self {
        let n = hot.len();
        debug_assert!(n <= 64 && n == cold.len());
        let all_mask = if n == 64 { u64::MAX } else { (1u64 << n) - 1 };
        let mut grid = Self {
            cells: [0u64; XZ_GRID_DIM * XZ_GRID_DIM],
            layer_masks: [0u64; 32],
            always_mask: 0,
            all_mask,
            min_x: f64::INFINITY,
            max_x: f64::NEG_INFINITY,
            min_z: f64::INFINITY,
            max_z: f64::NEG_INFINITY,
            inv_cell_x: 0.0,
            inv_cell_z: 0.0,
            active: false,
        };
        if n == 0 {
            return grid;
        }

        // Precompute per-layer light bitmask for O(1) layer filtering on single-bit objects.
        for (k, c) in cold.iter().enumerate() {
            let bit = 1u64 << k;
            let mut cm = c.culling_mask;
            while cm != 0 {
                let layer = cm.trailing_zeros() as usize;
                cm &= cm - 1;
                grid.layer_masks[layer] |= bit;
            }
        }

        // Bound the 16x16 grid to the objects' finite XZ AABB so all 256 cells cover the actual
        // objects at maximum spatial resolution.
        for obj in objects {
            let cx = obj.bounds_center[0];
            let cz = obj.bounds_center[2];
            let ex = obj.bounds_extents[0];
            let ez = obj.bounds_extents[2];
            if cx.is_finite()
                && cz.is_finite()
                && ex.is_finite()
                && ez.is_finite()
                && ex >= 0.0
                && ez >= 0.0
            {
                let x0 = (cx as f64) - (ex as f64);
                let x1 = (cx as f64) + (ex as f64);
                let z0 = (cz as f64) - (ez as f64);
                let z1 = (cz as f64) + (ez as f64);
                if x0 < grid.min_x {
                    grid.min_x = x0;
                }
                if x1 > grid.max_x {
                    grid.max_x = x1;
                }
                if z0 < grid.min_z {
                    grid.min_z = z0;
                }
                if z1 > grid.max_z {
                    grid.max_z = z1;
                }
            }
        }

        let span_x = grid.max_x - grid.min_x;
        let span_z = grid.max_z - grid.min_z;
        if !(span_x > 1e-6 && span_x.is_finite() && span_z > 1e-6 && span_z.is_finite()) {
            grid.always_mask = all_mask;
            return grid;
        }
        let cell_w = span_x / (XZ_GRID_DIM as f64);
        let cell_h = span_z / (XZ_GRID_DIM as f64);
        grid.inv_cell_x = (XZ_GRID_DIM as f64) / span_x;
        grid.inv_cell_z = (XZ_GRID_DIM as f64) / span_z;
        grid.active = true;

        for (k, l) in hot.iter().enumerate() {
            let bit = 1u64 << k;
            if l.px.is_finite()
                && l.py.is_finite()
                && l.pz.is_finite()
                && l.range_sq.is_finite()
                && l.range_sq >= 0.0
            {
                let r = (l.range_sq as f64).sqrt();
                let px = l.px as f64;
                let pz = l.pz as f64;
                // Pad generously enough to cover both `f32` subtraction rounding in
                // `c[0] - h.px` / `c[2] - h.pz` and `f64` cell-boundary quantization at
                // arbitrarily large finite coordinates.
                let coord_scale = grid
                    .min_x
                    .abs()
                    .max(grid.max_x.abs())
                    .max(grid.min_z.abs())
                    .max(grid.max_z.abs())
                    .max(px.abs())
                    .max(pz.abs());
                let pad = (1e-4 * r.max(1.0)).max(1e-5 * coord_scale);
                let rp = r + pad;
                let rp_sq = rp * rp;
                let x0 = px - rp;
                let x1 = px + rp;
                let z0 = pz - rp;
                let z1 = pz + rp;
                if rp.is_finite()
                    && rp_sq.is_finite()
                    && x0.is_finite()
                    && x1.is_finite()
                    && z0.is_finite()
                    && z1.is_finite()
                {
                    if x1 < grid.min_x || x0 > grid.max_x || z1 < grid.min_z || z0 > grid.max_z {
                        // Light cannot reach any finite object inside the grid.
                        continue;
                    }
                    let cx0 = (((x0 - grid.min_x) * grid.inv_cell_x).floor() as isize)
                        .clamp(0, (XZ_GRID_DIM - 1) as isize)
                        as usize;
                    let cx1 = (((x1 - grid.min_x) * grid.inv_cell_x).floor() as isize)
                        .clamp(0, (XZ_GRID_DIM - 1) as isize)
                        as usize;
                    let cz0 = (((z0 - grid.min_z) * grid.inv_cell_z).floor() as isize)
                        .clamp(0, (XZ_GRID_DIM - 1) as isize)
                        as usize;
                    let cz1 = (((z1 - grid.min_z) * grid.inv_cell_z).floor() as isize)
                        .clamp(0, (XZ_GRID_DIM - 1) as isize)
                        as usize;
                    for cz in cz0..=cz1 {
                        let cell_z0 = grid.min_z + (cz as f64) * cell_h;
                        let cell_z1 = cell_z0 + cell_h;
                        let dz = if pz < cell_z0 {
                            cell_z0 - pz
                        } else if pz > cell_z1 {
                            pz - cell_z1
                        } else {
                            0.0
                        };
                        let dz_sq = dz * dz;
                        if dz_sq > rp_sq {
                            continue;
                        }
                        let row = cz * XZ_GRID_DIM;
                        for cx in cx0..=cx1 {
                            let cell_x0 = grid.min_x + (cx as f64) * cell_w;
                            let cell_x1 = cell_x0 + cell_w;
                            let dx = if px < cell_x0 {
                                cell_x0 - px
                            } else if px > cell_x1 {
                                px - cell_x1
                            } else {
                                0.0
                            };
                            if dx * dx + dz_sq <= rp_sq {
                                grid.cells[row + cx] |= bit;
                            }
                        }
                    }
                    continue;
                }
            }
            grid.always_mask |= bit;
        }
        grid
    }

    #[inline(always)]
    fn query(&self, c: [f32; 3], e: [f32; 3], layer_bit: u32) -> (u64, bool) {
        let mut mask = if !self.active
            || !(c[0].is_finite()
                && c[1].is_finite()
                && c[2].is_finite()
                && e[0].is_finite()
                && e[1].is_finite()
                && e[2].is_finite()
                && e[0] >= 0.0
                && e[2] >= 0.0)
        {
            self.all_mask
        } else {
            let ox0 = (c[0] as f64) - (e[0] as f64);
            let ox1 = (c[0] as f64) + (e[0] as f64);
            let oz0 = (c[2] as f64) - (e[2] as f64);
            let oz1 = (c[2] as f64) + (e[2] as f64);
            let cx0 = (((ox0 - self.min_x) * self.inv_cell_x) as isize)
                .clamp(0, (XZ_GRID_DIM - 1) as isize) as usize;
            let cx1 = (((ox1 - self.min_x) * self.inv_cell_x) as isize)
                .clamp(0, (XZ_GRID_DIM - 1) as isize) as usize;
            let cz0 = (((oz0 - self.min_z) * self.inv_cell_z) as isize)
                .clamp(0, (XZ_GRID_DIM - 1) as isize) as usize;
            let cz1 = (((oz1 - self.min_z) * self.inv_cell_z) as isize)
                .clamp(0, (XZ_GRID_DIM - 1) as isize) as usize;
            // Note: because `ox0 >= min_x` and `oz0 >= min_z` for all finite objects in the
            // batch, `(ox0 - min_x) * inv_cell_x >= 0.0`, so `as isize` equals `floor()`.
            let mut m = self.always_mask;
            if cx0 == cx1 && cz0 == cz1 {
                m |= unsafe { *self.cells.get_unchecked(cz0 * XZ_GRID_DIM + cx0) };
            } else {
                for cz in cz0..=cz1 {
                    let row = cz * XZ_GRID_DIM;
                    for cx in cx0..=cx1 {
                        m |= unsafe { *self.cells.get_unchecked(row + cx) };
                    }
                }
            }
            m
        };

        if layer_bit != 0 && (layer_bit & (layer_bit - 1)) == 0 {
            mask &= self.layer_masks[layer_bit.trailing_zeros() as usize];
            (mask, false)
        } else {
            (mask, true)
        }
    }
}

#[inline(always)]
#[allow(clippy::too_many_arguments)]
fn eval_hot_cold_grid<const USE_TOPK: bool>(
    hot: &[HotBoundedLight],
    cold: &[ColdBoundedLight],
    spot_planes: &[SpotPlanes],
    grid: &BoundedLightXzGrid,
    c: [f32; 3],
    e: [f32; 3],
    layer_bit: u32,
    allow_prune: bool,
    top_k: &mut TopKStack,
    candidates: &mut Vec<RankedCandidate>,
) {
    let (mut mask, check_layer) = grid.query(c, e, layer_bit);
    if mask == 0 {
        return;
    }
    let h_ptr = hot.as_ptr();
    let c_ptr = cold.as_ptr();
    let sp_ptr = spot_planes.as_ptr();
    while mask != 0 {
        let k = mask.trailing_zeros() as usize;
        mask &= mask - 1;
        let h = unsafe { &*h_ptr.add(k) };
        let dxc = c[0] - h.px;
        let dyc = c[1] - h.py;
        let dzc = c[2] - h.pz;
        let dx = max_f32_unity(dxc.abs(), e[0]) - e[0];
        let dy = max_f32_unity(dyc.abs(), e[1]) - e[1];
        let dz = max_f32_unity(dzc.abs(), e[2]) - e[2];
        if dx * dx + dy * dy + dz * dz > h.range_sq {
            continue;
        }
        let l = unsafe { &*c_ptr.add(k) };
        if check_layer && (l.culling_mask & layer_bit) == 0 {
            continue;
        }
        if USE_TOPK && allow_prune && top_k.can_reject(l.min_possible_key) {
            break;
        }
        let d2 = dxc * dxc + dyc * dyc + dzc * dzc;
        let imp = l.brightness * (1.0 / (l.falloff_factor * d2 + 1.0)) + l.render_mode_bias;
        let sort_key = pack_candidate_key(imp, l.order);
        if USE_TOPK && top_k.can_reject(sort_key) {
            continue;
        }
        if l.spot_plane_idx != u16::MAX
            && !inside_spot_planes(unsafe { &*sp_ptr.add(l.spot_plane_idx as usize) }, c, e)
        {
            continue;
        }
        let cand = RankedCandidate {
            sort_key,
            mapped_index: l.mapped_index,
            in_lightmap: l.in_lightmap,
        };
        if USE_TOPK {
            top_k.insert(cand);
        } else {
            candidates.push(cand);
        }
    }
}

/// Computes ranked per-object light indices for all objects in a single native call.
///
/// Returns `1` if all indices fit within `indices_cap` (and were written to `out_indices` /
/// `out_in_lightmap`), or `0` if `out_total > indices_cap` (caller grows buffers to `*out_total`
/// and retries).
#[allow(clippy::too_many_arguments)]
pub(crate) extern "C" fn rw_assign_object_lights(
    lights: *const NativePreparedLight,
    light_count: u32,
    objects: *const NativeLightObject,
    object_count: u32,
    max_lights_per_object: u32,
    write_in_lightmap: i32,
    out_ranges: *mut NativeObjectIndexRange,
    out_indices: *mut i32,
    out_in_lightmap: *mut u8,
    indices_cap: u32,
    out_total: *mut u32,
) -> u32 {
    crate::ffi::ffi_guard!("rw_assign_object_lights", 0, {
        if out_total.is_null() {
            return 0;
        }
        unsafe { *out_total = 0 };
        if object_count == 0 {
            return 1;
        }
        if objects.is_null() || out_ranges.is_null() {
            return 0;
        }
        let ranges_slice =
            unsafe { std::slice::from_raw_parts_mut(out_ranges, object_count as usize) };
        if light_count == 0 || lights.is_null() {
            ranges_slice.fill(NativeObjectIndexRange {
                offset: 0,
                count: 0,
            });
            return 1;
        }

        let lights_slice = unsafe { std::slice::from_raw_parts(lights, light_count as usize) };
        let objects_slice = unsafe { std::slice::from_raw_parts(objects, object_count as usize) };
        let record_lm = write_in_lightmap != 0;
        let max_per_obj = max_lights_per_object as usize;

        with_scratch(|scratch| {
            scratch.indices.clear();
            if record_lm {
                scratch.in_lightmap.clear();
            }

            // Partition lights once per call. For `<= 64` bounded lights and `>= 16` objects,
            // build a conservative 16x16 XZ bitmask grid bounded to the objects' AABB with split
            // 16-byte hot/cold light storage and O(1) layer bitmasks. Otherwise use 4-wide SIMD SoA.
            scratch.dir_lights.clear();
            scratch.dir_all_mask = 0;
            scratch.bounded_order.clear();
            scratch.hot_bounded.clear();
            scratch.cold_bounded.clear();
            scratch.point_order.clear();
            scratch.spot_order.clear();
            scratch.point_soa.clear();
            scratch.spot_soa.clear();
            scratch.spot_planes.clear();

            for (l_idx, light) in lights_slice.iter().enumerate() {
                let order = l_idx as u32;
                if light.light_type == LIGHT_TYPE_DIRECTIONAL {
                    scratch.dir_all_mask |= light.culling_mask;
                    scratch.dir_lights.push(CompactDirLight {
                        sort_key: pack_candidate_key(light.directional_importance, order),
                        mapped_index: light.mapped_index,
                        culling_mask: light.culling_mask,
                        in_lightmap: if light.in_lightmap != 0 { 1 } else { 0 },
                    });
                } else {
                    scratch
                        .bounded_order
                        .push((bounded_min_possible_key(light, order), order));
                }
            }
            if scratch.dir_lights.len() > 1 {
                scratch.dir_lights.sort_unstable_by_key(|d| d.sort_key);
            }

            let use_xz_grid = scratch.bounded_order.len() <= 64 && objects_slice.len() >= 16;
            let use_topk = max_per_obj > 0 && max_per_obj <= TOP_K_STACK_CAP;
            const PARALLEL_OBJECT_THRESHOLD: usize = 512;
            const PARALLEL_CHUNK_SIZE: usize = 256;

            if use_xz_grid {
                if scratch.bounded_order.len() > 1 {
                    scratch.bounded_order.sort_unstable_by_key(|&(k, _)| k);
                }
                for &(min_key, order) in &scratch.bounded_order {
                    let light = &lights_slice[order as usize];
                    let spot_plane_idx = if light.light_type == LIGHT_TYPE_SPOT {
                        let idx = scratch.spot_planes.len() as u16;
                        scratch.spot_planes.push(SpotPlanes::from_light(light));
                        idx
                    } else {
                        u16::MAX
                    };
                    scratch.hot_bounded.push(HotBoundedLight {
                        px: light.position[0],
                        py: light.position[1],
                        pz: light.position[2],
                        range_sq: light.range_sq,
                    });
                    scratch.cold_bounded.push(ColdBoundedLight {
                        falloff_factor: light.falloff_factor,
                        brightness: light.brightness,
                        render_mode_bias: light.render_mode_bias,
                        culling_mask: light.culling_mask as u32,
                        mapped_index: light.mapped_index,
                        order,
                        min_possible_key: min_key,
                        spot_plane_idx,
                        in_lightmap: if light.in_lightmap != 0 { 1 } else { 0 },
                    });
                }
                let grid = BoundedLightXzGrid::build(
                    &scratch.hot_bounded,
                    &scratch.cold_bounded,
                    objects_slice,
                );
                let dir_all_mask = scratch.dir_all_mask;
                let LightIndexScratch {
                    candidates,
                    indices,
                    in_lightmap,
                    parallel_indices,
                    parallel_in_lightmap,
                    dir_lights,
                    hot_bounded,
                    cold_bounded,
                    spot_planes,
                    ..
                } = scratch;

                if use_topk && objects_slice.len() >= PARALLEL_OBJECT_THRESHOLD {
                    let stride = max_per_obj;
                    let total_slots = objects_slice.len() * stride;
                    if parallel_indices.len() < total_slots {
                        parallel_indices.resize(total_slots, 0);
                    }
                    if record_lm && parallel_in_lightmap.len() < total_slots {
                        parallel_in_lightmap.resize(total_slots, 0);
                    }
                    let ranges_ptr = SyncMutPtr(ranges_slice.as_mut_ptr());
                    let par_idx_ptr = SyncMutPtr(parallel_indices.as_mut_ptr());
                    let par_lm_ptr = SyncMutPtr(parallel_in_lightmap.as_mut_ptr());
                    let dir_slice = dir_lights.as_slice();
                    let hot_slice = hot_bounded.as_slice();
                    let cold_slice = cold_bounded.as_slice();
                    let sp_slice = spot_planes.as_slice();
                    let grid_ref = &grid;
                    let chunks = objects_slice.len().div_ceil(PARALLEL_CHUNK_SIZE);
                    unbound_jobs::parallel_for(chunks, |chunk_idx| {
                        let start = chunk_idx * PARALLEL_CHUNK_SIZE;
                        let end = (start + PARALLEL_CHUNK_SIZE).min(objects_slice.len());
                        let mut top_k = TopKStack::new(max_per_obj);
                        let mut dummy_cands = Vec::new();
                        for obj_idx in start..end {
                            let obj = &objects_slice[obj_idx];
                            top_k.reset();
                            let c = obj.bounds_center;
                            let e = obj.bounds_extents;
                            let layer_bit = obj.layer_bit;
                            let allow_prune =
                                c[0].is_finite() && c[1].is_finite() && c[2].is_finite();

                            if (dir_all_mask & layer_bit) != 0 {
                                for dl in dir_slice.iter() {
                                    if (dl.culling_mask & layer_bit) != 0 {
                                        top_k.insert(RankedCandidate {
                                            sort_key: dl.sort_key,
                                            mapped_index: dl.mapped_index,
                                            in_lightmap: dl.in_lightmap,
                                        });
                                        if top_k.len == max_per_obj {
                                            break;
                                        }
                                    }
                                }
                            }

                            eval_hot_cold_grid::<true>(
                                hot_slice,
                                cold_slice,
                                sp_slice,
                                grid_ref,
                                c,
                                e,
                                layer_bit as u32,
                                allow_prune,
                                &mut top_k,
                                &mut dummy_cands,
                            );

                            top_k.sort_in_place();
                            let take = top_k.len;
                            let base = obj_idx * stride;
                            unsafe {
                                let dst_i = par_idx_ptr.get().add(base);
                                if record_lm {
                                    let dst_l = par_lm_ptr.get().add(base);
                                    for k in 0..take {
                                        *dst_i.add(k) = top_k.buf[k].mapped_index;
                                        *dst_l.add(k) = top_k.buf[k].in_lightmap;
                                    }
                                } else {
                                    for k in 0..take {
                                        *dst_i.add(k) = top_k.buf[k].mapped_index;
                                    }
                                }
                                *ranges_ptr.get().add(obj_idx) = NativeObjectIndexRange {
                                    offset: 0,
                                    count: take as u32,
                                };
                            }
                        }
                    });

                    // Prefix-sum offsets and compact directly into caller buffers (skipping the
                    // extra intermediate `scratch.indices` copy).
                    let mut total = 0u32;
                    for r in ranges_slice.iter_mut() {
                        r.offset = total;
                        total = total.wrapping_add(r.count);
                    }
                    unsafe { *out_total = total };
                    if total == 0 {
                        return 1;
                    }
                    if total > indices_cap || out_indices.is_null() {
                        return 0;
                    }
                    if record_lm && out_in_lightmap.is_null() {
                        return 0;
                    }
                    let src_i_base = parallel_indices.as_ptr();
                    let src_l_base = parallel_in_lightmap.as_ptr();
                    for (obj_idx, r) in ranges_slice.iter().enumerate() {
                        let cnt = r.count as usize;
                        if cnt == 0 {
                            continue;
                        }
                        let src_off = obj_idx * stride;
                        let dst_off = r.offset as usize;
                        unsafe {
                            std::ptr::copy_nonoverlapping(
                                src_i_base.add(src_off),
                                out_indices.add(dst_off),
                                cnt,
                            );
                            if record_lm {
                                std::ptr::copy_nonoverlapping(
                                    src_l_base.add(src_off),
                                    out_in_lightmap.add(dst_off),
                                    cnt,
                                );
                            }
                        }
                    }
                    return 1;
                } else if use_topk {
                    let mut top_k = TopKStack::new(max_per_obj);
                    for (obj_idx, obj) in objects_slice.iter().enumerate() {
                        let offset = indices.len() as u32;
                        top_k.reset();
                        let c = obj.bounds_center;
                        let e = obj.bounds_extents;
                        let layer_bit = obj.layer_bit;
                        let allow_prune = c[0].is_finite() && c[1].is_finite() && c[2].is_finite();

                        if (dir_all_mask & layer_bit) != 0 {
                            for dl in dir_lights.iter() {
                                if (dl.culling_mask & layer_bit) != 0 {
                                    top_k.insert(RankedCandidate {
                                        sort_key: dl.sort_key,
                                        mapped_index: dl.mapped_index,
                                        in_lightmap: dl.in_lightmap,
                                    });
                                    if top_k.len == max_per_obj {
                                        break;
                                    }
                                }
                            }
                        }

                        eval_hot_cold_grid::<true>(
                            hot_bounded,
                            cold_bounded,
                            spot_planes,
                            &grid,
                            c,
                            e,
                            layer_bit as u32,
                            allow_prune,
                            &mut top_k,
                            candidates,
                        );

                        top_k.sort_in_place();
                        let take = top_k.len;
                        for cand in &top_k.buf[..take] {
                            indices.push(cand.mapped_index);
                            if record_lm {
                                in_lightmap.push(cand.in_lightmap);
                            }
                        }
                        ranges_slice[obj_idx] = NativeObjectIndexRange {
                            offset,
                            count: take as u32,
                        };
                    }
                } else {
                    let mut dummy_top_k = TopKStack::new(TOP_K_STACK_CAP);
                    for (obj_idx, obj) in objects_slice.iter().enumerate() {
                        let offset = indices.len() as u32;
                        candidates.clear();
                        let c = obj.bounds_center;
                        let e = obj.bounds_extents;
                        let layer_bit = obj.layer_bit;

                        if (dir_all_mask & layer_bit) != 0 {
                            for dl in dir_lights.iter() {
                                if (dl.culling_mask & layer_bit) != 0 {
                                    candidates.push(RankedCandidate {
                                        sort_key: dl.sort_key,
                                        mapped_index: dl.mapped_index,
                                        in_lightmap: dl.in_lightmap,
                                    });
                                }
                            }
                        }

                        eval_hot_cold_grid::<false>(
                            hot_bounded,
                            cold_bounded,
                            spot_planes,
                            &grid,
                            c,
                            e,
                            layer_bit as u32,
                            false,
                            &mut dummy_top_k,
                            candidates,
                        );

                        let take = sort_ranked_candidates(candidates, max_per_obj);
                        for cand in &candidates[..take] {
                            indices.push(cand.mapped_index);
                            if record_lm {
                                in_lightmap.push(cand.in_lightmap);
                            }
                        }
                        ranges_slice[obj_idx] = NativeObjectIndexRange {
                            offset,
                            count: take as u32,
                        };
                    }
                }
            } else {
                for &(min_key, order) in &scratch.bounded_order {
                    let light = &lights_slice[order as usize];
                    if light.light_type == LIGHT_TYPE_SPOT {
                        scratch.spot_order.push((min_key, order));
                    } else {
                        scratch.point_order.push((min_key, order));
                    }
                }
                if scratch.point_order.len() > 1 {
                    scratch.point_order.sort_unstable_by_key(|&(k, _)| k);
                }
                if scratch.spot_order.len() > 1 {
                    scratch.spot_order.sort_unstable_by_key(|&(k, _)| k);
                }
                for &(min_key, order) in &scratch.point_order {
                    scratch
                        .point_soa
                        .push(&lights_slice[order as usize], order, min_key);
                }
                for &(min_key, order) in &scratch.spot_order {
                    let light = &lights_slice[order as usize];
                    scratch.spot_soa.push(light, order, min_key);
                    scratch.spot_planes.push(SpotPlanes::from_light(light));
                }
                scratch.point_soa.finalize();
                scratch.spot_soa.finalize();

                let dir_all_mask = scratch.dir_all_mask;
                let LightIndexScratch {
                    candidates,
                    indices,
                    in_lightmap,
                    dir_lights,
                    point_soa,
                    spot_soa,
                    spot_planes,
                    ..
                } = scratch;

                if use_topk {
                    let mut top_k = TopKStack::new(max_per_obj);
                    for (obj_idx, obj) in objects_slice.iter().enumerate() {
                        let offset = indices.len() as u32;
                        top_k.reset();
                        let c = obj.bounds_center;
                        let e = obj.bounds_extents;
                        let layer_bit = obj.layer_bit;
                        let allow_prune = c[0].is_finite() && c[1].is_finite() && c[2].is_finite();

                        if (dir_all_mask & layer_bit) != 0 {
                            for dl in dir_lights.iter() {
                                if (dl.culling_mask & layer_bit) != 0 {
                                    top_k.insert(RankedCandidate {
                                        sort_key: dl.sort_key,
                                        mapped_index: dl.mapped_index,
                                        in_lightmap: dl.in_lightmap,
                                    });
                                    if top_k.len == max_per_obj {
                                        break;
                                    }
                                }
                            }
                        }

                        filter_bounded_soa::<false, true>(
                            point_soa,
                            &[],
                            c,
                            e,
                            layer_bit as u32,
                            allow_prune,
                            &mut top_k,
                            candidates,
                        );
                        filter_bounded_soa::<true, true>(
                            spot_soa,
                            spot_planes,
                            c,
                            e,
                            layer_bit as u32,
                            allow_prune,
                            &mut top_k,
                            candidates,
                        );

                        top_k.sort_in_place();
                        let take = top_k.len;
                        for cand in &top_k.buf[..take] {
                            indices.push(cand.mapped_index);
                            if record_lm {
                                in_lightmap.push(cand.in_lightmap);
                            }
                        }
                        ranges_slice[obj_idx] = NativeObjectIndexRange {
                            offset,
                            count: take as u32,
                        };
                    }
                } else {
                    let mut dummy_top_k = TopKStack::new(TOP_K_STACK_CAP);
                    for (obj_idx, obj) in objects_slice.iter().enumerate() {
                        let offset = indices.len() as u32;
                        candidates.clear();
                        let c = obj.bounds_center;
                        let e = obj.bounds_extents;
                        let layer_bit = obj.layer_bit;

                        if (dir_all_mask & layer_bit) != 0 {
                            for dl in dir_lights.iter() {
                                if (dl.culling_mask & layer_bit) != 0 {
                                    candidates.push(RankedCandidate {
                                        sort_key: dl.sort_key,
                                        mapped_index: dl.mapped_index,
                                        in_lightmap: dl.in_lightmap,
                                    });
                                }
                            }
                        }

                        filter_bounded_soa::<false, false>(
                            point_soa,
                            &[],
                            c,
                            e,
                            layer_bit as u32,
                            false,
                            &mut dummy_top_k,
                            candidates,
                        );
                        filter_bounded_soa::<true, false>(
                            spot_soa,
                            spot_planes,
                            c,
                            e,
                            layer_bit as u32,
                            false,
                            &mut dummy_top_k,
                            candidates,
                        );

                        let take = sort_ranked_candidates(candidates, max_per_obj);
                        for cand in &candidates[..take] {
                            indices.push(cand.mapped_index);
                            if record_lm {
                                in_lightmap.push(cand.in_lightmap);
                            }
                        }
                        ranges_slice[obj_idx] = NativeObjectIndexRange {
                            offset,
                            count: take as u32,
                        };
                    }
                }
            }

            let total = scratch.indices.len() as u32;
            unsafe { *out_total = total };
            if total == 0 {
                return 1;
            }
            if total > indices_cap || out_indices.is_null() {
                return 0;
            }
            if record_lm && out_in_lightmap.is_null() {
                return 0;
            }
            unsafe {
                std::ptr::copy_nonoverlapping(
                    scratch.indices.as_ptr(),
                    out_indices,
                    total as usize,
                );
                if record_lm {
                    std::ptr::copy_nonoverlapping(
                        scratch.in_lightmap.as_ptr(),
                        out_in_lightmap,
                        total as usize,
                    );
                }
            }
            1
        })
    })
}

/// Computes per-object reflection probe indices in visible-probe order for all eligible renderers.
#[allow(clippy::too_many_arguments)]
pub(crate) extern "C" fn rw_assign_object_probes(
    probes: *const NativePreparedProbe,
    probe_count: u32,
    objects: *const NativeProbeObject,
    object_count: u32,
    max_probes_per_object: u32,
    out_ranges: *mut NativeObjectIndexRange,
    out_indices: *mut i32,
    indices_cap: u32,
    out_total: *mut u32,
) -> u32 {
    crate::ffi::ffi_guard!("rw_assign_object_probes", 0, {
        if out_total.is_null() {
            return 0;
        }
        unsafe { *out_total = 0 };
        if object_count == 0 {
            return 1;
        }
        if objects.is_null() {
            return 0;
        }
        if !out_ranges.is_null() && (probe_count == 0 || probes.is_null()) {
            let ranges_slice =
                unsafe { std::slice::from_raw_parts_mut(out_ranges, object_count as usize) };
            ranges_slice.fill(NativeObjectIndexRange {
                offset: 0,
                count: 0,
            });
            return 1;
        }
        if probe_count == 0 || probes.is_null() {
            return 1;
        }

        let probes_slice = unsafe { std::slice::from_raw_parts(probes, probe_count as usize) };
        let objects_slice = unsafe { std::slice::from_raw_parts(objects, object_count as usize) };
        let max_per_obj = max_probes_per_object as usize;

        with_scratch(|scratch| {
            scratch.indices.clear();
            for (obj_idx, obj) in objects_slice.iter().enumerate() {
                let offset = scratch.indices.len() as u32;
                let mut count = 0usize;
                for probe in probes_slice {
                    if probe.min[0] <= obj.max[0]
                        && probe.max[0] >= obj.min[0]
                        && probe.min[1] <= obj.max[1]
                        && probe.max[1] >= obj.min[1]
                        && probe.min[2] <= obj.max[2]
                        && probe.max[2] >= obj.min[2]
                    {
                        scratch.indices.push(probe.mapped_index);
                        count += 1;
                        if max_per_obj > 0 && count >= max_per_obj {
                            break;
                        }
                    }
                }
                if !out_ranges.is_null() {
                    unsafe {
                        *out_ranges.add(obj_idx) = NativeObjectIndexRange {
                            offset,
                            count: count as u32,
                        };
                    }
                }
            }

            let total = scratch.indices.len() as u32;
            unsafe { *out_total = total };
            if total == 0 {
                return 1;
            }
            if total > indices_cap || out_indices.is_null() {
                return 0;
            }
            unsafe {
                std::ptr::copy_nonoverlapping(
                    scratch.indices.as_ptr(),
                    out_indices,
                    total as usize,
                );
            }
            1
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_spot_light(
        mapped_index: i32,
        pos: [f32; 3],
        range: f32,
        half_angle_rad: f32,
    ) -> NativePreparedLight {
        let cot = 1.0 / half_angle_rad.tan();
        let near = (range * 1e-5_f32).max(1e-4_f32);
        let far = range.max(near + 1e-4_f32);
        let side = 1.0 / (cot * cot + 1.0).sqrt();
        let fwd = [0.0_f32, 0.0, 1.0];
        let right = [1.0_f32, 0.0, 0.0];
        let up = [0.0_f32, 1.0, 0.0];
        let planes = [
            (
                [
                    (fwd[0] - cot * right[0]) * side,
                    (fwd[1] - cot * right[1]) * side,
                    (fwd[2] - cot * right[2]) * side,
                ],
                pos,
            ),
            (
                [
                    (fwd[0] + cot * right[0]) * side,
                    (fwd[1] + cot * right[1]) * side,
                    (fwd[2] + cot * right[2]) * side,
                ],
                pos,
            ),
            (
                [
                    (fwd[0] - cot * up[0]) * side,
                    (fwd[1] - cot * up[1]) * side,
                    (fwd[2] - cot * up[2]) * side,
                ],
                pos,
            ),
            (
                [
                    (fwd[0] + cot * up[0]) * side,
                    (fwd[1] + cot * up[1]) * side,
                    (fwd[2] + cot * up[2]) * side,
                ],
                pos,
            ),
            (fwd, [pos[0], pos[1], pos[2] + near]),
            ([-fwd[0], -fwd[1], -fwd[2]], [pos[0], pos[1], pos[2] + far]),
        ];
        let mut l = NativePreparedLight {
            mapped_index,
            light_type: LIGHT_TYPE_SPOT,
            culling_mask: !0,
            in_lightmap: 0,
            position: pos,
            range_sq: range * range,
            falloff_factor: 25.0 / (range * range),
            brightness: 2.0,
            directional_importance: 0.0,
            render_mode_bias: 0.0,
            ..Default::default()
        };
        for i in 0..6 {
            let n = planes[i].0;
            let pt = planes[i].1;
            l.plane_n[i] = n;
            l.plane_abs_n[i] = [n[0].abs(), n[1].abs(), n[2].abs()];
            l.plane_d[i] = n[0] * pt[0] + n[1] * pt[1] + n[2] * pt[2];
        }
        l
    }

    #[test]
    fn assign_object_lights_ranks_by_importance_and_culls_spot_pyramid_and_layers() {
        let _guard = test_global_lock();
        let lights = [
            // 0: Directional shadowed (importance = 16.0)
            NativePreparedLight {
                mapped_index: 10,
                light_type: LIGHT_TYPE_DIRECTIONAL,
                culling_mask: 1 << 0,
                in_lightmap: 1,
                directional_importance: 16.0,
                ..Default::default()
            },
            // 1: ForcePixel point light (importance = ~1001.0)
            NativePreparedLight {
                mapped_index: 20,
                light_type: 2, // Point
                culling_mask: 1 << 0,
                in_lightmap: 0,
                position: [0.0, 0.0, 1.0],
                range_sq: 100.0,
                falloff_factor: 25.0 / 100.0,
                brightness: 1.0,
                render_mode_bias: 1000.0,
                ..Default::default()
            },
            // 2: Spot light looking down +Z from origin, range 10, half-angle 30 deg
            make_spot_light(30, [0.0, 0.0, 0.0], 10.0, 30.0_f32.to_radians()),
            // 3: Point light with identical directional-equivalent importance to test tie-breaking
            NativePreparedLight {
                mapped_index: 40,
                light_type: LIGHT_TYPE_DIRECTIONAL,
                culling_mask: 1 << 0,
                in_lightmap: 0,
                directional_importance: 16.0,
                ..Default::default()
            },
        ];

        let objects = [
            // Obj 0: in front of spot (+Z = 4), layer 0 -> sees all 4 lights: [20 (ForcePixel), 10 (dir), 40 (dir tie), 30 (spot)]
            NativeLightObject {
                bounds_center: [0.0, 0.0, 4.0],
                bounds_extents: [0.5, 0.5, 0.5],
                layer_bit: 1 << 0,
                flags: 0,
            },
            // Obj 1: behind spot (-Z = -4), layer 0 -> spot culled -> [20, 10, 40]
            NativeLightObject {
                bounds_center: [0.0, 0.0, -4.0],
                bounds_extents: [0.5, 0.5, 0.5],
                layer_bit: 1 << 0,
                flags: 0,
            },
            // Obj 2: on layer 1 -> only spot (culling_mask = !0) reaches it -> [30]
            NativeLightObject {
                bounds_center: [0.0, 0.0, 4.0],
                bounds_extents: [0.5, 0.5, 0.5],
                layer_bit: 1 << 1,
                flags: 0,
            },
        ];

        let mut ranges = [NativeObjectIndexRange::default(); 3];
        let mut indices = [0i32; 16];
        let mut in_lm = [0u8; 16];
        let mut total = 0u32;

        let ok = rw_assign_object_lights(
            lights.as_ptr(),
            lights.len() as u32,
            objects.as_ptr(),
            objects.len() as u32,
            0,
            1,
            ranges.as_mut_ptr(),
            indices.as_mut_ptr(),
            in_lm.as_mut_ptr(),
            indices.len() as u32,
            &mut total,
        );
        assert_eq!(ok, 1);
        assert_eq!(total, 8);
        assert_eq!((ranges[0].offset, ranges[0].count), (0, 4));
        assert_eq!(&indices[0..4], &[20, 10, 40, 30]);
        assert_eq!(&in_lm[0..4], &[0, 1, 0, 0]);
        assert_eq!((ranges[1].offset, ranges[1].count), (4, 3));
        assert_eq!(&indices[4..7], &[20, 10, 40]);
        assert_eq!((ranges[2].offset, ranges[2].count), (7, 1));
        assert_eq!(&indices[7..8], &[30]);
    }

    #[test]
    fn assign_object_probes_matches_aabb_overlap_and_handles_capacity_overflow() {
        let probes = [
            NativePreparedProbe {
                mapped_index: 5,
                min: [-5.0, -5.0, -5.0],
                max: [5.0, 5.0, 5.0],
            },
            NativePreparedProbe {
                mapped_index: 9,
                min: [2.0, -5.0, -5.0],
                max: [8.0, 5.0, 5.0],
            },
        ];
        let objects = [
            NativeProbeObject {
                min: [-1.0, -1.0, -1.0],
                max: [1.0, 1.0, 1.0],
            },
            NativeProbeObject {
                min: [3.0, 0.0, 0.0],
                max: [4.0, 1.0, 1.0],
            },
        ];
        let mut ranges = [NativeObjectIndexRange::default(); 2];
        let mut small = [0i32; 2];
        let mut total = 0u32;
        // Undersized buffer returns 0 and reports required total = 3.
        assert_eq!(
            rw_assign_object_probes(
                probes.as_ptr(),
                probes.len() as u32,
                objects.as_ptr(),
                objects.len() as u32,
                0,
                ranges.as_mut_ptr(),
                small.as_mut_ptr(),
                small.len() as u32,
                &mut total,
            ),
            0
        );
        assert_eq!(total, 3);

        let mut exact = [0i32; 3];
        assert_eq!(
            rw_assign_object_probes(
                probes.as_ptr(),
                probes.len() as u32,
                objects.as_ptr(),
                objects.len() as u32,
                0,
                ranges.as_mut_ptr(),
                exact.as_mut_ptr(),
                exact.len() as u32,
                &mut total,
            ),
            1
        );
        assert_eq!(exact, [5, 5, 9]);
        assert_eq!((ranges[0].offset, ranges[0].count), (0, 1));
        assert_eq!((ranges[1].offset, ranges[1].count), (1, 2));
    }

    #[test]
    fn light_indexing_abi_sizes_match_csharp() {
        assert_eq!(std::mem::size_of::<NativePreparedLight>(), 216);
        assert_eq!(std::mem::size_of::<NativeLightObject>(), 32);
        assert_eq!(std::mem::size_of::<NativeObjectIndexRange>(), 8);
        assert_eq!(std::mem::size_of::<NativePreparedProbe>(), 28);
        assert_eq!(std::mem::size_of::<NativeProbeObject>(), 24);
    }
}
