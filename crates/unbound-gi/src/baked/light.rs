//! The lights of a bake and the light each sends to a point of a surface: directional, point
//! and spot lights of the built-in render pipeline, with its distance falloff and its spot
//! cone's falloff, both read from tables whose size and reading give the values of the Unity
//! 6000.0.71f1 Editor's Progressive CPU lightmapper (tests/projects/bakedbuffers).

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Directional,
    Point,
    Spot,
    /// A rectangle area light (baked only): `size` its width and height.
    Rectangle,
    /// A disc area light (baked only): `size[0]` its radius.
    Disc,
}

impl Kind {
    /// An area light: its light is sampled over its surface.
    pub fn is_area(self) -> bool {
        matches!(self, Kind::Rectangle | Kind::Disc)
    }
}

/// How a light takes part in the bake (Light Mode).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Mixed,
    Baked,
}

/// Distance attenuation of a point or spot light.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Falloff {
    /// Built-in render pipeline LUT falloff (tests/projects/bakedbuffers).
    #[default]
    Legacy,
    /// URP smooth-windowed inverse-squared falloff: `(1 - (d/R)^4)^2 / max(d^2, 1e-4)`
    /// (matches the Unity 6000.0.71f1 Editor, tests/projects/urpbake `UrpPoint`, `UrpSpot`).
    InverseSquared,
}

/// Spot cone angular attenuation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum AngularFalloff {
    /// Built-in render pipeline LUT cone falloff (tests/projects/bakedbuffers).
    #[default]
    Lut,
    /// URP analytic inner/outer cone falloff: `clamp((cosA - cosOuter) / (cosInner - cosOuter), 0, 1)^2`
    /// (matches the Unity 6000.0.71f1 Editor, tests/projects/urpbake `UrpSpot`).
    AnalyticAndInnerAngle,
}

/// A light's cookie as the bake takes it: its alpha, one byte a texel, rows from its bottom,
/// slice after slice (a point light's six cube faces: +x, -x, +y, -y, +z, -z).
#[derive(Debug)]
pub struct Cookie {
    pub width: usize,
    pub height: usize,
    pub slices: usize,
    /// Whether it repeats (its texture's wrap mode; a directional light's cookie tiles).
    pub repeat: bool,
    pub alpha: Vec<u8>,
    /// A directional light's Cookie Size: the world width of one tile.
    pub size: f32,
}

impl Cookie {
    /// The cookie at `uv` of a slice, between its four nearest texels (bilinear), the
    /// coordinates kept half a texel inside its edges.
    pub fn sample(&self, slice: usize, uv: [f32; 2]) -> f32 {
        let (w, h) = (self.width as f32, self.height as f32);
        let u = uv[0].clamp(0.5 / w, 1.0 - 0.5 / w);
        let v = uv[1].clamp(0.5 / h, 1.0 - 0.5 / h);
        let (x, y) = (u * w - 0.5, v * h - 0.5);
        let (x0, y0) = (x.floor(), y.floor());
        let (fx, fy) = (x - x0, y - y0);
        let (x0, y0) = (x0.max(0.0) as usize, y0.max(0.0) as usize);
        let (x1, y1) = ((x0 + 1).min(self.width - 1), (y0 + 1).min(self.height - 1));
        let texel = |i: usize, j: usize| {
            self.alpha[(slice * self.height + j) * self.width + i] as f32 / 255.0
        };
        let low = texel(x0, y0) + (texel(x1, y0) - texel(x0, y0)) * fx;
        let high = texel(x0, y1) + (texel(x1, y1) - texel(x0, y1)) * fx;
        low + (high - low) * fy
    }
}

/// A directional light's cookie coordinates per unit of the light's plane, of its Cookie
/// Size's reciprocal (tests/projects/bakedbuffers `CookieSun`).
const DIRECTIONAL_COOKIE_SCALE: f32 = 2.0;

/// A light of the bake.
#[derive(Clone, Debug)]
pub struct Light {
    pub kind: Kind,
    pub mode: Mode,
    /// Its colour times its intensity, linear.
    pub color: [f32; 3],
    /// The same times its Indirect Multiplier.
    pub indirect_color: [f32; 3],
    pub position: [f32; 3],
    /// Where it points (its transform's forward axis), of unit length.
    pub forward: [f32; 3],
    /// Its transform's right axis, of unit length (a spot light's reach is turned by it).
    pub right: [f32; 3],
    pub range: f32,
    /// A spot light's whole cone angle, in radians.
    pub cone_angle: f32,
    /// A spot light's inner cone angle, in radians (used by `AngularFalloff::AnalyticAndInnerAngle`).
    pub inner_cone_angle: f32,
    /// Distance attenuation curve of a point or spot light.
    pub falloff: Falloff,
    /// Angular attenuation curve of a spot light.
    pub angular_falloff: AngularFalloff,
    pub casts_shadows: bool,
    /// Where its baked shadows are soft: its Baked Shadow Radius (a point or spot light) or
    /// Angle in radians (a directional light); 0 where they are hard.
    pub shadow_size: f32,
    /// Its transform's up axis, of unit length (an area light's height runs along it).
    pub up: [f32; 3],
    /// An area light's width and height (a disc's radius first).
    pub size: [f32; 2],
    /// Its cookie, if the bake applies one.
    pub cookie: Option<std::sync::Arc<Cookie>>,
}

/// The samples of the distance falloff table.
const FALLOFF_SAMPLES: usize = 1024;
/// The length of the spot cone's falloff table.
const CONE_SAMPLES: usize = 128;
/// Where the built-in pipeline's distance falloff starts to fade to zero (of the squared
/// distance over the squared range), and its attenuation's quadratic factor.
const FADE_START: f32 = 0.8 * 0.8;
const QUADRATIC: f32 = 25.0;

/// The built-in pipeline's attenuation of a point or spot light at a distance over its range.
fn legacy_falloff(distance: f32) -> f32 {
    let d = distance.clamp(0.0, 1.0);
    let squared = d * d;
    let attenuation = 1.0 / (QUADRATIC * squared + 1.0);
    if squared < FADE_START {
        attenuation
    } else if squared <= 1.0 {
        attenuation * ((squared + -FADE_START) / -(1.0 - FADE_START) + 1.0)
    } else {
        0.0
    }
}

/// URP smooth-windowed inverse-squared distance attenuation evaluated through the 1024-sample
/// LUT matching the Unity 6000.0.71f1 Editor's Progressive CPU lightmapper
/// (tests/projects/urpbake `UrpPoint`, `UrpSpot`).
fn inverse_squared_lut(u: f32, range: f32) -> f32 {
    let index = u * FALLOFF_SAMPLES as f32;
    let low = (index as usize).min(FALLOFF_SAMPLES - 1);
    let high = (index as usize + 1).min(FALLOFF_SAMPLES - 1);
    let fraction = index - low as f32;
    let eval = |k: usize| -> f32 {
        let x = k as f32 / (FALLOFF_SAMPLES - 1) as f32;
        let x2 = x * x;
        let w = (1.0 - x2 * x2).clamp(0.0, 1.0);
        let d = x * range;
        (w * w) / (d * d).max(1e-4)
    };
    (1.0 - fraction) * eval(low) + fraction * eval(high)
}

/// The built-in pipeline's spot attenuation from the cone's edge (0) to its axis (1), in 255ths:
/// it rises over the first 24 of 64 steps.
const CONE_STEPS: [u8; 24] = [
    0, 3, 10, 16, 24, 33, 45, 60, 76, 94, 113, 132, 152, 170, 187, 203, 216, 227, 235, 243, 247,
    251, 253, 254,
];

fn cone_step(index: usize) -> f32 {
    CONE_STEPS.get(index).map_or(1.0, |&v| v as f32 / 255.0)
}

/// What a spot light loses at `x` from the cone's edge (0) to its axis (1).
fn legacy_cone_loss(x: f32) -> f32 {
    let scaled = x.clamp(0.0, 1.0) * 63.0;
    let low = (scaled as usize).min(63);
    let fraction = scaled - low as f32;
    (1.0 - ((fraction * cone_step((low + 1).min(63))) as f64
        + cone_step(low) as f64 * (1.0 - fraction as f64))) as f32
}

/// The tables the bake's lights are evaluated with.
pub struct Tables {
    falloff: Vec<f32>,
    cone: Vec<f32>,
}

impl Default for Tables {
    fn default() -> Tables {
        Tables::new()
    }
}

impl Tables {
    pub fn new() -> Tables {
        let falloff = (0..FALLOFF_SAMPLES)
            .map(|k| legacy_falloff(k as f32 / (FALLOFF_SAMPLES - 1) as f32))
            .collect();
        // The cone's table is laid out by the reciprocal of the squared place in the cone, from
        // the axis (its last entry) to the edge.
        let n = CONE_SAMPLES as f64;
        let mut cone = vec![0f32; CONE_SAMPLES];
        for (k, entry) in cone.iter_mut().enumerate().take(CONE_SAMPLES - 1).skip(2) {
            let place = (((n - 1.0) / k as f64 + -1.0) / (n - 2.0)) as f32;
            *entry = legacy_cone_loss(place.sqrt());
        }
        cone[CONE_SAMPLES - 1] = 1.0;
        Tables { falloff, cone }
    }

    /// The distance falloff at a distance over the light's range.
    fn falloff(&self, distance: f32) -> f32 {
        let index = distance * FALLOFF_SAMPLES as f32;
        let low = (index as usize).min(FALLOFF_SAMPLES - 1);
        let high = (index as usize + 1).min(FALLOFF_SAMPLES - 1);
        let fraction = index - low as f32;
        (1.0 - fraction) * self.falloff[low] + fraction * self.falloff[high]
    }

    /// The spot cone's falloff at `place` from the cone's edge (0) to its axis (1).
    fn cone(&self, place: f32) -> f32 {
        let place = place.max(0.0);
        let index = (CONE_SAMPLES - 1) as f32 / (1.0 + place * place * (CONE_SAMPLES - 2) as f32);
        let low = (index as usize).min(CONE_SAMPLES - 1);
        let high = (index as usize + 1).min(CONE_SAMPLES - 1);
        let fraction = index - low as f32;
        1.0 - ((1.0 - fraction) * self.cone[low] + fraction * self.cone[high])
    }
}

/// What a light sends to a point.
#[derive(Clone, Copy, Debug)]
pub struct Arriving {
    /// The light's colour, attenuated and scaled by the surface's facing.
    pub color: [f32; 3],
    /// Towards the light, of unit length.
    pub direction: [f32; 3],
    /// How far the light is along `direction` (a directional light: beyond everything).
    pub distance: f32,
}

/// A directional light is this far away for its shadow rays.
pub const FAR: f32 = 1e27;

impl Light {
    /// The direction a soft shadow's ray of the sample at `position` takes towards the light
    /// (`arriving`'s), aimed at a point of a disk around it facing the sample: the direction
    /// times the light's distance (1 for a directional light) plus the disk point of `rnd` (a
    /// point of the unit square, mapped to the unit disk) times the radius, in a basis around
    /// the direction; of unit length.
    pub fn jittered(&self, arriving: &Arriving, position: [f32; 3], rnd: [f32; 2]) -> [f32; 3] {
        let l = arriving.direction;
        let distance = match self.kind {
            Kind::Directional => 1.0,
            _ if arriving.distance == FAR => {
                let d: [f32; 3] = std::array::from_fn(|k| self.position[k] - position[k]);
                (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt()
            }
            _ => arriving.distance,
        };
        // (The disk's radius: a directional light's one unit away is its angle in radians,
        // tests/projects/bakedbuffers `SoftSun`, `SoftMixed`.)
        let radius = self.shadow_size;
        let [dx, dy] = super::sampling::disk(rnd);
        let (b1, b2) = super::sampling::basis(l);
        let v: [f32; 3] = std::array::from_fn(|k| {
            l[k] * distance + (b1[k] * (radius * dx) + b2[k] * (radius * dy))
        });
        let length = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        v.map(|x| x / length)
    }
}
/// The smallest distance of a light sample (as the Editor's area lights have it).
const EPSILON: f32 = 1e-19;
use std::f32::consts::PI;

fn unit(v: [f32; 3]) -> [f32; 3] {
    let l = dot(v, v).sqrt();
    v.map(|x| x / l)
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// A point of a rectangle (its corner `s` and its sides `ex`, `ey`) sampled uniformly over the
/// solid angle it covers seen from `o`, for a point `uv` of the unit square, and that solid
/// angle (Urena, Fajardo and King's spherical rectangle sampling).
fn spherical_rectangle(
    s: [f32; 3],
    ex: [f32; 3],
    ey: [f32; 3],
    o: [f32; 3],
    uv: [f32; 2],
) -> ([f32; 3], f32) {
    let (u, v) = (uv[0], uv[1]);
    let exl = dot(ex, ex).sqrt();
    let eyl = dot(ey, ey).sqrt();
    let x = ex.map(|c| c / exl);
    let y = ey.map(|c| c / eyl);
    let mut z = cross(x, y);
    let d: [f32; 3] = std::array::from_fn(|k| s[k] - o[k]);
    let mut z0 = dot(d, z);
    if z0 > 0.0 {
        z = z.map(|c| -c);
        z0 = -z0;
    }
    let z0sq = z0 * z0;
    let x0 = dot(d, x);
    let y0 = dot(d, y);
    let x1 = x0 + exl;
    let y1 = y0 + eyl;
    let y0sq = y0 * y0;
    let y1sq = y1 * y1;
    let v00 = [x0, y0, z0];
    let v01 = [x0, y1, z0];
    let v10 = [x1, y0, z0];
    let v11 = [x1, y1, z0];
    let n0 = unit(cross(v00, v10));
    let n1 = unit(cross(v10, v11));
    let n2 = unit(cross(v11, v01));
    let n3 = unit(cross(v01, v00));
    let g0 = (-dot(n0, n1)).acos();
    let g1 = (-dot(n1, n2)).acos();
    let g2 = (-dot(n2, n3)).acos();
    let g3 = (-dot(n3, n0)).acos();
    let b0 = n0[2];
    let b1 = n2[2];
    let b0sq = b0 * b0;
    let k = 2.0 * PI - g2 - g3;
    let solid_angle = g0 + g1 - k;
    let au = u * solid_angle + k;
    let fu = (au.cos() * b0 - b1) / au.sin();
    let cu = (1.0 / (fu * fu + b0sq).sqrt() * if fu > 0.0 { 1.0 } else { -1.0 }).clamp(-1.0, 1.0);
    let xu = (-(cu * z0) / (1.0 - cu * cu).sqrt()).clamp(x0, x1);
    let d_ = (xu * xu + z0sq).sqrt();
    let h0 = y0 / (d_ * d_ + y0sq).sqrt();
    let h1 = y1 / (d_ * d_ + y1sq).sqrt();
    let hv = h0 + v * (h1 - h0);
    let hv2 = hv * hv;
    let yv = if hv2 < 1.0 - 0.0001 {
        (hv * d_) / (1.0 - hv2).sqrt()
    } else {
        y1
    };
    (
        std::array::from_fn(|c| o[c] + xu * x[c] + yv * y[c] + z0 * z[c]),
        solid_angle,
    )
}

/// A point this near a light takes its full colour whatever it faces.
const AT_THE_LIGHT: f32 = 1e-19;

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

impl Light {
    /// What the light sends to a point of a surface with the (shading) normal `normal`, before
    /// shadows; `None` where it sends nothing: behind the surface, beyond its range, outside
    /// its cone. `color` is the light's own or its indirect one.
    pub fn arriving(
        &self,
        tables: &Tables,
        color: [f32; 3],
        position: [f32; 3],
        normal: [f32; 3],
    ) -> Option<Arriving> {
        self.arriving_facing(tables, color, position, Some(normal))
    }

    /// What the light sends to a point that faces every way (a light probe's), before shadows:
    /// as [`Light::arriving`] without a surface to be behind or slanted to.
    pub fn arriving_around(
        &self,
        tables: &Tables,
        color: [f32; 3],
        position: [f32; 3],
    ) -> Option<Arriving> {
        self.arriving_facing(tables, color, position, None)
    }

    /// What the light sends to a point of a surface for a sample of `rnd` (a point of the
    /// unit square): an area light's from the point of its surface the sample picks
    /// ([`Light::area_arriving`]), any other light's as [`Light::arriving`].
    pub fn sampled(
        &self,
        tables: &Tables,
        color: [f32; 3],
        position: [f32; 3],
        normal: [f32; 3],
        rnd: [f32; 2],
    ) -> Option<Arriving> {
        if self.kind.is_area() {
            self.area_arriving(color, position, Some(normal), rnd)
        } else {
            self.arriving(tables, color, position, normal)
        }
    }

    /// As [`Light::sampled`] for a point that faces every way (a light probe's).
    pub fn sampled_around(
        &self,
        tables: &Tables,
        color: [f32; 3],
        position: [f32; 3],
        rnd: [f32; 2],
    ) -> Option<Arriving> {
        if self.kind.is_area() {
            self.area_arriving(color, position, None, rnd)
        } else {
            self.arriving_around(tables, color, position)
        }
    }

    /// What an area light sends to a point of a surface from the point of its own surface a
    /// sample picks: a rectangle's by its solid angle as seen from the point (sampled
    /// uniformly over that solid angle: [`spherical_rectangle`]) times the facing over pi; a
    /// disc's from a point sampled uniformly over its area, by the facing, the disc's own
    /// facing, its area over pi and the squared distance. Nothing behind the light, beyond its
    /// range, or where the sample fails. (The light emits along its forward axis; its height
    /// runs along its up axis.)
    pub fn area_arriving(
        &self,
        color: [f32; 3],
        position: [f32; 3],
        normal: Option<[f32; 3]>,
        rnd: [f32; 2],
    ) -> Option<Arriving> {
        let to_point: [f32; 3] = std::array::from_fn(|k| position[k] - self.position[k]);
        // (The light faces where its forward axis points.)
        if dot(self.forward, to_point) < 0.0 {
            return None;
        }
        if dot(to_point, to_point) > self.range * self.range {
            return None;
        }
        let tangent = unit(self.up);
        let (direction, distance, factor) = if self.kind == Kind::Rectangle {
            let back = self.forward.map(|v| -v);
            let bitangent = cross(back, tangent);
            let [width, height] = self.size;
            let corner: [f32; 3] = std::array::from_fn(|k| {
                self.position[k] - 0.5 * width * bitangent[k] - 0.5 * height * tangent[k]
            });
            let (point, solid_angle) = spherical_rectangle(
                corner,
                tangent.map(|v| v * height),
                bitangent.map(|v| v * width),
                position,
                rnd,
            );
            let v: [f32; 3] = std::array::from_fn(|k| point[k] - position[k]);
            let distance = dot(v, v).sqrt();
            if solid_angle.is_nan() || !(solid_angle > 0.0) || !(distance >= EPSILON) {
                return None;
            }
            let direction = v.map(|x| x / distance);
            let facing = normal.map_or(1.0, |n| dot(direction, n).max(0.0));
            (direction, distance, solid_angle * facing / PI)
        } else {
            let radius = self.size[0];
            let across = cross(self.forward, tangent);
            let r = rnd[0].sqrt();
            let theta = 2.0 * PI * rnd[1];
            let local = [theta.cos() * r * radius, theta.sin() * r * radius];
            let point: [f32; 3] = std::array::from_fn(|k| {
                self.position[k] + local[0] * tangent[k] + local[1] * across[k]
            });
            let v: [f32; 3] = std::array::from_fn(|k| point[k] - position[k]);
            let distance = dot(v, v).sqrt();
            if !(distance >= EPSILON) {
                return None;
            }
            let direction = v.map(|x| x / distance);
            let facing = normal.map_or(1.0, |n| dot(direction, n).max(0.0));
            let towards = -dot(self.forward, direction);
            (
                direction,
                distance,
                facing * radius * radius * towards / (distance * distance),
            )
        };
        Some(Arriving {
            color: color.map(|c| c * factor),
            direction,
            distance,
        })
    }

    /// A directional light's cookie at a point: the point's place on the light's plane through
    /// its position (right and up axes) over the Cookie Size, tiled where it repeats, nothing
    /// cut off outside one tile where it does not.
    fn directional_cookie(&self, cookie: &Cookie, position: [f32; 3]) -> f32 {
        let toward = self.forward.map(|v| -v);
        let offset: [f32; 3] = std::array::from_fn(|k| position[k] - self.position[k]);
        let along = dot(toward, offset);
        let projected: [f32; 3] = std::array::from_fn(|k| offset[k] + along * toward[k]);
        let across = cross(toward, self.up);
        let scale = DIRECTIONAL_COOKIE_SCALE / cookie.size;
        let mut uv = [
            dot(projected, across.map(|v| v * scale)) * 0.5 + 0.5,
            dot(projected, self.up.map(|v| v * scale)) * 0.5 + 0.5,
        ];
        if cookie.repeat {
            uv = uv.map(|v| v - v.floor());
        }
        if uv.iter().all(|v| (0.0..=1.0).contains(v)) {
            cookie.sample(0, uv)
        } else {
            1.0
        }
    }

    /// A spot light's cookie along `direction` (toward the light): its square spans the cone
    /// (the tangent of half its angle); none outside the square or behind the light.
    fn spot_cookie(
        &self,
        cookie: &Cookie,
        direction: [f32; 3],
        along: f32,
        cone: f32,
    ) -> Option<f32> {
        let toward = self.forward.map(|v| -v);
        let projected: [f32; 3] = std::array::from_fn(|k| toward[k] - direction[k] / along);
        let across = cross(toward, self.up);
        let scale = cone / (1.0 - cone * cone).sqrt();
        let uv = [
            dot(projected, across.map(|v| v * scale)),
            dot(projected, self.up.map(|v| v * scale)),
        ];
        // (At right angles to the axis, or not a number: none.)
        if !(uv[0].abs() <= 1.0 && uv[1].abs() <= 1.0 && along > 0.0) {
            return None;
        }
        Some(cookie.sample(0, uv.map(|v| v * 0.5 + 0.5)))
    }

    /// A point light's cube cookie along `outward` (from the light): the face its largest
    /// component in the light's frame (right, up, forward) picks.
    fn point_cookie(&self, cookie: &Cookie, outward: [f32; 3]) -> f32 {
        let d = [
            dot(outward, cross(self.up, self.forward)),
            dot(outward, self.up),
            dot(outward, self.forward),
        ];
        let a = d.map(f32::abs);
        let (slice, uv) = if a[0] >= a[1] && a[0] >= a[2] {
            (
                if d[0] >= 0.0 { 0 } else { 1 },
                [-d[2] / d[0], -d[1] / a[0]],
            )
        } else if a[1] >= a[2] {
            (if d[1] >= 0.0 { 2 } else { 3 }, [d[0] / a[1], d[2] / d[1]])
        } else {
            (if d[2] >= 0.0 { 4 } else { 5 }, [d[0] / d[2], -d[1] / a[2]])
        };
        cookie.sample(slice, uv.map(|v| v * 0.5 + 0.5))
    }

    fn arriving_facing(
        &self,
        tables: &Tables,
        color: [f32; 3],
        position: [f32; 3],
        normal: Option<[f32; 3]>,
    ) -> Option<Arriving> {
        if self.kind.is_area() {
            // (An area light is sampled: [`Light::sampled`].)
            return None;
        }
        if self.kind == Kind::Directional {
            let direction = self.forward.map(|v| -v);
            let facing = normal.map_or(1.0, |n| dot(n, direction));
            // (Not a number is not above zero.)
            if !(facing > 0.0) {
                return None;
            }
            let through = self
                .cookie
                .as_ref()
                .map_or(1.0, |c| self.directional_cookie(c, position));
            return Some(Arriving {
                color: color.map(|c| c * facing * through),
                direction,
                distance: FAR,
            });
        }
        let to_light = [
            self.position[0] - position[0],
            self.position[1] - position[1],
            self.position[2] - position[2],
        ];
        let distance = dot(to_light, to_light).sqrt();
        if !(distance < self.range) {
            return None;
        }
        if distance < AT_THE_LIGHT {
            let at = match self.falloff {
                Falloff::Legacy => tables.falloff(0.0),
                Falloff::InverseSquared => 1.0 / 1e-4,
            };
            return Some(Arriving {
                color: color.map(|c| c * at),
                direction: [0.0; 3],
                distance,
            });
        }
        let direction = to_light.map(|v| v / distance);
        let facing = normal.map_or(1.0, |n| dot(n, direction).max(0.0));
        if !(facing > 0.0) {
            return None;
        }
        let dist_atten = match self.falloff {
            Falloff::Legacy => tables.falloff(distance / self.range),
            Falloff::InverseSquared => inverse_squared_lut(distance / self.range, self.range),
        };
        let mut scale = facing * dist_atten;
        if self.kind == Kind::Spot {
            let cone = (self.cone_angle * 0.5).cos();
            let along = dot(direction, self.forward.map(|v| -v));
            if let Some(cookie) = &self.cookie {
                // A cookie takes the cone's falloff's place: its square spans the cone.
                scale *= self.spot_cookie(cookie, direction, along, cone)?;
            } else {
                match self.angular_falloff {
                    AngularFalloff::Lut => {
                        if !(along >= cone) {
                            return None;
                        }
                        scale *= tables.cone((along - cone) / (1.0 - cone));
                    }
                    AngularFalloff::AnalyticAndInnerAngle => {
                        if !(along > cone) {
                            return None;
                        }
                        let inner_cos = (self.inner_cone_angle * 0.5).cos();
                        let denom = inner_cos - cone;
                        let t = if denom > 1e-6 {
                            ((along - cone) / denom).clamp(0.0, 1.0)
                        } else {
                            1.0
                        };
                        scale *= t * t;
                    }
                }
            }
        } else if let Some(cookie) = &self.cookie {
            scale *= self.point_cookie(cookie, to_light.map(|v| -v));
        }
        Some(Arriving {
            color: color.map(|c| c * scale),
            direction,
            distance,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn light(kind: Kind) -> Light {
        Light {
            cookie: None,
            kind,
            mode: Mode::Baked,
            color: [1.0; 3],
            indirect_color: [1.0; 3],
            position: [0.0, 2.0, 0.0],
            // Pointing down.
            forward: [0.0, -1.0, 0.0],
            right: [1.0, 0.0, 0.0],
            range: 10.0,
            cone_angle: 1.0,
            inner_cone_angle: 0.0,
            falloff: Falloff::Legacy,
            angular_falloff: AngularFalloff::Lut,
            casts_shadows: true,
            shadow_size: 0.0,
            up: [0.0, 0.0, 1.0],
            size: [0.0; 2],
        }
    }

    fn near(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-5
    }

    #[test]
    fn a_soft_shadows_ray_aims_at_a_point_of_the_disk_around_the_light() {
        let mut point = light(Kind::Point);
        let arriving = Arriving {
            color: [1.0; 3],
            direction: [0.0, 1.0, 0.0],
            distance: 2.0,
        };
        // The middle of the square is the middle of the disk: the light's own direction.
        assert_eq!(
            point.jittered(&arriving, [0.0; 3], [0.5, 0.5]),
            [0.0, 1.0, 0.0]
        );
        // A corner of the square is the disk's edge: the radius beside the light, 2 away.
        point.shadow_size = 0.5;
        let d = point.jittered(&arriving, [0.0; 3], [1.0, 0.5]);
        let sideways = (d[0] * d[0] + d[2] * d[2]).sqrt();
        assert!(near(sideways / d[1], 0.25), "{d:?}");
        // A directional light's disk lies one unit away: its angle in radians.
        let mut sun = light(Kind::Directional);
        sun.shadow_size = 0.1;
        let far = Arriving {
            distance: FAR,
            ..arriving
        };
        let d = sun.jittered(&far, [0.0; 3], [1.0, 0.5]);
        let sideways = (d[0] * d[0] + d[2] * d[2]).sqrt();
        assert!(near(sideways / d[1], 0.1), "{d:?}");
    }

    #[test]
    fn an_area_lights_sample_lights_a_point_by_its_solid_angle_or_its_area() {
        // A disc of radius 0.1, 2 above a surface facing it: its middle sample sends the
        // radius squared over the distance squared (both facings 1).
        let mut disc = light(Kind::Disc);
        disc.size = [0.1, 0.0];
        let a = disc
            .area_arriving([1.0; 3], [0.0; 3], Some([0.0, 1.0, 0.0]), [0.0, 0.0])
            .unwrap();
        assert!(
            near(a.color[0], 0.01 / 4.0) && near(a.distance, 2.0),
            "{a:?}"
        );
        assert!(near(a.direction[1], 1.0));
        // A small square, 2 above: about its area over pi times the distance squared.
        let mut rect = light(Kind::Rectangle);
        rect.size = [0.1, 0.1];
        let a = rect
            .area_arriving([1.0; 3], [0.0; 3], Some([0.0, 1.0, 0.0]), [0.5, 0.5])
            .unwrap();
        assert!((a.color[0] - 0.01 / (PI * 4.0)).abs() < 1e-5, "{a:?}");
        // Nothing behind the light, beyond its range or without a sample.
        assert!(
            rect.area_arriving(
                [1.0; 3],
                [0.0, 3.0, 0.0],
                Some([0.0, -1.0, 0.0]),
                [0.5, 0.5]
            )
            .is_none()
        );
        rect.range = 1.0;
        assert!(
            rect.area_arriving([1.0; 3], [0.0; 3], Some([0.0, 1.0, 0.0]), [0.5, 0.5])
                .is_none()
        );
        // Not lit as a point light is.
        assert!(
            rect.arriving(&Tables::new(), [1.0; 3], [0.0; 3], [0.0, 1.0, 0.0])
                .is_none()
        );
    }

    fn cookie(
        width: usize,
        height: usize,
        slices: usize,
        repeat: bool,
        alpha: Vec<u8>,
    ) -> Option<std::sync::Arc<Cookie>> {
        Some(std::sync::Arc::new(Cookie {
            width,
            height,
            slices,
            repeat,
            alpha,
            size: 2.0,
        }))
    }

    #[test]
    fn a_cookie_is_read_between_its_texels_and_half_a_texel_inside_its_edges() {
        let c = cookie(2, 1, 1, false, vec![0, 255]).unwrap();
        assert!(near(c.sample(0, [0.5, 0.5]), 0.5));
        // Up to the texels' middles, no further.
        assert_eq!(c.sample(0, [0.0, 0.5]), 0.0);
        assert_eq!(c.sample(0, [1.0, 0.5]), 1.0);
        assert!(near(c.sample(0, [0.375, 0.5]), 0.25));
    }

    #[test]
    fn a_spot_lights_cookie_takes_its_cones_place() {
        let tables = Tables::new();
        let mut spot = light(Kind::Spot);
        // A cone of 90 degrees: the cookie's square reaches one unit aside at two below.
        spot.cone_angle = std::f32::consts::FRAC_PI_2;
        spot.cookie = cookie(2, 2, 1, false, vec![255, 255, 255, 255]);
        let below = [0.0, 0.0, 0.0];
        // Outside the cone, inside the square's corner: lit through the cookie.
        let corner = [1.6, 0.0, 1.6];
        let plain = {
            let mut p = spot.clone();
            p.cookie = None;
            p
        };
        assert!(plain.arriving_around(&tables, [1.0; 3], corner).is_none());
        let lit = spot.arriving_around(&tables, [1.0; 3], corner).unwrap();
        let at = spot.arriving_around(&tables, [1.0; 3], below).unwrap();
        assert!(lit.color[0] > 0.0 && at.color[0] > 0.0);
        // At right angles to its axis (level with it): no light, not a number.
        assert!(
            spot.arriving_around(&tables, [1.0; 3], [2.0, 2.0, 0.0])
                .is_none()
        );
        // Beyond the square: dark.
        assert!(
            spot.arriving_around(&tables, [1.0; 3], [2.5, 0.0, 0.0])
                .is_none()
        );
        // A cookie of half alpha halves the light, the cone's falloff not taken.
        spot.cookie = cookie(1, 1, 1, false, vec![51]);
        let dimmed = spot.arriving_around(&tables, [1.0; 3], below).unwrap();
        assert!(near(dimmed.color[0], at.color[0] * 0.2));
    }

    #[test]
    fn a_directional_cookie_repeats_by_its_size_or_ends_at_its_tile() {
        let tables = Tables::new();
        let mut sun = light(Kind::Directional);
        sun.position = [0.0; 3];
        // A cookie of two columns, dark on the left: the right axis is +x for a sun pointing down
        // with up +z.
        sun.cookie = cookie(2, 1, 1, true, vec![0, 255]);
        let at = |sun: &Light, x: f32| {
            sun.arriving_around(&tables, [1.0; 3], [x, 0.0, 0.0])
                .unwrap()
                .color[0]
        };
        // One tile is the Cookie Size (2) wide, centred on the light.
        assert_eq!(at(&sun, -0.9), 0.0);
        assert_eq!(at(&sun, 0.9), 1.0);
        assert_eq!(at(&sun, 0.9 + 2.0), at(&sun, 0.9));
        // Clamped: outside the tile the light is not cut.
        sun.cookie = cookie(2, 1, 1, false, vec![0, 0]);
        assert_eq!(at(&sun, 0.5), 0.0);
        assert_eq!(at(&sun, 1.5), 1.0);
    }

    #[test]
    fn a_point_lights_cube_cookie_takes_the_face_its_direction_picks() {
        let tables = Tables::new();
        let mut bulb = light(Kind::Point);
        // Faces +x, -x, +y, -y, +z, -z of the light's frame (right, up, forward), each its own
        // alpha.
        let alpha: Vec<u8> = (0..6u8).map(|f| 40 * (f + 1)).collect();
        bulb.cookie = cookie(1, 1, 6, false, alpha);
        let plain = {
            let mut p = bulb.clone();
            p.cookie = None;
            p
        };
        // The light at (0, 2, 0) points down (forward -y), up +z, right +x.
        for (point, face) in [
            ([1.5, 2.0, 0.0], 0usize),
            ([-1.5, 2.0, 0.0], 1),
            ([0.0, 2.0, 1.5], 2),
            ([0.0, 2.0, -1.5], 3),
            ([0.0, 0.5, 0.0], 4),
            ([0.0, 3.5, 0.0], 5),
        ] {
            let lit = bulb
                .arriving_around(&tables, [1.0; 3], point)
                .unwrap()
                .color[0];
            let full = plain
                .arriving_around(&tables, [1.0; 3], point)
                .unwrap()
                .color[0];
            assert!(
                near(lit, full * (40 * (face + 1)) as f32 / 255.0),
                "{point:?}"
            );
        }
    }

    #[test]
    fn urp_inverse_squared_and_analytic_inner_angle_falloff() {
        let tables = Tables::new();
        let mut pt = light(Kind::Point);
        pt.falloff = Falloff::InverseSquared;
        pt.range = 5.5;
        pt.position = [0.0, 2.0, 0.0];
        // At distance 2.0 straight below: 1024-sample LUT of (1 - (d/R)^4)^2 / max(d^2, 1e-4).
        let a = pt
            .arriving(&tables, [1.0; 3], [0.0, 0.0, 0.0], [0.0, 1.0, 0.0])
            .unwrap();
        let expected = inverse_squared_lut(2.0 / 5.5, 5.5);
        assert!(
            near(a.color[0], expected),
            "got {}, expected {expected}",
            a.color[0]
        );
        // LUT evaluation matches analytic within ~0.25% (1024/1023 indexing).
        let u = 2.0f32 / 5.5;
        let analytic = (1.0 - u.powi(4)).powi(2) / 4.0;
        assert!((a.color[0] - analytic).abs() / analytic < 0.003);
        // Beyond range: none.
        assert!(
            pt.arriving(&tables, [1.0; 3], [6.0, 2.0, 0.0], [-1.0, 0.0, 0.0])
                .is_none()
        );

        // Spot light with AnalyticAndInnerAngle: 64° outer, 24° inner.
        let mut spot = light(Kind::Spot);
        spot.falloff = Falloff::InverseSquared;
        spot.angular_falloff = AngularFalloff::AnalyticAndInnerAngle;
        spot.cone_angle = 64f32.to_radians();
        spot.inner_cone_angle = 24f32.to_radians();
        spot.range = 7.0;
        spot.position = [0.0, 2.0, 0.0];
        spot.forward = [0.0, -1.0, 0.0];
        // Inside inner cone (0°): angular factor = 1.0.
        let center = spot
            .arriving(&tables, [1.0; 3], [0.0, 0.0, 0.0], [0.0, 1.0, 0.0])
            .unwrap();
        assert!(near(center.color[0], inverse_squared_lut(2.0 / 7.0, 7.0)));
        // Mid-penumbra (22° off axis): t = (cos 22° - cos 32°) / (cos 12° - cos 32°), factor = t^2.
        let x = 2.0 * 22f32.to_radians().tan();
        let mid = spot
            .arriving(&tables, [1.0; 3], [x, 0.0, 0.0], [0.0, 1.0, 0.0])
            .unwrap();
        let d2 = 4.0 + x * x;
        let dist = d2.sqrt();
        let cos_a = 2.0 / dist;
        let cos_o = 32f32.to_radians().cos();
        let cos_i = 12f32.to_radians().cos();
        let t = ((cos_a - cos_o) / (cos_i - cos_o)).clamp(0.0, 1.0);
        let exp_mid = cos_a * inverse_squared_lut(dist / 7.0, 7.0) * t * t;
        assert!(
            near(mid.color[0], exp_mid),
            "got {}, expected {exp_mid}",
            mid.color[0]
        );
        // Outside outer cone (35°): none.
        let x_out = 2.0 * 35f32.to_radians().tan();
        assert!(
            spot.arriving(&tables, [1.0; 3], [x_out, 0.0, 0.0], [0.0, 1.0, 0.0])
                .is_none()
        );
    }
}
