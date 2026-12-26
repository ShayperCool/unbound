//! Per-particle evaluation: size, color, texture sheet animation, custom data, and flip.

use super::color::{
    eval_minmax_gradient_float, eval_minmax_gradient_particle, linear_particle_color,
    modulate_color32,
};
use super::math::{mesh_index_of, module_value, particle_age01, unmeasured_random_value};
use super::types::*;
use crate::particles::{
    NativeCurve, NativeKeyframe, NativeParticle, UnityRng, curve_is_random, evaluate_curve,
    inverse_lerp, vec3_mag, vec3_scale_scalar,
};

// ---------------------------------------------------------------------------
// Per-particle evaluation: size, color, texture sheet, custom data, flip
// ---------------------------------------------------------------------------

pub(super) struct BuildContext<'a> {
    pub(super) cfg: &'a NativeParticleBuildConfig,
    pub(super) curves: &'a [NativeCurve],
    pub(super) keys: &'a [NativeKeyframe],
    pub(super) gradients: &'a [NativeGradient],
    pub(super) color_keys: &'a [NativeGradientColorKey],
    pub(super) alpha_keys: &'a [NativeGradientAlphaKey],
    pub(super) sprite_rects: &'a [[f32; 4]],
    pub(super) streams: &'a [u8],
    pub(super) custom1: &'a [[f32; 4]],
    pub(super) custom2: &'a [[f32; 4]],
}

#[inline]
pub(super) fn current_size_3d(
    ctx: &BuildContext,
    p: &NativeParticle,
    age: f32,
    total_vel: [f32; 3],
) -> [f32; 3] {
    let flags = ctx.cfg.flags;
    let mut size = if (flags & BUILD_FLAG_STORAGE_3D_SIZE) != 0 {
        p.start_size
    } else {
        [p.start_size[0], p.start_size[0], p.start_size[0]]
    };
    let seed = p.random_seed;
    if (flags & BUILD_FLAG_SIZE_ENABLED) != 0 {
        if (flags & BUILD_FLAG_SIZE_SEPARATE_AXES) != 0 {
            let cx = &ctx.curves[MESH_CURVE_SIZE_X];
            let cy = &ctx.curves[MESH_CURVE_SIZE_Y];
            let cz = &ctx.curves[MESH_CURVE_SIZE_Z];
            let r = if curve_is_random(cx) || curve_is_random(cy) || curve_is_random(cz) {
                module_value(seed, SIZE_OVER_LIFETIME_SALT)
            } else {
                0.0_f32
            };
            let sx = evaluate_curve(cx, ctx.keys, age, r);
            let sy = evaluate_curve(cy, ctx.keys, age, r);
            let sz = evaluate_curve(cz, ctx.keys, age, r);
            size = [size[0] * sx, size[1] * sy, size[2] * sz];
        } else {
            let cx = &ctx.curves[MESH_CURVE_SIZE_X];
            let r = if curve_is_random(cx) {
                module_value(seed, SIZE_OVER_LIFETIME_SALT)
            } else {
                0.0_f32
            };
            let s = evaluate_curve(cx, ctx.keys, age, r);
            size = vec3_scale_scalar(size, s);
        }
    }
    if (flags & BUILD_FLAG_SIZE_BY_SPEED_ENABLED) != 0 {
        let range = ctx.cfg.size_by_speed_range;
        let s = inverse_lerp(range[0], range[1], vec3_mag(total_vel));
        if (flags & BUILD_FLAG_SIZE_BY_SPEED_SEPARATE_AXES) != 0 {
            let cx = &ctx.curves[MESH_CURVE_SIZE_BY_SPEED_X];
            let cy = &ctx.curves[MESH_CURVE_SIZE_BY_SPEED_Y];
            let cz = &ctx.curves[MESH_CURVE_SIZE_BY_SPEED_Z];
            let r = if curve_is_random(cx) || curve_is_random(cy) || curve_is_random(cz) {
                module_value(seed, SIZE_BY_SPEED_SALT)
            } else {
                0.0_f32
            };
            let sx = evaluate_curve(cx, ctx.keys, s, r);
            let sy = evaluate_curve(cy, ctx.keys, s, r);
            let sz = evaluate_curve(cz, ctx.keys, s, r);
            size = [size[0] * sx, size[1] * sy, size[2] * sz];
        } else {
            let cx = &ctx.curves[MESH_CURVE_SIZE_BY_SPEED_X];
            let r = if curve_is_random(cx) {
                module_value(seed, SIZE_BY_SPEED_SALT)
            } else {
                0.0_f32
            };
            let sv = evaluate_curve(cx, ctx.keys, s, r);
            size = vec3_scale_scalar(size, sv);
        }
    }
    if (flags & BUILD_FLAG_NOISE_ENABLED) != 0 {
        let cn = &ctx.curves[MESH_CURVE_NOISE_SIZE_AMOUNT];
        let r = if curve_is_random(cn) {
            module_value(seed, NOISE_SIZE_SALT)
        } else {
            0.0_f32
        };
        let amount = 0.5_f32 * evaluate_curve(cn, ctx.keys, age, r);
        let n = p.noise_impulse;
        if (flags & BUILD_FLAG_HAS_NON_UNIFORM_SIZES) != 0 {
            size = [
                size[0] * (1.0_f32 + amount * n[0]).max(0.0_f32),
                size[1] * (1.0_f32 + amount * n[1]).max(0.0_f32),
                size[2] * (1.0_f32 + amount * n[2]).max(0.0_f32),
            ];
        } else {
            let f = (1.0_f32 + amount * n[0]).max(0.0_f32);
            size = vec3_scale_scalar(size, f);
        }
    }
    size
}

#[inline]
pub(super) fn current_color(
    ctx: &BuildContext,
    p: &NativeParticle,
    age: f32,
    total_vel: [f32; 3],
) -> [u8; 4] {
    let flags = ctx.cfg.flags;
    let mut c = p.start_color;
    let seed = p.random_seed;
    if (flags & BUILD_FLAG_COLOR_ENABLED) != 0 {
        let grad = &ctx.gradients[MESH_GRAD_COLOR_OVER_LIFETIME];
        let r = if grad.mode == GRADIENT_MODE_COLOR || grad.mode == GRADIENT_MODE_GRADIENT {
            0.0_f32
        } else {
            module_value(seed, COLOR_OVER_LIFETIME_SALT)
        };
        let g = eval_minmax_gradient_particle(grad, ctx.color_keys, ctx.alpha_keys, age, r);
        c = modulate_color32(c, g);
    }
    if (flags & BUILD_FLAG_COLOR_BY_SPEED_ENABLED) != 0 {
        let range = ctx.cfg.color_by_speed_range;
        let s = inverse_lerp(range[0], range[1], vec3_mag(total_vel));
        let grad = &ctx.gradients[MESH_GRAD_COLOR_BY_SPEED];
        let r = if grad.mode == GRADIENT_MODE_COLOR || grad.mode == GRADIENT_MODE_GRADIENT {
            0.0_f32
        } else {
            module_value(seed, COLOR_BY_SPEED_SALT)
        };
        let g = eval_minmax_gradient_particle(grad, ctx.color_keys, ctx.alpha_keys, s, r);
        c = modulate_color32(c, g);
    }
    if (flags & BUILD_FLAG_LINEAR) != 0 {
        c = linear_particle_color(c);
    }
    c
}

/// Evaluates Texture Sheet Animation rectangle `[x, y, width, height]` and `anim_frame`.
#[inline]
pub(super) fn frame_rect(
    ctx: &BuildContext,
    p: &NativeParticle,
    age: f32,
    total_vel: [f32; 3],
    frame_offset: i32,
) -> ([f32; 4], f32) {
    let cfg = ctx.cfg;
    if (cfg.flags & BUILD_FLAG_SHEET_ENABLED) == 0 {
        return ([0.0, 0.0, 1.0, 1.0], 0.0);
    }
    let seed = p.random_seed;
    let frames = if cfg.sheet_mode == SHEET_MODE_SPRITES {
        (ctx.sprite_rects.len() as i32).max(1)
    } else if cfg.sheet_anim_type == SHEET_ANIM_SINGLE_ROW {
        cfg.sheet_tiles_x.max(1)
    } else {
        (cfg.sheet_tiles_x * cfg.sheet_tiles_y).max(1)
    };

    let phase = match cfg.sheet_time_mode {
        SHEET_TIME_SPEED => {
            let s = inverse_lerp(
                cfg.sheet_speed_range[0],
                cfg.sheet_speed_range[1],
                vec3_mag(total_vel),
            );
            evaluate_curve(
                &ctx.curves[MESH_CURVE_SHEET_FRAME],
                ctx.keys,
                s,
                module_value(seed, SHEET_FRAME_SALT),
            )
        }
        SHEET_TIME_FPS => (p.start_lifetime - p.lifetime) * cfg.sheet_fps / (frames as f32),
        _ => {
            let cycles = cfg.sheet_cycle_count.max(1) as f32;
            let mut t = age * cycles;
            t -= t.floor();
            if age >= 1.0_f32 {
                t = 1.0_f32;
            }
            evaluate_curve(
                &ctx.curves[MESH_CURVE_SHEET_FRAME],
                ctx.keys,
                t,
                module_value(seed, SHEET_FRAME_SALT),
            )
        }
    };

    let mut f = evaluate_curve(
        &ctx.curves[MESH_CURVE_SHEET_START_FRAME],
        ctx.keys,
        age,
        module_value(seed, SHEET_START_FRAME_SALT),
    ) + phase;
    f -= f.floor();
    let anim_frame = f * (frames as f32);
    let base_frame = (anim_frame as i32).min(frames - 1);
    let frame = (base_frame + frame_offset) % frames;

    if cfg.sheet_mode == SHEET_MODE_SPRITES {
        let rect = if (frame as usize) < ctx.sprite_rects.len() {
            ctx.sprite_rects[frame as usize]
        } else {
            [0.0, 0.0, 1.0, 1.0]
        };
        return (rect, anim_frame);
    }

    let tiles_x = cfg.sheet_tiles_x.max(1);
    let tiles_y = cfg.sheet_tiles_y.max(1);
    let (column, row) = if cfg.sheet_anim_type == SHEET_ANIM_SINGLE_ROW {
        let r = match cfg.sheet_row_mode {
            SHEET_ROW_RANDOM => {
                ((module_value(seed, SHEET_ROW_SALT) * (tiles_y as f32)) as i32).min(tiles_y - 1)
            }
            SHEET_ROW_MESH_INDEX => mesh_index_of(p, cfg.renderer_mesh_count) % tiles_y,
            _ => cfg.sheet_row_index.clamp(0, tiles_y - 1),
        };
        (frame, r)
    } else {
        (frame % tiles_x, frame / tiles_x)
    };
    let w = 1.0_f32 / (tiles_x as f32);
    let h = 1.0_f32 / (tiles_y as f32);
    (
        [column as f32 * w, 1.0_f32 - (row + 1) as f32 * h, w, h],
        anim_frame,
    )
}

#[inline]
pub(super) fn eval_custom_data(
    ctx: &BuildContext,
    p: &NativeParticle,
    particle_index: usize,
    stream: usize,
) -> [f32; 4] {
    let stored = if stream == 0 {
        ctx.custom1.get(particle_index).copied().unwrap_or([0.0; 4])
    } else {
        ctx.custom2.get(particle_index).copied().unwrap_or([0.0; 4])
    };
    let mode = if stream == 0 {
        ctx.cfg.custom1_mode
    } else {
        ctx.cfg.custom2_mode
    };
    if mode == CUSTOM_MODE_DISABLED {
        return stored;
    }
    let seed = p.random_seed;
    let mut age = p.custom_age;
    if mode == CUSTOM_MODE_COLOR {
        if (ctx.cfg.flags & BUILD_FLAG_CUSTOM_START_RUN) != 0 && p.custom_run != ctx.cfg.custom_run
        {
            age = particle_age01(p);
        }
        let grad_idx = if stream == 0 {
            MESH_GRAD_CUSTOM1_COLOR
        } else {
            MESH_GRAD_CUSTOM2_COLOR
        };
        let salt = CUSTOM_COLOR_SALT_BASE.wrapping_sub(stream as u32);
        return eval_minmax_gradient_float(
            &ctx.gradients[grad_idx],
            ctx.color_keys,
            ctx.alpha_keys,
            age,
            module_value(seed, salt),
        );
    }
    let comp_count = (if stream == 0 {
        ctx.cfg.custom1_comp_count
    } else {
        ctx.cfg.custom2_comp_count
    } as usize)
        .min(4);
    let base_curve = if stream == 0 {
        MESH_CURVE_CUSTOM1_BASE
    } else {
        MESH_CURVE_CUSTOM2_BASE
    };
    let mut out = stored;
    for k in 0..comp_count {
        let salt = CUSTOM_VECTOR_SALT_BASE.wrapping_add((stream * 4 + k) as u32);
        out[k] = evaluate_curve(
            &ctx.curves[base_curve + k],
            ctx.keys,
            age,
            module_value(seed, salt),
        );
    }
    out
}

#[inline(always)]
pub(super) fn eval_flip(
    cfg: &NativeParticleBuildConfig,
    seed: u32,
    is_mesh: bool,
) -> (bool, bool, bool) {
    let flip = cfg.flip;
    if flip[0] == 0.0 && flip[1] == 0.0 && flip[2] == 0.0 {
        return (false, false, false);
    }
    if (cfg.flags & BUILD_FLAG_MEASURED) != 0 {
        if is_mesh {
            let mut st = UnityRng::from_seed(seed.wrapping_add(MESH_FLIP_SALT));
            let fx = st.next_value();
            let fy = st.next_value();
            let fz = st.next_value();
            (
                flip[0] > 0.0 && fx < flip[0],
                flip[1] > 0.0 && fy < flip[1],
                flip[2] > 0.0 && fz < flip[2],
            )
        } else {
            (
                flip[0] > 0.0 && module_value(seed, BILLBOARD_FLIP_U_SALT) < flip[0],
                flip[1] > 0.0 && module_value(seed, BILLBOARD_FLIP_V_SALT) < flip[1],
                false,
            )
        }
    } else {
        (
            flip[0] > 0.0 && unmeasured_random_value(seed, UNMEASURED_FLIP_U) < flip[0],
            flip[1] > 0.0 && unmeasured_random_value(seed, UNMEASURED_FLIP_V) < flip[1],
            flip[2] > 0.0 && unmeasured_random_value(seed, UNMEASURED_FLIP_W) < flip[2],
        )
    }
}

#[inline(always)]
pub(super) fn apply_flip_uv(mut rect: [f32; 4], flip_u: bool, flip_v: bool) -> [f32; 4] {
    if flip_u {
        rect[0] += rect[2];
        rect[2] = -rect[2];
    }
    if flip_v {
        rect[1] += rect[3];
        rect[3] = -rect[3];
    }
    rect
}
