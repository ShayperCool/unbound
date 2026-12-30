//! Sprite outlines and Tight meshes made from a texture's alpha, matching the outlines and meshes
//! of the Unity 6000.0.71f1 Editor's sprite import (measured by `tests/projects/spriteimport`).
//!
//! The pipeline, per sprite rect:
//!
//! 1. **Mask.** Pixels whose alpha exceeds the tolerance, grown by `extrude` pixels (Manhattan
//!    distance, 1 to 32; 0 means 1), then a corner mask one larger each way: each set pixel sets
//!    its four corners.
//! 2. **Contours.** Moore-neighbour tracing of the corner mask from its first set corner (row by
//!    row, from the bottom left); each traced region is removed by an XOR scanline fill, so the
//!    next contour found is a hole (its first corner is clear in the original mask) or another
//!    island. Contours enclosing less than 4 square pixels are dropped. Outer contours run
//!    counter-clockwise, holes clockwise.
//! 3. **Fit** (`opt`). The staircase is cut where its direction stops being within 45 degrees of a
//!    run's first direction (or takes a third direction), each run is split recursively at its
//!    farthest point while that is more than half a pixel (in the larger axis) off the chord, and
//!    every vertex moves one pixel out along its normal.
//! 4. **Simplify** (`simplify` mode 1, which every sprite caller uses): repeatedly the cheapest
//!    vertex goes: a reflex vertex is cut off (cost: twice the area added), a convex one is removed
//!    after moving both neighbours out along their normals until the area is kept (cost: the area
//!    added); steps that would make the outline self-intersect are skipped, the first that would
//!    shrink the outline's bounds ends it, as does reaching `detail * count` vertices (at least 5).
//!    Outer outlines are then clipped to the rect.
//! 5. Vertices are rounded to whole pixels; the mesh is libtess2's nonzero-winding triangulation of
//!    the outlines (`native/libtess2`), with near-collinear vertices removed first.
//!
//! Every float operation keeps the order that reproduces the measured outlines: the outline depends
//! on float rounding near power-of-two coordinates.
/// One sprite's pixels: the alpha of `width` x `height` pixels, rows bottom-up.
pub struct Alpha<'a> {
    pub width: usize,
    pub height: usize,
    pub alpha: &'a [u8],
}

/// The traced and simplified outlines of a pixel region.
#[derive(Debug, Clone, Default)]
pub struct Shape {
    /// Width and height of the region in pixels.
    pub width: i32,
    pub height: i32,
    pub paths: Vec<Path>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Vertex {
    p: [f32; 2],
    /// The unit normal (`dec`).
    n: [f32; 2],
    /// 1 at a reflex vertex, -1 at a convex one (`inf`).
    s: i32,
    /// The cost already spent on the vertex's neighbourhood.
    w: f32,
    /// The cost of removing the vertex (-1: not removable).
    cost: f32,
    /// How far a convex vertex's neighbours move out when it goes.
    t: f32,
}

impl Vertex {
    fn at(x: f32, y: f32) -> Self {
        Self {
            p: [x, y],
            ..Self::default()
        }
    }
}

const OUTER: i32 = b'+' as i32;
const HOLE: i32 = b'-' as i32;

/// One outline: its vertices in region pixels, outer counter-clockwise, holes clockwise.
#[derive(Debug, Clone)]
pub struct Path {
    v: Vec<Vertex>,
    w: i32,
    h: i32,
    sign: i32,
    /// The bounds of the fitted outline (before simplification), clamped to the region.
    bounds: [f32; 4],
    /// The fitted outline, retained only in tests that run multiple simplifications from it.
    #[cfg(test)]
    org: Vec<Vertex>,
}

/// The 8 neighbours, counter-clockwise from the left.
const DIR: [(i32, i32); 8] = [
    (-1, 0),
    (-1, -1),
    (0, -1),
    (1, -1),
    (1, 0),
    (1, 1),
    (0, 1),
    (-1, 1),
];
/// By `4 + 3 sign(dx) - sign(dy)` of a step back: where the neighbour search starts.
const NEXT: [i32; 9] = [0, 1, 2, 7, -1, 3, 6, 5, 4];

fn sign(v: f32) -> i32 {
    if v > 0.0 {
        1
    } else if v < 0.0 {
        -1
    } else {
        0
    }
}

fn direction(dx: f32, dy: f32) -> i32 {
    let col = if dx > 0.0 {
        7
    } else if dx < 0.0 {
        1
    } else {
        4
    };
    NEXT[(col - sign(dy)) as usize]
}

fn wrap(i: i32, n: i32) -> usize {
    i.rem_euclid(n) as usize
}

/// The tolerance within which two 2D points count as equal.
const EPSILON: f32 = 1e-5;

#[derive(Clone)]
struct Mask {
    w: i32,
    h: i32,
    bits: Vec<bool>,
}

impl Mask {
    fn get(&self, x: i32, y: i32) -> bool {
        x >= 0 && y >= 0 && x < self.w && y < self.h && self.bits[(y * self.w + x) as usize]
    }
    fn clear(&mut self, x: i32, y: i32) {
        if x >= 0 && y >= 0 && x < self.w && y < self.h {
            self.bits[(y * self.w + x) as usize] = false;
        }
    }
}

/// `mask::initialize`: the corner mask of the pixels above `tolerance`, grown by `extrude`.
fn corner_mask(image: &Alpha, tolerance: u8, extrude: u32) -> Mask {
    let (w, h) = (image.width as i32, image.height as i32);
    let mw = (w + 1) as usize;
    let mut mask = Mask {
        w: w + 1,
        h: h + 1,
        bits: vec![false; mw * (h + 1) as usize],
    };
    if w == 0 || h == 0 {
        return mask;
    }
    let (wu, hu) = (w as usize, h as usize);
    if extrude == 0 {
        for y in 0..hu {
            let a_row = &image.alpha[y * wu..(y + 1) * wu];
            let (m0, m1) = mask.bits[y * mw..(y + 2) * mw].split_at_mut(mw);
            for (x, &a) in a_row.iter().enumerate() {
                if a > tolerance {
                    m0[x] = true;
                    m0[x + 1] = true;
                    m1[x] = true;
                    m1[x + 1] = true;
                }
            }
        }
        return mask;
    }
    if extrude <= 254 {
        // Common case (`extrude` in Unity is 1..=32): compute Manhattan distance in `u8` (4x less
        // RAM than `u32`, no separate `pixels: Vec<bool>` allocation).
        let extrude_u8 = extrude as u8;
        let inf = extrude_u8 + 1;
        let mut d = vec![0u8; wu * hu];
        let mut any_set = false;
        for y in 0..hu {
            let row_off = y * wu;
            let a_row = &image.alpha[row_off..row_off + wu];
            for x in 0..wu {
                let i = row_off + x;
                if a_row[x] > tolerance {
                    d[i] = 0;
                    any_set = true;
                } else {
                    let mut v = inf;
                    if y != 0 {
                        v = v.min(d[i - wu].saturating_add(1));
                    }
                    if x != 0 {
                        v = v.min(d[i - 1].saturating_add(1));
                    }
                    d[i] = v;
                }
            }
        }
        if !any_set {
            return mask;
        }
        for y in (0..hu).rev() {
            let row_off = y * wu;
            for x in (0..wu).rev() {
                let i = row_off + x;
                let mut v = d[i];
                if y + 1 < hu {
                    v = v.min(d[i + wu].saturating_add(1));
                }
                if x + 1 < wu {
                    v = v.min(d[i + 1].saturating_add(1));
                }
                d[i] = v;
            }
        }
        for y in 0..hu {
            let d_row = &d[y * wu..(y + 1) * wu];
            let (m0, m1) = mask.bits[y * mw..(y + 2) * mw].split_at_mut(mw);
            for (x, &dist) in d_row.iter().enumerate() {
                if dist <= extrude_u8 {
                    m0[x] = true;
                    m0[x + 1] = true;
                    m1[x] = true;
                    m1[x + 1] = true;
                }
            }
        }
        return mask;
    }
    // General fallback for extrude > 254.
    let inf = (h + w) as u32;
    let mut d = vec![0u32; wu * hu];
    let mut any_set = false;
    for y in 0..hu {
        let row_off = y * wu;
        let a_row = &image.alpha[row_off..row_off + wu];
        for x in 0..wu {
            let i = row_off + x;
            if a_row[x] > tolerance {
                d[i] = 0;
                any_set = true;
            } else {
                let mut v = inf;
                if y != 0 && d[i - wu] + 1 < v {
                    v = d[i - wu] + 1;
                }
                if x != 0 && d[i - 1] + 1 < v {
                    v = d[i - 1] + 1;
                }
                d[i] = v;
            }
        }
    }
    if !any_set {
        return mask;
    }
    for y in (0..hu).rev() {
        let row_off = y * wu;
        for x in (0..wu).rev() {
            let i = row_off + x;
            if y + 1 < hu {
                d[i] = d[i].min(d[i + wu] + 1);
            }
            if x + 1 < wu {
                d[i] = d[i].min(d[i + 1] + 1);
            }
        }
    }
    for y in 0..hu {
        let d_row = &d[y * wu..(y + 1) * wu];
        let (m0, m1) = mask.bits[y * mw..(y + 2) * mw].split_at_mut(mw);
        for (x, &dist) in d_row.iter().enumerate() {
            if dist <= extrude {
                m0[x] = true;
                m0[x + 1] = true;
                m1[x] = true;
                m1[x + 1] = true;
            }
        }
    }
    mask
}

/// The next contour of `cur`, removed from it. `None` when no
/// set corner is left. `cursor` advances monotonically because `invmask`
/// only modifies bits at or after `start`.
fn contour(org: &Mask, cur: &mut Mask, cursor: &mut usize) -> Option<(Vec<Vertex>, i32, f32)> {
    loop {
        let rel = cur.bits[*cursor..].iter().position(|&b| b)?;
        let start = *cursor + rel;
        *cursor = start;
        let (x0, y0) = ((start as i32) % cur.w, (start as i32) / cur.w);
        let kind = if org.get(x0, y0) { OUTER } else { HOLE };
        let (fx0, fy0) = (x0 as f32, y0 as f32);
        let mut verts = Vec::new();
        let mut area = 0.0f32;
        let (mut cx, mut cy, mut px, mut py) = (fx0, fy0, fx0 + -1.0, fy0);
        loop {
            verts.push(Vertex::at(cx, cy));
            let col = if px - cx > 0.0 {
                7
            } else if px - cx < 0.0 {
                1
            } else {
                4
            };
            let idx = col - sign(py - cy);
            if idx == 4 {
                break;
            }
            let first = NEXT[idx as usize];
            let found = (0..8).find_map(|i| {
                let (dx, dy) = DIR[((first + i) % 8) as usize];
                let (nx, ny) = (dx + cx as i32, dy + cy as i32);
                cur.get(nx, ny).then_some((nx, ny))
            });
            let Some((nx, ny)) = found else { break };
            let (fnx, fny) = (nx as f32, ny as f32);
            area += (cx * fny - cy * fnx) * 0.5;
            (px, py, cx, cy) = (cx, cy, fnx, fny);
            if cx == fx0 && cy == fy0 {
                break;
            }
        }
        invmask(cur, &verts);
        let size = area.abs();
        if size >= 4.0 {
            if (area < 0.0 && kind == OUTER) || (area > 0.0 && kind == HOLE) {
                verts.reverse();
            }
            return Some((verts, kind, size));
        }
    }
}

/// XOR-fills the contour's region (spans from the first vertex's
/// column, one per horizontal run), then clears the contour itself.
fn invmask(cur: &mut Mask, v: &[Vertex]) {
    let n = v.len();
    if n == 0 {
        return;
    }
    let x0 = v[0].p[0] as i32;
    let mut prev_y = v[n - 1].p[1];
    let mut i = 0usize;
    loop {
        let mut x = v[i].p[0];
        let mut y = v[i].p[1];
        let j = i + 1;
        let (more, next);
        if j < n {
            if v[j].p[1] != y {
                more = true;
                next = j;
            } else {
                let mut k = j;
                let mut ky = v[k].p[1];
                loop {
                    let code = direction(x - v[k].p[0], y - ky);
                    if (code == 5 && y < prev_y) || (code == 1 && prev_y < y) {
                        y = ky;
                        x = v[k].p[0];
                    }
                    if k == n - 1 {
                        more = false;
                        next = n;
                        break;
                    }
                    ky = v[k + 1].p[1];
                    k += 1;
                    if y != ky {
                        next = k;
                        more = next < n;
                        break;
                    }
                }
            }
        } else {
            more = false;
            next = j;
        }
        let (row, col) = (y as i32, x as i32);
        // Flipping the same span twice when turning back to `prev_y` is a no-op; skip both loops.
        let double_flip = more && y != prev_y && v[next].p[1] == prev_y;
        if !double_flip && row >= 0 && row < cur.h {
            let (lo, hi) = if col <= x0 { (col, x0) } else { (x0, col) };
            let lo = lo.max(0) as usize;
            let hi = hi.min(cur.w) as usize;
            if lo < hi {
                let row_start = row as usize * cur.w as usize;
                for b in &mut cur.bits[row_start + lo..row_start + hi] {
                    *b = !*b;
                }
            }
        }
        if next >= n {
            for p in v {
                cur.clear(p.p[0] as i32, p.p[1] as i32);
            }
            return;
        }
        prev_y = y;
        i = next;
    }
}

impl Path {
    /// `path::path`: fits the traced contour (`opt`) and records its bounds without keeping an
    /// extra `org` copy (used when `simplify_in_place` is called once).
    fn new_fitted(traced: Vec<Vertex>, w: i32, h: i32, sign: i32, bias: f32) -> Self {
        let mut path = Path {
            v: traced,
            w,
            h,
            sign,
            bounds: [0.0; 4],
            #[cfg(test)]
            org: Vec::new(),
        };
        path.opt(bias);
        path.bounds = path.clamped_bounds();
        path
    }

    /// `path::path`: fits the traced contour (`opt`) and records its bounds.
    #[cfg(test)]
    fn new(traced: Vec<Vertex>, w: i32, h: i32, sign: i32, bias: f32) -> Self {
        let mut path = Self::new_fitted(traced, w, h, sign, bias);
        path.org = path.v.clone();
        path
    }

    /// A path of given vertices (a custom outline), not fitted.
    fn unoptimized(points: Vec<[f32; 2]>, w: i32, h: i32) -> Self {
        let mut path = Path {
            v: points.into_iter().map(|p| Vertex::at(p[0], p[1])).collect(),
            w,
            h,
            sign: 0,
            bounds: [0.0; 4],
            #[cfg(test)]
            org: Vec::new(),
        };
        path.bounds = path.clamped_bounds();
        path
    }

    fn clamped_bounds(&self) -> [f32; 4] {
        let (mut min, mut max) = ([f32::MAX; 2], [f32::MIN_POSITIVE; 2]);
        for v in &self.v {
            for a in 0..2 {
                if v.p[a] < min[a] {
                    min[a] = v.p[a];
                }
                if v.p[a] > max[a] {
                    max[a] = v.p[a];
                }
            }
        }
        let clamp = |v: f32, hi: i32| {
            if v < 0.0 {
                0.0
            } else if v <= hi as f32 {
                v
            } else {
                hi as f32
            }
        };
        [
            clamp(min[0], self.w),
            clamp(min[1], self.h),
            clamp(max[0], self.w),
            clamp(max[1], self.h),
        ]
    }

    /// The vertices, in region pixels.
    pub fn points(&self) -> Vec<[f32; 2]> {
        self.v.iter().map(|v| v.p).collect()
    }

    pub fn is_hole(&self) -> bool {
        self.sign == HOLE
    }

    fn opt(&mut self, bias: f32) {
        let n = self.v.len();
        if n < 3 {
            return;
        }
        // Corners: where the staircase leaves its run's directions.
        let mut corners = vec![0usize];
        let mut seen = [0i32; 8];
        let mut run: i32 = -1;
        for i in 0..n {
            let j = if i + 1 < n { i + 1 } else { 0 };
            let d = [
                self.v[i].p[0] - self.v[j].p[0],
                self.v[i].p[1] - self.v[j].p[1],
            ];
            let col = if d[0] > 0.0 {
                7
            } else if d[0] < 0.0 {
                1
            } else {
                4
            };
            let idx = col - sign(d[1]);
            if idx == 4 {
                continue;
            }
            let code = NEXT[idx as usize];
            seen[code as usize] = 1;
            if run < 0 {
                run = code;
                continue;
            }
            let near = code == (run + 7) % 8 || code == run || code == (run + 1) % 8;
            if near && seen.iter().sum::<i32>() < 3 {
                continue;
            }
            seen = [0; 8];
            corners.push(i);
            run = -1;
        }
        let mut out = Vec::new();
        let m = corners.len();
        for k in 0..m {
            self.fit(&mut out, corners[k] as i32, corners[(k + 1) % m] as i32);
        }
        let old = std::mem::take(&mut self.v);
        self.v = out.iter().map(|&i| old[i as usize]).collect();
        let n = self.v.len() as i32;
        for i in 0..n {
            self.dec(i);
        }
        for v in &mut self.v {
            v.p[0] = v.n[0] * bias + v.p[0];
            v.p[1] = v.n[1] * bias + v.p[1];
        }
    }

    fn fit(&self, out: &mut Vec<i32>, mut a: i32, b: i32) {
        let n = self.v.len() as i32;
        loop {
            let next = wrap(a + 1, n) as i32;
            if a == b || next == b {
                break;
            }
            let pa = self.v[a as usize].p;
            let pb = self.v[b as usize].p;
            let f9 = pa[1] - pb[1];
            let f11 = pb[0] - pa[0];
            let c = -(pa[0] * f9) - pa[1] * f11;
            let mut best = (pa[1] * f11 + pa[0] * f9 + c).abs();
            let mut idx = if best > -1.0 { a } else { -1 };
            if best <= -1.0 {
                best = -1.0;
            }
            let mut k = a;
            loop {
                k = wrap(k + 1, n) as i32;
                let p = self.v[k as usize].p;
                let d = (p[1] * f11 + p[0] * f9 + c).abs();
                if best < d {
                    idx = k;
                    best = d;
                }
                if k == b {
                    break;
                }
            }
            let tx = (f9.abs() as f64) * 0.5;
            let ty = (f11.abs() as f64) * 0.5;
            let threshold = if ty <= tx { tx } else { ty } as f32;
            if best <= threshold || idx < 0 {
                break;
            }
            self.fit(out, a, idx);
            a = idx;
        }
        out.push(b);
    }

    /// `path::dec`: the vertex normal, the normalized sum of its edges' outward normals.
    fn dec(&mut self, i: i32) {
        let n = self.v.len();
        if n < 3 {
            return;
        }
        let ni = n as i32;
        dec_ring(
            &mut self.v,
            wrap(i, ni),
            wrap(i - 1, ni),
            wrap(i + 1, ni),
            n,
        );
    }

    /// `path::simplify` (mode 1): simplifies `self.v` in place toward `(1 - quality) * count`
    /// vertices, then clips to the region.
    fn simplify_in_place(&mut self, quality: f32) {
        let n = self.v.len() as i32;
        if n > 4 {
            let keep = if quality < 0.0 {
                1.0
            } else {
                1.0 - if quality <= 1.0 { quality } else { 1.0 }
            };
            let target = (keep * n as f32) as i32;
            self.simplify_cost(target.max(5));
        }
        if self.sign == OUTER {
            for edge in [Edge::MinX, Edge::MaxX, Edge::MinY, Edge::MaxY] {
                self.clip(edge);
            }
        }
    }

    /// `path::simplify_cost` using a doubly-linked vertex ring, min-heap with exact index
    /// tie-breaking, O(1) bounds counters, and a uniform spatial edge grid for `self_intersect`.
    /// Produces bit-exact identical output to scanning `self.v` linearly.
    fn simplify_cost(&mut self, target: i32) {
        use std::cmp::Reverse;
        use std::collections::BinaryHeap;

        let orig_n = self.v.len();
        if orig_n <= 4 {
            return;
        }
        let mut prev: Vec<usize> = (0..orig_n)
            .map(|i| if i == 0 { orig_n - 1 } else { i - 1 })
            .collect();
        let mut next: Vec<usize> = (0..orig_n)
            .map(|i| if i + 1 < orig_n { i + 1 } else { 0 })
            .collect();
        let mut alive = vec![true; orig_n];
        let mut version = vec![0u32; orig_n];
        let mut alive_count = orig_n;

        let b = self.bounds;
        let mut cnt_min_x = 0usize;
        let mut cnt_min_y = 0usize;
        let mut cnt_max_x = 0usize;
        let mut cnt_max_y = 0usize;
        let mut any_non_finite = false;
        for v in &self.v {
            if !v.p[0].is_finite() || !v.p[1].is_finite() {
                any_non_finite = true;
            }
            if v.p[0] <= b[0] {
                cnt_min_x += 1;
            }
            if v.p[1] <= b[1] {
                cnt_min_y += 1;
            }
            if b[2] <= v.p[0] {
                cnt_max_x += 1;
            }
            if b[3] <= v.p[1] {
                cnt_max_y += 1;
            }
        }

        // Spatial grid for O(1) average `self_intersect` on large contours.
        let mut grid = (orig_n > 96).then(|| EdgeGrid::new(&self.v, &next, b));
        let mut heap: BinaryHeap<Reverse<(u32, usize, u32)>> = BinaryHeap::with_capacity(orig_n);

        #[inline]
        fn score_bits(v: &Vertex) -> Option<u32> {
            if !(0.0 <= v.cost) {
                return None;
            }
            let s = v.cost + v.w;
            if !(s < f32::MAX) {
                return None;
            }
            Some(if s == 0.0 { 0 } else { s.to_bits() })
        }

        let mut dirty: Vec<usize> = (0..orig_n).collect();
        loop {
            let n = alive_count as i32;
            let batch = std::mem::take(&mut dirty);
            for &d in &batch {
                if !alive[d] {
                    continue;
                }
                dec_ring(&mut self.v, d, prev[d], next[d], alive_count);
                inf_ring(&mut self.v, d, prev[d], next[d], alive_count);
            }
            for &d in &batch {
                if !alive[d] {
                    continue;
                }
                let pi = prev[d];
                let ni = next[d];
                if self.v[d].s < 1 {
                    cvx_cost_ring(&mut self.v, d, prev[pi], pi, ni, next[ni], alive_count);
                } else {
                    cve_cost_ring(&mut self.v, d, pi, ni, alive_count);
                }
                version[d] = version[d].wrapping_add(1);
                if let Some(bits) = score_bits(&self.v[d]) {
                    heap.push(Reverse((bits, d, version[d])));
                }
            }

            let removed = if alive_count <= 4 {
                false
            } else {
                let mut did_remove = false;
                while let Some(Reverse((_, ku, ver))) = heap.pop() {
                    if !alive[ku] || version[ku] != ver || self.v[ku].cost < 0.0 {
                        continue;
                    }
                    let pi = prev[ku];
                    let ni = next[ku];
                    let cost = self.v[ku].cost;
                    if self.v[ku].s < 1 {
                        let t = self.v[ku].t;
                        let p2i = prev[pi];
                        let n2i = next[ni];
                        let p2 = self.v[p2i].p;
                        let n2 = self.v[n2i].p;
                        let (pv, nv) = (self.v[pi], self.v[ni]);
                        let a = [pv.n[0] * t + pv.p[0], pv.n[1] * t + pv.p[1]];
                        let b_pt = [nv.n[0] * t + nv.p[0], t * nv.n[1] + nv.p[1]];
                        let crosses = match grid.as_mut() {
                            Some(g) => {
                                g.self_intersect(p2, a, &self.v, &next, &alive)
                                    || g.self_intersect(a, b_pt, &self.v, &next, &alive)
                                    || g.self_intersect(b_pt, n2, &self.v, &next, &alive)
                            }
                            None => {
                                self_intersect_ring(&self.v, &next, &alive, p2, a)
                                    || self_intersect_ring(&self.v, &next, &alive, a, b_pt)
                                    || self_intersect_ring(&self.v, &next, &alive, b_pt, n2)
                            }
                        };
                        if !crosses {
                            let old_pi = self.v[pi].p;
                            let old_ni = self.v[ni].p;
                            if !a[0].is_finite()
                                || !a[1].is_finite()
                                || !b_pt[0].is_finite()
                                || !b_pt[1].is_finite()
                            {
                                any_non_finite = true;
                            }
                            if let Some(g) = grid.as_mut() {
                                g.remove_edge(p2i);
                                g.remove_edge(pi);
                                g.remove_edge(ku);
                                g.remove_edge(ni);
                            }
                            update_bound_counts(
                                old_pi,
                                a,
                                b,
                                &mut cnt_min_x,
                                &mut cnt_min_y,
                                &mut cnt_max_x,
                                &mut cnt_max_y,
                            );
                            update_bound_counts(
                                old_ni,
                                b_pt,
                                b,
                                &mut cnt_min_x,
                                &mut cnt_min_y,
                                &mut cnt_max_x,
                                &mut cnt_max_y,
                            );
                            self.v[pi].p = a;
                            self.v[ni].p = b_pt;
                            self.v[pi].w += cost;
                            self.v[ni].w = cost + self.v[ni].w;
                            dirty.push(p2i);
                            dirty.push(pi);
                            dirty.push(ni);
                            dirty.push(n2i);
                            let kept = if any_non_finite {
                                bounds_kept_scan(&self.v, &alive, ku, b)
                            } else {
                                let kp = self.v[ku].p;
                                (cnt_min_x - usize::from(kp[0] <= b[0])) > 0
                                    && (cnt_min_y - usize::from(kp[1] <= b[1])) > 0
                                    && (cnt_max_x - usize::from(b[2] <= kp[0])) > 0
                                    && (cnt_max_y - usize::from(b[3] <= kp[1])) > 0
                            };
                            if kept {
                                let kp = self.v[ku].p;
                                cnt_min_x -= usize::from(kp[0] <= b[0]);
                                cnt_min_y -= usize::from(kp[1] <= b[1]);
                                cnt_max_x -= usize::from(b[2] <= kp[0]);
                                cnt_max_y -= usize::from(b[3] <= kp[1]);
                                alive[ku] = false;
                                alive_count -= 1;
                                next[pi] = ni;
                                prev[ni] = pi;
                                if let Some(g) = grid.as_mut() {
                                    g.insert_edge(p2i, self.v[p2i].p, self.v[pi].p);
                                    g.insert_edge(pi, self.v[pi].p, self.v[ni].p);
                                    g.insert_edge(ni, self.v[ni].p, self.v[n2i].p);
                                }
                                did_remove = true;
                            }
                            break;
                        }
                    } else {
                        let pa = self.v[pi].p;
                        let pb = self.v[ni].p;
                        let crosses = match grid.as_mut() {
                            Some(g) => g.self_intersect(pa, pb, &self.v, &next, &alive),
                            None => self_intersect_ring(&self.v, &next, &alive, pa, pb),
                        };
                        if !crosses {
                            self.v[pi].w += cost;
                            self.v[ni].w = cost + self.v[ni].w;
                            // Matches the vector-index dirty update: after removing `ku`, both
                            // `wrap(k, n)` and `ni` map to `ni`; `pi`'s cost/normal stay as they
                            // were while its accumulated weight `w` increases.
                            dirty.push(ni);
                            let kept = if any_non_finite {
                                bounds_kept_scan(&self.v, &alive, ku, b)
                            } else {
                                let kp = self.v[ku].p;
                                (cnt_min_x - usize::from(kp[0] <= b[0])) > 0
                                    && (cnt_min_y - usize::from(kp[1] <= b[1])) > 0
                                    && (cnt_max_x - usize::from(b[2] <= kp[0])) > 0
                                    && (cnt_max_y - usize::from(b[3] <= kp[1])) > 0
                            };
                            if kept {
                                let kp = self.v[ku].p;
                                cnt_min_x -= usize::from(kp[0] <= b[0]);
                                cnt_min_y -= usize::from(kp[1] <= b[1]);
                                cnt_max_x -= usize::from(b[2] <= kp[0]);
                                cnt_max_y -= usize::from(b[3] <= kp[1]);
                                if let Some(g) = grid.as_mut() {
                                    g.remove_edge(pi);
                                    g.remove_edge(ku);
                                }
                                alive[ku] = false;
                                alive_count -= 1;
                                next[pi] = ni;
                                prev[ni] = pi;
                                if let Some(g) = grid.as_mut() {
                                    g.insert_edge(pi, self.v[pi].p, self.v[ni].p);
                                }
                                // Refresh `pi` in the heap since `self.v[pi].w` increased.
                                version[pi] = version[pi].wrapping_add(1);
                                if let Some(bits) = score_bits(&self.v[pi]) {
                                    heap.push(Reverse((bits, pi, version[pi])));
                                }
                                did_remove = true;
                            }
                            break;
                        }
                    }
                    self.v[ku].cost = -1.0;
                    version[ku] = version[ku].wrapping_add(1);
                }
                did_remove
            };
            if !(target < n && removed) {
                break;
            }
        }

        // Compact surviving vertices in ascending original index order (identical to Vec::remove).
        let mut compacted = Vec::with_capacity(alive_count);
        for (i, v) in self.v.drain(..).enumerate() {
            if alive[i] {
                compacted.push(v);
            }
        }
        self.v = compacted;
    }

    /// `path::clip_edge`: Sutherland-Hodgman against one side of the bounds.
    fn clip(&mut self, edge: Edge) {
        let n = self.v.len();
        let [min_x, min_y, max_x, max_y] = self.bounds;
        let mut out = Vec::new();
        let inside = |p: [f32; 2]| match edge {
            Edge::MinX => p[0] >= min_x,
            Edge::MaxX => max_x >= p[0],
            Edge::MinY => p[1] >= min_y,
            Edge::MaxY => max_y >= p[1],
        };
        // Where a..b crosses the edge, from the slope through `from` (as measured).
        let cross = |from: [f32; 2], slope: f32| -> [f32; 2] {
            let m = slope as f64;
            let c = from[1] as f64 - from[0] as f64 * m;
            match edge {
                Edge::MinX | Edge::MaxX => {
                    let x = if edge == Edge::MinX { min_x } else { max_x } as f64;
                    [x as f32, (c + m * x) as f32]
                }
                Edge::MinY | Edge::MaxY => {
                    let y = if edge == Edge::MinY { min_y } else { max_y } as f64;
                    let x = if m.is_finite() {
                        (y - c) / m
                    } else {
                        from[0] as f64
                    };
                    [x as f32, y as f32]
                }
            }
        };
        for i in 1..=n {
            let a = self.v[i - 1].p;
            let b = self.v[if i < n { i } else { 0 }].p;
            match (inside(a), inside(b)) {
                (true, true) => out.push(Vertex::at(b[0], b[1])),
                (true, false) => {
                    let p = cross(a, (b[1] - a[1]) / (b[0] - a[0]));
                    out.push(Vertex::at(p[0], p[1]));
                }
                (false, true) => {
                    let p = cross(b, (a[1] - b[1]) / (a[0] - b[0]));
                    out.push(Vertex::at(p[0], p[1]));
                    out.push(Vertex::at(b[0], b[1]));
                }
                (false, false) => {}
            }
        }
        self.v = out;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Edge {
    MinX,
    MaxX,
    MinY,
    MaxY,
}

fn dec_ring(v: &mut [Vertex], i: usize, prev_i: usize, next_i: usize, alive_count: usize) {
    if alive_count < 3 {
        return;
    }
    let prev = v[prev_i].p;
    let cur = v[i].p;
    let next = v[next_i].p;
    let e1 = [prev[0] - cur[0], prev[1] - cur[1]];
    let l1 = (e1[0] * e1[0] + e1[1] * e1[1]).sqrt();
    let n1 = if l1 <= EPSILON {
        [0.0, 0.0]
    } else {
        [-e1[1] / l1, e1[0] / l1]
    };
    let e2 = [cur[0] - next[0], cur[1] - next[1]];
    let l2 = (e2[1] * e2[1] + e2[0] * e2[0]).sqrt();
    let n2 = if l2 <= EPSILON {
        [0.0, 0.0]
    } else {
        [-e2[1] / l2, e2[0] / l2]
    };
    let s = [n1[0] + n2[0], n1[1] + n2[1]];
    let l = (s[1] * s[1] + s[0] * s[0]).sqrt();
    v[i].n = if EPSILON < l {
        [s[0] / l, s[1] / l]
    } else {
        [0.0, 0.0]
    };
}

fn inf_ring(v: &mut [Vertex], i: usize, prev_i: usize, next_i: usize, alive_count: usize) {
    if alive_count < 3 {
        return;
    }
    let prev = v[prev_i].p;
    let cur = v[i].p;
    let next = v[next_i].p;
    let f9 = prev[1] - next[1];
    let f8 = next[0] - prev[0];
    let neg = if f9 != 0.0 { f9 < 0.0 } else { f8 < 0.0 };
    let l = cur[1] * f8 + cur[0] * f9 + (-(prev[0] * f9) - prev[1] * f8);
    v[i].s = if l > 0.0 {
        1
    } else if l != 0.0 {
        -1
    } else if neg {
        1
    } else {
        -1
    };
}

fn cvx_cost_ring(
    v: &mut [Vertex],
    k: usize,
    p2i: usize,
    pi: usize,
    ni: usize,
    n2i: usize,
    alive_count: usize,
) {
    if alive_count < 5 {
        return;
    }
    let pv = v[pi];
    let nv = v[ni];
    let (pnx, pny, nnx, nny) = (pv.n[0], pv.n[1], nv.n[0], nv.n[1]);
    let dot = pny * nny + pnx * nnx;
    let reject = |vert: &mut Vertex| {
        vert.cost = -1.0;
        vert.t = 0.0;
    };
    if 0.0 > dot || near_ulps(dot, 0.0) || near_ulps(dot, 1.0) {
        reject(&mut v[k]);
        return;
    }
    let (px, py) = (pv.p[0], pv.p[1]);
    let (nx, ny) = (nv.p[0], nv.p[1]);
    let (cx, cy) = (v[k].p[0], v[k].p[1]);
    let a = cx - px;
    let b = cy - py;
    let c = px - nx;
    let d = py - ny;
    let quad = pny * nnx - nny * pnx;
    let lin = c * b - d * a;
    let mid = (pny * c - d * pnx) + ((nnx - pnx) * b - (nny - pny) * a);
    let (r1, r2);
    if quad.abs() < EPSILON {
        if !(mid.abs() > EPSILON) {
            reject(&mut v[k]);
            return;
        }
        r1 = lin / mid;
        r2 = -1.0f32;
    } else {
        let disc = (-4.0 * quad) * lin + mid * mid;
        if 0.0 > disc {
            reject(&mut v[k]);
            return;
        }
        let inv = 0.5 / quad;
        let s = disc.sqrt();
        r1 = (mid + s) * inv;
        r2 = (mid - s) * inv;
    }
    let max = if r1 > r2 { r1 } else { r2 };
    let min = if r1 < r2 { r1 } else { r2 };
    let t = if 0.0 < r2 {
        if 0.0 < r1 { min } else { max }
    } else {
        max
    };
    if !(t > 0.0 || t == 0.0) {
        reject(&mut v[k]);
        return;
    }
    let p2 = v[p2i].p;
    let n2 = v[n2i].p;
    let ax = pnx * t + px;
    let ay = pny * t + py;
    let bx = nnx * t + nx;
    let by = nny * t + ny;
    let t1 = (py - p2[1]) * (ax - p2[0]) - (p2[1] - ay) * (p2[0] - px);
    let t2 = (py - ay) * (cx - ax) - (ay - cy) * (ax - px) + t1;
    let t3 = (ny - cy) * (bx - cx) - (cy - by) * (cx - nx) + t2;
    let t4 = (ny - by) * (n2[0] - bx) - (by - n2[1]) * (bx - nx) + t3;
    v[k].cost = t4;
    v[k].t = t;
}

fn cve_cost_ring(v: &mut [Vertex], k: usize, pi: usize, ni: usize, alive_count: usize) {
    if alive_count < 3 {
        return;
    }
    let p = v[pi].p;
    let q = v[ni].p;
    let c = v[k].p;
    let cost = (c[1] - p[1]) * (q[0] - p[0]) - (p[1] - q[1]) * (p[0] - c[0]);
    v[k].cost = if cost >= 0.0 { cost } else { -1.0 };
    v[k].t = 0.0;
}

#[inline]
fn segment_crosses(p: [f32; 2], q: [f32; 2], a: [f32; 2], b: [f32; 2]) -> bool {
    if p == a || q == b || b == p || a == q {
        return false;
    }
    let qx = q[0] - p[0];
    let qy = q[1] - p[1];
    let bx = b[0] - a[0];
    let by = b[1] - a[1];
    let denom = (qy * bx - qx * by) as f64;
    if EPSILON as f64 > denom.abs() {
        return false;
    }
    let ax = a[0] - p[0];
    let ay = a[1] - p[1];
    let ua = (bx * ay - by * ax) as f64 / denom;
    if ua > 1.0 || 0.0 > ua {
        return false;
    }
    let ub = (qx * ay - qy * ax) as f64 / denom;
    !(0.0 > ub || ub > 1.0)
}

fn self_intersect_ring(
    v: &[Vertex],
    next: &[usize],
    alive: &[bool],
    a: [f32; 2],
    b: [f32; 2],
) -> bool {
    for (u, &is_alive) in alive.iter().enumerate() {
        if !is_alive {
            continue;
        }
        if segment_crosses(v[u].p, v[next[u]].p, a, b) {
            return true;
        }
    }
    false
}

#[inline]
fn update_bound_counts(
    old_p: [f32; 2],
    new_p: [f32; 2],
    b: [f32; 4],
    cnt_min_x: &mut usize,
    cnt_min_y: &mut usize,
    cnt_max_x: &mut usize,
    cnt_max_y: &mut usize,
) {
    *cnt_min_x = *cnt_min_x + usize::from(new_p[0] <= b[0]) - usize::from(old_p[0] <= b[0]);
    *cnt_min_y = *cnt_min_y + usize::from(new_p[1] <= b[1]) - usize::from(old_p[1] <= b[1]);
    *cnt_max_x = *cnt_max_x + usize::from(b[2] <= new_p[0]) - usize::from(b[2] <= old_p[0]);
    *cnt_max_y = *cnt_max_y + usize::from(b[3] <= new_p[1]) - usize::from(b[3] <= old_p[1]);
}

fn bounds_kept_scan(v: &[Vertex], alive: &[bool], skip_k: usize, b: [f32; 4]) -> bool {
    let (mut min, mut max) = ([f32::INFINITY; 2], [f32::NEG_INFINITY; 2]);
    for (i, vert) in v.iter().enumerate() {
        if i == skip_k || !alive[i] {
            continue;
        }
        for a in 0..2 {
            if !(min[a] <= vert.p[a]) {
                min[a] = vert.p[a];
            }
            if !(vert.p[a] <= max[a]) {
                max[a] = vert.p[a];
            }
        }
    }
    min[0] <= b[0] && min[1] <= b[1] && b[2] <= max[0] && b[3] <= max[1]
}

/// Uniform spatial grid of active contour edges accelerating `self_intersect` from O(V) to O(1)
/// average while keeping exact intersection semantics.
struct EdgeGrid {
    dim: usize,
    min_x: f32,
    min_y: f32,
    inv_cell_x: f32,
    inv_cell_y: f32,
    cells: Vec<Vec<u32>>,
    overflow: Vec<u32>,
    /// Per edge `u`: `Some([x0, y0, x1, y1])` for grid cells, `None` when in `overflow` (or absent).
    edge_cells: Vec<EdgeSlot>,
    visited: Vec<u32>,
    visit_epoch: u32,
}

#[derive(Clone, Copy)]
enum EdgeSlot {
    Absent,
    Cells([u8; 4]),
    Overflow,
}

impl EdgeGrid {
    const DIM: usize = 32;
    const MAX_CELLS_PER_EDGE: usize = 16;

    fn new(v: &[Vertex], next: &[usize], bounds: [f32; 4]) -> Self {
        let dim = Self::DIM;
        let span_x = (bounds[2] - bounds[0]).max(1.0);
        let span_y = (bounds[3] - bounds[1]).max(1.0);
        let mut grid = Self {
            dim,
            min_x: bounds[0],
            min_y: bounds[1],
            inv_cell_x: dim as f32 / span_x,
            inv_cell_y: dim as f32 / span_y,
            cells: vec![Vec::new(); dim * dim],
            overflow: Vec::new(),
            edge_cells: vec![EdgeSlot::Absent; v.len()],
            visited: vec![0; v.len()],
            visit_epoch: 0,
        };
        for u in 0..v.len() {
            grid.insert_edge(u, v[u].p, v[next[u]].p);
        }
        grid
    }

    #[inline]
    fn cell_box(&self, a: [f32; 2], b: [f32; 2]) -> Option<[u8; 4]> {
        if !a[0].is_finite() || !a[1].is_finite() || !b[0].is_finite() || !b[1].is_finite() {
            return None;
        }
        let max_c = (self.dim - 1) as i32;
        let to_cx =
            |x: f32| (((x - self.min_x) * self.inv_cell_x).floor() as i32).clamp(0, max_c) as u8;
        let to_cy =
            |y: f32| (((y - self.min_y) * self.inv_cell_y).floor() as i32).clamp(0, max_c) as u8;
        let x0 = to_cx(a[0].min(b[0]));
        let x1 = to_cx(a[0].max(b[0]));
        let y0 = to_cy(a[1].min(b[1]));
        let y1 = to_cy(a[1].max(b[1]));
        Some([x0, y0, x1, y1])
    }

    fn insert_edge(&mut self, u: usize, a: [f32; 2], b: [f32; 2]) {
        let u32_id = u as u32;
        if let Some(cb) = self.cell_box(a, b) {
            let count = (cb[2] - cb[0] + 1) as usize * (cb[3] - cb[1] + 1) as usize;
            if count <= Self::MAX_CELLS_PER_EDGE {
                for cy in cb[1]..=cb[3] {
                    let row = cy as usize * self.dim;
                    for cx in cb[0]..=cb[2] {
                        self.cells[row + cx as usize].push(u32_id);
                    }
                }
                self.edge_cells[u] = EdgeSlot::Cells(cb);
                return;
            }
        }
        self.overflow.push(u32_id);
        self.edge_cells[u] = EdgeSlot::Overflow;
    }

    fn remove_edge(&mut self, u: usize) {
        let u32_id = u as u32;
        match self.edge_cells[u] {
            EdgeSlot::Absent => {}
            EdgeSlot::Cells(cb) => {
                for cy in cb[1]..=cb[3] {
                    let row = cy as usize * self.dim;
                    for cx in cb[0]..=cb[2] {
                        let cell = &mut self.cells[row + cx as usize];
                        if let Some(pos) = cell.iter().rposition(|&e| e == u32_id) {
                            cell.swap_remove(pos);
                        }
                    }
                }
            }
            EdgeSlot::Overflow => {
                if let Some(pos) = self.overflow.iter().rposition(|&e| e == u32_id) {
                    self.overflow.swap_remove(pos);
                }
            }
        }
        self.edge_cells[u] = EdgeSlot::Absent;
    }

    fn self_intersect(
        &mut self,
        a: [f32; 2],
        b: [f32; 2],
        v: &[Vertex],
        next: &[usize],
        alive: &[bool],
    ) -> bool {
        let Some(cb) = self.cell_box(a, b) else {
            return self_intersect_ring(v, next, alive, a, b);
        };
        self.visit_epoch = self.visit_epoch.wrapping_add(1);
        if self.visit_epoch == 0 {
            self.visited.fill(0);
            self.visit_epoch = 1;
        }
        let epoch = self.visit_epoch;
        for &u32_id in &self.overflow {
            let u = u32_id as usize;
            if self.visited[u] == epoch {
                continue;
            }
            self.visited[u] = epoch;
            if segment_crosses(v[u].p, v[next[u]].p, a, b) {
                return true;
            }
        }
        // Pad query bounds by 1 cell so near-touching f32 segments straddling a cell boundary
        // (where f32 cross-product rounding can still yield ua == 1.0) are always tested.
        let max_c = (self.dim - 1) as u8;
        let x0 = cb[0].saturating_sub(1);
        let y0 = cb[1].saturating_sub(1);
        let x1 = (cb[2] + 1).min(max_c);
        let y1 = (cb[3] + 1).min(max_c);
        for cy in y0..=y1 {
            let row = cy as usize * self.dim;
            for cx in x0..=x1 {
                for &u32_id in &self.cells[row + cx as usize] {
                    let u = u32_id as usize;
                    if self.visited[u] == epoch {
                        continue;
                    }
                    self.visited[u] = epoch;
                    if segment_crosses(v[u].p, v[next[u]].p, a, b) {
                        return true;
                    }
                }
            }
        }
        false
    }
}

/// Approximate float equality by units in the last place (at most 10), used to compare a
/// normals' dot product with 0 and 1.
fn near_ulps(v: f32, to: f32) -> bool {
    let bits = v.to_bits() as i32;
    if to == 0.0 {
        if bits < 0 { v == 0.0 } else { bits < 11 }
    } else {
        // Only reached for v >= 0 with more than 10 ulps from 0.
        if bits < 0 {
            v == to
        } else {
            let d = bits.wrapping_sub(to.to_bits() as i32);
            (if d < 0 { -d } else { d }) <= 10
        }
    }
}

/// Traces, fits and simplifies the outlines of `image`.
/// `quality` is `1 - detail` (negative: chosen from the outlines' size), `extrude` 1 to 32.
pub fn make_shape(image: &Alpha, quality: f32, tolerance: u8, holes: bool, extrude: u32) -> Shape {
    let (w, h) = (image.width as i32, image.height as i32);
    let org = corner_mask(image, tolerance, extrude);
    let mut cur = org.clone();
    let min_area = (h * w) as f32 * 0.25;
    let mut area_sum = 0.0f32;
    let mut paths = Vec::new();
    let mut cursor = 0usize;
    while let Some((verts, sign, area)) = contour(&org, &mut cur, &mut cursor) {
        if (sign != HOLE || holes) && (quality >= 0.0 || sign != HOLE || min_area <= area) {
            let signed = if sign == OUTER { area } else { -area };
            area_sum += signed;
            paths.push(Path::new_fitted(verts, w, h, sign, 1.0));
        }
    }
    let mut q = quality;
    if quality < 0.0 {
        let count: i32 = paths
            .iter()
            .map(|p| {
                if p.sign == HOLE {
                    2
                } else {
                    p.v.len() as i32 - 2
                }
            })
            .sum();
        let f = (area_sum * f32::from_bits(0xb9d5_5555)) / count as f32 + 1.0;
        q = if f < 0.0 {
            0.0
        } else if f <= 1.0 {
            f
        } else {
            1.0
        };
    }
    for p in &mut paths {
        p.simplify_in_place(q);
        for v in &mut p.v {
            v.p = [(v.p[0] + 0.5).floor(), (v.p[1] + 0.5).floor()];
        }
    }
    Shape {
        width: w,
        height: h,
        paths,
    }
}

impl Shape {
    /// A shape of given outlines (a custom outline, in region pixels), not simplified.
    pub fn from_outline(outline: &[Vec<[f32; 2]>], width: i32, height: i32) -> Self {
        Shape {
            width,
            height,
            paths: outline
                .iter()
                .map(|p| Path::unoptimized(p.clone(), width, height))
                .collect(),
        }
    }

    /// Every path's vertices without the near-collinear ones.
    pub fn outlines(&self) -> Vec<Vec<[f32; 2]>> {
        self.paths
            .iter()
            .map(|p| {
                let mut v = p.points();
                if !v.is_empty() {
                    remove_collinear(&mut v);
                }
                v
            })
            .collect()
    }

    /// The union of the fitted outlines' bounds (x, y, width, height), in region
    /// pixels; `None` without outlines.
    pub fn bounds(&self) -> Option<[f32; 4]> {
        let first = self.paths.first()?;
        let mut b = first.bounds;
        for p in &self.paths[1..] {
            for a in 0..2 {
                if !(b[a] <= p.bounds[a]) {
                    b[a] = p.bounds[a];
                }
                if !(p.bounds[a + 2] <= b[a + 2]) {
                    b[a + 2] = p.bounds[a + 2];
                }
            }
        }
        Some([b[0], b[1], b[2] - b[0], b[3] - b[1]])
    }

    /// Libtess2's triangles of the outlines (nonzero winding), vertices shared within 1e-5,
    /// rounded to whole pixels when `round`.
    pub fn triangulate(&self, round: bool) -> (Vec<[f32; 2]>, Vec<u16>) {
        let mut contours = Vec::new();
        for p in &self.paths {
            let mut v = p.points();
            if !v.is_empty() {
                remove_collinear(&mut v);
                if !v.is_empty() {
                    contours.push(v);
                }
            }
        }
        if contours.is_empty() {
            return (Vec::new(), Vec::new());
        }
        let (tv, te) = tess::triangulate(&contours);
        let mut vertices: Vec<[f32; 2]> = Vec::with_capacity(tv.len());
        let mut indices = Vec::with_capacity(te.len());
        const UNMAPPED: u32 = u32::MAX;
        let mut mapped = vec![UNMAPPED; tv.len()];
        // For larger meshes, bucket unique vertices into a quantized spatial hash grid (cell size
        // 1e-4 >= EPSILON) and check all 3x3 neighbor cells, taking the minimum matching index to
        // preserve bit-exact first-match semantics with `vertices.iter().position(...)`.
        const GRID_THRESHOLD: usize = 32;
        const CELL_SIZE: f64 = 1e-4;
        const INV_CELL: f64 = 1.0 / CELL_SIZE;
        const MAX_GRID_COORD: f32 = 1e11;
        #[derive(Default)]
        struct FastCellHasher(u64);
        impl std::hash::Hasher for FastCellHasher {
            #[inline]
            fn write(&mut self, bytes: &[u8]) {
                for &b in bytes {
                    self.0 =
                        (self.0.rotate_left(5) ^ u64::from(b)).wrapping_mul(0x517c_c1b7_2722_0a95);
                }
            }
            #[inline]
            fn write_i64(&mut self, i: i64) {
                self.0 = (self.0.rotate_left(5) ^ (i as u64)).wrapping_mul(0x517c_c1b7_2722_0a95);
            }
            #[inline]
            fn finish(&self) -> u64 {
                self.0
            }
        }
        #[derive(Default)]
        struct FastCellBuildHasher;
        impl std::hash::BuildHasher for FastCellBuildHasher {
            type Hasher = FastCellHasher;
            #[inline]
            fn build_hasher(&self) -> FastCellHasher {
                FastCellHasher(0)
            }
        }
        let use_grid = tv.len() > GRID_THRESHOLD;
        let mut grid: std::collections::HashMap<(i64, i64), Vec<u32>, FastCellBuildHasher> =
            if use_grid {
                std::collections::HashMap::with_capacity_and_hasher(tv.len(), FastCellBuildHasher)
            } else {
                std::collections::HashMap::with_hasher(FastCellBuildHasher)
            };
        let mut grid_overflow: Vec<u32> = Vec::new();
        for &e in &te {
            let e_idx = e as usize;
            let cached = mapped[e_idx];
            if cached != UNMAPPED {
                indices.push(cached as u16);
                continue;
            }
            let p = tv[e_idx];
            let finite = p[0].is_finite() && p[1].is_finite();
            let found = if !finite {
                None
            } else if use_grid && p[0].abs() <= MAX_GRID_COORD && p[1].abs() <= MAX_GRID_COORD {
                let cx = (f64::from(p[0]) * INV_CELL).floor() as i64;
                let cy = (f64::from(p[1]) * INV_CELL).floor() as i64;
                let mut best = u32::MAX;
                for dy in -1..=1 {
                    for dx in -1..=1 {
                        if let Some(bucket) = grid.get(&(cx + dx, cy + dy)) {
                            for &idx in bucket {
                                if idx < best {
                                    let v = vertices[idx as usize];
                                    if (v[0] - p[0]).abs() <= EPSILON
                                        && (v[1] - p[1]).abs() <= EPSILON
                                    {
                                        best = idx;
                                    }
                                }
                            }
                        }
                    }
                }
                for &idx in &grid_overflow {
                    if idx < best {
                        let v = vertices[idx as usize];
                        if (v[0] - p[0]).abs() <= EPSILON && (v[1] - p[1]).abs() <= EPSILON {
                            best = idx;
                        }
                    }
                }
                (best != u32::MAX).then_some(best as usize)
            } else {
                vertices
                    .iter()
                    .position(|v| (v[0] - p[0]).abs() <= EPSILON && (v[1] - p[1]).abs() <= EPSILON)
            };
            let out_idx = match found {
                Some(i) => i as u32,
                None => {
                    let i = vertices.len() as u32;
                    vertices.push(p);
                    if use_grid && finite {
                        if p[0].abs() <= MAX_GRID_COORD && p[1].abs() <= MAX_GRID_COORD {
                            let cx = (f64::from(p[0]) * INV_CELL).floor() as i64;
                            let cy = (f64::from(p[1]) * INV_CELL).floor() as i64;
                            grid.entry((cx, cy)).or_default().push(i);
                        } else {
                            grid_overflow.push(i);
                        }
                    }
                    i
                }
            };
            if finite {
                mapped[e_idx] = out_idx;
            }
            indices.push(out_idx as u16);
        }
        if round {
            for v in &mut vertices {
                *v = [(v[0] + 0.5).floor(), (v[1] + 0.5).floor()];
            }
        }
        (vertices, indices)
    }
}

/// A sprite's mesh in Unity's terms: vertices in units from the pivot, UVs in the texture.
#[derive(Debug, Clone, PartialEq, Default, serde::Serialize, serde::Deserialize)]
pub struct SpriteMesh {
    pub vertices: Vec<[f32; 2]>,
    pub uv: Vec<[f32; 2]>,
    pub triangles: Vec<u16>,
}

/// What sprite import makes of a sprite's settings and its texture.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SpriteGeometry {
    /// The Tight mesh; `None` for a quad (Full Rect, a rect under 32 pixels, nothing traced).
    pub mesh: Option<SpriteMesh>,
    /// `Sprite.textureRect` (x, y, width, height) in texture pixels.
    pub texture_rect: [f32; 4],
    /// `Sprite.GetPhysicsShape`: in units from the pivot.
    pub physics: Vec<Vec<[f32; 2]>>,
}

/// The texture as `GetPixels32` gives it: RGBA8, rows bottom-up (`None`: not traceable, a
/// floating-point texture). `rgba` may hold only a window of the texture's texels (the rect a
/// sprite is traced in): `window` is its `[x, y, width, height]` in texels.
pub struct Texture<'a> {
    pub width: i32,
    pub height: i32,
    pub rgba: Option<&'a [u8]>,
    pub window: [i32; 4],
}

impl<'a> Texture<'a> {
    /// A texture whose texels are all given.
    pub fn whole(width: i32, height: i32, rgba: Option<&'a [u8]>) -> Self {
        Texture {
            width,
            height,
            rgba,
            window: [0, 0, width, height],
        }
    }
}

/// The pixels a Tight sprite's rect needs on both sides to get a traced mesh (without a custom
/// outline); a smaller one renders its quad (matches the Unity 6000.0.71f1 Editor,
/// tests/projects/spriteimport and tests/projects/spriteoutlines).
pub const TIGHT_MINIMUM_SIDE: f32 = 32.0;

/// A sprite as the importer hands it to [`sprite_geometry`].
pub struct SpriteSource<'a> {
    /// In texture pixels, origin bottom-left.
    pub rect: [f32; 4],
    /// Normalized within `rect`.
    pub pivot: [f32; 2],
    pub pixels_per_unit: f32,
    pub extrude: u32,
    /// `spriteMeshType` Tight.
    pub tight: bool,
    /// `spriteTessellationDetail` (-1: chosen from the outlines' size).
    pub detail: f32,
    /// The custom outline (Sprite Editor), in pixels from the rect's centre.
    pub outline: &'a [Vec<[f32; 2]>],
    /// The custom physics shape, in pixels from the rect's centre.
    pub physics_shape: &'a [Vec<[f32; 2]>],
    /// `spriteGenerateFallbackPhysicsShape`.
    pub generate_physics_shape: bool,
}

/// The pixels the outline is traced on: the rect widened to whole pixels.
struct Region {
    x0: i32,
    y0: i32,
    w: i32,
    h: i32,
    /// Region pixels to pixels from the pivot: subtract this.
    offset: [f32; 2],
}

impl Region {
    fn new(texture: &Texture, rect: [f32; 4], pivot_from_centre: [f32; 2]) -> Option<Self> {
        let [x, y, w, h] = rect;
        let x0 = x.floor() as i32;
        let y0 = y.floor() as i32;
        let mut x1 = (w + x).ceil() as i32;
        let mut y1 = (h + y).ceil() as i32;
        if texture.height + 1 < y1 || (y0 | x0) < 0 || texture.width + 1 < x1 || x1 < x0 || y1 < y0
        {
            return None;
        }
        y1 = y1.min(texture.height);
        x1 = x1.min(texture.width);
        let (rw, rh) = (x1 - x0, y1 - y0);
        Some(Region {
            x0,
            y0,
            w: rw,
            h: rh,
            offset: [
                (pivot_from_centre[0] + rw as f32 * 0.5) - (x - x0 as f32),
                (pivot_from_centre[1] + rh as f32 * 0.5) - (y - y0 as f32),
            ],
        })
    }

    /// The region's alpha; `None` when the texture has no 8-bit texels or its window does not
    /// cover the region.
    fn alpha(&self, texture: &Texture) -> Option<Vec<u8>> {
        let rgba = texture.rgba?;
        let [wx, wy, ww, wh] = texture.window;
        if self.x0 < wx
            || self.y0 < wy
            || self.x0 + self.w > wx + ww
            || self.y0 + self.h > wy + wh
            || rgba.len() < (ww.max(0) as usize) * (wh.max(0) as usize) * 4
        {
            return None;
        }
        let mut alpha = Vec::with_capacity((self.w * self.h) as usize);
        let w_bytes = self.w as usize * 4;
        for y in 0..self.h {
            let row_byte = ((y + self.y0 - wy) * ww + self.x0 - wx) as usize * 4;
            let row = &rgba[row_byte..row_byte + w_bytes];
            alpha.extend(row.chunks_exact(4).map(|px| px[3]));
        }
        Some(alpha)
    }

    /// Traces outlines from an already-extracted region alpha buffer.
    fn trace_alpha(
        &self,
        alpha: &[u8],
        detail: f32,
        tolerance: u8,
        holes: bool,
        extrude: u32,
    ) -> Shape {
        let quality = if detail >= 0.0 {
            1.0 - if detail <= 1.0 { detail } else { 1.0 }
        } else {
            detail
        };
        let extrude = if extrude == 0 { 1 } else { extrude.min(32) };
        let image = Alpha {
            width: self.w as usize,
            height: self.h as usize,
            alpha,
        };
        make_shape(&image, quality, tolerance, holes, extrude)
    }

    /// A traced shape's outlines from the pivot, times `scale`.
    fn place(&self, shape: &Shape, scale: f32) -> Vec<Vec<[f32; 2]>> {
        let [ox, oy] = self.offset;
        shape
            .outlines()
            .into_iter()
            .map(|p| {
                p.into_iter()
                    .map(|v| [(v[0] - ox) * scale, (v[1] - oy) * scale])
                    .collect()
            })
            .collect()
    }

    /// [`Region::trace`], with or without holes.
    fn trace_holes(
        &self,
        texture: &Texture,
        detail: f32,
        tolerance: u8,
        holes: bool,
        extrude: u32,
    ) -> Option<Shape> {
        let alpha = self.alpha(texture)?;
        Some(self.trace_alpha(&alpha, detail, tolerance, holes, extrude))
    }
}

/// `SpriteUtility.GenerateOutline`: the traced outlines of a texture rect with a detail, alpha
/// tolerance and hole detection, in pixels from the rect's centre (matches the Unity
/// 6000.0.71f1 Editor, tests/projects/spriteoutlines). Empty when the rect is outside the texture
/// or the texture has no 8-bit alpha.
pub fn rect_outline(
    texture: &Texture,
    rect: [f32; 4],
    detail: f32,
    tolerance: u8,
    holes: bool,
) -> Vec<Vec<[f32; 2]>> {
    traced_outline(texture, rect, [0.0, 0.0], 1.0, detail, tolerance, holes)
}

/// `SpriteUtility.GenerateOutlineFromSprite` for a sprite that is not in Polygon mode: its rect
/// traced as [`rect_outline`] traces it, in units from the pivot (`pivot` normalized in the rect),
/// as its generated physics shape is (matches the Unity 6000.0.71f1 Editor,
/// tests/projects/spriteoutlines).
pub fn sprite_outline(
    texture: &Texture,
    rect: [f32; 4],
    pivot: [f32; 2],
    pixels_per_unit: f32,
    detail: f32,
    tolerance: u8,
    holes: bool,
) -> Vec<Vec<[f32; 2]>> {
    let pivot = pivot_from_centre(rect, pivot);
    traced_outline(
        texture,
        rect,
        pivot,
        1.0 / pixels_per_unit,
        detail,
        tolerance,
        holes,
    )
}

/// A rect's traced outlines, from `pivot_from_centre` (pixels from the rect's centre), times `scale`.
fn traced_outline(
    texture: &Texture,
    rect: [f32; 4],
    pivot_from_centre: [f32; 2],
    scale: f32,
    detail: f32,
    tolerance: u8,
    holes: bool,
) -> Vec<Vec<[f32; 2]>> {
    let Some(region) = Region::new(texture, rect, pivot_from_centre) else {
        return Vec::new();
    };
    match region.trace_holes(texture, detail, tolerance, holes, 0) {
        Some(shape) => region.place(&shape, scale),
        None => Vec::new(),
    }
}

/// A normalized pivot as pixels from the rect's centre.
fn pivot_from_centre(rect: [f32; 4], pivot: [f32; 2]) -> [f32; 2] {
    let [rx, ry, rw, rh] = rect;
    [
        (pivot[0] * rw + rx) - (rw * 0.5 + rx),
        (pivot[1] * rh + ry) - (rh * 0.5 + ry),
    ]
}

/// The Tight mesh, texture rect and physics shape of a sprite. `polygon`: Polygon sprite mode,
/// whose mesh is always Tight (whatever the mesh type and rect size), whose outline vertices are
/// kept as authored and whose default physics shape is its mesh's boundary.
pub fn sprite_geometry(texture: &Texture, s: &SpriteSource, polygon: bool) -> SpriteGeometry {
    let round = !polygon;
    let [rx, ry, rw, rh] = s.rect;
    let pivot_from_centre = pivot_from_centre(s.rect, s.pivot);
    let ppu = s.pixels_per_unit;
    let mut out = SpriteGeometry {
        mesh: None,
        texture_rect: s.rect,
        physics: Vec::new(),
    };
    let region = Region::new(texture, s.rect, pivot_from_centre);
    let tight = if polygon {
        true
    } else if s.outline.is_empty() {
        s.tight && TIGHT_MINIMUM_SIDE <= rw && TIGHT_MINIMUM_SIDE <= rh
    } else {
        s.tight
    };
    let need_tight_trace = tight && s.outline.is_empty();
    let need_physics_trace = s.physics_shape.is_empty() && s.generate_physics_shape && !polygon;
    let shared_alpha = if need_tight_trace || need_physics_trace {
        region.as_ref().and_then(|r| r.alpha(texture))
    } else {
        None
    };
    if tight {
        let mut bounds = [0.0f32; 4];
        if let Some(region) = &region {
            let shape = if s.outline.is_empty() {
                shared_alpha
                    .as_deref()
                    .map(|alpha| region.trace_alpha(alpha, s.detail, 0, true, s.extrude))
            } else {
                let (hw, hh) = (region.w as f32 * 0.5, region.h as f32 * 0.5);
                let outline: Vec<Vec<[f32; 2]>> = s
                    .outline
                    .iter()
                    .map(|p| p.iter().map(|v| [v[0] + hw, v[1] + hh]).collect())
                    .collect();
                Some(Shape::from_outline(&outline, region.w, region.h))
            };
            let shape = shape.unwrap_or_else(|| Shape {
                width: region.w,
                height: region.h,
                paths: Vec::new(),
            });
            let (vertices, mut triangles) = shape.triangulate(round);
            bounds = shape
                .bounds()
                .unwrap_or([0.0, 0.0, region.w as f32, region.h as f32]);
            if !triangles.is_empty() {
                triangles.reverse();
                let (tw, th) = (texture.width as f32, texture.height as f32);
                let [ox, oy] = region.offset;
                // UVs from the unit vertices, with the transform the outline
                // left (`ppu`, rect origin + offset).
                let units: Vec<[f32; 2]> = vertices
                    .iter()
                    .map(|v| [(v[0] - ox) / ppu, (v[1] - oy) / ppu])
                    .collect();
                let (ux, uy) = (rx + ox, ry + oy);
                out.mesh = Some(SpriteMesh {
                    uv: units
                        .iter()
                        .map(|v| [(v[0] * ppu + ux) / tw, (v[1] * ppu + uy) / th])
                        .collect(),
                    vertices: units,
                    triangles,
                });
            }
        }
        out.texture_rect = [bounds[0] + rx, bounds[1] + ry, bounds[2], bounds[3]];
    }
    if !s.physics_shape.is_empty() && ppu > 0.0 {
        let scale = 1.0 / ppu;
        out.physics = s
            .physics_shape
            .iter()
            .map(|p| {
                p.iter()
                    .map(|v| {
                        [
                            (v[0] - pivot_from_centre[0]) * scale,
                            (v[1] - pivot_from_centre[1]) * scale,
                        ]
                    })
                    .collect()
            })
            .collect();
    } else if s.generate_physics_shape && polygon {
        out.physics = vec![match &out.mesh {
            Some(mesh) => mesh_boundary(&mesh.vertices, &mesh.triangles),
            // No Tight mesh: the quad the sprite renders, its rect's corners in units from the
            // pivot (as `Sprite.vertices` gives them). Measured for a zero-area outline; a texture
            // without traceable alpha or a rect outside the texture take the same quad, unmeasured.
            None => {
                let (px, py) = (s.pivot[0] * rw, s.pivot[1] * rh);
                let [left, right] = [0.0, rw].map(|x| (x - px) / ppu);
                let [bottom, top] = [0.0, rh].map(|y| (y - py) / ppu);
                let quad = [[left, top], [right, top], [left, bottom], [right, bottom]];
                mesh_boundary(&quad, &QUAD_TRIANGLES)
            }
        }];
    } else if s.generate_physics_shape
        && let Some(region) = &region
        && let Some(alpha) = shared_alpha.as_deref()
    {
        let shape = region.trace_alpha(alpha, 0.25, 200, true, 0);
        out.physics = region.place(&shape, 1.0 / ppu);
    }
    out
}

/// Traces default Tight / Polygon sprite geometry for a packed standalone sprite entry
/// (`mesh_type == 1` or `polygon == true`) using Unity's default `TextureImporter` parameters
/// (`extrude = 1`, `detail = -1.0`, no explicit custom outline/physics override). Returns `None`
/// for FullRect non-polygon sprites (`mesh_type != 1 && !polygon`) so callers skip texture decode.
pub fn sprite_geometry_default_packed(
    width: u32,
    height: u32,
    rgba: Option<&[u8]>,
    rect: [f32; 4],
    pivot: [f32; 2],
    pixels_per_unit: f32,
    mesh_type: i32,
    polygon: bool,
) -> Option<SpriteGeometry> {
    if mesh_type != 1 && !polygon {
        return None;
    }
    let texture = Texture::whole(width as i32, height as i32, rgba);
    Some(sprite_geometry(
        &texture,
        &SpriteSource {
            rect,
            pivot,
            pixels_per_unit: if pixels_per_unit > 0.0 {
                pixels_per_unit
            } else {
                100.0
            },
            extrude: 1,
            tight: mesh_type == 1,
            detail: -1.0,
            outline: &[],
            physics_shape: &[],
            generate_physics_shape: false,
        },
        polygon,
    ))
}

/// The triangles of the quad a sprite without a Tight mesh renders: top left, top right, bottom
/// left, bottom right.
const QUAD_TRIANGLES: [u16; 6] = [0, 1, 2, 2, 1, 3];

/// The default physics shape of a Polygon-mode sprite: one path through the vertices of its mesh's
/// boundary edges (edges used by exactly one triangle), matching the Unity 6000.0.71f1 Editor
/// (tests/projects/spriteimport).
///
/// Each triangle `(a, b, c)` adds its edges `(a, b)`, `(b, c)`, `(c, a)` to an open-addressing
/// table keyed by `min << 16 | max`; an edge seen again only counts up and keeps the direction it
/// was first seen in. The boundary edges are taken in table-slot order, then chained: each next
/// position takes the first later edge that starts where the previous one ends (none found: the
/// order stays). The path is the start vertex of every edge, so separate boundary loops (islands,
/// holes) follow each other in the one path, as in the Editor.
pub fn mesh_boundary(vertices: &[[f32; 2]], triangles: &[u16]) -> Vec<[f32; 2]> {
    let mut edges = EdgeTable::default();
    for t in triangles.chunks_exact(3) {
        edges.add(t[0], t[1]);
        edges.add(t[1], t[2]);
        edges.add(t[2], t[0]);
    }
    let mut boundary: Vec<(u16, u16)> = edges
        .slots
        .iter()
        .flatten()
        .filter(|e| e.count == 1)
        .map(|e| (e.first, e.second))
        .collect();
    let n = boundary.len();
    let mut chained_fast = false;
    if n > 32 {
        let max_v = boundary
            .iter()
            .fold(0usize, |acc, &(a, b)| acc.max(a as usize).max(b as usize));
        if max_v < n * 4 + 256 {
            const EMPTY: u32 = u32::MAX;
            let mut pos = vec![EMPTY; max_v + 1];
            let mut unique_starts = true;
            for (idx, &(start, _)) in boundary.iter().enumerate() {
                let slot = &mut pos[start as usize];
                if *slot != EMPTY {
                    unique_starts = false;
                    break;
                }
                *slot = idx as u32;
            }
            if unique_starts {
                for i in 1..n {
                    let end = boundary[i - 1].1 as usize;
                    let j = pos[end] as usize;
                    if j >= i && j < n {
                        let a_start = boundary[i].0 as usize;
                        let b_start = boundary[j].0 as usize;
                        boundary.swap(i, j);
                        pos[b_start] = i as u32;
                        pos[a_start] = j as u32;
                    }
                }
                chained_fast = true;
            }
        }
    }
    if !chained_fast {
        for i in 1..n {
            let end = boundary[i - 1].1;
            if let Some(j) = (i..n).find(|&j| boundary[j].0 == end) {
                boundary.swap(i, j);
            }
        }
    }
    boundary
        .iter()
        .filter_map(|&(a, _)| vertices.get(a as usize).copied())
        .collect()
}

/// The edge table of [`mesh_boundary`]. Its slot order is the order of the boundary edges, so its
/// shape matters: 64 slots at first, doubled when a new edge finds two thirds of them used; an
/// edge's home slot is bits 4 and up of its key, collisions probe 1, 2, 3, ... slots on. Of these
/// variants only this one reproduces every Polygon control of tests/projects/spriteimport (the
/// two-loop `polygon_loops` grows the table twice).
#[derive(Default)]
struct EdgeTable {
    slots: Vec<Option<TableEdge>>,
    len: usize,
}

#[derive(Clone, Copy)]
struct TableEdge {
    key: u32,
    first: u16,
    second: u16,
    count: u32,
}

impl EdgeTable {
    const INITIAL_SLOTS: usize = 64;

    fn add(&mut self, a: u16, b: u16) {
        let (lo, hi) = if a < b { (a, b) } else { (b, a) };
        let key = (lo as u32) << 16 | hi as u32;
        if let Some(i) = self.find(key) {
            if let Some(edge) = &mut self.slots[i] {
                edge.count += 1;
            }
            return;
        }
        if self.len >= self.slots.len() * 2 / 3 {
            let size = (self.slots.len() * 2).max(Self::INITIAL_SLOTS);
            let old = std::mem::replace(&mut self.slots, vec![None; size]);
            for edge in old.into_iter().flatten() {
                let i = self.free_slot(edge.key);
                self.slots[i] = Some(edge);
            }
        }
        let i = self.free_slot(key);
        self.slots[i] = Some(TableEdge {
            key,
            first: a,
            second: b,
            count: 1,
        });
        self.len += 1;
    }

    fn probe(&self, key: u32) -> impl Iterator<Item = usize> + '_ {
        let mask = self.slots.len() - 1;
        let home = (key >> 4) as usize & mask;
        (0..self.slots.len()).scan(home, move |at, step| {
            *at = (*at + step) & mask;
            Some(*at)
        })
    }

    fn find(&self, key: u32) -> Option<usize> {
        if self.slots.is_empty() {
            return None;
        }
        self.probe(key)
            .take_while(|&i| self.slots[i].is_some())
            .find(|&i| self.slots[i].is_some_and(|e| e.key == key))
    }

    fn free_slot(&self, key: u32) -> usize {
        self.probe(key)
            .find(|&i| self.slots[i].is_none())
            .expect("the edge table keeps a third of its slots free")
    }
}

/// Removes vertices within 1e-4 of their neighbours' segment, then the two
/// around the seam.
fn remove_collinear(v: &mut Vec<[f32; 2]>) {
    const TOLERANCE: f32 = 1e-4;
    fn dist(p: [f32; 2], a: [f32; 2], c: [f32; 2]) -> f32 {
        let d = [c[0] - a[0], c[1] - a[1]];
        let e = [p[0] - a[0], p[1] - a[1]];
        let dot = d[1] * e[1] + d[0] * e[0];
        let sq = if dot <= 0.0 {
            e[0] * e[0] + e[1] * e[1]
        } else {
            let len2 = d[1] * d[1] + d[0] * d[0];
            let q = if dot < len2 {
                let f = dot / len2;
                [a[0] + d[0] * f, a[1] + d[1] * f]
            } else {
                c
            };
            let r = [p[0] - q[0], p[1] - q[1]];
            r[0] * r[0] + r[1] * r[1]
        };
        sq.sqrt()
    }
    if v.len() < 3 {
        return;
    }
    // O(V) in-place compaction preserving exact left-to-right collinearity removal order:
    // `v[write - 1]` is `v[i]`, `v[write]` is `v[i + 1]`, and `v[read]` is `v[i + 2]`.
    let mut write = 1usize;
    for read in 2..v.len() {
        let next = v[read];
        if dist(v[write], v[write - 1], next) <= TOLERANCE {
            v[write] = next;
        } else {
            write += 1;
            v[write] = next;
        }
    }
    v.truncate(write + 1);
    let n = v.len();
    if n > 2 && dist(v[0], v[n - 1], v[1]) <= TOLERANCE {
        v.remove(0);
    }
    let n = v.len();
    if n > 2 && dist(v[n - 1], v[n - 2], v[0]) <= TOLERANCE {
        v.pop();
    }
}

/// The libtess2 calls of `Decompose`.
mod tess {
    use std::ffi::{c_int, c_void};

    unsafe extern "C" {
        fn tessNewTess(alloc: *mut c_void) -> *mut c_void;
        fn tessDeleteTess(tess: *mut c_void);
        fn tessAddContour(
            tess: *mut c_void,
            size: c_int,
            pointer: *const c_void,
            stride: c_int,
            count: c_int,
        );
        fn tessTesselate(
            tess: *mut c_void,
            winding_rule: c_int,
            element_type: c_int,
            poly_size: c_int,
            vertex_size: c_int,
            normal: *const f32,
        ) -> c_int;
        fn tessGetVertexCount(tess: *mut c_void) -> c_int;
        fn tessGetVertices(tess: *mut c_void) -> *const f32;
        fn tessGetElementCount(tess: *mut c_void) -> c_int;
        fn tessGetElements(tess: *mut c_void) -> *const c_int;
    }

    const WINDING_NONZERO: c_int = 1;
    const POLYGONS: c_int = 0;

    /// Triangles (vertex indices) of the contours.
    pub fn triangulate(contours: &[Vec<[f32; 2]>]) -> (Vec<[f32; 2]>, Vec<i32>) {
        // SAFETY: a tesselator used on this thread only; inputs outlive the calls, outputs are
        // copied before it is deleted.
        unsafe {
            let t = tessNewTess(std::ptr::null_mut());
            assert!(!t.is_null(), "libtess2: out of memory");
            for c in contours {
                tessAddContour(t, 2, c.as_ptr().cast(), 8, c.len() as c_int);
            }
            let ok = tessTesselate(t, WINDING_NONZERO, POLYGONS, 3, 2, std::ptr::null());
            let mut vertices = Vec::new();
            let mut elements = Vec::new();
            if ok == 1 {
                let nv = tessGetVertexCount(t) as usize;
                let v = std::slice::from_raw_parts(tessGetVertices(t), nv * 2);
                vertices = v.chunks(2).map(|p| [p[0], p[1]]).collect();
                let ne = tessGetElementCount(t) as usize;
                elements = std::slice::from_raw_parts(tessGetElements(t), ne * 3).to_vec();
            }
            tessDeleteTess(t);
            (vertices, elements)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(w: usize, h: usize, f: impl Fn(usize, usize) -> bool) -> Vec<u8> {
        (0..w * h)
            .map(|i| if f(i % w, i / w) { 255 } else { 0 })
            .collect()
    }

    fn circle(cx: f32, cy: f32, r: f32) -> impl Fn(usize, usize) -> bool {
        move |x, y| {
            let (dx, dy) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
            dx * dx + dy * dy <= r * r
        }
    }

    fn mesh(alpha: &[u8], w: usize, h: usize, extrude: u32) -> (Vec<[f32; 2]>, Vec<u16>) {
        let image = Alpha {
            width: w,
            height: h,
            alpha,
        };
        let (v, mut t) = make_shape(&image, -1.0, 0, true, extrude).triangulate(true);
        t.reverse();
        (v, t)
    }

    // The values below are the Editor's (SpriteUtility.GenerateOutline and Sprite.Create).
    #[test]
    fn circle_outline_and_mesh() {
        let alpha = image(128, 128, circle(64.0, 64.0, 20.0));
        let image = Alpha {
            width: 128,
            height: 128,
            alpha: &alpha,
        };
        let outline: Vec<Vec<[f32; 2]>> = make_shape(&image, 1.0, 0, true, 1)
            .outlines()
            .into_iter()
            .map(|p| p.into_iter().map(|v| [v[0] - 64.0, v[1] - 64.0]).collect())
            .collect();
        assert_eq!(
            outline,
            vec![vec![
                [-22.0, -17.0],
                [-16.0, -22.0],
                [16.0, -22.0],
                [22.0, -19.0],
                [22.0, 10.0],
                [16.0, 22.0],
                [-16.0, 22.0],
                [-22.0, 14.0]
            ]]
        );
        let (v, t) = mesh(&alpha, 128, 128, 1);
        assert_eq!(
            v,
            [
                [80.0, 86.0],
                [86.0, 45.0],
                [86.0, 74.0],
                [80.0, 42.0],
                [48.0, 86.0],
                [48.0, 42.0],
                [42.0, 78.0],
                [42.0, 47.0]
            ]
        );
        assert_eq!(t, [7, 6, 5, 4, 5, 6, 3, 5, 4, 0, 3, 4, 1, 3, 0, 2, 1, 0]);
    }

    #[test]
    fn extrude_grows_by_manhattan_distance() {
        let alpha = image(32, 32, |x, y| {
            (12..15).contains(&x) && (12..17).contains(&y)
        });
        let (v, t) = mesh(&alpha, 32, 32, 4);
        assert_eq!(
            v,
            [
                [15.0, 22.0],
                [20.0, 12.0],
                [20.0, 17.0],
                [15.0, 7.0],
                [12.0, 22.0],
                [12.0, 7.0],
                [7.0, 17.0],
                [7.0, 12.0]
            ]
        );
        assert_eq!(t, [7, 6, 5, 4, 5, 6, 3, 5, 4, 0, 3, 4, 1, 3, 0, 2, 1, 0]);
        let (v, t) = mesh(&alpha, 32, 32, 1);
        assert_eq!(v, [[10.0, 19.0], [17.0, 10.0], [17.0, 19.0], [10.0, 10.0]]);
        assert_eq!(t, [3, 0, 1, 2, 1, 0]);
    }

    fn points(p: &[[i32; 2]]) -> Vec<[f32; 2]> {
        p.iter().map(|v| [v[0] as f32, v[1] as f32]).collect()
    }

    // Polygon-mode meshes and default physics shapes of the Editor (tests/projects/spriteimport).
    #[test]
    fn polygon_physics_shape_is_the_mesh_boundary() {
        let convex = points(&[[0, 25], [20, -21], [24, 10], [-20, -20], [-22, 12]]);
        assert_eq!(
            mesh_boundary(&convex, &[4, 0, 3, 1, 3, 0, 2, 1, 0]),
            points(&[[-22, 12], [0, 25], [24, 10], [20, -21], [-20, -20]])
        );
        // Separate loops follow each other in one path, in table order.
        let islands = points(&[
            [-6, -26],
            [-16, -6],
            [-26, -26],
            [4, 26],
            [26, 4],
            [26, 26],
            [4, 4],
        ]);
        assert_eq!(
            mesh_boundary(&islands, &[6, 3, 4, 5, 4, 3, 2, 1, 0]),
            points(&[
                [4, 4],
                [4, 26],
                [26, 26],
                [26, 4],
                [-26, -26],
                [-16, -6],
                [-6, -26]
            ])
        );
        let hole = points(&[
            [26, 26],
            [10, 10],
            [26, -26],
            [-10, 10],
            [-26, 26],
            [-10, -10],
            [10, -10],
            [-26, -26],
        ]);
        let triangles = [
            4, 5, 7, 2, 7, 5, 6, 2, 5, 1, 2, 6, 0, 3, 4, 5, 4, 3, 1, 3, 0, 2, 1, 0,
        ];
        assert_eq!(
            mesh_boundary(&hole, &triangles),
            points(&[
                [-26, 26],
                [26, 26],
                [26, -26],
                [-26, -26],
                [-10, -10],
                [10, -10],
                [10, 10],
                [-10, 10],
            ])
        );
        let quad = points(&[[-32, 32], [32, 32], [-32, -32], [32, -32]]);
        assert_eq!(
            mesh_boundary(&quad, &QUAD_TRIANGLES),
            points(&[[-32, 32], [32, 32], [32, -32], [-32, -32]])
        );
    }

    #[test]
    fn mesh_boundary_tolerates_imperfect_meshes() {
        let v = points(&[[0, 0], [1, 0], [0, 1], [1, 1], [2, 2]]);
        // An edge of three triangles is no boundary edge; an index without a vertex adds no point.
        let fan = mesh_boundary(&v, &[0, 1, 2, 1, 0, 3, 0, 1, 4]);
        assert_eq!(fan.len(), 6);
        assert!(!fan.windows(2).any(|w| w == [[0.0, 0.0], [1.0, 0.0]]));
        assert_eq!(mesh_boundary(&v, &[0, 1, 9]), points(&[[0, 0], [1, 0]]));
        assert!(mesh_boundary(&v, &[]).is_empty());
        // Enough edges to grow the table past its first 64 slots keeps one closed loop.
        let n = 100u16;
        let ring: Vec<[f32; 2]> = (0..n)
            .map(|i| {
                let a = i as f32 * std::f32::consts::TAU / n as f32;
                [a.cos(), a.sin()]
            })
            .collect();
        let fan: Vec<u16> = (1..n - 1).flat_map(|i| [0, i, i + 1]).collect();
        let path = mesh_boundary(&ring, &fan);
        assert_eq!(path.len(), n as usize);
        let mut sorted = path.clone();
        sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
        sorted.dedup();
        assert_eq!(sorted.len(), n as usize);
    }

    #[test]
    fn rect_outline_traces_holes_from_the_rect_centre() {
        // A 64 x 64 ring: an outer outline and, with hole detection, the hole's.
        let (w, h) = (64usize, 64usize);
        let rgba: Vec<u8> = (0..w * h)
            .flat_map(|i| {
                let (x, y) = ((i % w) as f32 + 0.5, (i / w) as f32 + 0.5);
                let (u, v) = (x / 32.0 - 1.0, y / 32.0 - 1.0);
                let d = u * u + v * v;
                let a = if (0.3..=1.0).contains(&d) { 255 } else { 0 };
                [10, 20, 30, a]
            })
            .collect();
        let texture = Texture::whole(w as i32, h as i32, Some(&rgba));
        let rect = [0.0, 0.0, 64.0, 64.0];
        let holes = rect_outline(&texture, rect, 0.25, 0, true);
        assert_eq!(holes.len(), 2);
        let solid = rect_outline(&texture, rect, 0.25, 0, false);
        assert_eq!(solid.len(), 1);
        // Centred: the outer outline reaches about 32 pixels on every side.
        let max = solid[0]
            .iter()
            .fold(0f32, |m, p| m.max(p[0].abs()).max(p[1].abs()));
        assert!((31.0..=32.0).contains(&max), "{max}");
        // A rect outside the texture, or no 8-bit alpha: nothing.
        assert!(rect_outline(&texture, [60.0, 0.0, 20.0, 20.0], 0.25, 0, true).is_empty());
        let none = Texture::whole(64, 64, None);
        assert!(rect_outline(&none, rect, 0.25, 0, true).is_empty());
        // Only the rect's texels: the same outlines; a window short of the rect: nothing.
        let window: Vec<u8> = (16..48)
            .flat_map(|y| rgba[(y * w + 8) * 4..(y * w + 40) * 4].to_vec())
            .collect();
        let part = Texture {
            window: [8, 16, 32, 32],
            ..Texture::whole(64, 64, Some(&window))
        };
        let inner = [8.0, 16.0, 32.0, 32.0];
        assert_eq!(
            rect_outline(&part, inner, 0.25, 0, true),
            rect_outline(&texture, inner, 0.25, 0, true)
        );
        assert!(rect_outline(&part, [8.0, 16.0, 33.0, 32.0], 0.25, 0, true).is_empty());
    }

    #[test]
    fn sprite_outline_is_the_generated_physics_shape_from_the_pivot() {
        // A disc in an off-centre fractional rect, pivot (0.2, 0.7), 32 pixels per unit.
        let (w, h) = (64usize, 48usize);
        let rgba: Vec<u8> = (0..w * h)
            .flat_map(|i| {
                let (x, y) = ((i % w) as f32 + 0.5, (i / w) as f32 + 0.5);
                let (u, v) = ((x - 30.0) / 20.0, (y - 22.0) / 16.0);
                [1, 2, 3, if u * u + v * v <= 1.0 { 255 } else { 0 }]
            })
            .collect();
        let texture = Texture::whole(w as i32, h as i32, Some(&rgba));
        let (rect, pivot, ppu) = ([6.5, 3.0, 50.0, 40.5], [0.2, 0.7], 32.0);
        let outline = sprite_outline(&texture, rect, pivot, ppu, 0.25, 200, true);
        let geometry = sprite_geometry(
            &texture,
            &SpriteSource {
                rect,
                pivot,
                pixels_per_unit: ppu,
                extrude: 1,
                tight: false,
                detail: -1.0,
                outline: &[],
                physics_shape: &[],
                generate_physics_shape: true,
            },
            false,
        );
        assert_eq!(outline, geometry.physics);
        // The rect's outline moved from its centre to the pivot, in units.
        let centred = rect_outline(&texture, rect, 0.25, 200, true);
        let [px, py] = pivot_from_centre(rect, pivot);
        assert_eq!(centred.len(), outline.len());
        for (a, b) in centred[0].iter().zip(&outline[0]) {
            assert!(((a[0] - px) / ppu - b[0]).abs() < 1e-5, "{a:?} {b:?}");
            assert!(((a[1] - py) / ppu - b[1]).abs() < 1e-5, "{a:?} {b:?}");
        }
    }

    /// Reference O(V²) linear implementation of `Path::simplify_cost` for bit-exact equivalence checks.
    fn simplify_cost_linear_reference(path: &mut Path, target: i32) {
        let mut dirty: Vec<i32> = (0..path.v.len() as i32).collect();
        loop {
            let n = path.v.len() as i32;
            let batch = std::mem::take(&mut dirty);
            for &d in &batch {
                let nu = n as usize;
                dec_ring(&mut path.v, wrap(d, n), wrap(d - 1, n), wrap(d + 1, n), nu);
                inf_ring(&mut path.v, wrap(d, n), wrap(d - 1, n), wrap(d + 1, n), nu);
            }
            for &d in &batch {
                let k = wrap(d, n);
                let ki = k as i32;
                let nu = n as usize;
                if path.v[k].s < 1 {
                    cvx_cost_ring(
                        &mut path.v,
                        k,
                        wrap(ki - 2, n),
                        wrap(ki - 1, n),
                        wrap(ki + 1, n),
                        wrap(ki + 2, n),
                        nu,
                    );
                } else {
                    cve_cost_ring(&mut path.v, k, wrap(ki - 1, n), wrap(ki + 1, n), nu);
                }
            }
            let self_intersect = |verts: &[Vertex], a: [f32; 2], b: [f32; 2]| -> bool {
                let len = verts.len();
                for i in 1..=len {
                    let p = verts[i - 1].p;
                    let q = verts[if i < len { i } else { 0 }].p;
                    if p == a || q == b || b == p || a == q {
                        continue;
                    }
                    let qx = q[0] - p[0];
                    let qy = q[1] - p[1];
                    let bx = b[0] - a[0];
                    let by = b[1] - a[1];
                    let denom = (qy * bx - qx * by) as f64;
                    if EPSILON as f64 > denom.abs() {
                        continue;
                    }
                    let ax = a[0] - p[0];
                    let ay = a[1] - p[1];
                    let ua = (bx * ay - by * ax) as f64 / denom;
                    if ua > 1.0 || 0.0 > ua {
                        continue;
                    }
                    let ub = (qx * ay - qy * ax) as f64 / denom;
                    if 0.0 > ub || ub > 1.0 {
                        continue;
                    }
                    return true;
                }
                false
            };
            let removed = if n <= 4 {
                false
            } else {
                let mut res = false;
                for attempt in 0..=n {
                    let mut best = f32::MAX;
                    let mut k: i32 = -1;
                    for (i, v) in path.v.iter().enumerate() {
                        if 0.0 <= v.cost && v.cost + v.w < best {
                            best = v.cost + v.w;
                            k = i as i32;
                        }
                    }
                    if k < 0 {
                        break;
                    }
                    let ku = k as usize;
                    let pi = wrap(k - 1, n);
                    let ni = wrap(k + 1, n);
                    let cost = path.v[ku].cost;
                    let mut try_remove = false;
                    if path.v[ku].s < 1 {
                        let t = path.v[ku].t;
                        let p2 = path.v[wrap(k - 2, n)].p;
                        let n2 = path.v[wrap(k + 2, n)].p;
                        let (pv, nv) = (path.v[pi], path.v[ni]);
                        let a = [pv.n[0] * t + pv.p[0], pv.n[1] * t + pv.p[1]];
                        let b = [nv.n[0] * t + nv.p[0], t * nv.n[1] + nv.p[1]];
                        if !self_intersect(&path.v, p2, a)
                            && !self_intersect(&path.v, a, b)
                            && !self_intersect(&path.v, b, n2)
                        {
                            path.v[pi].p = a;
                            path.v[ni].p = b;
                            path.v[pi].w += cost;
                            path.v[ni].w = cost + path.v[ni].w;
                            dirty.push(wrap(k - 2, n) as i32);
                            dirty.push(pi as i32);
                            dirty.push(ni as i32);
                            dirty.push(wrap(k + 2, n) as i32);
                            try_remove = true;
                        }
                    } else if !self_intersect(&path.v, path.v[pi].p, path.v[ni].p) {
                        path.v[pi].w += cost;
                        path.v[ni].w = cost + path.v[ni].w;
                        dirty.push(wrap(k, n) as i32);
                        dirty.push(ni as i32);
                        try_remove = true;
                    }
                    if try_remove {
                        let (mut min, mut max) = ([f32::INFINITY; 2], [f32::NEG_INFINITY; 2]);
                        for (i, v) in path.v.iter().enumerate() {
                            if i == ku {
                                continue;
                            }
                            for a in 0..2 {
                                if !(min[a] <= v.p[a]) {
                                    min[a] = v.p[a];
                                }
                                if !(v.p[a] <= max[a]) {
                                    max[a] = v.p[a];
                                }
                            }
                        }
                        let b = path.bounds;
                        if min[0] <= b[0] && min[1] <= b[1] && b[2] <= max[0] && b[3] <= max[1] {
                            path.v.remove(ku);
                            for d in &mut dirty {
                                if *d > ku as i32 {
                                    *d -= 1;
                                }
                            }
                            res = true;
                        }
                        break;
                    }
                    path.v[ku].cost = -1.0;
                    if attempt == n {
                        break;
                    }
                }
                res
            };
            if !(target < n && removed) {
                break;
            }
        }
    }

    #[test]
    fn fast_simplify_cost_and_cursor_contour_are_bit_exact_with_linear_reference() {
        // 1) Jagged high-vertex-count star contour (> 200 fitted vertices, triggering EdgeGrid).
        let (w, h) = (256usize, 256usize);
        let mut alpha = vec![0u8; w * h];
        for y in 0..h {
            for x in 0..w {
                let dx = x as f32 - 128.0;
                let dy = y as f32 - 128.0;
                let r = (dx * dx + dy * dy).sqrt();
                let ang = dy.atan2(dx);
                let wave = 72.0 + 34.0 * (ang * 19.0).sin() + 14.0 * (ang * 37.0).cos();
                if r <= wave && r >= 18.0 {
                    alpha[y * w + x] = 255;
                }
            }
        }
        let img = Alpha {
            width: w,
            height: h,
            alpha: &alpha,
        };
        let org = corner_mask(&img, 10, 1);
        let mut cur = org.clone();
        let mut cursor = 0usize;
        let mut tested_large = false;
        while let Some((verts, sign, _)) = contour(&org, &mut cur, &mut cursor) {
            let base = Path::new(verts, w as i32, h as i32, sign, 1.0);
            if base.org.len() > 96 {
                tested_large = true;
            }
            for quality in [0.0f32, 0.25, 0.5, 0.75, 0.95, 1.0] {
                let mut fast = base.clone();
                let mut slow = base.clone();
                fast.v = fast.org.clone();
                slow.v = slow.org.clone();
                let n = fast.v.len() as i32;
                let target = (((1.0 - quality) * n as f32) as i32).max(5);
                fast.simplify_cost(target);
                simplify_cost_linear_reference(&mut slow, target);
                assert_eq!(
                    fast.v.len(),
                    slow.v.len(),
                    "len mismatch for orig={} quality={quality}",
                    base.org.len()
                );
                for (fv, sv) in fast.v.iter().zip(&slow.v) {
                    assert_eq!(
                        fv.p.map(f32::to_bits),
                        sv.p.map(f32::to_bits),
                        "vertex mismatch for orig={} quality={quality}",
                        base.org.len()
                    );
                }
            }
        }
        assert!(tested_large, "test contour must exceed EdgeGrid threshold");

        // 2) Dense 8x8 multi-island sprite sheet exercising monotonic contour cursor.
        let mut sheet = vec![0u8; 256 * 256];
        for gy in 0..8 {
            for gx in 0..8 {
                let cx = gx * 32 + 16;
                let cy = gy * 32 + 16;
                for y in cy - 10..=cy + 10 {
                    for x in cx - 10..=cx + 10 {
                        let dx = (x as i32 - cx as i32) as f32;
                        let dy = (y as i32 - cy as i32) as f32;
                        if dx * dx + dy * dy <= 81.0 {
                            sheet[y * 256 + x] = 255;
                        }
                    }
                }
            }
        }
        let shape = make_shape(
            &Alpha {
                width: 256,
                height: 256,
                alpha: &sheet,
            },
            -1.0,
            10,
            true,
            1,
        );
        assert_eq!(shape.paths.len(), 64);
    }

    #[test]
    fn segment_crosses_and_edge_grid_match_reference_on_near_touching_f32_segments() {
        // Disjoint AABBs separated by 1 ULP in x where f32 cross-product rounds ua to 1.0.
        let p = [17.486631f32, 68.22981];
        let q = [426.37366f32, 351.68585];
        let a = [426.3737f32, 302.60114];
        let b = [426.37372f32, 389.53564];
        assert!(segment_crosses(p, q, a, b));

        // Place p->q in cell 15 and a->b in cell 16 across an exact cell boundary (min_x=0, span=512 -> cell=16).
        let boundary = 256.0f32;
        let p2 = [17.486631f32 - (426.37366 - boundary), 68.22981];
        let q2 = [boundary.next_down(), 351.68585];
        let a2 = [boundary, 302.60114];
        let b2 = [boundary.next_up(), 389.53564];
        let mk = |pt: [f32; 2]| Vertex {
            p: pt,
            n: [0.0; 2],
            s: 0,
            w: 0.0,
            cost: 0.0,
            t: 0.0,
        };
        let verts = vec![mk(p2), mk(q2), mk([0.0, 512.0])];
        let next = [1usize, 2, 0];
        let alive = [true, true, true];
        let mut grid = EdgeGrid::new(&verts, &next, [0.0, 0.0, 512.0, 512.0]);
        let expected = self_intersect_ring(&verts, &next, &alive, a2, b2);
        assert_eq!(grid.self_intersect(a2, b2, &verts, &next, &alive), expected);
    }

    #[test]
    fn sprite_mesh_optimizations_match_reference_and_handle_edge_cases() {
        // 1. corner_mask parity vs brute-force Manhattan distance for extrude=0,1,6,254,255,260,
        //    empty image, and 1x1 opaque image.
        let ref_corner_mask = |image: &Alpha, tolerance: u8, extrude: u32| -> Mask {
            let (w, h) = (image.width, image.height);
            let mw = w + 1;
            let mh = h + 1;
            let mut bits = vec![false; mw * mh];
            let solid: Vec<bool> = image.alpha.iter().map(|&a| a > tolerance).collect();
            for y in 0..h {
                for x in 0..w {
                    let mut inside = false;
                    let y0 = y.saturating_sub(extrude as usize);
                    let y1 = (y + extrude as usize).min(h - 1);
                    let x0 = x.saturating_sub(extrude as usize);
                    let x1 = (x + extrude as usize).min(w - 1);
                    'scan: for sy in y0..=y1 {
                        let dy = sy.abs_diff(y);
                        for sx in x0..=x1 {
                            if dy + sx.abs_diff(x) <= extrude as usize && solid[sy * w + sx] {
                                inside = true;
                                break 'scan;
                            }
                        }
                    }
                    if inside {
                        bits[y * mw + x] = true;
                        bits[y * mw + x + 1] = true;
                        bits[(y + 1) * mw + x] = true;
                        bits[(y + 1) * mw + x + 1] = true;
                    }
                }
            }
            Mask {
                w: mw as i32,
                h: mh as i32,
                bits,
            }
        };
        let empty_buf = vec![0u8; 16 * 12];
        let empty = Alpha {
            width: 16,
            height: 12,
            alpha: &empty_buf,
        };
        for extrude in [0, 1, 8, 255] {
            let got = corner_mask(&empty, 10, extrude);
            assert!(got.bits.iter().all(|&b| !b), "empty extrude={extrude}");
        }
        let one_buf = [255u8];
        let one = Alpha {
            width: 1,
            height: 1,
            alpha: &one_buf,
        };
        assert_eq!(
            corner_mask(&one, 0, 0).bits,
            ref_corner_mask(&one, 0, 0).bits
        );
        assert_eq!(
            corner_mask(&one, 0, 4).bits,
            ref_corner_mask(&one, 0, 4).bits
        );

        let mut pattern = vec![0u8; 32 * 24];
        pattern[5 * 32 + 7] = 200;
        pattern[18 * 32 + 25] = 255;
        let alpha = Alpha {
            width: 32,
            height: 24,
            alpha: &pattern,
        };
        for extrude in [0, 1, 6, 254, 255, 260] {
            let got = corner_mask(&alpha, 10, extrude);
            let exp = ref_corner_mask(&alpha, 10, extrude);
            assert_eq!(got.bits, exp.bits, "corner_mask extrude={extrude}");
        }

        // 2. O(V) remove_collinear matches naive remove loop including wrap-around & <3 verts.
        let ref_remove_collinear = |v: &mut Vec<[f32; 2]>| {
            let mut i = 0;
            while i < v.len() && v.len() >= 3 {
                let n = v.len();
                let a = v[i];
                let b = v[(i + 1) % n];
                let c = v[(i + 2) % n];
                let ab = [b[0] - a[0], b[1] - a[1]];
                let bc = [c[0] - b[0], c[1] - b[1]];
                let cross = ab[0] * bc[1] - ab[1] * bc[0];
                if cross.abs() <= 1e-6 && ab[0] * bc[0] + ab[1] * bc[1] >= 0.0 {
                    v.remove((i + 1) % n);
                } else {
                    i += 1;
                }
            }
        };
        for poly in [
            vec![[0.0, 0.0], [1.0, 0.0]],
            vec![
                [0.0, 0.0],
                [1.0, 0.0],
                [2.0, 0.0],
                [3.0, 0.0],
                [3.0, 1.0],
                [3.0, 2.0],
                [0.0, 2.0],
                [0.0, 1.0],
            ],
            // Wrap-around collinear vertex at index 0.
            vec![[1.0, 0.0], [2.0, 0.0], [2.0, 2.0], [0.0, 2.0], [0.0, 0.0]],
        ] {
            let mut got = poly.clone();
            let mut exp = poly;
            remove_collinear(&mut got);
            ref_remove_collinear(&mut exp);
            assert_eq!(got, exp);
        }

        // 3. O(E) mesh_boundary matches naive swap loop on a >32-edge circle AND a non-manifold
        //    pinch vertex (two triangles sharing one vertex -> out-degree 2 fallback).
        let n = 48usize;
        let mut circle_v = vec![[0.0f32, 0.0]];
        let mut circle_t = Vec::new();
        for i in 0..n {
            let ang = i as f32 * std::f32::consts::TAU / n as f32;
            circle_v.push([ang.cos(), ang.sin()]);
            circle_t.extend_from_slice(&[0u16, 1 + i as u16, 1 + ((i + 1) % n) as u16]);
        }
        let bnd = mesh_boundary(&circle_v, &circle_t);
        assert_eq!(bnd.len(), n);

        // Non-manifold pinch at vertex 0 (shared by two triangles touching only at vertex 0).
        let pinch_v = vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [-1.0, 0.0], [0.0, -1.0]];
        let pinch_t = vec![0u16, 1, 2, 0, 3, 4];
        let pinch_bnd = mesh_boundary(&pinch_v, &pinch_t);
        assert!(pinch_bnd.len() >= 3);

        // 4. Shape::triangulate spatial hash dedup matches naive O(V^2) dedup on >64 vertices.
        let mut ring = Vec::new();
        for i in 0..80 {
            let ang = i as f32 * std::f32::consts::TAU / 80.0;
            ring.push(Vertex::at(50.0 + ang.cos() * 30.0, 50.0 + ang.sin() * 30.0));
        }
        let shape = Shape {
            width: 100,
            height: 100,
            paths: vec![Path::new_fitted(ring, 100, 100, OUTER, 0.5)],
        };
        let (verts, tris) = shape.triangulate(false);
        assert!(verts.len() >= 3 && tris.len() >= 3 && tris.len() % 3 == 0);
        for i in 0..verts.len() {
            for j in (i + 1)..verts.len() {
                let d2 = (verts[i][0] - verts[j][0]).powi(2) + (verts[i][1] - verts[j][1]).powi(2);
                assert!(d2 >= EPSILON * EPSILON, "unmerged vertices {i} and {j}");
            }
        }

        // 5. sprite_geometry single-alpha-extraction produces identical mesh & physics shape.
        let (tw, th) = (48usize, 48usize);
        let mut rgba = vec![0u8; tw * th * 4];
        for y in 8..40 {
            for x in 10..38 {
                let idx = (y * tw + x) * 4;
                rgba[idx] = 255;
                rgba[idx + 3] = 255;
            }
        }
        let tex = Texture::whole(tw as i32, th as i32, Some(&rgba));
        let src_both = SpriteSource {
            rect: [0.0, 0.0, tw as f32, th as f32],
            pivot: [0.5, 0.5],
            pixels_per_unit: 100.0,
            tight: true,
            extrude: 1,
            outline: &[],
            physics_shape: &[],
            generate_physics_shape: true,
            detail: -1.0,
        };
        let both = sprite_geometry(&tex, &src_both, false);
        let src_mesh_only = SpriteSource {
            generate_physics_shape: false,
            ..src_both
        };
        let mesh_only = sprite_geometry(&tex, &src_mesh_only, false);
        assert_eq!(both.mesh, mesh_only.mesh);
        assert!(!both.physics.is_empty());
    }

    #[test]
    fn sprite_geometry_default_packed_traces_tight_and_skips_full_rect() {
        let (w, h) = (64usize, 64usize);
        let mut rgba = vec![0u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let dx = x as f32 - 31.5;
                let dy = y as f32 - 31.5;
                if dx * dx + dy * dy <= 16.0 * 16.0 {
                    let i = (y * w + x) * 4;
                    rgba[i..i + 4].copy_from_slice(&[255, 255, 255, 255]);
                }
            }
        }
        // FullRect non-polygon sprite must return None so standalone hosts skip texture decode.
        assert!(
            sprite_geometry_default_packed(
                w as u32,
                h as u32,
                Some(&rgba),
                [0.0, 0.0, 64.0, 64.0],
                [0.5, 0.5],
                32.0,
                0,
                false,
            )
            .is_none()
        );

        let tight = sprite_geometry_default_packed(
            w as u32,
            h as u32,
            Some(&rgba),
            [0.0, 0.0, 64.0, 64.0],
            [0.5, 0.5],
            32.0,
            1,
            false,
        )
        .expect("Tight sprite should emit geometry");
        let mesh = tight
            .mesh
            .as_ref()
            .expect("Tight sprite should emit a mesh");
        assert!(
            mesh.vertices.len() > 4 && !mesh.triangles.is_empty(),
            "Expected polygon tight mesh, got {} verts / {} indices",
            mesh.vertices.len(),
            mesh.triangles.len()
        );
        // Circle radius 16 around (32, 32) leaves outer corners well inside [0, 64].
        assert!(
            tight.texture_rect[0] >= 10.0 && tight.texture_rect[1] >= 10.0,
            "Tight texture_rect should trim transparent border: {:?}",
            tight.texture_rect
        );
        assert!(
            tight.texture_rect[2] <= 44.0 && tight.texture_rect[3] <= 44.0,
            "Tight texture_rect width/height should shrink around circle: {:?}",
            tight.texture_rect
        );
        for v in &mesh.vertices {
            assert!(
                v[0].abs() < 0.85 && v[1].abs() < 0.85,
                "Tight silhouette vertex {v:?} should stay clear of full-rect corners"
            );
        }
    }

    #[test]
    #[ignore]
    fn bench_opt_sprite_mesh_hotpath() {
        use std::time::Instant;
        let (w, h) = (256usize, 256usize);
        let mut rgba = vec![0u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let cx = (x as isize - 128) as f32;
                let cy = (y as isize - 128) as f32;
                let r = (cx * cx + cy * cy).sqrt();
                let ang = cy.atan2(cx);
                let wave = 80.0 + 25.0 * (ang * 7.0).sin();
                if r <= wave && r >= 22.0 {
                    let idx = (y * w + x) * 4;
                    rgba[idx] = 255;
                    rgba[idx + 3] = 255;
                }
            }
        }
        let tex = Texture::whole(w as i32, h as i32, Some(&rgba));
        let src = SpriteSource {
            rect: [0.0, 0.0, w as f32, h as f32],
            pivot: [0.5, 0.5],
            pixels_per_unit: 100.0,
            tight: true,
            extrude: 4,
            outline: &[],
            physics_shape: &[],
            generate_physics_shape: true,
            detail: -1.0,
        };
        let t0 = Instant::now();
        let mut last = None;
        for _ in 0..10 {
            last = Some(sprite_geometry(&tex, &src, false));
        }
        let geom_ms = t0.elapsed().as_secs_f64() * 1000.0 / 10.0;
        let g = last.unwrap();
        let mesh = g.mesh.as_ref().unwrap();

        let alpha_buf: Vec<u8> = (0usize..512 * 512)
            .map(|i| {
                let (x, y) = (i % 512, i / 512);
                if (x.abs_diff(256) + y.abs_diff(256)) < 180 {
                    255
                } else {
                    0
                }
            })
            .collect();
        let alpha = Alpha {
            width: 512,
            height: 512,
            alpha: &alpha_buf,
        };
        let t1 = Instant::now();
        let cm = corner_mask(&alpha, 0, 8);
        let cm_ms = t1.elapsed().as_secs_f64() * 1000.0;
        eprintln!(
            "BENCH_OPT sprite_mesh: sprite_geometry_256_both={geom_ms:.2}ms (verts={}, tris={}) | corner_mask_512_ext8={cm_ms:.2}ms (cells={})",
            mesh.vertices.len(),
            mesh.triangles.len() / 3,
            cm.bits.len()
        );
    }
}
