//! Mesh-particle geometry math (`PseudoInverseTranspose3x3`, `CofactorMatrix`, `emit_mesh_particle`).

use super::color::color32_from_color_round_even;
use super::eval::{
    BuildContext, apply_flip_uv, current_color, current_size_3d, eval_flip, frame_rect,
};
use super::math::{
    mat_from_quat, mat_mul_4x4, mat_mul_point3x4, mat_mul_vec, mat_scale, particle_age01,
    quat_angle_axis, quat_look_rotation, quat_mul, safe_normalize, vec3_neg,
};
use super::streams::write_particle_streams;
use super::types::*;
use crate::particles::{
    NativeParticle, quat_from_euler_rad, vec3_add, vec3_normalize, vec3_scale, vec3_sqr_mag,
    vec3_sub,
};

// ---------------------------------------------------------------------------
// Mesh-particle geometry math (PseudoInverseTranspose3x3, CofactorMatrix, AddMesh)
// ---------------------------------------------------------------------------

/// Exact mirror of `ParticleSystemRenderer.Geometry.PseudoInverseTranspose3x3`.
pub(super) fn pseudo_inverse_transpose_3x3(m: &[f32; 16]) -> [f32; 16] {
    const SINGULAR_REL_TOL: f64 = 1e-6;
    // Row-major mu[r*3 + c] from column-major m[c*4 + r].
    let mut mu = [0.0_f64; 9];
    let mut m_max = 0.0_f64;
    for r in 0..3 {
        for c in 0..3 {
            let v = m[c * 4 + r] as f64;
            mu[r * 3 + c] = v;
            let av = v.abs();
            if av > m_max {
                m_max = av;
            }
        }
    }
    if !(m_max > 0.0) || !m_max.is_finite() {
        return [0.0; 16];
    }
    let inv_max = 1.0 / m_max;
    let mut sum_sq = 0.0_f64;
    for v in mu.iter_mut() {
        let s = *v * inv_max;
        *v = s;
        sum_sq += s * s;
    }
    let rms_scaled = (sum_sq / 3.0).sqrt();
    let rms = m_max * rms_scaled;
    if !(rms > 0.0) || !rms.is_finite() {
        return [0.0; 16];
    }
    let inv_rms_scaled = 1.0 / rms_scaled;
    for v in mu.iter_mut() {
        *v *= inv_rms_scaled;
    }
    let inv_rms = 1.0 / rms;

    let c00 = mu[4] * mu[8] - mu[5] * mu[7];
    let c01 = mu[5] * mu[6] - mu[3] * mu[8];
    let c02 = mu[3] * mu[7] - mu[4] * mu[6];
    let det = mu[0] * c00 + mu[1] * c01 + mu[2] * c02;
    if det.abs() > SINGULAR_REL_TOL && det.is_finite() {
        let c10 = mu[2] * mu[7] - mu[1] * mu[8];
        let c11 = mu[0] * mu[8] - mu[2] * mu[6];
        let c12 = mu[1] * mu[6] - mu[0] * mu[7];
        let c20 = mu[1] * mu[5] - mu[2] * mu[4];
        let c21 = mu[2] * mu[3] - mu[0] * mu[5];
        let c22 = mu[0] * mu[4] - mu[1] * mu[3];
        let scale = inv_rms / det;
        return [
            (c00 * scale) as f32,
            (c10 * scale) as f32,
            (c20 * scale) as f32,
            0.0,
            (c01 * scale) as f32,
            (c11 * scale) as f32,
            (c21 * scale) as f32,
            0.0,
            (c02 * scale) as f32,
            (c12 * scale) as f32,
            (c22 * scale) as f32,
            0.0,
            0.0,
            0.0,
            0.0,
            1.0,
        ];
    }

    // Jacobi SVD fallback on A = Mu^T * Mu.
    let mut a = [0.0_f64; 9];
    for i in 0..3 {
        for j in i..3 {
            let sum = mu[i] * mu[j] + mu[3 + i] * mu[3 + j] + mu[6 + i] * mu[6 + j];
            a[i * 3 + j] = sum;
            a[j * 3 + i] = sum;
        }
    }
    let mut vec = [0.0_f64; 9];
    vec[0] = 1.0;
    vec[4] = 1.0;
    vec[8] = 1.0;
    for _ in 0..12 {
        let (mut p, mut q) = (0usize, 1usize);
        let mut best = a[1].abs();
        let a02 = a[2].abs();
        if a02 > best {
            best = a02;
            p = 0;
            q = 2;
        }
        let a12 = a[5].abs();
        if a12 > best {
            best = a12;
            p = 1;
            q = 2;
        }
        let apq = a[p * 3 + q];
        let app = a[p * 3 + p];
        let aqq = a[q * 3 + q];
        if best <= 1e-15_f64 * (app.abs() + aqq.abs()) {
            break;
        }
        let tau = (aqq - app) / (2.0 * apq);
        let t = if tau >= 0.0 {
            1.0 / (tau + (1.0 + tau * tau).sqrt())
        } else {
            -1.0 / (-tau + (1.0 + tau * tau).sqrt())
        };
        let c = 1.0 / (1.0 + t * t).sqrt();
        let s = t * c;
        a[p * 3 + p] = app - t * apq;
        a[q * 3 + q] = aqq + t * apq;
        a[p * 3 + q] = 0.0;
        a[q * 3 + p] = 0.0;
        let r = 3 - p - q;
        let arp = a[r * 3 + p];
        let arq = a[r * 3 + q];
        let np = c * arp - s * arq;
        let nq = s * arp + c * arq;
        a[r * 3 + p] = np;
        a[p * 3 + r] = np;
        a[r * 3 + q] = nq;
        a[q * 3 + r] = nq;
        for row in 0..3 {
            let vp = vec[row * 3 + p];
            let vq = vec[row * 3 + q];
            vec[row * 3 + p] = c * vp - s * vq;
            vec[row * 3 + q] = s * vp + c * vq;
        }
    }

    const THR2: f64 = SINGULAR_REL_TOL * SINGULAR_REL_TOL;
    let mut res = [0.0_f32; 16];
    res[15] = 1.0;
    for k in 0..3 {
        let vx = vec[k];
        let vy = vec[3 + k];
        let vz = vec[6 + k];
        let mut bx = mu[0] * vx + mu[1] * vy + mu[2] * vz;
        let mut by = mu[3] * vx + mu[4] * vy + mu[5] * vz;
        let mut bz = mu[6] * vx + mu[7] * vy + mu[8] * vz;
        let s2 = bx * bx + by * by + bz * bz;
        if !(s2 > THR2) {
            continue;
        }
        let w = inv_rms / s2;
        bx *= w;
        by *= w;
        bz *= w;
        res[0] += (bx * vx) as f32;
        res[4] += (bx * vy) as f32;
        res[8] += (bx * vz) as f32;
        res[1] += (by * vx) as f32;
        res[5] += (by * vy) as f32;
        res[9] += (by * vz) as f32;
        res[2] += (bz * vx) as f32;
        res[6] += (bz * vy) as f32;
        res[10] += (bz * vz) as f32;
    }
    res
}

fn cofactor_matrix(m: &[f32; 16]) -> [f32; 16] {
    // Column-major: m[col * 4 + row]
    let m00 = m[0];
    let m10 = m[1];
    let m20 = m[2];
    let m01 = m[4];
    let m11 = m[5];
    let m21 = m[6];
    let m02 = m[8];
    let m12 = m[9];
    let m22 = m[10];
    let c00 = m11 * m22 - m12 * m21;
    let c01 = m12 * m20 - m10 * m22;
    let c02 = m10 * m21 - m11 * m20;
    let c10 = m02 * m21 - m01 * m22;
    let c11 = m00 * m22 - m02 * m20;
    let c12 = m01 * m20 - m00 * m21;
    let c20 = m01 * m12 - m02 * m11;
    let c21 = m02 * m10 - m00 * m12;
    let c22 = m00 * m11 - m01 * m10;
    let det = m00 * c00 + m01 * c01 + m02 * c02;
    let sign = if det < 0.0 { -1.0_f32 } else { 1.0_f32 };
    [
        c00 * sign,
        c10 * sign,
        c20 * sign,
        0.0,
        c01 * sign,
        c11 * sign,
        c21 * sign,
        0.0,
        c02 * sign,
        c12 * sign,
        c22 * sign,
        0.0,
        0.0,
        0.0,
        0.0,
        1.0,
    ]
}

/// Scales the upper-left 3x3 columns of a column-major 4x4 matrix by `s` (bit-exact with
/// `mat_mul_4x4(m, &mat_scale(s))` with 9 muls instead of 64).
#[inline(always)]
fn mat_mul_scale3x3(m: &[f32; 16], s: [f32; 3]) -> [f32; 16] {
    [
        m[0] * s[0],
        m[1] * s[0],
        m[2] * s[0],
        m[3] * s[0],
        m[4] * s[1],
        m[5] * s[1],
        m[6] * s[1],
        m[7] * s[1],
        m[8] * s[2],
        m[9] * s[2],
        m[10] * s[2],
        m[11] * s[2],
        m[12],
        m[13],
        m[14],
        m[15],
    ]
}

/// Per-system invariants hoisted out of the per-particle mesh loop.
#[derive(Clone, Copy)]
pub(super) struct MeshPrecomputed {
    const_orientation: Option<[f32; 4]>,
    /// Precomputed `mat_from_quat(orientation) * mat_scale(scale)` when `measured`,
    /// `alignment != ALIGN_LOCAL`, and `orientation` is system-constant (`View` or `World`).
    const_orient_scale_mat: Option<[f32; 16]>,
    has_pivot: bool,
    has_flip: bool,
    uniform_positive_scale: bool,
}

impl MeshPrecomputed {
    pub(super) fn of(cfg: &NativeParticleBuildConfig) -> Self {
        let measured = (cfg.flags & BUILD_FLAG_MEASURED) != 0;
        let const_orientation = match cfg.alignment {
            ALIGN_VIEW => Some(quat_look_rotation(cfg.view.forward, cfg.view.up)),
            ALIGN_FACING | ALIGN_VELOCITY => None,
            _ => Some([0.0, 0.0, 0.0, 1.0]),
        };
        let const_orient_scale_mat = if measured && cfg.alignment != ALIGN_LOCAL {
            const_orientation.map(|q| mat_mul_scale3x3(&mat_from_quat(q), cfg.emitter_scale))
        } else {
            None
        };
        let s = cfg.emitter_scale;
        let uniform_positive_scale = s[0] > 0.0 && s[0] == s[1] && s[1] == s[2] && s[0].is_finite();
        Self {
            const_orientation,
            const_orient_scale_mat,
            has_pivot: cfg.pivot[0] != 0.0 || cfg.pivot[1] != 0.0 || cfg.pivot[2] != 0.0,
            has_flip: cfg.flip[0] != 0.0 || cfg.flip[1] != 0.0 || cfg.flip[2] != 0.0,
            uniform_positive_scale,
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) unsafe fn emit_mesh_particle(
    ctx: &BuildContext,
    pre: &MeshPrecomputed,
    p: &NativeParticle,
    particle_index: usize,
    draw_index: usize,
    sm: &NativeSourceMesh,
    v0: usize,
    i0: usize,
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
    let world_vel = mat_mul_vec(&cfg.to_world, local_vel);
    let position = mat_mul_point3x4(&cfg.to_world, p.position);
    let stream_size = current_size_3d(ctx, p, age01, local_vel);
    let size = vec3_scale(stream_size, scale);
    let color = current_color(ctx, p, age01, local_vel);
    let (mut sheet_uv, anim_frame) = frame_rect(ctx, p, age01, local_vel, 0);
    let (flip_u, flip_v, flip_w) = if pre.has_flip {
        eval_flip(cfg, p.random_seed, true)
    } else {
        (false, false, false)
    };
    let sheet_enabled = (flags & BUILD_FLAG_SHEET_ENABLED) != 0;
    if !measured && (flip_u || flip_v) {
        sheet_uv = apply_flip_uv(sheet_uv, flip_u, flip_v);
    }
    let uv_rect = if !sheet_enabled || (cfg.sheet_uv_channel_mask & 1) != 0 {
        sheet_uv
    } else if !measured && (flip_u || flip_v) {
        apply_flip_uv([0.0, 0.0, 1.0, 1.0], flip_u, flip_v)
    } else {
        [0.0, 0.0, 1.0, 1.0]
    };

    let rotation_3d = (flags & BUILD_FLAG_HAS_3D_ROTATIONS) != 0;
    let mesh_rot = if rotation_3d || p.rotation[0] != 0.0 || p.rotation[1] != 0.0 {
        quat_from_euler_rad([
            p.rotation[0] * RAD_TO_DEG * DEG_TO_RAD,
            p.rotation[1] * RAD_TO_DEG * DEG_TO_RAD,
            p.rotation[2] * RAD_TO_DEG * DEG_TO_RAD,
        ])
    } else {
        quat_angle_axis(p.rotation[2] * RAD_TO_DEG, p.axis_of_rotation)
    };
    let mesh_size = if measured && (flip_u || flip_v || flip_w) {
        [
            if flip_u {
                -stream_size[0]
            } else {
                stream_size[0]
            },
            if flip_v {
                -stream_size[1]
            } else {
                stream_size[1]
            },
            if flip_w {
                -stream_size[2]
            } else {
                stream_size[2]
            },
        ]
    } else {
        stream_size
    };

    let orientation = if let Some(q) = pre.const_orientation {
        q
    } else {
        match cfg.alignment {
            ALIGN_FACING => quat_look_rotation(vec3_sub(position, view.position), view.up),
            ALIGN_VELOCITY if vec3_sqr_mag(world_vel) > 1e-10_f32 => {
                quat_look_rotation(world_vel, [0.0, 1.0, 0.0])
            }
            _ => [0.0, 0.0, 0.0, 1.0],
        }
    };

    let linear = if cfg.alignment == ALIGN_LOCAL {
        mat_mul_scale3x3(
            &mat_mul_4x4(&cfg.local_frame, &mat_from_quat(mesh_rot)),
            mesh_size,
        )
    } else if measured {
        let a = if let Some(m) = pre.const_orient_scale_mat {
            m
        } else {
            mat_mul_scale3x3(&mat_from_quat(orientation), scale)
        };
        let b = mat_mul_scale3x3(&mat_from_quat(mesh_rot), mesh_size);
        mat_mul_4x4(&a, &b)
    } else {
        let q = quat_mul(orientation, mesh_rot);
        mat_mul_scale3x3(
            &mat_mul_4x4(&mat_scale(scale), &mat_from_quat(q)),
            mesh_size,
        )
    };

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
        if !outputs.particle_transforms.is_null() {
            unsafe { *outputs.particle_transforms.add(draw_index) = linear };
        }
    }

    let n = sm.vertex_count as usize;
    if n > 0 {
        let write_normals = (flags & BUILD_FLAG_STREAM_NORMALS) != 0 && !outputs.normals.is_null();
        let write_tangents =
            (flags & BUILD_FLAG_STREAM_TANGENTS) != 0 && !outputs.tangents.is_null();
        let write_colors = (flags & BUILD_FLAG_STREAM_COLORS) != 0 && !outputs.colors.is_null();
        let normal_mat = if !(write_normals || write_tangents) {
            linear
        } else if measured {
            // When emitter scale and particle size are uniform positive and orientation is a pure
            // rotation (`alignment != ALIGN_LOCAL`), `linear = k * R` has inverse-transpose
            // `(1/k) * R = (1/k^2) * linear`, which normalizes to the exact same direction.
            if pre.uniform_positive_scale
                && cfg.alignment != ALIGN_LOCAL
                && mesh_size[0] > 0.0
                && mesh_size[0] == mesh_size[1]
                && mesh_size[1] == mesh_size[2]
                && {
                    let k = scale[0] * mesh_size[0];
                    k > 1e-6_f32 && k < 1e6_f32
                }
            {
                linear
            } else {
                pseudo_inverse_transpose_3x3(&linear)
            }
        } else {
            cofactor_matrix(&linear)
        };
        let mut origin = position;
        if measured && pre.has_pivot {
            let off = [
                cfg.pivot[0] * sm.bounds_size[0],
                cfg.pivot[1] * sm.bounds_size[1],
                -cfg.pivot[2] * sm.bounds_size[2],
            ];
            origin = vec3_add(origin, mat_mul_vec(&linear, off));
        }

        let fast_uv =
            (flags & BUILD_FLAG_FAST_DEFAULT_UV) != 0 && (flags & BUILD_FLAG_MESH_UV1) == 0;
        let tint = [
            color[0] as f32 / 255.0_f32,
            color[1] as f32 / 255.0_f32,
            color[2] as f32 / 255.0_f32,
            color[3] as f32 / 255.0_f32,
        ];
        let fallback_normal = vec3_neg(view.forward);
        let src_uv0 = sm.uvs[0];
        let src_uv0_len = sm.uv_lens[0] as usize;

        // Split per-attribute loops so every stream is branchless, cache-linear, and
        // auto-vectorizable on ARM64 NEON / x86_64 AVX2.
        let uv0_dst = outputs.uvs[0];
        let src_pos = unsafe { std::slice::from_raw_parts(sm.vertices, n) };
        let dst_pos = unsafe { std::slice::from_raw_parts_mut(outputs.positions.add(v0), n) };
        for (dst, &sv) in dst_pos.iter_mut().zip(src_pos) {
            *dst = vec3_add(origin, mat_mul_vec(&linear, sv));
        }

        if write_normals {
            let dst_nrm = unsafe { std::slice::from_raw_parts_mut(outputs.normals.add(v0), n) };
            let src_len = if sm.normals.is_null() {
                0
            } else {
                (sm.normal_count as usize).min(n)
            };
            if src_len > 0 {
                let src_nrm = unsafe { std::slice::from_raw_parts(sm.normals, src_len) };
                if measured {
                    for (dst, &sn) in dst_nrm[..src_len].iter_mut().zip(src_nrm) {
                        *dst = safe_normalize(mat_mul_vec(&normal_mat, sn));
                    }
                } else {
                    for (dst, &sn) in dst_nrm[..src_len].iter_mut().zip(src_nrm) {
                        *dst = vec3_normalize(mat_mul_vec(&normal_mat, sn));
                    }
                }
            }
            if src_len < n {
                dst_nrm[src_len..].fill(fallback_normal);
            }
        }

        if write_tangents {
            let dst_tan = unsafe { std::slice::from_raw_parts_mut(outputs.tangents.add(v0), n) };
            let src_len = if sm.tangents.is_null() {
                0
            } else {
                (sm.tangent_count as usize).min(n)
            };
            if src_len > 0 {
                let src_tan = unsafe { std::slice::from_raw_parts(sm.tangents, src_len) };
                if measured {
                    for (dst, &tan) in dst_tan[..src_len].iter_mut().zip(src_tan) {
                        let dir =
                            safe_normalize(mat_mul_vec(&normal_mat, [tan[0], tan[1], tan[2]]));
                        *dst = [dir[0], dir[1], dir[2], tan[3]];
                    }
                } else {
                    for (dst, &tan) in dst_tan[..src_len].iter_mut().zip(src_tan) {
                        let dir = vec3_normalize(mat_mul_vec(&linear, [tan[0], tan[1], tan[2]]));
                        *dst = [dir[0], dir[1], dir[2], tan[3]];
                    }
                }
            }
            if src_len < n {
                let fallback_dir = if measured {
                    safe_normalize(mat_mul_vec(&normal_mat, [1.0, 0.0, 0.0]))
                } else {
                    vec3_normalize(mat_mul_vec(&linear, [1.0, 0.0, 0.0]))
                };
                dst_tan[src_len..].fill([fallback_dir[0], fallback_dir[1], fallback_dir[2], -1.0]);
            }
        }

        if write_colors {
            let dst_col = unsafe { std::slice::from_raw_parts_mut(outputs.colors.add(v0), n) };
            let src_len = if sm.colors.is_null() {
                0
            } else {
                (sm.color_count as usize).min(n)
            };
            if src_len == 0 {
                dst_col.fill(color);
            } else {
                let src_col = unsafe { std::slice::from_raw_parts(sm.colors, src_len) };
                for (dst, &sc) in dst_col[..src_len].iter_mut().zip(src_col) {
                    *dst = color32_from_color_round_even([
                        (sc[0] as f32 / 255.0_f32) * tint[0],
                        (sc[1] as f32 / 255.0_f32) * tint[1],
                        (sc[2] as f32 / 255.0_f32) * tint[2],
                        (sc[3] as f32 / 255.0_f32) * tint[3],
                    ]);
                }
                if src_len < n {
                    dst_col[src_len..].fill(color);
                }
            }
        }

        if !uv0_dst.is_null() {
            let dst_uv = unsafe { std::slice::from_raw_parts_mut(uv0_dst.add(v0), n) };
            let src_len = if src_uv0.is_null() {
                0
            } else {
                src_uv0_len.min(n)
            };
            if src_len > 0 {
                let src_u = unsafe { std::slice::from_raw_parts(src_uv0, src_len) };
                let u0 = uv_rect[0];
                let v0_uv = uv_rect[1];
                let su = uv_rect[2];
                let sv = uv_rect[3];
                if u0 == 0.0 && v0_uv == 0.0 && su == 1.0 && sv == 1.0 {
                    for (dst, &t) in dst_uv[..src_len].iter_mut().zip(src_u) {
                        *dst = [t[0], t[1], 0.0, 0.0];
                    }
                } else {
                    for (dst, &t) in dst_uv[..src_len].iter_mut().zip(src_u) {
                        *dst = [u0 + t[0] * su, v0_uv + t[1] * sv, 0.0, 0.0];
                    }
                }
            }
            if src_len < n {
                dst_uv[src_len..].fill([uv_rect[0], uv_rect[1], 0.0, 0.0]);
            }
        }

        // Write indices for this particle's mesh instance unless the retained buffer already
        // holds the exact single-source-mesh monotonic prefix up through `i0 + idx_count`.
        let idx_count = sm.index_count as usize;
        if idx_count > 0 && !sm.indices.is_null() && i0 >= skip_indices_below {
            let dst_idx = unsafe { outputs.indices.add(i0) };
            let v0_i32 = v0 as i32;
            for k in 0..idx_count {
                unsafe { *dst_idx.add(k) = v0_i32 + *sm.indices.add(k) };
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
                if !measured {
                    apply_flip_uv(raw, flip_u, flip_v)
                } else {
                    raw
                }
            } else {
                [0.0, 0.0, 1.0, 1.0]
            };
            // Note: uv0_dst holds mapped base UVs; if uv0_dst is null we pass null.
            let base_uv_ptr = if !uv0_dst.is_null() {
                unsafe { uv0_dst.add(v0) as *const [f32; 4] }
            } else {
                std::ptr::null()
            };
            let col_ptr = if write_colors {
                unsafe { outputs.colors.add(v0) as *const [u8; 4] }
            } else {
                std::ptr::null()
            };
            unsafe {
                write_particle_streams(
                    ctx,
                    p,
                    particle_index,
                    v0,
                    n,
                    position,
                    stream_size,
                    world_vel,
                    age01,
                    anim_frame,
                    sheet_uv,
                    next_uv,
                    base_uv_ptr,
                    col_ptr,
                    color,
                    Some(sm),
                    &outputs.uvs,
                );
            }
        }
    }

    let extent = 0.5_f32 * size[0].abs().max(size[1].abs().max(size[2].abs()));
    let ext = [extent, extent, extent];
    (vec3_sub(position, ext), vec3_add(position, ext))
}
