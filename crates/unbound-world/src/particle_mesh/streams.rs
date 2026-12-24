//! Custom vertex stream packing for quad and mesh particles.

use super::color::color32_from_color_round_even;
use super::eval::{BuildContext, eval_custom_data};
use super::math::mesh_index_of;
use super::types::*;
use crate::particles::{NativeParticle, UnityRng, vec3_mag};

#[inline]
pub(super) fn stream_width(stream: u8) -> usize {
    match stream {
        STREAM_POSITION | STREAM_NORMAL | STREAM_TANGENT | STREAM_COLOR => 0,
        STREAM_UV
        | STREAM_UV2
        | STREAM_UV3
        | STREAM_UV4
        | STREAM_SIZE_XY
        | 24 // StableRandomXY
        | 28 // VaryingRandomXY
        | 32 // Custom1XY
        | 36 // Custom2XY
        | STREAM_NOISE_SUM_XY
        | STREAM_NOISE_IMPULSE_XY
        | STREAM_COLOR_PACKED_TWO_FLOATS => 2,
        STREAM_CENTER
        | STREAM_SIZE_XYZ
        | STREAM_ROTATION_3D
        | STREAM_ROTATION_SPEED_3D
        | STREAM_VELOCITY
        | 25 // StableRandomXYZ
        | 29 // VaryingRandomXYZ
        | 33 // Custom1XYZ
        | 37 // Custom2XYZ
        | STREAM_NOISE_SUM_XYZ
        | STREAM_NOISE_IMPULSE_XYZ
        | STREAM_MESH_AXIS_OF_ROTATION
        | STREAM_NEXT_TRAIL_CENTER
        | STREAM_PREV_TRAIL_CENTER => 3,
        26 // StableRandomXYZW
        | STREAM_VARYING_RANDOM_XYZW
        | STREAM_CUSTOM1_XYZW
        | STREAM_CUSTOM2_XYZW => 4,
        _ => 1,
    }
}

#[inline(always)]
fn stream_random(seed: u32) -> f32 {
    let mut rng = UnityRng::from_seed(seed.wrapping_add(STREAM_RANDOM_SALT));
    rng.next_value()
}

/// Writes custom packed UV channels for vertices `[first .. first + local_count)`.
/// Only invoked when `BUILD_FLAG_FAST_DEFAULT_UV` is NOT set!
#[allow(clippy::too_many_arguments)]
pub(super) unsafe fn write_particle_streams(
    ctx: &BuildContext,
    p: &NativeParticle,
    particle_index: usize,
    first: usize,
    local_count: usize,
    position: [f32; 3],
    stream_size: [f32; 3],
    world_vel: [f32; 3],
    age01: f32,
    anim_frame: f32,
    sheet_uv: [f32; 4],
    next_uv: [f32; 4],
    base_uvs: *const [f32; 4],
    colors: *const [u8; 4],
    fallback_color: [u8; 4],
    source_mesh: Option<&NativeSourceMesh>,
    uv_ptrs: &[*mut [f32; 4]; 8],
) {
    let cfg = ctx.cfg;
    let channels = (cfg.uv_channel_count as usize).min(8);
    if channels == 0 && (cfg.flags & BUILD_FLAG_MESH_UV1) == 0 {
        return;
    }

    let custom1 = if (cfg.flags & BUILD_FLAG_NEED_CUSTOM1) != 0 {
        eval_custom_data(ctx, p, particle_index, 0)
    } else {
        [0.0; 4]
    };
    let custom2 = if (cfg.flags & BUILD_FLAG_NEED_CUSTOM2) != 0 {
        eval_custom_data(ctx, p, particle_index, 1)
    } else {
        [0.0; 4]
    };

    // Precompute all per-particle invariant streams ONCE into `base_packed` and record only the
    // small set of per-vertex varying streams (UV, UV2..4, VertexID, per-vertex packed color) so
    // the inner per-vertex loop avoids switching over all streams or re-packing invariant fields.
    let mut stable_rand_ready = false;
    let mut stable_rand = [0.0_f32; 4];
    let mut varying_rand_ready = false;
    let mut varying_rand = [0.0_f32; 4];
    let mut speed_val = -1.0_f32;
    let mut mesh_idx_val = i32::MIN;
    let anim_blend = anim_frame - anim_frame.floor();
    let inv_start_life = 1.0_f32 / p.start_lifetime;
    let mesh_uv1 = (cfg.flags & BUILD_FLAG_MESH_UV1) != 0;
    let write_ch = if mesh_uv1 { channels.max(2) } else { channels };
    let color_varies = !colors.is_null()
        || source_mesh.is_some_and(|sm| !sm.colors.is_null() && sm.color_count > 0);

    // Cache base uv0 for quad vertices before overwriting uv_ptrs[0] in-place!
    let mut quad_base_uv = [[0.0_f32; 4]; 4];
    let is_quad = source_mesh.is_none() && local_count <= 4;
    if is_quad && !base_uvs.is_null() {
        for local in 0..local_count {
            quad_base_uv[local] = unsafe { *base_uvs.add(local) };
        }
    }

    let mut base_packed = [[0.0_f32; 4]; 8];
    let mut varying = [(0u8, 0u8); 32];
    let mut n_varying = 0usize;
    let mut cursor = 0usize;
    for &stream in ctx.streams {
        let width = stream_width(stream);
        if width == 0 {
            continue;
        }
        let per_vertex = matches!(
            stream,
            STREAM_UV | STREAM_UV2 | STREAM_UV3 | STREAM_UV4 | STREAM_VERTEX_ID
        ) || (stream == STREAM_COLOR_PACKED_TWO_FLOATS && color_varies);
        if per_vertex {
            if cursor < 32 && n_varying < varying.len() {
                varying[n_varying] = (stream, cursor as u8);
                n_varying += 1;
            }
            cursor += width;
            continue;
        }
        let value: [f32; 4] = if (STREAM_STABLE_RANDOM_X..=STREAM_VARYING_RANDOM_XYZW)
            .contains(&stream)
        {
            if stream >= STREAM_VARYING_RANDOM_X {
                if !varying_rand_ready {
                    let seed = p
                        .random_seed
                        .wrapping_add(((age01 * 100.0_f32) * 100_000.0_f32) as u32);
                    for c in 0..4u32 {
                        varying_rand[c as usize] = stream_random(seed.wrapping_add(c));
                    }
                    varying_rand_ready = true;
                }
                varying_rand
            } else {
                if !stable_rand_ready {
                    let seed = p.random_seed;
                    for c in 0..4u32 {
                        stable_rand[c as usize] = stream_random(seed.wrapping_add(c));
                    }
                    stable_rand_ready = true;
                }
                stable_rand
            }
        } else if (STREAM_CUSTOM1_X..=STREAM_CUSTOM1_XYZW).contains(&stream) {
            custom1
        } else if (STREAM_CUSTOM2_X..=STREAM_CUSTOM2_XYZW).contains(&stream) {
            custom2
        } else {
            match stream {
                STREAM_ANIM_BLEND => [anim_blend, 0.0, 0.0, 0.0],
                STREAM_ANIM_FRAME => [anim_frame, 0.0, 0.0, 0.0],
                STREAM_CENTER => [position[0], position[1], position[2], 0.0],
                STREAM_SIZE_X | STREAM_SIZE_XY | STREAM_SIZE_XYZ => {
                    [stream_size[0], stream_size[1], stream_size[2], 0.0]
                }
                STREAM_ROTATION => [p.rotation[2], 0.0, 0.0, 0.0],
                STREAM_ROTATION_3D => [p.rotation[0], p.rotation[1], p.rotation[2], 0.0],
                STREAM_ROTATION_SPEED => [p.angular_velocity[2], 0.0, 0.0, 0.0],
                STREAM_ROTATION_SPEED_3D => [
                    p.angular_velocity[0],
                    p.angular_velocity[1],
                    p.angular_velocity[2],
                    0.0,
                ],
                STREAM_VELOCITY => [world_vel[0], world_vel[1], world_vel[2], 0.0],
                STREAM_SPEED => {
                    if speed_val < 0.0 {
                        speed_val = vec3_mag(world_vel);
                    }
                    [speed_val, 0.0, 0.0, 0.0]
                }
                STREAM_AGE_PERCENT => [age01, 0.0, 0.0, 0.0],
                STREAM_INV_START_LIFETIME => [inv_start_life, 0.0, 0.0, 0.0],
                STREAM_MESH_INDEX => {
                    if mesh_idx_val == i32::MIN {
                        mesh_idx_val = mesh_index_of(p, cfg.renderer_mesh_count);
                    }
                    [mesh_idx_val as f32, 0.0, 0.0, 0.0]
                }
                STREAM_PARTICLE_INDEX => [particle_index as f32, 0.0, 0.0, 0.0],
                STREAM_COLOR_PACKED_TWO_FLOATS => [
                    fallback_color[0] as f32 + fallback_color[1] as f32 * (0.999_f32 / 255.0_f32),
                    fallback_color[2] as f32 + fallback_color[3] as f32 * (0.999_f32 / 255.0_f32),
                    0.0,
                    0.0,
                ],
                STREAM_MESH_AXIS_OF_ROTATION => [
                    p.axis_of_rotation[0],
                    p.axis_of_rotation[1],
                    p.axis_of_rotation[2],
                    0.0,
                ],
                STREAM_NOISE_SUM_X | STREAM_NOISE_SUM_XY | STREAM_NOISE_SUM_XYZ => {
                    [p.noise_sum[0], p.noise_sum[1], p.noise_sum[2], 0.0]
                }
                STREAM_NOISE_IMPULSE_X | STREAM_NOISE_IMPULSE_XY | STREAM_NOISE_IMPULSE_XYZ => [
                    p.noise_impulse[0],
                    p.noise_impulse[1],
                    p.noise_impulse[2],
                    0.0,
                ],
                _ => [0.0; 4],
            }
        };
        for c in 0..width {
            let ch = cursor >> 2;
            if ch < 8 {
                base_packed[ch][cursor & 3] = value[c];
            }
            cursor += 1;
        }
    }

    // Fast path 1: every active stream is per-particle constant (no per-vertex variation).
    if n_varying == 0 && !mesh_uv1 {
        for ch in 0..write_ch {
            let dst = uv_ptrs[ch];
            if !dst.is_null() {
                let slice = unsafe { std::slice::from_raw_parts_mut(dst.add(first), local_count) };
                slice.fill(base_packed[ch]);
            }
        }
        return;
    }

    // Fast path 2: only `STREAM_UV` at slot 0 varies per vertex (the dominant custom-stream
    // layout: UV + AnimBlend / Center / Size / AgePercent / Custom1 / StableRandom / etc.).
    if n_varying == 1 && varying[0] == (STREAM_UV, 0) && !mesh_uv1 {
        let dst0 = uv_ptrs[0];
        if !dst0.is_null() {
            let z = base_packed[0][2];
            let w = base_packed[0][3];
            if is_quad {
                for local in 0..local_count {
                    let u = quad_base_uv[local];
                    unsafe { *dst0.add(first + local) = [u[0], u[1], z, w] };
                }
            } else if !base_uvs.is_null() {
                for local in 0..local_count {
                    let u = unsafe { *base_uvs.add(local) };
                    unsafe { *dst0.add(first + local) = [u[0], u[1], z, w] };
                }
            } else {
                let slice = unsafe { std::slice::from_raw_parts_mut(dst0.add(first), local_count) };
                slice.fill([0.0, 0.0, z, w]);
            }
        }
        for ch in 1..write_ch {
            let dst = uv_ptrs[ch];
            if !dst.is_null() {
                let slice = unsafe { std::slice::from_raw_parts_mut(dst.add(first), local_count) };
                slice.fill(base_packed[ch]);
            }
        }
        return;
    }

    let fb_tint = [
        fallback_color[0] as f32 / 255.0_f32,
        fallback_color[1] as f32 / 255.0_f32,
        fallback_color[2] as f32 / 255.0_f32,
        fallback_color[3] as f32 / 255.0_f32,
    ];
    for local in 0..local_count {
        let vertex = first + local;
        let mut packed = base_packed;
        for &(stream, slot) in &varying[..n_varying] {
            let width = stream_width(stream);
            let value: [f32; 4] = match stream {
                STREAM_UV => {
                    if is_quad {
                        quad_base_uv[local]
                    } else if !base_uvs.is_null() {
                        unsafe { *base_uvs.add(local) }
                    } else {
                        [0.0; 4]
                    }
                }
                STREAM_UV2 | STREAM_UV3 | STREAM_UV4 => {
                    let input = (stream - STREAM_UV) as usize;
                    if let Some(sm) = source_mesh {
                        let ptr = sm.uvs[input];
                        let len = sm.uv_lens[input] as usize;
                        if !ptr.is_null() && local < len {
                            let mut u = unsafe { *ptr.add(local) };
                            if (cfg.flags & BUILD_FLAG_SHEET_ENABLED) != 0
                                && (cfg.sheet_uv_channel_mask & (1u8 << input)) != 0
                            {
                                u[0] = sheet_uv[0] + u[0] * sheet_uv[2];
                                u[1] = sheet_uv[1] + u[1] * sheet_uv[3];
                            }
                            u
                        } else {
                            [0.0; 4]
                        }
                    } else if stream == STREAM_UV2 {
                        let c = QUAD_CORNER_UVS[local & 3];
                        [
                            next_uv[0] + c[0] * next_uv[2],
                            next_uv[1] + c[1] * next_uv[3],
                            0.0,
                            0.0,
                        ]
                    } else {
                        [0.0; 4]
                    }
                }
                STREAM_VERTEX_ID => [local as f32, 0.0, 0.0, 0.0],
                STREAM_COLOR_PACKED_TWO_FLOATS => {
                    let col = if !colors.is_null() {
                        unsafe { *colors.add(local) }
                    } else if let Some(sm) = source_mesh {
                        if !sm.colors.is_null() && local < sm.color_count as usize {
                            let sc = unsafe { *sm.colors.add(local) };
                            color32_from_color_round_even([
                                (sc[0] as f32 / 255.0_f32) * fb_tint[0],
                                (sc[1] as f32 / 255.0_f32) * fb_tint[1],
                                (sc[2] as f32 / 255.0_f32) * fb_tint[2],
                                (sc[3] as f32 / 255.0_f32) * fb_tint[3],
                            ])
                        } else {
                            fallback_color
                        }
                    } else {
                        fallback_color
                    };
                    [
                        col[0] as f32 + col[1] as f32 * (0.999_f32 / 255.0_f32),
                        col[2] as f32 + col[3] as f32 * (0.999_f32 / 255.0_f32),
                        0.0,
                        0.0,
                    ]
                }
                _ => [0.0; 4],
            };
            let mut cur = slot as usize;
            for c in 0..width {
                let ch = cur >> 2;
                if ch < 8 {
                    packed[ch][cur & 3] = value[c];
                }
                cur += 1;
            }
        }
        if mesh_uv1 {
            if let Some(sm) = source_mesh {
                let ptr = sm.uvs[1];
                let len = sm.uv_lens[1] as usize;
                packed[1] = if !ptr.is_null() && local < len {
                    let mut u = unsafe { *ptr.add(local) };
                    if (cfg.flags & BUILD_FLAG_SHEET_ENABLED) != 0
                        && (cfg.sheet_uv_channel_mask & (1u8 << 1)) != 0
                    {
                        u[0] = sheet_uv[0] + u[0] * sheet_uv[2];
                        u[1] = sheet_uv[1] + u[1] * sheet_uv[3];
                    }
                    u
                } else {
                    [0.0; 4]
                };
            } else {
                packed[1] = [0.0; 4];
            }
        }
        for ch in 0..write_ch {
            let dst = uv_ptrs[ch];
            if !dst.is_null() {
                unsafe { *dst.add(vertex) = packed[ch] };
            }
        }
    }
}
