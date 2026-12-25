use super::{
    BoneWeight, FileId, MESH_UV_CHANNELS, ModelMesh, NormalMode, SecondaryUvSettings, TangentMode,
    hierarchy::Builder, lightmap_uv, mesh_order, normals, obj_smoothing, pivots,
    renderers::SkinBoneMap, tangent_space, triangulation,
};
use crate::meta::FileIdSource;
use anyhow::Result;
use std::collections::HashMap;
use unbound_compat::EditorSort;

/// Column-major 4x4 identity matrix used for unclustered bones when `meshes.optimizeBones` is off.
const IDENTITY_MATRIX: [f32; 16] = [
    1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
];

/// The normal of a vertex no face uses (measured: tests/projects/lightmapuvs).
pub(super) const UNUSED_VERTEX_NORMAL: [f32; 3] = [1.0, 1.0, 1.0];

impl<'a> Builder<'a> {
    /// The mesh of a node, and the material of each submesh.
    pub(super) fn build_mesh(
        &self,
        mesh: &'a ufbx::Mesh,
        node: &'a ufbx::Node,
        skin: Option<(&ufbx::SkinDeformer, &SkinBoneMap)>,
        offset: &pivots::GeometryOffset,
    ) -> Result<(ModelMesh, Vec<Option<&'a ufbx::Material>>, Option<String>)> {
        let settings = self.settings;
        let with_normals = settings.normals != NormalMode::None;
        // A mesh's eight UV channels, the file's first eight sets (matches the Unity 6000.0.71f1
        // Editor, tests/projects/meshreadable `layers.attributes`: eight sets, eight channels).
        let mut uv_sets: Vec<&ufbx::VertexVec2> = mesh
            .uv_sets
            .iter()
            .take(MESH_UV_CHANNELS)
            .map(|s| &s.vertex_uv)
            .collect();
        if settings.swap_uv_channels && uv_sets.len() >= 2 {
            uv_sets.swap(0, 1);
        }
        let with_colors = mesh.vertex_color.exists;

        let mut out = ModelMesh {
            name: String::new(),
            file_id: FileId {
                id: 0,
                source: FileIdSource::Derived,
            },
            positions: Vec::new(),
            normals: Vec::new(),
            tangents: Vec::new(),
            uvs: vec![Vec::new(); uv_sets.len()],
            colors: Vec::new(),
            submeshes: Vec::new(),
            bone_weights: Vec::new(),
            bind_poses: Vec::new(),
            bounds_min: [0.0; 3],
            bounds_max: [0.0; 3],
            blend_shapes: Vec::new(),
        };
        let channels = self.blend_channels(mesh);
        let order = self.face_order(mesh);
        // The control points with the node's geometric transform and pivot offset baked in.
        let vertices: std::borrow::Cow<[ufbx::Vec3]> = if offset.is_identity() {
            std::borrow::Cow::Borrowed(&*mesh.vertices)
        } else {
            mesh.vertices.iter().map(|&v| offset.point(v)).collect()
        };
        // Control points as the importer welds them: in file order (an OBJ's in first-use order),
        // equal positions with equal skin weights made one (with blend shapes, only the same point).
        let mut welded = vec![0u32; mesh.vertices.len()];
        let mut points: Vec<u32> = Vec::new();
        let mut file_positions: Vec<[f32; 3]> = Vec::new();
        {
            let mut first: HashMap<Vec<u32>, u32> = HashMap::new();
            let mut key = Vec::new();
            for v in self.control_point_order(mesh, &order) {
                // Mirrored into Unity's handedness, unscaled.
                let p = vertices[v as usize];
                let p = [-p.x as f32, p.y as f32, p.z as f32];
                key.clear();
                key.extend(p.map(|c| (c + 0.0).to_bits()));
                if let Some((skin, bone_map)) = skin {
                    let w = bone_weight(skin, v as usize, &bone_map.cluster_to_bone);
                    key.extend(w.weights.map(f32::to_bits));
                    key.extend(w.bones.map(u32::from));
                }
                if !channels.is_empty() || !settings.weld_vertices {
                    key.push(v);
                }
                welded[v as usize] = *first.entry(key.clone()).or_insert_with(|| {
                    points.push(v);
                    file_positions.push(p);
                    points.len() as u32 - 1
                });
            }
        }

        // Lightmap UVs replace UV2 (measured: tests/projects/lightmapuvs).
        let mut warning = None;
        // Whether the unwrap had no triangle left: the mesh is then imported without geometry
        // (measured: lightmapuvs Repair/Lines against RepairOff/Lines, a mesh of one sub-mesh).
        let mut emptied = false;
        let lightmap = settings.secondary_uv.as_ref().and_then(|unwrap| {
            match self.lightmap_uvs(
                mesh,
                &order,
                &vertices,
                uv_sets.first().copied(),
                unwrap,
                &welded,
            ) {
                Ok(lightmap) => Some(lightmap),
                Err(lightmap_uv::Failure::NothingLeft) => {
                    emptied = true;
                    warning = Some(
                        "lightmap UVs are not generated: no triangles are left after the cleanup \
                         of degenerate geometry; the mesh is imported empty, as the Unity \
                         importer does"
                            .to_string(),
                    );
                    None
                }
                Err(lightmap_uv::Failure::Unsupported(error)) => {
                    warning = Some(format!(
                        "lightmap UVs are not generated: {error}; the mesh keeps the file's UV2, \
                         so baked lightmaps do not land on it (not supported)"
                    ));
                    None
                }
            }
        });
        if lightmap.is_some() && out.uvs.len() < 2 {
            out.uvs.resize(2, Vec::new());
        }
        // One submesh per used material, in first face-use order (measured on Unity
        // 6000.0.71f1: modelimport/material_slots.py, including per-instance bindings).
        // Keep this permutation shared by the face assignments and renderer slots;
        // sorting material names or traversing faces by material changes API answers.
        let mut part_of = vec![None; mesh.faces.len()];
        let mut materials = Vec::new();
        if mesh.material_parts.is_empty() {
            part_of.fill(Some(0));
            materials.push(None);
        } else {
            // First use in the importer's face order.
            let mut used = vec![false; mesh.material_parts.len()];
            let usage = order.iter().filter_map(|&f| {
                let part = mesh.face_material.get(f as usize).copied().unwrap_or(0) as usize;
                (part < used.len() && !std::mem::replace(&mut used[part], true)).then_some(part)
            });
            for part in usage.collect::<Vec<_>>() {
                let p = &mesh.material_parts[part];
                if p.num_triangles == 0 {
                    continue;
                }
                for &f in p.face_indices.iter() {
                    part_of[f as usize] = Some(materials.len());
                }
                // The node's material for the slot (instances may override the mesh's).
                materials.push(
                    node.materials
                        .get(p.index as usize)
                        .or_else(|| mesh.materials.get(p.index as usize))
                        .map(|m| m.as_ref()),
                );
            }
        }
        out.submeshes = vec![Vec::new(); materials.len()];

        // The faces' corners ("wedges") in face order: triangles and quads as they are (in Unity's
        // winding), larger polygons as triangles; degenerate faces are dropped (`face_pieces`).
        let mut wedges: Vec<Wedge> = Vec::new();
        let mut face_start: Vec<u32> = vec![0];
        let mut triangles: Vec<TriangleCorners> = Vec::new();
        let mut discarded = 0usize;
        let point = |c: u32| welded[mesh.vertex_indices[c as usize] as usize];
        for &face_index in order.iter().filter(|_| !emptied) {
            let face_index = face_index as usize;
            let face = &mesh.faces[face_index];
            let Some(part) = part_of[face_index] else {
                continue;
            };
            let face_pieces = face_pieces(mesh, &vertices, *face, point)?;
            discarded += face_pieces.discarded as usize;
            let pieces: Vec<&[u32]> = match &face_pieces.quad {
                Some(quad) => vec![&quad[..]],
                None => face_pieces.triangles.iter().map(|t| &t[..]).collect(),
            };
            for (t, piece) in pieces.into_iter().enumerate() {
                let p: Vec<u32> = piece.iter().map(|&c| point(c)).collect();
                let first = wedges.len();
                for (&c, &point) in piece.iter().zip(&p) {
                    wedges.push(Wedge {
                        corner: c as usize,
                        point,
                    });
                }
                face_start.push(wedges.len() as u32);
                // A quad becomes the triangles (0, 1, 2) and (0, 2, 3) after the normals.
                // When `reverse_winding` turns each triangle's corners back, reverse the quad's
                // two-triangle order as well so the split matches the un-reversed quad
                // (c0, c1, c2) then (c0, c2, c3) (measured: tests/projects/modelbakeaxis).
                let split: &[[usize; 3]] = if piece.len() == 4 {
                    if self.reverse_winding {
                        &[[0, 2, 3], [0, 1, 2]]
                    } else {
                        &[[0, 1, 2], [0, 2, 3]]
                    }
                } else {
                    &[[0, 1, 2]]
                };
                for (i, tri) in split.iter().enumerate() {
                    let uv_i = if piece.len() == 4 && self.reverse_winding {
                        1 - i
                    } else {
                        i
                    };
                    let t = t + uv_i;
                    triangles.push(TriangleCorners {
                        part,
                        wedges: tri.map(|k| first + k),
                        uv2: lightmap.as_ref().map(|l| l.uvs[l.first[face_index] + t]),
                    });
                }
            }
        }
        if discarded > 0 {
            let note = format!(
                "{discarded} self-intersecting polygon(s) of mesh '{}' are discarded, as the Unity \
                 importer does",
                mesh.element.name
            );
            warning = Some(match warning {
                Some(w) => format!("{w}; {note}"),
                None => note,
            });
        }
        let corners: Vec<u32> = wedges.iter().map(|w| w.point).collect();
        let need_calc_base_normals =
            with_normals && !(settings.normals == NormalMode::Import && mesh.vertex_normal.exists);
        let need_calc_shape_normals = with_normals
            && !channels.is_empty()
            && settings.blend_shape_normals == NormalMode::Calculate;
        // Smoothing groups per face corner of the file's polygons in the importer's face order
        // (before triangulation and winding changes), which the importer reads at a point's index
        // (`normals::calculate`): an OBJ's `s` groups, an FBX's smoothing layer.
        let smoothing: Option<std::borrow::Cow<[u32]>> =
            if need_calc_base_normals || need_calc_shape_normals {
                let obj = self.obj_meshes.get(mesh.element.typed_id as usize);
                match obj.map(|o| &o.groups) {
                    Some(groups) if obj_smoothing::smooths(groups) => Some(
                        order
                            .iter()
                            .flat_map(|&f| {
                                std::iter::repeat_n(
                                    groups[f as usize],
                                    mesh.faces[f as usize].num_indices as usize,
                                )
                            })
                            .collect::<Vec<u32>>()
                            .into(),
                    ),
                    _ if self.obj => None,
                    _ => self
                        .fbx_smoothing
                        .get(mesh.element.typed_id as usize)
                        .and_then(Option::as_deref)
                        .map(Into::into),
                }
            } else {
                None
            };

        // Normals per wedge (mirrored): the file's, or calculated (also when the file has none);
        // then scaled as the mesh is and renormalized.
        let normals: Vec<[f32; 3]> = if !with_normals {
            Vec::new()
        } else if !need_calc_base_normals {
            wedges
                .iter()
                .map(|w| {
                    let n = offset.direction(mesh.vertex_normal[w.corner]);
                    [-n.x as f32, n.y as f32, n.z as f32]
                })
                .collect()
        } else {
            normals::calculate(
                &file_positions,
                &normals::Faces {
                    corners: &corners,
                    start: &face_start,
                },
                normals::Weighting::from_mode(settings.normal_calculation),
                normals::SmoothingSource::from_mode(settings.normal_smoothing_source),
                settings.normal_smoothing_angle,
                smoothing.as_deref(),
            )
        };
        let uv = |set: usize, w: &Wedge| -> [f32; 2] {
            uv_sets.get(set).map_or([0.0; 2], |s| {
                let v = s[w.corner];
                [v.x as f32, v.y as f32]
            })
        };
        // Tangents per wedge before the mesh's scale transform: the file's (with imported normals),
        // or MikkTSpace on the unscaled file positions and normals.
        let wedge_uv0: Vec<[f32; 2]> =
            if with_normals && settings.tangents == TangentMode::Calculate {
                wedges.iter().map(|w| uv(0, w)).collect()
            } else {
                Vec::new()
            };
        let tangents: Vec<[f32; 4]> = match settings.tangents {
            _ if !with_normals => Vec::new(),
            TangentMode::Import
                if settings.normals == NormalMode::Import
                    && mesh.vertex_normal.exists
                    && mesh.vertex_tangent.exists
                    && mesh.vertex_bitangent.exists =>
            {
                wedges
                    .iter()
                    .map(|w| {
                        let n = offset.direction(mesh.vertex_normal[w.corner]);
                        let t = offset.direction(mesh.vertex_tangent[w.corner]);
                        let b = offset.direction(mesh.vertex_bitangent[w.corner]);
                        // Handedness of the source frame, flipped by the mirror.
                        let cross = [
                            n.y * t.z - n.z * t.y,
                            n.z * t.x - n.x * t.z,
                            n.x * t.y - n.y * t.x,
                        ];
                        let dot = cross[0] * b.x + cross[1] * b.y + cross[2] * b.z;
                        let w = if dot < 0.0 { 1.0 } else { -1.0 };
                        [-t.x as f32, t.y as f32, t.z as f32, w]
                    })
                    .collect()
            }
            TangentMode::Calculate => {
                let wedge_positions: Vec<[f32; 3]> = corners
                    .iter()
                    .map(|&p| file_positions[p as usize])
                    .collect();
                tangent_space::face_tangents(&wedge_positions, &normals, &wedge_uv0, &face_start)
            }
            _ => Vec::new(),
        };
        // Bring positions, normals, and tangents into the scaled mesh space before vertex
        // splitting: robust normalization turns zero tangents (for example from degenerate UVs)
        // into (0, 1, 0) while preserving handedness, so matching wedges weld together.
        let positions: Vec<[f32; 3]> = points
            .iter()
            .map(|&v| self.position(vertices[v as usize]))
            .collect();
        let inverse_scale = [1.0 / self.scale; 3];
        let normals: Vec<[f32; 3]> = normals
            .into_iter()
            .map(|n| normals::transform_normal(n, inverse_scale))
            .collect();
        let forward_scale = [self.scale; 3];
        let tangents: Vec<[f32; 4]> = tangents
            .into_iter()
            .map(|t| {
                let dir = normals::transform_normal([t[0], t[1], t[2]], forward_scale);
                [dir[0], dir[1], dir[2], t[3]]
            })
            .collect();
        let with_tangents = !tangents.is_empty();

        // Vertices: each control point's first wedge makes its vertex; a later wedge reuses the
        // newest vertex of its control point with the same attributes, or makes one after them.
        // Points no face uses are left out, unless vertex optimization is off.
        let mut used = vec![
            if settings.keep_unused_vertices && !self.obj {
                0
            } else {
                u32::MAX
            };
            points.len()
        ];
        // An OBJ file's points belong to no mesh: one has those its group's faces name, also the
        // faces that give no triangle, and not those of other groups or of no face (lightmapuvs
        // Names/RepeatGroup and Names/UnusedPoints).
        if settings.keep_unused_vertices && self.obj {
            for &index in mesh.vertex_indices.iter() {
                used[welded[index as usize] as usize] = 0;
            }
        }
        let mut used_points = Vec::new();
        for &p in &corners {
            if used[p as usize] == u32::MAX {
                used[p as usize] = 0;
            }
        }
        for (p, slot) in used.iter_mut().enumerate() {
            if *slot == 0 {
                *slot = used_points.len() as u32;
                used_points.push(p);
            }
        }
        let count = used_points.len();
        // Each vertex's control point (shapes move control points), each corner's vertex.
        let mut control_points: Vec<u32> = used_points.iter().map(|&p| points[p]).collect();
        out.positions = used_points.iter().map(|&p| positions[p]).collect();
        if with_normals {
            out.normals = vec![[0.0; 3]; count];
        }
        if with_tangents {
            out.tangents = vec![[0.0; 4]; count];
        }
        for uvs in &mut out.uvs {
            *uvs = vec![[0.0; 2]; count];
        }
        if with_colors {
            out.colors = vec![[0.0; 4]; count];
        }
        if let Some((skin, bone_map)) = skin {
            out.bone_weights = control_points
                .iter()
                .map(|&v| bone_weight(skin, v as usize, &bone_map.cluster_to_bone))
                .collect();
        }
        let color = |w: &Wedge| {
            let v = mesh.vertex_color[w.corner];
            [
                quantize_vertex_color_channel(v.x),
                quantize_vertex_color_channel(v.y),
                quantize_vertex_color_channel(v.z),
                quantize_vertex_color_channel(v.w),
            ]
        };
        let threshold = normals::split_threshold();
        let mut splitter = normals::Splitter::new(count);
        let mut vertex_wedge = vec![usize::MAX; count];
        for triangle in &triangles {
            // A baked handedness-reversing axis conversion turns each triangle before its
            // corners make vertices, so split vertices follow the turned order (measured,
            // tests/projects/modelaxis MaxZupBake).
            let order = if self.reverse_winding {
                [0, 2, 1]
            } else {
                [0, 1, 2]
            };
            for k in order {
                let i = triangle.wedges[k];
                let w = &wedges[i];
                let wedge_color = with_colors.then(|| color(w));
                let uv = |set: usize, w: &Wedge| match (set, triangle.uv2) {
                    (1, Some(uv2)) => uv2[k],
                    _ => uv(set, w),
                };
                let p = used[w.point as usize];
                let fill = |out: &mut ModelMesh, vertex_wedge: &mut [usize], v: usize| {
                    vertex_wedge[v] = i;
                    if with_normals {
                        out.normals[v] = normals[i];
                    }
                    if with_tangents {
                        out.tangents[v] = tangents[i];
                    }
                    for (set, uvs) in out.uvs.iter_mut().enumerate() {
                        uvs[v] = uv(set, w);
                    }
                    if let Some(c) = wedge_color {
                        out.colors[v] = c;
                    }
                };
                let same = |v: u32| {
                    let v = v as usize;
                    let close = |a: [f32; 2], b: [f32; 2]| {
                        let d = [a[0] - b[0], a[1] - b[1]];
                        d[1] * d[1] + d[0] * d[0] <= normals::UV_WELD
                    };
                    (!with_normals || normals::dot(out.normals[v], normals[i]) >= threshold)
                        && wedge_color.is_none_or(|c| out.colors[v] == c)
                        && out
                            .uvs
                            .iter()
                            .enumerate()
                            .all(|(set, uvs)| close(uvs[v], uv(set, w)))
                        && (!with_tangents || {
                            let (a, b) = (out.tangents[v], tangents[i]);
                            normals::dot([a[0], a[1], a[2]], [b[0], b[1], b[2]]) >= threshold
                                && (b[3] - a[3]).abs() <= normals::W_WELD
                        })
                };
                let vertex = if splitter.is_new(p) {
                    fill(&mut out, &mut vertex_wedge, p as usize);
                    splitter.add(p, p);
                    p
                } else if let Some(v) = splitter.find(p, same) {
                    v
                } else {
                    let v = out.positions.len() as u32;
                    out.positions.push(out.positions[p as usize]);
                    control_points.push(control_points[p as usize]);
                    vertex_wedge.push(usize::MAX);
                    if with_normals {
                        out.normals.push([0.0; 3]);
                    }
                    if with_tangents {
                        out.tangents.push([0.0; 4]);
                    }
                    for uvs in &mut out.uvs {
                        uvs.push([0.0; 2]);
                    }
                    if with_colors {
                        out.colors.push([0.0; 4]);
                    }
                    if skin.is_some() {
                        out.bone_weights.push(out.bone_weights[p as usize]);
                    }
                    fill(&mut out, &mut vertex_wedge, v as usize);
                    splitter.add(p, v);
                    v
                };
                out.submeshes[triangle.part].push(vertex);
            }
        }
        // A kept point without a face has default attributes: zero UVs and colours, and this
        // normal (measured, tests/projects/lightmapuvs; tangents are not measured).
        if with_normals {
            for p in 0..count as u32 {
                if splitter.is_new(p) {
                    out.normals[p as usize] = UNUSED_VERTEX_NORMAL;
                }
            }
        }
        if !channels.is_empty() {
            self.add_blend_shapes(
                mesh,
                offset,
                &channels,
                &mut out,
                &points,
                &control_points,
                &wedges,
                &corners,
                &file_positions,
                &normals,
                &wedge_uv0,
                &face_start,
                &vertex_wedge,
                smoothing.as_deref(),
                with_normals,
            );
        }
        if let Some((skin, bone_map)) = skin {
            // Unclustered bones (when `meshes.optimizeBones` is false) keep the identity matrix;
            // each clustered bone overwrites its slot, with an all-zero bind pose when its rest
            // pose is singular (measured: tests/projects/modelaxis Rigged GenericZeroRoot,
            // LegacyRootVanish).
            let mut bind_poses = vec![IDENTITY_MATRIX; bone_map.bones.len()];
            for (cluster, &target) in skin.clusters.iter().zip(&bone_map.cluster_to_bone) {
                let Some(bone_idx) = target else {
                    continue;
                };
                let node_idx = bone_map.bones[bone_idx];
                bind_poses[bone_idx] = if self.singular_rest_pose(node_idx) {
                    [0.0; 16]
                } else {
                    self.matrix(&offset.bind(&cluster.geometry_to_bone))
                };
            }
            out.bind_poses = bind_poses;
        }
        // Mesh optimization orders the finished mesh (measured: lightmapuvs, every model with
        // both flags, either and neither).
        if settings.optimize_polygon_order {
            mesh_order::order_polygons(&mut out.submeshes);
        }
        if settings.optimize_vertex_order {
            mesh_order::order_vertices(&mut out);
        }
        // The bounds hold every blend shape frame's positions too (measured,
        // tests/projects/modelaxis Skinned set).
        if let Some(first) = out.positions.first() {
            let (mut min, mut max) = (*first, *first);
            let shaped = out
                .blend_shapes
                .iter()
                .flat_map(|s| &s.frames)
                .flat_map(|f| out.positions.iter().zip(&f.vertices))
                .map(|(p, d)| [p[0] + d[0], p[1] + d[1], p[2] + d[2]]);
            for p in out.positions.iter().copied().chain(shaped) {
                for i in 0..3 {
                    min[i] = min[i].min(p[i]);
                    max[i] = max[i].max(p[i]);
                }
            }
            out.bounds_min = min;
            out.bounds_max = max;
        }
        Ok((out, materials, warning))
    }

    /// The mesh's faces in the importer's order: the file's, an OBJ's ordered by smoothing group
    /// (`obj_smoothing`).
    fn face_order(&self, mesh: &ufbx::Mesh) -> Vec<u32> {
        match self.obj_meshes.get(mesh.element.typed_id as usize) {
            Some(obj) if self.obj && !obj.groups.is_empty() => {
                obj_smoothing::face_order(&obj.groups)
            }
            _ => (0..mesh.faces.len() as u32).collect(),
        }
    }

    /// The control points in the importer's order: the file's, an OBJ's in the order the faces'
    /// corners first use them.
    fn control_point_order(&self, mesh: &ufbx::Mesh, faces: &[u32]) -> Vec<u32> {
        if !self.obj {
            return (0..mesh.vertices.len() as u32).collect();
        }
        let mut seen = vec![false; mesh.vertices.len()];
        let mut order = Vec::with_capacity(mesh.vertices.len());
        for &f in faces {
            let face = mesh.faces[f as usize];
            for c in face.index_begin..face.index_begin + face.num_indices {
                let v = mesh.vertex_indices[c as usize];
                if !std::mem::replace(&mut seen[v as usize], true) {
                    order.push(v);
                }
            }
        }
        order.extend((0..mesh.vertices.len() as u32).filter(|&v| !seen[v as usize]));
        order
    }

    /// UV2 per triangle corner from the lightmap unwrap of the whole mesh. Unity unwraps the
    /// mesh as it holds it after triangulation and welding: the control points in file order (an
    /// OBJ's in the order the faces' corners first use them) with each position kept once, or
    /// every point as its own without `weldVertices` (lightmapuvs NoWeld), the
    /// triangles in face order, each its own source polygon (inferred; checked by the unwrap
    /// against tests/projects/lightmapuvs).
    fn lightmap_uvs(
        &self,
        mesh: &ufbx::Mesh,
        faces: &[u32],
        vertices: &[ufbx::Vec3],
        uv0: Option<&ufbx::VertexVec2>,
        settings: &SecondaryUvSettings,
        welded: &[u32],
    ) -> Result<LightmapUvs, lightmap_uv::Failure> {
        let points = self.control_point_order(mesh, faces);
        // Equal positions weld to the first (compared as floats: -0 and 0 weld); without
        // `weldVertices` every point stays its own.
        let mut index = vec![0u32; mesh.vertices.len()];
        let mut positions: Vec<[f32; 3]> = Vec::with_capacity(points.len());
        let mut first: HashMap<[u32; 3], u32> = HashMap::new();
        for &v in &points {
            let p = self.position(vertices[v as usize]);
            let mut own = || {
                positions.push(p);
                positions.len() as u32 - 1
            };
            index[v as usize] = if self.settings.weld_vertices {
                *first
                    .entry(p.map(|c| (c + 0.0).to_bits()))
                    .or_insert_with(own)
            } else {
                own()
            };
        }
        let mut triangles = Vec::new();
        let mut uvs = Vec::new();
        let mut first = vec![0; mesh.faces.len()];
        for &f in faces {
            let face = mesh.faces[f as usize];
            first[f as usize] = triangles.len();
            // The mesh's own triangles (over its welded points), numbered as `build_mesh` does.
            let pieces = face_pieces(mesh, vertices, face, |c| {
                welded[mesh.vertex_indices[c as usize] as usize]
            })
            .map_err(|e| e.to_string())?;
            let quad = pieces.quad.map(|[a, b, c, d]| [[a, b, c], [a, c, d]]);
            for t in quad.iter().flatten().chain(&pieces.triangles) {
                triangles
                    .push([0, 1, 2].map(|k| index[mesh.vertex_indices[t[k] as usize] as usize]));
                if let Some(uv) = uv0 {
                    uvs.push([0, 1, 2].map(|k| {
                        let v = uv[t[k] as usize];
                        [v.x as f32, v.y as f32]
                    }));
                }
            }
        }
        // Unused control points are dropped, in order.
        let mut used = vec![u32::MAX; positions.len()];
        let mut kept = Vec::with_capacity(positions.len());
        for t in &triangles {
            for &v in t {
                used[v as usize] = 0;
            }
        }
        for (v, slot) in used.iter_mut().enumerate() {
            if *slot == 0 {
                *slot = kept.len() as u32;
                kept.push(positions[v]);
            }
        }
        for t in &mut triangles {
            *t = t.map(|v| used[v as usize]);
        }
        let positions = kept;
        let polygons: Vec<u32> = (0..triangles.len() as u32).collect();
        let input = lightmap_uv::UnwrapInput {
            positions: &positions,
            triangles: &triangles,
            polygons: &polygons,
            uvs: uv0.map(|_| &uvs[..]),
            sort: EditorSort::LibStdCxx,
        };
        let uvs = lightmap_uv::generate(&input, settings)?;
        Ok(LightmapUvs { first, uvs })
    }
}

/// A mesh's lightmap UVs: per face its first triangle, per triangle UV2 at its corners.
struct LightmapUvs {
    first: Vec<usize>,
    uvs: Vec<[[f32; 2]; 3]>,
}

/// A face as the importer keeps it: file corners in Unity's winding (mirroring X reverses the
/// corners after the first), as one quad split (0, 1, 2) and (0, 2, 3) after the normals, or as
/// triangles; nothing when the face is dropped.
#[derive(Debug, Default, PartialEq)]
struct FacePieces {
    quad: Option<[u32; 4]>,
    triangles: Vec<[u32; 3]>,
    /// The polygon's edges cross, so the importer discards it.
    discarded: bool,
}

/// The pieces of `face` over welded control points (`point` of a file corner), as the Unity
/// 6000.0.71f1 Editor makes them (tests/projects/lightmapuvs):
/// - triangles and quads first lose corners that repeat the previous corner's point (the
///   first of a run stays); three corners left make a triangle, four a quad, and a face left
///   with fewer, or still repeating a point (a quad folded onto its diagonal), is dropped.
///   Zero-area faces with distinct points stay.
/// - larger polygons are swept over their mirrored float32 positions (`triangulation`):
///   coincident corners merge, zero-area polygons give no triangles, crossing ones are
///   discarded. A triangle repeating a welded point is dropped.
fn face_pieces(
    mesh: &ufbx::Mesh,
    vertices: &[ufbx::Vec3],
    face: ufbx::Face,
    point: impl Fn(u32) -> u32,
) -> Result<FacePieces> {
    let (b, n) = (face.index_begin, face.num_indices);
    let mut pieces = FacePieces::default();
    if n < 3 {
        return Ok(pieces);
    }
    if n <= 4 {
        let mut kept: Vec<u32> = Vec::with_capacity(4);
        for c in b..b + n {
            if kept.last().is_none_or(|&k| point(k) != point(c)) {
                kept.push(c);
            }
        }
        if kept.len() > 1 && point(kept[0]) == point(kept[kept.len() - 1]) {
            kept.pop();
        }
        let points: Vec<u32> = kept.iter().map(|&c| point(c)).collect();
        if (0..points.len()).any(|i| points[i + 1..].contains(&points[i])) {
            return Ok(pieces);
        }
        match kept[..] {
            [c0, c1, c2] => pieces.triangles.push([c0, c2, c1]),
            [c0, c1, c2, c3] => pieces.quad = Some([c0, c3, c2, c1]),
            _ => {}
        }
        return Ok(pieces);
    }
    let positions: Vec<[f32; 3]> = (b..b + n)
        .map(|c| vertices[mesh.vertex_indices[c as usize] as usize])
        .map(|p| [-p.x as f32, p.y as f32, p.z as f32])
        .collect();
    let Some(indices) = triangulation::polygon(&positions)? else {
        pieces.discarded = true;
        return Ok(pieces);
    };
    for t in indices.chunks_exact(3) {
        let t = [b + t[0], b + t[1], b + t[2]];
        let p = t.map(&point);
        if p[0] != p[1] && p[1] != p[2] && p[0] != p[2] {
            pieces.triangles.push(t);
        }
    }
    Ok(pieces)
}

/// A face corner: its file corner and welded control point.
pub(super) struct Wedge {
    pub(super) corner: usize,
    pub(super) point: u32,
}

/// A triangle of the final mesh: its submesh, its face corners and generated UV2.
struct TriangleCorners {
    part: usize,
    wedges: [usize; 3],
    uv2: Option<[[f32; 2]; 3]>,
}

/// Quantizes an imported vertex-color channel to 8-bit `Color32` precision and back to
/// normalized `f32`, matching Unity's importer (`Color32` equality during vertex splitting).
pub(super) fn quantize_vertex_color_channel(c: f64) -> f32 {
    let v = c as f32;
    let byte = if v >= 0.0 {
        (v.min(1.0) * 255.0 + 0.5) as u8
    } else {
        0
    };
    f32::from(byte) / 255.0
}

/// The four heaviest finite influences on a skin vertex, mapped to bone indices and renormalized.
/// Unweighted vertices in a skinned mesh receive weight 1.0 on bone 0 (matches Unity 6000.0.71f1).
fn bone_weight(
    skin: &ufbx::SkinDeformer,
    vertex: usize,
    cluster_to_bone: &[Option<usize>],
) -> BoneWeight {
    let mut out = BoneWeight::default();
    let Some(v) = skin.vertices.get(vertex) else {
        out.weights[0] = 1.0;
        return out;
    };
    let mut top = [(0u32, 0.0f64); 4];
    let mut count = 0usize;
    for i in v.weight_begin..v.weight_begin + v.num_weights {
        let w = &skin.weights[i as usize];
        if !w.weight.is_finite() || w.weight <= 0.0 {
            continue;
        }
        let Some(bone) = cluster_to_bone
            .get(w.cluster_index as usize)
            .copied()
            .flatten()
        else {
            continue;
        };
        let entry = (bone as u32, w.weight);
        // Stable descending insertion into the top-4 slots (preserves earlier ties).
        let mut pos = count;
        while pos > 0 && entry.1 > top[pos - 1].1 {
            if pos < 4 {
                top[pos] = top[pos - 1];
            }
            pos -= 1;
        }
        if pos < 4 {
            top[pos] = entry;
            if count < 4 {
                count += 1;
            }
        }
    }
    let total: f64 = top[..count].iter().map(|i| i.1).sum();
    if !total.is_finite() || total <= 0.0 {
        out.weights[0] = 1.0;
        return out;
    }
    for (slot, &(bone, weight)) in top[..count].iter().enumerate() {
        out.bones[slot] = bone as u16;
        out.weights[slot] = (weight / total) as f32;
    }
    out
}
