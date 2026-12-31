//! The lighting data asset a bake writes beside its scene (`LightingData.asset`), as the Unity
//! 6000.0.71f1 Editor writes it: a binary serialized file of the bake's LightingDataAsset (path
//! ID 112000000) and its LightProbes (25800002), with the Editor's own type trees
//! (`data/serialized-types-<family>.json`, made by tests/projects/bakeenvironment `types.py`).
//! Made here: a bake of the environment alone (no lightmaps, light probes or realtime GI): the
//! scene it belongs to, the Directional Mode, the ambient probe and the default reflection.
use crate::serialized_writer::{self, ExternalFile, File, FileObject, RawNode, RawType};
use anyhow::{Context, Result, bail};
use unbound_compat::{MeasuredFamily, UnityVersion};
use unbound_yaml::{Map, Value};

/// The LightingDataAsset's path ID in its file (its .meta's `mainObjectFileID`).
pub const LIGHTING_DATA_PATH_ID: i64 = 112_000_000;
/// The LightProbes' path ID.
const LIGHT_PROBES_PATH_ID: i64 = 25_800_002;
/// The path ID a scene file's SceneAsset has.
const SCENE_ASSET_PATH_ID: i64 = 102_900_000;
/// The path ID of a cubemap imported from an image (a reflection probe's EXR).
const CUBEMAP_PATH_ID: i64 = 8_900_000;
/// A renderer's dynamic (realtime) lightmap index for none.
const NO_DYNAMIC_LIGHTMAP: &str = "65535";
/// The path ID of an imported image's texture.
const TEXTURE_PATH_ID: i64 = 2_800_000;
/// A project asset in a file's list of external files.
const ASSET_FILE: i32 = 3;
/// The platform an Editor's project files are written for.
const EDITOR_PLATFORM: i32 = -2;
/// The LightProbes' hide flags (HideInHierarchy | DontSaveInEditor).
const LIGHT_PROBES_HIDE_FLAGS: &str = "9";
/// The version of the realtime GI data's format a bake writes (Unity 6000.0's).
const REALTIME_DATA_VERSION: &str = "112";
/// The realtime GI data of a bake without realtime GI: an empty archive of the release that
/// writes it: its header (signature, format 8, the "5.x.x" player version, the release, its size,
/// the sizes of its blocks' table compressed and not, its flags: LZ4HC, the table at the end),
/// padding to 16 bytes (which the Editor leaves unset; zeros here) and the table.
fn empty_realtime_archive(unity_version: &str) -> Vec<u8> {
    /// The blocks' table of an archive with no files, compressed (LZ4HC), and its size whole.
    const EMPTY_TABLE: [u8; 10] = [0x1e, 0x00, 0x01, 0x00, 0x50, 0x00, 0x00, 0x00, 0x00, 0x00];
    const TABLE_SIZE: u32 = 24;
    const FLAGS: u32 = 0xc3;
    let mut header = Vec::new();
    header.extend(b"UnityFS\0");
    header.extend(8u32.to_be_bytes());
    header.extend(b"5.x.x\0");
    header.extend(unity_version.as_bytes());
    header.push(0);
    let fields_at = header.len();
    header.extend([0u8; 8]); // the size, below
    header.extend((EMPTY_TABLE.len() as u32).to_be_bytes());
    header.extend(TABLE_SIZE.to_be_bytes());
    header.extend(FLAGS.to_be_bytes());
    header.resize(header.len().next_multiple_of(16), 0);
    header.extend(EMPTY_TABLE);
    let size = header.len() as u64;
    header[fields_at..fields_at + 8].copy_from_slice(&size.to_be_bytes());
    header
}

/// The measured type trees of a release family's lighting data.
fn measured(family: MeasuredFamily) -> &'static str {
    match family {
        MeasuredFamily::Unity6000_0 => include_str!("../data/serialized-types-6000.0.json"),
    }
}

/// The type trees of `unity_version`'s family (a loud failure outside every measured family).
fn types(unity_version: &str) -> Result<Vec<RawType>> {
    let version: UnityVersion = unity_version
        .parse()
        .with_context(|| format!("the Unity release {unity_version:?}"))?;
    let family = version.measured_family().with_context(|| {
        format!("the lighting data of Unity {unity_version} is not measured (its release family)")
    })?;
    let text = measured(family);
    let table: serde_json::Value = serde_json::from_str(text)?;
    let hex16 = |v: &serde_json::Value| -> Result<[u8; 16]> {
        let text = v.as_str().context("a hash")?;
        let bytes: Vec<u8> = (0..16)
            .map(|k| u8::from_str_radix(&text[2 * k..2 * k + 2], 16))
            .collect::<Result<_, _>>()?;
        Ok(bytes.try_into().unwrap())
    };
    let mut out = Vec::new();
    for t in table["types"].as_array().context("types")? {
        let strings_hex = t["strings"].as_str().context("strings")?;
        let strings = (0..strings_hex.len() / 2)
            .map(|k| u8::from_str_radix(&strings_hex[2 * k..2 * k + 2], 16))
            .collect::<Result<_, _>>()?;
        let nodes = t["nodes"]
            .as_array()
            .context("nodes")?
            .iter()
            .map(|n| -> Result<RawNode> {
                let f = |k: usize| n[k].as_u64().context("a node field");
                Ok(RawNode {
                    version: f(0)? as u16,
                    level: f(1)? as u8,
                    type_flags: f(2)? as u8,
                    type_offset: f(3)? as u32,
                    name_offset: f(4)? as u32,
                    byte_size: n[5].as_i64().context("a node field")? as i32,
                    index: n[6].as_i64().context("a node field")? as i32,
                    meta_flag: f(7)? as u32,
                    ref_hash: f(8)?,
                })
            })
            .collect::<Result<_>>()?;
        out.push(RawType {
            class_id: t["classId"].as_i64().context("classId")? as i32,
            stripped: t["stripped"].as_u64().context("stripped")? as u8,
            script_index: t["scriptIndex"].as_i64().context("scriptIndex")? as i16,
            script_hash: t["scriptHash"]
                .as_str()
                .map(|_| hex16(&t["scriptHash"]))
                .transpose()?,
            hash: hex16(&t["hash"])?,
            nodes,
            strings,
            dependencies: t["dependencies"]
                .as_array()
                .context("dependencies")?
                .iter()
                .map(|d| d.as_i64().unwrap_or(0) as i32)
                .collect(),
        });
    }
    Ok(out)
}

/// What a bake of the environment alone puts in its lighting data.
pub struct Environment {
    /// The release that writes the file ("6000.0.71f1"): its family's measured type trees are
    /// written.
    pub unity_version: String,
    /// The scene's GUID (its .meta's).
    pub scene_guid: [u8; 16],
    /// The Lighting Settings' Directional Mode (0 non-directional, 1 directional).
    pub lightmaps_mode: i32,
    /// The ambient probe, 27 coefficients (red, green, blue), linear.
    pub ambient_probe: [f32; 27],
    /// The default reflection's image (its .meta's GUID), where the bake made one.
    pub reflection_guid: Option<[u8; 16]>,
}

/// What a bake with baked global illumination adds to its lighting data.
#[derive(Clone, Debug, Default)]
pub struct Baked {
    /// Each lightmap's images, in order.
    pub lightmaps: Vec<LightmapImages>,
    /// Extracted ambient occlusion images (`Lightmap-N_ao.exr`), in lightmap order, where
    /// `LightingSettings.extractAO` is enabled.
    pub ao_textures: Vec<[u8; 16]>,
    /// The renderers with a lightmap, in the bake's order.
    pub renderers: Vec<LightmappedRenderer>,
    /// The bake's lights, in its order.
    pub lights: Vec<BakedLight>,
    /// The bake's light probes, where it has any.
    pub light_probes: Option<LightProbes>,
    /// Precomputed realtime GI mapping and payload bundle, where realtime GI is baked.
    pub realtime: Option<Realtime>,
}

/// Precomputed realtime GI data written into `LightingDataAsset` (`m_EnlightenSceneMapping`,
/// `m_EnlightenSceneMappingRendererIDs`, `m_EnlightenData`, and dynamic lightmap fields on
/// `m_LightmappedRendererData`).
#[derive(Clone, Debug, Default)]
pub struct Realtime {
    pub systems: Vec<RealtimeSystem>,
    pub atlases: Vec<RealtimeAtlas>,
    pub renderers: Vec<RealtimeRenderer>,
    pub probe_sets: Vec<[u8; 16]>,
    /// UnityFS archive bytes stored in `m_EnlightenData`.
    pub enlighten_data: Vec<u8>,
}

#[derive(Clone, Copy, Debug)]
pub struct RealtimeSystem {
    pub renderer_index: i32,
    pub renderer_size: i32,
    pub atlas_index: i32,
    pub atlas_offset_x: i32,
    pub atlas_offset_y: i32,
    pub input_hash: [u8; 16],
    pub radiosity_hash: [u8; 16],
}

#[derive(Clone, Copy, Debug)]
pub struct RealtimeAtlas {
    pub atlas_size: i32,
    pub atlas_hash: [u8; 16],
    pub first_system_id: i32,
}

#[derive(Clone, Copy, Debug)]
pub struct RealtimeRenderer {
    pub object_id: i64,
    pub prefab_id: i64,
    pub system_id: i32,
    pub st_in_system: [f32; 4],
    pub dynamic_lightmap_index: i32,
    pub dynamic_scale_offset: [f32; 4],
    pub instance_hash: [u8; 16],
    pub geometry_hash: [u8; 16],
}

/// A bake's light probes as its LightProbes object keeps them.
#[derive(Clone, Debug, Default)]
pub struct LightProbes {
    /// The probes' points, set by set.
    pub positions: Vec<[f32; 3]>,
    /// Each set (a Light Probe Group): its first probe, its count and its hash.
    pub sets: Vec<ProbeSet>,
    /// Each probe's coefficients (red's nine, green's, blue's).
    pub coefficients: Vec<[f32; 27]>,
    /// Each probe's occlusion of the mixed lights (none in the Baked Indirect mode).
    pub occlusion: Vec<ProbeOcclusion>,
    /// The cells the probes' points make (inner, then outer).
    pub tetrahedra: Vec<Tetrahedron>,
    /// Each probe's ray out of the hull (zeros inside it).
    pub hull_rays: Vec<[f32; 3]>,
}

#[derive(Clone, Copy, Debug)]
pub struct ProbeSet {
    pub offset: i32,
    pub size: i32,
    pub hash: [u8; 16],
}

#[derive(Clone, Copy, Debug)]
pub struct ProbeOcclusion {
    /// The mixed lights' places in the bake's lights (-1 for none).
    pub lights: [i32; 4],
    /// Their shadowmask channels (255 for none).
    pub channels: [u8; 4],
    pub occlusion: [f32; 4],
}

/// A cell of the probes: its probes (an outer cell's fourth -1, or -2 where it has no matrix of
/// its own), the cells across its faces, its matrix (three rows of four) and whether it is valid.
#[derive(Clone, Copy, Debug)]
pub struct Tetrahedron {
    pub indices: [i32; 4],
    pub neighbors: [i32; 4],
    pub matrix: [[f32; 4]; 3],
    pub valid: bool,
}

/// A lightmap's images, their .meta's GUIDs: its light (Lightmap-N_comp_light.exr), and where
/// the bake makes them its directions (Lightmap-N_comp_dir.png) and its shadowmask
/// (Lightmap-N_comp_shadowmask.png).
#[derive(Clone, Copy, Debug)]
pub struct LightmapImages {
    pub light: [u8; 16],
    pub directions: Option<[u8; 16]>,
    pub shadowmask: Option<[u8; 16]>,
}

/// A renderer's place in the lightmaps (Renderer.lightmapIndex and lightmapScaleOffset).
#[derive(Clone, Copy, Debug)]
pub struct LightmappedRenderer {
    /// Its file ID in the scene.
    pub file_id: i64,
    pub lightmap_index: i32,
    pub scale_offset: [f32; 4],
}

/// What the bake did with a light (Light.bakingOutput).
#[derive(Clone, Copy, Debug)]
pub struct BakedLight {
    /// Its file ID in the scene.
    pub file_id: i64,
    /// LightmapBakeType: 2 baked, 1 mixed.
    pub bake_type: i32,
    /// MixedLightingMode: 0 Baked Indirect, 1 Subtractive, 2 Shadowmask.
    pub mixed_mode: i32,
    /// The shadowmask channel, -1 for none.
    pub occlusion_mask_channel: i32,
    pub probe_occlusion_light_index: i32,
}

/// A GUID as a .meta writes it (32 hex digits, each byte's low nibble first) in a file's bytes.
pub fn guid_bytes(text: &str) -> Result<[u8; 16]> {
    if text.len() != 32 {
        bail!("a GUID of {} digits", text.len());
    }
    let mut out = [0u8; 16];
    for (k, byte) in out.iter_mut().enumerate() {
        let swapped = format!("{}{}", &text[2 * k + 1..2 * k + 2], &text[2 * k..2 * k + 1]);
        *byte = u8::from_str_radix(&swapped, 16)?;
    }
    Ok(out)
}

/// The lighting data file's bytes of a bake of the environment alone.
pub fn environment(environment: &Environment) -> Result<Vec<u8>> {
    baked(environment, &Baked::default())
}

/// The lighting data file's bytes: the environment's, and the baked lightmaps, their renderers
/// and the bake's lights.
pub fn baked(environment: &Environment, baked: &Baked) -> Result<Vec<u8>> {
    let types = types(&environment.unity_version)?;
    let index = |class: i32| {
        types
            .iter()
            .position(|t| t.class_id == class)
            .with_context(|| format!("no type tree of class {class}"))
    };
    let (data_type, probes_type) = (index(1120)?, index(258)?);
    let pptr = |file: i32, path: i64| {
        Value::Map(Map::from(vec![
            ("m_FileID".into(), Value::Scalar(file.to_string())),
            ("m_PathID".into(), Value::Scalar(path.to_string())),
        ]))
    };
    let mut data = default_value(&types[data_type], 0);
    set(&mut data, "m_Name", Value::Scalar("LightingData".into()))?;
    set(&mut data, "m_Scene", pptr(1, SCENE_ASSET_PATH_ID))?;
    set(&mut data, "m_LightProbes", pptr(0, LIGHT_PROBES_PATH_ID))?;
    set(
        &mut data,
        "m_LightmapsMode",
        Value::Scalar(environment.lightmaps_mode.to_string()),
    )?;
    let probe = data
        .get_mut_field("m_BakedAmbientProbeInLinear")
        .context("no ambient probe field")?;
    for (k, v) in environment.ambient_probe.iter().enumerate() {
        probe.set_field(&format!("sh[{k:2}]"), Value::Scalar(format!("{v:?}")))?;
    }
    let mut externals = vec![ExternalFile {
        guid: environment.scene_guid,
        kind: ASSET_FILE,
        path: String::new(),
    }];
    // The lightmaps' images name files of their own, after the scene and before the
    // reflection's: each lightmap's light, then its directions or shadowmask.
    let mut lightmaps = Vec::new();
    for images in &baked.lightmaps {
        let mut entry = element_default(&types[data_type], "m_Lightmaps")?;
        for (field, guid) in [
            ("m_Lightmap", Some(images.light)),
            ("m_DirLightmap", images.directions),
            ("m_ShadowMask", images.shadowmask),
        ] {
            let Some(guid) = guid else { continue };
            externals.push(ExternalFile {
                guid,
                kind: ASSET_FILE,
                path: String::new(),
            });
            entry.set_field(field, pptr(externals.len() as i32, TEXTURE_PATH_ID))?;
        }
        lightmaps.push(entry);
    }
    set(&mut data, "m_Lightmaps", Value::Seq(lightmaps))?;
    // Extracted ambient occlusion textures follow the lightmaps' images and precede the
    // reflection cubemap (tests/projects/bakedbuffers AoExtract*).
    let mut ao_textures = Vec::with_capacity(baked.ao_textures.len());
    for &guid in &baked.ao_textures {
        externals.push(ExternalFile {
            guid,
            kind: ASSET_FILE,
            path: String::new(),
        });
        ao_textures.push(pptr(externals.len() as i32, TEXTURE_PATH_ID));
    }
    set(&mut data, "m_AOTextures", Value::Seq(ao_textures))?;
    let mut renderers = Vec::new();
    let mut renderer_ids = Vec::new();
    let set_st = |entry: &mut Value, field: &str, values: [f32; 4]| -> Result<()> {
        let st = entry
            .get_mut_field(field)
            .with_context(|| format!("no {field}"))?;
        for (name, v) in ["x", "y", "z", "w"].iter().zip(values) {
            st.set_field(name, Value::Scalar(format!("{v:?}")))?;
        }
        Ok(())
    };
    let set_hash = |parent: &mut Value, field: &str, bytes: &[u8; 16]| -> Result<()> {
        let h = parent
            .get_mut_field(field)
            .with_context(|| format!("no {field}"))?;
        for (k, b) in bytes.iter().enumerate() {
            h.set_field(&format!("bytes[{k}]"), Value::Scalar(b.to_string()))?;
        }
        Ok(())
    };
    let identity_st = [1.0f32, 1.0, 0.0, 0.0];
    let mut realtime_by_id = std::collections::HashMap::new();
    if let Some(rt) = &baked.realtime {
        for r in &rt.renderers {
            realtime_by_id.insert((r.object_id, r.prefab_id), *r);
        }
    }
    let mut written_ids = std::collections::HashSet::new();
    for r in &baked.renderers {
        let mut entry = element_default(&types[data_type], "m_LightmappedRendererData")?;
        if let Some(dyn_r) = realtime_by_id.get(&(r.file_id, 0)) {
            entry.set_field(
                "lightmapIndexDynamic",
                Value::Scalar(dyn_r.dynamic_lightmap_index.to_string()),
            )?;
            set_st(&mut entry, "lightmapSTDynamic", dyn_r.dynamic_scale_offset)?;
        } else {
            // As the Editor writes a renderer without realtime GI or terrain: no dynamic lightmap,
            // identity scale and offsets (tests/projects/bakedbuffers lightingData.json).
            entry.set_field(
                "lightmapIndexDynamic",
                Value::Scalar(NO_DYNAMIC_LIGHTMAP.into()),
            )?;
            set_st(&mut entry, "lightmapSTDynamic", identity_st)?;
        }
        set_st(&mut entry, "terrainDynamicUVST", identity_st)?;
        set_st(&mut entry, "terrainChunkDynamicUVST", identity_st)?;
        entry.set_field("lightmapIndex", Value::Scalar(r.lightmap_index.to_string()))?;
        set_st(&mut entry, "lightmapST", r.scale_offset)?;
        renderers.push(entry);
        renderer_ids.push(object_id(
            &types[data_type],
            "m_LightmappedRendererDataIDs",
            r.file_id,
        )?);
        written_ids.insert((r.file_id, 0));
    }
    if let Some(rt) = &baked.realtime {
        for r in &rt.renderers {
            if !written_ids.insert((r.object_id, r.prefab_id)) {
                continue;
            }
            let mut entry = element_default(&types[data_type], "m_LightmappedRendererData")?;
            entry.set_field("lightmapIndex", Value::Scalar(NO_DYNAMIC_LIGHTMAP.into()))?;
            set_st(&mut entry, "lightmapST", identity_st)?;
            entry.set_field(
                "lightmapIndexDynamic",
                Value::Scalar(r.dynamic_lightmap_index.to_string()),
            )?;
            set_st(&mut entry, "lightmapSTDynamic", r.dynamic_scale_offset)?;
            set_st(&mut entry, "terrainDynamicUVST", identity_st)?;
            set_st(&mut entry, "terrainChunkDynamicUVST", identity_st)?;
            renderers.push(entry);
            let mut id = element_default(&types[data_type], "m_LightmappedRendererDataIDs")?;
            id.set_field("targetObject", Value::Scalar(r.object_id.to_string()))?;
            id.set_field("targetPrefab", Value::Scalar(r.prefab_id.to_string()))?;
            renderer_ids.push(id);
        }
    }
    set(
        &mut data,
        "m_LightmappedRendererData",
        Value::Seq(renderers),
    )?;
    set(
        &mut data,
        "m_LightmappedRendererDataIDs",
        Value::Seq(renderer_ids),
    )?;
    if let Some(rt) = &baked.realtime {
        let mut mapped_renderers = Vec::with_capacity(rt.renderers.len());
        let mut mapped_ids = Vec::with_capacity(rt.renderers.len());
        for r in &rt.renderers {
            let mut entry =
                element_default(&types[data_type], "m_EnlightenSceneMapping/m_Renderers")?;
            entry.set_field("systemId", Value::Scalar(r.system_id.to_string()))?;
            set_st(&mut entry, "dynamicLightmapSTInSystem", r.st_in_system)?;
            set_hash(&mut entry, "instanceHash", &r.instance_hash)?;
            set_hash(&mut entry, "geometryHash", &r.geometry_hash)?;
            mapped_renderers.push(entry);
            let mut id = element_default(&types[data_type], "m_EnlightenSceneMappingRendererIDs")?;
            id.set_field("targetObject", Value::Scalar(r.object_id.to_string()))?;
            id.set_field("targetPrefab", Value::Scalar(r.prefab_id.to_string()))?;
            mapped_ids.push(id);
        }
        let mut mapped_systems = Vec::with_capacity(rt.systems.len());
        for s in &rt.systems {
            let mut entry =
                element_default(&types[data_type], "m_EnlightenSceneMapping/m_Systems")?;
            entry.set_field("rendererIndex", Value::Scalar(s.renderer_index.to_string()))?;
            entry.set_field("rendererSize", Value::Scalar(s.renderer_size.to_string()))?;
            entry.set_field("atlasIndex", Value::Scalar(s.atlas_index.to_string()))?;
            entry.set_field("atlasOffsetX", Value::Scalar(s.atlas_offset_x.to_string()))?;
            entry.set_field("atlasOffsetY", Value::Scalar(s.atlas_offset_y.to_string()))?;
            set_hash(&mut entry, "inputSystemHash", &s.input_hash)?;
            set_hash(&mut entry, "radiositySystemHash", &s.radiosity_hash)?;
            mapped_systems.push(entry);
        }
        let mut mapped_atlases = Vec::with_capacity(rt.atlases.len());
        for a in &rt.atlases {
            let mut entry =
                element_default(&types[data_type], "m_EnlightenSceneMapping/m_SystemAtlases")?;
            entry.set_field("atlasSize", Value::Scalar(a.atlas_size.to_string()))?;
            entry.set_field(
                "firstSystemId",
                Value::Scalar(a.first_system_id.to_string()),
            )?;
            set_hash(&mut entry, "atlasHash", &a.atlas_hash)?;
            mapped_atlases.push(entry);
        }
        let mut mapped_probesets = Vec::with_capacity(rt.probe_sets.len());
        for ps in &rt.probe_sets {
            let mut entry =
                element_default(&types[data_type], "m_EnlightenSceneMapping/m_Probesets")?;
            for (k, b) in ps.iter().enumerate() {
                entry.set_field(&format!("bytes[{k}]"), Value::Scalar(b.to_string()))?;
            }
            mapped_probesets.push(entry);
        }
        let mapping = data
            .get_mut_field("m_EnlightenSceneMapping")
            .context("no m_EnlightenSceneMapping")?;
        mapping.set_field("m_Renderers", Value::Seq(mapped_renderers))?;
        mapping.set_field("m_Systems", Value::Seq(mapped_systems))?;
        mapping.set_field("m_SystemAtlases", Value::Seq(mapped_atlases))?;
        mapping.set_field("m_Probesets", Value::Seq(mapped_probesets))?;
        set(
            &mut data,
            "m_EnlightenSceneMappingRendererIDs",
            Value::Seq(mapped_ids),
        )?;
    }
    let mut lights = Vec::new();
    let mut outputs = Vec::new();
    for l in &baked.lights {
        lights.push(object_id(&types[data_type], "m_Lights", l.file_id)?);
        let mut output = element_default(&types[data_type], "m_LightBakingOutputs")?;
        output.set_field(
            "probeOcclusionLightIndex",
            Value::Scalar(l.probe_occlusion_light_index.to_string()),
        )?;
        output.set_field(
            "occlusionMaskChannel",
            Value::Scalar(l.occlusion_mask_channel.to_string()),
        )?;
        let mode = output
            .get_mut_field("lightmapBakeMode")
            .context("no lightmapBakeMode")?;
        mode.set_field("lightmapBakeType", Value::Scalar(l.bake_type.to_string()))?;
        mode.set_field("mixedLightingMode", Value::Scalar(l.mixed_mode.to_string()))?;
        output.set_field("isBaked", Value::Scalar("true".into()))?;
        outputs.push(output);
    }
    set(&mut data, "m_Lights", Value::Seq(lights))?;
    set(&mut data, "m_LightBakingOutputs", Value::Seq(outputs))?;
    if let Some(guid) = environment.reflection_guid {
        externals.push(ExternalFile {
            guid,
            kind: ASSET_FILE,
            path: String::new(),
        });
        set(
            &mut data,
            "m_BakedReflectionProbeCubemaps",
            Value::Seq(vec![pptr(externals.len() as i32, CUBEMAP_PATH_ID)]),
        )?;
    }
    let enlighten_bytes = match &baked.realtime {
        Some(rt) => rt.enlighten_data.as_slice(),
        None => &empty_realtime_archive(&environment.unity_version),
    };
    set(
        &mut data,
        "m_EnlightenData",
        Value::Scalar(enlighten_bytes.iter().map(|b| format!("{b:02x}")).collect()),
    )?;
    set(
        &mut data,
        "m_EnlightenDataVersion",
        Value::Scalar(REALTIME_DATA_VERSION.into()),
    )?;
    let mut probes = default_value(&types[probes_type], 0);
    set(
        &mut probes,
        "m_ObjectHideFlags",
        Value::Scalar(LIGHT_PROBES_HIDE_FLAGS.into()),
    )?;
    set(&mut probes, "m_Name", Value::Scalar("(Clone)".into()))?;
    if let Some(light_probes) = &baked.light_probes {
        write_light_probes(&types[probes_type], &mut probes, light_probes)?;
    }
    let objects = vec![
        FileObject {
            path_id: LIGHT_PROBES_PATH_ID,
            type_index: probes_type,
            data: serialized_writer::write_value(&types[probes_type], &probes)?,
        },
        FileObject {
            path_id: LIGHTING_DATA_PATH_ID,
            type_index: data_type,
            data: serialized_writer::write_value(&types[data_type], &data)?,
        },
    ];
    Ok(serialized_writer::write(&File {
        unity_version: environment.unity_version.clone(),
        platform: EDITOR_PLATFORM,
        types,
        objects,
        // The lighting data first, then its light probes.
        data_order: vec![1, 0],
        externals,
    }))
}

/// A node's value as a new object of the type has it: zeros, empty strings and arrays.
fn default_value(t: &RawType, i: usize) -> Value {
    let kids = t.children_of(i);
    let type_name = t.type_name(i);
    if type_name == "TypelessData" {
        return Value::Scalar(String::new());
    }
    if kids.is_empty() {
        return Value::Scalar(if type_name == "bool" { "false" } else { "0" }.into());
    }
    if t.nodes[kids[0]].type_flags & 1 != 0 {
        let element = t.children_of(kids[0]).get(1).copied();
        let bytes = element.is_some_and(|e| {
            t.children_of(e).is_empty() && matches!(t.type_name(e), "char" | "UInt8" | "SInt8")
        });
        return if bytes {
            Value::Scalar(String::new())
        } else {
            Value::Seq(Vec::new())
        };
    }
    Value::Map(Map::from(
        kids.iter()
            .map(|&k| (t.field_name(k).to_string(), default_value(t, k)))
            .collect::<Vec<_>>(),
    ))
}

/// A new element of the top-level array field `field` of type `t`.
fn element_default(t: &RawType, field: &str) -> Result<Value> {
    let mut node = 0;
    for name in field.split('/') {
        node = t
            .children_of(node)
            .into_iter()
            .find(|&k| t.field_name(k) == name)
            .with_context(|| format!("no field `{field}`"))?;
    }
    let array = *t.children_of(node).first().context("not an array")?;
    let element = *t
        .children_of(array)
        .get(1)
        .context("an array without elements")?;
    Ok(default_value(t, element))
}

/// Fills the LightProbes object `probes` (of type `t`) with a bake's light probes.
fn write_light_probes(t: &RawType, probes: &mut Value, lp: &LightProbes) -> Result<()> {
    let float = |v: f32| Value::Scalar(format!("{v:?}"));
    let int = |v: i32| Value::Scalar(v.to_string());
    let vector = |field: &str, v: [f32; 3]| -> Result<Value> {
        let mut out = element_default(t, field)?;
        for (name, c) in ["x", "y", "z"].iter().zip(v) {
            out.set_field(name, float(c))?;
        }
        Ok(out)
    };
    let mut sets = Vec::new();
    for set in &lp.sets {
        let mut entry = element_default(t, "m_Data/m_ProbeSets")?;
        entry.set_field("m_Offset", int(set.offset))?;
        entry.set_field("m_Size", int(set.size))?;
        let hash = entry.get_mut_field("m_Hash").context("no m_Hash")?;
        for (k, b) in set.hash.iter().enumerate() {
            hash.set_field(&format!("bytes[{k}]"), Value::Scalar(b.to_string()))?;
        }
        sets.push(entry);
    }
    let mut tetrahedra = Vec::new();
    for cell in &lp.tetrahedra {
        let mut entry = element_default(t, "m_Data/m_Tetrahedralization/m_Tetrahedra")?;
        for k in 0..4 {
            entry.set_field(&format!("indices[{k}]"), int(cell.indices[k]))?;
            entry.set_field(&format!("neighbors[{k}]"), int(cell.neighbors[k]))?;
        }
        let matrix = entry.get_mut_field("matrix").context("no matrix")?;
        for (r, row) in cell.matrix.iter().enumerate() {
            for (c, v) in row.iter().enumerate() {
                matrix.set_field(&format!("e{r}{c}"), float(*v))?;
            }
        }
        entry.set_field("isValid", Value::Scalar(cell.valid.to_string()))?;
        tetrahedra.push(entry);
    }
    let rays = lp
        .hull_rays
        .iter()
        .map(|&r| vector("m_Data/m_Tetrahedralization/m_HullRays", r))
        .collect::<Result<Vec<_>>>()?;
    let positions = lp
        .positions
        .iter()
        .map(|&p| vector("m_Data/m_Positions", p))
        .collect::<Result<Vec<_>>>()?;
    let mut coefficients = Vec::new();
    for c in &lp.coefficients {
        let mut entry = element_default(t, "m_BakedCoefficients")?;
        for (k, v) in c.iter().enumerate() {
            entry.set_field(&format!("sh[{k:2}]"), float(*v))?;
        }
        coefficients.push(entry);
    }
    let mut occlusion = Vec::new();
    for o in &lp.occlusion {
        let mut entry = element_default(t, "m_BakedLightOcclusion")?;
        entry.set_field(
            "m_ProbeOcclusionLightIndex",
            Value::Seq(o.lights.iter().map(|&l| int(l)).collect()),
        )?;
        entry.set_field(
            "m_Occlusion",
            Value::Seq(o.occlusion.iter().map(|&v| float(v)).collect()),
        )?;
        entry.set_field(
            "m_OcclusionMaskChannel",
            Value::Scalar(o.channels.iter().map(|b| format!("{b:02x}")).collect()),
        )?;
        occlusion.push(entry);
    }
    let data = probes.get_mut_field("m_Data").context("no m_Data")?;
    data.set_field("m_ProbeSets", Value::Seq(sets))?;
    data.set_field("m_Positions", Value::Seq(positions))?;
    let cells = data
        .get_mut_field("m_Tetrahedralization")
        .context("no m_Tetrahedralization")?;
    cells.set_field("m_Tetrahedra", Value::Seq(tetrahedra))?;
    cells.set_field("m_HullRays", Value::Seq(rays))?;
    probes.set_field("m_BakedCoefficients", Value::Seq(coefficients))?;
    probes.set_field("m_BakedLightOcclusion", Value::Seq(occlusion))?;
    Ok(())
}

/// A scene object's identifier (SceneObjectIdentifier) as an element of the array `field`.
fn object_id(t: &RawType, field: &str, file_id: i64) -> Result<Value> {
    let mut id = element_default(t, field)?;
    id.set_field("targetObject", Value::Scalar(file_id.to_string()))?;
    id.set_field("targetPrefab", Value::Scalar("0".into()))?;
    Ok(id)
}

fn set(value: &mut Value, field: &str, to: Value) -> Result<()> {
    value.set_field(field, to)
}

trait Fields {
    fn get_mut_field(&mut self, field: &str) -> Option<&mut Value>;
    fn set_field(&mut self, field: &str, to: Value) -> Result<()>;
}

impl Fields for Value {
    fn get_mut_field(&mut self, field: &str) -> Option<&mut Value> {
        match self {
            Value::Map(map) => map.get_mut(field),
            _ => None,
        }
    }

    fn set_field(&mut self, field: &str, to: Value) -> Result<()> {
        *self
            .get_mut_field(field)
            .with_context(|| format!("no field `{field}`"))? = to;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::serialized::SerializedFile;

    fn reference(scene: &str) -> Vec<u8> {
        std::fs::read(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
            "../../tests/projects/bakeenvironment/Reference/unity-6000.0.71f1/{scene}/written/LightingData.asset"
        )))
        .unwrap()
    }

    /// The ambient probe the reference holds.
    fn probe_of(data: &[u8]) -> [f32; 27] {
        let file = SerializedFile::parse(data).unwrap();
        let value = file.read(LIGHTING_DATA_PATH_ID).unwrap();
        let probe = value.get("m_BakedAmbientProbeInLinear").unwrap();
        std::array::from_fn(|k| {
            probe
                .get(&format!("sh[{k:2}]"))
                .unwrap()
                .as_str()
                .unwrap()
                .parse()
                .unwrap()
        })
    }

    #[test]
    fn the_lighting_data_of_an_environment_bake_is_the_editors() {
        // With a sky (the reflection's GUID is zeros in the reference, new with every bake),
        // and without one (no reflection).
        for (scene, reflection) in [("EnvSky", Some([0u8; 16])), ("EnvNoSky", None)] {
            let expected = reference(scene);
            let externals = serialized_writer::raw_externals(&expected).unwrap();
            let made = environment(&Environment {
                unity_version: "6000.0.71f1".into(),
                scene_guid: externals[0].guid,
                lightmaps_mode: 1,
                ambient_probe: probe_of(&expected),
                reflection_guid: reflection,
            })
            .unwrap();
            let first = made.iter().zip(&expected).position(|(a, b)| a != b);
            assert!(
                made.len() == expected.len() && first.is_none(),
                "{scene}: {} bytes, expected {}; first difference at {first:?}",
                made.len(),
                expected.len()
            );
        }
    }

    #[test]
    fn the_baked_lightmaps_renderers_and_lights_are_written() {
        let environment = Environment {
            unity_version: "6000.0.71f1".into(),
            scene_guid: [1; 16],
            lightmaps_mode: 0,
            ambient_probe: [0.0; 27],
            reflection_guid: Some([4; 16]),
        };
        let made = baked(
            &environment,
            &Baked {
                lightmaps: vec![
                    // (A lightmap with its directions and one with its shadowmask: the files'
                    // order per lightmap, each image's pointer.)
                    LightmapImages {
                        light: [2; 16],
                        directions: Some([5; 16]),
                        shadowmask: None,
                    },
                    LightmapImages {
                        light: [3; 16],
                        directions: None,
                        shadowmask: Some([6; 16]),
                    },
                ],
                ao_textures: Vec::new(),
                renderers: vec![
                    LightmappedRenderer {
                        file_id: 1161936178,
                        lightmap_index: 0,
                        scale_offset: [0.33057046, 0.33057046, 0.6549093, 0.15490928],
                    },
                    LightmappedRenderer {
                        file_id: 267123693,
                        lightmap_index: 1,
                        scale_offset: [0.625, 0.625, 0.0, 0.0],
                    },
                ],
                lights: vec![BakedLight {
                    file_id: 1569681067,
                    bake_type: 2,
                    mixed_mode: 0,
                    occlusion_mask_channel: -1,
                    probe_occlusion_light_index: 0,
                }],
                light_probes: None,
                realtime: None,
            },
        )
        .unwrap();
        // The files named: the scene, each lightmap's light and then its directions or
        // shadowmask, in order, then the reflection.
        let externals = serialized_writer::raw_externals(&made).unwrap();
        assert_eq!(
            externals.iter().map(|e| e.guid[0]).collect::<Vec<_>>(),
            [1, 2, 5, 3, 6, 4]
        );
        let file = SerializedFile::parse(&made).unwrap();
        let data = file.read(LIGHTING_DATA_PATH_ID).unwrap();
        let lightmaps = data.get("m_Lightmaps").unwrap().as_seq().unwrap();
        let image = |k: usize, image: &str, field: &str| {
            lightmaps[k]
                .get(image)
                .unwrap()
                .get(field)
                .unwrap()
                .as_str()
                .unwrap()
                .to_string()
        };
        let lightmap = |k: usize, field: &str| image(k, "m_Lightmap", field);
        assert_eq!(
            (
                lightmap(0, "m_FileID"),
                lightmap(1, "m_FileID"),
                lightmap(1, "m_PathID")
            ),
            ("2".into(), "4".into(), "2800000".into())
        );
        // The directions and shadowmask by their files, none where not made.
        assert_eq!(
            [
                image(0, "m_DirLightmap", "m_FileID"),
                image(0, "m_DirLightmap", "m_PathID"),
                image(0, "m_ShadowMask", "m_FileID"),
                image(1, "m_DirLightmap", "m_FileID"),
                image(1, "m_ShadowMask", "m_FileID"),
                image(1, "m_ShadowMask", "m_PathID"),
            ],
            ["3", "2800000", "0", "0", "5", "2800000"]
        );
        let renderers = data
            .get("m_LightmappedRendererData")
            .unwrap()
            .as_seq()
            .unwrap();
        let ids = data
            .get("m_LightmappedRendererDataIDs")
            .unwrap()
            .as_seq()
            .unwrap();
        assert_eq!(
            ids[1].get("targetObject").unwrap().as_str(),
            Some("267123693")
        );
        assert_eq!(
            renderers[1].get("lightmapIndex").unwrap().as_str(),
            Some("1")
        );
        assert_eq!(
            renderers[0]
                .get("lightmapST")
                .unwrap()
                .get("w")
                .unwrap()
                .as_str(),
            Some("0.15490928")
        );
        assert_eq!(
            renderers[0].get("lightmapIndexDynamic").unwrap().as_str(),
            Some("65535")
        );
        let outputs = data.get("m_LightBakingOutputs").unwrap().as_seq().unwrap();
        assert_eq!(
            outputs[0].get("occlusionMaskChannel").unwrap().as_str(),
            Some("-1")
        );
        assert_eq!(outputs[0].get("isBaked").unwrap().as_str(), Some("true"));
        assert_eq!(
            data.get("m_Lights").unwrap().as_seq().unwrap()[0]
                .get("targetObject")
                .unwrap()
                .as_str(),
            Some("1569681067")
        );
    }

    #[test]
    fn a_guid_is_read_with_each_bytes_low_nibble_first() {
        assert_eq!(
            guid_bytes("05fda24a8b1a6c4438db10d5708b8352").unwrap()[..2],
            [0x50, 0xdf]
        );
        assert!(guid_bytes("05fd").is_err());
    }

    #[test]
    fn an_unmeasured_family_has_no_lighting_data() {
        let error = environment(&Environment {
            unity_version: "6000.3.0f1".into(),
            scene_guid: [0; 16],
            lightmaps_mode: 1,
            ambient_probe: [0.0; 27],
            reflection_guid: None,
        })
        .unwrap_err();
        assert!(error.to_string().contains("not measured"), "{error}");
        // Every release of the measured family has it.
        assert!(
            environment(&Environment {
                unity_version: "6000.0.12f1".into(),
                scene_guid: [0; 16],
                lightmaps_mode: 1,
                ambient_probe: [0.0; 27],
                reflection_guid: None,
            })
            .is_ok()
        );
    }

    /// The LightProbes object of the Editor's lighting data of a bakedbuffers scene (as
    /// `unbound dump` gives it).
    fn reference_probes(scene: &str) -> serde_json::Value {
        let text = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
            "../../tests/projects/bakedbuffers/Reference/unity-6000.0.71f1/{scene}/lightingData.json"
        )))
        .unwrap();
        let objects: Vec<serde_json::Value> = serde_json::from_str(&text).unwrap();
        objects.into_iter().find(|o| o["classId"] == 258).unwrap()["fields"].clone()
    }

    fn json(value: &Value) -> serde_json::Value {
        match value {
            Value::Null => serde_json::Value::Null,
            Value::Scalar(s) => serde_json::Value::String(s.clone()),
            Value::Bytes(b) => serde_json::Value::String(unbound_yaml::to_lower_hex(b)),
            Value::Seq(items) => items.iter().map(json).collect(),
            Value::Map(map) => serde_json::Value::Object(
                map.iter().map(|(k, v)| (k.to_string(), json(v))).collect(),
            ),
        }
    }

    #[test]
    fn the_light_probes_are_written_as_the_editor_keeps_them() {
        // The Editor's own probes, cells and occlusion (Shadowmask mode) given to the writer
        // come out as the Editor's object, field for field.
        for scene in ["ProbesSky", "ProbesGrid"] {
            let want = reference_probes(scene);
            let n = |v: &serde_json::Value| -> f32 { v.as_str().unwrap().parse().unwrap() };
            let i = |v: &serde_json::Value| -> i32 { v.as_str().unwrap().parse().unwrap() };
            let data = &want["m_Data"];
            let cells = &data["m_Tetrahedralization"];
            let xyz = |p: &serde_json::Value| [n(&p["x"]), n(&p["y"]), n(&p["z"])];
            let probes = LightProbes {
                positions: data["m_Positions"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(xyz)
                    .collect(),
                sets: data["m_ProbeSets"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|s| ProbeSet {
                        offset: i(&s["m_Offset"]),
                        size: i(&s["m_Size"]),
                        hash: std::array::from_fn(|k| i(&s["m_Hash"][format!("bytes[{k}]")]) as u8),
                    })
                    .collect(),
                coefficients: want["m_BakedCoefficients"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|c| std::array::from_fn(|k| n(&c[format!("sh[{k:2}]")])))
                    .collect(),
                occlusion: want["m_BakedLightOcclusion"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|o| {
                        let hex = o["m_OcclusionMaskChannel"].as_str().unwrap();
                        ProbeOcclusion {
                            lights: std::array::from_fn(|k| i(&o["m_ProbeOcclusionLightIndex"][k])),
                            channels: std::array::from_fn(|k| {
                                u8::from_str_radix(&hex[2 * k..2 * k + 2], 16).unwrap()
                            }),
                            occlusion: std::array::from_fn(|k| n(&o["m_Occlusion"][k])),
                        }
                    })
                    .collect(),
                tetrahedra: cells["m_Tetrahedra"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|c| Tetrahedron {
                        indices: std::array::from_fn(|k| i(&c[format!("indices[{k}]")])),
                        neighbors: std::array::from_fn(|k| i(&c[format!("neighbors[{k}]")])),
                        matrix: std::array::from_fn(|r| {
                            std::array::from_fn(|col| n(&c["matrix"][format!("e{r}{col}")]))
                        }),
                        valid: c["isValid"] == "true",
                    })
                    .collect(),
                hull_rays: cells["m_HullRays"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(xyz)
                    .collect(),
            };
            let made = baked(
                &Environment {
                    unity_version: "6000.0.71f1".into(),
                    scene_guid: [1; 16],
                    lightmaps_mode: 0,
                    ambient_probe: [0.0; 27],
                    reflection_guid: None,
                },
                &Baked {
                    light_probes: Some(probes),
                    ..Baked::default()
                },
            )
            .unwrap();
            let documents = crate::serialized::documents(&made).unwrap();
            let written = documents.iter().find(|d| d.class_id == 258).unwrap();
            assert_eq!(json(&written.body), want, "{scene}");
        }
    }

    #[test]
    fn extracted_ao_textures_follow_lightmaps_and_precede_reflections() {
        let scene_guid = [0x11; 16];
        let light_guid = [0x22; 16];
        let dir_guid = [0x33; 16];
        let ao_guid = [0x44; 16];
        let refl_guid = [0x55; 16];
        let made = baked(
            &Environment {
                unity_version: "6000.0.71f1".into(),
                scene_guid,
                lightmaps_mode: 1,
                ambient_probe: [0.0; 27],
                reflection_guid: Some(refl_guid),
            },
            &Baked {
                lightmaps: vec![LightmapImages {
                    light: light_guid,
                    directions: Some(dir_guid),
                    shadowmask: None,
                }],
                ao_textures: vec![ao_guid],
                ..Baked::default()
            },
        )
        .unwrap();
        let externals = serialized_writer::raw_externals(&made).unwrap();
        assert_eq!(
            externals.iter().map(|e| e.guid[0]).collect::<Vec<_>>(),
            [0x11, 0x22, 0x33, 0x44, 0x55]
        );
        let file = SerializedFile::parse(&made).unwrap();
        let data = file.read(LIGHTING_DATA_PATH_ID).unwrap();
        let ao = data.get("m_AOTextures").unwrap().as_seq().unwrap();
        assert_eq!(ao.len(), 1);
        assert_eq!(ao[0].get("m_FileID").unwrap().as_str(), Some("4"));
        assert_eq!(ao[0].get("m_PathID").unwrap().as_str(), Some("2800000"));
        let refl = data
            .get("m_BakedReflectionProbeCubemaps")
            .unwrap()
            .as_seq()
            .unwrap();
        assert_eq!(refl.len(), 1);
        assert_eq!(refl[0].get("m_FileID").unwrap().as_str(), Some("5"));
        assert_eq!(refl[0].get("m_PathID").unwrap().as_str(), Some("8900000"));
    }

    #[test]
    fn realtime_gi_mapping_and_dynamic_renderers_are_written() {
        let rt_bundle = crate::bundle::Bundle {
            unity_version: "6000.0.71f1".into(),
            files: vec![crate::bundle::BundleFile {
                path: "01/0102.ecm".into(),
                flags: 0,
                data: vec![1, 2, 3, 4],
            }],
        }
        .write();
        let made = baked(
            &Environment {
                unity_version: "6000.0.71f1".into(),
                scene_guid: [0xAA; 16],
                lightmaps_mode: 0,
                ambient_probe: [0.0; 27],
                reflection_guid: None,
            },
            &Baked {
                renderers: vec![LightmappedRenderer {
                    file_id: 100,
                    lightmap_index: 0,
                    scale_offset: [0.5, 0.5, 0.0, 0.0],
                }],
                realtime: Some(Realtime {
                    systems: vec![RealtimeSystem {
                        renderer_index: 0,
                        renderer_size: 2,
                        atlas_index: 0,
                        atlas_offset_x: 0,
                        atlas_offset_y: 0,
                        input_hash: [0x11; 16],
                        radiosity_hash: [0x11; 16],
                    }],
                    atlases: vec![RealtimeAtlas {
                        atlas_size: 64,
                        atlas_hash: [0x22; 16],
                        first_system_id: 0,
                    }],
                    renderers: vec![
                        RealtimeRenderer {
                            object_id: 100,
                            prefab_id: 0,
                            system_id: 0,
                            st_in_system: [0.25, 0.25, 0.0, 0.0],
                            dynamic_lightmap_index: 0,
                            dynamic_scale_offset: [0.125, 0.125, 0.0, 0.0],
                            instance_hash: [0x33; 16],
                            geometry_hash: [0x44; 16],
                        },
                        RealtimeRenderer {
                            object_id: 200,
                            prefab_id: 0,
                            system_id: 0,
                            st_in_system: [0.25, 0.25, 0.5, 0.0],
                            dynamic_lightmap_index: 0,
                            dynamic_scale_offset: [0.125, 0.125, 0.25, 0.0],
                            instance_hash: [0x55; 16],
                            geometry_hash: [0x66; 16],
                        },
                    ],
                    probe_sets: vec![[0x77; 16]],
                    enlighten_data: rt_bundle.clone(),
                }),
                ..Baked::default()
            },
        )
        .unwrap();
        let file = SerializedFile::parse(&made).unwrap();
        let ld = crate::lighting::read_lighting_data(&file, LIGHTING_DATA_PATH_ID).unwrap();
        // Renderer 100 has both baked and dynamic; renderer 200 has only dynamic (baked = 65535).
        assert_eq!(ld.renderers.len(), 2);
        assert_eq!(ld.renderers[0].id.object, 100);
        assert_eq!(ld.renderers[0].lightmap_index, 0);
        assert_eq!(ld.renderers[0].lightmap_index_dynamic, 0);
        assert_eq!(
            ld.renderers[0].lightmap_st_dynamic,
            [0.125, 0.125, 0.0, 0.0]
        );
        assert_eq!(ld.renderers[1].id.object, 200);
        assert_eq!(ld.renderers[1].lightmap_index, 65535);
        assert_eq!(ld.renderers[1].lightmap_index_dynamic, 0);
        assert_eq!(
            ld.renderers[1].lightmap_st_dynamic,
            [0.125, 0.125, 0.25, 0.0]
        );
        let raw = file.read(LIGHTING_DATA_PATH_ID).unwrap();
        let mapping = raw.get("m_EnlightenSceneMapping").unwrap();
        assert_eq!(mapping.get("m_Systems").unwrap().as_seq().unwrap().len(), 1);
        assert_eq!(
            mapping.get("m_Renderers").unwrap().as_seq().unwrap().len(),
            2
        );
        assert_eq!(
            mapping.get("m_Probesets").unwrap().as_seq().unwrap().len(),
            1
        );
        let decoded: Vec<u8> = match raw.get("m_EnlightenData").unwrap() {
            Value::Bytes(b) => b.clone(),
            Value::Scalar(hex) => (0..hex.len() / 2)
                .map(|k| u8::from_str_radix(&hex[2 * k..2 * k + 2], 16).unwrap())
                .collect(),
            other => panic!("unexpected m_EnlightenData: {other:?}"),
        };
        let parsed = crate::bundle::Bundle::parse(&decoded).unwrap();
        assert_eq!(parsed.file("01/0102.ecm").unwrap().data, vec![1, 2, 3, 4]);
    }
}
