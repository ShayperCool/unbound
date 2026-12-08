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
