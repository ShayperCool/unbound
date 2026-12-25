//! The model importer: FBX (and OBJ) through `ufbx`, converted the way Unity's `ModelImporter`
//! does, into the data the runtime needs to instantiate the model prefab.
//!
//! **Coordinates.** Without "Bake Axis Conversion", the file is brought to right-handed, Y-up
//! space through the top-level transforms. Static improper-axis conversions use Unity's
//! measured positive-scale decomposition. The result is then
//! mirrored on X into Unity's left-handed space: positions `(-x, y, z)`, rotations
//! `(x, -y, -z, w)`, normals `(-x, y, z)`, tangents `(-x, y, z, -w)`, and every triangle's winding
//! reversed. Positions (vertices, node translations, bind-pose translations) are multiplied by
//! the import scale: `meshes.globalScale`, times the file's unit in metres when
//! `meshes.useFileScale` ("Convert Units") is set. Node scales are untouched.
//! "Bake Axis Conversion" instead maps geometry (including blend shapes and bind poses),
//! every local transform, and animation curves to Unity's axes (measured on Unity 6000.0.71f1:
//! `tests/projects/modelaxis`, `tests/projects/modelbakeaxis`).
//!
//! **Hierarchy.** The prefab root is a GameObject named after the file (`//RootNode` in the
//! fileID tables). When the file has a single top-level node and `preserveHierarchy` is off, that
//! node *is* the root (its transform and renderer move to the root), unless its default node
//! attribute (`DefaultAttributeIndex`) is a skeleton: a bone stays a child of the root (measured,
//! tests/projects/modeltoproot). An OBJ file's meshes are always children of the root, one per
//! `g` group and named after it (`obj_groups`; tests/projects/lightmapuvs Names). Node name
//! collisions are resolved according to `meshes.nodeNameCollisionStrategy` (either sibling-only
//! or global across the hierarchy, matching Unity 6000.0.71f1), and children are sorted by name
//! when `sortHierarchyByName` (the default) is set. Mesh assets and their file IDs are created
//! in the file's depth-first node order before hierarchy sorting.
//!
//! **Objects and fileIDs.** Each node has a GameObject and a Transform; a mesh node has a
//! MeshFilter + MeshRenderer, or a SkinnedMeshRenderer when skinned; each mesh node has its own
//! Mesh named after the node. IDs come from the meta's tables (see [`crate::meta`]). For objects
//! the tables do not list, Unity 2019.3+ derives IDs from a hash of the object's type and name
//! ([`crate::meta::hashed_file_id`]): meshes, materials and clips always, and with
//! `fileIdsGeneration: 1` the hierarchy's objects too (the root's under `//RootNode`). With
//! generation 2 a hierarchy object hashes its path instead of its name: a GameObject's path is
//! its parent's path, `/` and its name (the root's is `//RootNode/root`), a component's the path
//! of its GameObject, `/` and its class name (tests/projects/modelfileids).
//!
//! **Blend shapes.** Each blend channel of a mesh is a shape named after the channel, its
//! keyframes the frames (full weight × 100); a mesh with shapes gets a SkinnedMeshRenderer, whose
//! weights start at the channels' DeformPercent (`importBlendShapeDeformPercent`).
//!
//! **Lightmap UVs.** With `generateSecondaryUV`, UV2 comes from Unity's unwrap reproduced in
//! [`lightmap_uv`]; meshes it does not reproduce yet warn and keep the file's UV2.
//!
//! Not imported yet (reported in [`ImportedModel::warnings`] when the file uses them): cameras and
//! lights (imported as plain nodes), and normal recalculation by smoothing angle (file normals,
//! or ufbx-generated smooth normals, are used).
use std::path::Path;

mod axes;
pub mod blend;
mod blend_shapes;
mod clips;
mod collada;
pub mod curves;
mod descriptions;
mod fbx_smoothing;
mod hierarchy;
mod import;
pub mod lightmap_uv;
mod materials;
mod mesh_build;
mod mesh_order;
mod normals;
mod obj_groups;
mod obj_smoothing;
mod pivots;
mod renderers;
mod rotation_packing;
mod settings;
mod skinned_bounds;
mod take;
mod tangent_space;
mod triangulation;
mod types;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod version_guard;

pub use descriptions::{
    AnimatedUserProperty, CameraDescription, LightDescription, ModelCamera, ModelLight,
    ModelTakeInfo, NodeDescription,
};
pub use hierarchy::hierarchy_name_sort;
pub use import::{ModelImporter, import_model};
pub use materials::{MaterialDescription, TextureDescription};
pub use settings::{
    MaterialImportMode, MaterialLocation, ModelSettings, NormalMode, SecondaryUvSettings,
    TangentMode,
};
pub use types::{
    AdditiveReference, BoneWeight, ClipEvent, ClipMask, ClipSettings, CurveKey, FileId, FloatCurve,
    HierarchyObject, ImportedModel, Key, ModelBlendFrame, ModelBlendShape, ModelClip, ModelLod,
    ModelLodGroup, ModelMaterial, ModelMesh, ModelNode, ModelReadError, ModelRenderer, NodeCurves,
    ParameterCurve, RendererKind, UserProperty, UserValue, human_transforms_kept, mask_keeps,
};

pub(crate) use settings::read_metadata_inputs;

// Shared with sibling submodules (`descriptions` and unit tests).
use take::take_span;
#[cfg(test)]
use {
    crate::{
        Importer,
        meta::{FileIdSource, class},
    },
    clips::{ClipRange, body_parts_off},
    hierarchy::{Builder, hierarchy_name_order},
    import::{
        ascii_fbx_open_blocks, is_ascii_fbx, normalize_human_description_scale,
        obj_bindings_dropped, obj_library_definitions, obj_material_libraries,
        obj_without_bindings,
    },
    mesh_build::{UNUSED_VERTEX_NORMAL, quantize_vertex_color_channel},
    renderers::lod_level,
    std::collections::HashMap,
    take::{Take, frame_times, importer_sign, take_key_time},
    unbound_yaml::Value,
};

/// File extensions Unity's ModelImporter handles that this importer reads.
pub const EXTENSIONS: &[&str] = &["fbx", "obj", "dae", "blend"];

/// Model formats the Editor's model importers take that this importer does not read, with why.
/// `.3ds` (the Editor's 3DS importer) is recorded (docs/COMPATIBILITY_GAPS.md) but not implemented;
/// `.dxf` is read by the Editor's FBX SDK too (unmeasured); `.max`, `.ma` and `.mb` the Editor
/// converts with an installed 3ds Max or Maya (3ds Max runs on Windows only).
const UNSUPPORTED_FORMATS: &[(&str, &str)] = &[
    ("3ds", "3DS (.3ds) models are not imported by Unbound yet"),
    (
        "dxf",
        "AutoCAD DXF (.dxf) models are not imported by Unbound yet",
    ),
    (
        "max",
        "3ds Max (.max) models are not imported on macOS or Linux (the Editor converts them with an installed 3ds Max, which runs on Windows only)",
    ),
    (
        "ma",
        "Maya (.ma) models are not imported by Unbound (the Editor converts them with an installed Maya)",
    ),
    (
        "mb",
        "Maya (.mb) models are not imported by Unbound (the Editor converts them with an installed Maya)",
    ),
];

/// Why a model file of a format the Editor imports is not imported here, for a clear failure
/// (`None` for every other file).
pub fn unsupported_format(source: &Path) -> Option<&'static str> {
    let extension = source.extension()?.to_str()?.to_ascii_lowercase();
    UNSUPPORTED_FORMATS
        .iter()
        .find(|(format, _)| *format == extension)
        .map(|(_, reason)| *reason)
}

/// Whether a (lower-case) extension is a model format of the Editor's model importers: one this
/// importer reads ([`EXTENSIONS`]) or one it reports ([`unsupported_format`]).
pub fn is_model_format(extension: &str) -> bool {
    EXTENSIONS.contains(&extension)
        || UNSUPPORTED_FORMATS
            .iter()
            .any(|(format, _)| *format == extension)
}

/// The name the fileID tables give the prefab root.
pub const ROOT_NODE_NAME: &str = "//RootNode";

/// The class ID of the legacy `Animation` component.
const ANIMATION: i32 = 111;

/// The UV channels a Unity mesh has (`Mesh.uv` to `Mesh.uv8`).
const MESH_UV_CHANNELS: usize = 8;

/// The hierarchy path of the root GameObject under `fileIdsGeneration: 2`: the root takes part
/// as `root`, whatever the file is called, so every model's root objects share their IDs.
const STABLE_ROOT_PATH: &str = "//RootNode/root";
