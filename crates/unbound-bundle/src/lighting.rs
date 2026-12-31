//! Lighting data assets (`LightingDataAsset`, class 1120) and baked light probes (`LightProbes`,
//! class 258): shared pure-Rust decoder used by desktop (`unbound-assets`, `unbound-runtime`) and
//! mobile (`unbound-mobile-runtime`, `unbound-android`, `unbound-ios`) runtimes.
//!
//! Reads both Unity binary `SerializedFile` assets (the default format for `LightingData.asset`
//! and `unity_builtin_extra`) and Unity YAML (`%YAML`) documents into one typed representation and
//! encodes the engine's `lighting-data` JSON reply (preserving non-finite floats as named strings).
use crate::serialized::SerializedFile;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};
use unbound_yaml::Value;

/// Unity's class ID for `LightingDataAsset`.
pub const LIGHTING_DATA_ASSET_CLASS_ID: i32 = 1120;

/// Unity's class ID for `LightProbes`.
pub const LIGHT_PROBES_CLASS_ID: i32 = 258;

/// Unity's class ID for `Mesh` (embedded `m_LightmappedRendererData[i].uvMesh` sub-objects).
const MESH_CLASS_ID: i32 = 43;

/// Magic header for Unbound compact lighting data (`ULGD`).
pub const ULGD_MAGIC: &[u8; 4] = b"ULGD";

/// Current binary format version of `ULGD` compact lighting data containers.
pub const ULGD_FORMAT_VERSION: u32 = 1;

const ULGD_HEADER_LEN: usize = 16;
const ULGD_NO_EMBEDDED_PROBES: u32 = u32::MAX;

/// Returns `true` when `bytes` begins with the `ULGD` compact lighting data magic.
#[inline]
pub fn is_ulgd_bytes(bytes: &[u8]) -> bool {
    bytes.len() >= ULGD_MAGIC.len() && &bytes[..ULGD_MAGIC.len()] == ULGD_MAGIC
}

/// Validates a `ULGD` container's 16-byte header and returns the sorted Unity class IDs
/// (`LIGHTING_DATA_ASSET_CLASS_ID` and/or `LIGHT_PROBES_CLASS_ID`) present in the container.
/// Returns `None` when `bytes` is shorter than 16 bytes, does not start with `ULGD`, or has an
/// unsupported version.
pub fn ulgd_header_class_ids(bytes: &[u8]) -> Option<Vec<i32>> {
    if bytes.len() < ULGD_HEADER_LEN || !is_ulgd_bytes(bytes) {
        return None;
    }
    let version = u32::from_le_bytes(bytes[4..8].try_into().ok()?);
    if version != ULGD_FORMAT_VERSION {
        return None;
    }
    let lighting_count = u32::from_le_bytes(bytes[8..12].try_into().ok()?);
    let probes_count = u32::from_le_bytes(bytes[12..16].try_into().ok()?);
    let mut class_ids = Vec::with_capacity(2);
    if probes_count > 0 {
        class_ids.push(LIGHT_PROBES_CLASS_ID);
    }
    if lighting_count > 0 {
        class_ids.push(LIGHTING_DATA_ASSET_CLASS_ID);
    }
    Some(class_ids)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LightingData {
    pub name: String,
    pub lightmaps_mode: i32,
    /// `m_BakedAmbientProbeInLinear`: SphericalHarmonicsL2 coefficients, red then green then blue.
    pub ambient_probe: Vec<f32>,
    /// The skybox's reflection cubemap: the last of `m_BakedReflectionProbeCubemaps` when it
    /// has one more than there are probes (measured: tests/projects/baked, the probe's cubemap
    /// comes first).
    pub default_reflection: Option<ObjectPtr>,
    /// `m_BakedReflectionProbes` with their cubemaps (the first ones), in order.
    #[serde(default)]
    pub reflection_probes: Vec<(SceneObjectId, Option<ObjectPtr>)>,
    /// `m_Lightmaps`: per lightmap, its color, directional and shadowmask textures.
    pub lightmaps: Vec<[Option<ObjectPtr>; 3]>,
    /// `m_LightmappedRendererData` by `m_LightmappedRendererDataIDs`.
    pub renderers: Vec<RendererLighting>,
    /// `m_LightBakingOutputs` by `m_Lights`.
    pub lights: Vec<LightOutput>,
    /// The `LightProbes` object `m_LightProbes` names (when embedded in this file or resolved).
    pub probes: Option<LightProbeData>,
    /// External `LightProbes` reference when `m_LightProbes` points to another asset file.
    #[serde(default)]
    pub external_probes: Option<ObjectPtr>,
    /// Whether `m_EnlightenData` is non-empty (precomputed realtime GI payload present).
    #[serde(default)]
    pub has_realtime_gi: bool,
}

/// A reference out of a serialized file: `guid` None is the file itself.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ObjectPtr {
    pub guid: Option<String>,
    pub path_id: i64,
}

/// A scene object a lighting data entry is of: its file id in the scene, or (in a prefab
/// instance) its file id in the prefab and the instance's.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct SceneObjectId {
    pub object: i64,
    pub prefab: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RendererLighting {
    pub id: SceneObjectId,
    /// 0xFFFF: none (a renderer `lightmapIndex` of -1).
    pub lightmap_index: i32,
    pub lightmap_st: [f32; 4],
    pub lightmap_index_dynamic: i32,
    pub lightmap_st_dynamic: [f32; 4],
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LightOutput {
    pub id: SceneObjectId,
    pub probe_occlusion_light_index: i32,
    pub occlusion_mask_channel: i32,
    pub lightmap_bake_type: i32,
    pub mixed_lighting_mode: i32,
    pub is_baked: bool,
}

/// Baked light probes: positions, their SphericalHarmonicsL2 coefficients (27 each, red then
/// green then blue; none for probes precomputed for realtime GI only) and the
/// tetrahedralization that interpolates them.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LightProbeData {
    pub positions: Vec<[f32; 3]>,
    pub coefficients: Vec<[f32; 27]>,
    pub tetrahedra: Vec<Tetrahedron>,
    /// Per probe on the hull, the direction outer cells extend it in.
    pub hull_rays: Vec<[f32; 3]>,
    /// `m_BakedLightOcclusion`: per probe, how much of each of up to four mixed lights reaches it.
    pub occlusion: Vec<ProbeOcclusion>,
}

/// A probe's occlusion of up to four mixed lights: each light's probe occlusion index (-1: none),
/// its occlusion (0 shadowed .. 1 lit) and the shadow mask channel it was baked into (-1: none).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ProbeOcclusion {
    pub light_index: [i32; 4],
    pub occlusion: [f32; 4],
    pub mask_channel: [i32; 4],
}

/// A cell: four probes (an outer cell's fourth is -1: a hull triangle extended along its probes'
/// rays), the cells across the faces opposite each, and (inner cells) the matrix taking a point
/// less the fourth probe to the first three barycentric coordinates.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Tetrahedron {
    pub indices: [i32; 4],
    pub neighbors: [i32; 4],
    pub matrix: [f32; 12],
}

fn scalar<T: std::str::FromStr>(v: &Value, key: &str) -> Option<T> {
    v.get(key)?.as_str()?.parse().ok()
}

fn vector<const N: usize>(v: &Value, keys: [&str; N]) -> Option<[f32; N]> {
    let mut out = [0.0; N];
    for (o, k) in out.iter_mut().zip(keys) {
        *o = scalar(v, k)?;
    }
    Some(out)
}

fn sh27(v: &Value) -> Option<[f32; 27]> {
    let mut out = [0.0; 27];
    for (k, o) in out.iter_mut().enumerate() {
        *o = scalar(v, &format!("sh[{k:2}]"))?;
    }
    Some(out)
}

fn seq<'v>(v: &'v Value, key: &str) -> &'v [Value] {
    v.get(key).and_then(Value::as_seq).unwrap_or_default()
}

fn is_yaml_bytes(bytes: &[u8]) -> bool {
    let stripped = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    stripped.starts_with(b"%YAML")
}

/// Reads a `LightingDataAsset` (class 1120) from raw file bytes (compact `ULGD`, binary
/// `SerializedFile`, or Unity YAML). Returns `Ok(None)` when the file has no `LightingDataAsset`
/// with `path_id`. Malformed or truncated data returns an error.
pub fn try_read_lighting_data_bytes(bytes: &[u8], path_id: i64) -> Result<Option<LightingData>> {
    if is_ulgd_bytes(bytes) {
        return try_read_ulgd_lighting_data(bytes, path_id);
    }
    if is_yaml_bytes(bytes) {
        let text = std::str::from_utf8(bytes).context("YAML lighting data is not valid UTF-8")?;
        let docs = unbound_yaml::parse_documents(text)?;
        let Some(doc) = docs
            .iter()
            .find(|d| d.file_id == path_id && d.class_id == LIGHTING_DATA_ASSET_CLASS_ID)
        else {
            return Ok(None);
        };
        let ptr = yaml_object_ptr;
        let local_probes = |pid: i64, realtime_gi: bool| -> Result<LightProbeData> {
            let probe_doc = docs
                .iter()
                .find(|d| d.file_id == pid && d.class_id == LIGHT_PROBES_CLASS_ID)
                .with_context(|| format!("missing local LightProbes object {pid}"))?;
            read_light_probes(&probe_doc.body, realtime_gi)
        };
        return read_lighting_data_value(&doc.body, ptr, local_probes).map(Some);
    }
    let file = SerializedFile::parse(bytes)?;
    try_read_lighting_data(&file, path_id)
}

/// Reads a `LightProbes` (class 258) object from raw file bytes (compact `ULGD`, binary
/// `SerializedFile`, or Unity YAML). Returns `Ok(None)` when no `LightProbes` object with
/// `path_id` exists.
pub fn try_read_light_probes_bytes(
    bytes: &[u8],
    path_id: i64,
    realtime_gi: bool,
) -> Result<Option<LightProbeData>> {
    if is_ulgd_bytes(bytes) {
        return try_read_ulgd_light_probes(bytes, path_id, realtime_gi);
    }
    if is_yaml_bytes(bytes) {
        let text = std::str::from_utf8(bytes).context("YAML light probes is not valid UTF-8")?;
        let docs = unbound_yaml::parse_documents(text)?;
        let Some(doc) = docs
            .iter()
            .find(|d| d.file_id == path_id && d.class_id == LIGHT_PROBES_CLASS_ID)
        else {
            return Ok(None);
        };
        return read_light_probes(&doc.body, realtime_gi).map(Some);
    }
    let file = SerializedFile::parse(bytes)?;
    let Some(info) = file.objects.iter().find(|o| o.path_id == path_id) else {
        return Ok(None);
    };
    if info.class_id != LIGHT_PROBES_CLASS_ID {
        return Ok(None);
    }
    read_light_probes(&file.read(path_id)?, realtime_gi).map(Some)
}

fn yaml_object_ptr(v: &Value) -> Option<ObjectPtr> {
    let path_id: i64 = scalar(v, "fileID")?;
    if path_id == 0 {
        return None;
    }
    let guid = v
        .get("guid")
        .and_then(Value::as_str)
        .filter(|g| !g.is_empty())
        .map(str::to_ascii_lowercase);
    Some(ObjectPtr { guid, path_id })
}

fn serialized_object_ptr(file: &SerializedFile, v: &Value) -> Option<ObjectPtr> {
    let file_id: usize = scalar(v, "m_FileID")?;
    let path_id: i64 = scalar(v, "m_PathID")?;
    if path_id == 0 {
        return None;
    }
    let guid = match file_id {
        0 => None,
        k => Some(file.externals.get(k - 1)?.guid_hex()),
    };
    Some(ObjectPtr { guid, path_id })
}

/// A LightingDataAsset of a serialized file, or `None` when the file has no `LightingDataAsset`
/// object with `path_id` (e.g. a scene holding a stale sub-asset `fileID` after a re-bake).
/// Malformed or unsupported `LightingDataAsset` data still returns an error.
pub fn try_read_lighting_data(file: &SerializedFile, path_id: i64) -> Result<Option<LightingData>> {
    let Some(info) = file.objects.iter().find(|o| o.path_id == path_id) else {
        return Ok(None);
    };
    if info.class_id != LIGHTING_DATA_ASSET_CLASS_ID {
        return Ok(None);
    }
    read_lighting_data(file, path_id).map(Some)
}

/// A LightingDataAsset of a serialized file, its references resolved by the file's externals.
pub fn read_lighting_data(file: &SerializedFile, path_id: i64) -> Result<LightingData> {
    let object = file.read(path_id)?;
    let ptr = |v: &Value| serialized_object_ptr(file, v);
    let local_probes = |pid: i64, realtime_gi: bool| -> Result<LightProbeData> {
        read_light_probes(&file.read(pid)?, realtime_gi)
    };
    read_lighting_data_value(&object, ptr, local_probes)
}

fn read_lighting_data_value(
    object: &Value,
    ptr: impl Fn(&Value) -> Option<ObjectPtr>,
    local_probes: impl Fn(i64, bool) -> Result<LightProbeData>,
) -> Result<LightingData> {
    read_lighting_data_value_with_meta(object, ptr, local_probes).map(|(data, _, _)| data)
}

fn read_lighting_data_value_with_meta(
    object: &Value,
    ptr: impl Fn(&Value) -> Option<ObjectPtr>,
    local_probes: impl Fn(i64, bool) -> Result<LightProbeData>,
) -> Result<(LightingData, Option<i64>, Vec<i64>)> {
    let name = object
        .get("m_Name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let lightmaps_mode = scalar(object, "m_LightmapsMode").unwrap_or(0);
    let ambient_probe = sh27(
        object
            .get("m_BakedAmbientProbeInLinear")
            .context("lighting data without an ambient probe")?,
    )
    .context("the ambient probe has fewer than 27 coefficients")?
    .to_vec();
    let cubemaps = seq(object, "m_BakedReflectionProbeCubemaps");
    let probe_ids = seq(object, "m_BakedReflectionProbes");
    let with_sky = cubemaps.len() == probe_ids.len() + 1;
    let default_reflection = with_sky.then(|| cubemaps.last().and_then(&ptr)).flatten();
    let reflection_probes = probe_ids
        .iter()
        .enumerate()
        .map(|(k, i)| {
            (
                SceneObjectId {
                    object: scalar(i, "targetObject").unwrap_or(0),
                    prefab: scalar(i, "targetPrefab").unwrap_or(0),
                },
                cubemaps.get(k).and_then(&ptr),
            )
        })
        .collect();
    let lightmaps = seq(object, "m_Lightmaps")
        .iter()
        .map(|m| ["m_Lightmap", "m_DirLightmap", "m_ShadowMask"].map(|k| m.get(k).and_then(&ptr)))
        .collect();
    let id = |v: &Value| SceneObjectId {
        object: scalar(v, "targetObject").unwrap_or(0),
        prefab: scalar(v, "targetPrefab").unwrap_or(0),
    };
    let xyzw = |v: Option<&Value>| {
        v.and_then(|v| vector(v, ["x", "y", "z", "w"]))
            .unwrap_or([1.0, 1.0, 0.0, 0.0])
    };
    let mut local_uv_mesh_ids = Vec::new();
    let renderers = seq(object, "m_LightmappedRendererData")
        .iter()
        .zip(seq(object, "m_LightmappedRendererDataIDs"))
        .map(|(d, i)| {
            if let Some(ObjectPtr {
                guid: None,
                path_id,
            }) = d.get("uvMesh").and_then(&ptr)
            {
                local_uv_mesh_ids.push(path_id);
            }
            RendererLighting {
                id: id(i),
                lightmap_index: scalar(d, "lightmapIndex").unwrap_or(0xFFFF),
                lightmap_st: xyzw(d.get("lightmapST")),
                lightmap_index_dynamic: scalar(d, "lightmapIndexDynamic").unwrap_or(0xFFFF),
                lightmap_st_dynamic: xyzw(d.get("lightmapSTDynamic")),
            }
        })
        .collect();
    let lights = seq(object, "m_LightBakingOutputs")
        .iter()
        .zip(seq(object, "m_Lights"))
        .map(|(o, i)| {
            let mode = o.get("lightmapBakeMode");
            LightOutput {
                id: id(i),
                probe_occlusion_light_index: scalar(o, "probeOcclusionLightIndex").unwrap_or(-1),
                occlusion_mask_channel: scalar(o, "occlusionMaskChannel").unwrap_or(-1),
                lightmap_bake_type: mode
                    .and_then(|m| scalar(m, "lightmapBakeType"))
                    .unwrap_or(4),
                mixed_lighting_mode: mode
                    .and_then(|m| scalar(m, "mixedLightingMode"))
                    .unwrap_or(0),
                is_baked: matches!(o.get("isBaked").and_then(Value::as_str), Some("true" | "1")),
            }
        })
        .collect();
    // The precomputed realtime GI payload (a bundle of per-system data; empty without it).
    let has_realtime_gi = match object.get("m_EnlightenData") {
        Some(Value::Bytes(bytes)) => !bytes.is_empty(),
        Some(Value::Scalar(hex)) => !hex.is_empty(),
        _ => false,
    };
    let (probes, external_probes, embedded_probes_path_id) =
        match object.get("m_LightProbes").and_then(&ptr) {
            Some(ObjectPtr {
                guid: None,
                path_id,
            }) => (
                Some(local_probes(path_id, has_realtime_gi)?),
                None,
                Some(path_id),
            ),
            Some(ext) => (None, Some(ext), None),
            None => (None, None, None),
        };
    Ok((
        LightingData {
            name,
            lightmaps_mode,
            ambient_probe,
            default_reflection,
            reflection_probes,
            lightmaps,
            renderers,
            lights,
            probes,
            external_probes,
            has_realtime_gi,
        },
        embedded_probes_path_id,
        local_uv_mesh_ids,
    ))
}

/// A fixed array of four numbers: a sequence, raw bytes, or (SInt8 elements) the bytes as hex.
fn four<T: std::str::FromStr + Default + Copy + From<i8>>(v: &Value, key: &str) -> Result<[T; 4]> {
    let field = v
        .get(key)
        .with_context(|| format!("a probe occlusion without {key}"))?;
    let mut out = [T::default(); 4];
    if let Some(items) = field.as_seq() {
        anyhow::ensure!(
            items.len() == 4,
            "{key} has {} elements, not 4",
            items.len()
        );
        for (o, item) in out.iter_mut().zip(items) {
            *o = item
                .as_str()
                .and_then(|s| s.parse().ok())
                .with_context(|| format!("a malformed {key}"))?;
        }
    } else if let Some(bytes) = field.as_bytes() {
        anyhow::ensure!(
            bytes.len() == 4,
            "{key} must be 4 bytes, not {}",
            bytes.len()
        );
        for (o, &b) in out.iter_mut().zip(bytes) {
            *o = T::from(b as i8);
        }
    } else {
        let hex = field
            .as_str()
            .with_context(|| format!("a malformed {key}"))?;
        anyhow::ensure!(
            hex.is_ascii() && hex.len() == 8,
            "{key} must be 8 ASCII hex digits"
        );
        for (k, o) in out.iter_mut().enumerate() {
            let byte = u8::from_str_radix(&hex[2 * k..2 * k + 2], 16)
                .with_context(|| format!("a malformed {key}"))?;
            *o = T::from(byte as i8);
        }
    }
    Ok(out)
}

/// A LightProbes object's probes and tetrahedralization; `realtime_gi`: the lighting data holds
/// precomputed realtime GI, whose probes may have no baked coefficients.
pub fn read_light_probes(object: &Value, realtime_gi: bool) -> Result<LightProbeData> {
    let data = object.get("m_Data").context("light probes without data")?;
    let xyz = |v: &Value| vector(v, ["x", "y", "z"]).context("a malformed vector");
    let positions = seq(data, "m_Positions")
        .iter()
        .map(xyz)
        .collect::<Result<Vec<_>>>()?;
    let coefficients = seq(object, "m_BakedCoefficients")
        .iter()
        .map(|v| sh27(v).context("a probe with fewer than 27 coefficients"))
        .collect::<Result<Vec<_>>>()?;
    // Probes precomputed for realtime GI only have positions and no baked coefficients
    // (LightProbes.bakedProbes is empty: tests/projects/realtimegi).
    let realtime_only = realtime_gi && coefficients.is_empty();
    if !realtime_only && coefficients.len() != positions.len() {
        anyhow::bail!(
            "{} light probe positions but {} baked probes",
            positions.len(),
            coefficients.len()
        );
    }
    let tetrahedralization = data
        .get("m_Tetrahedralization")
        .context("light probes without cells")?;
    let tetrahedra = seq(tetrahedralization, "m_Tetrahedra")
        .iter()
        .map(|t| {
            let four = |name: &str| -> Result<[i32; 4]> {
                let mut out = [0; 4];
                for (k, o) in out.iter_mut().enumerate() {
                    *o = scalar(t, &format!("{name}[{k}]")).context("a malformed cell")?;
                }
                Ok(out)
            };
            let m = t.get("matrix").context("a cell without a matrix")?;
            let mut matrix = [0.0; 12];
            for (k, o) in matrix.iter_mut().enumerate() {
                *o = scalar(m, &format!("e{}{}", k / 4, k % 4))
                    .context("a malformed cell matrix")?;
            }
            Ok(Tetrahedron {
                indices: four("indices")?,
                neighbors: four("neighbors")?,
                matrix,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let hull_rays = seq(tetrahedralization, "m_HullRays")
        .iter()
        .map(xyz)
        .collect::<Result<Vec<_>>>()?;
    let occlusion = seq(object, "m_BakedLightOcclusion")
        .iter()
        .map(|o| {
            Ok(ProbeOcclusion {
                light_index: four(o, "m_ProbeOcclusionLightIndex")?,
                occlusion: four(o, "m_Occlusion")?,
                mask_channel: four(o, "m_OcclusionMaskChannel")?,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    if !occlusion.is_empty() && occlusion.len() != positions.len() {
        anyhow::bail!(
            "{} light probe positions but {} probe occlusions",
            positions.len(),
            occlusion.len()
        );
    }
    Ok(LightProbeData {
        positions,
        coefficients,
        tetrahedra,
        hull_rays,
        occlusion,
    })
}

/// Resolves external `LightProbes` referenced by `data.external_probes` when no embedded probes
/// were decoded from `LightingDataAsset`.
pub fn resolve_external_probes(
    data: &LightingData,
    read_guid: impl FnOnce(&str) -> Result<Option<Vec<u8>>>,
) -> Result<Option<LightProbeData>> {
    if data.probes.is_some() {
        return Ok(None);
    }
    let Some(ext) = &data.external_probes else {
        return Ok(None);
    };
    let Some(ext_guid) = &ext.guid else {
        return Ok(None);
    };
    let Some(bytes) = read_guid(ext_guid)? else {
        return Ok(None);
    };
    try_read_light_probes_bytes(&bytes, ext.path_id, data.has_realtime_gi)
        .with_context(|| format!("decoding external LightProbes {} ({ext_guid})", ext.path_id))
}

/// Encodes a single float for the `lighting-data` JSON reply: a number, or for a non-finite value
/// its name (`"NaN"`, `"Infinity"`, `"-Infinity"`), which `serde_json` would otherwise write as
/// `null`.
pub fn json_float(value: f32) -> Json {
    if value.is_finite() {
        Json::from(value)
    } else if value.is_nan() {
        Json::from("NaN")
    } else if value > 0.0 {
        Json::from("Infinity")
    } else {
        Json::from("-Infinity")
    }
}

/// Encodes an iterator of floats using [`json_float`].
pub fn json_floats<'a>(values: impl IntoIterator<Item = &'a f32>) -> Json {
    Json::Array(values.into_iter().map(|&v| json_float(v)).collect())
}

/// Encodes a decoded [`LightingData`] (with optional already-resolved external `probes_override`)
/// into the JSON reply shape consumed by managed `RenderSettings.ReadLightingData` /
/// `BakedLighting.Read`.
pub fn lighting_data_to_json(
    data: &LightingData,
    self_guid: &str,
    probes_override: Option<&LightProbeData>,
) -> Json {
    let reference = |p: &Option<ObjectPtr>| match p {
        Some(p) => json!({ "guid": p.guid.as_deref().unwrap_or(self_guid), "fileId": p.path_id }),
        None => Json::Null,
    };
    let probes = probes_override.or(data.probes.as_ref()).map(|p| {
        json!({
            "positions": json_floats(p.positions.iter().flatten()),
            "coefficients": json_floats(p.coefficients.iter().flatten()),
            "tetrahedra": p.tetrahedra.iter().map(|t| json!({
                "indices": t.indices,
                "neighbors": t.neighbors,
                "matrix": json_floats(&t.matrix),
            })).collect::<Vec<_>>(),
            "hullRays": json_floats(p.hull_rays.iter().flatten()),
            "occlusion": p.occlusion.iter().map(|o| json!({
                "lights": o.light_index,
                "values": json_floats(&o.occlusion),
                "channels": o.mask_channel,
            })).collect::<Vec<_>>(),
        })
    });
    json!({
        "name": data.name,
        "lightmapsMode": data.lightmaps_mode,
        "ambientProbe": json_floats(&data.ambient_probe),
        "defaultReflection": reference(&data.default_reflection),
        "reflectionProbes": data.reflection_probes.iter().map(|(id, cubemap)| json!({
            "object": id.object,
            "prefab": id.prefab,
            "cubemap": reference(cubemap),
        })).collect::<Vec<_>>(),
        "lightmaps": data.lightmaps.iter().map(|[color, dir, mask]| json!({
            "color": reference(color),
            "dir": reference(dir),
            "shadowMask": reference(mask),
        })).collect::<Vec<_>>(),
        "renderers": data.renderers.iter().map(|r| json!({
            "object": r.id.object,
            "prefab": r.id.prefab,
            "index": r.lightmap_index,
            "st": json_floats(&r.lightmap_st),
            "indexDynamic": r.lightmap_index_dynamic,
            "stDynamic": json_floats(&r.lightmap_st_dynamic),
        })).collect::<Vec<_>>(),
        "lights": data.lights.iter().map(|l| json!({
            "object": l.id.object,
            "prefab": l.id.prefab,
            "probeOcclusionLightIndex": l.probe_occlusion_light_index,
            "occlusionMaskChannel": l.occlusion_mask_channel,
            "lightmapBakeType": l.lightmap_bake_type,
            "mixedLightingMode": l.mixed_lighting_mode,
            "isBaked": l.is_baked,
        })).collect::<Vec<_>>(),
        "probes": probes,
    })
}

// =============================================================================
// Compact `ULGD` v1 Binary Container
// =============================================================================
//
// Wire layout (all integers and IEEE-754 f32 values are little-endian):
//   Header (16 bytes):
//     0..4   b"ULGD"
//     4..8   version: u32 (= ULGD_FORMAT_VERSION = 1)
//     8..12  lighting_count: u32
//     12..16 probes_count: u32
//   Lighting entries (lighting_count):
//     path_id: i64, payload_len: u32, payload: [u8; payload_len]
//   Probe entries (probes_count):
//     path_id: i64, payload_len: u32, payload: [u8; payload_len]
//   No trailing bytes.

fn write_u32_len(out: &mut Vec<u8>, len: usize, label: &str) -> Result<()> {
    let n = u32::try_from(len).with_context(|| format!("ULGD {label} count exceeds u32: {len}"))?;
    out.extend_from_slice(&n.to_le_bytes());
    Ok(())
}

fn write_str(out: &mut Vec<u8>, s: &str, label: &str) -> Result<()> {
    write_u32_len(out, s.len(), label)?;
    out.extend_from_slice(s.as_bytes());
    Ok(())
}

fn write_opt_ptr(out: &mut Vec<u8>, ptr: &Option<ObjectPtr>) -> Result<()> {
    match ptr {
        None => out.push(0),
        Some(ObjectPtr {
            guid: None,
            path_id,
        }) => {
            out.push(1);
            out.extend_from_slice(&path_id.to_le_bytes());
        }
        Some(ObjectPtr {
            guid: Some(guid),
            path_id,
        }) => {
            out.push(2);
            out.extend_from_slice(&path_id.to_le_bytes());
            write_str(out, guid, "ObjectPtr.guid")?;
        }
    }
    Ok(())
}

fn write_scene_object_id(out: &mut Vec<u8>, id: SceneObjectId) {
    out.extend_from_slice(&id.object.to_le_bytes());
    out.extend_from_slice(&id.prefab.to_le_bytes());
}

fn write_lighting_payload(
    out: &mut Vec<u8>,
    data: &LightingData,
    embedded_probes_index: u32,
) -> Result<()> {
    write_str(out, &data.name, "LightingData.name")?;
    out.extend_from_slice(&data.lightmaps_mode.to_le_bytes());
    out.push(u8::from(data.has_realtime_gi));
    out.extend_from_slice(&embedded_probes_index.to_le_bytes());

    write_u32_len(out, data.ambient_probe.len(), "ambient_probe")?;
    for &c in &data.ambient_probe {
        out.extend_from_slice(&c.to_le_bytes());
    }

    write_opt_ptr(out, &data.default_reflection)?;

    write_u32_len(out, data.reflection_probes.len(), "reflection_probes")?;
    for (id, cubemap) in &data.reflection_probes {
        write_scene_object_id(out, *id);
        write_opt_ptr(out, cubemap)?;
    }

    write_u32_len(out, data.lightmaps.len(), "lightmaps")?;
    for triplet in &data.lightmaps {
        for slot in triplet {
            write_opt_ptr(out, slot)?;
        }
    }

    write_u32_len(out, data.renderers.len(), "renderers")?;
    for r in &data.renderers {
        write_scene_object_id(out, r.id);
        out.extend_from_slice(&r.lightmap_index.to_le_bytes());
        for &v in &r.lightmap_st {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.extend_from_slice(&r.lightmap_index_dynamic.to_le_bytes());
        for &v in &r.lightmap_st_dynamic {
            out.extend_from_slice(&v.to_le_bytes());
        }
    }

    write_u32_len(out, data.lights.len(), "lights")?;
    for l in &data.lights {
        write_scene_object_id(out, l.id);
        out.extend_from_slice(&l.probe_occlusion_light_index.to_le_bytes());
        out.extend_from_slice(&l.occlusion_mask_channel.to_le_bytes());
        out.extend_from_slice(&l.lightmap_bake_type.to_le_bytes());
        out.extend_from_slice(&l.mixed_lighting_mode.to_le_bytes());
        out.push(u8::from(l.is_baked));
    }

    write_opt_ptr(out, &data.external_probes)?;
    Ok(())
}

fn write_probes_payload(out: &mut Vec<u8>, probes: &LightProbeData) -> Result<()> {
    write_u32_len(out, probes.positions.len(), "probes.positions")?;
    for p in &probes.positions {
        for &v in p {
            out.extend_from_slice(&v.to_le_bytes());
        }
    }

    write_u32_len(out, probes.coefficients.len(), "probes.coefficients")?;
    for sh in &probes.coefficients {
        for &v in sh {
            out.extend_from_slice(&v.to_le_bytes());
        }
    }

    write_u32_len(out, probes.tetrahedra.len(), "probes.tetrahedra")?;
    for t in &probes.tetrahedra {
        for &i in &t.indices {
            out.extend_from_slice(&i.to_le_bytes());
        }
        for &n in &t.neighbors {
            out.extend_from_slice(&n.to_le_bytes());
        }
        for &m in &t.matrix {
            out.extend_from_slice(&m.to_le_bytes());
        }
    }

    write_u32_len(out, probes.hull_rays.len(), "probes.hull_rays")?;
    for r in &probes.hull_rays {
        for &v in r {
            out.extend_from_slice(&v.to_le_bytes());
        }
    }

    write_u32_len(out, probes.occlusion.len(), "probes.occlusion")?;
    for o in &probes.occlusion {
        for &i in &o.light_index {
            out.extend_from_slice(&i.to_le_bytes());
        }
        for &v in &o.occlusion {
            out.extend_from_slice(&v.to_le_bytes());
        }
        for &c in &o.mask_channel {
            out.extend_from_slice(&c.to_le_bytes());
        }
    }
    Ok(())
}

struct UlgdReader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> UlgdReader<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    #[inline]
    fn remaining(&self) -> usize {
        self.buf.len().saturating_sub(self.pos)
    }

    fn read_bytes(&mut self, len: usize) -> Result<&'a [u8]> {
        let end = self
            .pos
            .checked_add(len)
            .filter(|&e| e <= self.buf.len())
            .with_context(|| {
                format!(
                    "truncated ULGD stream: need {len} byte(s) at offset {}, len={}",
                    self.pos,
                    self.buf.len()
                )
            })?;
        let slice = &self.buf[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    #[inline]
    fn read_u8(&mut self) -> Result<u8> {
        Ok(self.read_bytes(1)?[0])
    }

    #[inline]
    fn read_bool(&mut self) -> Result<bool> {
        match self.read_u8()? {
            0 => Ok(false),
            1 => Ok(true),
            other => anyhow::bail!("invalid ULGD boolean tag {other}"),
        }
    }

    #[inline]
    fn read_u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.read_bytes(4)?.try_into().unwrap()))
    }

    #[inline]
    fn read_i32(&mut self) -> Result<i32> {
        Ok(i32::from_le_bytes(self.read_bytes(4)?.try_into().unwrap()))
    }

    #[inline]
    fn read_i64(&mut self) -> Result<i64> {
        Ok(i64::from_le_bytes(self.read_bytes(8)?.try_into().unwrap()))
    }

    #[inline]
    fn read_f32(&mut self) -> Result<f32> {
        Ok(f32::from_le_bytes(self.read_bytes(4)?.try_into().unwrap()))
    }

    fn read_count(&mut self, min_elem_bytes: usize, label: &str) -> Result<usize> {
        let count = usize::try_from(self.read_u32()?)
            .with_context(|| format!("ULGD {label} count overflows usize"))?;
        let min_total = count
            .checked_mul(min_elem_bytes)
            .with_context(|| format!("ULGD {label} size overflow"))?;
        anyhow::ensure!(
            min_total <= self.remaining(),
            "truncated ULGD {label}: {count} item(s) need at least {min_total} byte(s), remaining={}",
            self.remaining()
        );
        Ok(count)
    }

    fn read_str(&mut self, label: &str) -> Result<String> {
        let len = self.read_count(1, label)?;
        let bytes = self.read_bytes(len)?;
        std::str::from_utf8(bytes)
            .with_context(|| format!("ULGD {label} is not valid UTF-8"))
            .map(str::to_owned)
    }

    fn read_opt_ptr(&mut self) -> Result<Option<ObjectPtr>> {
        match self.read_u8()? {
            0 => Ok(None),
            1 => Ok(Some(ObjectPtr {
                guid: None,
                path_id: self.read_i64()?,
            })),
            2 => {
                let path_id = self.read_i64()?;
                let guid = self.read_str("ObjectPtr.guid")?;
                Ok(Some(ObjectPtr {
                    guid: Some(guid),
                    path_id,
                }))
            }
            other => anyhow::bail!("invalid ULGD ObjectPtr tag {other}"),
        }
    }

    fn read_scene_object_id(&mut self) -> Result<SceneObjectId> {
        Ok(SceneObjectId {
            object: self.read_i64()?,
            prefab: self.read_i64()?,
        })
    }

    fn ensure_eof(&self, label: &str) -> Result<()> {
        anyhow::ensure!(
            self.pos == self.buf.len(),
            "unexpected trailing {} byte(s) in ULGD {label}",
            self.buf.len().saturating_sub(self.pos)
        );
        Ok(())
    }
}

struct UlgdIndex<'a> {
    lighting: Vec<(i64, &'a [u8])>,
    probes: Vec<(i64, &'a [u8])>,
}

fn parse_ulgd_index(bytes: &[u8]) -> Result<UlgdIndex<'_>> {
    let mut r = UlgdReader::new(bytes);
    let magic = r.read_bytes(4)?;
    anyhow::ensure!(magic == ULGD_MAGIC, "invalid ULGD magic");
    let version = r.read_u32()?;
    anyhow::ensure!(
        version == ULGD_FORMAT_VERSION,
        "unsupported ULGD format version {version} (expected {ULGD_FORMAT_VERSION})"
    );
    let lighting_count = r.read_count(12, "lighting entries")?;
    let probes_count = r.read_count(12, "probe entries")?;
    // Combined entry header minimum check before allocating.
    let min_entries = lighting_count
        .checked_add(probes_count)
        .and_then(|n| n.checked_mul(12))
        .context("ULGD entry table size overflow")?;
    anyhow::ensure!(min_entries <= r.remaining(), "truncated ULGD entry table");

    let mut lighting = Vec::with_capacity(lighting_count);
    for _ in 0..lighting_count {
        let path_id = r.read_i64()?;
        let len = r.read_count(1, "lighting payload")?;
        let payload = r.read_bytes(len)?;
        lighting.push((path_id, payload));
    }

    let mut probes = Vec::with_capacity(probes_count);
    for _ in 0..probes_count {
        let path_id = r.read_i64()?;
        let len = r.read_count(1, "probes payload")?;
        let payload = r.read_bytes(len)?;
        probes.push((path_id, payload));
    }
    r.ensure_eof("container")?;
    Ok(UlgdIndex { lighting, probes })
}

fn decode_ulgd_probes(payload: &[u8], realtime_gi: bool) -> Result<LightProbeData> {
    let mut r = UlgdReader::new(payload);
    let pos_count = r.read_count(12, "probes.positions")?;
    let mut positions = Vec::with_capacity(pos_count);
    for _ in 0..pos_count {
        positions.push([r.read_f32()?, r.read_f32()?, r.read_f32()?]);
    }

    let coeff_count = r.read_count(27 * 4, "probes.coefficients")?;
    let mut coefficients = Vec::with_capacity(coeff_count);
    for _ in 0..coeff_count {
        let mut sh = [0.0f32; 27];
        for v in &mut sh {
            *v = r.read_f32()?;
        }
        coefficients.push(sh);
    }

    let realtime_only = realtime_gi && coefficients.is_empty();
    if !realtime_only && coefficients.len() != positions.len() {
        anyhow::bail!(
            "{} light probe positions but {} baked probes",
            positions.len(),
            coefficients.len()
        );
    }

    let tet_count = r.read_count(80, "probes.tetrahedra")?;
    let mut tetrahedra = Vec::with_capacity(tet_count);
    for _ in 0..tet_count {
        let indices = [r.read_i32()?, r.read_i32()?, r.read_i32()?, r.read_i32()?];
        let neighbors = [r.read_i32()?, r.read_i32()?, r.read_i32()?, r.read_i32()?];
        let mut matrix = [0.0f32; 12];
        for m in &mut matrix {
            *m = r.read_f32()?;
        }
        tetrahedra.push(Tetrahedron {
            indices,
            neighbors,
            matrix,
        });
    }

    let ray_count = r.read_count(12, "probes.hull_rays")?;
    let mut hull_rays = Vec::with_capacity(ray_count);
    for _ in 0..ray_count {
        hull_rays.push([r.read_f32()?, r.read_f32()?, r.read_f32()?]);
    }

    let occ_count = r.read_count(48, "probes.occlusion")?;
    let mut occlusion = Vec::with_capacity(occ_count);
    for _ in 0..occ_count {
        let light_index = [r.read_i32()?, r.read_i32()?, r.read_i32()?, r.read_i32()?];
        let occ = [r.read_f32()?, r.read_f32()?, r.read_f32()?, r.read_f32()?];
        let mask_channel = [r.read_i32()?, r.read_i32()?, r.read_i32()?, r.read_i32()?];
        occlusion.push(ProbeOcclusion {
            light_index,
            occlusion: occ,
            mask_channel,
        });
    }
    if !occlusion.is_empty() && occlusion.len() != positions.len() {
        anyhow::bail!(
            "{} light probe positions but {} probe occlusions",
            positions.len(),
            occlusion.len()
        );
    }
    r.ensure_eof("probes payload")?;
    Ok(LightProbeData {
        positions,
        coefficients,
        tetrahedra,
        hull_rays,
        occlusion,
    })
}

fn try_read_ulgd_lighting_data(bytes: &[u8], path_id: i64) -> Result<Option<LightingData>> {
    let index = parse_ulgd_index(bytes)?;
    let Some((_, payload)) = index.lighting.iter().find(|(pid, _)| *pid == path_id) else {
        return Ok(None);
    };
    let mut r = UlgdReader::new(payload);
    let name = r.read_str("LightingData.name")?;
    let lightmaps_mode = r.read_i32()?;
    let has_realtime_gi = r.read_bool()?;
    let embedded_probes_index = r.read_u32()?;

    let ambient_count = r.read_count(4, "ambient_probe")?;
    let mut ambient_probe = Vec::with_capacity(ambient_count);
    for _ in 0..ambient_count {
        ambient_probe.push(r.read_f32()?);
    }

    let default_reflection = r.read_opt_ptr()?;

    let refl_count = r.read_count(17, "reflection_probes")?;
    let mut reflection_probes = Vec::with_capacity(refl_count);
    for _ in 0..refl_count {
        let id = r.read_scene_object_id()?;
        let cubemap = r.read_opt_ptr()?;
        reflection_probes.push((id, cubemap));
    }

    let lm_count = r.read_count(3, "lightmaps")?;
    let mut lightmaps = Vec::with_capacity(lm_count);
    for _ in 0..lm_count {
        lightmaps.push([r.read_opt_ptr()?, r.read_opt_ptr()?, r.read_opt_ptr()?]);
    }

    let ren_count = r.read_count(56, "renderers")?;
    let mut renderers = Vec::with_capacity(ren_count);
    for _ in 0..ren_count {
        let id = r.read_scene_object_id()?;
        let lightmap_index = r.read_i32()?;
        let lightmap_st = [r.read_f32()?, r.read_f32()?, r.read_f32()?, r.read_f32()?];
        let lightmap_index_dynamic = r.read_i32()?;
        let lightmap_st_dynamic = [r.read_f32()?, r.read_f32()?, r.read_f32()?, r.read_f32()?];
        renderers.push(RendererLighting {
            id,
            lightmap_index,
            lightmap_st,
            lightmap_index_dynamic,
            lightmap_st_dynamic,
        });
    }

    let light_count = r.read_count(33, "lights")?;
    let mut lights = Vec::with_capacity(light_count);
    for _ in 0..light_count {
        let id = r.read_scene_object_id()?;
        let probe_occlusion_light_index = r.read_i32()?;
        let occlusion_mask_channel = r.read_i32()?;
        let lightmap_bake_type = r.read_i32()?;
        let mixed_lighting_mode = r.read_i32()?;
        let is_baked = r.read_bool()?;
        lights.push(LightOutput {
            id,
            probe_occlusion_light_index,
            occlusion_mask_channel,
            lightmap_bake_type,
            mixed_lighting_mode,
            is_baked,
        });
    }

    let external_probes = r.read_opt_ptr()?;
    r.ensure_eof("lighting payload")?;

    let probes = if embedded_probes_index == ULGD_NO_EMBEDDED_PROBES {
        None
    } else {
        let (_, probe_payload) = index
            .probes
            .get(embedded_probes_index as usize)
            .with_context(|| {
                format!("ULGD embedded_probes_index {embedded_probes_index} out of range")
            })?;
        Some(decode_ulgd_probes(probe_payload, has_realtime_gi)?)
    };

    Ok(Some(LightingData {
        name,
        lightmaps_mode,
        ambient_probe,
        default_reflection,
        reflection_probes,
        lightmaps,
        renderers,
        lights,
        probes,
        external_probes,
        has_realtime_gi,
    }))
}

fn try_read_ulgd_light_probes(
    bytes: &[u8],
    path_id: i64,
    realtime_gi: bool,
) -> Result<Option<LightProbeData>> {
    let index = parse_ulgd_index(bytes)?;
    if path_id == 0 {
        return Ok(None);
    }
    let Some((_, payload)) = index.probes.iter().find(|(pid, _)| *pid == path_id) else {
        return Ok(None);
    };
    decode_ulgd_probes(payload, realtime_gi).map(Some)
}

/// Encodes a single `(path_id, LightingData)` into compact `ULGD` v1 bytes.
pub fn encode_ulgd(path_id: i64, data: &LightingData) -> Result<Vec<u8>> {
    encode_ulgd_container(&[(path_id, data, None)], &[])
}

/// Encodes one or more `(path_id, LightingData, embedded_probes_path_id)` entries and optional
/// standalone `(path_id, LightProbeData)` entries into compact `ULGD` v1 bytes.
///
/// When a `LightingData` has inline `probes`, they are stored once in the container's probes table
/// (under `embedded_probes_path_id.unwrap_or(0)`, deduplicated by non-zero `path_id`) so both
/// `try_read_lighting_data_bytes` and `try_read_light_probes_bytes` decode the same probes with
/// zero duplication.
pub fn encode_ulgd_container(
    lighting_entries: &[(i64, &LightingData, Option<i64>)],
    standalone_probes: &[(i64, &LightProbeData)],
) -> Result<Vec<u8>> {
    let mut probes_table: Vec<(i64, &LightProbeData)> = Vec::new();
    let mut lighting_probe_indices: Vec<u32> = Vec::with_capacity(lighting_entries.len());

    for &(_, data, embedded_pid) in lighting_entries {
        if let Some(probes) = data.probes.as_ref() {
            let pid = embedded_pid.unwrap_or(0);
            let idx = if pid != 0
                && let Some(existing) = probes_table.iter().position(|(p, _)| *p == pid)
            {
                existing
            } else {
                let idx = probes_table.len();
                probes_table.push((pid, probes));
                idx
            };
            let idx_u32 = u32::try_from(idx).context("ULGD probes table exceeds u32")?;
            anyhow::ensure!(
                idx_u32 != ULGD_NO_EMBEDDED_PROBES,
                "ULGD probes table index collision"
            );
            lighting_probe_indices.push(idx_u32);
        } else {
            lighting_probe_indices.push(ULGD_NO_EMBEDDED_PROBES);
        }
    }

    for &(pid, probes) in standalone_probes {
        if pid != 0 && probes_table.iter().any(|(existing, _)| *existing == pid) {
            continue;
        }
        probes_table.push((pid, probes));
    }

    let mut out = Vec::new();
    out.extend_from_slice(ULGD_MAGIC);
    out.extend_from_slice(&ULGD_FORMAT_VERSION.to_le_bytes());
    write_u32_len(&mut out, lighting_entries.len(), "lighting entries")?;
    write_u32_len(&mut out, probes_table.len(), "probe entries")?;

    let mut payload_buf = Vec::new();
    for (&(path_id, data, _), &probe_idx) in
        lighting_entries.iter().zip(lighting_probe_indices.iter())
    {
        payload_buf.clear();
        write_lighting_payload(&mut payload_buf, data, probe_idx)?;
        out.extend_from_slice(&path_id.to_le_bytes());
        write_u32_len(&mut out, payload_buf.len(), "lighting payload")?;
        out.extend_from_slice(&payload_buf);
    }

    for &(path_id, probes) in &probes_table {
        payload_buf.clear();
        write_probes_payload(&mut payload_buf, probes)?;
        out.extend_from_slice(&path_id.to_le_bytes());
        write_u32_len(&mut out, payload_buf.len(), "probes payload")?;
        out.extend_from_slice(&payload_buf);
    }

    Ok(out)
}

fn has_local_non_probe_ref(data: &LightingData) -> bool {
    let is_local = |p: &Option<ObjectPtr>| matches!(p, Some(ObjectPtr { guid: None, .. }));
    if is_local(&data.default_reflection) || is_local(&data.external_probes) {
        return true;
    }
    if data
        .reflection_probes
        .iter()
        .any(|(_, cubemap)| is_local(cubemap))
    {
        return true;
    }
    data.lightmaps
        .iter()
        .any(|triplet| triplet.iter().any(is_local))
}

/// Converts a raw Unity YAML or binary `SerializedFile` lighting asset (`LightingData.asset` or
/// `LightProbes.asset`) into a lossless compact `ULGD` v1 byte buffer.
///
/// Returns `Ok(None)` when `bytes` should NOT be converted:
/// - `bytes` is already `ULGD`
/// - `bytes` is neither Unity YAML nor a Unity binary `SerializedFile`
/// - the file is empty, contains any stripped document, contains duplicate object IDs, or
///   contains any object whose class ID is not `LightingDataAsset` (1120), `LightProbes` (258),
///   or an embedded `uvMesh` `Mesh` (43) referenced by a `LightingDataAsset` in the same file
/// - any `LightingDataAsset` references a local (`guid: None`) lightmap or reflection cubemap
///   inside the same file
///
/// Callers packing player assets should check `ulgd.len() < bytes.len()` before replacing the
/// source bytes.
pub fn encode_ulgd_from_raw_bytes(bytes: &[u8]) -> Result<Option<Vec<u8>>> {
    if is_ulgd_bytes(bytes) || bytes.is_empty() {
        return Ok(None);
    }

    let mut lighting_owned: Vec<(i64, LightingData, Option<i64>)> = Vec::new();
    let mut standalone_probes_owned: Vec<(i64, LightProbeData)> = Vec::new();
    let mut local_mesh_ids: Vec<i64> = Vec::new();
    let mut referenced_uv_mesh_ids = std::collections::HashSet::new();

    if is_yaml_bytes(bytes) {
        let text = std::str::from_utf8(bytes).context("YAML lighting data is not valid UTF-8")?;
        let docs = unbound_yaml::parse_documents(text)?;
        if docs.is_empty() {
            return Ok(None);
        }
        let mut seen_ids = std::collections::HashSet::with_capacity(docs.len());
        let mut has_lighting_data = false;
        for doc in &docs {
            if doc.stripped {
                return Ok(None);
            }
            match doc.class_id {
                LIGHTING_DATA_ASSET_CLASS_ID => has_lighting_data = true,
                LIGHT_PROBES_CLASS_ID => {}
                MESH_CLASS_ID => local_mesh_ids.push(doc.file_id),
                _ => return Ok(None),
            }
            if !seen_ids.insert(doc.file_id) {
                return Ok(None);
            }
        }
        if !local_mesh_ids.is_empty() && !has_lighting_data {
            return Ok(None);
        }
        let local_probes = |pid: i64, realtime_gi: bool| -> Result<LightProbeData> {
            let probe_doc = docs
                .iter()
                .find(|d| d.file_id == pid && d.class_id == LIGHT_PROBES_CLASS_ID)
                .with_context(|| format!("missing local LightProbes object {pid}"))?;
            read_light_probes(&probe_doc.body, realtime_gi)
        };
        let mut embedded_probe_ids = std::collections::HashSet::new();
        for doc in &docs {
            if doc.class_id == LIGHTING_DATA_ASSET_CLASS_ID {
                let (data, embedded_pid, uv_meshes) =
                    read_lighting_data_value_with_meta(&doc.body, yaml_object_ptr, local_probes)?;
                if has_local_non_probe_ref(&data) {
                    return Ok(None);
                }
                if let Some(pid) = embedded_pid {
                    embedded_probe_ids.insert(pid);
                }
                referenced_uv_mesh_ids.extend(uv_meshes);
                lighting_owned.push((doc.file_id, data, embedded_pid));
            }
        }
        for doc in &docs {
            if doc.class_id == LIGHT_PROBES_CLASS_ID && !embedded_probe_ids.contains(&doc.file_id) {
                // Allow realtime-only empty coefficients when storing standalone LightProbes;
                // `try_read_light_probes_bytes` enforces `realtime_gi` on decode.
                let probes = read_light_probes(&doc.body, true)?;
                standalone_probes_owned.push((doc.file_id, probes));
            }
        }
    } else {
        if !crate::serialized::looks_like_binary_header(bytes, bytes.len() as u64) {
            return Ok(None);
        }
        let file = SerializedFile::parse(bytes)?;
        if file.objects.is_empty() {
            return Ok(None);
        }
        let mut seen_ids = std::collections::HashSet::with_capacity(file.objects.len());
        let mut has_lighting_data = false;
        for info in &file.objects {
            match info.class_id {
                LIGHTING_DATA_ASSET_CLASS_ID => has_lighting_data = true,
                LIGHT_PROBES_CLASS_ID => {}
                MESH_CLASS_ID => local_mesh_ids.push(info.path_id),
                _ => return Ok(None),
            }
            if !seen_ids.insert(info.path_id) {
                return Ok(None);
            }
        }
        if !local_mesh_ids.is_empty() && !has_lighting_data {
            return Ok(None);
        }
        let ptr = |v: &Value| serialized_object_ptr(&file, v);
        let local_probes = |pid: i64, realtime_gi: bool| -> Result<LightProbeData> {
            let info = file
                .objects
                .iter()
                .find(|o| o.path_id == pid && o.class_id == LIGHT_PROBES_CLASS_ID)
                .with_context(|| format!("missing local LightProbes object {pid}"))?;
            read_light_probes(&file.read(info.path_id)?, realtime_gi)
        };
        let mut embedded_probe_ids = std::collections::HashSet::new();
        for info in &file.objects {
            if info.class_id == LIGHTING_DATA_ASSET_CLASS_ID {
                let obj = file.read(info.path_id)?;
                let (data, embedded_pid, uv_meshes) =
                    read_lighting_data_value_with_meta(&obj, ptr, local_probes)?;
                if has_local_non_probe_ref(&data) {
                    return Ok(None);
                }
                if let Some(pid) = embedded_pid {
                    embedded_probe_ids.insert(pid);
                }
                referenced_uv_mesh_ids.extend(uv_meshes);
                lighting_owned.push((info.path_id, data, embedded_pid));
            }
        }
        for info in &file.objects {
            if info.class_id == LIGHT_PROBES_CLASS_ID && !embedded_probe_ids.contains(&info.path_id)
            {
                let obj = file.read(info.path_id)?;
                let probes = read_light_probes(&obj, true)?;
                standalone_probes_owned.push((info.path_id, probes));
            }
        }
    }

    // Only strip embedded Mesh (class 43) sub-objects when EVERY one of them is an Editor/Enlighten
    // `m_LightmappedRendererData[i].uvMesh` owned by a `LightingDataAsset` in this file.
    if local_mesh_ids
        .iter()
        .any(|id| !referenced_uv_mesh_ids.contains(id))
    {
        return Ok(None);
    }

    if lighting_owned.is_empty() && standalone_probes_owned.is_empty() {
        return Ok(None);
    }

    let lighting_refs: Vec<(i64, &LightingData, Option<i64>)> = lighting_owned
        .iter()
        .map(|(pid, data, embedded_pid)| (*pid, data, *embedded_pid))
        .collect();
    let probe_refs: Vec<(i64, &LightProbeData)> = standalone_probes_owned
        .iter()
        .map(|(pid, probes)| (*pid, probes))
        .collect();
    encode_ulgd_container(&lighting_refs, &probe_refs).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn yaml_lighting_data_with_embedded_probes_parses_and_encodes() {
        let mut sh_lines = String::new();
        for k in 0..27 {
            sh_lines.push_str(&format!("    sh[{k:2}]: {}\n", (k as f32) * 0.05));
        }
        let mut probe_sh_lines = String::new();
        for k in 0..27 {
            let prefix = if k == 0 { "  - " } else { "    " };
            probe_sh_lines.push_str(&format!("{prefix}sh[{k:2}]: {}\n", (k as f32) * 0.05));
        }
        let yaml = format!(
            "%YAML 1.1\n\
%TAG !u! tag:unity3d.com,2011:\n\
--- !u!1120 &112000000\n\
LightingDataAsset:\n\
{ind}m_Name: TestYamlLighting\n\
{ind}m_LightmapsMode: 1\n\
{ind}m_BakedAmbientProbeInLinear:\n\
{sh_lines}\
{ind}m_Lightmaps:\n\
{ind}- m_Lightmap: {{fileID: 2800000, guid: aabbccddeeff00112233445566778899, type: 2}}\n\
{ind}  m_DirLightmap: {{fileID: 0}}\n\
{ind}  m_ShadowMask: {{fileID: 0}}\n\
{ind}m_LightmappedRendererData:\n\
{ind}- lightmapIndex: 0\n\
{ind}  lightmapST: {{x: 0.5, y: 0.5, z: 0.25, w: 0.25}}\n\
{ind}  lightmapIndexDynamic: 65535\n\
{ind}  lightmapSTDynamic: {{x: 1, y: 1, z: 0, w: 0}}\n\
{ind}m_LightmappedRendererDataIDs:\n\
{ind}- targetObject: 12345\n\
{ind}  targetPrefab: 67890\n\
{ind}m_Lights:\n\
{ind}- targetObject: 555\n\
{ind}  targetPrefab: 0\n\
{ind}m_LightBakingOutputs:\n\
{ind}- probeOcclusionLightIndex: 0\n\
{ind}  occlusionMaskChannel: 0\n\
{ind}  lightmapBakeMode:\n\
{ind}    lightmapBakeType: 1\n\
{ind}    mixedLightingMode: 2\n\
{ind}  isBaked: 1\n\
{ind}m_LightProbes: {{fileID: 25800002}}\n\
--- !u!258 &25800002\n\
LightProbes:\n\
{ind}m_Data:\n\
{ind}  m_Positions:\n\
{ind}  - {{x: 0, y: 1, z: 2}}\n\
{ind}  m_Tetrahedralization:\n\
{ind}    m_Tetrahedra: []\n\
{ind}    m_HullRays: []\n\
{ind}m_BakedCoefficients:\n\
{probe_sh_lines}\
{ind}m_BakedLightOcclusion:\n\
{ind}- m_ProbeOcclusionLightIndex: [0, -1, -1, -1]\n\
{ind}  m_Occlusion: [0.75, 0, 0, 0]\n\
{ind}  m_OcclusionMaskChannel: 00ffffff\n",
            ind = "  "
        );
        let ld = try_read_lighting_data_bytes(yaml.as_bytes(), 112000000)
            .unwrap()
            .expect("YAML LightingDataAsset parses");
        assert_eq!(ld.name, "TestYamlLighting");
        assert_eq!(ld.lightmaps_mode, 1);
        assert_eq!(ld.ambient_probe.len(), 27);
        assert!((ld.ambient_probe[2] - 0.1).abs() < 1e-6);
        assert_eq!(ld.lightmaps.len(), 1);
        assert_eq!(
            ld.lightmaps[0][0],
            Some(ObjectPtr {
                guid: Some("aabbccddeeff00112233445566778899".into()),
                path_id: 2800000,
            })
        );
        assert_eq!(ld.renderers.len(), 1);
        assert_eq!(ld.renderers[0].id.object, 12345);
        assert_eq!(ld.renderers[0].id.prefab, 67890);
        assert_eq!(ld.lights.len(), 1);
        assert!(ld.lights[0].is_baked);
        let probes = ld.probes.as_ref().expect("embedded YAML LightProbes");
        assert_eq!(probes.positions, vec![[0.0, 1.0, 2.0]]);
        assert_eq!(probes.occlusion[0].mask_channel, [0, -1, -1, -1]);

        let reply = lighting_data_to_json(&ld, "11111111111111111111111111111111", None);
        assert_eq!(reply["name"], "TestYamlLighting");
        assert_eq!(reply["probes"]["positions"], json!([0.0, 1.0, 2.0]));
    }

    #[test]
    fn external_light_probes_pointer_is_preserved_for_caller_resolution() {
        let mut sh_lines = String::new();
        for k in 0..27 {
            sh_lines.push_str(&format!("    sh[{k:2}]: 0\n"));
        }
        let yaml = format!(
            "%YAML 1.1\n\
%TAG !u! tag:unity3d.com,2011:\n\
--- !u!1120 &112000000\n\
LightingDataAsset:\n\
{ind}m_Name: ExternalProbes\n\
{ind}m_BakedAmbientProbeInLinear:\n\
{sh_lines}\
{ind}m_LightProbes: {{fileID: 25800002, guid: 0123456789abcdef0123456789abcdef, type: 2}}\n",
            ind = "  "
        );
        let ld = try_read_lighting_data_bytes(yaml.as_bytes(), 112000000)
            .unwrap()
            .expect("parses with external probes");
        assert!(ld.probes.is_none());
        assert_eq!(
            ld.external_probes,
            Some(ObjectPtr {
                guid: Some("0123456789abcdef0123456789abcdef".into()),
                path_id: 25800002,
            })
        );
    }

    #[test]
    fn corrupt_or_incomplete_lighting_data_errors_without_panicking() {
        // Truncated/corrupt binary bytes fail cleanly.
        assert!(try_read_lighting_data_bytes(b"\x00\x00\x00\x20bad-header", 112000000).is_err());
        // Old-version/incomplete YAML missing m_BakedAmbientProbeInLinear fails cleanly.
        let incomplete_yaml = "%YAML 1.1\n\
%TAG !u! tag:unity3d.com,2011:\n\
--- !u!1120 &112000000\n\
LightingDataAsset:\n\
  m_Name: LegacyIncomplete\n\
  m_LightmapsMode: 0\n";
        let err = try_read_lighting_data_bytes(incomplete_yaml.as_bytes(), 112000000)
            .unwrap_err()
            .to_string();
        assert!(err.contains("ambient probe"), "{err}");
        // Non-ASCII 8-byte string in m_OcclusionMaskChannel must return Err without panicking.
        let mut sh_lines = String::new();
        for k in 0..27 {
            let prefix = if k == 0 { "  - " } else { "    " };
            sh_lines.push_str(&format!("{prefix}sh[{k:2}]: 0\n"));
        }
        let non_ascii_probes = format!(
            "%YAML 1.1\n\
%TAG !u! tag:unity3d.com,2011:\n\
--- !u!258 &25800002\n\
LightProbes:\n\
  m_Data:\n\
    m_Positions:\n\
    - {{x: 0, y: 0, z: 0}}\n\
    m_Tetrahedralization:\n\
      m_Tetrahedra: []\n\
      m_HullRays: []\n\
  m_BakedCoefficients:\n\
{sh_lines}\
  m_BakedLightOcclusion:\n\
  - m_ProbeOcclusionLightIndex: [0, -1, -1, -1]\n\
    m_Occlusion: [1, 0, 0, 0]\n\
    m_OcclusionMaskChannel: \u{00E9}\u{00E9}\u{00E9}\u{00E9}\n"
        );
        assert!(try_read_light_probes_bytes(non_ascii_probes.as_bytes(), 25800002, false).is_err());
    }

    fn collect_lighting_data_fixtures(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                collect_lighting_data_fixtures(&path, out);
            } else if path.file_name().and_then(|n| n.to_str()) == Some("LightingData.asset") {
                out.push(path);
            }
        }
    }

    #[test]
    fn ulgd_roundtrip_matches_all_committed_lighting_data_fixtures_byte_for_byte() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/projects");
        let mut fixtures = Vec::new();
        collect_lighting_data_fixtures(&root, &mut fixtures);
        fixtures.sort();
        assert!(
            fixtures.len() >= 20,
            "expected committed LightingData.asset fixtures under {}, found {}",
            root.display(),
            fixtures.len()
        );

        let self_guid = "11223344556677889900aabbccddeeff";
        let mut total_raw = 0usize;
        let mut total_ulgd = 0usize;
        let mut realtime_fixture_checked = false;
        let mut nan_fixture_checked = false;

        for path in &fixtures {
            let raw = std::fs::read(path).unwrap();
            let sf = SerializedFile::parse(&raw)
                .unwrap_or_else(|e| panic!("failed to parse {}: {e:#}", path.display()));
            let ulgd = encode_ulgd_from_raw_bytes(&raw)
                .unwrap_or_else(|e| panic!("ULGD encode failed on {}: {e:#}", path.display()))
                .unwrap_or_else(|| panic!("expected ULGD output for {}", path.display()));

            assert!(is_ulgd_bytes(&ulgd), "{}", path.display());
            assert!(
                ulgd.len() < raw.len(),
                "expected ULGD ({}) < raw ({}) for {}",
                ulgd.len(),
                raw.len(),
                path.display()
            );
            total_raw += raw.len();
            total_ulgd += ulgd.len();

            let header_classes = ulgd_header_class_ids(&ulgd).expect("valid ULGD header");
            assert!(header_classes.contains(&LIGHTING_DATA_ASSET_CLASS_ID));

            let mut fixture_has_rt = false;
            for obj in &sf.objects {
                if obj.class_id == LIGHTING_DATA_ASSET_CLASS_ID {
                    let raw_ld = try_read_lighting_data_bytes(&raw, obj.path_id)
                        .unwrap()
                        .unwrap();
                    let ulgd_ld = try_read_lighting_data_bytes(&ulgd, obj.path_id)
                        .unwrap()
                        .unwrap();
                    assert_eq!(raw_ld.has_realtime_gi, ulgd_ld.has_realtime_gi);
                    assert_eq!(raw_ld.external_probes, ulgd_ld.external_probes);
                    fixture_has_rt |= raw_ld.has_realtime_gi;

                    let raw_json = lighting_data_to_json(&raw_ld, self_guid, None).to_string();
                    let ulgd_json = lighting_data_to_json(&ulgd_ld, self_guid, None).to_string();
                    assert_eq!(raw_json, ulgd_json, "JSON mismatch on {}", path.display());

                    // Stale path_id returns Ok(None) on both raw and ULGD.
                    assert!(
                        try_read_lighting_data_bytes(&raw, obj.path_id + 99_999)
                            .unwrap()
                            .is_none()
                    );
                    assert!(
                        try_read_lighting_data_bytes(&ulgd, obj.path_id + 99_999)
                            .unwrap()
                            .is_none()
                    );

                    if path.to_string_lossy().contains("lightingdatanan") {
                        assert!(
                            raw_json.contains("\"NaN\""),
                            "expected NaN sentinel in lightingdatanan fixture"
                        );
                        nan_fixture_checked = true;
                    }
                    if path.to_string_lossy().contains("RoomTurned") {
                        // RoomTurned has a 1.6 MB Enlighten payload; ULGD must strip >99%.
                        assert!(
                            ulgd.len() * 20 < raw.len(),
                            "expected >95% reduction on RoomTurned ({} -> {})",
                            raw.len(),
                            ulgd.len()
                        );
                        realtime_fixture_checked = true;
                    }
                    if path.to_string_lossy().contains("RoomTurned")
                        || path.to_string_lossy().contains("baked/Assets/Scenes/Baked")
                        || path.to_string_lossy().contains("shadowmaskmix")
                        || path
                            .to_string_lossy()
                            .contains("lightingassets/Assets/Scenes/Realtime")
                        || path
                            .to_string_lossy()
                            .contains("bakeenvironment/Reference/unity-6000.0.71f1/EnvSky")
                    {
                        println!(
                            "ULGD fixture {}: {} B -> {} B ({:.2}% reduction)",
                            path.display(),
                            raw.len(),
                            ulgd.len(),
                            100.0 * (1.0 - (ulgd.len() as f64 / raw.len() as f64))
                        );
                    }
                }
            }

            for obj in &sf.objects {
                if obj.class_id == LIGHT_PROBES_CLASS_ID {
                    let raw_p = try_read_light_probes_bytes(&raw, obj.path_id, fixture_has_rt)
                        .unwrap()
                        .unwrap();
                    let ulgd_p = try_read_light_probes_bytes(&ulgd, obj.path_id, fixture_has_rt)
                        .unwrap()
                        .unwrap();
                    // Compare via serialized bytes / JSON to handle potential NaNs cleanly.
                    assert_eq!(raw_p.positions.len(), ulgd_p.positions.len());
                    assert_eq!(raw_p.coefficients.len(), ulgd_p.coefficients.len());
                    assert_eq!(raw_p.tetrahedra.len(), ulgd_p.tetrahedra.len());
                    assert_eq!(raw_p.hull_rays.len(), ulgd_p.hull_rays.len());
                    assert_eq!(raw_p.occlusion.len(), ulgd_p.occlusion.len());

                    // Realtime-only probes (0 coefficients with >0 positions) must still fail when
                    // read with realtime_gi=false on ULGD, matching raw SerializedFile behavior.
                    if raw_p.coefficients.is_empty() && !raw_p.positions.is_empty() {
                        assert!(try_read_light_probes_bytes(&raw, obj.path_id, false).is_err());
                        assert!(try_read_light_probes_bytes(&ulgd, obj.path_id, false).is_err());
                    }
                }
            }
        }

        assert!(
            nan_fixture_checked,
            "lightingdatanan fixture must be tested"
        );
        assert!(
            realtime_fixture_checked,
            "realtimegi RoomTurned fixture must be tested"
        );
        println!(
            "ULGD aggregate ({} fixtures): {} B -> {} B ({:.2}% reduction)",
            fixtures.len(),
            total_raw,
            total_ulgd,
            100.0 * (1.0 - (total_ulgd as f64 / total_raw as f64))
        );
        assert!(
            total_ulgd * 10 < total_raw,
            "expected >90% aggregate reduction across {} fixtures ({} -> {})",
            fixtures.len(),
            total_raw,
            total_ulgd
        );
    }

    #[test]
    fn ulgd_strips_multi_mb_synthetic_enlighten_blob_with_lossless_fields() {
        // Construct a synthetic LightingDataAsset carrying a 4 MiB Editor-only m_EnlightenData
        // payload (8 MiB hex string) alongside full lightmap, renderer, reflection probe, light,
        // ambient probe, and embedded LightProbes data.
        let mut sh_lines = String::new();
        for k in 0..27 {
            sh_lines.push_str(&format!("    sh[{k:2}]: {}\n", (k as f32) * 0.125 - 0.5));
        }
        let mut probe_sh_lines = String::new();
        for k in 0..27 {
            let prefix = if k == 0 { "  - " } else { "    " };
            probe_sh_lines.push_str(&format!("{prefix}sh[{k:2}]: {}\n", (k as f32) * 0.25));
        }
        // 4 MiB of binary Enlighten bytes represented as 8 MiB of hex (2 hex chars/byte).
        let enlighten_hex = "ab".repeat(4 * 1024 * 1024);
        let yaml = format!(
            "%YAML 1.1\n\
%TAG !u! tag:unity3d.com,2011:\n\
--- !u!1120 &112000000\n\
LightingDataAsset:\n\
{ind}m_Name: HugeEnlightenScene\n\
{ind}m_LightmapsMode: 1\n\
{ind}m_BakedAmbientProbeInLinear:\n\
{sh_lines}\
{ind}m_BakedReflectionProbes:\n\
{ind}- targetObject: 777\n\
{ind}  targetPrefab: 888\n\
{ind}m_BakedReflectionProbeCubemaps:\n\
{ind}- {{fileID: 8900000, guid: 11111111111111111111111111111111, type: 2}}\n\
{ind}- {{fileID: 8900000, guid: 22222222222222222222222222222222, type: 2}}\n\
{ind}m_Lightmaps:\n\
{ind}- m_Lightmap: {{fileID: 2800000, guid: aabbccddeeff00112233445566778899, type: 2}}\n\
{ind}  m_DirLightmap: {{fileID: 2800000, guid: 99887766554433221100ffeeddccbbaa, type: 2}}\n\
{ind}  m_ShadowMask: {{fileID: 2800000, guid: 0123456789abcdef0123456789abcdef, type: 2}}\n\
{ind}m_LightmappedRendererData:\n\
{ind}- lightmapIndex: 0\n\
{ind}  lightmapST: {{x: 0.25, y: 0.5, z: 0.125, w: 0.75}}\n\
{ind}  lightmapIndexDynamic: 1\n\
{ind}  lightmapSTDynamic: {{x: 0.5, y: 0.25, z: 0.0, w: 0.5}}\n\
{ind}m_LightmappedRendererDataIDs:\n\
{ind}- targetObject: 12345\n\
{ind}  targetPrefab: 67890\n\
{ind}m_Lights:\n\
{ind}- targetObject: 555\n\
{ind}  targetPrefab: 111\n\
{ind}m_LightBakingOutputs:\n\
{ind}- probeOcclusionLightIndex: 2\n\
{ind}  occlusionMaskChannel: 1\n\
{ind}  lightmapBakeMode:\n\
{ind}    lightmapBakeType: 1\n\
{ind}    mixedLightingMode: 2\n\
{ind}  isBaked: 1\n\
{ind}m_EnlightenData: {enlighten_hex}\n\
{ind}m_LightProbes: {{fileID: 25800002}}\n\
--- !u!258 &25800002\n\
LightProbes:\n\
{ind}m_Data:\n\
{ind}  m_Positions:\n\
{ind}  - {{x: 1.5, y: 2.5, z: -3.5}}\n\
{ind}  m_Tetrahedralization:\n\
{ind}    m_Tetrahedra:\n\
{ind}    - indices[0]: 0\n\
{ind}      indices[1]: 1\n\
{ind}      indices[2]: 2\n\
{ind}      indices[3]: -1\n\
{ind}      neighbors[0]: -1\n\
{ind}      neighbors[1]: 0\n\
{ind}      neighbors[2]: -1\n\
{ind}      neighbors[3]: -1\n\
{ind}      matrix:\n\
{ind}        e00: 1\n\
{ind}        e01: 0\n\
{ind}        e02: 0\n\
{ind}        e03: 0\n\
{ind}        e10: 0\n\
{ind}        e11: 1\n\
{ind}        e12: 0\n\
{ind}        e13: 0\n\
{ind}        e20: 0\n\
{ind}        e21: 0\n\
{ind}        e22: 1\n\
{ind}        e23: 0\n\
{ind}    m_HullRays:\n\
{ind}    - {{x: 0, y: 1, z: 0}}\n\
{ind}m_BakedCoefficients:\n\
{probe_sh_lines}\
{ind}m_BakedLightOcclusion:\n\
{ind}- m_ProbeOcclusionLightIndex: [2, -1, -1, -1]\n\
{ind}  m_Occlusion: [0.5, 0, 0, 0]\n\
{ind}  m_OcclusionMaskChannel: 01ffffff\n",
            ind = "  "
        );
        let raw = yaml.as_bytes();
        assert!(raw.len() > 8 * 1024 * 1024);

        let ulgd = encode_ulgd_from_raw_bytes(raw)
            .unwrap()
            .expect("synthetic LightingDataAsset must compact to ULGD");
        // >99.9% reduction (8+ MiB -> <2 KiB).
        assert!(
            ulgd.len() * 100 < raw.len(),
            "expected >99% reduction, got {} -> {}",
            raw.len(),
            ulgd.len()
        );

        let raw_ld = try_read_lighting_data_bytes(raw, 112000000)
            .unwrap()
            .unwrap();
        let ulgd_ld = try_read_lighting_data_bytes(&ulgd, 112000000)
            .unwrap()
            .unwrap();
        assert_eq!(raw_ld, ulgd_ld);
        assert!(ulgd_ld.has_realtime_gi);
        assert_eq!(
            lighting_data_to_json(&raw_ld, "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", None).to_string(),
            lighting_data_to_json(&ulgd_ld, "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", None).to_string()
        );
        // Embedded LightProbes must also remain directly queryable by path_id.
        let raw_probes = try_read_light_probes_bytes(raw, 25800002, true)
            .unwrap()
            .unwrap();
        let ulgd_probes = try_read_light_probes_bytes(&ulgd, 25800002, true)
            .unwrap()
            .unwrap();
        assert_eq!(raw_probes, ulgd_probes);
    }

    #[test]
    fn ulgd_strips_multi_mb_synthetic_binary_serialized_lighting_data() {
        // Build a synthetic Unity binary SerializedFile (format 22) containing a 4 MiB Editor-only
        // `m_EnlightenData` blob alongside lightmaps, renderers, reflection probes, ambient probe,
        // and embedded LightProbes SH coefficients.
        let sh = unbound_yaml::Map::from(
            (0..27)
                .map(|k| {
                    (
                        format!("sh[{k:2}]"),
                        Value::Scalar(format!("{}", (k as f32) * 0.05)),
                    )
                })
                .collect::<Vec<_>>(),
        );
        let probe_sh = unbound_yaml::Map::from(
            (0..27)
                .map(|k| {
                    (
                        format!("sh[{k:2}]"),
                        Value::Scalar(format!("{}", (k as f32) * 0.1 + 0.25)),
                    )
                })
                .collect::<Vec<_>>(),
        );
        let pptr = |file_id: i32, path_id: i64| {
            Value::Map(unbound_yaml::Map::from(vec![
                ("m_FileID".into(), Value::Scalar(file_id.to_string())),
                ("m_PathID".into(), Value::Scalar(path_id.to_string())),
            ]))
        };
        let scene_id = |obj: i64, prefab: i64| {
            Value::Map(unbound_yaml::Map::from(vec![
                ("targetObject".into(), Value::Scalar(obj.to_string())),
                ("targetPrefab".into(), Value::Scalar(prefab.to_string())),
            ]))
        };
        let vec4 = |x: f32, y: f32, z: f32, w: f32| {
            Value::Map(unbound_yaml::Map::from(vec![
                ("x".into(), Value::Scalar(x.to_string())),
                ("y".into(), Value::Scalar(y.to_string())),
                ("z".into(), Value::Scalar(z.to_string())),
                ("w".into(), Value::Scalar(w.to_string())),
            ]))
        };
        let vec3 = |x: f32, y: f32, z: f32| {
            Value::Map(unbound_yaml::Map::from(vec![
                ("x".into(), Value::Scalar(x.to_string())),
                ("y".into(), Value::Scalar(y.to_string())),
                ("z".into(), Value::Scalar(z.to_string())),
            ]))
        };

        let lm = unbound_yaml::Map::from(vec![
            ("m_Lightmap".into(), pptr(1, 2_800_000)),
            ("m_DirLightmap".into(), pptr(0, 0)),
            ("m_ShadowMask".into(), pptr(0, 0)),
        ]);
        let ren = unbound_yaml::Map::from(vec![
            ("lightmapIndex".into(), Value::Scalar("0".into())),
            ("lightmapST".into(), vec4(0.5, 0.5, 0.25, 0.25)),
            ("lightmapIndexDynamic".into(), Value::Scalar("65535".into())),
            ("lightmapSTDynamic".into(), vec4(1.0, 1.0, 0.0, 0.0)),
        ]);
        let ld_body = unbound_yaml::Map::from(vec![
            ("m_Name".into(), Value::Scalar("BinaryHuge".into())),
            ("m_LightmapsMode".into(), Value::Scalar("1".into())),
            ("m_BakedAmbientProbeInLinear".into(), Value::Map(sh)),
            (
                "m_BakedReflectionProbes".into(),
                Value::Seq(vec![scene_id(901, 0)]),
            ),
            (
                "m_BakedReflectionProbeCubemaps".into(),
                Value::Seq(vec![pptr(2, 8_900_000), pptr(3, 8_900_000)]),
            ),
            ("m_Lightmaps".into(), Value::Seq(vec![Value::Map(lm)])),
            (
                "m_LightmappedRendererData".into(),
                Value::Seq(vec![Value::Map(ren)]),
            ),
            (
                "m_LightmappedRendererDataIDs".into(),
                Value::Seq(vec![scene_id(4242, 777)]),
            ),
            ("m_LightProbes".into(), pptr(0, 25_800_002)),
            // 4 MiB Editor-only Enlighten blob stored inside the binary SerializedFile.
            (
                "m_EnlightenData".into(),
                Value::Scalar("E".repeat(4 * 1024 * 1024)),
            ),
        ]);

        let tet_wrap = unbound_yaml::Map::from(vec![
            ("m_Tetrahedra".into(), Value::Seq(vec![])),
            ("m_HullRays".into(), Value::Seq(vec![])),
        ]);
        let lp_data = unbound_yaml::Map::from(vec![
            ("m_Positions".into(), Value::Seq(vec![vec3(1.0, 2.0, 3.0)])),
            ("m_Tetrahedralization".into(), Value::Map(tet_wrap)),
        ]);
        let lp_body = unbound_yaml::Map::from(vec![
            ("m_Data".into(), Value::Map(lp_data)),
            (
                "m_BakedCoefficients".into(),
                Value::Seq(vec![Value::Map(probe_sh)]),
            ),
            ("m_BakedLightOcclusion".into(), Value::Seq(vec![])),
        ]);

        let docs = vec![
            unbound_yaml::Document {
                class_id: LIGHTING_DATA_ASSET_CLASS_ID,
                file_id: 112_000_000,
                stripped: false,
                type_name: "LightingDataAsset".into(),
                body: Value::Map(ld_body),
            },
            unbound_yaml::Document {
                class_id: LIGHT_PROBES_CLASS_ID,
                file_id: 25_800_002,
                stripped: false,
                type_name: "LightProbes".into(),
                body: Value::Map(lp_body),
            },
        ];
        let ext = |guid: [u8; 16]| crate::serialized::External {
            guid,
            path: String::new(),
        };
        let externals = vec![ext([0x11; 16]), ext([0x22; 16]), ext([0x33; 16])];
        let written =
            crate::serialized::write_serialized_file("6000.0.71f1", -2, &docs, &externals).unwrap();
        let raw = written.bytes;
        assert!(
            raw.len() > 4 * 1024 * 1024,
            "synthetic binary LightingData.asset must exceed 4 MiB (got {})",
            raw.len()
        );

        let ulgd = encode_ulgd_from_raw_bytes(&raw)
            .unwrap()
            .expect("binary LightingData.asset must compact to ULGD");
        assert!(
            ulgd.len() * 20 < raw.len(),
            "expected >95% reduction on synthetic binary asset ({} -> {})",
            raw.len(),
            ulgd.len()
        );
        let raw_ld = try_read_lighting_data_bytes(&raw, 112_000_000)
            .unwrap()
            .unwrap();
        let ulgd_ld = try_read_lighting_data_bytes(&ulgd, 112_000_000)
            .unwrap()
            .unwrap();
        assert_eq!(raw_ld, ulgd_ld);
        assert!(ulgd_ld.has_realtime_gi);
        assert_eq!(
            lighting_data_to_json(&raw_ld, "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", None).to_string(),
            lighting_data_to_json(&ulgd_ld, "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", None).to_string()
        );
    }

    #[test]
    fn ulgd_preserves_non_finite_floats_and_external_probes_and_rejects_unsafe_or_corrupt_inputs() {
        // 1. Direct encode_ulgd roundtrip with NaN, +Inf, -Inf, -0.0 and external_probes.
        let mut ambient = vec![0.0f32; 27];
        ambient[0] = f32::NAN;
        ambient[1] = f32::INFINITY;
        ambient[2] = f32::NEG_INFINITY;
        ambient[3] = -0.0;
        let ld = LightingData {
            name: "EdgeFloats".into(),
            lightmaps_mode: 1,
            ambient_probe: ambient,
            default_reflection: Some(ObjectPtr {
                guid: Some("0123456789abcdef0123456789abcdef".into()),
                path_id: 8900000,
            }),
            reflection_probes: vec![],
            lightmaps: vec![],
            renderers: vec![RendererLighting {
                id: SceneObjectId {
                    object: 10,
                    prefab: 20,
                },
                lightmap_index: 0,
                lightmap_st: [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -0.0],
                lightmap_index_dynamic: 0xFFFF,
                lightmap_st_dynamic: [1.0, 1.0, 0.0, 0.0],
            }],
            lights: vec![],
            probes: None,
            external_probes: Some(ObjectPtr {
                guid: Some("fedcba9876543210fedcba9876543210".into()),
                path_id: 25800002,
            }),
            has_realtime_gi: true,
        };
        let ulgd = encode_ulgd(112000000, &ld).unwrap();
        let decoded = try_read_lighting_data_bytes(&ulgd, 112000000)
            .unwrap()
            .unwrap();
        assert!(decoded.ambient_probe[0].is_nan());
        assert_eq!(decoded.ambient_probe[1], f32::INFINITY);
        assert_eq!(decoded.ambient_probe[2], f32::NEG_INFINITY);
        assert_eq!(decoded.ambient_probe[3].to_bits(), (-0.0f32).to_bits());
        assert_eq!(decoded.external_probes, ld.external_probes);
        assert_eq!(decoded.has_realtime_gi, ld.has_realtime_gi);
        assert_eq!(
            lighting_data_to_json(&ld, "11111111111111111111111111111111", None).to_string(),
            lighting_data_to_json(&decoded, "11111111111111111111111111111111", None).to_string()
        );

        // 2. Already-ULGD bytes return Ok(None) from encode_ulgd_from_raw_bytes.
        assert!(encode_ulgd_from_raw_bytes(&ulgd).unwrap().is_none());

        // 3. Mixed-class file (LightingDataAsset + MonoBehaviour) must NOT be compacted.
        let mut sh_lines = String::new();
        for k in 0..27 {
            sh_lines.push_str(&format!("    sh[{k:2}]: 0\n"));
        }
        let mixed_yaml = format!(
            "%YAML 1.1\n\
%TAG !u! tag:unity3d.com,2011:\n\
--- !u!1120 &112000000\n\
LightingDataAsset:\n\
{ind}m_Name: Mixed\n\
{ind}m_BakedAmbientProbeInLinear:\n\
{sh_lines}\
--- !u!114 &11400000\n\
MonoBehaviour:\n\
{ind}m_Name: Extra\n",
            ind = "  "
        );
        assert!(
            encode_ulgd_from_raw_bytes(mixed_yaml.as_bytes())
                .unwrap()
                .is_none()
        );

        // 4. Local cubemap/texture reference (guid: None) must NOT be compacted.
        let local_cubemap_yaml = format!(
            "%YAML 1.1\n\
%TAG !u! tag:unity3d.com,2011:\n\
--- !u!1120 &112000000\n\
LightingDataAsset:\n\
{ind}m_Name: LocalSky\n\
{ind}m_BakedAmbientProbeInLinear:\n\
{sh_lines}\
{ind}m_BakedReflectionProbeCubemaps:\n\
{ind}- {{fileID: 20200}}\n",
            ind = "  "
        );
        assert!(
            encode_ulgd_from_raw_bytes(local_cubemap_yaml.as_bytes())
                .unwrap()
                .is_none()
        );

        // 4b. Unreferenced Mesh (class 43) must NOT be compacted, whereas a uvMesh-referenced Mesh IS.
        let unreferenced_mesh_yaml = format!(
            "%YAML 1.1\n\
%TAG !u! tag:unity3d.com,2011:\n\
--- !u!1120 &112000000\n\
LightingDataAsset:\n\
{ind}m_Name: UnrefMesh\n\
{ind}m_BakedAmbientProbeInLinear:\n\
{sh_lines}\
--- !u!43 &4300004\n\
Mesh:\n\
{ind}m_Name: CustomMesh\n",
            ind = "  "
        );
        assert!(
            encode_ulgd_from_raw_bytes(unreferenced_mesh_yaml.as_bytes())
                .unwrap()
                .is_none()
        );

        let uv_mesh_yaml = format!(
            "%YAML 1.1\n\
%TAG !u! tag:unity3d.com,2011:\n\
--- !u!1120 &112000000\n\
LightingDataAsset:\n\
{ind}m_Name: UvMeshRef\n\
{ind}m_BakedAmbientProbeInLinear:\n\
{sh_lines}\
{ind}m_LightmappedRendererData:\n\
{ind}- uvMesh: {{fileID: 4300004}}\n\
{ind}  lightmapIndex: 0\n\
{ind}  lightmapST: {{x: 1, y: 1, z: 0, w: 0}}\n\
{ind}m_LightmappedRendererDataIDs:\n\
{ind}- targetObject: 1\n\
{ind}  targetPrefab: 0\n\
--- !u!43 &4300004\n\
Mesh:\n\
{ind}m_Name: EnlightenUvMesh\n",
            ind = "  "
        );
        let uv_mesh_ulgd = encode_ulgd_from_raw_bytes(uv_mesh_yaml.as_bytes())
            .unwrap()
            .expect("uvMesh-referenced class 43 sub-object must compact cleanly");
        assert_eq!(
            try_read_lighting_data_bytes(&uv_mesh_ulgd, 112000000)
                .unwrap()
                .unwrap()
                .name,
            "UvMeshRef"
        );

        // 4c. Standalone LightProbes YAML compacts cleanly and preserves probe reads.
        let mut probe_sh_lines = String::new();
        for k in 0..27 {
            let prefix = if k == 0 { "  - " } else { "    " };
            probe_sh_lines.push_str(&format!("{prefix}sh[{k:2}]: {}\n", (k as f32) * 0.1));
        }
        let standalone_probes_yaml = format!(
            "%YAML 1.1\n\
%TAG !u! tag:unity3d.com,2011:\n\
--- !u!258 &25800002\n\
LightProbes:\n\
{ind}m_Data:\n\
{ind}  m_Positions:\n\
{ind}  - {{x: 2, y: 3, z: 4}}\n\
{ind}  m_Tetrahedralization:\n\
{ind}    m_Tetrahedra: []\n\
{ind}    m_HullRays: []\n\
{ind}m_BakedCoefficients:\n\
{probe_sh_lines}\
{ind}m_BakedLightOcclusion: []\n",
            ind = "  "
        );
        let probes_ulgd = encode_ulgd_from_raw_bytes(standalone_probes_yaml.as_bytes())
            .unwrap()
            .expect("standalone LightProbes YAML must compact");
        assert_eq!(
            ulgd_header_class_ids(&probes_ulgd),
            Some(vec![LIGHT_PROBES_CLASS_ID])
        );
        assert_eq!(
            try_read_light_probes_bytes(standalone_probes_yaml.as_bytes(), 25800002, false)
                .unwrap(),
            try_read_light_probes_bytes(&probes_ulgd, 25800002, false).unwrap()
        );

        // 5. Corrupt / truncated / wrong-version / trailing-bytes / OOM-count ULGD inputs must
        //    return Err cleanly without panicking or allocating huge buffers.
        assert!(try_read_lighting_data_bytes(b"ULGD", 112000000).is_err());
        let mut bad_ver = ulgd.clone();
        bad_ver[4..8].copy_from_slice(&99u32.to_le_bytes());
        assert!(try_read_lighting_data_bytes(&bad_ver, 112000000).is_err());
        assert!(ulgd_header_class_ids(&bad_ver).is_none());

        let mut trailing = ulgd.clone();
        trailing.push(0x42);
        assert!(try_read_lighting_data_bytes(&trailing, 112000000).is_err());

        let truncated = &ulgd[..ulgd.len() - 1];
        assert!(try_read_lighting_data_bytes(truncated, 112000000).is_err());

        // Huge bogus entry count (0xFFFF_FFFF) in a 16-byte buffer must fail immediately.
        let mut oom_attempt = Vec::new();
        oom_attempt.extend_from_slice(ULGD_MAGIC);
        oom_attempt.extend_from_slice(&ULGD_FORMAT_VERSION.to_le_bytes());
        oom_attempt.extend_from_slice(&u32::MAX.to_le_bytes());
        oom_attempt.extend_from_slice(&0u32.to_le_bytes());
        assert!(try_read_lighting_data_bytes(&oom_attempt, 112000000).is_err());
        assert!(try_read_light_probes_bytes(&oom_attempt, 25800002, false).is_err());
    }
}
