use super::{
    ANIMATION, ImportedModel, MaterialImportMode, ModelReadError, ModelSettings, NormalMode,
    ROOT_NODE_NAME, STABLE_ROOT_PATH, axes, blend,
    clips::ANIMATION_COMPRESSION_REDUCTION_AND_COMPRESSION,
    collada, descriptions, fbx_smoothing,
    hierarchy::{Builder, default_attribute_is_bone, node_user_properties, property_order},
    obj_groups, obj_smoothing, rotation_packing, skinned_bounds,
    take::{importer_sign, take_span},
};
use crate::{
    Importer, asset_name,
    meta::{FileIdAllocator, FileIdTable, class, importer, int},
};
use anyhow::{Result, anyhow};
use std::{collections::HashMap, path::Path};
use unbound_compat::MtlRules;
use unbound_compat::UnityVersion;
use unbound_yaml::Value;

/// The model importer, with the release's reading of OBJ material libraries and the Editor
/// installation's Blender export script (see [`blend`]).
#[derive(Debug, Clone)]
pub struct ModelImporter {
    pub mtl: &'static MtlRules,
    /// The installation's `Tools/Unity-BlenderToFBX.py`, which converts `.blend` files.
    pub blender_script: Option<std::path::PathBuf>,
}

impl ModelImporter {
    pub fn for_release(version: &UnityVersion) -> Self {
        Self {
            mtl: MtlRules::of(version),
            blender_script: None,
        }
    }

    /// With the Blender export script of the installation whose data directory is `data`.
    pub fn with_installation(mut self, data: &Path) -> Self {
        self.blender_script = Some(data.join(blend::EXPORT_SCRIPT));
        self
    }
}

impl Default for ModelImporter {
    /// The importer of the default release (the 6000.0 family).
    fn default() -> Self {
        Self::for_release(&UnityVersion::new(6000, 0, 0))
    }
}

impl Importer for ModelImporter {
    type Output = ImportedModel;
    const KIND: &'static str = "models";
    // 60: `addColliders` gives every mesh node a MeshCollider.
    // 61: the nodes' FBX user properties, the root node's name and the fileID table are kept.
    // 62: OBJ bindings a missing or incomplete material library does not resolve are dropped.
    // (`.blend` files, imported since, had no entries before: their key also holds Blender's.)
    // 64: a file whose content does not read imports as an empty file of its format (`read_error`).
    // 65: `source_avatar` also reads Unity 6000.0 `lastHumanDescriptionAvatarSource`.
    // 66: FBX cameras, lights, CameraDescription/LightDescription, takes, and animated user properties.
    // 67: sliced native animated user-property curves and warnings for animated camera/light properties.
    // 68: sequential floating-point summation in lightmap UV parametrization, metrics, and chart packing.
    // 69: stop after the first opposite-winding neighbor per half-edge and guard fan walks on non-manifold meshes.
    // 70: drop empty/0-key/out-of-span AnimationCurveNodes, apply removeConstantScaleCurves, and use rest Lcl defaults for unkeyed translation/scale axes.
    // 71: humanoid auto-mapping and extra-root settings.
    // 72: match Unity 6000.0.71f1 nodeNameCollisionStrategy (0/1, empty names, 21201 boundary), file-order mesh asset IDs, pre-scale MikkTSpace + robust tangent normalization, and 8-bit vertex-color quantization before splitting.
    // 73: FBX Bake Axis Conversion for animations, skinning, and blend shapes; shared calculated blend-shape normals and MikkTSpace tangents; per-vertex blend-shape skinned bounds; unkeyed near-zero rest scale clamping during pivot/rotation-order conversion.
    // 74: load FBX smoothing groups when calculating blend-shape normals with imported base normals; normalize imported blend-shape normals before delta subtraction; scope zero-scale pivot conversion to node-local pivots and collapse keyed zero-scale rotations to identity; compute smooth slopes on MotionT/MotionQ curves.
    // 75: match Unity 6000.0.71f1 ModelImporter.isReadable serializedVersion >= 19300 and unversioned default.
    // 76: rescale mismatched humanDescription.skeleton positions against meshes.globalScale on import.
    // 77: remove stale humanoid retargeting warning; expand single-key FBX curves to a 1-frame span and match Unity 6000.0.71f1 0-frame take clip handling.
    // 78: upgrade legacy ModelImporter copyAvatar (serializedVersion <= 26) into avatarSetup, apply Humanoid/None/Legacy avatarSetup consistency, and only add root Animator when avatarSetup == 1 (CreateFromThisModel).
    // 79: retain normalized humanDescription for CopyFromOther (avatarSetup == 2) humanoid animation clips.
    // 80: support partial-take humanoid FBX clips via full-take muscle conversion and clip-range slicing.
    // 81: honor meshes.optimizeBones (shared FBX skeleton bone list, identity bind poses for unclustered bones, remapped boneWeights) and match Unity 6000.0.71f1 SkinnedMeshRenderer.rootBone selection.
    // 82: treat missing humanDescription.globalScale (serializedVersion < 3) as unset rather than 1.0 when normalizing skeleton positions.
    // 83: expose ModelImporter meshes.meshCompression (0=Off, 1=Low, 2=Medium, 3=High) on ModelSettings.
    const VERSION: u32 = 83;

    fn dependencies(&self, source: &Path) -> Result<Vec<std::path::PathBuf>> {
        if !source
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("obj"))
        {
            return Ok(Vec::new());
        }
        let bytes = std::fs::read(source)?;
        Ok(obj_material_libraries(source, &bytes))
    }

    fn import(&self, source: &Path, bytes: &[u8], meta: &Value) -> Result<ImportedModel> {
        import_with(self, source, bytes, meta)
    }

    fn options_key(&self) -> String {
        self.mtl.name.to_string()
    }

    fn source_key(&self, source: &Path) -> Result<String> {
        Ok(if blend::is_blend(source) {
            blend::conversion_key(self.blender_script.as_deref())
        } else {
            String::new()
        })
    }
}

/// The material libraries an OBJ file names, in order, for dependency hashing and loading: every
/// file of every `mtllib` statement (measured, tests/projects/objmissingmtl TwoLib1 and MultiLine1:
/// the Editor reads them all). A statement's files are separated by whitespace, unless the whole
/// rest of the line names a file that exists (a name with spaces; unmeasured).
pub(super) fn obj_material_libraries(source: &Path, bytes: &[u8]) -> Vec<std::path::PathBuf> {
    let dir = source.parent().unwrap_or(Path::new("."));
    let text = String::from_utf8_lossy(bytes);
    let mut libraries = Vec::new();
    for (keyword, rest) in text.lines().filter_map(obj_statement) {
        if keyword != "mtllib" || rest.is_empty() {
            continue;
        }
        let whole = dir.join(rest.replace('\\', "/"));
        if whole.is_file() {
            libraries.push(whole);
            continue;
        }
        libraries.extend(
            rest.split_whitespace()
                .map(|name| dir.join(name.replace('\\', "/"))),
        );
    }
    libraries
}

/// The keyword of an OBJ or MTL statement and the rest of its line, without a trailing comment.
fn obj_statement(line: &str) -> Option<(&str, &str)> {
    let line = line.trim().trim_start_matches('\u{feff}');
    let (keyword, rest) = line.split_once(char::is_whitespace)?;
    let end = rest
        .char_indices()
        .find_map(|(i, c)| {
            (c == '#' && (i == 0 || rest[..i].ends_with(char::is_whitespace))).then_some(i)
        })
        .unwrap_or(rest.len());
    Some((keyword, rest[..end].trim()))
}

/// The material names `libraries` define (files that do not exist define none), each with the
/// text of its first definition: the Editor takes a name's first definition (measured,
/// tests/projects/objmissingmtl TwoLib1 and MultiLine1: Red keeps the first library's color).
pub(super) fn obj_library_definitions(
    libraries: &[std::path::PathBuf],
) -> Result<Vec<(String, String)>> {
    let mut definitions: Vec<(String, String)> = Vec::new();
    for library in libraries {
        let bytes = match std::fs::read(library) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => {
                return Err(anyhow!(
                    "reading the material library {}: {e}",
                    library.display()
                ));
            }
        };
        let text = String::from_utf8_lossy(&bytes);
        let mut current: Option<usize> = None;
        for line in text.lines() {
            if let Some(("newmtl", name)) = obj_statement(line) {
                current = if definitions.iter().any(|(n, _)| n == name) {
                    None
                } else {
                    definitions.push((name.to_string(), String::new()));
                    Some(definitions.len() - 1)
                };
            }
            if let Some(index) = current {
                definitions[index].1.push_str(line);
                definitions[index].1.push('\n');
            }
        }
    }
    Ok(definitions)
}

/// Whether an OBJ file that names material libraries loses its material bindings: its faces bind
/// materials (`usemtl`) and its libraries (`defined`: the names they define) do not define every one
/// of them, a missing library defining none. The Unity 6000.0.71f1 Editor then imports every face
/// without a material, each mesh with its group's default material (tests/projects/objmissingmtl
/// Missing*, Derived, Undefined1; Mixed1: one undefined binding drops the defined one too; Groups1:
/// for every mesh of the file). Names that differ only in case are unmeasured; a file without a
/// library keeps its bindings (unmeasured).
pub(super) fn obj_bindings_dropped(bytes: &[u8], defined: &[(String, String)]) -> bool {
    let text = String::from_utf8_lossy(bytes);
    text.lines()
        .filter_map(obj_statement)
        .filter(|(keyword, _)| *keyword == "usemtl")
        .any(|(_, name)| !defined.iter().any(|(n, _)| n == name))
}

/// An OBJ file's text with its `usemtl` statements made comments (lines and their places kept).
pub(super) fn obj_without_bindings(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len() + 64);
    for line in bytes.split_inclusive(|b| *b == b'\n') {
        let text = String::from_utf8_lossy(line);
        if obj_statement(&text).is_some_and(|(keyword, _)| keyword == "usemtl") {
            out.push(b'#');
        }
        out.extend_from_slice(line);
    }
    out
}

/// Imports a model with `mtl`'s rules, its siblings ordered as this OS's Editor orders them.
pub fn import_model(
    source: &Path,
    bytes: &[u8],
    meta: &Value,
    mtl: &'static MtlRules,
) -> Result<ImportedModel> {
    let importer = ModelImporter {
        mtl,
        blender_script: None,
    };
    import_with(&importer, source, bytes, meta)
}

fn import_with(
    rules: &ModelImporter,
    source: &Path,
    bytes: &[u8],
    meta: &Value,
) -> Result<ImportedModel> {
    let mtl = rules.mtl;
    // A `.blend` file is the FBX Blender writes for it (see `blend`); a `.dae` file is converted
    // from Collada XML to an in-memory FBX 7.4 document (see `collada`).
    let converted = if blend::is_blend(source) {
        Some(blend::convert(source, rules.blender_script.as_deref())?)
    } else if collada::is_dae(source) {
        collada::convert(bytes).ok()
    } else {
        None
    };
    let bytes = converted.as_deref().unwrap_or(bytes);
    let settings = ModelSettings::read(meta);
    let imp = importer(meta, "ModelImporter");
    let is_obj = source
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("obj"));
    let filename = source.to_string_lossy();
    // An OBJ file's material libraries (see `obj_material_libraries`); bindings they do not resolve
    // are dropped (see `obj_bindings_dropped`), decided on the file as written.
    let libraries = if is_obj {
        obj_material_libraries(source, bytes)
    } else {
        Vec::new()
    };
    let definitions = obj_library_definitions(&libraries)?;
    let unbound = (is_obj && !libraries.is_empty() && obj_bindings_dropped(bytes, &definitions))
        .then(|| obj_without_bindings(bytes));
    let bytes = unbound.as_deref().unwrap_or(bytes);
    // An OBJ file is read as the meshes its `g` statements name (see `obj_groups`).
    let (regrouped, group_warning) = if is_obj {
        let (text, warning) = obj_groups::regroup(bytes);
        (Some(text), warning)
    } else {
        (None, None)
    };
    let bytes = regrouped.as_deref().unwrap_or(bytes);
    // ufbx is given the libraries that exist: one by its path, as before; several as one text of
    // each name's first definition; none (or dropped bindings) as nothing to open.
    let existing: Vec<&std::path::PathBuf> = libraries.iter().filter(|l| l.is_file()).collect();
    let (library_name, library_data) = match existing.as_slice() {
        _ if unbound.is_some() => (None, None),
        [] => (None, None),
        [one] => (Some(one.to_string_lossy()), None),
        _ => (
            None,
            Some(
                definitions
                    .iter()
                    .map(|(_, text)| text.as_str())
                    .collect::<String>(),
            ),
        ),
    };
    // Calculated normals that honour smoothing groups need the FBX's own smoothing masks.
    let reads_fbx_smoothing = !is_obj
        && settings.normals != NormalMode::None
        && settings.normal_calculation != 0
        && settings.normal_smoothing_source < 2;
    let load = |bytes: &[u8], raw_axes, retain_dom| {
        ufbx::load_memory(
            bytes,
            ufbx::LoadOpts {
                target_axes: if raw_axes {
                    ufbx::CoordinateAxes::default()
                } else {
                    ufbx::CoordinateAxes::right_handed_y_up()
                },
                space_conversion: ufbx::SpaceConversion::AdjustTransforms,
                // Pivots and geometric transforms are baked as the Editor does (see `pivots`).
                geometry_transform_handling: ufbx::GeometryTransformHandling::Preserve,
                pivot_handling: ufbx::PivotHandling::Retain,
                // Missing normals are calculated as the importer does (see `normals`).
                generate_missing_normals: false,
                // The DOM identifies each geometry's smoothing layer (see `fbx_smoothing`) and
                // the file's order of user properties.
                retain_dom,
                filename: filename.as_ref().into(),
                // Explicit selection keeps the loader's inputs identical to the cache dependencies.
                obj_mtl_path: library_name.as_deref().unwrap_or("").into(),
                obj_mtl_data: library_data
                    .as_deref()
                    .map(str::as_bytes)
                    .unwrap_or(&[])
                    .into(),
                ..Default::default()
            },
        )
    };
    let baked = !is_obj && settings.bake_axis_conversion;
    // A file whose content does not read imports as an empty file of its format would.
    let (mut scene, bytes, read_error, read_warning) = match load(bytes, baked, reads_fbx_smoothing)
    {
        Ok(scene) => (scene, bytes, None, None),
        Err(error) => {
            let (read_error, warning) = read_failure(bytes, is_obj, &error)?;
            let empty = if is_obj { EMPTY_OBJ } else { EMPTY_FBX };
            let scene = load(empty, baked, reads_fbx_smoothing)
                .map_err(|e| anyhow!("{}", e.description))?;
            (scene, empty, read_error, warning)
        }
    };
    let static_geometry = scene.anim_stacks.is_empty()
        && scene.skin_deformers.is_empty()
        && scene.blend_deformers.is_empty()
        && scene.cache_deformers.is_empty();
    anyhow::ensure!(
        !baked || scene.cache_deformers.is_empty(),
        "{}: FBX Bake Axis Conversion for vertex cache deformers is not yet supported",
        source.display()
    );
    let conversion = if !is_obj && (baked || static_geometry) {
        // A file without axis metadata (FBX 6 without `GlobalSettings`) has the FBX default
        // system, Y up and right-handed (tests/projects/modelimport `smoothing.py` GroupsLegacy).
        let file_axes = if ufbx::coordinate_axes_valid(scene.settings.axes) {
            scene.settings.axes
        } else {
            ufbx::CoordinateAxes::right_handed_y_up()
        };
        let axes = axes::StaticAxes::new(file_axes, baked)?;
        (baked || axes.reverses_handedness()).then_some(axes)
    } else {
        None
    };
    // ufbx's decomposition of an improper axis conversion introduces negative node
    // scales. Static Unity imports retain positive source scales and use a different
    // top-level rotation. Read the original local transforms for that measured path.
    if conversion.is_some() && !baked {
        scene = load(bytes, true, reads_fbx_smoothing).map_err(|e| anyhow!("{}", e.description))?;
    }

    let file_unit = if is_obj || scene.settings.unit_meters <= 0.0 {
        1.0
    } else {
        scene.settings.unit_meters as f32
    };
    let scale = settings.global_scale
        * if settings.use_file_scale {
            file_unit
        } else {
            1.0
        };

    let mut warnings: Vec<String> = group_warning.into_iter().chain(read_warning).collect();
    let calc_shape_normals = settings.import_blend_shapes
        && settings.blend_shape_normals == NormalMode::Calculate
        && !scene.blend_deformers.is_empty();
    let fbx_smoothing = if reads_fbx_smoothing
        && (settings.normals == NormalMode::Calculate
            || calc_shape_normals
            || scene.meshes.iter().any(|m| !m.vertex_normal.exists))
    {
        fbx_smoothing::per_mesh(
            bytes,
            &scene,
            settings.normals == NormalMode::Import,
            calc_shape_normals,
            &mut warnings,
        )?
    } else {
        Vec::new()
    };
    let obj_meshes = if is_obj {
        obj_smoothing::meshes(bytes, &scene, &mut warnings)
    } else {
        Vec::new()
    };
    let table = FileIdTable::read(imp);
    let mut ids = FileIdAllocator::new(&table);
    let mut builder = Builder {
        settings: &settings,
        scale,
        reverse_winding: baked && conversion.as_ref().is_some_and(|c| c.reverses_handedness()),
        baked_axes: baked.then_some(conversion).flatten(),
        obj: scene.metadata.file_format == ufbx::FileFormat::Obj,
        name: asset_name(source),
        legacy: table.legacy,
        model: ImportedModel {
            name: asset_name(source),
            nodes: Vec::new(),
            file_order: Vec::new(),
            meshes: Vec::new(),
            materials: Vec::new(),
            clips: Vec::new(),
            animator: None,
            avatar: None,
            human_description: None,
            lod_group: None,
            scale,
            settings: settings.clone(),
            warnings,
            user_properties: Vec::new(),
            animated_user_properties: Vec::new(),
            takes: Vec::new(),
            root_node_name: None,
            file_id_table: table.clone(),
            read_error,
        },
        unique_names: HashMap::new(),
        node_index: HashMap::new(),
        sources: Vec::new(),
        pivots: Vec::new(),
        offsets: HashMap::new(),
        rest_pose: (settings.import_animation && settings.animation_type != 0)
            .then(|| scene.anim_stacks.first())
            .flatten()
            .map(|stack| (stack.as_ref(), take_span(&scene, stack).0)),
        material_index: HashMap::new(),
        obj_diffuse: is_obj
            .then(|| {
                scene
                    .materials
                    .iter()
                    .find_map(|m| m.fbx.diffuse_color.texture.as_deref())
            })
            .flatten(),
        obj_meshes,
        fbx_smoothing,
        mtl,
        obj_defaults: Vec::new(),
    };

    // The root: the single top-level node unless it is a bone, `preserveHierarchy` is set, or
    // Humanoid `humanDescription.hasExtraRoot` requests keeping the extra root wrapper.
    let keep_extra_root = settings.animation_type == 3
        && settings.has_extra_root
        && (!settings.add_humanoid_extra_root_only_when_using_avatar || settings.avatar_setup != 0);
    let root_node: &ufbx::Node = &scene.root_node;
    let root: &ufbx::Node = if !settings.preserve_hierarchy
        && !keep_extra_root
        && !is_obj
        && root_node.children.len() == 1
        && !default_attribute_is_bone(&root_node.children[0])
    {
        &root_node.children[0]
    } else {
        root_node
    };
    builder.assign_unique_names(root_node);
    builder.add_node(root, None, &mut ids);
    if !std::ptr::eq(root, root_node) {
        builder.model.root_node_name = Some(root.element.name.to_string());
    }
    // User properties in the file's order, which the DOM keeps (ufbx's are by name): the file
    // is read again with its DOM only when a node has some.
    let has_user_properties = builder.sources.iter().any(|n| {
        n.element
            .props
            .props
            .iter()
            .any(|p| (p.flags & ufbx::PropFlags::USER_DEFINED).any())
    });
    let mut prop_order_map: HashMap<u32, Vec<String>> = HashMap::new();
    if has_user_properties {
        let with_dom;
        let dom_scene = if reads_fbx_smoothing || is_obj {
            &scene
        } else {
            with_dom = load(bytes, false, true).map_err(|e| anyhow!("{}", e.description))?;
            &with_dom
        };
        prop_order_map = property_order(dom_scene);
        builder.model.user_properties = builder
            .sources
            .iter()
            .enumerate()
            .filter_map(|(index, node)| {
                let names = prop_order_map
                    .get(&node.element.element_id)
                    .map(Vec::as_slice);
                let properties = node_user_properties(node, names);
                (!properties.is_empty()).then_some((index as u32, properties))
            })
            .collect();
    }
    builder.model.file_order = builder.file_order(root);
    let unit_scale_factor = if is_obj || scene.settings.unit_meters <= 0.0 {
        1.0
    } else {
        (scene.settings.unit_meters * 100.0) as f32
    };
    builder.add_cameras_and_lights(&mut ids, unit_scale_factor);
    builder.add_renderers(&scene, &mut ids)?;
    if let Some(conversion) = conversion {
        for (node, source) in builder.model.nodes.iter_mut().zip(&builder.sources) {
            if baked {
                conversion.baked_node(node);
            } else if source.node_depth == 1 {
                conversion.unbaked_node(node);
            }
        }
        if baked {
            for mesh in &mut builder.model.meshes {
                conversion.mesh(mesh);
            }
        }
    }
    if !is_obj && (static_geometry || baked) {
        for node in &mut builder.model.nodes {
            axes::normalize_rotation(node);
        }
    }
    // Every node's final rotation, after any axis conversion, takes the importer's sign.
    for node in &mut builder.model.nodes {
        node.rotation = importer_sign(node.rotation);
    }
    builder.assign_material_ids(imp, &mut ids);

    // Source descriptions are consumed only after None/remap handling. A deferred MTL
    // feature must not reject geometry whose materials use authored replacements.
    if is_obj
        && settings.material_import != MaterialImportMode::None
        && builder.model.materials.iter().any(|material| {
            material.description.texture("DiffuseColor").is_some()
                && material
                    .remap
                    .as_ref()
                    .is_none_or(|reference| reference.is_null())
        })
    {
        let mut diffuse_paths = std::collections::HashSet::new();
        for material in scene.materials.iter() {
            if let Some(texture) = material.fbx.diffuse_color.texture.as_ref() {
                diffuse_paths.insert(texture.relative_filename.as_ref());
            }
        }
        anyhow::ensure!(
            diffuse_paths.len() <= 1,
            "{}: OBJ libraries with multiple diffuse texture maps are not yet supported",
            source.display()
        );
    }

    let animated_user_properties = if settings.import_animation
        && settings.animation_type != 0
        && settings.import_animated_custom_properties
    {
        descriptions::extract_animated_user_properties(
            &scene,
            &builder.sources,
            &builder.model.file_order,
            &prop_order_map,
        )
    } else {
        Vec::new()
    };
    let (clips, clip_warnings) = if settings.import_animation && settings.animation_type != 0 {
        builder.clips(&scene, imp, &mut ids, &animated_user_properties)
    } else {
        (Vec::new(), Vec::new())
    };
    let animator = match settings.animation_type {
        1 => Some(
            builder
                .hierarchy_id(
                    &mut ids,
                    ANIMATION,
                    "Animation",
                    ROOT_NODE_NAME,
                    STABLE_ROOT_PATH,
                )
                .into(),
        ),
        // Only models creating their own avatar (`avatarSetup == 1`, `CreateFromThisModel`) get an
        // Animator on the root; `NoAvatar` (0) and `CopyFromOther` (2) omit it (matches the
        // Unity 6000.0.71f1 Editor).
        2 | 3 if settings.avatar_setup == 1 => Some(
            builder
                .hierarchy_id(
                    &mut ids,
                    class::ANIMATOR,
                    "Animator",
                    ROOT_NODE_NAME,
                    STABLE_ROOT_PATH,
                )
                .into(),
        ),
        _ => None,
    };
    builder.lod_group(&mut ids);
    let mut paths: HashMap<String, Vec<u32>> = HashMap::new();
    for i in 0..builder.model.nodes.len() as u32 {
        paths.entry(builder.path_of(i)).or_default().push(i);
    }
    let mut model = builder.model;
    model.clips = clips;
    model.takes = descriptions::extract_takes(&scene);
    model.animated_user_properties = animated_user_properties;
    skinned_bounds::set_skinned_local_bounds(&mut model, &paths);
    // Legacy clips under Keyframe Reduction and Compression play their rotation curves as
    // stored packed, and under the value other rig types call Optimal too. The skinned bounds
    // above come from the curves before packing (measured: tests/projects/modelaxis Reduced,
    // where Packed and LegacyOptimal have the bounds of Default).
    if settings.animation_type == 1
        && int(imp, "animations.animationCompression")
            .is_some_and(|c| c >= ANIMATION_COMPRESSION_REDUCTION_AND_COMPRESSION)
    {
        for node in model.clips.iter_mut().flat_map(|clip| &mut clip.curves) {
            (node.rotations, node.rotation_slopes) =
                rotation_packing::stored(&node.rotations, &node.rotation_slopes);
        }
    }
    model.warnings.extend(clip_warnings);
    model.animator = animator;
    if matches!(settings.animation_type, 2 | 3) && settings.avatar_setup == 1 {
        model.avatar = Some(ids.id(class::AVATAR, ROOT_NODE_NAME, None).into());
    }
    if settings.animation_type == 3
        && (model.avatar.is_some()
            || (settings.avatar_setup == 2
                && !model.clips.is_empty()
                && imp
                    .get("humanDescription")
                    .is_some_and(has_human_bone_mapping)))
    {
        let mut hd = imp.get("humanDescription").cloned().unwrap_or(Value::Null);
        normalize_human_description_scale(&mut hd, settings.global_scale);
        model.human_description = Some(hd);
    }
    if scene
        .materials
        .iter()
        .any(|m| m.element.props.num_animated > 0)
    {
        model
            .warnings
            .push("material animation is not imported (the clips do not animate materials)".into());
    }
    if settings.import_cameras
        && scene
            .cameras
            .iter()
            .any(|c| c.element.props.num_animated > 0)
    {
        model.warnings.push(
            "camera property animation is not imported (the clips do not animate camera properties)"
                .into(),
        );
    }
    if settings.import_lights
        && scene
            .lights
            .iter()
            .any(|l| l.element.props.num_animated > 0)
    {
        model.warnings.push(
            "light property animation is not imported (the clips do not animate light properties)"
                .into(),
        );
    }
    Ok(model)
}

/// Returns whether a `humanDescription` YAML value defines at least one human bone mapping.
fn has_human_bone_mapping(hd: &Value) -> bool {
    hd.get("human")
        .and_then(Value::as_seq)
        .is_some_and(|bones| !bones.is_empty())
}

/// Rescales `humanDescription.skeleton[*].position` when an explicit non-zero
/// `humanDescription.globalScale` disagrees with `meshes.globalScale` on `.meta` load, matching
/// the Unity 6000.0.71f1 `ModelImporter` consistency check (before import, file scale defaults to
/// 1.0, so a mismatched `humanDescription.globalScale` is normalized to `meshes.globalScale`).
/// When `humanDescription.globalScale` is `0` or absent (legacy `humanDescription.serializedVersion < 3`
/// metas, whose skeleton positions are already stored at the model's scale; verified against Unity
/// 6000.0.71f1 Editor with `meshes.globalScale: 0.01`, `useFileScale: 0`), it adopts
/// `meshes.globalScale` without rescaling skeleton positions.
pub(super) fn normalize_human_description_scale(hd: &mut Value, meshes_global_scale: f32) {
    const MIN_SCALE_CLAMP: f32 = -1e10;
    const MAX_SCALE_CLAMP: f32 = 1e10;
    const ZERO_SCALE_FALLBACK: f32 = 1e-4;
    const SCALE_EPSILON: f32 = 1e-6;

    let Value::Map(map) = hd else {
        return;
    };
    let mut target_scale = if meshes_global_scale.is_finite() {
        meshes_global_scale.clamp(MIN_SCALE_CLAMP, MAX_SCALE_CLAMP)
    } else {
        ZERO_SCALE_FALLBACK
    };
    if target_scale == 0.0 {
        target_scale = ZERO_SCALE_FALLBACK;
    }
    let Some(current_scale) = map
        .get("globalScale")
        .and_then(Value::as_f64)
        .map(|v| v as f32)
    else {
        map.insert("globalScale", Value::Scalar(target_scale.to_string()));
        return;
    };
    if !current_scale.is_finite() {
        return;
    }
    if current_scale == 0.0 {
        map.insert("globalScale", Value::Scalar(target_scale.to_string()));
        return;
    }
    if (current_scale - target_scale).abs() <= SCALE_EPSILON {
        return;
    }
    let factor = target_scale / current_scale;
    if !factor.is_finite() {
        return;
    }
    if let Some((_, Value::Seq(skeleton))) = map.0.iter_mut().find(|(k, _)| k == "skeleton") {
        for bone in skeleton.iter_mut() {
            let Value::Map(bone_map) = bone else {
                continue;
            };
            let Some((_, Value::Map(pos_map))) =
                bone_map.0.iter_mut().find(|(k, _)| k == "position")
            else {
                continue;
            };
            for axis in ["x", "y", "z"] {
                if let Some((_, val)) = pos_map.0.iter_mut().find(|(k, _)| k == axis) {
                    if let Some(coord) = val.as_f64() {
                        *val = Value::Scalar(((coord as f32) * factor).to_string());
                    }
                }
            }
        }
    }
    map.insert("globalScale", Value::Scalar(target_scale.to_string()));
}

/// The signature a binary FBX file starts with.
const FBX_BINARY_SIGNATURE: &[u8] = b"Kaydara FBX Binary  \0";

/// What a model file whose content does not read is imported as: an FBX or an OBJ with nothing in
/// it, so that the root keeps what the importer's settings give it (an Animator and an Avatar, or a
/// Legacy Animation).
const EMPTY_FBX: &[u8] = b"; FBX 7.4.0 project file\nFBXHeaderExtension:  {\n\tFBXHeaderVersion: 1003\n\tFBXVersion: 7400\n}\n";
const EMPTY_OBJ: &[u8] = b"# empty\n";

/// Why the loader rejected a model file's content with `error`, and what Unbound says of it. The
/// Editor imports such a file as an empty root with what its settings add, and tells the file's
/// kind by its content (matches the Unity 6000.0.71f1 Editor, tests/projects/brokenmodel): a
/// binary FBX that does not read is corrupted (cut after its header or mid-file); an `.fbx` that
/// is no FBX at all is one no reader recognises (no bytes, a line of text, zero bytes, a Git LFS
/// pointer, an HTML page); an ASCII FBX cut short reads without an error up to the cut, keeping
/// the nodes connected to the root by then (cut in its header, inside a number, at a line end,
/// in its connections), of which Unbound imports nothing when the loader rejects it (said); a
/// whole ASCII FBX the loader rejects imports as an empty root with Unbound's error
/// ([`ModelReadError::Unread`]); an OBJ reads as an empty model without an error (no bytes,
/// text). The loader failing for
/// Unbound's own reasons (memory, I/O, its options) and a real FBX version it does not read
/// fail the import.
fn read_failure(
    bytes: &[u8],
    is_obj: bool,
    error: &ufbx::Error,
) -> Result<(Option<ModelReadError>, Option<String>)> {
    use ufbx::ErrorType as E;
    let content = matches!(
        error.type_,
        E::EmptyFile
            | E::UnrecognizedFileFormat
            | E::UnsupportedVersion
            | E::TruncatedFile
            | E::Unknown
            | E::InvalidUtf8
            | E::ZeroVertexSize
            | E::TruncatedVertexStream
            | E::BadNurbs
            | E::BadIndex
            | E::NodeDepthLimit
            | E::DuplicateOverride
    );
    // A version of 0: the file names none, so no reader recognises it; another is a real FBX.
    let named_version = error.type_ == E::UnsupportedVersion && error.info() != "0";
    anyhow::ensure!(
        content && !named_version,
        "{} ({})",
        error.description,
        error.info()
    );
    Ok(if is_obj {
        (None, None)
    } else if bytes.starts_with(FBX_BINARY_SIGNATURE) {
        (Some(ModelReadError::Corrupted), None)
    } else if is_ascii_fbx(bytes) && ascii_fbx_open_blocks(bytes) > 0 {
        (
            None,
            Some(format!(
                "the ASCII FBX is cut short ({}): nothing of it is imported (the Editor imports what is connected to the root before the cut)",
                error.description
            )),
        )
    } else if is_ascii_fbx(bytes) {
        (
            Some(ModelReadError::Unread(error.description.to_string())),
            None,
        )
    } else {
        (Some(ModelReadError::Unreadable), None)
    })
}

/// How many blocks an ASCII FBX leaves open at its end (`{` and `}` outside strings and `;`
/// comments): more than none for a file cut short, none for a whole one.
pub(super) fn ascii_fbx_open_blocks(bytes: &[u8]) -> i64 {
    let (mut depth, mut in_string, mut in_comment) = (0i64, false, false);
    for &b in bytes {
        match b {
            b'\n' => in_comment = false,
            _ if in_comment => {}
            b'"' => in_string = !in_string,
            _ if in_string => {}
            b';' => in_comment = true,
            b'{' => depth += 1,
            b'}' => depth -= 1,
            _ => {}
        }
    }
    depth
}

/// Whether `bytes` start as an ASCII FBX: after blank lines and `;` comments, the
/// `FBXHeaderExtension` block every ASCII FBX opens with.
pub(super) fn is_ascii_fbx(bytes: &[u8]) -> bool {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    bytes
        .split(|&b| b == b'\n')
        .map(|line| line.trim_ascii())
        .find(|line| !line.is_empty() && !line.starts_with(b";"))
        .is_some_and(|line| line.starts_with(b"FBXHeaderExtension:"))
}
