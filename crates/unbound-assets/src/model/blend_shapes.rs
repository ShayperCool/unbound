use super::{
    ModelBlendFrame, ModelBlendShape, ModelMesh, NormalMode, TangentMode, hierarchy::Builder,
    mesh_build::Wedge, normals, pivots, tangent_space,
};

impl<'a> Builder<'a> {
    /// The mesh's blend shapes: per frame the control points' offsets for each vertex, the
    /// normals' change (the file's, or calculated via [`normals::calculate_for_shape`]) and the
    /// tangents' (MikkTSpace on the shaped mesh when the frame has normals).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn add_blend_shapes(
        &self,
        mesh: &ufbx::Mesh,
        offset: &pivots::GeometryOffset,
        channels: &[&ufbx::BlendChannel],
        out: &mut ModelMesh,
        points: &[u32],
        control_points: &[u32],
        wedges: &[Wedge],
        corners: &[u32],
        file_positions: &[[f32; 3]],
        base_wedge_normals: &[[f32; 3]],
        wedge_uv0: &[[f32; 2]],
        face_start: &[u32],
        vertex_wedge: &[usize],
        smoothing: Option<&[u32]>,
        with_normals: bool,
    ) {
        let settings = self.settings;
        let use_face_tangents =
            settings.tangents == TangentMode::Calculate && !wedge_uv0.is_empty();
        let uv0 = if !use_face_tangents && !out.tangents.is_empty() {
            out.uvs.first().cloned().unwrap_or_default()
        } else {
            Vec::new()
        };
        let base_tangents = if !use_face_tangents
            && !out.tangents.is_empty()
            && with_normals
            && settings.blend_shape_normals != NormalMode::None
        {
            tangent_space::mikk_tangents(&out.positions, &out.normals, &uv0, &out.submeshes)
        } else {
            Vec::new()
        };
        let inverse_scale = [1.0 / self.scale; 3];
        let forward_scale = [self.scale; 3];
        for channel in channels {
            let mut frames = Vec::new();
            for key in channel.keyframes.iter() {
                let shape = &key.shape;
                let mut offsets = vec![[0f64; 3]; mesh.num_vertices];
                let mut normal_offsets = vec![[0f64; 3]; mesh.num_vertices];
                for (i, &v) in shape.offset_vertices.iter().enumerate() {
                    if let Some(&o) = shape.position_offsets.get(i)
                        && let Some(slot) = offsets.get_mut(v as usize)
                    {
                        let o = offset.delta(o);
                        *slot = [o.x, o.y, o.z];
                    }
                    if let Some(&n) = shape.normal_offsets.get(i)
                        && let Some(slot) = normal_offsets.get_mut(v as usize)
                    {
                        let n = offset.direction(n);
                        *slot = [n.x, n.y, n.z];
                    }
                }
                let to_unity = |o: [f64; 3]| {
                    self.position(ufbx::Vec3 {
                        x: o[0],
                        y: o[1],
                        z: o[2],
                    })
                };
                let vertices: Vec<[f32; 3]> = control_points
                    .iter()
                    .map(|&cp| to_unity(offsets[cp as usize]))
                    .collect();
                let mut shaped_file_positions: Vec<[f32; 3]> = Vec::new();
                let mut shaped_wedge_normals: Vec<[f32; 3]> = Vec::new();
                let normals: Vec<[f32; 3]> = match settings.blend_shape_normals {
                    _ if !with_normals => Vec::new(),
                    NormalMode::None => Vec::new(),
                    NormalMode::Import => {
                        shaped_wedge_normals = wedges
                            .iter()
                            .enumerate()
                            .map(|(i, w)| {
                                let base_n = base_wedge_normals[i];
                                let dn = normal_offsets[mesh.vertex_indices[w.corner] as usize];
                                normals::normalize_robust([
                                    base_n[0] - dn[0] as f32,
                                    base_n[1] + dn[1] as f32,
                                    base_n[2] + dn[2] as f32,
                                ])
                            })
                            .collect();
                        wedge_normal_deltas(
                            &shaped_wedge_normals,
                            vertex_wedge,
                            &out.normals,
                            inverse_scale,
                        )
                    }
                    NormalMode::Calculate => {
                        shaped_file_positions = points
                            .iter()
                            .zip(file_positions)
                            .map(|(&cp, &base_p)| {
                                let o = offsets[cp as usize];
                                [
                                    base_p[0] - o[0] as f32,
                                    base_p[1] + o[1] as f32,
                                    base_p[2] + o[2] as f32,
                                ]
                            })
                            .collect();
                        shaped_wedge_normals = normals::calculate_for_shape(
                            &shaped_file_positions,
                            file_positions,
                            &normals::Faces {
                                corners,
                                start: face_start,
                            },
                            normals::Weighting::from_mode(settings.normal_calculation),
                            normals::SmoothingSource::from_mode(settings.normal_smoothing_source),
                            settings.normal_smoothing_angle,
                            smoothing,
                        );
                        wedge_normal_deltas(
                            &shaped_wedge_normals,
                            vertex_wedge,
                            &out.normals,
                            inverse_scale,
                        )
                    }
                };
                // Blend shape tangents are computed only when the frame has normals (matches
                // Unity 6000.0.71f1, tests/projects/modelbakeaxis). For calculated tangents,
                // run MikkTSpace on the unsplit faces before vertex splitting, matching base
                // mesh tangent calculation.
                let tangents = if out.tangents.is_empty() || normals.is_empty() {
                    Vec::new()
                } else if use_face_tangents {
                    let shaped_positions: Vec<[f32; 3]> = if !shaped_file_positions.is_empty() {
                        corners
                            .iter()
                            .map(|&p| shaped_file_positions[p as usize])
                            .collect()
                    } else {
                        wedges
                            .iter()
                            .map(|w| {
                                let base_p = file_positions[w.point as usize];
                                let o = offsets[mesh.vertex_indices[w.corner] as usize];
                                [
                                    base_p[0] - o[0] as f32,
                                    base_p[1] + o[1] as f32,
                                    base_p[2] + o[2] as f32,
                                ]
                            })
                            .collect()
                    };
                    let shaped = tangent_space::face_tangents(
                        &shaped_positions,
                        &shaped_wedge_normals,
                        wedge_uv0,
                        face_start,
                    );
                    (0..out.positions.len())
                        .map(|v| {
                            let wi = vertex_wedge[v];
                            if wi == usize::MAX {
                                return [0.0; 3];
                            }
                            let t = shaped[wi];
                            let dir = normals::transform_normal([t[0], t[1], t[2]], forward_scale);
                            let b = out.tangents[v];
                            [dir[0] - b[0], dir[1] - b[1], dir[2] - b[2]]
                        })
                        .collect()
                } else {
                    let positions: Vec<[f32; 3]> = out
                        .positions
                        .iter()
                        .zip(&vertices)
                        .map(|(p, d)| [p[0] + d[0], p[1] + d[1], p[2] + d[2]])
                        .collect();
                    let shaped_normals: Vec<[f32; 3]> = out
                        .normals
                        .iter()
                        .enumerate()
                        .map(|(i, n)| {
                            let d = normals.get(i).copied().unwrap_or([0.0; 3]);
                            let v = [n[0] + d[0], n[1] + d[1], n[2] + d[2]];
                            let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt().max(1e-20);
                            [v[0] / l, v[1] / l, v[2] / l]
                        })
                        .collect();
                    let shaped = tangent_space::mikk_tangents(
                        &positions,
                        &shaped_normals,
                        &uv0,
                        &out.submeshes,
                    );
                    shaped
                        .iter()
                        .zip(&base_tangents)
                        .map(|(t, b)| [t[0] - b[0], t[1] - b[1], t[2] - b[2]])
                        .collect()
                };
                frames.push(ModelBlendFrame {
                    weight: (key.target_weight * 100.0) as f32,
                    vertices,
                    normals,
                    tangents,
                });
            }
            out.blend_shapes.push(ModelBlendShape {
                name: channel.element.name.to_string(),
                frames,
            });
        }
    }

    /// The blend channels of a mesh that have frames, when blend shapes are imported.
    pub(super) fn blend_channels(&self, mesh: &'a ufbx::Mesh) -> Vec<&'a ufbx::BlendChannel> {
        if !self.settings.import_blend_shapes {
            return Vec::new();
        }
        mesh.blend_deformers
            .iter()
            .flat_map(|d| d.channels.iter())
            .filter(|c| !c.keyframes.is_empty())
            .map(|c| c.as_ref())
            .collect()
    }
}

/// Transforms per-wedge shaped normals by `inverse_scale` and subtracts `base_normals` per split
/// output vertex.
fn wedge_normal_deltas(
    shaped_wedge_normals: &[[f32; 3]],
    vertex_wedge: &[usize],
    base_normals: &[[f32; 3]],
    inverse_scale: [f32; 3],
) -> Vec<[f32; 3]> {
    let mut deltas = vec![[0f32; 3]; base_normals.len()];
    for (v, &wi) in vertex_wedge.iter().enumerate() {
        if wi == usize::MAX {
            continue;
        }
        let sn = normals::transform_normal(shaped_wedge_normals[wi], inverse_scale);
        let base_normal = base_normals[v];
        deltas[v] = [
            sn[0] - base_normal[0],
            sn[1] - base_normal[1],
            sn[2] - base_normal[2],
        ];
    }
    deltas
}
