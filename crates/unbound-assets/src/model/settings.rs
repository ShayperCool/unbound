use super::clips::clip_ranges;
use crate::meta::{FileIdTable, boolean, float, importer, int};
use serde::{Deserialize, Serialize};
use unbound_yaml::{ObjectRef, Value};

/// The newest `ModelImporter` serializedVersion whose metas still map a serialized `copyAvatar`
/// boolean into `avatarSetup` (`0 -> CreateFromThisModel (1)`, `1 -> CopyFromOther (2)`); newer
/// metas read `avatarSetup` directly (matches the Unity 6000.0.71f1 Editor).
const LAST_COPY_AVATAR_IMPORTER_VERSION: i64 = 26;

/// The newest `ModelImporter` serializedVersion whose metas, when they omit `fileIdsGeneration`,
/// keep name-hashed hierarchy ids (generation 1).
const LAST_NAME_HASH_IMPORTER_VERSION: i64 = 20100;

/// The newest `ModelImporter` serializedVersion whose metas, when they omit
/// `meshes.nodeNameCollisionStrategy`, default to global node-name collision resolution
/// (strategy 0); newer metas default to sibling-only resolution (strategy 1) (matches the
/// Unity 6000.0.71f1 Editor, tests/projects/modeldupsplit).
const LAST_GLOBAL_NAME_COLLISION_IMPORTER_VERSION: i64 = 21201;

/// `tangentSpace.normalImportMode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NormalMode {
    Import,
    Calculate,
    None,
}

/// `tangentSpace.tangentImportMode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TangentMode {
    Import,
    /// Calculated: MikkTSpace on the final vertices (the legacy modes too, for now).
    Calculate,
    None,
}

/// `materials.materialImportMode`: how the importer makes the model's materials.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MaterialImportMode {
    /// None: every slot gets the default material.
    None,
    /// "Standard (Legacy)": the importer's own conversion of the FBX material.
    Legacy,
    /// "Import via MaterialDescription": `AssetPostprocessor.OnPreprocessMaterialDescription`.
    Description,
}

/// `materials.materialLocation`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MaterialLocation {
    /// Legacy: Material assets in a `Materials` folder, found by name (`materialName`,
    /// `materialSearch`).
    External,
    /// Sub-assets of the model.
    InPrefab,
}

/// The `ModelImporter` settings this importer applies or exposes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelSettings {
    pub global_scale: f32,
    /// "Convert Units": apply the file's unit (centimetres in most FBX files).
    pub use_file_scale: bool,
    /// Bake the source coordinate axes into static geometry and node-local transforms.
    pub bake_axis_conversion: bool,
    pub import_blend_shapes: bool,
    /// `meshes.addColliders`: every mesh node gets a MeshCollider of its mesh.
    pub add_colliders: bool,
    /// `meshes.importBlendShapeDeformPercent`: renderers start at the file's shape weights.
    pub import_deform_percent: bool,
    pub swap_uv_channels: bool,
    pub normals: NormalMode,
    pub normal_smoothing_angle: f32,
    /// `tangentSpace.normalCalculationMode` (`ModelImporterNormalCalculationMode`).
    pub normal_calculation: i64,
    /// `tangentSpace.normalSmoothingSource` (`ModelImporterNormalSmoothingSource`).
    pub normal_smoothing_source: i64,
    /// `tangentSpace.blendShapeNormalImportMode`: the shapes' normals from the file, calculated
    /// (the default), or none.
    pub blend_shape_normals: NormalMode,
    pub tangents: TangentMode,
    pub material_import: MaterialImportMode,
    pub material_location: MaterialLocation,
    /// `materials.materialName`: 0 by texture name, 1 by material name, 2 model name + material
    /// name, 3 texture name or else model name + material name.
    pub material_name: i64,
    /// `materials.materialSearch`: 0 local `Materials` folder, 1 recursive up, 2 everywhere.
    pub material_search: i64,
    /// Legacy OBJ albedo values are gamma encoded when this option is disabled.
    pub use_srgb_material_color: bool,
    /// 0 None, 1 Legacy, 2 Generic, 3 Humanoid.
    pub animation_type: i32,
    /// `avatarSetup` (Generic/Humanoid): 0 `NoAvatar` (no Avatar, no Animator), 1
    /// `CreateFromThisModel` (creates an Avatar sub-asset and a root Animator), 2 `CopyFromOther`
    /// (uses `source_avatar` for clip conversion; emits neither an Avatar nor a root Animator).
    pub avatar_setup: i64,
    pub source_avatar: Option<ObjectRef>,
    pub import_animation: bool,
    pub sort_hierarchy_by_name: bool,
    pub preserve_hierarchy: bool,
    /// `Mesh.isReadable`.
    pub is_readable: bool,
    /// `meshes.meshCompression` (`ModelImporterMeshCompression`: 0 Off, 1 Low, 2 Medium, 3 High).
    #[serde(default)]
    pub mesh_compression: u8,
    /// `meshes.fileIdsGeneration`: how the IDs of objects the meta does not list are derived.
    pub file_ids_generation: i64,
    /// `meshes.nodeNameCollisionStrategy`: 0 resolves duplicate node names globally across the
    /// model (default when omitted for importer `serializedVersion <= 21201`); 1 (default)
    /// resolves duplicates only among siblings under the same parent.
    #[serde(default = "default_node_name_collision_strategy")]
    pub node_name_collision_strategy: i64,
    /// `meshes.weldVertices`: control points at equal positions are merged (Unity's unwrap input).
    #[serde(default)]
    pub weld_vertices: bool,
    /// `meshes.meshOptimizationFlags` without `VertexOrder`: control points no face uses keep
    /// their vertices (measured, tests/projects/lightmapuvs: the Editor keeps them with flags 0
    /// and removes them with `Everything`, the default).
    #[serde(default)]
    pub keep_unused_vertices: bool,
    /// `meshes.optimizeBones`: when true (default), each skinned mesh keeps only its own
    /// cluster-linked bone nodes in cluster order; when false, every skinned mesh shares all
    /// skeleton bone nodes in FBX file order, with identity bind poses for unclustered bones.
    #[serde(default = "default_true")]
    pub optimize_bones: bool,
    /// `meshes.meshOptimizationFlags` with `PolygonOrder`: each sub-mesh's triangles are reordered
    /// for the vertex cache (`mesh_order`).
    #[serde(default)]
    pub optimize_polygon_order: bool,
    /// `meshes.meshOptimizationFlags` with `VertexOrder`: vertices are renumbered in the order the
    /// triangles first use them (`mesh_order`).
    #[serde(default)]
    pub optimize_vertex_order: bool,
    /// `meshes.generateSecondaryUV` with its unwrap settings; `None` when off.
    #[serde(default)]
    pub secondary_uv: Option<SecondaryUvSettings>,
    /// `animations.optimizeGameObjects` (Optimize Game Objects): the model's prefab keeps only
    /// the transforms the Animator's optimization keeps (applied when the prefab is loaded, as
    /// `AnimatorUtility.OptimizeTransformHierarchy` does).
    #[serde(default)]
    pub optimize_game_objects: bool,
    /// `animations.extraExposedTransformPaths` (Extra Transforms to Expose): paths below the root
    /// whose transforms an optimized hierarchy keeps.
    #[serde(default)]
    pub extra_exposed_transform_paths: Vec<String>,
    /// `meshes.importCameras`: import FBX camera attributes as `Camera` components.
    #[serde(default = "default_true")]
    pub import_cameras: bool,
    /// `meshes.importLights`: import FBX light attributes as `Light` components.
    #[serde(default = "default_true")]
    pub import_lights: bool,
    /// `meshes.importPhysicalCameras`: enable physical camera properties for FocalLength cameras.
    #[serde(default = "default_true")]
    pub import_physical_cameras: bool,
    /// `animations.importAnimatedCustomProperties`: import animated FBX user properties.
    #[serde(default)]
    pub import_animated_custom_properties: bool,
    /// `animations.removeConstantScaleCurves`: drop `Lcl Scaling` curves whose keys all match the
    /// node's rest scale (measured: tests/projects/modelanimempty).
    #[serde(default)]
    pub remove_constant_scale_curves: bool,
    /// `autoGenerateAvatarMappingIfUnspecified`: when `animationType` is Humanoid (3) and
    /// `avatarSetup` creates an avatar from this model (1), automatically discover bones and
    /// build a T-pose skeleton if `humanDescription.human` or `humanDescription.skeleton` is
    /// empty (measured: tests/projects/humanmotionavatar).
    #[serde(default = "default_true")]
    pub auto_generate_avatar_mapping_if_unspecified: bool,
    /// `humanDescription.hasExtraRoot`: keep the model root wrapper above a single top-level node
    /// when creating an avatar (measured: tests/projects/humanmotionavatar).
    #[serde(default)]
    pub has_extra_root: bool,
    /// `addHumanoidExtraRootOnlyWhenUsingAvatar`: apply `has_extra_root` only when `avatarSetup`
    /// is non-zero (defaults to true for metas newer than serializedVersion 21099).
    #[serde(default = "default_true")]
    pub add_humanoid_extra_root_only_when_using_avatar: bool,
}

fn default_true() -> bool {
    true
}

fn default_node_name_collision_strategy() -> i64 {
    1
}

/// `meshes.secondaryUV*`: the lightmap UV unwrap settings (`ModelImporter.secondaryUV*`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SecondaryUvSettings {
    /// Degrees: edges whose faces meet at a larger angle are always cut.
    pub hard_angle: f32,
    /// Percent of allowed angle distortion.
    pub angle_distortion: f32,
    /// Percent of allowed area distortion.
    pub area_distortion: f32,
    /// `secondaryUVMarginMethod`: 0 Manual (`pack_margin`), 1 Calculate (from the resolution and
    /// object scale below).
    pub margin_method: i64,
    /// Manual margin, in pixels of a 1024 texel map.
    pub pack_margin: f32,
    pub min_lightmap_resolution: f32,
    pub min_object_scale: f32,
}

impl SecondaryUvSettings {
    fn read(imp: &Value) -> Option<Self> {
        if !boolean(imp, "meshes.generateSecondaryUV").unwrap_or(false) {
            return None;
        }
        Some(Self {
            hard_angle: float(imp, "meshes.secondaryUVHardAngle").unwrap_or(88.0),
            angle_distortion: float(imp, "meshes.secondaryUVAngleDistortion").unwrap_or(8.0),
            area_distortion: float(imp, "meshes.secondaryUVAreaDistortion").unwrap_or(15.0),
            // Metas from before the margin method existed have only the manual margin
            // (unmeasured: the current default, Calculate, applies to metas that name it).
            margin_method: int(imp, "meshes.secondaryUVMarginMethod").unwrap_or(0),
            pack_margin: float(imp, "meshes.secondaryUVPackMargin").unwrap_or(4.0),
            min_lightmap_resolution: float(imp, "meshes.secondaryUVMinLightmapResolution")
                .unwrap_or(40.0),
            min_object_scale: float(imp, "meshes.secondaryUVMinObjectScale").unwrap_or(1.0),
        })
    }
}

impl ModelSettings {
    pub fn read(meta: &Value) -> Self {
        let imp = importer(meta, "ModelImporter");
        let serialized_version = int(imp, "serializedVersion");
        // Metas written since 2019.3 (serializedVersion 19300) take the current defaults for the
        // material settings they omit; older ones upgrade to legacy external materials
        // (measured: tests/projects/modelimport).
        let current = serialized_version.unwrap_or(0) >= 19300;
        let animation_type = int(imp, "animationType").unwrap_or(2) as i32;
        let mut source_avatar = imp
            .get("lastHumanDescriptionAvatarSource")
            .and_then(Value::as_ref)
            .filter(|r| !r.is_null())
            .or_else(|| {
                imp.get("sourceAvatar")
                    .and_then(Value::as_ref)
                    .filter(|r| !r.is_null())
            });
        // `avatarSetup` defaults to 0 (`NoAvatar`). Legacy metas (`serializedVersion <= 26`) with
        // an explicit `copyAvatar` boolean upgrade it to `CreateFromThisModel` (1) or
        // `CopyFromOther` (2). Humanoid rigs cannot keep `NoAvatar` (they promote to
        // `CopyFromOther` when a source avatar is referenced, else `CreateFromThisModel`), while
        // `None`/`Legacy` rigs clear `avatarSetup` to 0 and non-`CopyFromOther` rigs clear
        // `source_avatar` (matches the Unity 6000.0.71f1 Editor).
        let mut avatar_setup = int(imp, "avatarSetup").unwrap_or(0);
        if serialized_version.is_some_and(|v| v <= LAST_COPY_AVATAR_IMPORTER_VERSION)
            && let Some(copy_avatar) = boolean(imp, "copyAvatar")
        {
            avatar_setup = if copy_avatar { 2 } else { 1 };
        }
        if animation_type == 3 {
            if avatar_setup == 0 {
                avatar_setup = if source_avatar.is_some() { 2 } else { 1 };
            }
        } else if animation_type != 2 {
            avatar_setup = 0;
        }
        if avatar_setup != 2 {
            source_avatar = None;
        }
        Self {
            global_scale: float(imp, "meshes.globalScale").unwrap_or(1.0),
            use_file_scale: boolean(imp, "meshes.useFileScale").unwrap_or(true),
            bake_axis_conversion: boolean(imp, "meshes.bakeAxisConversion").unwrap_or(false),
            import_blend_shapes: boolean(imp, "meshes.importBlendShapes").unwrap_or(true),
            add_colliders: boolean(imp, "meshes.addColliders").unwrap_or(false),
            import_deform_percent: boolean(imp, "importBlendShapeDeformPercent").unwrap_or(true),
            swap_uv_channels: boolean(imp, "meshes.swapUVChannels").unwrap_or(false),
            normals: match int(imp, "tangentSpace.normalImportMode").unwrap_or(0) {
                1 => NormalMode::Calculate,
                2 => NormalMode::None,
                _ => NormalMode::Import,
            },
            normal_smoothing_angle: float(imp, "tangentSpace.normalSmoothAngle").unwrap_or(60.0),
            normal_calculation: int(imp, "tangentSpace.normalCalculationMode").unwrap_or(4),
            normal_smoothing_source: int(imp, "tangentSpace.normalSmoothingSource").unwrap_or(0),
            blend_shape_normals: match int(imp, "tangentSpace.blendShapeNormalImportMode")
                .unwrap_or(1)
            {
                0 => NormalMode::Import,
                2 => NormalMode::None,
                _ => NormalMode::Calculate,
            },
            // ModelImporterTangents: Import 0, CalculateLegacy 1, None 2, CalculateMikk 3,
            // CalculateLegacyWithSplitTangents 4.
            tangents: match int(imp, "tangentSpace.tangentImportMode").unwrap_or(3) {
                0 => TangentMode::Import,
                2 => TangentMode::None,
                _ => TangentMode::Calculate,
            },
            material_import: match int(imp, "materials.materialImportMode") {
                Some(0) => MaterialImportMode::None,
                Some(1) => MaterialImportMode::Legacy,
                Some(_) => MaterialImportMode::Description,
                None if boolean(imp, "materials.importMaterials") == Some(false) => {
                    MaterialImportMode::None
                }
                None if current => MaterialImportMode::Description,
                None => MaterialImportMode::Legacy,
            },
            material_location: match int(imp, "materials.materialLocation") {
                Some(0) => MaterialLocation::External,
                Some(_) => MaterialLocation::InPrefab,
                None if current => MaterialLocation::InPrefab,
                None => MaterialLocation::External,
            },
            material_name: int(imp, "materials.materialName").unwrap_or(0),
            material_search: int(imp, "materials.materialSearch").unwrap_or(1),
            use_srgb_material_color: boolean(imp, "meshes.useSRGBMaterialColor").unwrap_or(true),
            animation_type,
            avatar_setup,
            source_avatar,
            import_animation: boolean(imp, "importAnimation").unwrap_or(true),
            sort_hierarchy_by_name: boolean(imp, "meshes.sortHierarchyByName").unwrap_or(true),
            preserve_hierarchy: boolean(imp, "meshes.preserveHierarchy").unwrap_or(false),
            // Read/Write: older metas place `isReadable` under `meshes:` while 6000.0 metas write
            // it under `animations:`. An empty/unversioned section without `serializedVersion`
            // defaults to true (matches Unity 6000.0.71f1, tests/projects/metayamlresilience).
            is_readable: boolean(imp, "meshes.isReadable")
                .or_else(|| boolean(imp, "animations.isReadable"))
                .unwrap_or(int(imp, "serializedVersion").is_none()),
            mesh_compression: int(imp, "meshes.meshCompression").unwrap_or(0).clamp(0, 3) as u8,
            // A meta without `fileIdsGeneration` hashes names (generation 1) when its importer
            // version is 20100 or older, else paths (measured: tests/projects/modelfileids OldMeta,
            // OldMetaGen2); a model without a meta is imported as new.
            file_ids_generation: int(imp, "meshes.fileIdsGeneration").unwrap_or(
                if int(imp, "serializedVersion")
                    .is_some_and(|v| v <= LAST_NAME_HASH_IMPORTER_VERSION)
                {
                    1
                } else {
                    2
                },
            ),
            node_name_collision_strategy: int(imp, "meshes.nodeNameCollisionStrategy").unwrap_or(
                if int(imp, "serializedVersion")
                    .is_some_and(|v| v <= LAST_GLOBAL_NAME_COLLISION_IMPORTER_VERSION)
                {
                    0
                } else {
                    1
                },
            ),
            weld_vertices: boolean(imp, "meshes.weldVertices").unwrap_or(true),
            optimize_bones: boolean(imp, "meshes.optimizeBones").unwrap_or(true),
            keep_unused_vertices: mesh_optimization_flags(imp) & MESH_OPTIMIZATION_VERTEX_ORDER
                == 0,
            optimize_polygon_order: mesh_optimization_flags(imp) & MESH_OPTIMIZATION_POLYGON_ORDER
                != 0,
            optimize_vertex_order: mesh_optimization_flags(imp) & MESH_OPTIMIZATION_VERTEX_ORDER
                != 0,
            secondary_uv: SecondaryUvSettings::read(imp),
            optimize_game_objects: boolean(imp, "animations.optimizeGameObjects").unwrap_or(false),
            extra_exposed_transform_paths: imp
                .path("animations.extraExposedTransformPaths")
                .and_then(Value::as_seq)
                .unwrap_or_default()
                .iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect(),
            import_cameras: boolean(imp, "meshes.importCameras").unwrap_or(true),
            import_lights: boolean(imp, "meshes.importLights").unwrap_or(true),
            import_physical_cameras: boolean(imp, "meshes.importPhysicalCameras").unwrap_or(true),
            import_animated_custom_properties: boolean(
                imp,
                "animations.importAnimatedCustomProperties",
            )
            .unwrap_or(false),
            remove_constant_scale_curves: boolean(imp, "animations.removeConstantScaleCurves")
                .unwrap_or(false),
            auto_generate_avatar_mapping_if_unspecified: boolean(
                imp,
                "autoGenerateAvatarMappingIfUnspecified",
            )
            .unwrap_or(true),
            has_extra_root: boolean(imp, "humanDescription.hasExtraRoot").unwrap_or(false),
            add_humanoid_extra_root_only_when_using_avatar: boolean(
                imp,
                "addHumanoidExtraRootOnlyWhenUsingAvatar",
            )
            .unwrap_or_else(|| int(imp, "serializedVersion").is_none_or(|v| v > 21099)),
        }
    }
}

/// `meshes.meshOptimizationFlags`. A meta from before the flags has `optimizeMeshForGPU`, which
/// is the vertex order alone: the polygon order stays on with it off (measured: lightmapuvs
/// OldOptOff equals OptPolygons, OldOptOn's Cylinder and Multi equal Off). Without either, everything, the
/// importer's default.
fn mesh_optimization_flags(imp: &Value) -> i64 {
    int(imp, "meshes.meshOptimizationFlags").unwrap_or_else(|| {
        match boolean(imp, "meshes.optimizeMeshForGPU") {
            Some(false) => MESH_OPTIMIZATION_POLYGON_ORDER,
            _ => MESH_OPTIMIZATION_POLYGON_ORDER | MESH_OPTIMIZATION_VERTEX_ORDER,
        }
    })
}

/// `MeshOptimizationFlags.PolygonOrder`.
const MESH_OPTIMIZATION_POLYGON_ORDER: i64 = 1;
/// `MeshOptimizationFlags.VertexOrder`.
const MESH_OPTIMIZATION_VERTEX_ORDER: i64 = 2;

pub(super) fn material_remaps(imp: &Value) -> Vec<(String, ObjectRef)> {
    imp.get("externalObjects")
        .and_then(Value::as_seq)
        .unwrap_or_default()
        .iter()
        .filter_map(|e| {
            let first = e.get("first")?;
            let ty = first.get("type")?.as_str()?;
            if !ty.ends_with("Material") {
                return None;
            }
            Some((
                first.get("name")?.as_str()?.to_string(),
                e.get("second")?.as_ref()?,
            ))
        })
        .collect()
}

pub(crate) fn read_metadata_inputs(imp: &Value) {
    let _ = FileIdTable::read(imp);
    let _ = clip_ranges(imp);
    let _ = material_remaps(imp);
    let _ = animation_compression_off(imp);
    let _ = motion_node_name(imp);
}

pub(super) fn animation_compression_off(imp: &Value) -> bool {
    int(imp, "animations.animationCompression") == Some(0)
}

pub(super) fn motion_node_name(imp: &Value) -> Option<&str> {
    imp.path("animations.motionNodeName")
        .and_then(Value::as_str)
}
