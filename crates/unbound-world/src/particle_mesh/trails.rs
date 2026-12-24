//! Trail and ribbon geometry builder (`build_trails_impl`).

use super::color::{color_to_bytes, eval_minmax_gradient_float, gamma_u8_to_linear, trail_tint};
use super::math::{
    cross3, dot3, mat_mul_point3x4, vec3_is_finite, vec3_lerp_unclamped, vec3_max, vec3_min,
    vec3_neg,
};
use super::scratch::{
    MeshScratch, SCRATCH, SyncOutputs, TRAIL_PARALLEL_SCRATCH, TrailParallelScratch,
};
use super::streams::stream_width;
use super::types::*;
use crate::particles::{
    NativeKeyframe, clamp01, evaluate_curve, vec3_add, vec3_mag, vec3_normalize, vec3_scale_scalar,
    vec3_sqr_mag, vec3_sub,
};

// ---------------------------------------------------------------------------
// Trail & Ribbon geometry builder (`build_trails`)
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
unsafe fn write_trail_streams(
    streams: &[u8],
    uv_channel_count: usize,
    first: usize,
    next: [f32; 3],
    previous: [f32; 3],
    percent: f32,
    width: f32,
    base_uvs: [[f32; 4]; 2],
    color: [u8; 4],
    uv_ptrs: &[*mut [f32; 4]; 8],
) {
    let channels = uv_channel_count.min(8);
    if channels == 0 {
        return;
    }
    for k in 0..2 {
        let vertex = first + k;
        let mut packed = [[0.0_f32; 4]; 8];
        let mut cursor = 0usize;
        for &stream in streams {
            let count = stream_width(stream);
            if count == 0 {
                continue;
            }
            let value = match stream {
                STREAM_UV => base_uvs[k],
                STREAM_NEXT_TRAIL_CENTER => [next[0], next[1], next[2], 0.0],
                STREAM_PREV_TRAIL_CENTER => [previous[0], previous[1], previous[2], 0.0],
                STREAM_PERCENTAGE_ALONG_TRAIL => [percent, 0.0, 0.0, 0.0],
                STREAM_TRAIL_WIDTH => [width, 0.0, 0.0, 0.0],
                STREAM_COLOR_PACKED_TWO_FLOATS => [
                    color[0] as f32 + color[1] as f32 * (0.999_f32 / 255.0_f32),
                    color[2] as f32 + color[3] as f32 * (0.999_f32 / 255.0_f32),
                    0.0,
                    0.0,
                ],
                _ => [0.0; 4],
            };
            for c in 0..count {
                let ch = cursor >> 2;
                if ch < 8 {
                    packed[ch][cursor & 3] = value[c];
                }
                cursor += 1;
            }
        }
        for ch in 0..channels {
            let dst = uv_ptrs[ch];
            if !dst.is_null() {
                unsafe { *dst.add(vertex) = packed[ch] };
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
/// Emits one trail into `outputs` starting at `(*vertex_count, *index_count)`, updating bounds.
/// Returns `false` on bounds/capacity overflow.
#[allow(clippy::too_many_arguments)]
pub(super) fn emit_single_trail(
    trail: &NativeTrailInput,
    all_points: &[[f32; 3]],
    all_times: &[f32],
    ribbon_widths: &[f32],
    ribbon_colors: &[[u8; 4]],
    cfg: &NativeTrailBuildConfig,
    keys: &[NativeKeyframe],
    color_keys: &[NativeGradientColorKey],
    alpha_keys: &[NativeGradientAlphaKey],
    streams: &[u8],
    outputs: &NativeParticleMeshOutputs,
    s: &mut MeshScratch,
    vertex_count: &mut usize,
    index_count: &mut usize,
    min_pt: &mut [f32; 3],
    max_pt: &mut [f32; 3],
) -> bool {
    let flags = cfg.flags;
    let measured = (flags & TRAIL_FLAG_MEASURED) != 0;
    let linear = (flags & TRAIL_FLAG_LINEAR) != 0;
    let world_space = (flags & TRAIL_FLAG_WORLD_SPACE) != 0;
    let sim_world = (flags & TRAIL_FLAG_SIM_WORLD) != 0;
    let size_affects_width = (flags & TRAIL_FLAG_SIZE_AFFECTS_WIDTH) != 0;
    let write_normals = (flags & TRAIL_FLAG_STREAM_NORMALS) != 0 && !outputs.normals.is_null();
    let write_tangents = (flags & TRAIL_FLAG_STREAM_TANGENTS) != 0 && !outputs.tangents.is_null();
    let write_colors = (flags & TRAIL_FLAG_STREAM_COLORS) != 0 && !outputs.colors.is_null();
    let fast_uv = (flags & TRAIL_FLAG_FAST_DEFAULT_UV) != 0;
    let view = &cfg.view;
    let v_cap = outputs.vertex_capacity as usize;
    let i_cap = outputs.index_capacity as usize;

    let p_cnt = trail.point_count as usize;
    if p_cnt == 0 {
        return true;
    }
    let p_off = trail.point_offset as usize;
    let Some(p_end) = p_off.checked_add(p_cnt) else {
        return false;
    };
    if p_end > all_points.len() {
        return false;
    }
    let t_points = &all_points[p_off..p_end];
    let ribbon = (trail.flags & TRAIL_INPUT_RIBBON) != 0;
    let orphan = (trail.flags & TRAIL_INPUT_ORPHAN) != 0;

    s.trail_points.clear();
    s.trail_widths.clear();
    s.trail_colors.clear();

    let push_pt = |pts: &mut Vec<[f32; 3]>,
                   ws: &mut Vec<f32>,
                   cs: &mut Vec<[u8; 4]>,
                   pt: [f32; 3],
                   w: f32,
                   c: [u8; 4]| {
        if ribbon
            && !pts.is_empty()
            && vec3_sqr_mag(vec3_sub(pt, *pts.last().unwrap())) <= 1e-12_f32
        {
            return;
        }
        pts.push(pt);
        ws.push(w);
        cs.push(c);
    };

    let head_src = if measured && world_space && !sim_world && orphan {
        t_points[p_cnt - 1]
    } else {
        trail.head
    };
    let head = mat_mul_point3x4(&cfg.to_world, head_src);
    push_pt(
        &mut s.trail_points,
        &mut s.trail_widths,
        &mut s.trail_colors,
        head,
        trail.width,
        trail.color,
    );

    if measured && !ribbon {
        for i in (0..p_cnt).rev() {
            let pt = mat_mul_point3x4(&cfg.to_world, t_points[i]);
            push_pt(
                &mut s.trail_points,
                &mut s.trail_widths,
                &mut s.trail_colors,
                pt,
                trail.width,
                trail.color,
            );
        }
        if s.trail_points.len() >= 3 && p_off.saturating_add(2) <= all_times.len() {
            let oldest = all_times[p_off];
            let denom = all_times[p_off + 1] - oldest;
            if denom > 0.0 {
                let lerp_t =
                    clamp01((((cfg.trail_time - oldest as f64) as f32) - trail.lifetime) / denom);
                let last_i = s.trail_points.len() - 1;
                let a = s.trail_points[last_i];
                let b = s.trail_points[last_i - 1];
                s.trail_points[last_i] = vec3_lerp_unclamped(a, b, lerp_t);
            }
        }
    } else {
        let mut newer_time = trail.head_time;
        let cutoff = (cfg.trail_time as f32) - trail.lifetime;
        let r_off = trail.ribbon_offset as usize;
        for i in (0..p_cnt).rev() {
            let pt = mat_mul_point3x4(&cfg.to_world, t_points[i]);
            if !ribbon && p_off + i < all_times.len() && all_times[p_off + i] < cutoff {
                let ti = all_times[p_off + i];
                if newer_time > ti {
                    let prev = *s.trail_points.last().unwrap();
                    let lerped = vec3_lerp_unclamped(pt, prev, (cutoff - ti) / (newer_time - ti));
                    push_pt(
                        &mut s.trail_points,
                        &mut s.trail_widths,
                        &mut s.trail_colors,
                        lerped,
                        trail.width,
                        trail.color,
                    );
                }
                break;
            }
            let (w, c) =
                if ribbon && r_off + i < ribbon_widths.len() && r_off + i < ribbon_colors.len() {
                    (ribbon_widths[r_off + i], ribbon_colors[r_off + i])
                } else {
                    (trail.width, trail.color)
                };
            push_pt(
                &mut s.trail_points,
                &mut s.trail_widths,
                &mut s.trail_colors,
                pt,
                w,
                c,
            );
            if p_off + i < all_times.len() {
                newer_time = all_times[p_off + i];
            }
        }
    }

    let n_pts = s.trail_points.len();
    if n_pts < 2 {
        return true;
    }
    let Some(add_v) = n_pts.checked_mul(2) else {
        return false;
    };
    let Some(add_i) = (n_pts - 1).checked_mul(6) else {
        return false;
    };
    let Some(needed_v) = vertex_count.checked_add(add_v) else {
        return false;
    };
    let Some(needed_i) = index_count.checked_add(add_i) else {
        return false;
    };
    if needed_v > i32::MAX as usize
        || needed_i > i32::MAX as usize
        || needed_v > v_cap
        || needed_i > i_cap
        || outputs.positions.is_null()
        || outputs.indices.is_null()
    {
        return false;
    }

    s.trail_distances.clear();
    let mut total = 0.0_f32;
    s.trail_distances.push(0.0);
    for i in 1..n_pts {
        total += vec3_mag(vec3_sub(s.trail_points[i], s.trail_points[i - 1]));
        s.trail_distances.push(total);
    }

    s.trail_sides.clear();
    if measured {
        let dir_cutoff = if n_pts > 2 { 1e-5_f32 } else { 1e-30_f32 };
        let mut has_prev_dir = false;
        let mut prev_dir = [0.0_f32; 3];
        for i in 0..n_pts - 1 {
            let mut dir = vec3_sub(s.trail_points[i], s.trail_points[i + 1]);
            let mut has_dir = vec3_sqr_mag(dir) >= dir_cutoff;
            if !has_dir && i + 2 < n_pts {
                dir = vec3_sub(s.trail_points[i + 1], s.trail_points[i + 2]);
                has_dir = vec3_sqr_mag(dir) >= dir_cutoff;
            }
            if has_dir {
                has_prev_dir = true;
                prev_dir = dir;
            } else if has_prev_dir {
                dir = prev_dir;
                has_dir = true;
            }
            let (dx, dy, dz) = if has_dir {
                (
                    dot3(dir, view.right),
                    dot3(dir, view.up),
                    -dot3(dir, view.forward),
                )
            } else {
                (1.0_f32, 0.0, 0.0)
            };
            let cam_rel = vec3_sub(s.trail_points[i], view.position);
            let mut cx = dot3(cam_rel, view.right);
            let mut cy = dot3(cam_rel, view.up);
            let mut cz = -dot3(cam_rel, view.forward);
            cx = (if cx < 0.0 { -1.0_f32 } else { 1.0_f32 }) * cx.abs().max(0.01_f32);
            cy = (if cy < 0.0 { -1.0_f32 } else { 1.0_f32 }) * cy.abs().max(0.01_f32);
            cz = (if cz < 0.0 { -1.0_f32 } else { 1.0_f32 }) * cz.abs().max(0.01_f32);
            let sx = cy * dz - cz * dy;
            let sy = cz * dx - cx * dz;
            let slen = (sx * sx + sy * sy).sqrt();
            let side = if slen > 0.0 {
                vec3_add(
                    vec3_scale_scalar(view.right, sx / slen),
                    vec3_scale_scalar(view.up, sy / slen),
                )
            } else {
                vec3_neg(view.up)
            };
            s.trail_sides.push(side);
        }
    } else {
        for i in 0..n_pts - 1 {
            let mut direction = vec3_sub(s.trail_points[i + 1], s.trail_points[i]);
            let mut j = i + 2;
            while vec3_sqr_mag(direction) <= 1e-12_f32 && j < n_pts {
                direction = vec3_sub(s.trail_points[j], s.trail_points[i]);
                j += 1;
            }
            let to_cam = if view.orthographic != 0 {
                vec3_neg(view.forward)
            } else {
                vec3_normalize(vec3_sub(view.position, s.trail_points[i]))
            };
            let mut side = vec3_normalize(cross3(vec3_normalize(direction), to_cam));
            side = vec3_normalize(vec3_sub(
                side,
                vec3_scale_scalar(view.forward, dot3(side, view.forward)),
            ));
            s.trail_sides.push(if vec3_sqr_mag(side) > 0.0 {
                side
            } else {
                view.right
            });
        }
    }

    let ribbon_base_width = if size_affects_width || !measured {
        cfg.maximum_size
    } else {
        1.0_f32
    };
    let smoothing_width = (if ribbon {
        ribbon_base_width * cfg.width_over_trail.scalar
    } else {
        trail.width
    }) * cfg.uniform_scale;

    for i in 1..s.trail_sides.len() {
        let length = s.trail_distances[i + 1] - s.trail_distances[i];
        if smoothing_width <= 0.0 || length >= 2.0_f32 * smoothing_width {
            continue;
        }
        let weight = (length / smoothing_width - 1.0_f32).max(0.0_f32);
        let s_prev = s.trail_sides[i - 1];
        let s_curr = s.trail_sides[i];
        let mean = vec3_scale_scalar(vec3_add(s_prev, s_curr), 0.5_f32);
        s.trail_sides[i - 1] = vec3_normalize(vec3_add(
            mean,
            vec3_scale_scalar(vec3_sub(s_prev, mean), weight),
        ));
        s.trail_sides[i] = vec3_normalize(vec3_add(
            mean,
            vec3_scale_scalar(vec3_sub(s_curr, mean), weight),
        ));
    }

    // Hoist constant width/color modes outside the per-point loop.
    let const_width_eval = if cfg.width_over_trail.mode == crate::particles::CURVE_MODE_CONSTANT {
        Some(cfg.width_over_trail.scalar)
    } else if cfg.width_over_trail.mode == crate::particles::CURVE_MODE_TWO_CONSTANTS {
        Some(evaluate_curve(
            &cfg.width_over_trail,
            keys,
            0.0,
            trail.width_random,
        ))
    } else {
        None
    };
    let const_grad_bytes = if cfg.color_over_trail.mode == GRADIENT_MODE_COLOR
        || cfg.color_over_trail.mode == GRADIENT_MODE_TWO_COLORS
    {
        Some(color_to_bytes(eval_minmax_gradient_float(
            &cfg.color_over_trail,
            color_keys,
            alpha_keys,
            0.0,
            trail.color_random,
        )))
    } else {
        None
    };

    let start = *vertex_count;
    let seg_last = s.trail_sides.len() - 1;
    let inv_total = if total > 0.0 {
        1.0_f32 / total
    } else {
        0.0_f32
    };
    let inv_n_minus_1 = 1.0_f32 / ((n_pts - 1) as f32);
    for i in 0..n_pts {
        let pt = s.trail_points[i];
        let t = if total > 0.0 {
            s.trail_distances[i] * inv_total
        } else {
            0.0
        };
        let prev_pt = s.trail_points[i.saturating_sub(1)];
        let next_pt = s.trail_points[(i + 1).min(n_pts - 1)];
        let to_camera = if measured || view.orthographic != 0 {
            vec3_neg(view.forward)
        } else {
            vec3_normalize(vec3_sub(view.position, pt))
        };
        let mut side = s.trail_sides[i.min(seg_last)];
        let tangent = vec3_normalize(cross3(to_camera, side));
        if i > 0 && i + 1 < n_pts {
            let incoming = s.trail_sides[i - 1];
            let denom = 1.0_f32 + dot3(incoming, side);
            if denom > 1e-6_f32 {
                let d_sub = vec3_sqr_mag(vec3_sub(side, incoming));
                let d_add = vec3_sqr_mag(vec3_add(side, incoming));
                let blend = clamp01(50.0_f32 * d_sub.min(d_add));
                let miter = vec3_scale_scalar(vec3_add(incoming, side), 1.0_f32 / denom);
                side = vec3_lerp_unclamped(incoming, miter, blend);
            }
            let cap_seg = (i - 1).max(1);
            let cap = if smoothing_width > 0.0 {
                (3.0_f32
                    * clamp01(
                        (s.trail_distances[cap_seg] - s.trail_distances[cap_seg - 1])
                            / (2.0_f32 * smoothing_width),
                    ))
                .max(1.0_f32)
            } else {
                3.0_f32
            };
            if vec3_sqr_mag(side) > cap * cap {
                side = vec3_scale_scalar(vec3_normalize(side), cap);
            }
        }

        let width_mult = match const_width_eval {
            Some(w) => w,
            None => evaluate_curve(&cfg.width_over_trail, keys, t, trail.width_random),
        };
        let width = s.trail_widths[i] * cfg.uniform_scale * width_mult;
        let grad_bytes = match const_grad_bytes {
            Some(gb) => gb,
            None => color_to_bytes(eval_minmax_gradient_float(
                &cfg.color_over_trail,
                color_keys,
                alpha_keys,
                t,
                trail.color_random,
            )),
        };
        let tinted = trail_tint(s.trail_colors[i], grad_bytes);
        let c = if linear {
            // Matches `TrailColor(((Color)tinted).linear)` via bit-exact 256-entry LUT.
            color_to_bytes([
                gamma_u8_to_linear(tinted[0]),
                gamma_u8_to_linear(tinted[1]),
                gamma_u8_to_linear(tinted[2]),
                tinted[3] as f32 / 255.0_f32,
            ])
        } else {
            tinted
        };
        let u = match cfg.texture_mode {
            TRAIL_TEX_TILE => s.trail_distances[i] * cfg.texture_scale_x,
            TRAIL_TEX_DISTRIBUTE_PER_SEGMENT => (i as f32) * inv_n_minus_1,
            TRAIL_TEX_REPEAT_PER_SEGMENT => i as f32,
            _ => t,
        };
        let first = *vertex_count;
        let half_side = vec3_scale_scalar(side, width * 0.5_f32);
        let p_top = vec3_add(pt, half_side);
        let p_bot = vec3_sub(pt, half_side);
        let tan4 = [tangent[0], tangent[1], tangent[2], 1.0_f32];
        let uvs2 = [[u, 1.0_f32, 0.0, 0.0], [u, 0.0_f32, 0.0, 0.0]];

        unsafe {
            *outputs.positions.add(first) = p_top;
            *outputs.positions.add(first + 1) = p_bot;
            if write_normals {
                *outputs.normals.add(first) = to_camera;
                *outputs.normals.add(first + 1) = to_camera;
            }
            if write_tangents {
                *outputs.tangents.add(first) = tan4;
                *outputs.tangents.add(first + 1) = tan4;
            }
            if write_colors {
                *outputs.colors.add(first) = c;
                *outputs.colors.add(first + 1) = c;
            }
            if fast_uv {
                if !outputs.uvs[0].is_null() {
                    *outputs.uvs[0].add(first) = uvs2[0];
                    *outputs.uvs[0].add(first + 1) = uvs2[1];
                }
            } else {
                write_trail_streams(
                    streams,
                    cfg.uv_channel_count as usize,
                    first,
                    next_pt,
                    prev_pt,
                    u,
                    width,
                    uvs2,
                    c,
                    &outputs.uvs,
                );
            }
        }
        *vertex_count += 2;
        *min_pt = vec3_min(*min_pt, pt);
        *max_pt = vec3_max(*max_pt, pt);
    }

    for i in 0..n_pts - 1 {
        let a = (start + i * 2) as i32;
        unsafe {
            let dst = outputs.indices.add(*index_count);
            *dst = a;
            *dst.add(1) = a + 2;
            *dst.add(2) = a + 1;
            *dst.add(3) = a + 1;
            *dst.add(4) = a + 2;
            *dst.add(5) = a + 3;
        }
        *index_count += 6;
    }
    true
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build_trails_impl(
    trails: &[NativeTrailInput],
    all_points: &[[f32; 3]],
    all_times: &[f32],
    ribbon_widths: &[f32],
    ribbon_colors: &[[u8; 4]],
    cfg: &NativeTrailBuildConfig,
    keys: &[NativeKeyframe],
    color_keys: &[NativeGradientColorKey],
    alpha_keys: &[NativeGradientAlphaKey],
    streams: &[u8],
    outputs: &NativeParticleMeshOutputs,
    allow_inner_parallel: bool,
) -> Option<NativeParticleMeshResult> {
    let measured = (cfg.flags & TRAIL_FLAG_MEASURED) != 0;
    let v_cap = outputs.vertex_capacity as usize;
    let i_cap = outputs.index_capacity as usize;

    // For measured PerParticle trails (`!ribbon`), every non-empty trail produces an exact
    // `n_pts = point_count + 1` points (`2 * n_pts` vertices, `6 * (n_pts - 1)` indices), so
    // disjoint output offsets can be precomputed in O(trails.len()) and fanned out across cores.
    let can_parallel = allow_inner_parallel
        && measured
        && trails.len() >= PARALLEL_TRAIL_MIN_TRAILS
        && !outputs.positions.is_null()
        && !outputs.indices.is_null()
        && trails.iter().all(|t| (t.flags & TRAIL_INPUT_RIBBON) == 0);

    if can_parallel {
        // Pre-sum without allocating so short-trail systems stay completely allocation-free.
        let mut total_v = 0usize;
        let mut total_i = 0usize;
        for trail in trails {
            let p_cnt = trail.point_count as usize;
            if p_cnt == 0 {
                continue;
            }
            let p_off = trail.point_offset as usize;
            let p_end = p_off.checked_add(p_cnt)?;
            if p_end > all_points.len() {
                return None;
            }
            let n_pts = p_cnt.checked_add(1)?;
            total_v = total_v.checked_add(n_pts.checked_mul(2)?)?;
            total_i = total_i.checked_add(p_cnt.checked_mul(6)?)?;
        }
        if total_v > i32::MAX as usize
            || total_i > i32::MAX as usize
            || total_v > v_cap
            || total_i > i_cap
        {
            return None;
        }
        if total_v == 0 {
            return Some(NativeParticleMeshResult::default());
        }
        if total_v >= PARALLEL_TRAIL_MIN_VERTS {
            let (min_pt, max_pt) = TRAIL_PARALLEL_SCRATCH.with(|cell| {
                let mut ps = cell.borrow_mut();
                let TrailParallelScratch {
                    v_offsets,
                    i_offsets,
                    chunk_bounds,
                } = &mut *ps;
                v_offsets.clear();
                i_offsets.clear();
                v_offsets.reserve(trails.len());
                i_offsets.reserve(trails.len());
                let mut cur_v = 0usize;
                let mut cur_i = 0usize;
                for trail in trails {
                    v_offsets.push(cur_v);
                    i_offsets.push(cur_i);
                    let p_cnt = trail.point_count as usize;
                    if p_cnt > 0 {
                        cur_v += (p_cnt + 1) * 2;
                        cur_i += p_cnt * 6;
                    }
                }
                let chunks = trails.len().div_ceil(TRAIL_CHUNK_SIZE);
                chunk_bounds.clear();
                chunk_bounds.resize(chunks, ([f32::MAX; 3], [-f32::MAX; 3]));
                let sync_out = SyncOutputs(*outputs);
                #[derive(Clone, Copy)]
                struct MutBoundsPtr(*mut ([f32; 3], [f32; 3]));
                impl MutBoundsPtr {
                    #[inline(always)]
                    fn get(self) -> *mut ([f32; 3], [f32; 3]) {
                        self.0
                    }
                }
                unsafe impl Send for MutBoundsPtr {}
                unsafe impl Sync for MutBoundsPtr {}
                let bounds_ptr = MutBoundsPtr(chunk_bounds.as_mut_ptr());
                let vo_slice = v_offsets.as_slice();
                let io_slice = i_offsets.as_slice();
                unbound_jobs::parallel_for(chunks, |chunk_idx| {
                    let start = chunk_idx * TRAIL_CHUNK_SIZE;
                    let end = (start + TRAIL_CHUNK_SIZE).min(trails.len());
                    let mut cmin = [f32::MAX, f32::MAX, f32::MAX];
                    let mut cmax = [-f32::MAX, -f32::MAX, -f32::MAX];
                    SCRATCH.with(|cell| {
                        let mut guard = cell.borrow_mut();
                        let s = &mut *guard;
                        for ti in start..end {
                            let mut vc = vo_slice[ti];
                            let mut ic = io_slice[ti];
                            let _ = emit_single_trail(
                                &trails[ti],
                                all_points,
                                all_times,
                                ribbon_widths,
                                ribbon_colors,
                                cfg,
                                keys,
                                color_keys,
                                alpha_keys,
                                streams,
                                sync_out.get(),
                                s,
                                &mut vc,
                                &mut ic,
                                &mut cmin,
                                &mut cmax,
                            );
                        }
                    });
                    unsafe { *bounds_ptr.get().add(chunk_idx) = (cmin, cmax) };
                });
                let mut mn = [f32::MAX; 3];
                let mut mx = [-f32::MAX; 3];
                for &(cmin, cmax) in chunk_bounds.iter() {
                    mn = vec3_min(mn, cmin);
                    mx = vec3_max(mx, cmax);
                }
                (mn, mx)
            });
            let last_finite = unsafe { vec3_is_finite(*outputs.positions.add(total_v - 1)) };
            return Some(NativeParticleMeshResult {
                vertex_count: total_v as u32,
                index_count: total_i as u32,
                particle_count: (total_v / 2) as u32,
                last_vertex_finite: if last_finite { 1 } else { 0 },
                center: vec3_scale_scalar(vec3_add(min_pt, max_pt), 0.5_f32),
                _pad: 0,
            });
        }
    }

    let mut vertex_count = 0usize;
    let mut index_count = 0usize;
    let mut min_pt = [f32::MAX, f32::MAX, f32::MAX];
    let mut max_pt = [-f32::MAX, -f32::MAX, -f32::MAX];

    let ok = SCRATCH.with(|cell| {
        let mut guard = cell.borrow_mut();
        let s = &mut *guard;
        for trail in trails {
            if !emit_single_trail(
                trail,
                all_points,
                all_times,
                ribbon_widths,
                ribbon_colors,
                cfg,
                keys,
                color_keys,
                alpha_keys,
                streams,
                outputs,
                s,
                &mut vertex_count,
                &mut index_count,
                &mut min_pt,
                &mut max_pt,
            ) {
                return false;
            }
        }
        true
    });

    if !ok {
        return None;
    }
    if vertex_count == 0 {
        return Some(NativeParticleMeshResult::default());
    }
    let last_finite = unsafe { vec3_is_finite(*outputs.positions.add(vertex_count - 1)) };
    Some(NativeParticleMeshResult {
        vertex_count: vertex_count as u32,
        index_count: index_count as u32,
        particle_count: (vertex_count / 2) as u32,
        last_vertex_finite: if last_finite { 1 } else { 0 },
        center: vec3_scale_scalar(vec3_add(min_pt, max_pt), 0.5_f32),
        _pad: 0,
    })
}
