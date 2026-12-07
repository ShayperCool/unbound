//! The precompute's stages on small hand-made scenes (the Unity 6000.0.71f1 Editor's precompute
//! of tests/projects/realtimegi is compared in `crate::tests`).
use super::clusters::{GROUP, Instance, SAMPLES_PER_CLUSTER, cluster};
use super::geometry::Bvh;
use super::math::V3;

/// The packing references are the Linux Editor's, made with its sort.
const LINUX_SORT: unbound_compat::EditorSort = unbound_compat::EditorSort::LibStdCxx;

/// A scene of the one system `c` (its dependency id 7s).
fn scene(c: &super::clusters::Clustering) -> super::scene::Scene<'_> {
    super::scene::Scene::new(vec![c], vec![[7; 16]]).unwrap()
}

/// Lightmap Parameters' default Modelling Tolerance.
const TOLERANCE: f32 = 0.01;

/// A mesh: positions, normals, texels and triangles.
#[derive(Default)]
struct Mesh {
    positions: Vec<V3>,
    normals: Vec<V3>,
    texels: Vec<[f32; 2]>,
    triangles: Vec<[u32; 3]>,
}

impl Mesh {
    /// A quad from `corner` along `u` and `v` (its normal u x v), its texels `texel` + 8 per unit.
    fn quad(&mut self, corner: V3, u: V3, v: V3, texel: [f32; 2]) -> &mut Self {
        let n = super::math::normalized(super::math::cross(u, v));
        let base = self.positions.len() as u32;
        for (a, b) in [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)] {
            self.positions
                .push(std::array::from_fn(|k| corner[k] + u[k] * a + v[k] * b));
            self.normals.push(n);
            self.texels.push([texel[0] + 8.0 * a, texel[1] + 8.0 * b]);
        }
        self.triangles.push([base, base + 1, base + 2]);
        self.triangles.push([base, base + 2, base + 3]);
        self
    }
    /// The five faces of a box from `lo` to `hi` but its bottom, facing out (u x v).
    fn open_box(&mut self, lo: V3, hi: V3) -> &mut Self {
        let d: V3 = std::array::from_fn(|k| hi[k] - lo[k]);
        let (x, y, z) = ([d[0], 0.0, 0.0], [0.0, d[1], 0.0], [0.0, 0.0, d[2]]);
        self.quad([lo[0], hi[1], lo[2]], z, x, [10.0, 0.0])
            .quad(lo, z, y, [20.0, 0.0])
            .quad([hi[0], lo[1], lo[2]], y, z, [30.0, 0.0])
            .quad(lo, y, x, [40.0, 0.0])
            .quad([lo[0], lo[1], hi[2]], x, y, [50.0, 0.0])
    }
    fn instance(&self, cluster_size: f32) -> Instance<'_> {
        Instance {
            positions: &self.positions,
            normals: &self.normals,
            texels: &self.texels,
            triangles: &self.triangles,
            cluster_size,
            modelling_tolerance: TOLERANCE,
        }
    }
}

/// A floor from (0, 0, 0) to (x, 0, z), facing up.
fn floor(x: f32, z: f32) -> Mesh {
    let mut m = Mesh::default();
    m.quad([0.0; 3], [0.0, 0.0, z], [x, 0.0, 0.0], [0.0, 0.0]);
    m
}

#[test]
fn the_hierarchy_finds_the_nearest_front_and_back_faces() {
    // Two quads facing +y at heights 0 and 1, and many small triangles beside them.
    let mut tris = Vec::new();
    let mut facing = Vec::new();
    for y in [0.0, 1.0] {
        tris.push([[0.0, y, 0.0], [0.0, y, 1.0], [1.0, y, 1.0]]);
        tris.push([[0.0, y, 0.0], [1.0, y, 1.0], [1.0, y, 0.0]]);
        facing.extend([[0.0, 1.0, 0.0]; 2]);
    }
    for i in 0..100 {
        let x = 2.0 + i as f32 * 0.1;
        tris.push([[x, 0.0, 0.0], [x + 0.05, 0.0, 0.0], [x, 0.05, 0.0]]);
        facing.push([0.0, 0.0, 1.0]);
    }
    let bvh = Bvh::new(tris, facing);
    let down = bvh
        .intersect([0.5, 2.0, 0.5], [0.0, -1.0, 0.0], f32::INFINITY)
        .unwrap();
    assert!(down.front && (down.distance - 1.0).abs() < 1e-6 && down.triangle < 4);
    let up = bvh
        .intersect([0.5, 0.5, 0.5], [0.0, 1.0, 0.0], f32::INFINITY)
        .unwrap();
    assert!(!up.front && (up.distance - 0.5).abs() < 1e-6);
    // The limit and a miss.
    assert!(
        bvh.intersect([0.5, 0.5, 0.5], [0.0, 1.0, 0.0], 0.4)
            .is_none()
    );
    assert!(
        bvh.intersect([0.5, 2.0, 0.5], [0.0, 1.0, 0.0], f32::INFINITY)
            .is_none()
    );
    // One of the small triangles, from behind.
    let side = bvh
        .intersect([2.21, 0.01, -1.0], [0.0, 0.0, 1.0], f32::INFINITY)
        .unwrap();
    assert!(!side.front && side.triangle == 4 + 2);
}

#[test]
fn a_full_voxel_face_gets_the_precomputes_density_of_points() {
    let m = floor(3.0, 3.0);
    let c = cluster(&[m.instance(1.0)], 32, 32).unwrap();
    assert_eq!(c.input.clusters(), 9);
    for k in 0..9 {
        let points = &c.input.positions
            [c.input.cluster_points[k] as usize..c.input.cluster_points[k + 1] as usize];
        assert_eq!(points.len(), SAMPLES_PER_CLUSTER as usize);
        // All in one voxel of a cell.
        let cell = |p: &V3| (p[0].floor() as i32, p[2].floor() as i32);
        assert!(
            points
                .iter()
                .all(|p| cell(p) == cell(&points[0]) && p[1] == 0.0)
        );
        assert!((c.areas[k] - 1.0).abs() < 1e-5);
    }
    // Normals face up; the points come in groups of four neighbours.
    assert!(c.input.normals.iter().all(|n| *n == [0.0, 1.0, 0.0]));
    assert_eq!(c.input.positions.len() % GROUP, 0);
    // At half the cluster size, four times the clusters of the same number of points each.
    let c = cluster(&[m.instance(0.5)], 32, 32).unwrap();
    assert_eq!(c.input.clusters(), 36);
    assert_eq!(c.input.positions.len(), 36 * SAMPLES_PER_CLUSTER as usize);
}

#[test]
fn small_parts_join_a_neighbour() {
    // 1 x 1.3: a full voxel and a strip of 0.3 of a face, which joins it.
    let m = floor(1.0, 1.3);
    let c = cluster(&[m.instance(1.0)], 16, 16).unwrap();
    assert_eq!(c.input.clusters(), 1);
    assert!((c.areas[0] - 1.3).abs() < 1e-5);
    assert_eq!(
        c.input.positions.len(),
        4 * (1.3f32 * SAMPLES_PER_CLUSTER / 4.0).round() as usize
    );
    // Two strips of 0.3 along the far edge of two 1x1 voxels each join their edge-sharing
    // coplanar neighbour (matching the Unity 6000.0.71f1 Editor's Room Back/Floor clusters):
    // 2 x 1.3 has two clusters of area 1.3 each.
    let m = floor(2.0, 1.3);
    let c = cluster(&[m.instance(1.0)], 16, 16).unwrap();
    assert_eq!(c.input.clusters(), 2);
    for a in &c.areas {
        assert!((*a - 1.3).abs() < 1e-5, "{a}");
    }
    // Control: two touching 0.3 strips with no coplanar large neighbour still join each other.
    let m = floor(2.0, 0.3);
    let c = cluster(&[m.instance(1.0)], 16, 16).unwrap();
    assert_eq!(c.input.clusters(), 1);
    assert!((c.areas[0] - 0.6).abs() < 1e-5);
    // A strip of 0.5 of a face is a cluster of its own.
    let m = floor(1.0, 1.5);
    assert_eq!(
        cluster(&[m.instance(1.0)], 16, 16)
            .unwrap()
            .input
            .clusters(),
        2
    );
}

#[test]
fn points_inside_other_geometry_are_left_out() {
    // A box standing on a floor: the floor under it and the box's sides are one plane apart.
    let ground = floor(4.0, 4.0);
    let mut block = Mesh::default();
    block.open_box([1.0, 0.0, 1.0], [2.0, 1.0, 2.0]);
    let c = cluster(&[ground.instance(1.0), block.instance(1.0)], 64, 64).unwrap();
    for p in &c.input.positions {
        let under = p[1] == 0.0 && p[0] > 1.01 && p[0] < 1.99 && p[2] > 1.01 && p[2] < 1.99;
        assert!(!under, "{p:?}");
    }
    // The floor's clusters cover what the box leaves of it, the box its five faces.
    let total: f32 = c.areas.iter().sum();
    assert!((total - (16.0 - 1.0 + 5.0)).abs() < 0.2, "{total}");
    // Without the box the floor's points cover all of it.
    let alone = cluster(&[ground.instance(1.0)], 64, 64).unwrap();
    assert!((alone.areas.iter().sum::<f32>() - 16.0).abs() < 1e-4);
}

#[test]
fn the_tree_and_the_samples_cover_every_cluster() {
    let ground = floor(5.0, 3.0);
    let mut block = Mesh::default();
    block.open_box([1.0, 0.0, 1.0], [2.5, 1.2, 2.0]);
    let c = cluster(&[ground.instance(1.0), block.instance(0.5)], 64, 64).unwrap();
    let input = &c.input;
    // Each parent's children are the next values in order, before the parent, each counted
    // once; every parent's weights add up to 255; the last parent is the only root.
    let mut child = 0usize;
    for (p, &count) in input.tree_children.iter().enumerate() {
        assert!(count >= 1);
        assert!(child + count as usize <= input.clusters() + p);
        let w: u32 = input.tree_weights[child..child + count as usize]
            .iter()
            .map(|&w| w as u32)
            .sum();
        assert_eq!(w, 255);
        child += count as usize;
    }
    assert_eq!(child, input.clusters() + input.tree_children.len() - 1);
    // Material samples: per cluster, groups whose sample weights add up to their points, as
    // many points as the cluster has; the bounce samples' shares add up to one.
    let m = &c.materials;
    for k in 0..input.clusters() {
        let points = input.cluster_points[k + 1] - input.cluster_points[k];
        let groups = m.cluster_groups[k] as usize..m.cluster_groups[k + 1] as usize;
        let mut sum = 0;
        for g in groups {
            let samples = m.group_samples[g] as usize..m.group_samples[g + 1] as usize;
            let w: u32 = m.samples[samples].iter().map(|s| s.1 as u32).sum();
            assert_eq!(w, m.groups[g].1 as u32);
            sum += w;
        }
        assert_eq!(sum, points);
        let b = &c.bounce[c.bounce_samples[k] as usize..c.bounce_samples[k + 1] as usize];
        assert!((b.iter().map(|s| s.1).sum::<f32>() - 1.0).abs() < 1e-5);
        assert!(b.windows(2).all(|w| w[0].1 >= w[1].1));
    }
    // The block's renderer has clusters of half the size.
    let block_points = m
        .groups
        .iter()
        .filter(|g| g.0 == 1)
        .map(|g| g.1 as usize)
        .sum::<usize>();
    assert!(block_points > 0);
    // The floor under the block is no cluster; every other triangle is one's.
    assert!(
        c.triangle_cluster
            .iter()
            .all(|&k| (k as usize) < input.clusters() || k == super::clusters::NO_CLUSTER)
    );
    assert!(c.triangle_cluster.contains(&super::clusters::NO_CLUSTER));
}

#[test]
fn degenerate_and_not_finite_triangles_add_nothing() {
    let mut m = floor(2.0, 2.0);
    let base = m.positions.len() as u32;
    // A triangle of no area and one with a NaN corner.
    m.positions.extend([
        [0.0, 1.0, 0.0],
        [1.0, 1.0, 0.0],
        [2.0, 1.0, 0.0],
        [f32::NAN, 1.0, 0.0],
    ]);
    m.normals.extend([[0.0, 1.0, 0.0]; 4]);
    m.texels.extend([[0.0, 0.0]; 4]);
    m.triangles.push([base, base + 1, base + 2]);
    m.triangles.push([base, base + 3, base + 1]);
    let c = cluster(&[m.instance(1.0)], 32, 32).unwrap();
    assert_eq!(c.input.clusters(), 4);
    assert!((c.areas.iter().sum::<f32>() - 4.0).abs() < 1e-4);
    assert!(c.input.positions.iter().flatten().all(|v| v.is_finite()));
}

#[test]
fn inputs_that_cannot_be_clustered_fail() {
    let m = floor(1.0, 1.0);
    assert!(cluster(&[], 8, 8).is_err());
    assert!(cluster(&[m.instance(0.0)], 8, 8).is_err());
    assert!(cluster(&[m.instance(f32::NAN)], 8, 8).is_err());
    assert!(cluster(&[m.instance(1.0)], 0, 8).is_err());
    let mut bad = floor(1.0, 1.0);
    bad.triangles.push([0, 1, 9]);
    assert!(cluster(&[bad.instance(1.0)], 8, 8).is_err());
    bad.triangles.pop();
    bad.normals.pop();
    assert!(cluster(&[bad.instance(1.0)], 8, 8).is_err());
    // A surface cut into too many parts fails rather than exhausting memory.
    let huge = floor(4000.0, 4000.0);
    let error = cluster(&[huge.instance(1.0)], 8, 8)
        .err()
        .unwrap()
        .to_string();
    assert!(error.contains("more than"), "{error}");
}

#[test]
fn a_voxels_part_faces_one_half_space() {
    // A curved strip within one voxel (normals 60 degrees apart) is one cluster.
    let mut arc = Mesh::default();
    let (r, h, steps) = (0.9f32, 0.9f32, 6);
    for i in 0..=steps {
        let a = (15.0 + 60.0 * i as f32 / steps as f32).to_radians();
        for y in [0.0, h] {
            arc.positions.push([r * a.cos(), y, r * a.sin()]);
            arc.normals.push([a.cos(), 0.0, a.sin()]);
            arc.texels.push([i as f32, y]);
        }
    }
    for i in 0..steps as u32 {
        let (a, b) = (2 * i, 2 * i + 2);
        arc.triangles.push([a, a + 1, b + 1]);
        arc.triangles.push([a, b + 1, b]);
    }
    let c = cluster(&[arc.instance(1.0)], 16, 16).unwrap();
    assert_eq!(c.input.clusters(), 1);
    // Two faces of a corner at a right angle within one voxel are two.
    let mut corner = Mesh::default();
    corner
        .quad([0.0; 3], [0.0, 0.0, 0.9], [0.9, 0.0, 0.0], [0.0, 0.0])
        .quad([0.0; 3], [0.0, 0.9, 0.0], [0.0, 0.0, 0.9], [10.0, 0.0]);
    let c = cluster(&[corner.instance(1.0)], 32, 32).unwrap();
    assert_eq!(c.input.clusters(), 2);
}

#[test]
fn a_face_on_a_voxel_plane_keeps_its_area() {
    // At a cluster size of 0.2 a shelf at 1.8 lies on a plane of the grid from 0, which the
    // division by the size and the planes' positions round to opposite sides of.
    let mut m = floor(1.0, 1.0);
    m.quad(
        [0.0, 1.8, 0.0],
        [0.0, 0.0, 0.6],
        [0.6, 0.0, 0.0],
        [10.0, 0.0],
    );
    let c = cluster(&[m.instance(0.2)], 32, 32).unwrap();
    assert!(
        (c.areas.iter().sum::<f32>() - 1.36).abs() < 1e-3,
        "{:?}",
        c.areas.iter().sum::<f32>()
    );
    for size in [0.1, 0.3, 0.4, 0.45] {
        let c = cluster(&[m.instance(size)], 32, 32).unwrap();
        assert!((c.areas.iter().sum::<f32>() - 1.36).abs() < 1e-3, "{size}");
    }
    // A face on a plane between two slabs is in one of them, not in both.
    let c = cluster(&[floor(1.0, 1.0).instance(0.25)], 32, 32).unwrap();
    assert_eq!(c.input.clusters(), 16);
}

#[test]
fn renderers_of_other_cluster_sizes_keep_their_own_density() {
    let ground = floor(4.0, 4.0);
    let mut block = Mesh::default();
    block.open_box([1.0, 0.0, 1.0], [2.0, 1.0, 2.0]);
    let c = cluster(&[ground.instance(1.0), block.instance(0.5)], 64, 64).unwrap();
    // The box's faces in clusters of half a unit, each of the precompute's points.
    let m = &c.materials;
    let box_clusters: Vec<usize> = (0..c.input.clusters())
        .filter(|&k| m.groups[m.cluster_groups[k] as usize].0 == 1)
        .collect();
    assert_eq!(box_clusters.len(), 5 * 4);
    for k in box_clusters {
        let n = c.input.cluster_points[k + 1] - c.input.cluster_points[k];
        assert_eq!(n, SAMPLES_PER_CLUSTER as u32);
    }
    // The floor's points: its area less the box's footprint at one cluster's density per unit.
    let floor_points: usize = m
        .groups
        .iter()
        .filter(|g| g.0 == 0)
        .map(|g| g.1 as usize)
        .sum();
    assert!(
        (floor_points as f32 - 15.0 * SAMPLES_PER_CLUSTER).abs() <= 24.0,
        "{floor_points}"
    );
}

#[test]
fn far_and_tilted_surfaces_keep_their_points() {
    // A slope far from the origin: its points' rays must not meet its own triangles.
    let mut m = Mesh::default();
    m.quad(
        [300.0, 200.0, 300.0],
        [0.0, 0.6, 2.0],
        [2.0, 0.3, 0.0],
        [0.0, 0.0],
    );
    let area = {
        let n = super::math::cross([0.0, 0.6, 2.0], [2.0, 0.3, 0.0]);
        super::math::length(n)
    };
    let c = cluster(&[m.instance(0.2)], 32, 32).unwrap();
    assert!(
        (c.areas.iter().sum::<f32>() - area).abs() < 1e-3 * area,
        "{}",
        c.areas.iter().sum::<f32>()
    );
}

#[test]
fn vertices_no_triangle_uses_change_nothing() {
    let m = floor(2.0, 2.0);
    let a = cluster(&[m.instance(1.0)], 32, 32).unwrap();
    let mut n = floor(2.0, 2.0);
    for p in [[-1e9, 5.0, 3.0], [f32::NEG_INFINITY, 0.0, 0.0]] {
        n.positions.push(p);
        n.normals.push([0.0, 1.0, 0.0]);
        n.texels.push([0.0, 0.0]);
    }
    let b = cluster(&[n.instance(1.0)], 32, 32).unwrap();
    assert_eq!(a.input.positions, b.input.positions);
}

#[test]
fn surfaces_facing_geometry_within_the_modelling_tolerance_are_left_out() {
    // A slab 0.5 cm and one 2 cm above a floor: the floor under the first and the first's
    // bottom face each other within the tolerance of 1 cm and have no points; under the
    // second they keep them.
    let ground = floor(4.0, 2.0);
    let slab = |y: f32, x: f32| {
        let mut m = Mesh::default();
        // Its bottom facing down and its top facing up.
        m.quad([x, y, 0.5], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, 20.0])
            .quad(
                [x, y + 0.1, 0.5],
                [0.0, 0.0, 1.0],
                [1.0, 0.0, 0.0],
                [10.0, 20.0],
            );
        m
    };
    let (near, far) = (slab(0.005, 0.5), slab(0.02, 2.5));
    let c = cluster(
        &[ground.instance(1.0), near.instance(1.0), far.instance(1.0)],
        64,
        64,
    )
    .unwrap();
    let inside = |p: &V3, x: f32| p[0] > x + 0.05 && p[0] < x + 0.95 && p[2] > 0.55 && p[2] < 1.45;
    let below = |p: &V3, y: f32| p[1] <= y + 1e-6;
    let near_count = c
        .input
        .positions
        .iter()
        .filter(|p| inside(p, 0.5) && below(p, 0.005))
        .count();
    let far_count = c
        .input
        .positions
        .iter()
        .filter(|p| inside(p, 2.5) && below(p, 0.02))
        .count();
    assert_eq!(near_count, 0);
    assert!(
        far_count as f32 >= 1.5 * SAMPLES_PER_CLUSTER * 0.8,
        "{far_count}"
    );
    // At a tolerance of zero both gaps keep their points.
    let open = [&ground, &near, &far].map(|m| Instance {
        modelling_tolerance: 0.0,
        ..m.instance(1.0)
    });
    let c = cluster(&open, 64, 64).unwrap();
    let near_count = c
        .input
        .positions
        .iter()
        .filter(|p| inside(p, 0.5) && below(p, 0.005))
        .count();
    assert!(
        near_count as f32 >= 1.5 * SAMPLES_PER_CLUSTER * 0.8,
        "{near_count}"
    );
}

#[test]
fn a_dense_mesh_is_not_refused() {
    // 640 000 triangles within four voxels: a part each, far under the limit.
    let mut m = Mesh::default();
    let n = 400u32;
    for z in 0..=n {
        for x in 0..=n {
            m.positions
                .push([2.0 * x as f32 / n as f32, 0.0, 2.0 * z as f32 / n as f32]);
            m.normals.push([0.0, 1.0, 0.0]);
            m.texels.push([0.0, 0.0]);
        }
    }
    for z in 0..n {
        for x in 0..n {
            let a = z * (n + 1) + x;
            m.triangles.push([a, a + n + 1, a + n + 2]);
            m.triangles.push([a, a + n + 2, a + 1]);
        }
    }
    let c = cluster(&[m.instance(1.0)], 32, 32).unwrap();
    assert_eq!(c.input.clusters(), 4);
    assert!((c.areas.iter().sum::<f32>() - 4.0).abs() < 1e-2);
}

#[test]
fn a_mesh_without_normals_faces_its_winding() {
    // A box whose normals are zero stands on a floor: rays meeting it from outside meet its
    // front, so the floor round it keeps its points and the floor under it does not.
    let ground = floor(4.0, 4.0);
    let mut block = Mesh::default();
    block.open_box([1.0, 0.0, 1.0], [2.0, 1.0, 2.0]);
    block.normals.iter_mut().for_each(|n| *n = [0.0; 3]);
    let c = cluster(&[ground.instance(1.0), block.instance(1.0)], 64, 64).unwrap();
    let floor_points = c.input.positions.iter().filter(|p| p[1] == 0.0).count() as f32;
    assert!(
        (floor_points - 15.0 * SAMPLES_PER_CLUSTER).abs() <= 24.0,
        "{floor_points}"
    );
}

#[test]
fn a_dense_tilted_mesh_gathers_into_parts() {
    // A grid of 160 000 triangles turned 30 degrees, of slightly different normals, in a few
    // voxels: each voxel's piece of it is one part, its clusters cover all of it.
    let (full, quarter) = (tilted_grid(200), tilted_grid(100));
    let mut clustering = None;
    // In linear time: four times the triangles in the same voxels take about four times as long
    // (3.4 to 4.9 measured; the gathering of curved parts in quadratic time took 10.5 to 13.3
    // times as long, in debug and release builds alike; the bound lies between the two). Measured
    // as the least CPU time of three clusterings of each (a 32 x 32 lightmap) on one thread,
    // taken in turn, which a loaded machine does not stretch as it does the wall clock, and as a
    // ratio, which does not depend on the machine or the build profile.
    let one_thread = rayon::ThreadPoolBuilder::new()
        .num_threads(1)
        .build()
        .unwrap();
    let (full_time, quarter_time) = one_thread.install(|| {
        unbound_assets::cpu_time::least_cpu_times(
            3,
            || clustering = Some(cluster(&[full.instance(1.0)], 32, 32).unwrap()),
            || drop(cluster(&[quarter.instance(1.0)], 32, 32).unwrap()),
        )
    });
    assert!(clustering.unwrap().input.clusters() >= 2);
    let ratio = full_time.as_secs_f64() / quarter_time.as_secs_f64();
    assert!(
        ratio < 6.5,
        "{full_time:?} for 4 times the triangles of {quarter_time:?}"
    );
}

/// A square grid of `n` x `n` quads 1.5 units wide turned 30 degrees about z, with a gentle bump
/// so that no two normals are alike.
fn tilted_grid(n: u32) -> Mesh {
    let mut m = Mesh::default();
    let (c, s) = (30f32.to_radians().cos(), 30f32.to_radians().sin());
    for z in 0..=n {
        for x in 0..=n {
            let (u, v) = (1.5 * x as f32 / n as f32, 1.5 * z as f32 / n as f32);
            let h = 0.01 * (u * 7.0).sin() * (v * 5.0).cos();
            m.positions.push([u * c, u * s + h, v]);
            m.normals.push(super::math::normalized([-s, c, 0.0]));
            m.texels.push([0.0, 0.0]);
        }
    }
    for z in 0..n {
        for x in 0..n {
            let a = z * (n + 1) + x;
            m.triangles.push([a, a + n + 1, a + n + 2]);
            m.triangles.push([a, a + n + 2, a + 1]);
        }
    }
    m
}

/// The transport of `meshes` (cluster size 1) into an output of `size` x `size` texels whose
/// every texel is its own chart.
fn transport_of(meshes: &[&Mesh], size: u32, budget: usize) -> crate::data::Transport {
    use super::transport::{DEFAULT_SETTINGS, Settings, transport};
    let instances: Vec<Instance> = meshes.iter().map(|m| m.instance(1.0)).collect();
    let c = cluster(&instances, size, size).unwrap();
    let mask: Vec<u32> = (0..size * size).collect();
    let settings = Settings {
        budget,
        ..DEFAULT_SETTINGS
    };
    transport(&instances, &scene(&c), 0, size, size, &mask, settings).unwrap()
}

/// Per texel: its weights by reference (dependency, index), decoded.
fn texel_weights(
    t: &crate::data::Transport,
) -> std::collections::HashMap<(u16, u16), Vec<((u16, u32), f32)>> {
    let mut out: std::collections::HashMap<(u16, u16), Vec<((u16, u32), f32)>> = Default::default();
    for s in &t.segments {
        let n = s.references.len();
        for (k, &texel) in s.texels.iter().enumerate() {
            let list = out.entry(texel).or_default();
            for (r, &reference) in s.references.iter().enumerate() {
                let w =
                    s.reference_weights[r] as f32 * s.weights[k * n + r] as f32 / (65535.0 * 255.0);
                if w > 0.0 {
                    list.push((reference, w));
                }
            }
        }
    }
    out
}

#[test]
fn a_texel_under_the_open_sky_sees_the_environment_by_its_cosine() {
    // A floor alone: every texel takes all of its light from the environment, 0.554 through
    // the cube face it faces and 0.111 through each of the four beside it (as the Unity
    // 6000.0.71f1 Editor's transport of an outward face of tests/projects/realtimegi `Room`).
    let m = floor(1.0, 1.0);
    let t = transport_of(&[&m], 8, 1000);
    assert_eq!(t.dependencies[0], crate::data::ENVIRONMENT_ID);
    let weights = texel_weights(&t);
    assert!(!weights.is_empty());
    for list in weights.values() {
        let mut faces = [0f32; 6];
        for &((dep, index), w) in list {
            assert_eq!(dep, 0, "a cluster reference under the open sky");
            assert!(index < 384, "{index}");
            faces[index as usize / 64] += w;
        }
        assert!((faces.iter().sum::<f32>() - 1.0).abs() < 0.01, "{faces:?}");
        assert!(
            (faces[2] - 0.554).abs() < 0.006 && faces[3] == 0.0,
            "{faces:?}"
        );
        for f in [0, 1, 4, 5] {
            assert!((faces[f] - 0.111).abs() < 0.004, "{faces:?}");
        }
    }
}

#[test]
fn a_texel_facing_a_near_surface_takes_its_light_from_its_clusters() {
    // Two quads 5 cm apart facing each other: most of a texel's light is the other's, but at
    // the edges, where rays leave between them.
    let mut m = floor(1.0, 1.0);
    m.quad(
        [0.0, 0.05, 0.0],
        [1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0],
        [0.0, 10.0],
    );
    let t = transport_of(&[&m], 32, 1000);
    let weights = texel_weights(&t);
    assert!(weights.len() >= 2 * 64);
    for (texel, list) in &weights {
        let clusters: f32 = list.iter().filter(|r| r.0.0 == 1).map(|r| r.1).sum();
        let all: f32 = list.iter().map(|r| r.1).sum();
        assert!((all - 1.0).abs() < 0.01, "{texel:?}: {all}");
        // The floor's texels run 8 a unit from (0, 0), the quad's from (0, 10): those more
        // than a quarter from the edges.
        let inner = |v: u16| (2..6).contains(&v);
        if inner(texel.0) && (inner(texel.1) || inner(texel.1.wrapping_sub(10))) {
            assert!(clusters > 0.9, "{texel:?}: {clusters} of {all}");
        }
    }
}

#[test]
fn the_budget_bounds_a_texels_references() {
    // A floor under a lid of many small clusters: the references of each texel fit the budget,
    // each standing for the light of what it joins, and a source of light (the system's
    // clusters, a face of the environment) is kept whole or left out whole.
    let ground = floor(8.0, 8.0);
    let mut lid = Mesh::default();
    lid.quad(
        [0.0, 2.0, 0.0],
        [8.0, 0.0, 0.0],
        [0.0, 0.0, 8.0],
        [0.0, 40.0],
    );
    let unlimited = texel_weights(&transport_of(&[&ground, &lid], 64, 100_000));
    let limited = texel_weights(&transport_of(&[&ground, &lid], 64, 16));
    assert!(unlimited.values().any(|l| l.len() > 32));
    // Per source: the system's clusters, and each face of the environment.
    let per_source = |list: &[((u16, u32), f32)]| {
        let mut out = [0f32; 7];
        for &((dep, index), w) in list {
            if dep == 0 {
                let (size, start) = crate::environment::level_of(index as usize).unwrap();
                out[1 + (index as usize - start) / (size * size)] += w;
            } else {
                out[0] += w;
            }
        }
        out
    };
    let mut left_out = 0usize;
    for (texel, list) in &limited {
        assert!(list.len() <= 16, "{texel:?}: {}", list.len());
        let (kept, all) = (per_source(list), per_source(&unlimited[texel]));
        // The weights are quantized per segment of four texels: within 0.01 of their sum.
        for (k, a) in kept.iter().zip(&all) {
            assert!(
                *k < 0.01 || (k - a).abs() < 0.01,
                "{texel:?}: {kept:?} of {all:?}"
            );
            left_out += (*k < 0.01 && *a >= 0.01) as usize;
        }
        // The lid and floor, of most of the light, are kept.
        assert!(
            (kept[0] - all[0]).abs() < 0.01,
            "{texel:?}: {kept:?} of {all:?}"
        );
    }
    // Measured: 49 of the texels' environment faces left out (each seen at a grazing angle),
    // of the 128 texels' 768.
    assert!(
        left_out > 0 && left_out < limited.len() * 6 / 4,
        "{left_out}"
    );
}

#[test]
fn a_texel_inside_other_geometry_takes_a_neighbours_light() {
    // The floor under a box: the texels whose footprint the box covers take the light of the
    // nearest texel of their chart that is not covered, rather than none.
    let ground = floor(4.0, 4.0);
    let mut block = Mesh::default();
    block.open_box([1.0, 0.0, 1.0], [3.0, 1.0, 3.0]);
    let instances = [ground.instance(1.0), block.instance(1.0)];
    let c = cluster(&instances, 64, 64).unwrap();
    // One chart for the floor's texels (0..8 x 0..8 at 2 texels a unit), one for the rest.
    let mask: Vec<u32> = (0..64 * 64)
        .map(|i| (i % 64 >= 8 || i / 64 >= 8) as u32)
        .collect();
    let t = super::transport::transport(
        &instances,
        &scene(&c),
        0,
        64,
        64,
        &mask,
        super::transport::DEFAULT_SETTINGS,
    )
    .unwrap();
    let w = texel_weights(&t);
    // The floor's texels run 2 a unit here (its quad's 8 texels over 4 units): those under the
    // box (2..6 on either axis) still receive.
    for (texel, list) in &w {
        if texel.0 < 8 && texel.1 < 8 {
            assert!(list.iter().map(|r| r.1).sum::<f32>() > 0.5, "{texel:?}");
        }
    }
}

#[test]
fn transports_that_cannot_be_made_fail() {
    use super::transport::{DEFAULT_SETTINGS, Settings, transport};
    let m = floor(1.0, 1.0);
    let instances = [m.instance(1.0)];
    let c = cluster(&instances, 8, 8).unwrap();
    let mask: Vec<u32> = (0..64).collect();
    assert!(
        transport(
            &instances,
            &scene(&c),
            0,
            8,
            8,
            &mask[..63],
            DEFAULT_SETTINGS
        )
        .is_err()
    );
    // Two systems of one id, or of the environment's, make no scene.
    assert!(super::scene::Scene::new(vec![&c, &c], vec![[7; 16], [7; 16]]).is_err());
    assert!(super::scene::Scene::new(vec![&c], vec![crate::data::ENVIRONMENT_ID]).is_err());
    // A system the scene does not have.
    assert!(transport(&instances, &scene(&c), 1, 8, 8, &mask, DEFAULT_SETTINGS).is_err());
    for settings in [
        Settings {
            rays: 0,
            ..DEFAULT_SETTINGS
        },
        Settings {
            budget: 0,
            ..DEFAULT_SETTINGS
        },
    ] {
        assert!(transport(&instances, &scene(&c), 0, 8, 8, &mask, settings).is_err());
    }
}

#[test]
fn a_sliver_texel_takes_its_light_at_its_centre() {
    // A triangle thinner than a quarter texel: no position of the texel's grid lies on it, its
    // centre does.
    let mut m = Mesh::default();
    m.positions
        .extend([[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 0.05]]);
    m.normals.extend([[0.0, 1.0, 0.0]; 3]);
    m.texels.extend([[0.3, 0.45], [0.8, 0.45], [0.3, 0.6]]);
    m.triangles.push([0, 2, 1]);
    let w = texel_weights(&transport_of(&[&m], 4, 1000));
    let list = &w[&(0, 0)];
    assert!(
        (list.iter().map(|r| r.1).sum::<f32>() - 1.0).abs() < 0.01,
        "{list:?}"
    );
}

#[test]
fn an_odd_output_solves_its_directionality_on_whole_blocks() {
    // A 9 x 9 output: the last column and row have no block of 2x2; the solver's directionality
    // takes the others.
    let m = floor(1.0, 1.0);
    let instances = [m.instance(1.0)];
    let c = cluster(&instances, 9, 9).unwrap();
    let mask = vec![0u32; 81];
    let t = super::transport::transport(
        &instances,
        &scene(&c),
        0,
        9,
        9,
        &mask,
        super::transport::DEFAULT_SETTINGS,
    )
    .unwrap();
    for s in &t.segments {
        let whole = s.texels.iter().all(|&(x, y)| x < 8 && y < 8);
        assert_eq!(s.block_normals.len(), whole as usize, "{:?}", s.texels);
    }
    let system = crate::data::System {
        hash: [7; 16],
        input_hash: [7; 16],
        first_renderer: 0,
        renderer_count: 1,
        atlas: 0,
        atlas_offset: (0, 0),
        input: c.input,
        transport: t,
        materials: c.materials,
        chart_mask: mask,
        visibility: Err("none".into()),
    };
    let mut solver = crate::solver::SystemSolver::new(std::sync::Arc::new(system)).unwrap();
    solver.set_directional(true).unwrap();
    solver
        .set_environment(&vec![[0.5; 3]; crate::data::ENVIRONMENT_VALUES])
        .unwrap();
    for _ in 0..3 {
        solver.update();
    }
    let d = solver.directionality().unwrap();
    // A floor under a uniform sky: in every whole block's texels the light comes from straight
    // up (world +y: green high, red and blue near the middle), its mean direction over the
    // cosine-weighted hemisphere two thirds long.
    for y in 0..8 {
        for x in 0..8 {
            let t = d[y * 9 + x];
            assert!(
                t[1] > 200 && (t[0] as i32 - 128).abs() < 16 && (t[2] as i32 - 128).abs() < 16,
                "{t:?}"
            );
        }
    }
}

#[test]
fn a_cluster_sees_the_sky_above_its_horizon() {
    use crate::visibility::{ring_direction, ring_layout};
    // A floor under the open sky, and the same under a lid.
    let open = floor(2.0, 2.0);
    let mut lid = Mesh::default();
    lid.quad(
        [-50.0, 1.0, -50.0],
        [100.0, 0.0, 0.0],
        [0.0, 0.0, 100.0],
        [0.0, 0.0],
    );
    for (meshes, covered) in [(vec![&open], false), (vec![&open, &lid], true)] {
        let instances: Vec<Instance> = meshes.iter().map(|m| m.instance(1.0)).collect();
        let c = cluster(&instances, 32, 32).unwrap();
        let v = super::visibility::visibility(&c.input, &scene(&c)).unwrap();
        let rings = ring_layout(super::visibility::RINGS);
        // The floor's clusters only (the lid's face down).
        let floor_clusters: Vec<usize> = (0..c.input.clusters())
            .filter(|&k| c.input.positions[c.input.cluster_points[k] as usize][1] == 0.0)
            .collect();
        assert_eq!(floor_clusters.len(), 4);
        for (r, &(first, n)) in rings.iter().enumerate() {
            let d = ring_direction(super::visibility::RINGS, r, 0, n);
            let values = v.values(first as usize, c.input.clusters()).unwrap();
            for &k in &floor_clusters {
                // Above the horizon all of it sees the sky, but under the lid; at the horizon
                // and a little behind it (along the surface, between floor and lid) too;
                // farther behind none.
                let expected = if d[1] <= -0.25 || (covered && d[1] > 0.01) {
                    0
                } else {
                    3
                };
                assert_eq!(values[k], expected, "ring {r} ({d:?}), covered {covered}");
            }
        }
    }
}

#[test]
fn a_probe_above_a_floor_takes_half_its_light_from_it() {
    use super::probes::DEFAULT_PROBE_RAYS;
    // A probe above a wide floor: the sky above gives band 0 a half and the up coefficient (y) a
    // half per unit of its value, the floor below a half and minus a half (a uniform unit
    // radiance all round gives band 0 one).
    let m = floor(400.0, 400.0);
    let instances = [m.instance(40.0)];
    let c = cluster(&instances, 64, 64).unwrap();
    let set = super::probes::probe_set(
        &[[200.0, 1.0, 200.0]],
        &scene(&c),
        [8; 16],
        DEFAULT_PROBE_RAYS,
        1000,
    )
    .unwrap();
    let p = &set.probes[0];
    let (mut sky, mut ground) = ([0f32; 9], [0f32; 9]);
    for (&(dep, _), w) in p.references.iter().zip(&p.weights) {
        let sum = if dep == 0 { &mut sky } else { &mut ground };
        for k in 0..9 {
            sum[k] += w[k];
        }
    }
    for (sum, sign) in [(sky, 1.0), (ground, -1.0)] {
        assert!(
            (sum[0] - 0.5).abs() < 0.01 && (sum[1] - 0.5 * sign).abs() < 0.01,
            "{sum:?}"
        );
        // Nothing along x or z.
        assert!(sum[2].abs() < 0.01 && sum[3].abs() < 0.01, "{sum:?}");
    }
    // With a budget of 8 its references are joined to at most eight, each standing for the light
    // of what it joins: all of the floor's, and each face of the sky kept whole or left out
    // whole (a tree's root is left out where that changes the light least), the face above
    // kept.
    let unlimited = p.clone();
    let set = super::probes::probe_set(
        &[[200.0, 1.0, 200.0]],
        &scene(&c),
        [8; 16],
        DEFAULT_PROBE_RAYS,
        8,
    )
    .unwrap();
    let kept = &set.probes[0];
    assert!(kept.references.len() <= 8, "{:?}", kept.references);
    let per_source = |p: &crate::data::Probe| {
        let (mut floor, mut faces) = (0f32, [0f32; 6]);
        for (&(dep, index), w) in p.references.iter().zip(&p.weights) {
            if dep == 0 {
                let (size, start) = crate::environment::level_of(index as usize).unwrap();
                faces[(index as usize - start) / (size * size)] += w[0];
            } else {
                floor += w[0];
            }
        }
        (floor, faces)
    };
    let ((floor, faces), (all_floor, all_faces)) = (per_source(kept), per_source(&unlimited));
    assert!((floor - all_floor).abs() < 1e-3, "{floor} {all_floor}");
    for (f, (&k, &a)) in faces.iter().zip(&all_faces).enumerate() {
        assert!(k == 0.0 || (k - a).abs() < 1e-3, "face {f}: {k} of {a}");
    }
    // +y: the face of the sky above.
    assert!(
        (faces[2] - all_faces[2]).abs() < 1e-3 && faces[2] > 0.1,
        "{faces:?}"
    );
    // Down to one reference: the tree of most light, the floor's root.
    let set = super::probes::probe_set(
        &[[200.0, 1.0, 200.0]],
        &scene(&c),
        [8; 16],
        DEFAULT_PROBE_RAYS,
        1,
    )
    .unwrap();
    let one = &set.probes[0];
    assert_eq!(one.references.len(), 1, "{:?}", one.references);
    assert!(
        one.references[0].0 == 1 && (one.weights[0][0] - 0.5).abs() < 0.01,
        "{:?}",
        one.weights
    );
    assert!(super::probes::probe_set(&[[0.0; 3]], &scene(&c), [8; 16], 0, 4).is_err());
    // Under the floor its rays up meet the floor's back and take nothing; those down leave the
    // scene.
    let set = super::probes::probe_set(
        &[[200.0, -1.0, 200.0]],
        &scene(&c),
        [8; 16],
        DEFAULT_PROBE_RAYS,
        1000,
    )
    .unwrap();
    let p = &set.probes[0];
    assert!(
        p.references.iter().all(|&(dep, _)| dep == 0),
        "{:?}",
        p.references
    );
    let band = |k: usize| p.weights.iter().map(|w| w[k]).sum::<f32>();
    assert!((band(0) - 0.5).abs() < 0.01 && (band(1) + 0.5).abs() < 0.01);
}

/// Realtime lightmap UVs of `w` x `h` texels, one chart of all their blocks.
fn uv_space(w: u32, h: u32) -> crate::realtime_uv::Output {
    crate::realtime_uv::Output {
        width: w,
        height: h,
        uvs: Vec::new(),
        charts: vec![crate::realtime_uv::PlacedChart {
            rect: [0, 0, w, h],
            blocks: vec![true; (w / 2 * (h / 2)) as usize],
        }],
    }
}

#[test]
fn a_system_packs_its_instances_and_rounds_its_width() {
    use super::systems::{chart_mask, pack_system};
    // One instance of 6 x 4 texels: a system 8 texels wide (whole multiples of 4), its texels
    // beyond the instance no chart's.
    let one = uv_space(6, 4);
    let layout = pack_system(&[&one], LINUX_SORT).unwrap();
    assert_eq!(
        (layout.width, layout.height, &layout.origins[..]),
        (8, 4, &[[0, 0]][..])
    );
    let mask = chart_mask(&layout, &[&one]);
    assert_eq!(mask.iter().filter(|&&c| c == 0).count(), 24);
    assert_eq!(mask[6], crate::data::NO_CHART);
    // The larger instance first, whatever the order; their charts numbered in the system's
    // order.
    let small = uv_space(2, 2);
    let layout = pack_system(&[&small, &one], LINUX_SORT).unwrap();
    assert_eq!(layout.origins[1], [0, 0]);
    let mask = chart_mask(&layout, &[&small, &one]);
    let at = |o: [u32; 2]| mask[(o[1] * layout.width + o[0]) as usize];
    assert_eq!((at(layout.origins[0]), at(layout.origins[1])), (0, 1));
    // A ring's hole takes another instance's charts.
    let ring = crate::realtime_uv::Output {
        width: 6,
        height: 6,
        uvs: Vec::new(),
        charts: vec![crate::realtime_uv::PlacedChart {
            rect: [0, 0, 6, 6],
            blocks: (0..9).map(|b| b != 4).collect(),
        }],
    };
    let layout = pack_system(&[&ring, &small], LINUX_SORT).unwrap();
    assert_eq!((layout.width, layout.height), (8, 6));
    assert_eq!(layout.origins, vec![[0, 0], [2, 2]]);
    // Instances that do not fit the largest output fail.
    let big = uv_space(400, 400);
    assert!(pack_system(&[&big, &big], LINUX_SORT).is_err());
    assert!(pack_system(&[], LINUX_SORT).is_err());
}

#[test]
fn systems_split_by_place_until_each_holds_its_budget() {
    use super::systems::{MAX_SYSTEM_TEXELS, Member, scene_systems};
    let fits = |_: &[usize]| true;
    let at = |x: f32, z: f32, texels: u32| {
        Member::new(
            [x, 0.0, z],
            [x + 1.0, 0.1, z + 1.0],
            &uv_space(texels, texels),
        )
    };
    // Four floors of 40 x 40 texels in a row along x (1600 each, 6400 in all) split in the
    // middle of the row, then fit: two systems.
    let row: Vec<Member> = (0..4).map(|i| at(i as f32 * 10.0, 0.0, 40)).collect();
    let systems = scene_systems(&row, &[0; 4], fits);
    assert_eq!(systems, vec![vec![0, 1], vec![2, 3]]);
    // Eight: each half is split again, the last one made first (Unbound's order: the Editor's
    // order of a group's parts is not measured).
    let long: Vec<Member> = (0..8).map(|i| at(i as f32 * 10.0, 0.0, 40)).collect();
    assert_eq!(
        scene_systems(&long, &[0; 8], fits),
        vec![vec![4, 5], vec![6, 7], vec![0, 1], vec![2, 3]]
    );
    // Within the budget: one system, in order.
    let few: Vec<Member> = (0..4).map(|i| at(i as f32 * 10.0, 0.0, 30)).collect();
    assert!(few.iter().map(|m| m.texels).sum::<u64>() <= MAX_SYSTEM_TEXELS);
    assert_eq!(scene_systems(&few, &[0; 4], fits), vec![vec![0, 1, 2, 3]]);
    // Along z when z is the longest axis; an axis less than half as long is not tried.
    let column: Vec<Member> = (0..4).map(|i| at(0.0, i as f32 * 10.0, 40)).collect();
    assert_eq!(
        scene_systems(&column, &[0; 4], fits),
        vec![vec![0, 1], vec![2, 3]]
    );
    // An axis is tried only when more than half as long as the longest: z splits these four
    // evenly, x does not; with z exactly half of x (15.5 of 31) the split is along x.
    let square = |z_far: f32| {
        let corner = |x: f32, z: f32, texels: u32| {
            Member::new(
                [x, 0.0, z],
                [x + 1.0, 0.1, z + 1.0],
                &uv_space(texels, texels),
            )
        };
        vec![
            corner(0.0, 0.0, 44),
            corner(0.0, z_far, 44),
            corner(30.0, 0.0, 20),
            corner(30.0, z_far, 20),
        ]
    };
    assert_eq!(
        scene_systems(&square(14.5), &[0; 4], fits),
        vec![vec![0, 1], vec![2, 3]]
    );
    assert_eq!(
        scene_systems(&square(14.6), &[0; 4], fits),
        vec![vec![0, 2], vec![1, 3]]
    );
    // All in one place: halves by their order.
    let heap: Vec<Member> = (0..4).map(|_| at(0.0, 0.0, 40)).collect();
    assert_eq!(
        scene_systems(&heap, &[0; 4], fits),
        vec![vec![0, 1], vec![2, 3]]
    );
    // One instance over the budget is a system of its own.
    let huge = [at(0.0, 0.0, 80)];
    assert_eq!(scene_systems(&huge, &[0], fits), vec![vec![0]]);
    // Instances that do not fit one system's output split even within the budget.
    let packs = |group: &[usize]| group.len() < 3;
    assert_eq!(
        scene_systems(&few, &[0; 4], packs),
        vec![vec![0, 1], vec![2, 3]]
    );
    // Keys (Lightmap Parameters and System Tag) part them first, in the order they appear.
    assert_eq!(
        scene_systems(&few, &['b', 'a', 'b', 'a'], fits),
        vec![vec![0, 2], vec![1, 3]]
    );
}

#[test]
fn atlases_take_the_largest_systems_first_and_shrink_the_last() {
    use super::systems::pack_atlases;
    // One system: the last atlas halved while it holds it (52 x 52 in 64).
    let one = pack_atlases(&[[52, 52]]).unwrap();
    assert_eq!((one.sizes, one.placements), (vec![64], vec![(0, [0, 0])]));
    // The two of RoomSystems: the taller row first, the other above it.
    let two = pack_atlases(&[[36, 52], [32, 36]]).unwrap();
    assert_eq!(two.sizes, vec![128]);
    assert_eq!(two.placements, vec![(0, [0, 0]), (0, [0, 52])]);
    // 800 x 800 leaves no room for 300 x 300: a second atlas, which shrinks to 512; a smaller
    // one after it goes beside the first.
    let three = pack_atlases(&[[200, 100], [300, 300], [800, 800]]).unwrap();
    assert_eq!(three.sizes, vec![1024, 512]);
    assert_eq!(
        three.placements,
        vec![(0, [800, 0]), (1, [0, 0]), (0, [0, 0])]
    );
    assert!(pack_atlases(&[[1025, 4]]).is_err());
    assert_eq!(pack_atlases(&[]).unwrap().sizes, Vec::<u32>::new());
}

#[test]
fn a_bake_leaves_out_the_renderers_it_cannot_take() {
    use super::bake::{BakeRenderer, bake};
    use super::transport::DEFAULT_SETTINGS;
    let ground = floor(4.0, 4.0);
    let uvs = |m: &Mesh| crate::realtime_uv::Output {
        width: 8,
        height: 8,
        uvs: m.texels.iter().map(|t| [t[0] / 8.0, t[1] / 8.0]).collect(),
        charts: vec![crate::realtime_uv::PlacedChart {
            rect: [0, 0, 8, 8],
            blocks: vec![true; 16],
        }],
    };
    let out = uvs(&ground);
    let renderer = |id: i64, triangles: &'static [[u32; 3]]| BakeRenderer {
        id: (id, 0),
        positions: &ground.positions,
        normals: &ground.normals,
        triangles,
        uvs: &out,
        bounds: ([0.0; 3], [4.0, 0.0, 4.0]),
        cluster_size: 1.0,
        modelling_tolerance: TOLERANCE,
        group: 0,
        settings: DEFAULT_SETTINGS,
    };
    let good = renderer(1, &[[0, 1, 2], [0, 2, 3]]);
    let past = renderer(2, &[[0, 1, 7]]);
    let mut sized = renderer(3, &[[0, 1, 2]]);
    sized.cluster_size = 0.0;
    let mut quality = renderer(4, &[[0, 1, 2]]);
    quality.settings.rays = 0;
    let mut budget = renderer(5, &[[0, 1, 2]]);
    budget.settings.budget = 0;
    let mut tolerance = renderer(6, &[[0, 1, 2]]);
    tolerance.modelling_tolerance = -1.0;
    let mut endless = renderer(7, &[[0, 1, 2]]);
    endless.cluster_size = f32::INFINITY;
    let baked = bake(
        &[good, past, sized, quality, budget, tolerance, endless],
        &[],
    )
    .unwrap();
    assert_eq!(baked.data.renderers, vec![(1, 0)]);
    let ids: Vec<i64> = baked.refused.iter().map(|r| r.0.0).collect();
    assert_eq!(ids, vec![2, 3, 4, 5, 6, 7]);
    // When none is left the error names every refusal.
    let error = bake(&[renderer(5, &[])], &[]).err().unwrap().to_string();
    assert!(error.contains("renderer 5: no triangles"), "{error}");
}

#[test]
fn adaptive_pushoff_clamps_front_faces_and_pushes_through_thin_backfaces() {
    use super::geometry::Bvh;
    use super::transport::calculate_pushoff;
    // A ceiling at y = 0.08 facing down (front face to a ray going +y) and a thin back-facing
    // plate at y = 0.12 (back face to a ray going +y).
    let quad = |y: f32, flip: bool| {
        let a = [-1.0, y, -1.0];
        let b = [1.0, y, -1.0];
        let c = [1.0, y, 1.0];
        let d = [-1.0, y, 1.0];
        if flip {
            (vec![[a, b, c], [a, c, d]], vec![[0.0, 1.0, 0.0]; 2])
        } else {
            (vec![[a, c, b], [a, d, c]], vec![[0.0, -1.0, 0.0]; 2])
        }
    };
    let (empty_t, empty_n) = (Vec::new(), Vec::new());
    let empty = Bvh::new(empty_t, empty_n);
    // Open space keeps the desired pushoff.
    assert!(
        (calculate_pushoff(&empty, [0.0; 3], [0.0, 1.0, 0.0], 0.05, 1e-4, 1e-4, 0.25) - 0.05).abs()
            < 1e-6
    );
    // A nearby front face at y = 0.06 clamps pushoff to half the total distance (0.03).
    let (ft, fn_) = quad(0.06, false);
    let front_bvh = Bvh::new(ft, fn_);
    let p_front = calculate_pushoff(
        &front_bvh,
        [0.0; 3],
        [0.0, 1.0, 0.0],
        0.05,
        1e-4,
        1e-4,
        0.25,
    );
    assert!((p_front - 0.03).abs() < 1e-5, "{p_front}");
    // A very close front face still clamps at `floor_push` so the origin never falls back onto p.
    let (ft_tiny, fn_tiny) = quad(0.00015, false);
    let tiny_bvh = Bvh::new(ft_tiny, fn_tiny);
    let p_floor = calculate_pushoff(&tiny_bvh, [0.0; 3], [0.0, 1.0, 0.0], 0.05, 1e-4, 1e-3, 0.25);
    assert!((p_floor - 1e-3).abs() < 1e-6, "{p_floor}");
    // A nearby back face at y = 0.12 within backface_dist (0.12 < 0.25) pushes past it by
    // `dist + desired_push` = 0.12 + 0.05 = 0.17 even when `0.5 * min_push` is large (0.04).
    let (bt, bn) = quad(0.12, true);
    let back_bvh = Bvh::new(bt, bn);
    let p_thin = calculate_pushoff(&back_bvh, [0.0; 3], [0.0, 1.0, 0.0], 0.05, 0.08, 1e-4, 0.25);
    assert!((p_thin - 0.17).abs() < 1e-5, "{p_thin}");
    // Control: a back face beyond backface_dist (0.30 >= 0.25) is not pushed through.
    let (ft2, fn2) = quad(0.30, true);
    let thick_bvh = Bvh::new(ft2, fn2);
    let p_thick = calculate_pushoff(
        &thick_bvh,
        [0.0; 3],
        [0.0, 1.0, 0.0],
        0.05,
        1e-4,
        1e-4,
        0.25,
    );
    assert!((p_thick - 0.05).abs() < 1e-6, "{p_thick}");
}

#[test]
fn origin_validity_and_connected_components_filter_hidden_and_split_origins() {
    use super::geometry::Bvh;
    use super::transport::{
        PushedOrigin, largest_connected_origins, origin_valid, validity_sphere,
    };
    // A closed box [0, 2]^3 with outward normals.
    let mut m = Mesh::default();
    m.open_box([0.0, 0.0, 0.0], [2.0, 2.0, 2.0]);
    m.quad(
        [0.0, 0.0, 0.0],
        [2.0, 0.0, 0.0],
        [0.0, 0.0, 2.0],
        [0.0, 0.0],
    );
    let tris: Vec<[V3; 3]> = m
        .triangles
        .iter()
        .map(|t| t.map(|i| m.positions[i as usize]))
        .collect();
    let facing: Vec<V3> = m
        .triangles
        .iter()
        .map(|t| m.normals[t[0] as usize])
        .collect();
    let bvh = Bvh::new(tris, facing);
    let dirs = validity_sphere(32);
    // Inside the closed box: every ray hits a back face -> invalid.
    assert!(!origin_valid(
        &bvh,
        &dirs,
        [1.0, 1.0, 1.0],
        [0.0, 1.0, 0.0],
        0.01,
        0.005,
        0.01
    ));
    // Outside in open air -> valid.
    assert!(origin_valid(
        &bvh,
        &dirs,
        [1.0, 2.1, 1.0],
        [0.0, 1.0, 0.0],
        0.01,
        0.005,
        0.01
    ));
    // Facing into a wall closer than min_dist (0.005 < 0.02) -> invalid.
    assert!(!origin_valid(
        &bvh,
        &dirs,
        [2.005, 1.0, 1.0],
        [-1.0, 0.0, 0.0],
        0.02,
        0.0025,
        0.01
    ));
    // Control: grazing wall behind `start` (within `backup`) rejects the origin even when the
    // forward ray escapes to the open sky (no distant surface along `dir`).
    let grazing_wall = Bvh::new(
        vec![
            [[-1.0, 0.0, -1.0], [1.0, 0.0, -1.0], [1.0, 0.0, 1.0]],
            [[-1.0, 0.0, -1.0], [1.0, 0.0, 1.0], [-1.0, 0.0, 1.0]],
        ],
        vec![[0.0, 1.0, 0.0]; 2],
    );
    assert!(!origin_valid(
        &grazing_wall,
        &dirs,
        [0.0, 0.003, 0.0],
        [0.0, 1.0, 0.0],
        0.01,
        0.005,
        0.01
    ));
    assert!(origin_valid(
        &grazing_wall,
        &dirs,
        [0.0, 0.05, 0.0],
        [0.0, 1.0, 0.0],
        0.01,
        0.005,
        0.01
    ));

    // A dividing wall at x = 0 separates 3 origins on +x from 1 origin on -x.
    let wall = Bvh::new(
        vec![
            [[0.0, -2.0, -2.0], [0.0, 2.0, -2.0], [0.0, 2.0, 2.0]],
            [[0.0, -2.0, -2.0], [0.0, 2.0, 2.0], [0.0, -2.0, 2.0]],
        ],
        vec![[1.0, 0.0, 0.0]; 2],
    );
    let origins = vec![
        PushedOrigin {
            start: [-0.2, 0.0, 0.0],
            n: [0.0, 1.0, 0.0],
        },
        PushedOrigin {
            start: [0.2, 0.0, 0.0],
            n: [0.0, 1.0, 0.0],
        },
        PushedOrigin {
            start: [0.3, 0.0, 0.1],
            n: [0.0, 1.0, 0.0],
        },
        PushedOrigin {
            start: [0.4, 0.0, -0.1],
            n: [0.0, 1.0, 0.0],
        },
    ];
    let kept = largest_connected_origins(&wall, origins);
    assert_eq!(kept.len(), 3);
    assert!(kept.iter().all(|o| o.start[0] > 0.0));
}

#[test]
fn same_chart_extrapolation_fills_hidden_texels_without_crossing_charts() {
    use super::clusters::cluster;
    use super::scene::Scene;
    use super::transport::{DEFAULT_SETTINGS, transport};
    // A 4x4 floor (chart 0) with a box covering its centre, and a separate enclosed chart 1
    // right next to it in the chart mask: chart 0's hidden texels fill from chart 0's open
    // texels, while chart 1 (completely enclosed) stays empty instead of stealing from chart 0.
    let ground = floor(4.0, 4.0);
    let mut block = Mesh::default();
    block.open_box([1.0, 0.0, 1.0], [2.0, 1.0, 2.0]);
    let instances = [ground.instance(1.0), block.instance(1.0)];
    let clustering = cluster(&instances, 64, 64).unwrap();
    let scene = Scene::new(vec![&clustering], vec![[9; 16]]).unwrap();
    let mut mask = vec![crate::data::NO_CHART; 64 * 64];
    for y in 0..8 {
        for x in 0..8 {
            mask[y * 64 + x] = 0;
        }
    }
    let t = transport(&instances, &scene, 0, 64, 64, &mask, DEFAULT_SETTINGS).unwrap();
    // Every texel of the 8x8 floor chart receives transport weights summing to ~1, including
    // texels under the box (extrapolated from open neighbours in chart 0).
    let mut covered = 0usize;
    for seg in &t.segments {
        let n = seg.references.len();
        for (k, &(x, y)) in seg.texels.iter().enumerate() {
            if x < 8 && y < 8 {
                let sum: f32 = (0..n)
                    .map(|r| {
                        seg.reference_weights[r] as f32
                            * seg.weights[k * n + r] as f32
                            * seg.weight_scale()
                    })
                    .sum();
                assert!(sum > 0.9, "floor texel ({x},{y}) weight sum {sum}");
                covered += 1;
            }
        }
    }
    assert_eq!(covered, 64);
    // Control: assign the hidden texel (3,3) to a distinct chart id (99) — it must not borrow
    // from chart 0's neighbours.
    let mut split_mask = mask.clone();
    split_mask[3 * 64 + 3] = 99;
    let t_split = transport(&instances, &scene, 0, 64, 64, &split_mask, DEFAULT_SETTINGS).unwrap();
    let sum_33: f32 = t_split
        .segments
        .iter()
        .flat_map(|seg| {
            let n = seg.references.len();
            seg.texels
                .iter()
                .enumerate()
                .filter_map(move |(k, &(x, y))| {
                    (x == 3 && y == 3).then(|| {
                        (0..n)
                            .map(|r| {
                                seg.reference_weights[r] as f32
                                    * seg.weights[k * n + r] as f32
                                    * seg.weight_scale()
                            })
                            .sum::<f32>()
                    })
                })
        })
        .sum();
    assert!(
        sum_33 < 0.01,
        "isolated hidden chart texel should not borrow across charts: {sum_33}"
    );
}

#[test]
fn large_modelling_tolerance_keeps_open_interior_texels_valid() {
    use super::clusters::cluster;
    use super::scene::Scene;
    use super::transport::{DEFAULT_SETTINGS, transport};
    // A 4x4 floor with a downward-facing ceiling 4 m above it and `modelling_tolerance = 0.25`
    // (> 0.2): open interior floor texels must remain valid (not self-intersect via grazing
    // backup), while a floor covered by a ceiling 0.05 m above it (inside `min_dist = 0.25 *
    // system_scale`) is still rejected as hidden.
    let count_lit = |ceiling_y: f32| -> usize {
        let ground = floor(4.0, 4.0);
        let mut ceiling = Mesh::default();
        // Normal u x v = [4,0,0] x [0,0,4] = [0,-16,0], facing down toward the floor.
        ceiling.quad(
            [0.0, ceiling_y, 0.0],
            [4.0, 0.0, 0.0],
            [0.0, 0.0, 4.0],
            [16.0, 0.0],
        );
        let mut inst_floor = ground.instance(1.0);
        inst_floor.modelling_tolerance = 0.25;
        let mut inst_ceil = ceiling.instance(1.0);
        inst_ceil.modelling_tolerance = 0.25;
        let instances = [inst_floor, inst_ceil];
        let clustering = cluster(&instances, 64, 64).unwrap();
        let scene = Scene::new(vec![&clustering], vec![[9; 16]]).unwrap();
        let mut mask = vec![crate::data::NO_CHART; 64 * 64];
        for y in 0..8 {
            for x in 0..8 {
                mask[y * 64 + x] = 0;
            }
        }
        let t = transport(&instances, &scene, 0, 64, 64, &mask, DEFAULT_SETTINGS).unwrap();
        let mut lit = 0usize;
        for seg in &t.segments {
            let n = seg.references.len();
            for (k, &(x, y)) in seg.texels.iter().enumerate() {
                if x < 8 && y < 8 {
                    let sum: f32 = (0..n)
                        .map(|r| {
                            seg.reference_weights[r] as f32
                                * seg.weights[k * n + r] as f32
                                * seg.weight_scale()
                        })
                        .sum();
                    if sum > 0.8 {
                        lit += 1;
                    }
                }
            }
        }
        lit
    };
    assert_eq!(
        count_lit(4.0),
        64,
        "open interior texels with modelling_tolerance=0.25 must stay valid"
    );
    assert_eq!(
        count_lit(0.05),
        0,
        "texels trapped inside the modelling_tolerance gap must still be rejected"
    );
}
