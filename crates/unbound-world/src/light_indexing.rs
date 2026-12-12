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
    pub(crate) in_lightmap: u8,
    pub(crate) importance: f32,
    pub(crate) order: u32,
}

struct LightIndexScratch {
    candidates: Vec<LightCandidate>,
    indices: Vec<i32>,
    in_lightmap: Vec<u8>,
}

impl LightIndexScratch {
    fn new() -> Self {
        Self {
            candidates: Vec::with_capacity(64),
            indices: Vec::with_capacity(1024),
            in_lightmap: Vec::with_capacity(1024),
        }
    }
}

static SCRATCH: Mutex<Option<LightIndexScratch>> = Mutex::new(None);

fn with_scratch<R>(f: impl FnOnce(&mut LightIndexScratch) -> R) -> R {
    let mut guard = SCRATCH.lock().unwrap_or_else(|poison| poison.into_inner());
    let scratch = guard.get_or_insert_with(LightIndexScratch::new);
    f(scratch)
}

pub(crate) fn reset_all() {
    with_scratch(|s| {
        s.candidates.clear();
        s.indices.clear();
        s.in_lightmap.clear();
    });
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

            for (obj_idx, obj) in objects_slice.iter().enumerate() {
                let offset = scratch.indices.len() as u32;
                scratch.candidates.clear();
                let c = obj.bounds_center;
                let e = obj.bounds_extents;
                let layer_bit = obj.layer_bit;

                for (l_idx, light) in lights_slice.iter().enumerate() {
                    if (light.culling_mask & layer_bit) == 0 {
                        continue;
                    }
                    if !reaches_prepared(light, c, e) {
                        continue;
                    }
                    let imp = importance_prepared(light, c);
                    scratch.candidates.push(LightCandidate {
                        mapped_index: light.mapped_index,
                        in_lightmap: if light.in_lightmap != 0 { 1 } else { 0 },
                        importance: imp,
                        order: l_idx as u32,
                    });
                }

                sort_candidates(&mut scratch.candidates);
                let take = if max_per_obj > 0 && scratch.candidates.len() > max_per_obj {
                    max_per_obj
                } else {
                    scratch.candidates.len()
                };

                for cand in &scratch.candidates[..take] {
                    scratch.indices.push(cand.mapped_index);
                    if record_lm {
                        scratch.in_lightmap.push(cand.in_lightmap);
                    }
                }
                ranges_slice[obj_idx] = NativeObjectIndexRange {
                    offset,
                    count: take as u32,
                };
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
