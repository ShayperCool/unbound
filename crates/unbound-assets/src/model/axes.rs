//! FBX coordinate conversion measured by `tests/projects/modelaxis` and
//! `tests/projects/modelbakeaxis` on Unity 6000.0.71f1.
use super::{ModelMesh, ModelNode};

/// A signed axis permutation, applied after the importer's existing X reflection.
#[derive(Clone, Copy)]
pub(super) struct StaticAxes {
    source: [usize; 3],
    sign: [f32; 3],
    determinant: f32,
}

impl StaticAxes {
    pub fn new(axes: ufbx::CoordinateAxes, baked: bool) -> anyhow::Result<Self> {
        anyhow::ensure!(
            ufbx::coordinate_axes_valid(axes),
            "FBX axis conversion requires valid coordinate-axis metadata"
        );
        // ufbx's `front` is the direction towards the viewer. Unity's Z-forward,
        // left-handed target therefore has front = -Z.
        let components = [axes.right as usize, axes.up as usize, axes.front as usize];
        let source = components.map(|v| v / 2);
        let sign = std::array::from_fn(|i| {
            let source_sign = if components[i] % 2 == 0 { 1.0 } else { -1.0 };
            let target_sign = if baked && i == 2 { -1.0 } else { 1.0 };
            let reflected = if source[i] == 0 { -1.0 } else { 1.0 };
            let output_reflection = if !baked && i == 0 { -1.0 } else { 1.0 };
            source_sign * target_sign * reflected * output_reflection
        });
        let inversions = (source[0] > source[1]) as usize
            + (source[0] > source[2]) as usize
            + (source[1] > source[2]) as usize;
        let determinant =
            sign.iter().product::<f32>() * if inversions % 2 == 0 { 1.0 } else { -1.0 };
        Ok(Self {
            source,
            sign,
            determinant,
        })
    }

    pub fn vector(&self, v: [f32; 3]) -> [f32; 3] {
        std::array::from_fn(|i| v[self.source[i]] * self.sign[i])
    }

    pub fn baked_scale(&self, s: [f32; 3]) -> [f32; 3] {
        std::array::from_fn(|i| s[self.source[i]])
    }

    /// Whether permuting `order` (or `XYZ` when `!rotation_active`) into the baked coordinate
    /// system produces a non-`XYZ` Euler order, requiring rotation-order conversion.
    pub fn converts_rotation_order(
        &self,
        order: ufbx::RotationOrder,
        rotation_active: bool,
    ) -> bool {
        let axes = if !rotation_active {
            [0, 1, 2]
        } else {
            match order {
                ufbx::RotationOrder::Xyz => [0, 1, 2],
                ufbx::RotationOrder::Xzy => [0, 2, 1],
                ufbx::RotationOrder::Yzx => [1, 2, 0],
                ufbx::RotationOrder::Yxz => [1, 0, 2],
                ufbx::RotationOrder::Zxy => [2, 0, 1],
                ufbx::RotationOrder::Zyx => [2, 1, 0],
                ufbx::RotationOrder::Spheric => return true,
            }
        };
        axes != self.source
    }

    /// `C R C^-1`: the quaternion's vector part is an axial vector, so reflections
    /// contribute the determinant in addition to the signed permutation.
    pub fn baked_rotation(&self, q: [f32; 4]) -> [f32; 4] {
        let v = self.vector([q[0], q[1], q[2]]);
        [
            v[0] * self.determinant,
            v[1] * self.determinant,
            v[2] * self.determinant,
            q[3],
        ]
    }

    /// `C M C^-1` for a column-major 4x4 affine matrix (preserving the bottom row so
    /// all-zero singular bind poses remain all-zero).
    pub fn baked_matrix(&self, m: [f32; 16]) -> [f32; 16] {
        let mut out = [0.0f32; 16];
        for c in 0..3 {
            let sc = self.source[c];
            let sign_c = self.sign[c];
            for r in 0..3 {
                let sr = self.source[r];
                out[c * 4 + r] = self.sign[r] * sign_c * m[sc * 4 + sr];
            }
        }
        for r in 0..3 {
            let sr = self.source[r];
            out[12 + r] = self.sign[r] * m[12 + sr];
        }
        out[3] = m[3];
        out[7] = m[7];
        out[11] = m[11];
        out[15] = m[15];
        out
    }

    pub fn baked_node(&self, node: &mut ModelNode) {
        node.position = self.vector(node.position);
        node.scale = self.baked_scale(node.scale);
        node.rotation = self.baked_rotation(node.rotation);
    }

    pub fn mesh(&self, mesh: &mut ModelMesh) {
        for p in &mut mesh.positions {
            *p = self.vector(*p);
        }
        for n in &mut mesh.normals {
            *n = self.vector(*n);
        }
        for t in &mut mesh.tangents {
            let v = self.vector([t[0], t[1], t[2]]);
            *t = [v[0], v[1], v[2], t[3] * self.determinant];
        }
        for shape in &mut mesh.blend_shapes {
            for frame in &mut shape.frames {
                for v in &mut frame.vertices {
                    *v = self.vector(*v);
                }
                for n in &mut frame.normals {
                    *n = self.vector(*n);
                }
                for t in &mut frame.tangents {
                    *t = self.vector(*t);
                }
            }
        }
        for bind_pose in &mut mesh.bind_poses {
            *bind_pose = self.baked_matrix(*bind_pose);
        }
        let a = self.vector(mesh.bounds_min);
        let b = self.vector(mesh.bounds_max);
        mesh.bounds_min = std::array::from_fn(|i| a[i].min(b[i]));
        mesh.bounds_max = std::array::from_fn(|i| a[i].max(b[i]));
        // A reversing conversion's triangles were already turned while the mesh was built.
    }
}

/// Normalizes a quaternion cast from f64 to f32 when finite and non-zero.
pub(super) fn normalize_quat(q: [f32; 4]) -> [f32; 4] {
    let [x, y, z, w] = q;
    let norm = ((x * x + y * y) + (z * z + w * w)).sqrt();
    if norm > 0.0 && norm.is_finite() {
        q.map(|v| v / norm)
    } else {
        q
    }
}

/// The f64 source quaternion can round to a non-unit f32 quaternion. Unity's
/// stored imported rotation is normalized in the measured conversion paths.
pub(super) fn normalize_rotation(node: &mut ModelNode) {
    node.rotation = normalize_quat(node.rotation);
}

impl StaticAxes {
    pub fn reverses_handedness(&self) -> bool {
        self.determinant < 0.0
    }

    /// Unity's measured unbaked improper-axis conversion uses the negated axis
    /// matrix as the top-level rotation, without introducing negative scales.
    /// Translation uses the axis matrix itself; descendants stay mesh-local.
    pub fn unbaked_node(&self, node: &mut ModelNode) {
        node.position = self.vector(node.position);
        let mut matrix = ufbx::Matrix::default();
        // -C is a proper rotation when C reverses handedness.
        let columns = [
            self.vector([1.0, 0.0, 0.0]),
            self.vector([0.0, 1.0, 0.0]),
            self.vector([0.0, 0.0, 1.0]),
        ];
        matrix.m00 = -columns[0][0] as f64;
        matrix.m10 = -columns[0][1] as f64;
        matrix.m20 = -columns[0][2] as f64;
        matrix.m01 = -columns[1][0] as f64;
        matrix.m11 = -columns[1][1] as f64;
        matrix.m21 = -columns[1][2] as f64;
        matrix.m02 = -columns[2][0] as f64;
        matrix.m12 = -columns[2][1] as f64;
        matrix.m22 = -columns[2][2] as f64;
        let [x, y, z, w] = node.rotation.map(f64::from);
        let q = ufbx::quat_mul(
            ufbx::matrix_to_transform(&matrix).rotation,
            ufbx::Quat { x, y, z, w },
        );
        node.rotation = [q.x as f32, q.y as f32, q.z as f32, q.w as f32];
    }
}
