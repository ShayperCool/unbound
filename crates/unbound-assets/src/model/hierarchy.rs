use super::{
    ImportedModel, ModelNode, ModelSettings, ROOT_NODE_NAME, STABLE_ROOT_PATH, UserProperty,
    UserValue, axes, descriptions, obj_smoothing, pivots,
    take::{apply_pivot_zero_scale, stack_has_trs_keys, unity_rotation},
};
use crate::meta::{FileIdAllocator, FileIdSource, class};
use std::collections::{HashMap, HashSet};
use unbound_compat::{EditorSort, MtlRules};

/// The order `sortHierarchyByName` gives sibling names (matches the Unity 6000.0.71f1 Editor,
/// tests/projects/lightmapuvs Names/Order, Names/OrderFbx and Names/Ties). Names compare byte by
/// byte: ASCII letters without case, other bytes above `9` by value, bytes up to `/` (space, most
/// punctuation) before numbers, and runs of digits as numbers: leading zeros skipped, more digits
/// first decide, then the value (in chunks of eight digits). After the end of either name, the
/// one with more bytes is first (`a01` before `A1`). Names that differ only in ASCII letter case
/// or in where leading zeros sit are equal; the sort leaves those where the Editor's `std::sort`
/// does (`unbound_compat::EditorSort`). Bytes outside ASCII are not measured.
/// The order a node's children take when the importer sorts the hierarchy by name
/// (`sortHierarchyByName`), as indices into `names`: what the importer does after the model's
/// postprocessors ran (matches the Unity 6000.0.71f1 Editor, tests/projects/assetpostprocessors
/// `*.children`: a child added in OnPostprocessModel sorts among the others, a renamed one by its
/// new name).
pub fn hierarchy_name_sort(names: &[&str]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..names.len()).collect();
    EditorSort::LibStdCxx.sort_by(&mut order, |a, b| {
        hierarchy_name_order(names[*a], names[*b]).is_lt()
    });
    order
}

pub(super) fn hierarchy_name_order(a: &str, b: &str) -> std::cmp::Ordering {
    /// Added to the rank of every byte above `9`, so that it ranks after every number: a number
    /// ranks as its value plus `0`, below 2^28 for any chunk of eight digits (also those after a
    /// long number's first, which keep a leading 1).
    const ABOVE_NUMBERS: i64 = 1 << 32;
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let at = |s: &[u8], i: usize| s.get(i).copied().unwrap_or(0);
    // The next element of `s` from `*i`: its rank and, for a number, its count of digits; `long`
    // marks a number longer than eight digits whose next chunk follows.
    let token = |s: &[u8], i: &mut usize, long: &mut bool| -> (i64, i64) {
        let mut c = at(s, *i);
        if c <= b'/' || c > b'9' {
            *i += 1;
            *long = false;
            let rank = if c <= b'/' {
                c as i64
            } else {
                c.to_ascii_lowercase() as i64 + ABOVE_NUMBERS
            };
            return (rank, 0);
        }
        // A chunk after a long number's first keeps its leading zeros.
        let mut n: i64 = if *long { 1 } else { 0 };
        if !*long && c == b'0' {
            while at(s, *i) == b'0' {
                *i += 1;
            }
            c = at(s, *i);
            if !c.is_ascii_digit() {
                return (b'0' as i64, 0);
            }
        }
        let mut count = 0;
        loop {
            if count == 8 {
                let more = (0..)
                    .take_while(|&k| at(s, *i + 8 + k).is_ascii_digit())
                    .count();
                *i += 8;
                *long = true;
                return (n + b'0' as i64, 8 + more as i64);
            }
            n = n * 10 + (at(s, *i + count) - b'0') as i64;
            count += 1;
            if !at(s, *i + count).is_ascii_digit() {
                *i += count;
                *long = false;
                return (n + b'0' as i64, count as i64);
            }
        }
    };
    let (mut i, mut j, mut long_a, mut long_b) = (0, 0, false, false);
    let difference = loop {
        let (rank_a, digits_a) = token(a, &mut i, &mut long_a);
        let (rank_b, digits_b) = token(b, &mut j, &mut long_b);
        if digits_a != digits_b && digits_a != 0 && digits_b != 0 {
            break digits_a - digits_b;
        }
        if rank_a != rank_b {
            break rank_a - rank_b;
        }
        if digits_a != digits_b || rank_a == 0 {
            break j as i64 - i as i64;
        }
    };
    difference.cmp(&0)
}

pub(super) struct Builder<'a> {
    pub(super) settings: &'a ModelSettings,
    pub(super) scale: f32,
    /// Triangles are turned (see `build_mesh`) for a baked handedness-reversing conversion.
    pub(super) reverse_winding: bool,
    /// Active baked axis conversion, applied to animation curves and root motion as well as
    /// imported nodes and meshes.
    pub(super) baked_axes: Option<axes::StaticAxes>,
    /// The file is OBJ.
    pub(super) obj: bool,
    pub(super) name: String,
    pub(super) legacy: bool,
    pub(super) model: ImportedModel,
    /// ufbx node element id → unique GameObject name.
    pub(super) unique_names: HashMap<u32, String>,
    /// ufbx node element id → index in `model.nodes`.
    pub(super) node_index: HashMap<u32, u32>,
    /// The ufbx node of each of `model.nodes`.
    pub(super) sources: Vec<&'a ufbx::Node>,
    /// Each of `model.nodes`' placement (see `pivots`).
    pub(super) pivots: Vec<pivots::Placement>,
    /// ufbx mesh element id → the offset baked into it (its first node's).
    pub(super) offsets: HashMap<u32, pivots::GeometryOffset>,
    /// ufbx material element id → index in `model.materials`.
    pub(super) material_index: HashMap<u32, u32>,
    pub(super) obj_diffuse: Option<&'a ufbx::Texture>,
    /// What an OBJ gives each mesh beyond the loader (`obj_smoothing`: smoothing groups, which
    /// ufbx keeps only as smooth or not, and the default material), by the mesh's typed ID.
    pub(super) obj_meshes: Vec<obj_smoothing::ObjMesh>,
    /// FBX smoothing masks per face corner (`fbx_smoothing`), indexed by the mesh's typed ID.
    pub(super) fbx_smoothing: Vec<Option<Vec<u32>>>,
    /// How the release reads MTL statements.
    pub(super) mtl: &'static MtlRules,
    /// The OBJ default materials made so far, by name.
    pub(super) obj_defaults: Vec<(String, u32)>,
    /// With animation import, nodes rest in the first take's pose at its start, not in the file's
    /// static transforms, which can hold another frame's pose (measured, tests/projects/modelclips
    /// and tests/projects/humanoid).
    pub(super) rest_pose: Option<(&'a ufbx::AnimStack, f64)>,
}

/// The ID of a hierarchy object (`key`: `//RootNode` for the root, else the node's name;
/// `path`: its GameObject's stable path, see `Builder::stable_path`): the meta's, else by the
/// meta's layout and `fileIdsGeneration`.
pub(super) fn hierarchy_id(
    ids: &mut FileIdAllocator,
    legacy: bool,
    generation: i64,
    class_id: i32,
    class_name: &str,
    key: &str,
    path: &str,
) -> (i64, FileIdSource) {
    if legacy {
        return ids.id(class_id, key, None);
    }
    if generation == 1 {
        return ids.hashed(class_id, class_name, key);
    }
    if class_id == class::GAME_OBJECT {
        ids.hashed(class_id, class_name, path)
    } else {
        ids.hashed(class_id, class_name, &format!("{path}/{class_name}"))
    }
}

/// The user properties of a node, in `order` (the names in the file's order) when given, else in
/// ufbx's (by name).
pub(super) fn node_user_properties(
    node: &ufbx::Node,
    order: Option<&[String]>,
) -> Vec<UserProperty> {
    let mut properties: Vec<UserProperty> = node
        .element
        .props
        .props
        .iter()
        .filter(|p| (p.flags & ufbx::PropFlags::USER_DEFINED).any())
        .filter_map(|p| {
            let v = &p.value_vec4;
            // A colour channel as Unity stores it: rounded to 8 bits.
            let byte = |c: f64| ((c.clamp(0.0, 1.0) * 255.0 + 0.5).floor() / 255.0) as f32;
            let value = match p.type_ {
                ufbx::PropType::Boolean => UserValue::Bool(p.value_int != 0),
                ufbx::PropType::Integer => UserValue::Int(p.value_int as i32),
                ufbx::PropType::Number => UserValue::Float(v.x as f32),
                ufbx::PropType::String => UserValue::String(p.value_str.to_string()),
                ufbx::PropType::Vector
                | ufbx::PropType::Translation
                | ufbx::PropType::Rotation
                | ufbx::PropType::Scaling => {
                    UserValue::Vector([v.x as f32, v.y as f32, v.z as f32, 0.0])
                }
                ufbx::PropType::Color => UserValue::Color([byte(v.x), byte(v.y), byte(v.z), 1.0]),
                ufbx::PropType::ColorWithAlpha => {
                    UserValue::Color([byte(v.x), byte(v.y), byte(v.z), byte(v.w)])
                }
                // A type ufbx does not name (`float`): by the value the file gives.
                ufbx::PropType::Unknown => {
                    let has = |flag: ufbx::PropFlags| (p.flags & flag).any();
                    if has(ufbx::PropFlags::VALUE_STR) {
                        UserValue::String(p.value_str.to_string())
                    } else if has(ufbx::PropFlags::VALUE_VEC3) || has(ufbx::PropFlags::VALUE_VEC4) {
                        UserValue::Vector([v.x as f32, v.y as f32, v.z as f32, 0.0])
                    } else if has(ufbx::PropFlags::VALUE_REAL) {
                        UserValue::Float(v.x as f32)
                    } else if has(ufbx::PropFlags::VALUE_INT) {
                        UserValue::Int(p.value_int as i32)
                    } else {
                        return None;
                    }
                }
                _ => return None,
            };
            Some(UserProperty {
                name: p.name.to_string(),
                value,
            })
        })
        .collect();
    if let Some(order) = order {
        properties.sort_by_key(|p| {
            order
                .iter()
                .position(|n| *n == p.name)
                .unwrap_or(usize::MAX)
        });
    }
    properties
}

/// The names of each node's properties in the file's order, by element id (from the file's
/// DOM: a node's `Properties70` entries).
pub(super) fn property_order(scene: &ufbx::Scene) -> HashMap<u32, Vec<String>> {
    let mut order = HashMap::new();
    for node in scene.nodes.iter() {
        let Some(dom) = node.element.dom_node.as_ref() else {
            continue;
        };
        let Some(props) = dom
            .children
            .iter()
            .find(|c| c.name.as_ref() == "Properties70")
        else {
            continue;
        };
        let names = props
            .children
            .iter()
            .filter_map(|p| p.values.first().map(|v| v.value_str.to_string()))
            .collect();
        order.insert(node.element.element_id, names);
    }
    order
}

impl<'a> Builder<'a> {
    /// The ID of a hierarchy object (see [`hierarchy_id`]).
    pub(super) fn hierarchy_id(
        &self,
        ids: &mut FileIdAllocator,
        class_id: i32,
        class_name: &str,
        key: &str,
        path: &str,
    ) -> (i64, FileIdSource) {
        hierarchy_id(
            ids,
            self.legacy,
            self.settings.file_ids_generation,
            class_id,
            class_name,
            key,
            path,
        )
    }

    /// A node's hierarchy path under `fileIdsGeneration: 2`: [`STABLE_ROOT_PATH`], then the
    /// unique names of its ancestors below the root and its own, each after a `/`.
    pub(super) fn stable_path(&self, index: u32) -> String {
        let below = self.path_of(index);
        if below.is_empty() {
            STABLE_ROOT_PATH.to_string()
        } else {
            format!("{STABLE_ROOT_PATH}/{below}")
        }
    }

    /// The ID of a named asset (mesh, material, clip): Unity's hash of its class and name.
    pub(super) fn asset_id(
        &self,
        ids: &mut FileIdAllocator,
        class_id: i32,
        class_name: &str,
        name: &str,
    ) -> (i64, FileIdSource) {
        if self.legacy {
            ids.id(class_id, name, None)
        } else {
            ids.hashed(class_id, class_name, name)
        }
    }

    /// Resolves duplicate node names across the imported hierarchy before single-root collapsing
    /// and name sorting (matches the Unity 6000.0.71f1 Editor, tests/projects/modeldupsplit).
    ///
    /// - Strategy `0` (global, default when omitted for importer `serializedVersion <= 21201`):
    ///   repeatedly collects all nodes in depth-first file order, stable-sorts by
    ///   `(name, depth, parent_path)`, and appends ` 1`, ` 2`, ... to consecutive identical names
    ///   (starting from an empty initial previous name, so empty node names become `" 1"`, `" 2"`)
    ///   until no collisions remain.
    /// - Strategy `1` (sibling-only, default): replaces empty node names with `" "` and
    ///   deduplicates each parent's direct children independently; the first occurrence keeps its
    ///   name and later duplicates receive the lowest unused ` 1`, ` 2`, ... suffix in reverse
    ///   sibling order.
    pub(super) fn assign_unique_names(&mut self, scene_root: &ufbx::Node) {
        if self.settings.node_name_collision_strategy == 0 {
            self.assign_unique_names_global(scene_root);
        } else {
            self.assign_unique_names_local(scene_root);
        }
    }

    fn assign_unique_names_local(&mut self, parent: &ufbx::Node) {
        fn local_base(node: &ufbx::Node) -> &str {
            let raw = node.element.name.as_ref();
            if raw.is_empty() { " " } else { raw }
        }
        if parent.children.len() < 2 {
            for child in parent.children.iter() {
                self.unique_names
                    .insert(child.element.element_id, local_base(child).to_string());
            }
        } else {
            let mut seen: HashSet<String> = HashSet::with_capacity(parent.children.len());
            let mut duplicates: Vec<&ufbx::Node> = Vec::new();
            for child in parent.children.iter() {
                let base = local_base(child).to_string();
                if seen.insert(base.clone()) {
                    self.unique_names.insert(child.element.element_id, base);
                } else {
                    duplicates.push(child.as_ref());
                }
            }
            if !duplicates.is_empty() {
                use std::fmt::Write as _;
                let mut next_suffix: HashMap<&str, usize> = HashMap::new();
                let mut candidate = String::new();
                for child in duplicates.into_iter().rev() {
                    let base = local_base(child);
                    let suffix = next_suffix.entry(base).or_insert(1);
                    loop {
                        candidate.clear();
                        let _ = write!(&mut candidate, "{base} {suffix}");
                        *suffix += 1;
                        if !seen.contains(candidate.as_str()) {
                            let chosen = candidate.clone();
                            seen.insert(chosen.clone());
                            self.unique_names.insert(child.element.element_id, chosen);
                            break;
                        }
                    }
                }
            }
        }
        for child in parent.children.iter() {
            self.assign_unique_names_local(child.as_ref());
        }
    }

    fn assign_unique_names_global(&mut self, scene_root: &ufbx::Node) {
        struct Entry {
            element_id: u32,
            parent: Option<usize>,
            depth: u32,
            name: String,
        }
        fn collect(
            children: &[ufbx::Ref<ufbx::Node>],
            parent: Option<usize>,
            depth: u32,
            out: &mut Vec<Entry>,
        ) {
            for child in children.iter() {
                let idx = out.len();
                out.push(Entry {
                    element_id: child.element.element_id,
                    parent,
                    depth,
                    name: child.element.name.to_string(),
                });
                collect(&child.children, Some(idx), depth + 1, out);
            }
        }
        let mut entries = Vec::new();
        collect(&scene_root.children, None, 0, &mut entries);
        if entries.is_empty() {
            return;
        }
        let mut parent_paths: Vec<String> = vec![String::new(); entries.len()];
        let mut order: Vec<usize> = Vec::with_capacity(entries.len());
        loop {
            for i in 0..entries.len() {
                if let Some(p) = entries[i].parent {
                    let (before, rest) = parent_paths.split_at_mut(i);
                    let path = &mut rest[0];
                    path.clear();
                    path.push_str(&before[p]);
                    path.push('/');
                    path.push_str(&entries[p].name);
                } else {
                    parent_paths[i].clear();
                }
            }
            order.clear();
            order.extend(0..entries.len());
            order.sort_by(|&a, &b| {
                entries[a]
                    .name
                    .as_bytes()
                    .cmp(entries[b].name.as_bytes())
                    .then_with(|| entries[a].depth.cmp(&entries[b].depth))
                    .then_with(|| parent_paths[a].as_bytes().cmp(parent_paths[b].as_bytes()))
            });
            let mut had_collision = false;
            let mut prev_name = String::new();
            let mut counter = 0usize;
            for &idx in &order {
                let collides = entries[idx].name == prev_name;
                prev_name.clear();
                prev_name.push_str(&entries[idx].name);
                if collides {
                    counter += 1;
                    use std::fmt::Write as _;
                    let _ = write!(&mut entries[idx].name, " {counter}");
                    had_collision = true;
                } else {
                    counter = 0;
                }
            }
            if !had_collision {
                break;
            }
        }
        for entry in entries {
            self.unique_names.insert(entry.element_id, entry.name);
        }
    }

    pub(super) fn add_node(
        &mut self,
        node: &'a ufbx::Node,
        parent: Option<u32>,
        ids: &mut FileIdAllocator,
    ) {
        let is_root = parent.is_none();
        let (name, key) = if is_root {
            (self.name.clone(), ROOT_NODE_NAME.to_string())
        } else {
            let name = self.unique_names[&node.element.element_id].clone();
            (name.clone(), name)
        };
        let path = match parent {
            None => STABLE_ROOT_PATH.to_string(),
            Some(p) => format!("{}/{name}", self.stable_path(p)),
        };
        let game_object = self.hierarchy_id(ids, class::GAME_OBJECT, "GameObject", &key, &path);
        let transform = self.hierarchy_id(ids, class::TRANSFORM, "Transform", &key, &path);
        let evaluated;
        let t = match self.rest_pose {
            Some((stack, time)) => {
                evaluated = ufbx::evaluate_transform(&stack.anim, node, time);
                &evaluated
            }
            None => &node.local_transform,
        };
        let index = self.model.nodes.len() as u32;
        self.node_index.insert(node.element.element_id, index);
        self.sources.push(node);
        // Rig type None imports no skinning, so a skinned mesh's node is placed like any other
        // (measured: tests/projects/modelaxis Rigged NoneMeshRp).
        let placement = pivots::Placement::of(node, self.settings.animation_type != 0);
        self.pivots.push(placement);
        let parent_offset = parent.map_or(pivots::ZERO, |p| self.pivots[p as usize].offset());
        let mut scale = [t.scale.x as f32, t.scale.y as f32, t.scale.z as f32];
        let mut rotation = unity_rotation(t.rotation);
        // When FBX pivot or rotation-order conversion runs on a node (including axis-permuting
        // Bake Axis Conversion that changes XYZ to a non-XYZ Euler order before pivot reset):
        // - If the node has no keyed TRS curves in the rest-pose stack, near-zero rest scale
        //   components within 1e-6 of zero are replaced with 1.0 (matches Unity 6000.0.71f1,
        //   tests/projects/modelbakeaxis ZupRh_ZeroBone_Baked / ZupRh_ZeroBoneNoPivot_Baked).
        // - If the node has keyed TRS curves in the rest-pose stack, conversion resamples from
        //   the unclamped curves/defaults, so an all-zero scale stays zero and collapses the
        //   decomposed rotation to identity (ZupRh_ZeroBoneAnim_Unbaked / ZupRh_ZeroBoneAnim_Baked).
        if !self.obj && self.node_converts_pivots(node) {
            let has_keys = self
                .rest_pose
                .is_some_and(|(stack, _)| stack_has_trs_keys(stack, node));
            apply_pivot_zero_scale(has_keys, t.scale, &mut rotation, &mut scale);
        }
        self.model.nodes.push(ModelNode {
            name,
            parent,
            children: Vec::new(),
            position: self.position(placement.position(t, parent_offset)),
            rotation,
            scale,
            game_object: game_object.into(),
            transform: transform.into(),
            renderer: None,
            camera: None,
            light: None,
        });
        if let Some(parent) = parent {
            self.model.nodes[parent as usize].children.push(index);
        }
        let mut children: Vec<&'a ufbx::Node> = node.children.iter().map(|c| c.as_ref()).collect();
        if self.settings.sort_hierarchy_by_name {
            let names = &self.unique_names;
            EditorSort::LibStdCxx.sort_by(&mut children, |a, b| {
                hierarchy_name_order(&names[&a.element.element_id], &names[&b.element.element_id])
                    .is_lt()
            });
        }
        for child in children {
            self.add_node(child, Some(index), ids);
        }
    }

    /// Attaches imported `Camera` and `Light` components (and their descriptions) to nodes whose
    /// source FBX node carries a camera or light attribute, when the corresponding importer
    /// setting is enabled.
    pub(super) fn add_cameras_and_lights(
        &mut self,
        ids: &mut FileIdAllocator,
        unit_scale_factor: f32,
    ) {
        for index in 0..self.sources.len() {
            let source = self.sources[index];
            let node = &self.model.nodes[index];
            let is_root = node.parent.is_none();
            let key = if is_root {
                ROOT_NODE_NAME.to_string()
            } else {
                node.name.clone()
            };
            let path = self.stable_path(index as u32);
            let camera = if self.settings.import_cameras {
                source.camera.as_deref().map(|cam| {
                    let fid = self.hierarchy_id(ids, class::CAMERA, "Camera", &key, &path);
                    descriptions::extract_camera(
                        cam,
                        self.scale,
                        unit_scale_factor,
                        self.settings.import_physical_cameras,
                        fid.into(),
                    )
                })
            } else {
                None
            };
            let light = if self.settings.import_lights {
                source.light.as_deref().map(|light| {
                    let fid = self.hierarchy_id(ids, class::LIGHT, "Light", &key, &path);
                    descriptions::extract_light(light, self.scale, fid.into())
                })
            } else {
                None
            };
            let node = &mut self.model.nodes[index];
            node.camera = camera;
            node.light = light;
        }
    }

    /// The imported nodes depth first in the file's child order.
    pub(super) fn file_order(&self, root: &ufbx::Node) -> Vec<u32> {
        let mut order = Vec::with_capacity(self.model.nodes.len());
        let mut stack = vec![root];
        while let Some(node) = stack.pop() {
            let Some(&index) = self.node_index.get(&node.element.element_id) else {
                continue;
            };
            order.push(index);
            stack.extend(node.children.iter().rev().map(|c| c.as_ref()));
        }
        order
    }

    /// The path a clip binds a node by: the names below the root, joined by `/`.
    pub(super) fn path_of(&self, index: u32) -> String {
        let mut names = Vec::new();
        let mut at = Some(index);
        while let Some(i) = at {
            let node = &self.model.nodes[i as usize];
            if node.parent.is_none() {
                break;
            }
            names.push(node.name.as_str());
            at = node.parent;
        }
        names.reverse();
        names.join("/")
    }

    /// Node `index`'s GameObject position (FBX space) for its transform `t` (see `pivots`).
    pub(super) fn placed(&self, index: u32, t: &ufbx::Transform) -> ufbx::Vec3 {
        let parent = self.model.nodes.get(index as usize).and_then(|n| n.parent);
        let parent = parent.map_or(pivots::ZERO, |p| self.pivots[p as usize].offset());
        self.pivots[index as usize].position(t, parent)
    }

    /// The node or its parent is placed away from its FBX origin, so its position depends on
    /// its rotation and scale as well as its translation.
    pub(super) fn pivoted(&self, index: u32) -> bool {
        let parent = self.model.nodes[index as usize].parent;
        let has_scaling_pivot =
            ufbx::find_prop(&self.sources[index as usize].element.props, "ScalingPivot")
                .is_some_and(|p| {
                    p.value_vec4.x != 0.0 || p.value_vec4.y != 0.0 || p.value_vec4.z != 0.0
                });
        self.pivots[index as usize].moves()
            || has_scaling_pivot
            || parent.is_some_and(|p| self.pivots[p as usize].shifts_children())
    }

    /// A position in Unity's space, scaled.
    pub(super) fn position(&self, v: ufbx::Vec3) -> [f32; 3] {
        [
            -v.x as f32 * self.scale,
            v.y as f32 * self.scale,
            v.z as f32 * self.scale,
        ]
    }

    pub(super) fn baked_position(&self, p: [f32; 3]) -> [f32; 3] {
        match self.baked_axes {
            Some(conv) => conv.vector(p),
            None => p,
        }
    }

    pub(super) fn baked_rotation(&self, q: [f32; 4]) -> [f32; 4] {
        match self.baked_axes {
            Some(conv) => axes::normalize_quat(conv.baked_rotation(q)),
            None => q,
        }
    }

    pub(super) fn baked_scale(&self, s: [f32; 3]) -> [f32; 3] {
        match self.baked_axes {
            Some(conv) => conv.baked_scale(s),
            None => s,
        }
    }

    /// Whether FBX pivot or rotation-order matrix conversion runs on `node` itself during import
    /// preprocessing (parent pivot shifts only offset a child's translation and do not run matrix
    /// conversion on the child).
    pub(super) fn node_converts_pivots(&self, node: &ufbx::Node) -> bool {
        if node.is_root {
            return false;
        }
        let rotation_active = ufbx::find_prop(&node.element.props, "RotationActive")
            .is_some_and(|p| p.value_int != 0);
        let converts_order = match self.baked_axes {
            Some(conv) => conv.converts_rotation_order(node.rotation_order, rotation_active),
            None => rotation_active && node.rotation_order != ufbx::RotationOrder::Xyz,
        };
        if converts_order {
            return true;
        }
        let has_vec = |name: &str| {
            ufbx::find_prop(&node.element.props, name).is_some_and(|p| {
                p.value_vec4.x != 0.0 || p.value_vec4.y != 0.0 || p.value_vec4.z != 0.0
            })
        };
        has_vec("RotationPivot")
            || has_vec("ScalingPivot")
            || has_vec("RotationOffset")
            || has_vec("ScalingOffset")
            || (rotation_active && (has_vec("PreRotation") || has_vec("PostRotation")))
    }

    /// An affine ufbx matrix in Unity's space (mirrored on X, translation scaled), column-major.
    /// The node's rest-pose world matrix has no inverse: a scale component of it or an ancestor
    /// is zero (a hierarchy of translations, rotations and scales is singular only so).
    pub(super) fn singular_rest_pose(&self, index: u32) -> bool {
        let mut at = Some(index);
        while let Some(i) = at {
            let node = &self.model.nodes[i as usize];
            if node
                .scale
                .iter()
                .any(|&s| f64::from(s).abs() < f64::MIN_POSITIVE)
            {
                return true;
            }
            at = node.parent;
        }
        false
    }

    pub(super) fn matrix(&self, m: &ufbx::Matrix) -> [f32; 16] {
        let s = self.scale as f64;
        // F·M·F with F = diag(-1, 1, 1): entries mixing x with y/z change sign.
        [
            m.m00,
            -m.m10,
            -m.m20,
            0.0, //
            -m.m01,
            m.m11,
            m.m21,
            0.0, //
            -m.m02,
            m.m12,
            m.m22,
            0.0, //
            -m.m03 * s,
            m.m13 * s,
            m.m23 * s,
            1.0,
        ]
        .map(|v| v as f32)
    }
}

/// `v` rotated by the unit quaternion `q` (`x, y, z, w`).
pub(super) fn quat_mul(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    let [x1, y1, z1, w1] = a;
    let [x2, y2, z2, w2] = b;
    [
        w1 * x2 + x1 * w2 + y1 * z2 - z1 * y2,
        w1 * y2 - x1 * z2 + y1 * w2 + z1 * x2,
        w1 * z2 + x1 * y2 - y1 * x2 + z1 * w2,
        w1 * w2 - x1 * x2 - y1 * y2 - z1 * z2,
    ]
}

pub(super) fn rotate(q: [f32; 4], v: [f32; 3]) -> [f32; 3] {
    let u = [q[0], q[1], q[2]];
    let cross = |a: [f32; 3], b: [f32; 3]| {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    };
    let t = cross(u, v).map(|c| 2.0 * c);
    let c = cross(u, t);
    [0, 1, 2].map(|a| v[a] + q[3] * t[a] + c[a])
}

/// Whether the node's default attribute (the one `DefaultAttributeIndex` selects, none when it is
/// absent or -1) is a skeleton. The FBX SDK reads a node's type from it; a node can have attributes
/// without a default one.
pub(super) fn default_attribute_is_bone(node: &ufbx::Node) -> bool {
    let index = node
        .element
        .props
        .find_prop("DefaultAttributeIndex")
        .map_or(-1, |p| p.value_int);
    usize::try_from(index)
        .ok()
        .and_then(|i| node.all_attribs.get(i))
        .is_some_and(|attrib| attrib.type_ == ufbx::ElementType::Bone)
}
