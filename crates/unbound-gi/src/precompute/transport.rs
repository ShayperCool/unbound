//! The transport: what each output texel receives from the clusters and the environment.
//! Rays leave a texel's surface point over its hemisphere, cosine distributed, so that each
//! ray counts the same: a ray that meets a cluster's surface adds its share to that cluster's
//! weight, one that leaves the scene to the environment texel it leaves through. The texels are
//! solved in segments of a block of 2x2 texels each, their weights quantized as the runtime
//! reads them, with each reference's direction for the directionality.
use super::clusters::{CULL_RAYS, Instance, around, hemisphere, push_off};
use super::geometry::Bvh;
use super::math::{V3, add, cross, dot, length, normalized, scale, sub};
use super::reduction::{TEXEL_PART_WEIGHTS, reduce};
use super::scene::Scene;
use crate::data::{ENVIRONMENT_VALUES, Segment, Transport};
use crate::directionality::{
    DIRECTIONS, NEIGHBOUR_ABOVE, NEIGHBOUR_ABOVE_LEFT, NEIGHBOUR_ABOVE_RIGHT, NEIGHBOUR_BELOW,
    NEIGHBOUR_BELOW_LEFT, NEIGHBOUR_BELOW_RIGHT, NEIGHBOUR_LEFT, NEIGHBOUR_RIGHT,
};
use crate::environment::{RESOLUTION, level_of};
use anyhow::{Result, ensure};
use rayon::prelude::*;

/// Desired ray-origin pushoff along the surface normal, as a multiple of the system's minimum
/// physical texel size (matches the Unity 6000.0.71f1 Editor, tests/projects/realtimegi).
const DESIRED_PUSHOFF_FACTOR: f32 = 0.1;
/// Distance along the normal within which a back-face hit pushes the ray origin past thin
/// intersecting geometry, as a multiple of the system's minimum physical texel size.
const BACKFACE_PUSHOFF_FACTOR: f32 = 0.5;
/// Minimum share of validity-query rays that must miss or meet a front face for a ray origin to
/// be valid (matches the default back-face tolerance of 0.9 in tests/projects/realtimegi).
const VALIDITY_MIN_SHARE: f32 = 0.9;
/// Number of rays used to test each sub-texel ray origin's validity.
const VALIDITY_RAYS: usize = 32;
/// The cube faces' axes (+X, -X, +Y, -Y, +Z, -Z): where each face's columns and rows run (from
/// its top left) and where it looks, as a cube map stores them.
const FACES: [(V3, V3, V3); 6] = [
    ([0.0, 0.0, -1.0], [0.0, -1.0, 0.0], [1.0, 0.0, 0.0]),
    ([0.0, 0.0, 1.0], [0.0, -1.0, 0.0], [-1.0, 0.0, 0.0]),
    ([1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, 1.0, 0.0]),
    ([1.0, 0.0, 0.0], [0.0, 0.0, -1.0], [0.0, -1.0, 0.0]),
    ([1.0, 0.0, 0.0], [0.0, -1.0, 0.0], [0.0, 0.0, 1.0]),
    ([-1.0, 0.0, 0.0], [0.0, -1.0, 0.0], [0.0, 0.0, -1.0]),
];

/// The environment texel (finest level) the direction `d` leaves through.
pub fn environment_texel(d: V3) -> u32 {
    let a = d.map(f32::abs);
    let face = if a[0] >= a[1] && a[0] >= a[2] {
        if d[0] >= 0.0 { 0 } else { 1 }
    } else if a[1] >= a[2] {
        if d[1] >= 0.0 { 2 } else { 3 }
    } else if d[2] >= 0.0 {
        4
    } else {
        5
    };
    let (across, down, view) = FACES[face];
    let major = dot(d, view);
    let cell = |axis: V3| {
        let t = (dot(d, axis) / major + 1.0) * 0.5 * RESOLUTION as f32;
        (t.floor().max(0.0) as usize).min(RESOLUTION - 1)
    };
    (face * RESOLUTION * RESOLUTION + cell(down) * RESOLUTION + cell(across)) as u32
}

/// The direction through the centre of the environment value `t`, of any level.
pub fn environment_direction(t: u32) -> V3 {
    let (size, start) = level_of(t as usize).unwrap_or((1, ENVIRONMENT_VALUES - 6));
    let e = (t as usize - start).min(6 * size * size - 1);
    let (face, rest) = (e / (size * size), e % (size * size));
    let (across, down, view) = FACES[face];
    let at = |i: usize| (i as f32 + 0.5) / size as f32 * 2.0 - 1.0;
    normalized(add(
        view,
        add(scale(across, at(rest % size)), scale(down, at(rest / size))),
    ))
}

/// A texel's surface point.
#[derive(Clone, Copy, Debug)]
pub struct Origin {
    pub p: V3,
    pub n: V3,
    /// Its renderer.
    pub instance: usize,
    /// Units per texel there (for offsets).
    pub texel_size: f32,
}

/// A validated ray origin with its surface position already pushed off along its normal.
#[derive(Clone, Copy, Debug)]
pub(super) struct PushedOrigin {
    pub(super) start: V3,
    pub(super) n: V3,
}

/// Sub-positions per texel side whose surface points are a texel's ray origins (Unbound's
/// choice: 16 origins, 512 of the default 8192 rays each).
const SUB: usize = 4;
// A texel's sub-positions are bits of a `u16`.
const _: () = assert!(SUB * SUB <= 16);

/// Clips a 2D convex polygon to the axis-aligned rectangle `[x0, x1] x [y0, y1]` and returns its
/// centroid if the clipped region has positive area.
fn clip_centroid_2d(tri: [[f32; 2]; 3], x0: f32, y0: f32, x1: f32, y1: f32) -> Option<[f32; 2]> {
    let mut poly = [[0.0f32; 2]; 8];
    let mut len = 3usize;
    poly[..3].copy_from_slice(&tri);
    let mut next = [[0.0f32; 2]; 8];
    let edges: [(usize, f32, f32); 4] = [(0, x0, 1.0), (0, x1, -1.0), (1, y0, 1.0), (1, y1, -1.0)];
    for (axis, plane, sign) in edges {
        let mut nlen = 0usize;
        for i in 0..len {
            let a = poly[i];
            let b = poly[(i + 1) % len];
            let da = sign * (a[axis] - plane);
            let db = sign * (b[axis] - plane);
            if da >= 0.0 && nlen < next.len() {
                next[nlen] = a;
                nlen += 1;
            }
            if (da >= 0.0) != (db >= 0.0) && nlen < next.len() {
                let t = da / (da - db);
                let mut v = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
                v[axis] = plane;
                next[nlen] = v;
                nlen += 1;
            }
        }
        len = nlen;
        if len < 3 {
            return None;
        }
        poly[..len].copy_from_slice(&next[..len]);
    }
    let mut area2 = 0.0f32;
    let mut cx = 0.0f32;
    let mut cy = 0.0f32;
    for i in 1..len - 1 {
        let a = poly[0];
        let b = poly[i];
        let c = poly[i + 1];
        let tri2 = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
        area2 += tri2;
        cx += tri2 * (a[0] + b[0] + c[0]);
        cy += tri2 * (a[1] + b[1] + c[1]);
    }
    if area2.abs() < 1e-10 {
        return None;
    }
    Some([cx / (3.0 * area2), cy / (3.0 * area2)])
}

/// Physical texel size of a triangle in world units: the RMS of `|dp/du|` and `|dp/dv|`.
fn triangle_pixel_size(p: [V3; 3], uv: [[f32; 2]; 3], det: f32) -> f32 {
    let du1 = uv[1][0] - uv[0][0];
    let dv1 = uv[1][1] - uv[0][1];
    let du2 = uv[2][0] - uv[0][0];
    let dv2 = uv[2][1] - uv[0][1];
    let e1 = sub(p[1], p[0]);
    let e2 = sub(p[2], p[0]);
    let inv = 1.0 / det;
    let dpdu = scale(sub(scale(e1, dv2), scale(e2, dv1)), inv);
    let dpdv = scale(sub(scale(e2, du1), scale(e1, du2)), inv);
    (0.5 * (dot(dpdu, dpdu) + dot(dpdv, dpdv))).sqrt()
}

/// Minimum physical texel size across the renderers of a system.
fn system_pixel_size(instances: &[Instance]) -> f32 {
    let mut best = f32::INFINITY;
    for inst in instances {
        for t in inst.triangles {
            let uv = t.map(|v| inst.texels[v as usize]);
            let det = (uv[1][0] - uv[0][0]) * (uv[2][1] - uv[0][1])
                - (uv[2][0] - uv[0][0]) * (uv[1][1] - uv[0][1]);
            if det.abs() < 1e-12 || !det.is_finite() {
                continue;
            }
            let p = t.map(|v| inst.positions[v as usize]);
            if !p.iter().flatten().all(|v| v.is_finite()) {
                continue;
            }
            let s = triangle_pixel_size(p, uv, det);
            if s > 0.0 && s.is_finite() {
                best = best.min(s);
            }
        }
    }
    if best.is_finite() { best } else { 1.0 }
}

/// A texel's surface: the point at its centre and its ray origins.
#[derive(Clone, Debug)]
pub struct Footprint {
    pub centre: Origin,
    pub origins: Vec<Origin>,
}

/// Per texel of the output: the surface points of a grid of positions over the texel within its
/// renderer's triangles (a texel none of whose positions lies on them, a sliver, its centre's);
/// `None` where the texel's centre lies in no triangle (no output there).
pub fn footprints(instances: &[Instance], width: u32, height: u32) -> Vec<Option<Footprint>> {
    let size = (width * height) as usize;
    // Which renderer each texel's centre lies in (the triangle it lies deepest in), and there.
    let mut owner: Vec<Option<(usize, f32, Origin)>> = vec![None; size];
    let mut out: Vec<Vec<Origin>> = vec![Vec::new(); size];
    // Which of a texel's sub-positions an origin was made of: one on an edge of two of its
    // triangles counts once (and where triangles of its renderer overlap in the UVs, the first
    // gives it).
    let mut taken = vec![0u16; size];
    for pass in 0..2 {
        for (i, inst) in instances.iter().enumerate() {
            for t in inst.triangles {
                let uv = t.map(|v| inst.texels[v as usize]);
                let p = t.map(|v| inst.positions[v as usize]);
                let n = t.map(|v| inst.normals[v as usize]);
                let det = (uv[1][0] - uv[0][0]) * (uv[2][1] - uv[0][1])
                    - (uv[2][0] - uv[0][0]) * (uv[1][1] - uv[0][1]);
                if det.abs() < 1e-12 || !det.is_finite() {
                    continue;
                }
                let bary = |q: [f32; 2]| {
                    let b1 = ((q[0] - uv[0][0]) * (uv[2][1] - uv[0][1])
                        - (uv[2][0] - uv[0][0]) * (q[1] - uv[0][1]))
                        / det;
                    let b2 = ((uv[1][0] - uv[0][0]) * (q[1] - uv[0][1])
                        - (q[0] - uv[0][0]) * (uv[1][1] - uv[0][1]))
                        / det;
                    [1.0 - b1 - b2, b1, b2]
                };
                let world_area = length(cross(sub(p[1], p[0]), sub(p[2], p[0])));
                let texel_size = (world_area / det.abs()).sqrt();
                let point = |b: [f32; 3]| Origin {
                    instance: i,
                    p: add(add(scale(p[0], b[0]), scale(p[1], b[1])), scale(p[2], b[2])),
                    n: normalized(add(
                        add(scale(n[0], b[0]), scale(n[1], b[1])),
                        scale(n[2], b[2]),
                    )),
                    texel_size,
                };
                let lo = [0, 1].map(|k| uv.iter().map(|v| v[k]).fold(f32::INFINITY, f32::min));
                let hi = [0, 1].map(|k| uv.iter().map(|v| v[k]).fold(f32::NEG_INFINITY, f32::max));
                if !(lo.iter().chain(&hi).all(|v| v.is_finite())) {
                    continue;
                }
                let xs = (lo[0] - 1.0).floor().max(0.0) as u32..((hi[0] + 1.0) as u32).min(width);
                let step = 1.0 / SUB as f32;
                for y in (lo[1] - 1.0).floor().max(0.0) as u32..((hi[1] + 1.0) as u32).min(height) {
                    for x in xs.clone() {
                        let at = (y * width + x) as usize;
                        if pass == 0 {
                            let b = bary([x as f32 + 0.5, y as f32 + 0.5]);
                            let inside = b.iter().copied().fold(f32::INFINITY, f32::min);
                            if inside >= -1e-4
                                && owner[at].as_ref().is_none_or(|(_, best, _)| inside > *best)
                            {
                                owner[at] = Some((i, inside, point(b)));
                            }
                            continue;
                        }
                        if owner[at].as_ref().is_none_or(|(o, _, _)| *o != i) {
                            continue;
                        }
                        for sy in 0..SUB {
                            let y0 = y as f32 + sy as f32 * step;
                            let y1 = y0 + step;
                            if y1 < lo[1] || y0 > hi[1] {
                                continue;
                            }
                            for sx in 0..SUB {
                                let bit = 1u16 << (sy * SUB + sx);
                                if taken[at] & bit != 0 {
                                    continue;
                                }
                                let x0 = x as f32 + sx as f32 * step;
                                let x1 = x0 + step;
                                if x1 < lo[0] || x0 > hi[0] {
                                    continue;
                                }
                                let q = [x0 + 0.5 * step, y0 + 0.5 * step];
                                let b = bary(q);
                                if b.iter().all(|&v| v >= -1e-5) {
                                    taken[at] |= bit;
                                    out[at].push(point(b));
                                } else if let Some(c) = clip_centroid_2d(uv, x0, y0, x1, y1) {
                                    taken[at] |= bit;
                                    let cb = bary(c);
                                    out[at].push(point(cb));
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    owner
        .into_iter()
        .zip(out)
        .map(|(o, origins)| {
            o.map(|(_, _, centre)| Footprint {
                origins: if origins.is_empty() {
                    vec![centre.clone()]
                } else {
                    origins
                },
                centre,
            })
        })
        .collect()
}

/// What one texel receives: per reference its weight and the sum of the directions its rays
/// arrive from. References are the scene's values ([`Scene`]: each system's clusters, then its
/// tree's parents), then the environment's values from [`Refs::environment`].
#[derive(Default, Clone)]
struct Gathered {
    refs: Vec<(u32, (f32, V3))>,
}

/// How the references of a texel are numbered: the systems' values first.
#[derive(Clone, Copy)]
pub(super) struct Refs {
    /// The first environment reference.
    pub(super) environment: u32,
}

/// Evenly spread unit directions over the sphere, folded into each origin's upper hemisphere
/// during validity queries.
pub(super) fn validity_sphere(count: usize) -> Vec<V3> {
    let golden = std::f64::consts::PI * (3.0 - 5f64.sqrt());
    (0..count)
        .map(|i| {
            let z = 1.0 - (2.0 * i as f64 + 1.0) / count as f64;
            let r = (1.0 - z * z).max(0.0).sqrt();
            let phi = golden * i as f64;
            [(r * phi.cos()) as f32, (r * phi.sin()) as f32, z as f32]
        })
        .collect()
}

/// Adaptive pushoff along `n` from surface point `p`: traces along `n` starting at
/// `offset = 0.5 * min_push` above the surface; misses keep `desired_push`, nearby back-face hits
/// (`dist < backface_dist`) push through thin overlapping geometry by `dist + desired_push`, and
/// front-face or farther hits clamp to `(0.5 * dist).min(desired_push).max(floor_push)`.
pub(super) fn calculate_pushoff(
    bvh: &Bvh,
    p: V3,
    n: V3,
    desired_push: f32,
    min_push: f32,
    floor_push: f32,
    backface_dist: f32,
) -> f32 {
    let offset = 0.5 * min_push;
    let start = add(p, scale(n, offset));
    let Some(hit) = bvh.intersect(start, n, f32::INFINITY) else {
        return desired_push;
    };
    let dist = offset + hit.distance;
    if !hit.front && dist < backface_dist {
        dist + desired_push
    } else {
        (0.5 * dist).min(desired_push).max(floor_push)
    }
}

/// Whether the pushed ray origin `start` (with surface normal `n`) lies in open space: traces a
/// spherical set folded to the upper hemisphere, rejecting origins that hit any surface closer
/// than `min_dist` (including a `backup`-offset check to catch grazing walls without crossing back
/// through the origin's own surface) or whose front-face / miss share falls below
/// [`VALIDITY_MIN_SHARE`].
pub(super) fn origin_valid(
    bvh: &Bvh,
    sphere_dirs: &[V3],
    start: V3,
    n: V3,
    min_dist: f32,
    backup: f32,
    gap: f32,
) -> bool {
    let mut valid = 0usize;
    let mut closed = 0usize;
    let grazing_limit = backup + min_dist;
    for &raw in sphere_dirs {
        let dir = if dot(raw, n) < 0.0 {
            scale(raw, -1.0)
        } else {
            raw
        };
        if let Some(hit) = bvh.intersect(start, dir, f32::INFINITY) {
            if hit.front {
                valid += 1;
            }
            if hit.distance < min_dist {
                return false;
            }
            if hit.distance * dot(dir, n) <= gap {
                closed += 1;
            }
        } else {
            valid += 1;
        }
        // Back up along the ray direction (strictly below the applied pushoff so the ray never
        // crosses the origin's own triangle) to catch surfaces grazing the origin consistently,
        // whether or not a distant surface sits further along `dir`.
        if backup > 0.0 {
            let backed = sub(start, scale(dir, backup));
            if let Some(bh) = bvh.intersect(backed, dir, grazing_limit)
                && bh.distance < grazing_limit
            {
                return false;
            }
        }
    }
    if closed == sphere_dirs.len() {
        return false;
    }
    valid as f32 / sphere_dirs.len() as f32 >= VALIDITY_MIN_SHARE
}

/// Keeps only the largest mutually-visible connected component of a texel's valid ray origins so
/// a texel straddling a wall does not mix origins from opposite sides.
pub(super) fn largest_connected_origins(
    bvh: &Bvh,
    origins: Vec<PushedOrigin>,
) -> Vec<PushedOrigin> {
    let n = origins.len();
    if n <= 1 {
        return origins;
    }
    let mut visited = vec![false; n];
    let mut best: Vec<usize> = Vec::new();
    let mut queue: Vec<usize> = Vec::with_capacity(n);
    for start in 0..n {
        if visited[start] {
            continue;
        }
        visited[start] = true;
        queue.clear();
        queue.push(start);
        let mut head = 0;
        while head < queue.len() {
            let a = queue[head];
            head += 1;
            for b in 0..n {
                if visited[b] {
                    continue;
                }
                let diff = sub(origins[b].start, origins[a].start);
                let dist = length(diff);
                let visible = if dist <= 1e-5 {
                    true
                } else {
                    let dir = scale(diff, 1.0 / dist);
                    bvh.intersect(origins[a].start, dir, dist).is_none()
                };
                if visible {
                    visited[b] = true;
                    queue.push(b);
                }
            }
        }
        if queue.len() > best.len() {
            best.clear();
            best.extend_from_slice(&queue);
        }
    }
    best.sort_unstable();
    best.into_iter().map(|i| origins[i]).collect()
}

fn gather(origins: &[PushedOrigin], scene: &Scene, rays: &[V3]) -> Gathered {
    let mut acc: std::collections::HashMap<u32, (f32, V3)> = std::collections::HashMap::new();
    let share = 1.0 / rays.len() as f32;
    for (k, &d) in rays.iter().enumerate() {
        // Each ray takes an origin of its own scrambled index: the rays of one origin spread
        // over the whole hemisphere (consecutive rays sweep its azimuths, see [`hemisphere`]).
        let origin = &origins[scramble(k as u32) as usize % origins.len()];
        let dir = around(origin.n, d);
        let reference = match scene.bvh.intersect(origin.start, dir, f32::INFINITY) {
            // A back face (inside other geometry) or a part no cluster holds: no light.
            Some(hit) => match scene.reference(&hit) {
                Some(r) => r,
                None => continue,
            },
            None => scene.refs.environment + environment_texel(dir),
        };
        let e = acc.entry(reference).or_default();
        e.0 += share;
        e.1 = add(e.1, dir);
    }
    let mut refs: Vec<(u32, (f32, V3))> = acc.into_iter().collect();
    refs.sort_unstable_by_key(|r| r.0);
    Gathered { refs }
}

/// A bijective scramble of 32-bit indices (the finalizer of MurmurHash3).
fn scramble(mut k: u32) -> u32 {
    k ^= k >> 16;
    k = k.wrapping_mul(0x85eb_ca6b);
    k ^= k >> 13;
    k = k.wrapping_mul(0xc2b2_ae35);
    k ^ (k >> 16)
}

/// The value one coarser than `r`: a cluster's or parent's parent in the tree, an
/// environment value's in the next level (each the mean of the 2x2 under it); `None` at the top.
fn coarser(r: u32, refs: Refs, tree_parent: &[u32]) -> Option<u32> {
    if r < refs.environment {
        return tree_parent
            .get(r as usize)
            .copied()
            .filter(|&p| p != u32::MAX);
    }
    let e = (r - refs.environment) as usize;
    let (size, start) = level_of(e)?;
    if size == 1 {
        return None;
    }
    let (face, rest) = ((e - start) / (size * size), (e - start) % (size * size));
    let (x, y) = (rest % size, rest / size);
    let half = size / 2;
    let next = start + 6 * size * size;
    Some(refs.environment + (next + face * half * half + (y / 2) * half + x / 2) as u32)
}

/// The values one coarser value stands for, and the share of it each child has: a tree parent's
/// children (their weights), a coarser environment value's 2x2 finer ones (a quarter each).
/// Over the values of a scene's systems, each numbered from its base.
pub(super) struct Hierarchy {
    refs: Refs,
    tree_parent: Vec<u32>,
    tree_children: Vec<Vec<(u32, f32)>>,
}

impl Hierarchy {
    /// `inputs`: each system's input samples, its values numbered from `bases`.
    pub(super) fn new(inputs: &[&crate::data::InputSamples], bases: &[u32], refs: Refs) -> Self {
        let total = refs.environment as usize;
        let mut tree_parent = vec![u32::MAX; total];
        let mut tree_children = vec![Vec::new(); total];
        for (input, &base) in inputs.iter().zip(bases) {
            let clusters = input.clusters();
            let mut child = 0usize;
            for (p, &count) in input.tree_children.iter().enumerate() {
                let parent = base + (clusters + p) as u32;
                for c in child..child + count as usize {
                    tree_parent[base as usize + c] = parent;
                    tree_children[parent as usize]
                        .push((base + c as u32, input.tree_weights[c] as f32 / 255.0));
                }
                child += count as usize;
            }
        }
        Hierarchy {
            refs,
            tree_parent,
            tree_children,
        }
    }

    /// The value one coarser than `r` (`None` at a tree's root).
    pub(super) fn parent(&self, r: u32) -> Option<u32> {
        coarser(r, self.refs, &self.tree_parent)
    }

    /// The children of `p` (a reference one coarser) and their shares.
    pub(super) fn children(&self, p: u32, out: &mut Vec<(u32, f32)>) {
        out.clear();
        if p < self.refs.environment {
            if let Some(list) = self.tree_children.get(p as usize) {
                out.extend_from_slice(list);
            }
            return;
        }
        // The environment value's level and place, and the four under it in the level before.
        let e = (p - self.refs.environment) as usize;
        let Some((half, start)) = level_of(e) else {
            return;
        };
        if half == RESOLUTION {
            return;
        }
        let size = 2 * half;
        let finer = start - 6 * size * size;
        let (face, rest) = ((e - start) / (half * half), (e - start) % (half * half));
        let (x, y) = (rest % half, rest / half);
        for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            let fine = finer + face * size * size + (2 * y + dy) * size + 2 * x + dx;
            out.push((self.refs.environment + fine as u32, 0.25));
        }
    }
}

/// A reference's weight that groups of references can be joined by.
pub(super) trait Weight: Copy + Default {
    /// Adds `other`'s weight.
    fn join(&mut self, other: &Self);
    /// The parts of it the joining compares (the light it takes, per coefficient).
    fn parts(&self) -> &[f32];
}

/// A texel's weight of a reference and the sum of the directions its rays arrive from.
impl Weight for (f32, V3) {
    fn join(&mut self, other: &Self) {
        self.0 += other.0;
        self.1 = add(self.1, other.1);
    }
    fn parts(&self) -> &[f32] {
        std::slice::from_ref(&self.0)
    }
}

/// The index of the direction of [`DIRECTIONS`] closest to `d` (0: none).
fn direction_index(d: V3) -> u8 {
    if dot(d, d) <= 0.0 {
        return 0;
    }
    let d = normalized(d);
    let mut best = (0u8, f32::NEG_INFINITY);
    for (i, v) in DIRECTIONS.iter().enumerate().skip(1) {
        let c = dot(*v, d);
        if c > best.1 {
            best = (i as u8, c);
        }
    }
    best.0
}

/// The precompute's settings of a system (its Lightmap Parameters).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Settings {
    /// Rays per texel: Irradiance Quality.
    pub rays: usize,
    /// References per texel at most: Irradiance Budget.
    pub budget: usize,
}

/// Lightmap Parameters' defaults.
pub const DEFAULT_SETTINGS: Settings = Settings {
    rays: 8192,
    budget: 128,
};

/// The transport of system `own` of `scene` (its renderers `instances`): its texels' light from
/// every system's clusters and the environment. `chart_mask`: per output texel its chart (the
/// directionality is interpolated within charts).
pub fn transport(
    instances: &[Instance],
    scene: &Scene,
    own: usize,
    width: u32,
    height: u32,
    chart_mask: &[u32],
    settings: Settings,
) -> Result<Transport> {
    ensure!(own < scene.systems.len(), "no system {own} in the scene");
    let clustering = scene.systems[own];
    ensure!(
        chart_mask.len() == (width * height) as usize,
        "a chart mask of {} texels for {width}x{height}",
        chart_mask.len()
    );
    ensure!(
        settings.rays > 0 && settings.budget > 0,
        "an irradiance quality of {} and budget of {}",
        settings.rays,
        settings.budget
    );
    let footprints = footprints(instances, width, height);
    let system_scale = system_pixel_size(instances);
    let rays = hemisphere(settings.rays);
    let validity_dirs = validity_sphere(VALIDITY_RAYS.max(CULL_RAYS));
    // Push each sub-texel origin adaptively off the surface, validate it against the scene, and
    // keep the largest mutually-visible connected component per texel.
    let visible: Vec<Option<Vec<PushedOrigin>>> = footprints
        .par_iter()
        .map(|f| {
            f.as_ref().map(|f| {
                let valid_origins: Vec<PushedOrigin> = f
                    .origins
                    .iter()
                    .filter_map(|o| {
                        let gap = instances[o.instance].modelling_tolerance;
                        let floor_push = push_off(o.p, o.texel_size);
                        let desired = (DESIRED_PUSHOFF_FACTOR * system_scale).max(floor_push);
                        let min_push = (gap * system_scale).max(floor_push);
                        let backface_dist = BACKFACE_PUSHOFF_FACTOR * system_scale;
                        let push = calculate_pushoff(
                            &scene.bvh,
                            o.p,
                            o.n,
                            desired,
                            min_push,
                            floor_push,
                            backface_dist,
                        );
                        let start = add(o.p, scale(o.n, push));
                        let min_dist = gap * system_scale;
                        // Keep the grazing-wall backup strictly below `push` so the backed-up
                        // start never crosses behind `o.p` even for large `modelling_tolerance`.
                        let backup = (0.5 * min_dist).min(0.5 * push);
                        origin_valid(
                            &scene.bvh,
                            &validity_dirs,
                            start,
                            o.n,
                            min_dist,
                            backup,
                            gap,
                        )
                        .then_some(PushedOrigin { start, n: o.n })
                    })
                    .collect();
                largest_connected_origins(&scene.bvh, valid_origins)
            })
        })
        .collect();
    let mut gathered: Vec<Option<Gathered>> = visible
        .par_iter()
        .map(|o| match o {
            Some(list) if !list.is_empty() => Some(gather(list, scene, &rays)),
            Some(_) => Some(Gathered::default()),
            None => None,
        })
        .collect();
    // Iteratively extrapolate invalid texels from their valid 4-connected neighbours within the
    // same chart (equal weights over the 1..4 valid cardinal neighbours each wave).
    let mut valid_mask: Vec<bool> = visible
        .iter()
        .map(|o| o.as_ref().is_some_and(|v| !v.is_empty()))
        .collect();
    let mut next_valid = valid_mask.clone();
    let mut pending: Vec<usize> = (0..gathered.len())
        .filter(|&at| visible[at].as_ref().is_some_and(Vec::is_empty))
        .collect();
    let mut still_pending = Vec::with_capacity(pending.len());
    while !pending.is_empty() {
        let mut filled_any = false;
        still_pending.clear();
        for &at in &pending {
            let x = (at as u32 % width) as i64;
            let y = (at as u32 / width) as i64;
            let chart = chart_mask[at];
            let mut nbs = [0usize; 4];
            let mut count = 0usize;
            for (dx, dy) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
                let (nx, ny) = (x + dx, y + dy);
                if nx < 0 || ny < 0 || nx >= width as i64 || ny >= height as i64 {
                    continue;
                }
                let n = (ny * width as i64 + nx) as usize;
                if valid_mask[n] && chart_mask[n] == chart {
                    nbs[count] = n;
                    count += 1;
                }
            }
            if count == 0 {
                still_pending.push(at);
                continue;
            }
            let factor = 1.0 / count as f32;
            let mut acc: std::collections::HashMap<u32, (f32, V3)> =
                std::collections::HashMap::new();
            for &n in &nbs[..count] {
                if let Some(ng) = &gathered[n] {
                    for &(r, (w, d)) in &ng.refs {
                        let e = acc.entry(r).or_default();
                        e.0 += w * factor;
                        e.1 = add(e.1, scale(d, factor));
                    }
                }
            }
            let mut refs: Vec<(u32, (f32, V3))> = acc.into_iter().collect();
            refs.sort_unstable_by_key(|r| r.0);
            gathered[at] = Some(Gathered { refs });
            next_valid[at] = true;
            filled_any = true;
        }
        if !filled_any {
            break;
        }
        valid_mask.copy_from_slice(&next_valid);
        std::mem::swap(&mut pending, &mut still_pending);
    }
    // Reduce every texel's gathered references to the system's budget.
    gathered.par_iter_mut().for_each(|g| {
        if let Some(g) = g
            && !g.refs.is_empty()
        {
            reduce(
                &mut g.refs,
                settings.budget,
                &scene.hierarchy,
                &TEXEL_PART_WEIGHTS,
            );
        }
    });

    // One segment per block of 2x2 texels; its first texel stands for the block.
    let mut segments = Vec::new();
    for by in 0..height.div_ceil(2) {
        for bx in 0..width.div_ceil(2) {
            let texels: Vec<(u16, u16)> = [(0, 0), (1, 0), (0, 1), (1, 1)]
                .iter()
                .map(|&(dx, dy)| (2 * bx + dx, 2 * by + dy))
                .filter(|&(x, y)| {
                    x < width && y < height && gathered[(y * width + x) as usize].is_some()
                })
                .map(|(x, y)| (x as u16, y as u16))
                .collect();
            if texels.is_empty() {
                continue;
            }
            let of = |t: (u16, u16)| {
                gathered[t.1 as usize * width as usize + t.0 as usize]
                    .as_ref()
                    .unwrap()
            };
            let mut refs: Vec<u32> = texels
                .iter()
                .flat_map(|&t| of(t).refs.iter().map(|r| r.0))
                .collect();
            refs.sort_unstable();
            refs.dedup();
            let mut max = vec![0f32; refs.len()];
            let mut dense = vec![0f32; texels.len() * refs.len()];
            for (t, &texel) in texels.iter().enumerate() {
                for &(r, (w, _)) in &of(texel).refs {
                    let k = refs.binary_search(&r).unwrap();
                    dense[t * refs.len() + k] = w;
                    max[k] = max[k].max(w);
                }
            }
            let reference_weights: Vec<u16> = max
                .iter()
                .map(|&m| (m * 65535.0).round().clamp(1.0, 65535.0) as u16)
                .collect();
            let weights: Vec<u8> = dense
                .iter()
                .enumerate()
                .map(|(i, &w)| {
                    let rw = reference_weights[i % refs.len()] as f32 / 65535.0;
                    (w / rw * 255.0).round().clamp(0.0, 255.0) as u8
                })
                .collect();
            let references: Vec<(u16, u32)> = refs
                .iter()
                .map(|&r| scene.reference_of(r, Some(own)))
                .collect();
            // The block's normal and each reference's direction, at its first texel.
            let first = of(texels[0]);
            let block_directions: Vec<u8> = refs
                .iter()
                .map(|&r| match first.refs.binary_search_by_key(&r, |x| x.0) {
                    Ok(i) => direction_index(first.refs[i].1.1),
                    Err(_) => 0,
                })
                .collect();
            let normal = footprints[texels[0].1 as usize * width as usize + texels[0].0 as usize]
                .as_ref()
                .map_or([0.0, 0.0, 1.0], |f| f.centre.n);
            // Only whole blocks have directionality data (the runtime reads blocks of 2x2).
            let whole = 2 * bx + 2 <= width && 2 * by + 2 <= height;
            // Environment references come first, as the dependencies are ordered.
            let mut order: Vec<usize> = (0..refs.len()).collect();
            order.sort_by_key(|&k| references[k]);
            segments.push(Segment {
                references: order.iter().map(|&k| references[k]).collect(),
                reference_weights: order.iter().map(|&k| reference_weights[k]).collect(),
                weights: (0..texels.len())
                    .flat_map(|t| order.iter().map(move |&k| (t, k)))
                    .map(|(t, k)| weights[t * refs.len() + k])
                    .collect(),
                packed_weights: false,
                texels,
                copies: Vec::new(),
                block_normals: if whole { vec![normal] } else { Vec::new() },
                block_directions: if whole {
                    order.iter().map(|&k| block_directions[k]).collect()
                } else {
                    Vec::new()
                },
                block_copies: 0,
            });
        }
    }

    // Per block, which neighbouring blocks share its chart.
    let (bw, bh) = (width / 2, height / 2);
    let chart_of_block = |x: i64, y: i64| -> Option<u32> {
        if x < 0 || y < 0 || x >= bw as i64 || y >= bh as i64 {
            return None;
        }
        (0..4)
            .map(|k| chart_mask[((2 * y + k / 2) * width as i64 + 2 * x + k % 2) as usize])
            .find(|&c| c != crate::data::NO_CHART)
    };
    let mut block_neighbours = vec![0u8; (bw * bh) as usize];
    for y in 0..bh as i64 {
        for x in 0..bw as i64 {
            let Some(own) = chart_of_block(x, y) else {
                continue;
            };
            let mut bits = 0;
            for (dx, dy, bit) in [
                (-1, 0, NEIGHBOUR_LEFT),
                (1, 0, NEIGHBOUR_RIGHT),
                (0, -1, NEIGHBOUR_BELOW),
                (0, 1, NEIGHBOUR_ABOVE),
                (-1, -1, NEIGHBOUR_BELOW_LEFT),
                (-1, 1, NEIGHBOUR_ABOVE_LEFT),
                (1, -1, NEIGHBOUR_BELOW_RIGHT),
                (1, 1, NEIGHBOUR_ABOVE_RIGHT),
            ] {
                if chart_of_block(x + dx, y + dy) == Some(own) {
                    bits |= bit;
                }
            }
            block_neighbours[(y * bw as i64 + x) as usize] = bits;
        }
    }

    Ok(Transport {
        width,
        height,
        dependencies: scene.dependencies(Some(own)),
        segments,
        block_neighbours,
        block_error: None,
        bounce_samples: clustering.bounce_samples.clone(),
        bounce: clustering.bounce.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_environment_value_is_a_child_of_its_coarser_one() {
        let refs = Refs { environment: 100 };
        let h = Hierarchy {
            refs,
            tree_parent: Vec::new(),
            tree_children: Vec::new(),
        };
        let mut children = Vec::new();
        let mut seen = 0;
        for e in 0..ENVIRONMENT_VALUES as u32 {
            let r = refs.environment + e;
            match coarser(r, refs, &h.tree_parent) {
                Some(p) => {
                    h.children(p, &mut children);
                    assert_eq!(children.len(), 4);
                    assert!(
                        children.iter().any(|&(c, share)| c == r && share == 0.25),
                        "{e}"
                    );
                    seen += 1;
                }
                // The last level, one value per face.
                None => assert!(e as usize >= ENVIRONMENT_VALUES - 6),
            }
        }
        assert_eq!(seen, ENVIRONMENT_VALUES - 6);
    }
}
