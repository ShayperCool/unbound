use crate::hierarchy::{
    self, HIERARCHY_FLAG_DIRTY, NODE_FLAG_ALIVE, NODE_FLAG_HAS_CHANGED, NODE_FLAG_WORLD_DIRTY,
};
use crate::{math, world};

fn matrix_hex(m: &[f32; 16]) -> String {
    m.iter()
        .map(|v| format!("{:08x}", v.to_bits()))
        .collect::<Vec<_>>()
        .join(" ")
}

fn vec3_hex(v: [f32; 3]) -> String {
    v.iter()
        .map(|x| format!("{:08x}", x.to_bits()))
        .collect::<Vec<_>>()
        .join(" ")
}

fn quat_hex(q: [f32; 4]) -> String {
    q.iter()
        .map(|x| format!("{:08x}", x.to_bits()))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Verifies bit-exact 32-bit float words against the Unity 6000.0.71f1 reference values from
/// `tests/projects/transformmatrix/Reference/unity-6000.0.71f1/values.jsonl`.
#[test]
fn transformmatrix_reference_vectors_are_bit_exact() {
    unsafe {
        let h = hierarchy::create_root(false, 10, 4);
        let root_rot = math::normalize_parenting_rotation([0.31313, -0.2941, 0.36018, 0.72811]);
        *(*h).local_pos = [1.7641, -3.13, 0.58093];
        *(*h).local_rot = root_rot;
        *(*h).local_scale = [1.0, 1.0, 1.0];

        let parent_rot = math::normalize_parenting_rotation([-0.645, 0.0135, 0.27376451, 0.71]);
        let p_slot = hierarchy::append_node(
            &mut *h,
            0,
            [-0.51283, 1.7872, 0.5159],
            parent_rot,
            [1.0, 1.0, 1.0],
            0,
            0,
            0,
            20,
        );
        assert_eq!(p_slot, 1);

        let child_rot = math::normalize_parenting_rotation([0.1736, 0.05623, 0.4987, -0.40198]);
        let c_slot = hierarchy::append_node(
            &mut *h,
            p_slot,
            [0.663, 0.8, -1.259],
            child_rot,
            [1.0, 1.0, 1.0],
            0,
            0,
            0,
            30,
        );
        assert_eq!(c_slot, 2);

        hierarchy::propagate_hierarchy(&mut *h, true);

        assert_eq!(
            matrix_hex(&*(*h).local_to_world.add(0)),
            "3ef9caa2 3ece58b6 3f463910 00000000 bf56d987 3eebc748 3e9405f6 00000000 be75d142 bf4a77e1 3f101a9e 00000000 3fe1ce07 c04851ec 3f14b7d4 3f800000"
        );
        assert_eq!(quat_hex(root_rot), "3eae77cb bea3dd6a 3ec8aed8 3f4ad78f");
        assert_eq!(
            matrix_hex(&*(*h).local_to_world.add(2)),
            "bf0441e1 bf03b0c8 3f2f37fc 00000000 3eba1092 3f17921a 3f3823ac 00000000 bf467770 3f1ececb bdf396de 00000000 3fa138d8 c008dd1c 3f1249cd 3f800000"
        );
        assert_eq!(quat_hex(child_rot), "3e857411 3dace7b9 3f3faf7c bf1a825b");

        // Shear case: negative/non-uniform parent scale + non-uniform child scale.
        *(*h).local_scale.add(1) = [-1.43, 0.877, 1.9999];
        *(*h).local_scale.add(2) = [0.8123, 1.191, 1.37];
        hierarchy::mark_subtree_dirty(&mut *h, 1, true);
        hierarchy::ensure_world(&mut *h, 2, true);
        assert_eq!(
            matrix_hex(&*(*h).local_to_world.add(2)),
            "bf42a087 bdb3a6f5 3f2c729e 00000000 3e0495f0 bfc40dc3 bf37f59c 00000000 c018e225 3e60df88 bf0467dd 00000000 400bf4a0 c06d03e7 bebc1d44 3f800000"
        );

        // Degenerate zero scale on parent X axis.
        *(*h).local_scale.add(0) = [0.2108, -2.613, 1.842];
        *(*h).local_scale.add(1) = [0.0, 1.0, -1.0];
        hierarchy::mark_subtree_dirty(&mut *h, 0, true);
        hierarchy::ensure_world(&mut *h, 2, true);
        assert_eq!(
            matrix_hex(&*(*h).local_to_world.add(2)),
            "bf859c2b beae3c5e 3f72ee24 00000000 3e9fe3b3 bf33abcf 3e3a76b1 00000000 c0008357 4018889b 3d82f0d7 00000000 4102461a c0d966ee bfefe74e 3f800000"
        );

        // Signed zeros on root (positive off-diagonal zeros before scaling in 6000.0 measured mode).
        let neg_zero = f32::from_bits(0x8000_0000);
        *(*h).local_pos.add(0) = [neg_zero, -8.0, 0.0];
        *(*h).local_rot.add(0) = math::normalize_parenting_rotation([0.0, 0.0, neg_zero, 1.0]);
        *(*h).local_scale.add(0) = [1.0, -1.0, neg_zero];
        hierarchy::mark_subtree_dirty(&mut *h, 0, true);
        hierarchy::ensure_world(&mut *h, 0, true);
        assert_eq!(
            matrix_hex(&*(*h).local_to_world.add(0)),
            "3f800000 00000000 00000000 00000000 80000000 bf800000 80000000 00000000 80000000 80000000 80000000 00000000 80000000 c1000000 00000000 3f800000"
        );

        // Tiny / zero / cutoff rotation normalization.
        assert_eq!(
            quat_hex(math::normalize_parenting_rotation([
                1e-17, -2e-17, 0.0, 0.0
            ])),
            "00000000 00000000 00000000 3f800000"
        );
        assert_eq!(
            quat_hex(math::normalize_parenting_rotation([
                1.01e-15, 0.0, 0.0, 0.0
            ])),
            "3f800000 00000000 00000000 00000000"
        );
        assert_eq!(
            quat_hex(math::normalize_parenting_rotation([0.0, 0.0, 0.0, 0.0])),
            "00000000 00000000 00000000 3f800000"
        );

        // TransformPoint geometry check.
        *(*h).local_pos.add(0) = [6.0, 3.0, 5.0];
        *(*h).local_rot.add(0) = [0.5, 0.5, 0.5, 0.5];
        *(*h).local_scale.add(0) = [-2.0, 3.0, 4.0];
        *(*h).local_pos.add(1) = [1.0, 2.0, 3.0];
        *(*h).local_rot.add(1) = math::QUAT_IDENTITY;
        *(*h).local_scale.add(1) = [1.0, 1.0, 1.0];
        let pt = hierarchy::transform_point(&*h, 1, [2.0, -3.0, 4.0]);
        assert_eq!(vec3_hex(pt), "42080000 c0400000 40000000");

        hierarchy::destroy_header(h);
    }
}

#[test]
fn collapsed_scale_and_nan_inf_handling() {
    // Collapsed zero scale produces affine inverse of identity bottom-right with zero upper 3x3.
    let inv = math::inverse_trs([1.0, 2.0, 3.0], math::QUAT_IDENTITY, [0.0, 0.0, 0.0], true);
    for (i, &val) in inv.iter().enumerate() {
        assert_eq!(val, if i == 15 { 1.0 } else { 0.0 });
    }
    assert_eq!(math::reciprocal_scale(0.0), 0.0);
    assert_eq!(math::reciprocal_scale(1e-10), 0.0);
    assert_eq!(math::reciprocal_scale(-1e-10), 0.0);

    // NaN in local position stays finite-safe (no panic) and propagates cleanly.
    unsafe {
        let h = hierarchy::create_root(false, 1, 1);
        *(*h).local_pos = [f32::NAN, 1.0, f32::INFINITY];
        hierarchy::ensure_world(&mut *h, 0, true);
        assert!((*(*h).world_pos)[0].is_nan());
        assert_eq!((*(*h).world_pos)[1], 1.0);
        assert!((*(*h).world_pos)[2].is_infinite());
        hierarchy::destroy_header(h);
    }
}

#[test]
fn tombstone_compaction_and_capacity_doubling() {
    unsafe {
        let h = hierarchy::create_root(false, 100, 1);
        assert_eq!((*h).capacity, 1);
        assert_eq!((*h).live_count, 1);

        // Append children -> capacity grows geometrically (2 * live_count).
        let a = hierarchy::append_node(
            &mut *h,
            0,
            [1.0, 0.0, 0.0],
            math::QUAT_IDENTITY,
            [1.0; 3],
            0,
            0,
            0,
            101,
        );
        assert_eq!(a, 1);
        assert_eq!((*h).capacity, 4); // 2 * (1 + 1)
        let b = hierarchy::append_node(
            &mut *h,
            0,
            [2.0, 0.0, 0.0],
            math::QUAT_IDENTITY,
            [1.0; 3],
            0,
            0,
            0,
            102,
        );
        let a1 = hierarchy::append_node(
            &mut *h,
            a,
            [0.0, 5.0, 0.0],
            math::QUAT_IDENTITY,
            [1.0; 3],
            0,
            0,
            0,
            103,
        );
        let b1 = hierarchy::append_node(
            &mut *h,
            b,
            [0.0, 9.0, 0.0],
            math::QUAT_IDENTITY,
            [1.0; 3],
            0,
            0,
            0,
            104,
        );
        assert_eq!((*h).live_count, 5);
        assert_eq!((*h).count, 5);
        assert_eq!((*h).capacity, 10);

        // Tombstone subtree rooted at `a` (removes `a` and `a1`).
        let removed = hierarchy::tombstone_subtree(&mut *h, a as u32);
        assert_eq!(removed, 2);
        assert_eq!((*h).live_count, 3);
        assert_eq!((*h).count, 5);
        assert_eq!(*(*h).node_flags.add(a as usize) & NODE_FLAG_ALIVE, 0);
        assert_eq!(*(*h).node_flags.add(a1 as usize) & NODE_FLAG_ALIVE, 0);
        assert_ne!(*(*h).node_flags.add(b as usize) & NODE_FLAG_ALIVE, 0);
        assert_ne!(*(*h).node_flags.add(b1 as usize) & NODE_FLAG_ALIVE, 0);

        // Compact & shrink to exact live_count (3).
        let mut slot_map = [-99i32; 5];
        hierarchy::compact_and_reserve(&mut *h, 3, slot_map.as_mut_ptr());
        assert_eq!((*h).count, 3);
        assert_eq!((*h).live_count, 3);
        assert_eq!((*h).capacity, 3);
        assert_eq!(slot_map, [0, -1, 1, -1, 2]);
        assert_eq!(*(*h).parent_idx.add(0), -1);
        assert_eq!(*(*h).parent_idx.add(1), 0); // b
        assert_eq!(*(*h).parent_idx.add(2), 1); // b1 -> b
        assert_eq!(*(*h).instance_ids.add(1), 102);
        assert_eq!(*(*h).instance_ids.add(2), 104);

        // Propagate after compaction and verify world position of b1 = (2, 9, 0).
        hierarchy::mark_subtree_dirty(&mut *h, 0, true);
        hierarchy::propagate_hierarchy(&mut *h, true);
        assert_eq!(*(*h).world_pos.add(2), [2.0, 9.0, 0.0]);
        assert_eq!((*h).flags & HIERARCHY_FLAG_DIRTY, 0);

        hierarchy::destroy_header(h);
    }
}

#[test]
fn subtree_dirty_marks_only_target_branch() {
    unsafe {
        let h = hierarchy::create_root(false, 1, 8);
        let a = hierarchy::append_node(
            &mut *h,
            0,
            [1.0, 0.0, 0.0],
            math::QUAT_IDENTITY,
            [1.0; 3],
            0,
            0,
            0,
            2,
        );
        let b = hierarchy::append_node(
            &mut *h,
            0,
            [2.0, 0.0, 0.0],
            math::QUAT_IDENTITY,
            [1.0; 3],
            0,
            0,
            0,
            3,
        );
        let a1 = hierarchy::append_node(
            &mut *h,
            a,
            [0.0, 3.0, 0.0],
            math::QUAT_IDENTITY,
            [1.0; 3],
            0,
            0,
            0,
            4,
        );
        let b1 = hierarchy::append_node(
            &mut *h,
            b,
            [0.0, 4.0, 0.0],
            math::QUAT_IDENTITY,
            [1.0; 3],
            0,
            0,
            0,
            5,
        );
        hierarchy::propagate_hierarchy(&mut *h, true);

        // Clear HAS_CHANGED on all nodes, then dirty only branch `a`.
        for i in 0..5 {
            *(*h).node_flags.add(i) &= !NODE_FLAG_HAS_CHANGED;
        }
        hierarchy::mark_subtree_dirty(&mut *h, a as u32, true);

        assert_eq!(*(*h).node_flags.add(0) & NODE_FLAG_WORLD_DIRTY, 0);
        assert_ne!(*(*h).node_flags.add(a as usize) & NODE_FLAG_WORLD_DIRTY, 0);
        assert_ne!(*(*h).node_flags.add(a1 as usize) & NODE_FLAG_WORLD_DIRTY, 0);
        assert_eq!(*(*h).node_flags.add(b as usize) & NODE_FLAG_WORLD_DIRTY, 0);
        assert_eq!(*(*h).node_flags.add(b1 as usize) & NODE_FLAG_WORLD_DIRTY, 0);
        assert_eq!(*(*h).versions.add(a as usize), 1);
        assert_eq!(*(*h).versions.add(a1 as usize), 1);
        assert_eq!(*(*h).versions.add(b as usize), 0);
        assert_eq!(*(*h).versions.add(b1 as usize), 0);

        hierarchy::destroy_header(h);
    }
}

#[test]
fn parallel_world_propagation_across_many_roots() {
    const ROOTS: usize = 32;
    const CHILDREN: usize = 32;
    let mut headers = Vec::with_capacity(ROOTS);
    unsafe {
        for r in 0..ROOTS {
            let h = world::create_root(false, (r * 100) as i32, (CHILDREN + 1) as u32);
            *(*h).local_pos = [r as f32, 1.0, -2.0];
            for c in 0..CHILDREN {
                let parent = (c / 3) as i32;
                hierarchy::append_node(
                    &mut *h,
                    parent,
                    [0.5, 0.25, 0.125],
                    math::QUAT_IDENTITY,
                    [1.0; 3],
                    0,
                    0,
                    0,
                    (r * 100 + c + 1) as i32,
                );
            }
            headers.push(h);
        }

        let propagated = world::propagate_all(true, false);
        assert!(propagated >= ROOTS as u32);

        for (r, &h) in headers.iter().enumerate() {
            assert_eq!((*h).flags & HIERARCHY_FLAG_DIRTY, 0);
            // Direct child (slot 1, parent 0): world_pos = root + (0.5, 0.25, 0.125)
            assert_eq!(*(*h).world_pos.add(1), [r as f32 + 0.5, 1.25, -1.875]);
            // Verify inverse_transform_point round-trips back to local origin.
            let round_trip = hierarchy::inverse_transform_point(
                &*h,
                CHILDREN as u32,
                *(*h).world_pos.add(CHILDREN),
            );
            assert!(round_trip[0].abs() < 1e-5);
            assert!(round_trip[1].abs() < 1e-5);
            assert!(round_trip[2].abs() < 1e-5);
        }

        for h in headers {
            world::destroy_hierarchy(h);
        }
    }
}

#[test]
fn large_hierarchy_partial_read_then_full_propagation() {
    unsafe {
        let h = hierarchy::create_root(false, 1, 600);
        *(*h).local_pos = [10.0, 0.0, 0.0];
        for i in 1..600 {
            hierarchy::append_node(
                &mut *h,
                (i - 1) / 3,
                [1.0, 0.0, 0.0],
                math::QUAT_IDENTITY,
                [1.0; 3],
                0,
                0,
                0,
                i + 1,
            );
        }
        // First dirty read on a deep node computes only that node and sets PARTIAL_READ.
        hierarchy::ensure_world(&mut *h, 599, true);
        assert_eq!(*(*h).node_flags.add(599) & NODE_FLAG_WORLD_DIRTY, 0);
        assert_ne!((*h).flags & HIERARCHY_FLAG_DIRTY, 0);

        // Second dirty child read triggers full batch propagation.
        hierarchy::ensure_world(&mut *h, 598, true);
        assert_eq!((*h).flags & HIERARCHY_FLAG_DIRTY, 0);
        for i in 0..600 {
            assert_eq!(*(*h).node_flags.add(i) & NODE_FLAG_WORLD_DIRTY, 0);
        }
        hierarchy::destroy_header(h);
    }
}

#[test]
fn concurrent_read_only_propagation_serializes_cleanly() {
    use std::sync::{Arc, Barrier};

    unsafe {
        let h = hierarchy::create_root(false, 1, 256);
        for i in 1..256 {
            hierarchy::append_node(
                &mut *h,
                (i - 1) / 2,
                [1.0, 0.5, -0.25],
                math::QUAT_IDENTITY,
                [1.0; 3],
                0,
                0,
                0,
                i + 1,
            );
        }

        let raw = h as usize;
        for round in 0..16 {
            let offset = round as f32 * 3.0;
            *(*h).local_pos = [offset, 0.0, 0.0];
            hierarchy::mark_subtree_dirty(&mut *h, 0, true);

            let barrier = Arc::new(Barrier::new(8));
            let mut handles = Vec::with_capacity(8);
            for _ in 0..8 {
                let b = Arc::clone(&barrier);
                handles.push(std::thread::spawn(move || {
                    let ptr = raw as *mut hierarchy::TransformHierarchyHeader;
                    b.wait();
                    hierarchy::propagate_hierarchy_concurrent(ptr, true);
                    assert_eq!((*ptr).flags & HIERARCHY_FLAG_DIRTY, 0);
                    assert_eq!(*(*ptr).node_flags.add(255) & NODE_FLAG_WORLD_DIRTY, 0);
                    // Depth of node 255 in binary heap `(i-1)/2`: 255->127->63->31->15->7->3->1->0 (depth 8).
                    let wp = *(*ptr).world_pos.add(255);
                    assert!((wp[0] - (offset + 8.0)).abs() < 1e-5);
                    assert!((wp[1] - 4.0).abs() < 1e-5);
                    assert!((wp[2] - (-2.0)).abs() < 1e-5);
                }));
            }
            for handle in handles {
                handle.join().unwrap();
            }
        }
        hierarchy::destroy_header(h);
    }
}

#[test]
fn render_world_ffi_struct_sizes() {
    use crate::culling::*;
    use crate::render_world::NativeLodParams;
    assert_eq!(std::mem::size_of::<NativePlane>(), 16);
    assert_eq!(std::mem::size_of::<NativeLodParams>(), 32);
    assert_eq!(std::mem::size_of::<CullCounts>(), 16);
    assert_eq!(std::mem::size_of::<NativeBoundingSphere>(), 16);
    assert_eq!(std::mem::size_of::<NativeCullingGroupEvent>(), 8);
    assert_eq!(std::mem::size_of::<SrpCullParams>(), 220);
    assert_eq!(std::mem::size_of::<BuiltinCullParams>(), 288);
    assert_eq!(std::mem::size_of::<ShadowSplitCullParams>(), 680);
    assert_eq!(std::mem::size_of::<ShadowCasterBoundsParams>(), 604);
    assert_eq!(std::mem::size_of::<BuiltinShadowCullParams>(), 336);
}

#[test]
fn transform_bounds_to_world_measured_and_unmeasured_controls() {
    let q = math::normalize_parenting_rotation([0.25, -0.4, 0.3, 0.8]);
    let mat = math::trs([10.0, -5.0, 3.5], q, [-2.0, 3.0, -0.5], true);
    let (wc, we) = math::transform_bounds_to_world([1.0, -2.0, 0.5], [0.5, 1.5, 2.0], &mat, true);
    assert!(wc.iter().all(|v| v.is_finite()));
    assert!(we.iter().all(|v| *v > 0.0 && v.is_finite()));

    let mut inf_col2 = math::MAT4_IDENTITY;
    inf_col2[8] = f32::INFINITY; // m02 = +Inf
    let (_, we_m2) =
        math::transform_bounds_to_world([0.0, 0.0, 0.0], [1.0, 2.0, 3.0], &inf_col2, true);
    assert!(we_m2[0].is_infinite());
    let (_, we_unm2) =
        math::transform_bounds_to_world([0.0, 0.0, 0.0], [1.0, 2.0, 3.0], &inf_col2, false);
    assert!(we_unm2[0].is_nan());

    let (zc, ze) = math::transform_bounds_to_world([1.0, 2.0, 3.0], [0.0, 0.0, 0.0], &mat, true);
    assert_eq!(ze, [0.0, 0.0, 0.0]);
    assert!(zc.iter().all(|v| v.is_finite()));
}

#[test]
fn bvh_vs_brute_force_srp_and_builtin_equivalence() {
    use crate::culling::*;
    use crate::render_world::*;

    let mut rw = RenderWorld::default();
    let mut headers = Vec::new();
    let base_flags = RENDERER_FLAG_ALIVE
        | RENDERER_FLAG_ACTIVE
        | RENDERER_FLAG_TRUSTS_BOUNDS
        | RENDERER_FLAG_TRUSTS_SHADOW_BOUNDS
        | RENDERER_FLAG_MESH_LIKE_SHADOW;

    let n = 1200usize;
    for i in 0..n {
        let h = hierarchy::create_root(false, (i + 1) as i32, 1);
        headers.push(h);
        let (px, py, pz) = if i < 200 {
            (0.0, 0.0, 10.0)
        } else {
            let fx = ((i * 37) % 100) as f32 - 50.0;
            let fy = ((i * 19) % 40) as f32 - 20.0;
            let fz = ((i * 53) % 120) as f32 - 30.0;
            (fx, fy, fz)
        };
        unsafe {
            *(*h).local_pos = [px, py, pz];
            *(*h).local_scale = if i % 7 == 0 {
                [-1.5, 1.0, 2.0]
            } else {
                [1.0, 1.0, 1.0]
            };
            hierarchy::mark_subtree_dirty(&mut *h, 0, true);
        }
        let mut flags = base_flags;
        let mut shadow_mode = SHADOW_CASTING_ON;
        let mut le = [0.5f32, 0.5, 0.5];
        if i == 5 {
            le = [0.0, 0.0, 0.0];
        } else if i == 6 {
            le = [1.0, -0.5, 1.0];
        } else if i == 7 {
            le = [f32::NAN, 1.0, 1.0];
        } else if i == 8 {
            flags |= RENDERER_FLAG_FORCE_OFF;
        } else if i == 9 {
            flags |= RENDERER_FLAG_GPU_DRIVEN;
        } else if i == 10 {
            shadow_mode = SHADOW_CASTING_SHADOWS_ONLY;
        } else if i == 11 {
            flags |= RENDERER_FLAG_NOTHING_TO_DRAW;
        }
        rw.renderers.add(
            flags,
            (i % 5) as u8,
            shadow_mode,
            1u32 << (i % 3),
            0,
            -1,
            0,
            -1,
            h,
            0,
            [0.0; 3],
            le,
            [0.0; 3],
            [0.0; 3],
        );
    }

    let mut planes = [NativePlane::default(); 10];
    planes[0] = NativePlane {
        nx: 1.0,
        ny: 0.0,
        nz: 0.0,
        distance: 20.0,
    };
    planes[1] = NativePlane {
        nx: -1.0,
        ny: 0.0,
        nz: 0.0,
        distance: 20.0,
    };
    planes[2] = NativePlane {
        nx: 0.0,
        ny: 1.0,
        nz: 0.0,
        distance: 15.0,
    };
    planes[3] = NativePlane {
        nx: 0.0,
        ny: -1.0,
        nz: 0.0,
        distance: 15.0,
    };
    planes[4] = NativePlane {
        nx: 0.0,
        ny: 0.0,
        nz: 1.0,
        distance: -1.0,
    };
    planes[5] = NativePlane {
        nx: 0.0,
        ny: 0.0,
        nz: -1.0,
        distance: 60.0,
    };

    let srp_bvh = SrpCullParams {
        culling_mask: 0b01011,
        plane_count: 6,
        planes,
        lod: NativeLodParams::default(),
        frame_count: 1,
        mark_visible: 0,
        transform_measured: 1,
        bounds_measured: 1,
        force_brute_force: 0,
    };
    let mut srp_brute = srp_bvh;
    srp_brute.force_brute_force = 1;

    let mut vis_bvh = vec![0u32; n];
    let mut vis_brute = vec![0u32; n];
    let mut dummy1 = vec![0u32; n];
    let mut dummy2 = vec![0u32; n];
    let mut dummy3 = vec![0u32; n];

    let c_bvh = cull_camera_srp(
        &mut rw,
        &srp_bvh,
        &mut vis_bvh,
        &mut dummy1,
        &mut dummy2,
        &mut dummy3,
    );
    assert!(rw.renderers.bvh.is_built());
    let c_brute = cull_camera_srp(
        &mut rw,
        &srp_brute,
        &mut vis_brute,
        &mut dummy1,
        &mut dummy2,
        &mut dummy3,
    );

    assert_eq!(c_bvh.visible_count, c_brute.visible_count);
    assert!(c_bvh.visible_count > 100);
    assert_eq!(
        &vis_bvh[..c_bvh.visible_count as usize],
        &vis_brute[..c_brute.visible_count as usize]
    );
    for w in vis_bvh[..c_bvh.visible_count as usize].windows(2) {
        assert!(w[0] < w[1]);
    }

    let mut srp_all_layers = srp_bvh;
    srp_all_layers.culling_mask = u32::MAX;
    let c_all_bvh = cull_camera_srp(
        &mut rw,
        &srp_all_layers,
        &mut vis_bvh,
        &mut dummy1,
        &mut dummy2,
        &mut dummy3,
    );
    srp_all_layers.force_brute_force = 1;
    let c_all_brute = cull_camera_srp(
        &mut rw,
        &srp_all_layers,
        &mut vis_brute,
        &mut dummy1,
        &mut dummy2,
        &mut dummy3,
    );
    assert_eq!(
        &vis_bvh[..c_all_bvh.visible_count as usize],
        &vis_brute[..c_all_brute.visible_count as usize]
    );
    assert!(vis_bvh[..c_all_bvh.visible_count as usize].contains(&7));

    unsafe {
        *(*headers[250]).local_pos = [0.0, 0.0, 15.0];
        hierarchy::mark_subtree_dirty(&mut *headers[250], 0, true);
    }
    rw.renderers.mark_bounds_dirty(250);
    for i in (0..400).step_by(2) {
        rw.renderers.remove(i as u32);
    }
    rw.renderers.compact();

    let c2_bvh = cull_camera_srp(
        &mut rw,
        &srp_bvh,
        &mut vis_bvh,
        &mut dummy1,
        &mut dummy2,
        &mut dummy3,
    );
    let c2_brute = cull_camera_srp(
        &mut rw,
        &srp_brute,
        &mut vis_brute,
        &mut dummy1,
        &mut dummy2,
        &mut dummy3,
    );
    assert_eq!(
        &vis_bvh[..c2_bvh.visible_count as usize],
        &vis_brute[..c2_brute.visible_count as usize]
    );

    let mut vp = math::MAT4_IDENTITY;
    vp[0] = 1.0 / 20.0;
    vp[5] = 1.0 / 15.0;
    vp[10] = 1.0 / 30.0;
    vp[14] = -1.0;
    let mut layer_dists = [0.0f32; 32];
    layer_dists[1] = 25.0;
    let bi_bvh = BuiltinCullParams {
        vp_matrix: vp,
        culling_mask: u32::MAX,
        cam_pos: [0.0, 0.0, 0.0],
        cam_forward: [0.0, 0.0, 1.0],
        layer_distances: layer_dists,
        has_layer_distances: 1,
        layer_cull_spherical: 1,
        rendering_measured: 1,
        lod: NativeLodParams::default(),
        frame_count: 2,
        mark_visible: 0,
        include_untrusted: 1,
        transform_measured: 1,
        bounds_measured: 1,
        force_brute_force: 0,
    };
    let mut bi_brute = bi_bvh;
    bi_brute.force_brute_force = 1;
    let cb1 = cull_camera_builtin(&mut rw, &bi_bvh, &mut vis_bvh, &mut dummy1);
    let cb2 = cull_camera_builtin(&mut rw, &bi_brute, &mut vis_brute, &mut dummy1);
    assert_eq!(
        &vis_bvh[..cb1.visible_count as usize],
        &vis_brute[..cb2.visible_count as usize]
    );

    for h in headers {
        unsafe { hierarchy::destroy_header(h) };
    }
}

#[test]
fn shadow_split_culling_cascade_and_layer_distance_controls() {
    use crate::culling::*;
    use crate::render_world::*;

    let mut rw = RenderWorld::default();
    let flags = RENDERER_FLAG_ALIVE
        | RENDERER_FLAG_ACTIVE
        | RENDERER_FLAG_TRUSTS_BOUNDS
        | RENDERER_FLAG_TRUSTS_SHADOW_BOUNDS
        | RENDERER_FLAG_WORLD_BOUNDS_OVERRIDE
        | RENDERER_FLAG_MESH_LIKE_SHADOW;

    rw.renderers.add(
        flags,
        0,
        SHADOW_CASTING_ON,
        1,
        0,
        -1,
        0,
        -1,
        std::ptr::null_mut(),
        0,
        [0.0; 3],
        [0.0; 3],
        [0.0, 0.0, 5.0],
        [1.0, 1.0, 1.0],
    );
    rw.renderers.add(
        flags,
        0,
        SHADOW_CASTING_ON,
        1,
        0,
        -1,
        0,
        -1,
        std::ptr::null_mut(),
        0,
        [0.0; 3],
        [0.0; 3],
        [0.0, 0.0, 35.0],
        [1.0, 1.0, 1.0],
    );
    rw.renderers.add(
        flags,
        1,
        SHADOW_CASTING_ON,
        1,
        0,
        -1,
        0,
        -1,
        std::ptr::null_mut(),
        0,
        [0.0; 3],
        [0.0; 3],
        [0.0, 0.0, 50.0],
        [1.0, 1.0, 1.0],
    );

    let mut frustum = [NativePlane::default(); 6];
    frustum[0] = NativePlane {
        nx: 1.0,
        ny: 0.0,
        nz: 0.0,
        distance: 100.0,
    };
    frustum[1] = NativePlane {
        nx: -1.0,
        ny: 0.0,
        nz: 0.0,
        distance: 100.0,
    };
    frustum[2] = NativePlane {
        nx: 0.0,
        ny: 1.0,
        nz: 0.0,
        distance: 100.0,
    };
    frustum[3] = NativePlane {
        nx: 0.0,
        ny: -1.0,
        nz: 0.0,
        distance: 100.0,
    };
    frustum[4] = NativePlane {
        nx: 0.0,
        ny: 0.0,
        nz: 1.0,
        distance: 0.0,
    };
    frustum[5] = NativePlane {
        nx: 0.0,
        ny: 0.0,
        nz: -1.0,
        distance: 100.0,
    };

    let mut split_planes = [NativePlane::default(); 10];
    split_planes[..6].copy_from_slice(&frustum);
    let mut layer_dists = [0.0f32; 32];
    layer_dists[1] = 30.0;

    let mut params = ShadowSplitCullParams {
        camera_culling_mask: u32::MAX,
        filter_layer_mask: u32::MAX,
        filter_rendering_layer_mask: u32::MAX,
        sorting_layer_min: i16::MIN,
        sorting_layer_max: i16::MAX,
        all_sorting_layers: 1,
        exclude_motion_object: 0,
        lod: NativeLodParams::default(),
        rendering_measured: 1,
        split_excluded: 0,
        plane_count: 6,
        planes: split_planes,
        check_cascade: 1,
        cascade_split: 0,
        cascade_exclusion_mask: 0,
        cascade_right: [1.0, 0.0, 0.0],
        cascade_up: [0.0, 1.0, 0.0],
        cascade_along: [0.0, 0.0, 1.0],
        shadow_frustum: frustum,
        cascade_spheres: [
            [0.0, 0.0, 5.0, 20.0],
            [0.0, 0.0, 35.0, 40.0],
            [0.0; 4],
            [0.0; 4],
        ],
        cascade_projected: [[0.0, 0.0, 5.0], [0.0, 0.0, 35.0], [0.0; 3], [0.0; 3]],
        cascade_blend: [1.0, 1.0, 1.0, 1.0],
        effective_layer_distances: layer_dists,
        has_layer_distances: 1,
        layer_cull_spherical: 1,
        cam_pos: [0.0, 0.0, 0.0],
        cam_forward: [0.0, 0.0, 1.0],
        frame_count: 1,
        mark_visible: 0,
        transform_measured: 1,
        bounds_measured: 1,
        force_brute_force: 0,
    };

    let mut vis = [0u32; 8];
    let mut new_vis = [0u32; 8];
    let c0 = cull_shadow_split(&mut rw, &params, &mut vis, &mut new_vis);
    assert_eq!(&vis[..c0.visible_count as usize], &[0]);

    params.cascade_split = 1;
    let c1 = cull_shadow_split(&mut rw, &params, &mut vis, &mut new_vis);
    assert!(!vis[..c1.visible_count as usize].contains(&2));
    assert!(vis[..c1.visible_count as usize].contains(&1));

    params.shadow_frustum[5].distance = 20.0;
    let c1_held = cull_shadow_split(&mut rw, &params, &mut vis, &mut new_vis);
    assert_eq!(&vis[..c1_held.visible_count as usize], &[1]);
}

#[test]
fn culling_group_and_transform_dispatch_and_header_scrub() {
    use crate::culling::*;
    use crate::render_world::*;

    let spheres = [
        NativeBoundingSphere {
            x: 0.0,
            y: 0.0,
            z: 5.0,
            radius: 1.0,
        },
        NativeBoundingSphere {
            x: 0.0,
            y: 0.0,
            z: 25.0,
            radius: 1.0,
        },
        NativeBoundingSphere {
            x: 100.0,
            y: 0.0,
            z: 5.0,
            radius: 1.0,
        },
    ];
    let mut states = [0u8; 3];
    let mut sent = [0u8; 3];
    let planes = [
        NativePlane {
            nx: 1.0,
            ny: 0.0,
            nz: 0.0,
            distance: 10.0,
        },
        NativePlane {
            nx: -1.0,
            ny: 0.0,
            nz: 0.0,
            distance: 10.0,
        },
        NativePlane {
            nx: 0.0,
            ny: 1.0,
            nz: 0.0,
            distance: 10.0,
        },
        NativePlane {
            nx: 0.0,
            ny: -1.0,
            nz: 0.0,
            distance: 10.0,
        },
        NativePlane {
            nx: 0.0,
            ny: 0.0,
            nz: 1.0,
            distance: 0.0,
        },
        NativePlane {
            nx: 0.0,
            ny: 0.0,
            nz: -1.0,
            distance: 50.0,
        },
    ];
    let distances = [10.0f32, 20.0f32];
    let mut events = [NativeCullingGroupEvent::default(); 3];
    let n = evaluate_culling_group(
        &spheres,
        &mut states,
        &mut sent,
        &planes,
        &distances,
        [0.0, 0.0, 0.0],
        true,
        &mut events,
    );
    assert_eq!(n, 3);
    assert_eq!(states[0], 0x80);
    assert_eq!(states[1], 0x02);
    assert_eq!(states[2], 0x02);

    unsafe {
        let h = world::create_root(false, 100, 4);
        *(*h).local_pos = [3.0, 4.0, 5.0];
        let c = hierarchy::append_node(
            &mut *h,
            0,
            [1.0, 2.0, 3.0],
            math::QUAT_IDENTITY,
            [1.0; 3],
            1,
            1,
            0,
            200,
        ) as u32;
        let hdrs = [h, h];
        let slots = [0u32, c];
        let mut mats = [[0.0f32; 16]; 2];
        let mut parents = [0i32; 2];
        gather_transform_dispatch(
            hdrs.as_ptr(),
            slots.as_ptr(),
            2,
            TRANSFORM_DISPATCH_GLOBAL_TRS,
            true,
            mats.as_mut_ptr(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        );
        assert_eq!(mats[0][12], 3.0);
        assert_eq!(mats[1][12], 4.0);
        gather_transform_dispatch(
            hdrs.as_ptr(),
            slots.as_ptr(),
            2,
            TRANSFORM_DISPATCH_PARENT,
            true,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            parents.as_mut_ptr(),
        );
        assert_eq!(parents, [0, 100]);

        let rslot = with_render_world(|rw| {
            rw.renderers.add(
                RENDERER_FLAG_ALIVE | RENDERER_FLAG_ACTIVE,
                0,
                SHADOW_CASTING_ON,
                1,
                0,
                -1,
                0,
                -1,
                h,
                0,
                [0.0; 3],
                [1.0; 3],
                [0.0; 3],
                [1.0; 3],
            )
        });
        world::destroy_hierarchy(h);
        with_render_world(|rw| {
            assert!(rw.renderers.transform_headers[rslot as usize].is_null());
            rw.renderers.remove(rslot);
        });
    }
}

#[test]
fn bvh_extreme_finite_bounds_and_collect_invisible_capacity_guard() {
    use crate::render_world::*;

    let mut rw = RenderWorld::default();
    // Extreme finite extent near f32::MAX must route to non_finite_slots without producing
    // Inf/NaN in BVH nodes.
    let extreme = rw.renderers.add(
        RENDERER_FLAG_ALIVE | RENDERER_FLAG_ACTIVE | RENDERER_FLAG_WORLD_BOUNDS_OVERRIDE,
        0,
        SHADOW_CASTING_ON,
        1,
        0,
        -1,
        0,
        1,
        std::ptr::null_mut(),
        0,
        [0.0; 3],
        [0.0; 3],
        [0.0, 0.0, 0.0],
        [f32::MAX, 1.0, 1.0],
    );
    let normal1 = rw.renderers.add(
        RENDERER_FLAG_ALIVE | RENDERER_FLAG_ACTIVE | RENDERER_FLAG_VISIBLE,
        0,
        SHADOW_CASTING_ON,
        1,
        0,
        -1,
        0,
        1,
        std::ptr::null_mut(),
        0,
        [0.0; 3],
        [1.0; 3],
        [0.0, 0.0, 5.0],
        [1.0, 1.0, 1.0],
    );
    let normal2 = rw.renderers.add(
        RENDERER_FLAG_ALIVE | RENDERER_FLAG_ACTIVE | RENDERER_FLAG_VISIBLE,
        0,
        SHADOW_CASTING_ON,
        1,
        0,
        -1,
        0,
        1,
        std::ptr::null_mut(),
        0,
        [0.0; 3],
        [1.0; 3],
        [2.0, 0.0, 5.0],
        [1.0, 1.0, 1.0],
    );
    rw.renderers.force_rebuild_bvh();
    assert!(rw.renderers.bvh.non_finite_slots.contains(&extreme));
    for node in &rw.renderers.bvh.nodes {
        assert!(node.cx.is_finite() && node.cy.is_finite() && node.cz.is_finite());
        assert!(node.ex.is_finite() && node.ey.is_finite() && node.ez.is_finite());
    }

    // Small output buffer in collect_invisible must not drop remaining transitions.
    let mut one = [u32::MAX; 1];
    let first = rw.renderers.collect_invisible(2, &mut one);
    assert_eq!(first, 1);
    assert_eq!(one[0], normal1);
    assert_eq!(
        rw.renderers.flags[normal1 as usize] & RENDERER_FLAG_VISIBLE,
        0
    );
    assert_ne!(
        rw.renderers.flags[normal2 as usize] & RENDERER_FLAG_VISIBLE,
        0
    );
    let second = rw.renderers.collect_invisible(2, &mut one);
    assert_eq!(second, 1);
    assert_eq!(one[0], normal2);
    assert_eq!(
        rw.renderers.flags[normal2 as usize] & RENDERER_FLAG_VISIBLE,
        0
    );
    assert_eq!(rw.renderers.collect_invisible(2, &mut one), 0);
}
