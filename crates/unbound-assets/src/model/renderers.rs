use super::{
    FileId, MaterialDescription, MaterialImportMode, ModelLod, ModelLodGroup, ModelMaterial,
    ModelMesh, ModelRenderer, ROOT_NODE_NAME, RendererKind, STABLE_ROOT_PATH,
    hierarchy::{Builder, rotate},
    materials, pivots,
    settings::material_remaps,
};
use crate::meta::{FileIdAllocator, FileIdSource, class};
use anyhow::Result;
use std::collections::{HashMap, hash_map::Entry};
use unbound_yaml::Value;

/// Mapping between an FBX `SkinDeformer`'s clusters and the imported bone array.
pub(super) struct SkinBoneMap {
    /// Imported bone node indices (`model.nodes`) in Unity's `SkinnedMeshRenderer.bones` order.
    pub(super) bones: Vec<u32>,
    /// Target bone index in `bones` for each cluster in `skin.clusters` (`None` when skipped).
    pub(super) cluster_to_bone: Vec<Option<usize>>,
}

impl<'a> Builder<'a> {
    /// Renderers and meshes, once all nodes exist (bones may come after the mesh node).
    ///
    /// Mesh file IDs and first-use materials are allocated in the file's depth-first node order
    /// (`self.model.file_order`), matching Unity's mesh creation pass before hierarchy name
    /// sorting; meshes and renderer components are stored in final hierarchy order.
    pub(super) fn add_renderers(
        &mut self,
        scene: &ufbx::Scene,
        ids: &mut FileIdAllocator,
    ) -> Result<()> {
        struct BuiltRenderer {
            mesh: ModelMesh,
            materials: Vec<Option<u32>>,
            bones: Vec<u32>,
            has_skin: bool,
            weights: Vec<f32>,
        }
        // When `meshes.optimizeBones` is false, Unity 6000.0.71f1 gives every skinned mesh in the
        // model the scene's full skeleton bone list in FBX skeleton-attribute order, independent
        // of `sortHierarchyByName` and `animationType` (Legacy/Generic/Humanoid).
        let (scene_bones, scene_bone_slot) = if !self.settings.optimize_bones {
            let mut bones = Vec::with_capacity(scene.bones.len());
            let mut slot = HashMap::with_capacity(scene.bones.len());
            for bone in scene.bones.iter() {
                for node in bone.element.instances.iter() {
                    let Some(&node_idx) = self.node_index.get(&node.element.element_id) else {
                        continue;
                    };
                    if let Entry::Vacant(entry) = slot.entry(node_idx) {
                        entry.insert(bones.len());
                        bones.push(node_idx);
                    }
                }
            }
            (bones, slot)
        } else {
            (Vec::new(), HashMap::new())
        };
        let mut built_renderers: Vec<Option<BuiltRenderer>> =
            (0..self.sources.len()).map(|_| None).collect();
        let file_order = self.model.file_order.clone();
        for index in file_order {
            let index = index as usize;
            let node = self.sources[index];
            let Some(mesh) = node.mesh.as_ref() else {
                continue;
            };
            if mesh.num_triangles == 0 {
                continue;
            }
            // Rig type None imports no skinning: the mesh keeps its file vertices under a
            // MeshRenderer (measured: tests/projects/modelaxis Rigged NoneSwing).
            let raw_skin = mesh
                .skin_deformers
                .iter()
                .find(|s| !s.clusters.is_empty() && self.settings.animation_type != 0)
                .map(|s| s.as_ref());
            let skin_binding: Option<(&ufbx::SkinDeformer, SkinBoneMap)> =
                raw_skin.and_then(|skin| {
                    let map = if self.settings.optimize_bones {
                        let mut bones = Vec::with_capacity(skin.clusters.len());
                        let mut cluster_to_bone = Vec::with_capacity(skin.clusters.len());
                        for cluster in skin.clusters.iter() {
                            if let Some(&node_idx) = cluster
                                .bone_node
                                .as_ref()
                                .and_then(|b| self.node_index.get(&b.element.element_id))
                            {
                                let slot = bones.len();
                                bones.push(node_idx);
                                cluster_to_bone.push(Some(slot));
                            } else {
                                cluster_to_bone.push(None);
                            }
                        }
                        SkinBoneMap {
                            bones,
                            cluster_to_bone,
                        }
                    } else {
                        let cluster_to_bone = skin
                            .clusters
                            .iter()
                            .map(|cluster| {
                                let node_idx = cluster
                                    .bone_node
                                    .as_ref()
                                    .and_then(|b| self.node_index.get(&b.element.element_id))?;
                                scene_bone_slot.get(node_idx).copied()
                            })
                            .collect();
                        SkinBoneMap {
                            bones: scene_bones.clone(),
                            cluster_to_bone,
                        }
                    };
                    // When no bones exist (for example, optimizeBones=false on an FBX with no
                    // skeleton attributes), Unity imports the mesh unskinned (MeshRenderer).
                    (!map.bones.is_empty()).then_some((skin, map))
                });
            let pivot = self.pivots[index].offset();
            let offset = self
                .offsets
                .entry(mesh.element.element_id)
                .or_insert_with(|| pivots::GeometryOffset::of(node, pivot))
                .clone();
            let (built, slots, warning) = self.build_mesh(
                mesh,
                node,
                skin_binding.as_ref().map(|(s, m)| (*s, m)),
                &offset,
            )?;
            let (has_skin, bones) = match skin_binding {
                Some((_, map)) => (true, map.bones),
                None => (false, Vec::new()),
            };
            // The node's own name, also where nodes share it (their GameObjects get unique
            // names, their meshes keep the name and hash with increasing indices in file order;
            // measured: tests/projects/modelfileids).
            let mesh_name = node.element.name.to_string();
            if let Some(warning) = warning {
                self.model
                    .warnings
                    .push(format!("mesh '{mesh_name}': {warning}"));
            }
            let mesh_id = self.asset_id(ids, class::MESH, "Mesh", &mesh_name);
            let model_mesh = ModelMesh {
                name: mesh_name,
                file_id: mesh_id.into(),
                ..built
            };
            let materials = slots
                .into_iter()
                .map(|m| match m {
                    Some(m) => Some(self.material(m)),
                    // An OBJ face without a material uses its mesh group's default one.
                    None if self.obj => {
                        let name = self
                            .obj_meshes
                            .get(mesh.element.typed_id as usize)
                            .map_or("defaultMat".to_string(), |o| o.default_material.clone());
                        Some(self.obj_default_material(name))
                    }
                    // The legacy importer gives a slot without material one named "No Name".
                    None if self.settings.material_import == MaterialImportMode::Legacy => {
                        Some(self.no_name_material())
                    }
                    None => None,
                })
                .collect();
            let weights: Vec<f32> = self
                .blend_channels(mesh)
                .iter()
                .map(|c| {
                    if self.settings.import_deform_percent {
                        (c.weight * 100.0) as f32
                    } else {
                        0.0
                    }
                })
                .collect();
            built_renderers[index] = Some(BuiltRenderer {
                mesh: model_mesh,
                materials,
                bones,
                has_skin,
                weights,
            });
        }
        for (index, built) in built_renderers.into_iter().enumerate() {
            let Some(BuiltRenderer {
                mesh,
                materials,
                bones,
                has_skin,
                weights,
            }) = built
            else {
                continue;
            };
            let mesh_index = self.model.meshes.len() as u32;
            self.model.meshes.push(mesh);
            let is_root = index == 0;
            let key = if is_root {
                ROOT_NODE_NAME.to_string()
            } else {
                self.model.nodes[index].name.clone()
            };
            let path = self.stable_path(index as u32);
            let renderer = if has_skin || !weights.is_empty() {
                let root_bone = self.select_root_bone(index as u32, &bones);
                ModelRenderer {
                    kind: RendererKind::SkinnedMesh,
                    mesh: mesh_index,
                    materials,
                    renderer: self
                        .hierarchy_id(
                            ids,
                            class::SKINNED_MESH_RENDERER,
                            "SkinnedMeshRenderer",
                            &key,
                            &path,
                        )
                        .into(),
                    filter: None,
                    collider: None,
                    bones,
                    root_bone,
                    blend_shape_weights: weights,
                    local_bounds: None,
                    update_when_offscreen: false,
                }
            } else {
                ModelRenderer {
                    kind: RendererKind::Mesh,
                    mesh: mesh_index,
                    materials,
                    renderer: self
                        .hierarchy_id(ids, class::MESH_RENDERER, "MeshRenderer", &key, &path)
                        .into(),
                    filter: Some(
                        self.hierarchy_id(ids, class::MESH_FILTER, "MeshFilter", &key, &path)
                            .into(),
                    ),
                    collider: self.settings.add_colliders.then(|| {
                        self.hierarchy_id(ids, class::MESH_COLLIDER, "MeshCollider", &key, &path)
                            .into()
                    }),
                    bones: Vec::new(),
                    root_bone: None,
                    blend_shape_weights: Vec::new(),
                    local_bounds: None,
                    update_when_offscreen: false,
                }
            };
            self.model.nodes[index].renderer = Some(renderer);
        }
        Ok(())
    }

    /// Selects `SkinnedMeshRenderer.rootBone` matching Unity 6000.0.71f1:
    /// order bones ascending by hierarchy depth (preserving bone-list order on ties), partition
    /// into root subtrees by attaching each bone to the first candidate root that is equal to or
    /// an ancestor of it, stable-sort candidates ascending by bone count and pick the last one,
    /// returning `None` if that root is the renderer's own node.
    fn select_root_bone(&self, renderer_node: u32, bones: &[u32]) -> Option<u32> {
        if bones.is_empty() {
            return None;
        }
        let depth = |mut idx: u32| -> usize {
            let mut d = 0usize;
            while let Some(p) = self.model.nodes[idx as usize].parent {
                d += 1;
                idx = p;
            }
            d
        };
        let is_same_or_descendant = |mut node: u32, ancestor: u32| -> bool {
            loop {
                if node == ancestor {
                    return true;
                }
                let Some(p) = self.model.nodes[node as usize].parent else {
                    return false;
                };
                node = p;
            }
        };
        let mut by_depth: Vec<(usize, u32)> = bones.iter().map(|&b| (depth(b), b)).collect();
        by_depth.sort_by_key(|&(d, _)| d);

        let mut candidates: Vec<(u32, usize)> = Vec::new();
        for (_, bone) in by_depth {
            if let Some(entry) = candidates
                .iter_mut()
                .find(|(root, _)| is_same_or_descendant(bone, *root))
            {
                entry.1 += 1;
            } else {
                candidates.push((bone, 1));
            }
        }
        candidates.sort_by_key(|&(_, count)| count);
        let best = candidates.last().map(|&(root, _)| root)?;
        (best != renderer_node).then_some(best)
    }

    /// The model material for a ufbx material, added on first use.
    fn material(&mut self, material: &ufbx::Material) -> u32 {
        if let Some(&index) = self.material_index.get(&material.element.element_id) {
            return index;
        }
        // Same-name source materials bind the first used embedded material, including
        // its properties (6000.0.71f1 SharedNames and SharedNamesReverse captures).
        if let Some(index) = self.model.materials.iter().position(|m| {
            m.name == material.element.name.as_ref()
                && m.description != MaterialDescription::default()
        }) {
            let index = index as u32;
            self.material_index
                .insert(material.element.element_id, index);
            return index;
        }
        let index = self.model.materials.len() as u32;
        self.material_index
            .insert(material.element.element_id, index);
        self.model.materials.push(ModelMaterial {
            name: material.element.name.to_string(),
            description: if self.obj {
                self.obj_description(Some(material))
            } else {
                materials::describe(material)
            },
            file_id: FileId {
                id: 0,
                source: FileIdSource::Derived,
            },
            remap: None,
        });
        index
    }

    /// One LODGroup on the root for every renderer node named `<anything>_LOD<n>` (case
    /// sensitive), level n. Level i < last switches at 0.25 / 2^i of the screen height, the last
    /// at 0.01; the group's bounds are the levels' renderers' in the root's space (measured:
    /// tests/projects/modelimport).
    pub(super) fn lod_group(&mut self, ids: &mut FileIdAllocator) {
        let mut levels: Vec<Vec<u32>> = Vec::new();
        for (index, node) in self.model.nodes.iter().enumerate() {
            let Some(level) = lod_level(&node.name) else {
                continue;
            };
            if node.renderer.is_none() {
                continue;
            }
            if levels.len() <= level {
                levels.resize(level + 1, Vec::new());
            }
            levels[level].push(index as u32);
        }
        if levels.is_empty() {
            return;
        }
        let (mut min, mut max) = ([f32::MAX; 3], [f32::MIN; 3]);
        for &index in levels.iter().flatten() {
            let node = &self.model.nodes[index as usize];
            let mesh = &self.model.meshes[node.renderer.as_ref().unwrap().mesh as usize];
            for corner in 0..8 {
                let local = [0, 1, 2].map(|axis| {
                    if corner & (1 << axis) == 0 {
                        mesh.bounds_min[axis]
                    } else {
                        mesh.bounds_max[axis]
                    }
                });
                let p = self.to_root(index, local);
                for axis in 0..3 {
                    min[axis] = min[axis].min(p[axis]);
                    max[axis] = max[axis].max(p[axis]);
                }
            }
        }
        let count = levels.len();
        let lods = levels
            .into_iter()
            .enumerate()
            .map(|(i, renderers)| ModelLod {
                screen_relative_height: if i + 1 == count {
                    0.01
                } else {
                    0.25 / (1u32 << i) as f32
                },
                renderers,
            })
            .collect();
        let file_id = self
            .hierarchy_id(
                ids,
                class::LOD_GROUP,
                "LODGroup",
                ROOT_NODE_NAME,
                STABLE_ROOT_PATH,
            )
            .into();
        self.model.lod_group = Some(ModelLodGroup {
            file_id,
            lods,
            local_reference_point: [0, 1, 2].map(|a| (min[a] + max[a]) * 0.5),
            size: (0..3).map(|a| max[a] - min[a]).fold(0.0, f32::max),
        });
    }

    /// A point of node `index`'s space in the root's.
    fn to_root(&self, index: u32, mut p: [f32; 3]) -> [f32; 3] {
        let mut current = Some(index);
        while let Some(i) = current {
            let node = &self.model.nodes[i as usize];
            if node.parent.is_none() {
                break;
            }
            let scaled = [0, 1, 2].map(|a| p[a] * node.scale[a]);
            let rotated = rotate(node.rotation, scaled);
            p = [0, 1, 2].map(|a| rotated[a] + node.position[a]);
            current = node.parent;
        }
        p
    }

    /// An OBJ material's description (`None`: the class defaults); the legacy importer without
    /// sRGB material colors stores the diffuse color gamma-encoded.
    fn obj_description(&self, material: Option<&ufbx::Material>) -> MaterialDescription {
        let mut description = materials::describe_obj(material, self.obj_diffuse, self.mtl);
        if self.settings.material_import == MaterialImportMode::Legacy
            && self.obj_diffuse.is_none()
            && !self.settings.use_srgb_material_color
        {
            if let Some((_, color)) = description
                .vectors
                .iter_mut()
                .find(|(n, _)| n == "DiffuseColor")
            {
                for channel in &mut color[..3] {
                    *channel = if *channel <= 0.0031308 {
                        12.92 * *channel
                    } else {
                        1.055 * channel.powf(1.0 / 2.4) - 0.055
                    };
                }
            }
        }
        description
    }

    /// An OBJ mesh's material for faces without one (`obj_smoothing`): the class defaults, one
    /// per name.
    fn obj_default_material(&mut self, name: String) -> u32 {
        if let Some(index) = self
            .obj_defaults
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, i)| *i)
        {
            return index;
        }
        let index = self.model.materials.len() as u32;
        self.model.materials.push(ModelMaterial {
            name: name.clone(),
            description: self.obj_description(None),
            file_id: FileId {
                id: 0,
                source: FileIdSource::Derived,
            },
            remap: None,
        });
        self.obj_defaults.push((name, index));
        index
    }

    /// The legacy importer's material for slots the file assigns none.
    fn no_name_material(&mut self) -> u32 {
        const NO_NAME: &str = "No Name";
        if let Some(index) = self
            .model
            .materials
            .iter()
            .position(|m| m.name == NO_NAME && m.description == MaterialDescription::default())
        {
            return index as u32;
        }
        self.model.materials.push(ModelMaterial {
            name: NO_NAME.into(),
            description: MaterialDescription::default(),
            file_id: FileId {
                id: 0,
                source: FileIdSource::Derived,
            },
            remap: None,
        });
        self.model.materials.len() as u32 - 1
    }

    /// Material fileIDs (by name) and `externalObjects` remaps.
    pub(super) fn assign_material_ids(&mut self, imp: &Value, ids: &mut FileIdAllocator) {
        let remaps = material_remaps(imp);
        let legacy = self.legacy;
        for material in &mut self.model.materials {
            material.file_id = if legacy {
                ids.id(class::MATERIAL, &material.name, None)
            } else {
                ids.hashed(class::MATERIAL, "Material", &material.name)
            }
            .into();
            material.remap = remaps
                .iter()
                .find(|(name, _)| *name == material.name)
                .map(|(_, r)| *r);
        }
    }
}

/// The level of a node named `<name>_LOD<n>`.
pub(super) fn lod_level(name: &str) -> Option<usize> {
    let (_, digits) = name.rsplit_once("_LOD")?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}
