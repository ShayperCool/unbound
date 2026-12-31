use crate::hierarchy::{self, NODE_FLAG_ALIVE, TransformHierarchyHeader};

use super::types::{
    BONE_ASSEMBLY_FLAG_RESOLVE_RENDERER, BONE_ASSEMBLY_FLAG_ROOTED, NativeBoneAssemblyJob,
    NativeBoneTransform, NativeSkinBounds,
};

// ---------------------------------------------------------------------------
// Matrix & AABB Helpers (exact Unity Matrix4x4 / Bounds arithmetic)
// ---------------------------------------------------------------------------

/// Column-major 4x4 matrix product matching `UnityEngine.Matrix4x4.operator *` bit-for-bit.
#[inline]
pub fn mat4_mul(lhs: &[f32; 16], rhs: &[f32; 16]) -> [f32; 16] {
    #[cfg(target_arch = "aarch64")]
    {
        // SAFETY: NEON is baseline on all aarch64 targets. Uses separate vmulq + vaddq (no FMA)
        // in the exact `(((c0*r0 + c1*r1) + c2*r2) + c3*r3)` order for bit-exact parity.
        unsafe {
            use std::arch::aarch64::{vaddq_f32, vld1q_f32, vmulq_n_f32, vst1q_f32};
            let c0 = vld1q_f32(lhs.as_ptr());
            let c1 = vld1q_f32(lhs.as_ptr().add(4));
            let c2 = vld1q_f32(lhs.as_ptr().add(8));
            let c3 = vld1q_f32(lhs.as_ptr().add(12));

            let mut res = [0.0f32; 16];
            let mut c = 0usize;
            while c < 4 {
                let base = c * 4;
                let t0 = vmulq_n_f32(c0, rhs[base]);
                let t1 = vmulq_n_f32(c1, rhs[base + 1]);
                let t2 = vmulq_n_f32(c2, rhs[base + 2]);
                let t3 = vmulq_n_f32(c3, rhs[base + 3]);
                let sum = vaddq_f32(vaddq_f32(vaddq_f32(t0, t1), t2), t3);
                vst1q_f32(res.as_mut_ptr().add(base), sum);
                c += 1;
            }
            return res;
        }
    }

    #[cfg(not(target_arch = "aarch64"))]
    {
        let mut res = [0.0f32; 16];
        let mut c = 0;
        while c < 4 {
            let base = c * 4;
            let r0 = rhs[base];
            let r1 = rhs[base + 1];
            let r2 = rhs[base + 2];
            let r3 = rhs[base + 3];
            res[base] = lhs[0] * r0 + lhs[4] * r1 + lhs[8] * r2 + lhs[12] * r3;
            res[base + 1] = lhs[1] * r0 + lhs[5] * r1 + lhs[9] * r2 + lhs[13] * r3;
            res[base + 2] = lhs[2] * r0 + lhs[6] * r1 + lhs[10] * r2 + lhs[14] * r3;
            res[base + 3] = lhs[3] * r0 + lhs[7] * r1 + lhs[11] * r2 + lhs[15] * r3;
            c += 1;
        }
        res
    }
}

#[inline]
fn mat4_bit_equals(a: &[f32; 16], b: &[f32; 16]) -> bool {
    let mut diff = 0u32;
    let mut i = 0;
    while i < 16 {
        diff |= a[i].to_bits() ^ b[i].to_bits();
        i += 1;
    }
    diff == 0
}

#[inline]
pub(super) fn merge_bounds(a: NativeSkinBounds, b: NativeSkinBounds) -> NativeSkinBounds {
    NativeSkinBounds {
        min: [
            if a.min[0] < b.min[0] {
                a.min[0]
            } else {
                b.min[0]
            },
            if a.min[1] < b.min[1] {
                a.min[1]
            } else {
                b.min[1]
            },
            if a.min[2] < b.min[2] {
                a.min[2]
            } else {
                b.min[2]
            },
        ],
        max: [
            if a.max[0] > b.max[0] {
                a.max[0]
            } else {
                b.max[0]
            },
            if a.max[1] > b.max[1] {
                a.max[1]
            } else {
                b.max[1]
            },
            if a.max[2] > b.max[2] {
                a.max[2]
            } else {
                b.max[2]
            },
        ],
    }
}

#[inline]
pub(super) fn compute_bounds_range(
    positions: *const [f32; 3],
    start: usize,
    end: usize,
) -> NativeSkinBounds {
    if start >= end {
        return NativeSkinBounds::default();
    }
    // SAFETY: caller guarantees `positions` is readable over `start..end`.
    unsafe {
        let p0 = *positions.add(start);
        let mut min_x = p0[0];
        let mut min_y = p0[1];
        let mut min_z = p0[2];
        let mut max_x = p0[0];
        let mut max_y = p0[1];
        let mut max_z = p0[2];
        for i in (start + 1)..end {
            let p = *positions.add(i);
            if !(min_x < p[0]) {
                min_x = p[0];
            }
            if !(min_y < p[1]) {
                min_y = p[1];
            }
            if !(min_z < p[2]) {
                min_z = p[2];
            }
            if !(max_x > p[0]) {
                max_x = p[0];
            }
            if !(max_y > p[1]) {
                max_y = p[1];
            }
            if !(max_z > p[2]) {
                max_z = p[2];
            }
        }
        NativeSkinBounds {
            min: [min_x, min_y, min_z],
            max: [max_x, max_y, max_z],
        }
    }
}

// ---------------------------------------------------------------------------
// Bone Matrix Assembly
// ---------------------------------------------------------------------------

/// Assembles bone skin matrices directly from `TransformWorld` headers/slots.
///
/// # Safety
/// All non-null pointers must be valid for their declared lengths; caller must synchronize
/// transform jobs beforehand.
pub unsafe fn assemble_bone_matrices_from_transforms(
    bones: *const NativeBoneTransform,
    bindposes: *const [f32; 16],
    bone_count: u32,
    renderer_to_world: *const [f32; 16],
    to_root: *const [f32; 16],
    normal_to_root: *const [f32; 16],
    measured_transform: bool,
    out_matrices: *mut [f32; 16],
    out_normal_matrices: *mut [f32; 16],
    check_changed: bool,
) -> bool {
    let n = bone_count as usize;
    if n == 0
        || bones.is_null()
        || bindposes.is_null()
        || renderer_to_world.is_null()
        || out_matrices.is_null()
    {
        return !check_changed;
    }
    let r2w = unsafe { *renderer_to_world };
    let rooted = !to_root.is_null();
    let write_normal = rooted && !normal_to_root.is_null() && !out_normal_matrices.is_null();
    let tr = if rooted {
        unsafe { *to_root }
    } else {
        [0.0; 16]
    };
    let ntr = if write_normal {
        unsafe { *normal_to_root }
    } else {
        [0.0; 16]
    };

    let mut changed = !check_changed;
    let mut last_propagated: *mut TransformHierarchyHeader = std::ptr::null_mut();
    for b in 0..n {
        let bone = unsafe { *bones.add(b) };
        let bone_l2w = if !bone.header.is_null() {
            let h = bone.header;
            let slot = bone.slot as usize;
            if slot < unsafe { (*h).count } as usize {
                // SAFETY: `h` is structurally immutable during skinning; propagation synchronizes
                // via `HIERARCHY_FLAG_PROPAGATING` without forming `&mut *h`. For multi-bone rigs,
                // propagate each unique hierarchy once up front to skip the single-slot partial pass
                // and repeated per-bone atomic flag loads.
                if n >= 2 {
                    if h != last_propagated {
                        unsafe { hierarchy::propagate_hierarchy_concurrent(h, measured_transform) };
                        last_propagated = h;
                    }
                } else {
                    unsafe { hierarchy::ensure_world_concurrent(h, bone.slot, measured_transform) };
                }
                let nf = unsafe { *(*h).node_flags.add(slot) };
                if (nf & NODE_FLAG_ALIVE) != 0 {
                    unsafe { *(*h).local_to_world.add(slot) }
                } else {
                    r2w
                }
            } else {
                r2w
            }
        } else {
            r2w
        };
        let bp = unsafe { &*bindposes.add(b) };
        let world = mat4_mul(&bone_l2w, bp);
        let next = if rooted { mat4_mul(&tr, &world) } else { world };
        let dst = unsafe { &mut *out_matrices.add(b) };
        if !changed && !mat4_bit_equals(dst, &next) {
            changed = true;
        }
        *dst = next;
        if write_normal {
            let next_norm = mat4_mul(&ntr, &world);
            let dst_n = unsafe { &mut *out_normal_matrices.add(b) };
            if !changed && !mat4_bit_equals(dst_n, &next_norm) {
                changed = true;
            }
            *dst_n = next_norm;
        }
    }
    changed
}

/// Assembles bone skin matrices from an `AnimatorSkeleton` global matrix array.
///
/// # Safety
/// All non-null pointers must be valid for their declared lengths.
pub unsafe fn assemble_bone_matrices_from_skeleton(
    skeleton_matrices: *const [f32; 16],
    skeleton_count: u32,
    skin_nodes: *const i32,
    bindposes: *const [f32; 16],
    bone_count: u32,
    to_world: *const [f32; 16],
    renderer_to_world: *const [f32; 16],
    to_root: *const [f32; 16],
    normal_to_root: *const [f32; 16],
    out_matrices: *mut [f32; 16],
    out_normal_matrices: *mut [f32; 16],
    check_changed: bool,
) -> bool {
    let n = bone_count as usize;
    if n == 0
        || skin_nodes.is_null()
        || bindposes.is_null()
        || to_world.is_null()
        || renderer_to_world.is_null()
        || out_matrices.is_null()
    {
        return !check_changed;
    }
    let tw = unsafe { *to_world };
    let r2w = unsafe { *renderer_to_world };
    let skel_len = if skeleton_matrices.is_null() {
        0
    } else {
        skeleton_count as usize
    };
    let rooted = !to_root.is_null();
    let write_normal = rooted && !normal_to_root.is_null() && !out_normal_matrices.is_null();
    let tr = if rooted {
        unsafe { *to_root }
    } else {
        [0.0; 16]
    };
    let ntr = if write_normal {
        unsafe { *normal_to_root }
    } else {
        [0.0; 16]
    };

    let mut changed = !check_changed;
    for b in 0..n {
        let node = unsafe { *skin_nodes.add(b) };
        let bone_l2w = if node >= 0 && (node as usize) < skel_len {
            let g = unsafe { &*skeleton_matrices.add(node as usize) };
            mat4_mul(&tw, g)
        } else {
            r2w
        };
        let bp = unsafe { &*bindposes.add(b) };
        let world = mat4_mul(&bone_l2w, bp);
        let next = if rooted { mat4_mul(&tr, &world) } else { world };
        let dst = unsafe { &mut *out_matrices.add(b) };
        if !changed && !mat4_bit_equals(dst, &next) {
            changed = true;
        }
        *dst = next;
        if write_normal {
            let next_norm = mat4_mul(&ntr, &world);
            let dst_n = unsafe { &mut *out_normal_matrices.add(b) };
            if !changed && !mat4_bit_equals(dst_n, &next_norm) {
                changed = true;
            }
            *dst_n = next_norm;
        }
    }
    changed
}

/// Executes one [`NativeBoneAssemblyJob`]: resolves optional renderer transform, writes fallback
/// matrices, propagates unique bone transform hierarchies, and computes bone skin matrices.
///
/// # Safety
/// All non-null pointers in `job` must be valid and disjoint across concurrent jobs.
#[inline]
unsafe fn execute_bone_assembly_job(job: &NativeBoneAssemblyJob, measured_transform: bool) {
    let mut last_propagated: *mut TransformHierarchyHeader = std::ptr::null_mut();
    let n = job.bone_count as usize;
    let mut r2w = job.renderer_to_world;
    if (job.flags & BONE_ASSEMBLY_FLAG_RESOLVE_RENDERER) != 0
        && !job.renderer_transform.header.is_null()
    {
        let rh = job.renderer_transform.header;
        let rslot = job.renderer_transform.slot as usize;
        if rslot < unsafe { (*rh).count } as usize {
            if n >= 2 {
                unsafe { hierarchy::propagate_hierarchy_concurrent(rh, measured_transform) };
                last_propagated = rh;
            } else {
                unsafe {
                    hierarchy::ensure_world_concurrent(
                        rh,
                        job.renderer_transform.slot,
                        measured_transform,
                    );
                }
            }
            let nf = unsafe { *(*rh).node_flags.add(rslot) };
            if (nf & NODE_FLAG_ALIVE) != 0 {
                r2w = unsafe { *(*rh).local_to_world.add(rslot) };
            }
        }
    }

    let rooted = (job.flags & BONE_ASSEMBLY_FLAG_ROOTED) != 0;
    if rooted {
        if !job.out_fallback.is_null() {
            unsafe { *job.out_fallback = mat4_mul(&job.to_root, &r2w) };
        }
        if !job.out_normal_fallback.is_null() {
            unsafe { *job.out_normal_fallback = mat4_mul(&job.normal_to_root, &r2w) };
        }
    } else {
        if !job.out_fallback.is_null() {
            unsafe { *job.out_fallback = r2w };
        }
        if !job.out_normal_fallback.is_null() {
            unsafe { *job.out_normal_fallback = r2w };
        }
    }

    if n == 0 || job.bones.is_null() || job.bindposes.is_null() || job.out_matrices.is_null() {
        return;
    }

    let write_normal = rooted && !job.out_normal_matrices.is_null();
    for b in 0..n {
        let bone = unsafe { *job.bones.add(b) };
        let bone_l2w = if !bone.header.is_null() {
            let h = bone.header;
            let slot = bone.slot as usize;
            if slot < unsafe { (*h).count } as usize {
                if n >= 2 {
                    if h != last_propagated {
                        unsafe { hierarchy::propagate_hierarchy_concurrent(h, measured_transform) };
                        last_propagated = h;
                    }
                } else {
                    unsafe { hierarchy::ensure_world_concurrent(h, bone.slot, measured_transform) };
                }
                let nf = unsafe { *(*h).node_flags.add(slot) };
                if (nf & NODE_FLAG_ALIVE) != 0 {
                    unsafe { *(*h).local_to_world.add(slot) }
                } else {
                    r2w
                }
            } else {
                r2w
            }
        } else {
            r2w
        };
        let bp = unsafe { &*job.bindposes.add(b) };
        let world = mat4_mul(&bone_l2w, bp);
        let next = if rooted {
            mat4_mul(&job.to_root, &world)
        } else {
            world
        };
        unsafe { *job.out_matrices.add(b) = next };
        if write_normal {
            unsafe { *job.out_normal_matrices.add(b) = mat4_mul(&job.normal_to_root, &world) };
        }
    }
}

/// Assembles bone skin matrices for a batch of transform-skinned renderers, fanning out across
/// `unbound-jobs` when the batch is large enough to amortize dispatch overhead.
///
/// # Safety
/// Every job in `jobs` must reference valid pinned memory with disjoint output slices, and no
/// concurrent transform writers may mutate the referenced hierarchies.
pub unsafe fn assemble_bone_matrices_batch(
    jobs: &[NativeBoneAssemblyJob],
    measured_transform: bool,
    force_single_thread: bool,
) {
    if jobs.is_empty() {
        return;
    }
    let mut total_bones = 0usize;
    for j in jobs {
        total_bones = total_bones.saturating_add(j.bone_count as usize);
    }
    if force_single_thread || jobs.len() < 2 || total_bones < 32 {
        for job in jobs {
            unsafe { execute_bone_assembly_job(job, measured_transform) };
        }
        return;
    }
    unbound_jobs::parallel_for(jobs.len(), |idx| {
        unsafe { execute_bone_assembly_job(&jobs[idx], measured_transform) };
    });
}
