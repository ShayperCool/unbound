use super::{
    AnimatedUserProperty, MaterialDescription, ModelCamera, ModelLight, ModelSettings,
    ModelTakeInfo, ROOT_NODE_NAME, STABLE_ROOT_PATH, curves, hierarchy::hierarchy_id,
};
use crate::meta::{FileIdAllocator, FileIdSource, FileIdTable};
use serde::{Deserialize, Serialize};
use unbound_yaml::{ObjectRef, Value};

/// An object of the model with its fileID.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileId {
    pub id: i64,
    pub source: FileIdSource,
}

impl From<(i64, FileIdSource)> for FileId {
    fn from((id, source): (i64, FileIdSource)) -> Self {
        Self { id, source }
    }
}

/// A node: a GameObject with its Transform. `nodes[0]` is the root.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelNode {
    /// The GameObject's name (the file name for the root).
    pub name: String,
    pub parent: Option<u32>,
    pub children: Vec<u32>,
    /// Local transform in Unity's space.
    pub position: [f32; 3],
    /// `(x, y, z, w)`.
    pub rotation: [f32; 4],
    pub scale: [f32; 3],
    pub game_object: FileId,
    pub transform: FileId,
    pub renderer: Option<ModelRenderer>,
    #[serde(default)]
    pub camera: Option<ModelCamera>,
    #[serde(default)]
    pub light: Option<ModelLight>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RendererKind {
    /// MeshFilter + MeshRenderer.
    Mesh,
    SkinnedMesh,
}

/// The renderer component(s) of a node.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelRenderer {
    pub kind: RendererKind,
    /// Index into [`ImportedModel::meshes`].
    pub mesh: u32,
    /// Per submesh, an index into [`ImportedModel::materials`] (`None`: no material assigned).
    pub materials: Vec<Option<u32>>,
    /// The MeshRenderer or SkinnedMeshRenderer.
    pub renderer: FileId,
    /// The MeshFilter (`RendererKind::Mesh` only).
    pub filter: Option<FileId>,
    /// The MeshCollider `addColliders` gives a mesh node (`RendererKind::Mesh` only).
    #[serde(default)]
    pub collider: Option<FileId>,
    /// Skinned: the bone nodes, in the order of the mesh's bone indices and bind poses.
    pub bones: Vec<u32>,
    pub root_bone: Option<u32>,
    /// Skinned: the blend shapes' initial weights (percent; the file's DeformPercent).
    #[serde(default)]
    pub blend_shape_weights: Vec<f32>,
    /// Skinned with a root bone: `localBounds` (centre, extents) in the root bone's space.
    #[serde(default)]
    pub local_bounds: Option<([f32; 3], [f32; 3])>,
    /// Skinned: `updateWhenOffscreen`, set when a sampled pose's root bone has no inverse.
    #[serde(default)]
    pub update_when_offscreen: bool,
}

/// A blend shape channel of a mesh: its frames by increasing weight.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelBlendShape {
    pub name: String,
    pub frames: Vec<ModelBlendFrame>,
}

/// A frame: its full weight (percent) and the deltas per mesh vertex (normals and tangents empty
/// when not imported or calculated).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelBlendFrame {
    pub weight: f32,
    pub vertices: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub tangents: Vec<[f32; 3]>,
}

/// Up to four bone influences, heaviest first, weights summing to 1.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct BoneWeight {
    pub bones: [u16; 4],
    pub weights: [f32; 4],
}

/// A Mesh object.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelMesh {
    pub name: String,
    pub file_id: FileId,
    pub positions: Vec<[f32; 3]>,
    /// Empty when normals are not imported.
    pub normals: Vec<[f32; 3]>,
    /// Empty unless imported from the file (see [`ModelSettings::tangents`]).
    pub tangents: Vec<[f32; 4]>,
    /// UV channels 0..=7 present in the file (`uvs[0]` is `Mesh.uv`).
    pub uvs: Vec<Vec<[f32; 2]>>,
    /// Empty when the file has no vertex colours.
    pub colors: Vec<[f32; 4]>,
    /// Triangle lists, one per submesh (material slot), clockwise front faces as in Unity.
    pub submeshes: Vec<Vec<u32>>,
    /// Per vertex, for skinned meshes (empty otherwise).
    pub bone_weights: Vec<BoneWeight>,
    /// Per bone: mesh space to bone space at bind time, column-major 4×4.
    pub bind_poses: Vec<[f32; 16]>,
    pub bounds_min: [f32; 3],
    pub bounds_max: [f32; 3],
    #[serde(default)]
    pub blend_shapes: Vec<ModelBlendShape>,
}

/// A material slot of the model. Which Material asset fills it (embedded, extracted, remapped
/// through `externalObjects`, or found by the legacy material search) is decided by the caller.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelMaterial {
    pub name: String,
    /// The FBX material as the importer describes it (empty for the legacy "No Name" material of
    /// slots without one).
    pub description: MaterialDescription,
    /// The embedded Material sub-asset's fileID.
    pub file_id: FileId,
    /// The Material assigned to this name in `externalObjects`, if any.
    pub remap: Option<ObjectRef>,
}

/// The LODGroup the importer adds to the root when node names end in `_LOD<n>`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelLodGroup {
    pub file_id: FileId,
    /// Per level, the nodes whose renderers it draws.
    pub lods: Vec<ModelLod>,
    /// The levels' bounds in the root's space: centre and largest extent.
    pub local_reference_point: [f32; 3],
    pub size: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelLod {
    pub screen_relative_height: f32,
    pub renderers: Vec<u32>,
}

/// A keyframe of a baked transform curve (seconds from the clip's start).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Key<const N: usize> {
    pub time: f32,
    #[serde(with = "serde_arrays")]
    pub value: [f32; N],
}

/// `[f32; N]` for serde (which derives only up to fixed sizes it knows).
mod serde_arrays {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer, const N: usize>(
        value: &[f32; N],
        s: S,
    ) -> Result<S::Ok, S::Error> {
        value.as_slice().serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>, const N: usize>(
        d: D,
    ) -> Result<[f32; N], D::Error> {
        let v = Vec::<f32>::deserialize(d)?;
        v.try_into()
            .map_err(|_| serde::de::Error::custom("wrong array length"))
    }
}

/// The animated transform of one node in a clip, in Unity's space (local position, rotation as
/// `(x, y, z, w)`, scale). Empty lists: the property is not animated.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NodeCurves {
    /// The node's path from the model root (`""` for the root), as clips bind it.
    pub path: String,
    pub positions: Vec<Key<3>>,
    pub rotations: Vec<Key<4>>,
    pub scales: Vec<Key<3>>,
    /// Per key of `positions`, `rotations` and `scales`, its slopes where the import sets them
    /// (keyframe-reduced clips keep each key's slopes from the every-frame curve; their rotation
    /// keys are already continuous); empty: derived from the keys (see the accessors).
    #[serde(default)]
    pub position_slopes: curves::Slopes<3>,
    #[serde(default)]
    pub rotation_slopes: curves::Slopes<4>,
    #[serde(default)]
    pub scale_slopes: curves::Slopes<3>,
}

impl NodeCurves {
    /// The keys moved `start` seconds earlier (see `take_key_time`).
    pub(super) fn shift(&mut self, start: f32) {
        curves::shift_keys(&mut self.positions, start);
        curves::shift_keys(&mut self.rotations, start);
        curves::shift_keys(&mut self.scales, start);
    }

    /// A node's curves with slopes derived from their keys.
    pub fn new(
        path: String,
        positions: Vec<Key<3>>,
        rotations: Vec<Key<4>>,
        scales: Vec<Key<3>>,
    ) -> Self {
        Self {
            path,
            positions,
            rotations,
            scales,
            position_slopes: Vec::new(),
            rotation_slopes: Vec::new(),
            scale_slopes: Vec::new(),
        }
    }

    /// The position keys' slopes (derived: linear, see [`ModelClip::smooth`]).
    pub fn positions_slopes(&self) -> curves::Slopes<3> {
        explicit_or(&self.position_slopes, &self.positions, false)
    }

    /// The scale keys' slopes (derived: smooth when the clip is).
    pub fn scales_slopes(&self, smooth: bool) -> curves::Slopes<3> {
        explicit_or(&self.scale_slopes, &self.scales, smooth)
    }

    /// The rotation keys as the clip stores them, each in the previous one's hemisphere, and
    /// their slopes (derived: smooth when the clip is).
    pub fn rotation_track(&self, smooth: bool) -> (Vec<Key<4>>, curves::Slopes<4>) {
        if self.rotation_slopes.len() == self.rotations.len() && !self.rotations.is_empty() {
            return (self.rotations.clone(), self.rotation_slopes.clone());
        }
        let keys = curves::continuous_rotations(&self.rotations);
        let slopes = curves::key_slopes(&keys, smooth);
        (keys, slopes)
    }
}

/// `explicit` when it has a slope pair per key, else the keys' derived slopes.
fn explicit_or<const N: usize>(
    explicit: &curves::Slopes<N>,
    keys: &[Key<N>],
    smooth: bool,
) -> curves::Slopes<N> {
    if explicit.len() == keys.len() && !keys.is_empty() {
        explicit.clone()
    } else {
        curves::key_slopes(keys, smooth)
    }
}

/// An animated float of a component in a clip (a blend shape's weight: `blendShape.<name>` on
/// a SkinnedMeshRenderer).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FloatCurve {
    pub path: String,
    pub attribute: String,
    pub class_id: i32,
    pub keys: Vec<Key<1>>,
    /// Per key, its slopes where the import sets them (blend shape weights: smooth on every
    /// frame, or those keyframe reduction keeps); empty: linear.
    #[serde(default)]
    pub slopes: curves::Slopes<1>,
}

impl FloatCurve {
    /// The keys' slopes (derived: linear).
    pub fn key_slopes(&self) -> curves::Slopes<1> {
        explicit_or(&self.slopes, &self.keys, false)
    }
}

/// An AnimationClip sub-asset: one take of the file, or a range of it from the meta's
/// `clipAnimations`, baked to keyframes at the file's frame rate (ufbx's baker).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelClip {
    pub name: String,
    pub file_id: FileId,
    /// Made for the legacy Animation component (`animationType` Legacy).
    pub legacy: bool,
    pub sample_rate: f32,
    /// Where the clip starts on its take, seconds in single precision: its keys' times are the
    /// take's less this (see `take_key_time`); a Humanoid clip's muscle conversion samples from it.
    #[serde(default)]
    pub take_start: f32,
    /// Seconds.
    pub length: f32,
    pub wrap_mode: i32,
    pub loop_time: bool,
    pub loop_blend: bool,
    pub cycle_offset: f32,
    pub curves: Vec<NodeCurves>,
    #[serde(default)]
    pub floats: Vec<FloatCurve>,
    /// The clip's animation events from the importer's settings, times in seconds.
    #[serde(default)]
    pub events: Vec<ClipEvent>,
    /// Curves of `clipAnimations[].curves`: float curves on the root's Animator, named after
    /// the parameter they drive, times in seconds.
    #[serde(default)]
    pub parameters: Vec<ParameterCurve>,
    /// Which transforms keep their curves (`maskType`, `transformMask`, `maskSource`).
    #[serde(default)]
    pub mask: ClipMask,
    #[serde(default)]
    pub additive_reference: AdditiveReference,
    #[serde(default)]
    pub settings: ClipSettings,
    /// The Editor's `__preview__<take>` clip of a whole take (HideInHierarchy).
    #[serde(default)]
    pub preview: bool,
    /// Keys on every frame, rotations and scales with smooth tangents (the mean of the slopes to
    /// the neighbouring keys) and positions linear, as animation compression Off makes them (measured,
    /// tests/projects/modelclips); else linear between the keys.
    #[serde(default)]
    pub smooth: bool,
    /// A Humanoid clip under a reducing animation compression: the error (a fraction, the
    /// importer's Position Error / 100) its muscle curves are reduced with once they are
    /// converted from these every-frame transform curves. The Editor reduces every curve of
    /// such a clip (body, goals, muscles) as a float curve with that one error, whatever the
    /// rotation and scale errors (matches the Unity 6000.0.71f1 Editor, tests/projects/modelclips
    /// HumanReduced, HumanOptimal). None: the keys stay on every frame.
    #[serde(default)]
    pub human_key_reduction: Option<f32>,
    /// A Humanoid clip: the paths of the nodes whose transform curves the clip has beside its
    /// muscle curves, if they turn out not to be bones of the human skeleton (which only the
    /// avatar knows): the nodes the take animates and the clip's mask leaves on. With mask type
    /// None there are none; an asset mask is applied where the model's documents are made.
    /// The curves of every node stay in `curves` for the conversion (matches the Unity
    /// 6000.0.71f1 Editor, tests/projects/modelclips HumanTwistNone, HumanTwistAll,
    /// HumanTwistPart). None for other rigs.
    #[serde(default)]
    pub human_transforms: Option<Vec<String>>,
    /// For a Humanoid clip, the kept transform-channel bitmask (bit 0 = position, bit 1 =
    /// rotation, bit 2 = scale) for each path in `human_transforms`, so non-humanoid extra bones
    /// retain only their animated channels while human skeleton nodes still pass full T/R/S into
    /// muscle conversion (matches the Unity 6000.0.71f1 Editor, `tests/projects/modelanimempty`).
    #[serde(default)]
    pub human_transform_channels: Vec<(String, u8)>,
    /// A Humanoid clip: the parts of the humanoid body its `bodyMask` turns off, one bit per
    /// part in AvatarMaskBodyPart order (Root, Body, Head, LeftLeg, RightLeg, LeftArm,
    /// RightArm, LeftFingers, RightFingers, LeftFootIK, RightFootIK, LeftHandIK, RightHandIK).
    /// The converted clip has no Animator curves of those parts. The Editor takes them from the
    /// meta's `bodyMask` whatever the mask type, also with a mask copied from another asset,
    /// whose own body parts are not read (matches the Unity 6000.0.71f1 Editor,
    /// tests/projects/modelclips HumanMaskBody, HumanMaskAsset, HumanMaskStale, HumanMaskNone,
    /// HumanMaskRest, HumanMaskRoot). 0 for other rigs.
    #[serde(default)]
    pub human_parts_off: u16,
    /// For a partial-take Humanoid clip (`firstFrame`/`lastFrame` differing from the take's full
    /// span), the clip's `(start, end)` time in seconds on the take (`firstFrame / fps`,
    /// `lastFrame / fps` in single precision). When `Some`, `curves` carries the whole take's
    /// transform curves shifted by `take_start` so muscle conversion and keyframe reduction run on
    /// the full take before slicing to `(start, end)` and offsetting body muscles.
    #[serde(default)]
    pub human_clip_range: Option<(f32, f32)>,
}

/// A clip's transform mask. The Editor removes the curves of transforms the mask leaves out
/// (weight 0, or not listed); the curves of their children stay.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub enum ClipMask {
    /// `maskType` None (3): every curve stays, whatever `transformMask` lists.
    #[default]
    None,
    /// `maskType` CreateFromThisModel (0): the meta's `transformMask` (path, weight).
    Paths(Vec<(String, f32)>),
    /// `maskType` CopyFromOther (1): the AvatarMask asset `maskSource` names. The Editor reads
    /// the asset, not the copy in `transformMask`.
    Asset { guid: String, file_id: i64 },
}

/// `hasAdditiveReferencePose` and `additiveReferencePoseFrame`: a frame within the clip refers to
/// the clip itself (time from its first frame); one outside it to the take's preview clip (time
/// from the take's start).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AdditiveReference {
    pub enabled: bool,
    /// The fileID of the reference clip in this model.
    pub clip: Option<i64>,
    pub time: f32,
}

/// The clip settings the importer passes on unchanged (AnimationClipSettings).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClipSettings {
    pub mirror: bool,
    pub orientation_offset_y: f32,
    pub level: f32,
    pub loop_blend_orientation: bool,
    pub loop_blend_position_y: bool,
    pub loop_blend_position_xz: bool,
    pub keep_original_orientation: bool,
    pub keep_original_position_y: bool,
    pub keep_original_position_xz: bool,
    pub height_from_feet: bool,
}

impl Default for ClipSettings {
    fn default() -> Self {
        Self {
            mirror: false,
            orientation_offset_y: 0.0,
            level: 0.0,
            loop_blend_orientation: false,
            loop_blend_position_y: false,
            loop_blend_position_xz: false,
            keep_original_orientation: false,
            keep_original_position_y: true,
            keep_original_position_xz: false,
            height_from_feet: false,
        }
    }
}

/// A float curve with its own tangents (a clip's parameter curve).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ParameterCurve {
    pub name: String,
    pub keys: Vec<CurveKey>,
    pub pre_infinity: i32,
    pub post_infinity: i32,
}

/// A Keyframe as Unity serializes it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CurveKey {
    pub time: f32,
    pub value: f32,
    pub in_slope: f32,
    pub out_slope: f32,
    pub tangent_mode: i32,
    pub weighted_mode: i32,
    pub in_weight: f32,
    pub out_weight: f32,
}

/// An AnimationEvent of an imported clip (`clipAnimations[].events`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClipEvent {
    pub time: f32,
    pub function_name: String,
    pub data: String,
    pub float_parameter: f32,
    pub int_parameter: i32,
    pub message_options: i32,
}

/// An imported model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ImportedModel {
    /// The file name without extension: the root GameObject's name.
    pub name: String,
    /// Depth-first, parents before children; `nodes[0]` is the root.
    pub nodes: Vec<ModelNode>,
    /// The nodes depth first in the file's child order (before `sortHierarchyByName`): the
    /// order of the avatar the importer builds from the model (measured: deoptimizing a
    /// hierarchy recreates bones in this order, tests/projects/animoptimize).
    #[serde(default)]
    pub file_order: Vec<u32>,
    pub meshes: Vec<ModelMesh>,
    pub materials: Vec<ModelMaterial>,
    pub clips: Vec<ModelClip>,
    /// The root's Animator (Generic/Humanoid) or Animation (Legacy) component.
    pub animator: Option<FileId>,
    /// The Avatar sub-asset (Generic/Humanoid).
    pub avatar: Option<FileId>,
    /// A Humanoid avatar's `humanDescription` as the meta has it (bone mapping, T-pose skeleton,
    /// limits and parameters); the engine builds the human from it and the model's hierarchy.
    #[serde(default)]
    pub human_description: Option<Value>,
    /// The LODGroup of the root, when nodes are named as LOD levels.
    #[serde(default)]
    pub lod_group: Option<ModelLodGroup>,
    /// The effective position scale.
    pub scale: f32,
    pub settings: ModelSettings,
    /// Content of the file that was not imported.
    pub warnings: Vec<String>,
    /// The nodes with FBX user properties (`OnPostprocessGameObjectWithUserProperties`): the
    /// node's index and its properties in the file's order.
    #[serde(default)]
    pub user_properties: Vec<(u32, Vec<UserProperty>)>,
    /// Animated FBX user-defined property curves for `OnPostprocessGameObjectWithAnimatedUserProperties`.
    #[serde(default)]
    pub animated_user_properties: Vec<AnimatedUserProperty>,
    /// Animation takes present in the file (`ModelImporter.defaultClipAnimations`).
    #[serde(default)]
    pub takes: Vec<ModelTakeInfo>,
    /// The name of the file's single top-level node when it became the root (which is named
    /// after the file).
    #[serde(default)]
    pub root_node_name: Option<String>,
    /// The meta's fileID table, which [`ImportedModel::hierarchy_file_ids`] takes IDs from.
    #[serde(default)]
    pub file_id_table: FileIdTable,
    /// Why the file's content could not be read, when the Editor logs it: the model is then an
    /// empty file's (see `read_failure`), and its import logs [`ModelReadError::message`].
    #[serde(default)]
    pub read_error: Option<ModelReadError>,
}

/// A model file whose content does not read as a model. The Editor imports it as an empty root
/// and logs an error naming why (matches the Unity 6000.0.71f1 Editor, tests/projects/brokenmodel).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ModelReadError {
    /// No reader recognises the file (no bytes, text or data that is no model).
    Unreadable,
    /// A binary FBX whose content does not read (cut short).
    Corrupted,
    /// A whole ASCII FBX the loader rejects (its reason), which the Editor may read: Unbound
    /// imports an empty root and says so (not measured).
    Unread(String),
}

impl ModelReadError {
    /// The error the import logs for the asset at project path `path`, whose file the project
    /// shows under the directory `root` (the parent of `Application.dataPath`).
    pub fn message(&self, root: &str, path: &str) -> String {
        let root = root.replace('\\', "/");
        let shown = format!("{}/{path}", root.trim_end_matches('/'));
        match self {
            ModelReadError::Unreadable => format!(
                "ImportFBX Errors:\nCouldn't read file {shown}.\nNone of the registered readers can process the file\n\n"
            ),
            ModelReadError::Corrupted => format!(
                "ImportFBX Errors:\nCouldn't import file {shown}.\nFile is corrupted: '{}'\n\n",
                path.rsplit('/').next().unwrap_or(path)
            ),
            ModelReadError::Unread(reason) => format!(
                "Unbound: '{path}' does not read as an FBX ({reason}); it imports as an empty root (the Editor's import of it is not measured)"
            ),
        }
    }
}

/// A user property of a node (an FBX property flagged as user-defined), with the value
/// `OnPostprocessGameObjectWithUserProperties` gets.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UserProperty {
    pub name: String,
    pub value: UserValue,
}

/// A user property's value by its FBX type (matches the Unity 6000.0.71f1 Editor,
/// tests/projects/assetpostprocessors UserProps.fbx): a boolean, an integer, a number of any
/// precision as a float, a string, a vector as `(x, y, z, 0)` and a colour with each channel
/// rounded to 8 bits and alpha 1.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum UserValue {
    Bool(bool),
    Int(i32),
    Float(f32),
    String(String),
    Vector([f32; 4]),
    Color([f32; 4]),
}

/// An object of a model's hierarchy as a postprocessor left it, for its fileID.
pub struct HierarchyObject<'a> {
    pub class_id: i32,
    pub class_name: &'a str,
    /// Its GameObject's path below the root (`""` for the root).
    pub below_root: &'a str,
}

impl ImportedModel {
    /// The fileIDs the hierarchy objects get, in this order, as the import gives them after its
    /// postprocessors: by each object's final path and name (matches the Unity 6000.0.71f1
    /// Editor, tests/projects/assetpostprocessors fileid.*: a renamed node's objects and an added
    /// one hash their paths as they are then), the meta's table first. The objects of an
    /// unchanged hierarchy, given in its depth-first order, get the IDs the import gave them.
    pub fn hierarchy_file_ids(&self, objects: &[HierarchyObject]) -> Vec<i64> {
        let mut ids = FileIdAllocator::new(&self.file_id_table);
        let assets = self
            .meshes
            .iter()
            .map(|m| m.file_id.id)
            .chain(self.materials.iter().map(|m| m.file_id.id))
            .chain(self.clips.iter().map(|c| c.file_id.id))
            .chain(self.avatar.map(|a| a.id));
        for id in assets {
            ids.reserve(id);
        }
        objects
            .iter()
            .map(|o| {
                let (key, path) = if o.below_root.is_empty() {
                    (ROOT_NODE_NAME, STABLE_ROOT_PATH.to_string())
                } else {
                    let name = o.below_root.rsplit('/').next().unwrap_or(o.below_root);
                    (name, format!("{STABLE_ROOT_PATH}/{}", o.below_root))
                };
                hierarchy_id(
                    &mut ids,
                    self.file_id_table.legacy,
                    self.settings.file_ids_generation,
                    o.class_id,
                    o.class_name,
                    key,
                    &path,
                )
                .0
            })
            .collect()
    }

    /// The node whose GameObject or Transform has `file_id`.
    pub fn node_by_file_id(&self, file_id: i64) -> Option<(usize, &ModelNode)> {
        self.nodes
            .iter()
            .enumerate()
            .find(|(_, n)| n.game_object.id == file_id || n.transform.id == file_id)
    }

    /// The mesh with `file_id`.
    pub fn mesh_by_file_id(&self, file_id: i64) -> Option<&ModelMesh> {
        self.meshes.iter().find(|m| m.file_id.id == file_id)
    }
}

impl ClipMask {
    /// Whether the curves of the transform at `path` stay. Listed with weight 0, or not listed
    /// when the mask lists any, the curves go. An asset mask is applied where the model's documents
    /// are made (it is another asset); here it keeps everything.
    pub fn keeps(&self, path: &str) -> bool {
        match self {
            ClipMask::Paths(paths) => mask_keeps(paths, path),
            ClipMask::None | ClipMask::Asset { .. } => true,
        }
    }
}

/// The paths of [`ModelClip::human_transforms`] an asset mask's transform list leaves on (all
/// of them without one).
pub fn human_transforms_kept(listed: &[String], mask: Option<&[(String, f32)]>) -> Vec<String> {
    listed
        .iter()
        .filter(|path| mask.is_none_or(|mask| mask_keeps(mask, path)))
        .cloned()
        .collect()
}

/// An AvatarMask's transform list: a path stays when listed with a weight above one half, or
/// when the list is empty.
pub fn mask_keeps(paths: &[(String, f32)], path: &str) -> bool {
    paths.is_empty() || paths.iter().any(|(p, w)| p == path && *w > 0.5)
}
