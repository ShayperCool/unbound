//! Quad, billboard, horizontal/vertical, and stretched-billboard geometry builders.

use super::eval::{
    BuildContext, apply_flip_uv, current_color, current_size_3d, eval_flip, frame_rect,
};
use super::math::{
    cross3, dot3, mat_mul_point3x4, mat_mul_vec, particle_age01, quat_inverse, quat_look_rotation,
    vec3_neg,
};
use super::streams::write_particle_streams;
use super::types::*;
use crate::particles::{
    NativeParticle, clamp, clamp01, quat_from_euler_rad, quat_mul_vec3, vec3_add, vec3_mag,
    vec3_normalize, vec3_scale, vec3_scale_scalar, vec3_sqr_mag, vec3_sub,
};

// ---------------------------------------------------------------------------
// Quad & Stretched geometry math
// ---------------------------------------------------------------------------

#[inline]
fn clamp_to_screen_with_factor(
    cfg: &NativeParticleBuildConfig,
    position: [f32; 3],
    size: [f32; 3],
) -> ([f32; 3], f32) {
    let extent = size[0].abs().max(size[1].abs());
    if extent <= 0.0 || !(cfg.min_particle_size > 0.0 || cfg.max_particle_size > 0.0) {
        return (size, 1.0_f32);
    }
    let view = &cfg.view;
    let measured = (cfg.flags & BUILD_FLAG_MEASURED) != 0;
    let height = if view.orthographic != 0 {
        2.0_f32 * view.orthographic_size
    } else {
        let depth = dot3(vec3_sub(position, view.position), view.forward);
        if measured && depth <= 0.0 {
            return (size, 1.0_f32);
        }
        2.0_f32 * depth.max(1e-4_f32) * view.tan_half_fov
    };
    let viewport = if measured {
        height * view.aspect
    } else {
        height
    };
    if viewport <= 0.0 {
        return (size, 1.0_f32);
    }
    let fraction = extent / viewport;
    if cfg.max_particle_size > 0.0 && fraction > cfg.max_particle_size {
        let clamped = vec3_scale_scalar(size, cfg.max_particle_size / fraction);
        let factor = if size[0] != 0.0 {
            clamped[0] / size[0]
        } else if size[1] != 0.0 {
            clamped[1] / size[1]
        } else {
            1.0_f32
        };
        return (clamped, factor);
    }
    if cfg.min_particle_size > 0.0 && fraction < cfg.min_particle_size {
        let clamped = vec3_scale_scalar(size, cfg.min_particle_size / fraction);
        let factor = if size[0] != 0.0 {
            clamped[0] / size[0]
        } else if size[1] != 0.0 {
            clamped[1] / size[1]
        } else {
            1.0_f32
        };
        return (clamped, factor);
    }
    (size, 1.0_f32)
}

#[inline]
fn stretched_width(cfg: &NativeParticleBuildConfig, position: [f32; 3], width: f32) -> f32 {
    let extent = width.abs();
    if extent <= 0.0 || !(cfg.min_particle_size > 0.0 || cfg.max_particle_size > 0.0) {
        return width;
    }
    let view = &cfg.view;
    let measured = (cfg.flags & BUILD_FLAG_MEASURED) != 0;
    let height = if view.orthographic != 0 {
        2.0_f32 * view.orthographic_size
    } else {
        let depth = dot3(vec3_sub(position, view.position), view.forward);
        if measured && depth <= 0.0 {
            return width;
        }
        2.0_f32 * depth.max(1e-4_f32) * view.tan_half_fov
    };
    let viewport = height * view.aspect;
    if !(viewport > 0.0) {
        return width;
    }
    let fraction = extent / viewport;
    if cfg.max_particle_size > 0.0 && fraction > cfg.max_particle_size {
        return width * (cfg.max_particle_size / fraction);
    }
    if cfg.min_particle_size > 0.0 && fraction < cfg.min_particle_size {
        return width * (cfg.min_particle_size / fraction);
    }
    width
}

#[inline]
fn screen_side(stretch: [f32; 3], position: [f32; 3], view: &NativeParticleView) -> [f32; 3] {
    let ux = dot3(stretch, view.right);
    let uy = dot3(stretch, view.up);
    let (sx, sy) = if view.orthographic == 0 {
        let rel = vec3_sub(position, view.position);
        let cx = dot3(rel, view.right);
        let cy = dot3(rel, view.up);
        let cz = dot3(rel, view.forward);
        let uz = dot3(stretch, view.forward);
        (ux * cz - cx * uz, uy * cz - cy * uz)
    } else {
        (ux, uy)
    };
    let side = vec3_sub(
        vec3_scale_scalar(view.right, sy),
        vec3_scale_scalar(view.up, sx),
    );
    let length = vec3_mag(side);
    if length > 1e-12_f32 {
        [side[0] / length, side[1] / length, side[2] / length]
    } else {
        [0.0, 0.0, 0.0]
    }
}

#[inline]
fn stretch_angle(stretch: [f32; 3], right: [f32; 3], up: [f32; 3], scale_y: f32) -> f32 {
    let x = dot3(stretch, right);
    let y = dot3(stretch, up);
    let length = (x * x + y * y).sqrt();
    if !(length > 0.0) {
        return 0.0;
    }
    let from_up = clamp((y / length) * scale_y, -1.0_f32, 1.0_f32).acos();
    if x < 0.0 {
        HALF_PI + from_up
    } else {
        HALF_PI - from_up
    }
}

#[inline(always)]
fn quad_frame(offset0: [f32; 3], offset1: [f32; 3]) -> ([f32; 3], [f32; 3]) {
    let normal = cross3(vec3_normalize(offset0), vec3_normalize(offset1));
    let tangent = vec3_normalize(vec3_sub(offset1, offset0));
    (normal, tangent)
}

#[inline]
fn billboard_axes(
    cfg: &NativeParticleBuildConfig,
    to_camera: [f32; 3],
    world_vel: [f32; 3],
) -> ([f32; 3], [f32; 3]) {
    let view = &cfg.view;
    let measured = (cfg.flags & BUILD_FLAG_MEASURED) != 0;
    match cfg.alignment {
        ALIGN_WORLD => ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
        ALIGN_LOCAL => (
            quat_mul_vec3(cfg.system_rotation, [1.0, 0.0, 0.0]),
            quat_mul_vec3(cfg.system_rotation, [0.0, 1.0, 0.0]),
        ),
        ALIGN_FACING => {
            let f = vec3_neg(to_camera);
            let mut right = cross3(view.up, f);
            if vec3_sqr_mag(right) < 1e-8_f32 {
                right = view.right;
            }
            right = vec3_normalize(right);
            let up = vec3_normalize(cross3(f, right));
            (right, up)
        }
        ALIGN_VELOCITY => {
            if measured {
                const MIN_SQR_LEN: f32 = 1e-30_f32;
                let v_sqr = vec3_sqr_mag(world_vel);
                if !(v_sqr > MIN_SQR_LEN) || !v_sqr.is_finite() {
                    return ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
                }
                let v_len = v_sqr.sqrt();
                let f = [
                    world_vel[0] / v_len,
                    world_vel[1] / v_len,
                    world_vel[2] / v_len,
                ];
                let mut right = cross3([0.0, 0.0, 1.0], f);
                let r_sqr = vec3_sqr_mag(right);
                if r_sqr > MIN_SQR_LEN && r_sqr.is_finite() {
                    let r_len = r_sqr.sqrt();
                    right = [right[0] / r_len, right[1] / r_len, right[2] / r_len];
                } else {
                    right = [1.0, 0.0, 0.0];
                }
                let mut up = cross3(f, right);
                let u_sqr = vec3_sqr_mag(up);
                if u_sqr > MIN_SQR_LEN && u_sqr.is_finite() {
                    let u_len = u_sqr.sqrt();
                    up = [up[0] / u_len, up[1] / u_len, up[2] / u_len];
                }
                (right, up)
            } else if vec3_sqr_mag(world_vel) > 1e-10_f32 {
                let q = quat_look_rotation(world_vel, [0.0, 1.0, 0.0]);
                (
                    quat_mul_vec3(q, [1.0, 0.0, 0.0]),
                    quat_mul_vec3(q, [0.0, 1.0, 0.0]),
                )
            } else {
                (view.right, view.up)
            }
        }
        _ => (view.right, view.up),
    }
}

/// Per-system invariants hoisted out of the per-particle quad loop.
#[derive(Clone, Copy)]
pub(super) struct QuadPrecomputed {
    spherical: f32,
    /// Constant `(right, up, normal_axis)` when axes do not depend on particle position or velocity
    /// (`HorizontalBillboard`, `VerticalBillboard`, `View`, `World`, `Local`).
    const_axes: Option<([f32; 3], [f32; 3], [f32; 3])>,
    has_pivot: bool,
    has_screen_clamp: bool,
    has_flip: bool,
    unit_scale: bool,
}

impl QuadPrecomputed {
    pub(super) fn of(cfg: &NativeParticleBuildConfig) -> Self {
        let measured = (cfg.flags & BUILD_FLAG_MEASURED) != 0;
        let planar =
            cfg.render_mode == RENDER_MODE_HORIZONTAL || cfg.render_mode == RENDER_MODE_VERTICAL;
        let spherical = if measured {
            (clamp01(cfg.normal_direction) * HALF_PI).cos()
                * (if planar { 1.0_f32 } else { INV_SQRT2 })
        } else {
            (0.5_f32 * (1.0_f32 - clamp01(cfg.normal_direction))).sqrt()
        };
        let view = &cfg.view;
        let const_axes = match cfg.render_mode {
            RENDER_MODE_STRETCH => None,
            RENDER_MODE_HORIZONTAL => {
                let r = [1.0, 0.0, 0.0];
                let u = [0.0, 0.0, 1.0];
                Some((r, u, cross3(r, u)))
            }
            RENDER_MODE_VERTICAL => {
                let u = [0.0, 1.0, 0.0];
                let r = if measured {
                    let view_col2 = [view.right[2], view.up[2], -view.forward[2]];
                    let rv = cross3(view_col2, u);
                    if vec3_sqr_mag(rv) < 1e-8_f32 {
                        [1.0, 0.0, 0.0]
                    } else {
                        vec3_normalize(rv)
                    }
                } else {
                    let mut facing = [-view.forward[0], 0.0, -view.forward[2]];
                    if vec3_sqr_mag(facing) < 1e-8_f32 {
                        facing = [0.0, 0.0, -1.0];
                    }
                    vec3_normalize(cross3(vec3_normalize(facing), u))
                };
                Some((r, u, cross3(r, u)))
            }
            _ => match cfg.alignment {
                ALIGN_FACING | ALIGN_VELOCITY => None,
                ALIGN_WORLD => {
                    let r = [1.0, 0.0, 0.0];
                    let u = [0.0, 1.0, 0.0];
                    Some((r, u, cross3(r, u)))
                }
                ALIGN_LOCAL => {
                    let r = quat_mul_vec3(cfg.system_rotation, [1.0, 0.0, 0.0]);
                    let u = quat_mul_vec3(cfg.system_rotation, [0.0, 1.0, 0.0]);
                    Some((r, u, cross3(r, u)))
                }
                _ => {
                    let r = view.right;
                    let u = view.up;
                    Some((r, u, cross3(r, u)))
                }
            },
        };
        Self {
            spherical,
            const_axes,
            has_pivot: cfg.pivot[0] != 0.0 || cfg.pivot[1] != 0.0 || cfg.pivot[2] != 0.0,
            has_screen_clamp: cfg.min_particle_size > 0.0 || cfg.max_particle_size > 0.0,
            has_flip: cfg.flip[0] != 0.0 || cfg.flip[1] != 0.0 || cfg.flip[2] != 0.0,
            unit_scale: cfg.emitter_scale[0] == 1.0
                && cfg.emitter_scale[1] == 1.0
                && cfg.emitter_scale[2] == 1.0,
        }
    }
}

/// Emits one quad particle (`Billboard`, `Stretch`, `HorizontalBillboard`, `VerticalBillboard`)
/// into vertices `[v0 .. v0 + 4]` and indices `[i0 .. i0 + 6]`. Returns `(min_pt, max_pt)` for bounds.
#[inline]
pub(super) unsafe fn emit_quad_particle(
    ctx: &BuildContext,
    pre: &QuadPrecomputed,
    p: &NativeParticle,
    particle_index: usize,
    draw_index: usize,
    outputs: &NativeParticleMeshOutputs,
    skip_indices_below: usize,
) -> ([f32; 3], [f32; 3]) {
    let cfg = ctx.cfg;
    let flags = cfg.flags;
    let measured = (flags & BUILD_FLAG_MEASURED) != 0;
    let view = &cfg.view;
    let scale = cfg.emitter_scale;
    let age01 = particle_age01(p);
    let local_vel = vec3_add(p.velocity, p.animated_velocity);
    let position = mat_mul_point3x4(&cfg.to_world, p.position);
    let stream_size = current_size_3d(ctx, p, age01, local_vel);
    let mut size = vec3_scale(stream_size, scale);
    let color = current_color(ctx, p, age01, local_vel);
    let (sheet_rect, anim_frame) = frame_rect(ctx, p, age01, local_vel, 0);
    let (flip_u, flip_v, _) = if pre.has_flip {
        eval_flip(cfg, p.random_seed, false)
    } else {
        (false, false, false)
    };
    let sheet_enabled = (flags & BUILD_FLAG_SHEET_ENABLED) != 0;
    let sheet_uv = if flip_u || flip_v {
        apply_flip_uv(sheet_rect, flip_u, flip_v)
    } else {
        sheet_rect
    };
    let uv_rect = if !sheet_enabled || (cfg.sheet_uv_channel_mask & 1) != 0 {
        sheet_uv
    } else if flip_u || flip_v {
        apply_flip_uv([0.0, 0.0, 1.0, 1.0], flip_u, flip_v)
    } else {
        [0.0, 0.0, 1.0, 1.0]
    };

    let v0 = draw_index * 4;
    let i0 = draw_index * 6;
    let write_normals = (flags & BUILD_FLAG_STREAM_NORMALS) != 0 && !outputs.normals.is_null();
    let write_tangents = (flags & BUILD_FLAG_STREAM_TANGENTS) != 0 && !outputs.tangents.is_null();
    let write_colors = (flags & BUILD_FLAG_STREAM_COLORS) != 0 && !outputs.colors.is_null();
    let fast_uv = (flags & BUILD_FLAG_FAST_DEFAULT_UV) != 0;

    if (flags & BUILD_FLAG_WRITE_BAKE_META) != 0 {
        if !outputs.particle_first.is_null() {
            unsafe { *outputs.particle_first.add(draw_index) = v0 as i32 };
        }
        if !outputs.particle_first_index.is_null() {
            unsafe { *outputs.particle_first_index.add(draw_index) = i0 as i32 };
        }
        if !outputs.particle_centres.is_null() {
            unsafe { *outputs.particle_centres.add(draw_index) = position };
        }
    }

    let mut world_vel_computed = false;
    let mut world_vel = [0.0_f32; 3];
    let mut get_world_vel = || -> [f32; 3] {
        if !world_vel_computed {
            world_vel = mat_mul_vec(&cfg.to_world, local_vel);
            world_vel_computed = true;
        }
        world_vel
    };

    let mut quad_size = stream_size;
    if cfg.render_mode != RENDER_MODE_STRETCH && pre.has_screen_clamp {
        let (clamped, factor) = clamp_to_screen_with_factor(cfg, position, size);
        if factor != 1.0_f32 {
            quad_size = vec3_scale_scalar(quad_size, factor);
            size = clamped;
        }
    }

    let corner_uvs_buf: [[f32; 4]; 4];
    let corner_colors_buf = [color; 4];

    if cfg.render_mode == RENDER_MODE_STRETCH {
        // Stretched billboard or Freeform stretched billboard
        let (c0, c1, c2, c3, normal, tangent) = if measured {
            let vw = vec3_sub(
                get_world_vel(),
                vec3_scale_scalar(view.velocity, cfg.camera_velocity_scale),
            );
            let world_speed = vec3_mag(vw);
            if (flags & BUILD_FLAG_FREEFORM_STRETCH) != 0 {
                compute_freeform(
                    cfg,
                    position,
                    quad_size,
                    scale,
                    vw,
                    world_speed,
                    p.rotation[2],
                )
            } else {
                let mut m_normal = view.forward;
                let (mc0, mc1, mc2, mc3) = if !(world_speed > 1e-6_f32) {
                    (position, position, position, position)
                } else {
                    let stretch_len = quad_size[1] * scale[0] * cfg.length_scale
                        + world_speed * cfg.velocity_scale;
                    let stretch = vec3_scale_scalar(vw, stretch_len / world_speed);
                    let axis = screen_side(stretch, position, view);
                    let width = stretched_width(cfg, position, quad_size[0]);
                    let half = vec3_scale(vec3_scale_scalar(axis, width * 0.5_f32), scale);
                    let stretch_sqr = vec3_sqr_mag(stretch);
                    let head = if pre.has_pivot {
                        let vel_dir = vec3_scale_scalar(vw, 1.0_f32 / world_speed);
                        let pivot_v = vec3_add(
                            vec3_scale_scalar(
                                vel_dir,
                                2.0_f32 * cfg.pivot[1] * quad_size[1] * scale[1],
                            ),
                            vec3_scale_scalar(half, 2.0_f32 * cfg.pivot[0]),
                        );
                        vec3_add(position, pivot_v)
                    } else {
                        position
                    };
                    let tail_head = vec3_sub(head, stretch);
                    if write_normals && vec3_sqr_mag(half) > 1e-20_f32 && stretch_sqr > 1e-20_f32 {
                        m_normal = cross3(vec3_normalize(stretch), vec3_normalize(half));
                    }
                    (
                        vec3_add(head, half),
                        vec3_add(tail_head, half),
                        vec3_sub(tail_head, half),
                        vec3_sub(head, half),
                    )
                };
                let tangent = if write_tangents {
                    let m_tail = vec3_normalize(vec3_sub(mc1, mc0));
                    [m_tail[0], m_tail[1], m_tail[2], -1.0_f32]
                } else {
                    [0.0, 0.0, 0.0, -1.0_f32]
                };
                (mc0, mc1, mc2, mc3, m_normal, tangent)
            }
        } else {
            let from_output = quat_inverse(cfg.output_rotation);
            let cam_v = vec3_scale_scalar(
                quat_mul_vec3(from_output, view.velocity),
                cfg.camera_velocity_scale,
            );
            let v = vec3_sub(local_vel, cam_v);
            let speed = vec3_mag(v);
            if (flags & BUILD_FLAG_FREEFORM_STRETCH) != 0 {
                compute_freeform(
                    cfg,
                    position,
                    quad_size,
                    scale,
                    mat_mul_vec(&cfg.to_world, v),
                    speed,
                    p.rotation[2],
                )
            } else {
                let mut normal = view.forward;
                let (c0, c1, c2, c3) = if !(speed > 1e-6_f32) {
                    (position, position, position, position)
                } else {
                    let stretch_len = quad_size[1] * scale[0].abs() * cfg.length_scale
                        + speed * cfg.velocity_scale;
                    let stretch = quat_mul_vec3(
                        cfg.output_rotation,
                        vec3_scale_scalar(v, stretch_len / speed),
                    );
                    let axis = screen_side(stretch, position, view);
                    let width = stretched_width(cfg, position, quad_size[0]);
                    let half = quat_mul_vec3(
                        cfg.output_rotation,
                        vec3_scale(
                            vec3_scale_scalar(quat_mul_vec3(from_output, axis), width * 0.5_f32),
                            scale,
                        ),
                    );
                    let head = if pre.has_pivot {
                        let vel_dir = quat_mul_vec3(
                            cfg.output_rotation,
                            vec3_scale_scalar(v, 1.0_f32 / speed),
                        );
                        let pivot_v = vec3_add(
                            vec3_scale_scalar(
                                vel_dir,
                                2.0_f32 * cfg.pivot[1] * quad_size[1] * scale[1].abs(),
                            ),
                            vec3_scale_scalar(half, 2.0_f32 * cfg.pivot[0]),
                        );
                        vec3_add(position, pivot_v)
                    } else {
                        position
                    };
                    let tail_head = vec3_sub(head, stretch);
                    let face = cross3(half, stretch);
                    let to_cam = if view.orthographic != 0 {
                        vec3_neg(view.forward)
                    } else {
                        vec3_sub(view.position, position)
                    };
                    if vec3_sqr_mag(face) > 1e-20_f32 {
                        let oriented = if dot3(face, to_cam) < 0.0 {
                            vec3_neg(face)
                        } else {
                            face
                        };
                        normal = vec3_normalize(oriented);
                    }
                    (
                        vec3_add(head, half),
                        vec3_add(tail_head, half),
                        vec3_sub(tail_head, half),
                        vec3_sub(head, half),
                    )
                };
                let tail = vec3_normalize(vec3_sub(c1, c0));
                (
                    c0,
                    c1,
                    c2,
                    c3,
                    normal,
                    [tail[0], tail[1], tail[2], -1.0_f32],
                )
            }
        };

        let corners = [c0, c1, c2, c3];
        corner_uvs_buf = [
            [uv_rect[0], uv_rect[1] + uv_rect[3], 0.0, 0.0],
            [uv_rect[0] + uv_rect[2], uv_rect[1] + uv_rect[3], 0.0, 0.0],
            [uv_rect[0] + uv_rect[2], uv_rect[1], 0.0, 0.0],
            [uv_rect[0], uv_rect[1], 0.0, 0.0],
        ];
        unsafe {
            let p_out = outputs.positions.add(v0);
            *p_out = corners[0];
            *p_out.add(1) = corners[1];
            *p_out.add(2) = corners[2];
            *p_out.add(3) = corners[3];
            if write_normals {
                let n_out = outputs.normals.add(v0);
                *n_out = normal;
                *n_out.add(1) = normal;
                *n_out.add(2) = normal;
                *n_out.add(3) = normal;
            }
            if write_tangents {
                let t_out = outputs.tangents.add(v0);
                *t_out = tangent;
                *t_out.add(1) = tangent;
                *t_out.add(2) = tangent;
                *t_out.add(3) = tangent;
            }
            if write_colors {
                let c_out = outputs.colors.add(v0);
                *c_out = color;
                *c_out.add(1) = color;
                *c_out.add(2) = color;
                *c_out.add(3) = color;
            }
            if fast_uv && !outputs.uvs[0].is_null() {
                let u_out = outputs.uvs[0].add(v0);
                *u_out = corner_uvs_buf[0];
                *u_out.add(1) = corner_uvs_buf[1];
                *u_out.add(2) = corner_uvs_buf[2];
                *u_out.add(3) = corner_uvs_buf[3];
            }
        }
    } else {
        // Billboard, HorizontalBillboard, or VerticalBillboard
        let (right, up, normal_axis) = if let Some(axes) = pre.const_axes {
            axes
        } else {
            let to_camera = if cfg.alignment == ALIGN_FACING {
                if view.orthographic != 0 {
                    vec3_neg(view.forward)
                } else {
                    vec3_normalize(vec3_sub(view.position, position))
                }
            } else {
                [0.0; 3]
            };
            let wv = if cfg.alignment == ALIGN_VELOCITY {
                get_world_vel()
            } else {
                [0.0; 3]
            };
            let (r, u) = billboard_axes(cfg, to_camera, wv);
            (r, u, cross3(r, u))
        };

        let planar =
            cfg.render_mode == RENDER_MODE_HORIZONTAL || cfg.render_mode == RENDER_MODE_VERTICAL;
        let unscaled_size_x = quad_size[0];
        let qsize = if planar {
            vec3_scale_scalar(quad_size, INV_SQRT2)
        } else {
            quad_size
        };
        let spherical = pre.spherical;

        let (offset0, offset1, pivot_offset) = if !measured {
            let euler = [
                p.rotation[0] * RAD_TO_DEG * DEG_TO_RAD,
                p.rotation[1] * RAD_TO_DEG * DEG_TO_RAD,
                -p.rotation[2] * RAD_TO_DEG * DEG_TO_RAD,
            ];
            let rot = quat_from_euler_rad(euler);
            let eval_off = |local: [f32; 3]| -> [f32; 3] {
                let o = vec3_scale(quat_mul_vec3(rot, local), scale);
                [
                    right[0] * o[0] + up[0] * o[1] + normal_axis[0] * o[2],
                    right[1] * o[0] + up[1] * o[1] + normal_axis[1] * o[2],
                    right[2] * o[0] + up[2] * o[1] + normal_axis[2] * o[2],
                ]
            };
            let o0 = eval_off([-0.5 * qsize[0], 0.5 * qsize[1], 0.0]);
            let o1 = eval_off([0.5 * qsize[0], 0.5 * qsize[1], 0.0]);
            let piv = if cfg.pivot[0] != 0.0 || cfg.pivot[1] != 0.0 || cfg.pivot[2] != 0.0 {
                eval_off([
                    cfg.pivot[0] * qsize[0],
                    cfg.pivot[1] * qsize[1],
                    cfg.pivot[2] * qsize[2],
                ])
            } else {
                [0.0; 3]
            };
            (o0, o1, piv)
        } else if planar {
            let (ps, pc) = if p.rotation[2] == 0.0 {
                (0.0_f32, 1.0_f32)
            } else {
                (-p.rotation[2]).sin_cos()
            };
            let eval_planar = |lx: f32, ly: f32| -> [f32; 3] {
                let rx = (pc * lx - ps * ly) * qsize[0];
                let ry = (ps * lx + pc * ly) * qsize[1];
                vec3_scale(
                    [
                        right[0] * rx + up[0] * ry,
                        right[1] * rx + up[1] * ry,
                        right[2] * rx + up[2] * ry,
                    ],
                    scale,
                )
            };
            let o0 = eval_planar(-0.5, 0.5);
            let o1 = eval_planar(0.5, 0.5);
            let piv = if cfg.pivot[0] != 0.0 || cfg.pivot[1] != 0.0 || cfg.pivot[2] != 0.0 {
                let px = cfg.pivot[0] * (pc + ps) * qsize[0];
                let py = cfg.pivot[1] * (pc - ps) * qsize[1];
                let pz = cfg.pivot[2] * unscaled_size_x;
                vec3_scale(
                    [
                        right[0] * px + up[0] * py - normal_axis[0] * pz,
                        right[1] * px + up[1] * py - normal_axis[1] * pz,
                        right[2] * px + up[2] * py - normal_axis[2] * pz,
                    ],
                    scale,
                )
            } else {
                [0.0; 3]
            };
            (o0, o1, piv)
        } else {
            let z_only = p.rotation[0] == 0.0 && p.rotation[1] == 0.0;
            let (zs, zc) = if z_only {
                if p.rotation[2] == 0.0 {
                    (0.0_f32, 1.0_f32)
                } else {
                    (-p.rotation[2]).sin_cos()
                }
            } else {
                (0.0, 1.0)
            };
            let neg_rot = if z_only {
                [0.0, 0.0, 0.0, 1.0]
            } else {
                quat_from_euler_rad([
                    -p.rotation[0] * RAD_TO_DEG * DEG_TO_RAD,
                    -p.rotation[1] * RAD_TO_DEG * DEG_TO_RAD,
                    -p.rotation[2] * RAD_TO_DEG * DEG_TO_RAD,
                ])
            };
            let hierarchy_local = (flags & BUILD_FLAG_HIERARCHY_LOCAL) != 0;
            let eval_measured = |local: [f32; 3]| -> [f32; 3] {
                let sized = [
                    local[0] * qsize[0],
                    local[1] * qsize[1],
                    local[2] * qsize[0],
                ];
                let r_neg = if z_only {
                    [
                        zc * sized[0] - zs * sized[1],
                        zs * sized[0] + zc * sized[1],
                        sized[2],
                    ]
                } else {
                    quat_mul_vec3(neg_rot, sized)
                };
                match cfg.alignment {
                    ALIGN_VIEW => {
                        let v = [
                            right[0] * r_neg[0] + up[0] * r_neg[1] - view.forward[0] * r_neg[2],
                            right[1] * r_neg[0] + up[1] * r_neg[1] - view.forward[1] * r_neg[2],
                            right[2] * r_neg[0] + up[2] * r_neg[1] - view.forward[2] * r_neg[2],
                        ];
                        if pre.unit_scale {
                            v
                        } else {
                            vec3_scale(v, scale)
                        }
                    }
                    ALIGN_LOCAL => {
                        if hierarchy_local {
                            mat_mul_vec(&cfg.local_frame, r_neg)
                        } else {
                            let v = quat_mul_vec3(cfg.system_rotation, r_neg);
                            if pre.unit_scale {
                                v
                            } else {
                                vec3_scale(v, scale)
                            }
                        }
                    }
                    ALIGN_WORLD => {
                        if pre.unit_scale {
                            r_neg
                        } else {
                            vec3_scale(r_neg, scale)
                        }
                    }
                    _ => {
                        let s = if pre.unit_scale {
                            r_neg
                        } else {
                            vec3_scale(r_neg, scale)
                        };
                        [
                            right[0] * s[0] + up[0] * s[1] + normal_axis[0] * s[2],
                            right[1] * s[0] + up[1] * s[1] + normal_axis[1] * s[2],
                            right[2] * s[0] + up[2] * s[1] + normal_axis[2] * s[2],
                        ]
                    }
                }
            };
            let (o0, o1) = if z_only && cfg.alignment == ALIGN_VIEW {
                let hx = 0.5_f32 * qsize[0];
                let hy = 0.5_f32 * qsize[1];
                let c_hx = zc * hx;
                let s_hx = zs * hx;
                let c_hy = zc * hy;
                let s_hy = zs * hy;
                let r0x = -c_hx - s_hy;
                let r0y = -s_hx + c_hy;
                let r1x = c_hx - s_hy;
                let r1y = s_hx + c_hy;
                let v0 = [
                    right[0] * r0x + up[0] * r0y,
                    right[1] * r0x + up[1] * r0y,
                    right[2] * r0x + up[2] * r0y,
                ];
                let v1 = [
                    right[0] * r1x + up[0] * r1y,
                    right[1] * r1x + up[1] * r1y,
                    right[2] * r1x + up[2] * r1y,
                ];
                if pre.unit_scale {
                    (v0, v1)
                } else {
                    (vec3_scale(v0, scale), vec3_scale(v1, scale))
                }
            } else {
                (
                    eval_measured([-0.5, 0.5, 0.0]),
                    eval_measured([0.5, 0.5, 0.0]),
                )
            };
            let piv = if pre.has_pivot {
                eval_measured(cfg.pivot)
            } else {
                [0.0; 3]
            };
            (o0, o1, piv)
        };

        let o2 = vec3_neg(offset0);
        let o3 = vec3_neg(offset1);
        let base_pos = if pre.has_pivot {
            vec3_add(position, pivot_offset)
        } else {
            position
        };
        let p0 = vec3_add(base_pos, offset0);
        let p1 = vec3_add(base_pos, offset1);
        let p2 = vec3_add(base_pos, o2);
        let p3 = vec3_add(base_pos, o3);

        corner_uvs_buf = [
            [uv_rect[0], uv_rect[1] + uv_rect[3], 0.0, 0.0],
            [uv_rect[0] + uv_rect[2], uv_rect[1] + uv_rect[3], 0.0, 0.0],
            [uv_rect[0] + uv_rect[2], uv_rect[1], 0.0, 0.0],
            [uv_rect[0], uv_rect[1], 0.0, 0.0],
        ];

        unsafe {
            let p_out = outputs.positions.add(v0);
            *p_out = p0;
            *p_out.add(1) = p1;
            *p_out.add(2) = p2;
            *p_out.add(3) = p3;

            if write_normals || write_tangents {
                let diag0 = if measured && !planar && pre.has_pivot {
                    vec3_add(offset0, pivot_offset)
                } else {
                    offset0
                };
                let diag1 = if measured && !planar && pre.has_pivot {
                    vec3_add(offset1, pivot_offset)
                } else {
                    offset1
                };
                if write_normals {
                    let d0 = vec3_normalize(diag0);
                    let d1 = vec3_normalize(diag1);
                    let flat = cross3(d0, d1);
                    let n_out = outputs.normals.add(v0);
                    if spherical == 0.0 {
                        *n_out = flat;
                        *n_out.add(1) = flat;
                        *n_out.add(2) = flat;
                        *n_out.add(3) = flat;
                    } else {
                        let flat_w = vec3_scale_scalar(flat, 1.0_f32 - spherical);
                        let (sd0, sd1, sd2, sd3) = if measured {
                            (d0, d1, vec3_neg(d0), vec3_neg(d1))
                        } else {
                            (d0, d1, vec3_normalize(o2), vec3_normalize(o3))
                        };
                        *n_out = vec3_add(flat_w, vec3_scale_scalar(sd0, spherical));
                        *n_out.add(1) = vec3_add(flat_w, vec3_scale_scalar(sd1, spherical));
                        *n_out.add(2) = vec3_add(flat_w, vec3_scale_scalar(sd2, spherical));
                        *n_out.add(3) = vec3_add(flat_w, vec3_scale_scalar(sd3, spherical));
                    }
                }
                if write_tangents {
                    let tangent = vec3_normalize(vec3_sub(diag1, diag0));
                    let t4 = [tangent[0], tangent[1], tangent[2], -1.0_f32];
                    let t_out = outputs.tangents.add(v0);
                    *t_out = t4;
                    *t_out.add(1) = t4;
                    *t_out.add(2) = t4;
                    *t_out.add(3) = t4;
                }
            }
            if write_colors {
                let c_out = outputs.colors.add(v0);
                *c_out = color;
                *c_out.add(1) = color;
                *c_out.add(2) = color;
                *c_out.add(3) = color;
            }
            if fast_uv && !outputs.uvs[0].is_null() {
                let u_out = outputs.uvs[0].add(v0);
                *u_out = corner_uvs_buf[0];
                *u_out.add(1) = corner_uvs_buf[1];
                *u_out.add(2) = corner_uvs_buf[2];
                *u_out.add(3) = corner_uvs_buf[3];
            }
        }
    }

    // Quad indices: (v0, v0+1, v0+2, v0, v0+2, v0+3). Skip writing when the retained buffer
    // already holds the canonical quad prefix up through `i0 + 6`.
    if i0 >= skip_indices_below {
        unsafe {
            let idx_out = outputs.indices.add(i0);
            let s = v0 as i32;
            *idx_out = s;
            *idx_out.add(1) = s + 1;
            *idx_out.add(2) = s + 2;
            *idx_out.add(3) = s;
            *idx_out.add(4) = s + 2;
            *idx_out.add(5) = s + 3;
        }
    }

    if !fast_uv {
        let next_uv = if (flags & BUILD_FLAG_NEED_NEXT_UV) != 0 {
            let (nuv, _) = frame_rect(ctx, p, age01, local_vel, 1);
            let raw = if !sheet_enabled || (cfg.sheet_uv_channel_mask & 2) != 0 {
                nuv
            } else {
                [0.0, 0.0, 1.0, 1.0]
            };
            apply_flip_uv(raw, flip_u, flip_v)
        } else {
            [0.0, 0.0, 1.0, 1.0]
        };
        let wv = get_world_vel();
        unsafe {
            write_particle_streams(
                ctx,
                p,
                particle_index,
                v0,
                4,
                position,
                stream_size,
                wv,
                age01,
                anim_frame,
                sheet_uv,
                next_uv,
                corner_uvs_buf.as_ptr(),
                corner_colors_buf.as_ptr(),
                color,
                None,
                &outputs.uvs,
            );
        }
    }

    let extent = 0.5_f32 * size[0].abs().max(size[1].abs().max(size[2].abs()));
    let ext = [extent, extent, extent];
    (vec3_sub(position, ext), vec3_add(position, ext))
}

fn compute_freeform(
    cfg: &NativeParticleBuildConfig,
    position: [f32; 3],
    size: [f32; 3],
    emitter_scale: [f32; 3],
    stretch_velocity: [f32; 3],
    speed: f32,
    rotation: f32,
) -> ([f32; 3], [f32; 3], [f32; 3], [f32; 3], [f32; 3], [f32; 4]) {
    let view = &cfg.view;
    let measured = (cfg.flags & BUILD_FLAG_MEASURED) != 0;
    let to_camera = if view.orthographic != 0 {
        vec3_neg(view.forward)
    } else {
        vec3_normalize(vec3_sub(view.position, position))
    };
    if !(speed > 0.0) {
        let rest = if (cfg.flags & BUILD_FLAG_BAKING) != 0 {
            [f32::NAN, f32::NAN, f32::NAN]
        } else {
            position
        };
        return (
            rest,
            rest,
            rest,
            rest,
            [0.0, 0.0, 1.0],
            [0.0, 0.0, 0.0, 0.0],
        );
    }
    let right = vec3_normalize(cross3(view.up, to_camera));
    let up = cross3(to_camera, right);
    let mut angle = rotation;
    if (cfg.flags & BUILD_FLAG_ROTATE_WITH_STRETCH) != 0 {
        angle += stretch_angle(stretch_velocity, right, up, emitter_scale[1]);
    }
    let (sin, cos) = angle.sin_cos();
    let sv_mag = vec3_mag(stretch_velocity);
    let direction = [
        stretch_velocity[0] / sv_mag,
        stretch_velocity[1] / sv_mag,
        stretch_velocity[2] / sv_mag,
    ];
    let mut length = size[1]
        * (if measured {
            emitter_scale[0]
        } else {
            emitter_scale[0].abs()
        })
        * cfg.length_scale
        + speed * cfg.velocity_scale;
    if measured {
        length = length.abs();
    }
    let along = if size[1] != 0.0 {
        length / size[1] - 1.0_f32
    } else {
        0.0
    };
    let pivot_depth = vec3_scale_scalar(to_camera, -cfg.pivot[2] * size[0]);
    let offset_fn = |x: f32, y: f32| -> [f32; 3] {
        let lx = (x * 0.5_f32 - cfg.pivot[0]) * size[0];
        let ly = (y * 0.5_f32 + cfg.pivot[1]) * size[1];
        let rx = (cos * lx - sin * ly) * emitter_scale[0];
        let ry = (sin * lx + cos * ly) * emitter_scale[1];
        let off = [
            right[0] * rx + up[0] * ry + pivot_depth[0],
            right[1] * rx + up[1] * ry + pivot_depth[1],
            right[2] * rx + up[2] * ry + pivot_depth[2],
        ];
        vec3_add(
            off,
            vec3_scale_scalar(direction, dot3(direction, off) * along),
        )
    };
    let o0 = offset_fn(1.0, 1.0);
    let o1 = offset_fn(-1.0, 1.0);
    let o2 = offset_fn(-1.0, -1.0);
    let o3 = offset_fn(1.0, -1.0);
    let (normal, tangent) = quad_frame(o0, o1);
    (
        vec3_add(position, o0),
        vec3_add(position, o1),
        vec3_add(position, o2),
        vec3_add(position, o3),
        normal,
        [tangent[0], tangent[1], tangent[2], -1.0_f32],
    )
}
