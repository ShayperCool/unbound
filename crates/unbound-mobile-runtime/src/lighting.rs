//! Shared mobile 3D lighting uniforms, dynamic light selection, and tightly-fitted directional
//! shadow orthographic frustum construction.

/// Maximum local (point / spot) lights packed into `SceneLightingUniform` (Android lit 3D shader).
pub const MAX_LOCAL_LIGHTS: usize = 4;

/// Maximum unified lights packed into `MobileLightData` frame array (iOS mobile uber shader).
pub const MAX_MOBILE_LIGHTS: usize = 8;

/// A single local (point or spot) light packed for `SceneLightingUniform` (48 bytes, std140).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct LocalLightUniform {
    /// `xyz` = world position, `w` = range (`<= 0` disables slot).
    pub pos_range: [f32; 4],
    /// `rgb` = linear color * intensity, `w` = type (`0.0` = Point, `1.0` = Spot).
    pub color_type: [f32; 4],
    /// `xyz` = normalized spot forward direction (light -> target), `w` = `cos(outerHalfAngle)`.
    pub spot_dir_outer: [f32; 4],
}

/// Per-camera-pass 3D lighting, ambient, fog, and directional shadow parameters (416 bytes, std140).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SceneLightingUniform {
    /// `xyz` = camera world position, `w` = unused.
    pub camera_pos: [f32; 4],
    /// `rgb` = linear sky/flat ambient color * intensity, `w` = mode (`0`=Flat, `1`=Trilight, `2`=Skybox).
    pub ambient_sky: [f32; 4],
    /// `rgb` = linear equator ambient color * intensity, `w` = unused.
    pub ambient_equator: [f32; 4],
    /// `rgb` = linear ground ambient color * intensity, `w` = unused.
    pub ambient_ground: [f32; 4],
    /// `xyz` = normalized direction TO primary directional light, `w` = `1.0` if enabled else `0.0`.
    pub dir_light_dir: [f32; 4],
    /// `rgb` = linear directional light color * intensity, `w` = shadow strength (`0..=1`).
    pub dir_light_color: [f32; 4],
    /// `rgb` = linear fog color, `w` = fog mode (`0`=Off, `1`=Linear, `2`=Exp, `3`=Exp2).
    pub fog_color: [f32; 4],
    /// `x` = fog start, `y` = fog end, `z` = fog density, `w` = active local light count (`0..=4`).
    pub fog_params: [f32; 4],
    /// Directional light orthographic view-projection matrix (column-major, clip Z in `[0, 1]`).
    pub shadow_vp: [f32; 16],
    /// `x` = depth bias, `y` = normal bias, `z` = `1.0 / shadow_map_size`, `w` = `1.0` if shadows enabled.
    pub shadow_params: [f32; 4],
    /// Up to 4 closest enabled point/spot lights.
    pub local_lights: [LocalLightUniform; MAX_LOCAL_LIGHTS],
    /// `cos(innerHalfAngle)` for each of the 4 local lights.
    pub local_spot_inner: [f32; 4],
}

impl Default for SceneLightingUniform {
    fn default() -> Self {
        Self {
            camera_pos: [0.0, 0.0, 0.0, 0.0],
            ambient_sky: [0.212, 0.227, 0.259, 2.0],
            ambient_equator: [0.114, 0.125, 0.133, 0.0],
            ambient_ground: [0.047, 0.043, 0.035, 0.0],
            dir_light_dir: [0.45, 0.80, 0.40, 0.0],
            dir_light_color: [0.0, 0.0, 0.0, 0.0],
            fog_color: [0.5, 0.5, 0.5, 0.0],
            fog_params: [0.0, 300.0, 0.01, 0.0],
            shadow_vp: [
                1.0, 0.0, 0.0, 0.0, //
                0.0, 1.0, 0.0, 0.0, //
                0.0, 0.0, 1.0, 0.0, //
                0.0, 0.0, 0.0, 1.0,
            ],
            shadow_params: [0.002, 0.02, 1.0 / 2048.0, 0.0],
            local_lights: [LocalLightUniform::default(); MAX_LOCAL_LIGHTS],
            local_spot_inner: [1.0; 4],
        }
    }
}

const _: () = assert!(std::mem::size_of::<SceneLightingUniform>() == 416);

/// Active directional, point, or spot light matching WGSL `LightData` (48 bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct MobileLightData {
    /// `xyz` = position (point/spot) or direction toward light (directional); `w` = 0 dir, 1 point, 2 spot.
    pub pos_type: [f32; 4],
    /// `xyz` = forward direction (spot/dir), `w` = range.
    pub dir_range: [f32; 4],
    /// `rgb` = linear color * intensity, `w` = cos(spot_half_angle).
    pub color_intensity: [f32; 4],
}

const _: () = assert!(std::mem::size_of::<MobileLightData>() == 48);

/// Blittable raw light input passed from `Unbound.MobileHost` to native light selection & packing.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct RawSceneLight {
    /// `0` = Directional, `1` = Point, `2` = Spot.
    pub light_type: i32,
    pub is_sun: i32,
    pub casts_shadows: i32,
    pub _pad: i32,
    pub position: [f32; 3],
    pub range: f32,
    pub forward: [f32; 3],
    pub intensity: f32,
    /// Pre-multiplied linear RGB (`color.linear * intensity`).
    pub linear_color: [f32; 3],
    pub spot_angle_deg: f32,
    pub inner_spot_angle_deg: f32,
    pub shadow_strength: f32,
    pub shadow_bias: f32,
    pub shadow_normal_bias: f32,
}

/// Blittable ambient + fog + shadow bounds input passed from `Unbound.MobileHost`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SceneLightingInput {
    pub cam_pos: [f32; 3],
    pub has_shadow_bounds: i32,
    pub cam_forward: [f32; 3],
    pub ambient_mode: i32,
    pub ambient_sky: [f32; 3],
    pub ambient_intensity: f32,
    pub ambient_equator: [f32; 3],
    pub fog_mode: i32,
    pub ambient_ground: [f32; 3],
    pub fog_start: f32,
    pub fog_color: [f32; 3],
    pub fog_end: f32,
    pub shadow_min: [f32; 3],
    pub fog_density: f32,
    pub shadow_max: [f32; 3],
    pub _pad: f32,
}

const _: () = assert!(std::mem::size_of::<RawSceneLight>() == 80);
const _: () = assert!(std::mem::size_of::<SceneLightingInput>() == 128);

/// Expands `[out_min, out_max]` with a shadow caster's world bounds clamped within `max_dist` of
/// `cam_pos` so large floor planes do not blow out directional shadow texel density.
pub fn accumulate_shadow_caster_bounds(
    bounds_min: [f32; 3],
    bounds_max: [f32; 3],
    cam_pos: [f32; 3],
    max_dist: f32,
    has_bounds: &mut bool,
    out_min: &mut [f32; 3],
    out_max: &mut [f32; 3],
) {
    if !bounds_min.iter().all(|v| v.is_finite()) || !bounds_max.iter().all(|v| v.is_finite()) {
        return;
    }
    let half_span = max_dist.clamp(10.0, 80.0);
    let mut bmin = [0.0f32; 3];
    let mut bmax = [0.0f32; 3];
    for i in 0..3 {
        let lo = cam_pos[i] - half_span;
        let hi = cam_pos[i] + half_span;
        bmin[i] = bounds_min[i].clamp(lo, hi);
        bmax[i] = bounds_max[i].clamp(lo, hi);
    }
    if !*has_bounds {
        *out_min = bmin;
        *out_max = bmax;
        *has_bounds = true;
    } else {
        for i in 0..3 {
            if bmin[i] < out_min[i] {
                out_min[i] = bmin[i];
            }
            if bmax[i] > out_max[i] {
                out_max[i] = bmax[i];
            }
        }
    }
}

#[inline]
fn vec3_dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

#[inline]
fn vec3_cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

#[inline]
fn vec3_normalize(v: [f32; 3], fallback: [f32; 3]) -> [f32; 3] {
    let len_sq = vec3_dot(v, v);
    if len_sq > 1e-10 {
        let inv = len_sq.sqrt().recip();
        [v[0] * inv, v[1] * inv, v[2] * inv]
    } else {
        fallback
    }
}

/// Multiplies two column-major 4x4 matrices (`a * b`).
#[inline]
fn mat4_mul(a: &[f32; 16], b: &[f32; 16]) -> [f32; 16] {
    let mut out = [0.0f32; 16];
    for col in 0..4 {
        for row in 0..4 {
            out[col * 4 + row] = a[row] * b[col * 4]
                + a[4 + row] * b[col * 4 + 1]
                + a[8 + row] * b[col * 4 + 2]
                + a[12 + row] * b[col * 4 + 3];
        }
    }
    out
}

/// Builds a tightly-fitted column-major orthographic WGPU shadow view-projection matrix
/// (clip Z in `[0, 1]`) enclosing the shadow-casting world AABB along `dir_to_light`.
pub fn build_directional_shadow_matrix(
    dir_to_light: [f32; 3],
    bounds_min: [f32; 3],
    bounds_max: [f32; 3],
) -> [f32; 16] {
    let center = [
        0.5 * (bounds_min[0] + bounds_max[0]),
        0.5 * (bounds_min[1] + bounds_max[1]),
        0.5 * (bounds_min[2] + bounds_max[2]),
    ];
    let extents = [
        0.5 * (bounds_max[0] - bounds_min[0]),
        0.5 * (bounds_max[1] - bounds_min[1]),
        0.5 * (bounds_max[2] - bounds_min[2]),
    ];
    let radius = vec3_dot(extents, extents).sqrt().max(2.0);

    let up = if dir_to_light[1].abs() > 0.95 {
        [0.0, 0.0, 1.0]
    } else {
        [0.0, 1.0, 0.0]
    };
    let right = vec3_normalize(vec3_cross(up, dir_to_light), [1.0, 0.0, 0.0]);
    let ortho_up = vec3_normalize(vec3_cross(dir_to_light, right), [0.0, 1.0, 0.0]);

    let eye = [
        center[0] + dir_to_light[0] * (radius + 10.0),
        center[1] + dir_to_light[1] * (radius + 10.0),
        center[2] + dir_to_light[2] * (radius + 10.0),
    ];

    // Column-major view matrix.
    let view = [
        right[0],
        ortho_up[0],
        dir_to_light[0],
        0.0,
        right[1],
        ortho_up[1],
        dir_to_light[1],
        0.0,
        right[2],
        ortho_up[2],
        dir_to_light[2],
        0.0,
        -vec3_dot(right, eye),
        -vec3_dot(ortho_up, eye),
        -vec3_dot(dir_to_light, eye),
        1.0,
    ];

    let mut min_x = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    let mut min_z = f32::INFINITY;
    let mut max_z = f32::NEG_INFINITY;

    for cx in 0..2 {
        let px = if cx == 0 {
            bounds_min[0]
        } else {
            bounds_max[0]
        };
        for cy in 0..2 {
            let py = if cy == 0 {
                bounds_min[1]
            } else {
                bounds_max[1]
            };
            for cz in 0..2 {
                let pz = if cz == 0 {
                    bounds_min[2]
                } else {
                    bounds_max[2]
                };
                let lx = view[0] * px + view[4] * py + view[8] * pz + view[12];
                let ly = view[1] * px + view[5] * py + view[9] * pz + view[13];
                let lz = view[2] * px + view[6] * py + view[10] * pz + view[14];
                if lx < min_x {
                    min_x = lx;
                }
                if lx > max_x {
                    max_x = lx;
                }
                if ly < min_y {
                    min_y = ly;
                }
                if ly > max_y {
                    max_y = ly;
                }
                if lz < min_z {
                    min_z = lz;
                }
                if lz > max_z {
                    max_z = lz;
                }
            }
        }
    }

    let pad = (radius * 0.08).max(1.0);
    min_x -= pad;
    max_x += pad;
    min_y -= pad;
    max_y += pad;
    let near = (-max_z - pad * 4.0).max(0.1);
    let far = (-min_z + pad * 2.0).max(near + 1.0);

    let inv_w = 1.0 / (max_x - min_x).max(0.01);
    let inv_h = 1.0 / (max_y - min_y).max(0.01);
    let inv_d = 1.0 / (near - far);

    let proj = [
        2.0 * inv_w,
        0.0,
        0.0,
        0.0,
        0.0,
        2.0 * inv_h,
        0.0,
        0.0,
        0.0,
        0.0,
        inv_d,
        0.0,
        -(max_x + min_x) * inv_w,
        -(max_y + min_y) * inv_h,
        near * inv_d,
        1.0,
    ];

    mat4_mul(&proj, &view)
}

/// Selects primary directional light + up to 4 closest local lights, computes the directional
/// shadow frustum, and packs `SceneLightingUniform` with zero heap allocation.
pub fn build_scene_lighting_uniform(
    input: &SceneLightingInput,
    lights: &[RawSceneLight],
) -> SceneLightingUniform {
    let mut u = SceneLightingUniform {
        camera_pos: [input.cam_pos[0], input.cam_pos[1], input.cam_pos[2], 0.0],
        ..Default::default()
    };

    // 1. Ambient lighting (`0`=Skybox, `1`=Trilight, `3`=Flat matching UnityEngine.Rendering.AmbientMode).
    let amb_i = input.ambient_intensity.max(0.0);
    match input.ambient_mode {
        3 => {
            u.ambient_sky = [
                input.ambient_sky[0],
                input.ambient_sky[1],
                input.ambient_sky[2],
                0.0,
            ];
            u.ambient_equator = [
                input.ambient_sky[0],
                input.ambient_sky[1],
                input.ambient_sky[2],
                0.0,
            ];
            u.ambient_ground = [
                input.ambient_sky[0],
                input.ambient_sky[1],
                input.ambient_sky[2],
                0.0,
            ];
        }
        1 => {
            u.ambient_sky = [
                input.ambient_sky[0],
                input.ambient_sky[1],
                input.ambient_sky[2],
                1.0,
            ];
            u.ambient_equator = [
                input.ambient_equator[0],
                input.ambient_equator[1],
                input.ambient_equator[2],
                0.0,
            ];
            u.ambient_ground = [
                input.ambient_ground[0],
                input.ambient_ground[1],
                input.ambient_ground[2],
                0.0,
            ];
        }
        _ => {
            u.ambient_sky = [
                input.ambient_sky[0] * amb_i,
                input.ambient_sky[1] * amb_i,
                input.ambient_sky[2] * amb_i,
                2.0,
            ];
            u.ambient_equator = [
                input.ambient_equator[0] * amb_i,
                input.ambient_equator[1] * amb_i,
                input.ambient_equator[2] * amb_i,
                0.0,
            ];
            u.ambient_ground = [
                input.ambient_ground[0] * amb_i,
                input.ambient_ground[1] * amb_i,
                input.ambient_ground[2] * amb_i,
                0.0,
            ];
        }
    }

    // 2. Primary directional light (sun first, else brightest directional) + 4 closest point/spot lights.
    let mut primary_dir: Option<&RawSceneLight> = None;
    let mut best_dir_intensity = -1.0f32;
    for l in lights {
        if l.light_type == 0 && l.is_sun != 0 && l.intensity > 0.0001 {
            primary_dir = Some(l);
            break;
        }
    }

    let focus = [
        input.cam_pos[0] + input.cam_forward[0] * 8.0,
        input.cam_pos[1] + input.cam_forward[1] * 8.0,
        input.cam_pos[2] + input.cam_forward[2] * 8.0,
    ];
    let mut local_slots: [Option<&RawSceneLight>; MAX_LOCAL_LIGHTS] = [None; MAX_LOCAL_LIGHTS];
    let mut local_dists = [f32::INFINITY; MAX_LOCAL_LIGHTS];
    let mut local_count = 0usize;

    for l in lights {
        if l.intensity <= 0.0001 {
            continue;
        }
        if l.light_type == 0 {
            if primary_dir.is_none() && l.intensity > best_dir_intensity {
                best_dir_intensity = l.intensity;
                primary_dir = Some(l);
            }
        } else if (l.light_type == 1 || l.light_type == 2) && l.range > 0.001 {
            let dx = l.position[0] - focus[0];
            let dy = l.position[1] - focus[1];
            let dz = l.position[2] - focus[2];
            let sqr_dist = dx * dx + dy * dy + dz * dz;
            let limit = (local_count + 1).min(MAX_LOCAL_LIGHTS);
            let mut insert_at = None;
            for slot in 0..limit {
                if sqr_dist < local_dists[slot] {
                    insert_at = Some(slot);
                    break;
                }
            }
            if let Some(pos) = insert_at {
                let mut shift = local_count.min(MAX_LOCAL_LIGHTS - 1);
                while shift > pos {
                    local_slots[shift] = local_slots[shift - 1];
                    local_dists[shift] = local_dists[shift - 1];
                    shift -= 1;
                }
                local_slots[pos] = Some(l);
                local_dists[pos] = sqr_dist;
                if local_count < MAX_LOCAL_LIGHTS {
                    local_count += 1;
                }
            }
        }
    }

    if let Some(dir) = primary_dir {
        let to_light = vec3_normalize(
            [-dir.forward[0], -dir.forward[1], -dir.forward[2]],
            vec3_normalize([0.45, 0.80, 0.40], [0.0, 1.0, 0.0]),
        );
        u.dir_light_dir = [to_light[0], to_light[1], to_light[2], 1.0];
        u.dir_light_color = [
            dir.linear_color[0],
            dir.linear_color[1],
            dir.linear_color[2],
            0.0,
        ];
        if dir.casts_shadows != 0 && dir.shadow_strength > 0.001 && input.has_shadow_bounds != 0 {
            u.dir_light_color[3] = dir.shadow_strength.clamp(0.0, 1.0);
            u.shadow_params = [
                (dir.shadow_bias * 0.04).clamp(0.0005, 0.01),
                (dir.shadow_normal_bias * 0.08).clamp(0.0, 0.25),
                1.0 / 2048.0,
                1.0,
            ];
            u.shadow_vp =
                build_directional_shadow_matrix(to_light, input.shadow_min, input.shadow_max);
        }
    }

    for (i, slot) in local_slots.iter().enumerate().take(local_count) {
        if let Some(l) = slot {
            let fwd = vec3_normalize(l.forward, [0.0, 0.0, 1.0]);
            let outer_half_deg = (l.spot_angle_deg * 0.5).clamp(1.0, 89.0);
            let outer_half_rad = outer_half_deg.to_radians();
            let inner_deg =
                if l.inner_spot_angle_deg > 0.0 && l.inner_spot_angle_deg < l.spot_angle_deg {
                    l.inner_spot_angle_deg
                } else {
                    l.spot_angle_deg * 0.7
                };
            let inner_half_rad = (inner_deg * 0.5)
                .clamp(0.5, (outer_half_deg - 0.1).max(0.5))
                .to_radians();
            u.local_lights[i] = LocalLightUniform {
                pos_range: [l.position[0], l.position[1], l.position[2], l.range],
                color_type: [
                    l.linear_color[0],
                    l.linear_color[1],
                    l.linear_color[2],
                    if l.light_type == 2 { 1.0 } else { 0.0 },
                ],
                spot_dir_outer: [fwd[0], fwd[1], fwd[2], outer_half_rad.cos()],
            };
            u.local_spot_inner[i] = inner_half_rad.cos();
        }
    }

    // 3. Distance fog (`0`=Off, `1`=Linear, `2`=Exponential, `3`=ExponentialSquared).
    if input.fog_mode > 0 {
        u.fog_color = [
            input.fog_color[0],
            input.fog_color[1],
            input.fog_color[2],
            input.fog_mode as f32,
        ];
        u.fog_params = [
            input.fog_start,
            input.fog_end,
            input.fog_density,
            local_count as f32,
        ];
    } else {
        u.fog_params[3] = local_count as f32;
    }

    u
}

/// Packs up to `MAX_MOBILE_LIGHTS` raw scene lights into `MobileLightData` (inserting a default
/// key directional light when the scene has zero active lights).
pub fn pack_mobile_lights(lights: &[RawSceneLight], out: &mut [MobileLightData]) -> usize {
    let limit = out.len().min(MAX_MOBILE_LIGHTS);
    let mut count = 0usize;
    for l in lights {
        if count >= limit {
            break;
        }
        if l.light_type == 0 {
            let dir_to_light = vec3_normalize(
                [-l.forward[0], -l.forward[1], -l.forward[2]],
                [0.45, 0.75, -0.48],
            );
            out[count] = MobileLightData {
                pos_type: [dir_to_light[0], dir_to_light[1], dir_to_light[2], 0.0],
                dir_range: [-dir_to_light[0], -dir_to_light[1], -dir_to_light[2], 0.0],
                color_intensity: [
                    l.linear_color[0],
                    l.linear_color[1],
                    l.linear_color[2],
                    -1.0,
                ],
            };
        } else {
            let fwd = vec3_normalize(l.forward, [0.0, 0.0, 1.0]);
            out[count] = MobileLightData {
                pos_type: [
                    l.position[0],
                    l.position[1],
                    l.position[2],
                    if l.light_type == 2 { 2.0 } else { 1.0 },
                ],
                dir_range: [fwd[0], fwd[1], fwd[2], l.range.max(0.1)],
                color_intensity: [
                    l.linear_color[0],
                    l.linear_color[1],
                    l.linear_color[2],
                    (l.spot_angle_deg * 0.5).to_radians().cos(),
                ],
            };
        }
        count += 1;
    }
    if count == 0 && limit > 0 {
        let d = vec3_normalize([0.45, 0.75, -0.48], [0.0, 1.0, 0.0]);
        out[0] = MobileLightData {
            pos_type: [d[0], d[1], d[2], 0.0],
            dir_range: [-d[0], -d[1], -d[2], 0.0],
            color_intensity: [1.0, 0.98, 0.94, -1.0],
        };
        count = 1;
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directional_shadow_matrix_maps_caster_bounds_into_wgpu_clip_space() {
        let dir_to_light = vec3_normalize([0.3, 0.9, 0.3], [0.0, 1.0, 0.0]);
        let bmin = [-4.0, 0.0, -4.0];
        let bmax = [4.0, 3.0, 4.0];
        let vp = build_directional_shadow_matrix(dir_to_light, bmin, bmax);
        assert!(vp.iter().all(|v| v.is_finite()));
        // Center of bounds must project inside [-1, 1] x [-1, 1] x [0, 1].
        let cx = 0.0;
        let cy = 1.5;
        let cz = 0.0;
        let x = vp[0] * cx + vp[4] * cy + vp[8] * cz + vp[12];
        let y = vp[1] * cx + vp[5] * cy + vp[9] * cz + vp[13];
        let z = vp[2] * cx + vp[6] * cy + vp[10] * cz + vp[14];
        assert!((-1.0..=1.0).contains(&x), "x={x}");
        assert!((-1.0..=1.0).contains(&y), "y={y}");
        assert!((0.0..=1.0).contains(&z), "z={z}");
    }

    #[test]
    fn scene_lighting_selects_sun_and_closest_four_local_lights() {
        let input = SceneLightingInput {
            cam_pos: [0.0, 0.0, 0.0],
            cam_forward: [0.0, 0.0, 1.0],
            has_shadow_bounds: 1,
            shadow_min: [-5.0, -1.0, -5.0],
            shadow_max: [5.0, 5.0, 5.0],
            ambient_mode: 3, // Flat
            ambient_sky: [0.2, 0.3, 0.4],
            ambient_intensity: 1.0,
            ..Default::default()
        };
        let mut lights = vec![RawSceneLight {
            light_type: 0,
            is_sun: 1,
            casts_shadows: 1,
            forward: [0.0, -1.0, 0.0],
            intensity: 1.2,
            linear_color: [1.0, 0.95, 0.9],
            shadow_strength: 0.8,
            shadow_bias: 0.05,
            shadow_normal_bias: 0.4,
            ..Default::default()
        }];
        for dist in [100.0f32, 3.0, 12.0, 1.0, 25.0, 6.0] {
            lights.push(RawSceneLight {
                light_type: 1,
                position: [0.0, 0.0, 8.0 + dist],
                range: 10.0,
                intensity: 1.0,
                linear_color: [dist, 0.0, 0.0],
                ..Default::default()
            });
        }
        let u = build_scene_lighting_uniform(&input, &lights);
        assert_eq!(u.dir_light_dir[3], 1.0);
        assert_eq!(u.shadow_params[3], 1.0);
        assert_eq!(u.fog_params[3], 4.0);
        // Closest 4 distances from focus (0,0,8) are 1.0, 3.0, 6.0, 12.0.
        assert_eq!(u.local_lights[0].color_type[0], 1.0);
        assert_eq!(u.local_lights[1].color_type[0], 3.0);
        assert_eq!(u.local_lights[2].color_type[0], 6.0);
        assert_eq!(u.local_lights[3].color_type[0], 12.0);
    }
}
