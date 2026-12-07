//! Lighting data assets: a scene's baked `LightingData` (lightmaps, per-renderer lightmap
//! placement, light probes, what each light was baked into), or the built-in one
//! (`unity_builtin_extra`) a scene without baked lighting points at, which holds the default
//! skybox's ambient probe.
use crate::Importer;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::Path;
use unbound_yaml::Value;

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
    /// The `LightProbes` object `m_LightProbes` names (in this file).
    pub probes: Option<LightProbeData>,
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

/// Unity's class ID for `LightingDataAsset`.
pub const LIGHTING_DATA_ASSET_CLASS_ID: i32 = 1120;

/// A LightingDataAsset of a serialized file, or `None` when the file has no `LightingDataAsset`
/// object with `path_id` (e.g. a scene holding a stale sub-asset `fileID` after a re-bake).
/// Malformed or unsupported `LightingDataAsset` data still returns an error.
pub fn try_read_lighting_data(
    file: &crate::serialized::SerializedFile,
    path_id: i64,
) -> Result<Option<LightingData>> {
    let Some(info) = file.objects.iter().find(|o| o.path_id == path_id) else {
        return Ok(None);
    };
    if info.class_id != LIGHTING_DATA_ASSET_CLASS_ID {
        return Ok(None);
    }
    read_lighting_data(file, path_id).map(Some)
}

/// A LightingDataAsset of a serialized file, its references resolved by the file's externals.
pub fn read_lighting_data(
    file: &crate::serialized::SerializedFile,
    path_id: i64,
) -> Result<LightingData> {
    let object = file.read(path_id)?;
    let ptr = |v: &Value| -> Option<ObjectPtr> {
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
    };
    let name = object
        .get("m_Name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let lightmaps_mode = scalar(&object, "m_LightmapsMode").unwrap_or(0);
    let ambient_probe = sh27(
        object
            .get("m_BakedAmbientProbeInLinear")
            .context("lighting data without an ambient probe")?,
    )
    .context("the ambient probe has fewer than 27 coefficients")?
    .to_vec();
    let cubemaps = seq(&object, "m_BakedReflectionProbeCubemaps");
    let probe_ids = seq(&object, "m_BakedReflectionProbes");
    let with_sky = cubemaps.len() == probe_ids.len() + 1;
    let default_reflection = with_sky.then(|| cubemaps.last().and_then(ptr)).flatten();
    let reflection_probes = probe_ids
        .iter()
        .enumerate()
        .map(|(k, i)| {
            (
                SceneObjectId {
                    object: scalar(i, "targetObject").unwrap_or(0),
                    prefab: scalar(i, "targetPrefab").unwrap_or(0),
                },
                cubemaps.get(k).and_then(ptr),
            )
        })
        .collect();
    let lightmaps = seq(&object, "m_Lightmaps")
        .iter()
        .map(|m| ["m_Lightmap", "m_DirLightmap", "m_ShadowMask"].map(|k| m.get(k).and_then(ptr)))
        .collect();
    let id = |v: &Value| SceneObjectId {
        object: scalar(v, "targetObject").unwrap_or(0),
        prefab: scalar(v, "targetPrefab").unwrap_or(0),
    };
    let xyzw = |v: Option<&Value>| {
        v.and_then(|v| vector(v, ["x", "y", "z", "w"]))
            .unwrap_or([1.0, 1.0, 0.0, 0.0])
    };
    let renderers = seq(&object, "m_LightmappedRendererData")
        .iter()
        .zip(seq(&object, "m_LightmappedRendererDataIDs"))
        .map(|(d, i)| RendererLighting {
            id: id(i),
            lightmap_index: scalar(d, "lightmapIndex").unwrap_or(0xFFFF),
            lightmap_st: xyzw(d.get("lightmapST")),
            lightmap_index_dynamic: scalar(d, "lightmapIndexDynamic").unwrap_or(0xFFFF),
            lightmap_st_dynamic: xyzw(d.get("lightmapSTDynamic")),
        })
        .collect();
    let lights = seq(&object, "m_LightBakingOutputs")
        .iter()
        .zip(seq(&object, "m_Lights"))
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
                is_baked: o.get("isBaked").and_then(Value::as_str) == Some("true"),
            }
        })
        .collect();
    // The precomputed realtime GI payload (a bundle of per-system data; empty without it).
    let realtime_gi = object
        .get("m_EnlightenData")
        .and_then(Value::as_str)
        .is_some_and(|bytes| !bytes.is_empty());
    let probes = match object.get("m_LightProbes").and_then(ptr) {
        Some(ObjectPtr {
            guid: None,
            path_id,
        }) => Some(read_light_probes(&file.read(path_id)?, realtime_gi)?),
        Some(_) => anyhow::bail!("the lighting data's light probes are in another file"),
        None => None,
    };
    Ok(LightingData {
        name,
        lightmaps_mode,
        ambient_probe,
        default_reflection,
        reflection_probes,
        lightmaps,
        renderers,
        lights,
        probes,
    })
}

/// A fixed array of four numbers: a sequence, or (SInt8 elements) the bytes as hex.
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
    } else {
        let hex = field
            .as_str()
            .with_context(|| format!("a malformed {key}"))?;
        anyhow::ensure!(hex.len() == 8, "{key} has {} bytes, not 4", hex.len() / 2);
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
fn read_light_probes(object: &Value, realtime_gi: bool) -> Result<LightProbeData> {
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

/// The LightingDataAsset `path_id` of a serialized file (`unity_builtin_extra`).
pub struct BuiltinLightingImporter {
    pub path_id: i64,
}

impl Importer for BuiltinLightingImporter {
    type Output = Option<LightingData>;
    const KIND: &'static str = "builtin-lighting";
    const VERSION: u32 = 8;

    fn import(&self, _source: &Path, bytes: &[u8], _meta: &Value) -> Result<Option<LightingData>> {
        let file = crate::serialized::SerializedFile::parse(bytes)?;
        try_read_lighting_data(&file, self.path_id)
    }

    fn options_key(&self) -> String {
        self.path_id.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The built-in LightingData of the installed 6000.0.71f1 (skipped without it): the probe the
    /// Editor reports for a scene with the default skybox (tests/projects/urp CapsProbe).
    #[test]
    fn the_builtin_lighting_data_holds_the_default_ambient_probe() {
        let Some(data) = unbound_project::install::installed_data("6000.0.71f1") else {
            eprintln!("no 6000.0.71f1 install: skipped");
            return;
        };
        let file = data.join("Resources/unity_builtin_extra");
        let Ok(bytes) = std::fs::read(&file) else {
            eprintln!("no 6000.0.71f1 install: skipped");
            return;
        };
        let data = BuiltinLightingImporter { path_id: 20201 }
            .import(&file, &bytes, &Value::Null)
            .unwrap()
            .expect("built-in lighting data object 20201 exists");
        assert_eq!(data.name, "LightingData");
        assert_eq!(data.ambient_probe.len(), 27);
        assert!((data.ambient_probe[0] - 0.180283785).abs() < 1e-7);
        assert!((data.ambient_probe[18] - 0.306922853).abs() < 1e-7);
        assert_eq!(
            data.default_reflection,
            Some(ObjectPtr {
                guid: None,
                path_id: 20200
            })
        );
        let cube = crate::serialized_texture::SerializedTextureImporter { path_id: 20200 }
            .import(&file, &bytes, &Value::Null)
            .unwrap();
        assert_eq!(
            (cube.width, cube.image_count, cube.mip_count, cube.format),
            (128, 6, 8, 4)
        );
        assert_eq!(cube.data.len(), 87380 * 6);
    }

    /// tests/projects/baked's bake (6000.0.71f1): three lightmapped renderers on one lightmap, two
    /// baked lights, an 18-probe grid (the Editor's own readings are in its Reference/).
    #[test]
    fn a_baked_scenes_lighting_data() {
        let file = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/projects/baked/Assets/Scenes/Baked/LightingData.asset");
        let bytes = std::fs::read(&file).unwrap();
        let data = BuiltinLightingImporter { path_id: 112000000 }
            .import(&file, &bytes, &Value::Null)
            .unwrap()
            .expect("baked lighting data object 112000000 exists");
        let lightmap = ObjectPtr {
            guid: Some("96a7994b4d6074e308ed29be6a522349".into()),
            path_id: 2800000,
        };
        assert_eq!(data.lightmaps, vec![[Some(lightmap), None, None]]);
        assert_eq!(data.renderers.len(), 3);
        let plane = &data.renderers[1];
        assert_eq!((plane.id.object, plane.lightmap_index), (1156501550, 0));
        assert_eq!(plane.lightmap_st, [0.625, 0.625, 0.0, 0.0]);
        assert_eq!(data.lights.len(), 2);
        assert!(
            data.lights
                .iter()
                .all(|l| l.is_baked && l.lightmap_bake_type == 2)
        );
        let probes = data.probes.unwrap();
        assert_eq!(
            (probes.positions.len(), probes.coefficients.len()),
            (18, 18)
        );
        assert_eq!(probes.tetrahedra.len(), 56);
        assert_eq!(probes.tetrahedra[0].indices, [7, 11, 17, 10]);
        assert!((probes.coefficients[0][0] - 0.86758685).abs() < 1e-7);
        // Baked lights only: no mixed light to occlude.
        assert!(probes.occlusion.iter().all(|o| o.light_index == [-1; 4]));
        // The probe's cubemap first, the skybox's last.
        assert_eq!(
            data.default_reflection,
            Some(ObjectPtr {
                guid: Some("44b272d6c5192f376997a44ae02d8475".into()),
                path_id: 8900000
            })
        );
        assert_eq!(
            data.reflection_probes,
            vec![(
                SceneObjectId {
                    object: 538947108,
                    prefab: 0
                },
                Some(ObjectPtr {
                    guid: Some("1cbc0731a65fa6ec6ae504d72ab33e05".into()),
                    path_id: 8900000
                })
            )]
        );
    }

    #[test]
    fn realtime_only_probes_have_no_baked_coefficients() {
        // Precomputed for realtime GI only: the probes have positions and cells but no baked
        // coefficients; the renderers have realtime lightmap indices and no baked ones.
        let file = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/projects/realtimegi/Assets/Scenes/Room/LightingData.asset");
        let bytes = std::fs::read(&file).unwrap();
        let data = BuiltinLightingImporter { path_id: 112000000 }
            .import(&file, &bytes, &Value::Null)
            .unwrap()
            .expect("realtimegi lighting data object 112000000 exists");
        let probes = data.probes.unwrap();
        assert_eq!((probes.positions.len(), probes.coefficients.len()), (9, 0));
        assert!(!probes.tetrahedra.is_empty());
        assert_eq!(data.renderers.len(), 7);
        assert!(
            data.renderers
                .iter()
                .all(|r| r.lightmap_index == 0xFFFF && r.lightmap_index_dynamic == 0)
        );
    }

    #[test]
    fn probes_without_coefficients_fail_without_realtime_gi() {
        // The same probes read as if the lighting data held no precomputed realtime GI: missing
        // baked coefficients are an error, as before.
        let file = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/projects/realtimegi/Assets/Scenes/Room/LightingData.asset");
        let bytes = std::fs::read(&file).unwrap();
        let serialized = crate::serialized::SerializedFile::parse(&bytes).unwrap();
        let probes = serialized.read(25800002).unwrap();
        assert!(read_light_probes(&probes, true).is_ok());
        let error = read_light_probes(&probes, false).unwrap_err().to_string();
        assert!(
            error.contains("9 light probe positions but 0 baked probes"),
            "{error}"
        );
    }

    /// tests/projects/lightprobes' Main bake (6000.0.71f1, Shadowmask): its probes' occlusion.
    #[test]
    fn a_shadowmask_bakes_probe_occlusion() {
        let file = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/projects/lightprobes/Assets/Scenes/Main/LightingData.asset");
        let bytes = std::fs::read(&file).unwrap();
        let data = BuiltinLightingImporter { path_id: 112000000 }
            .import(&file, &bytes, &Value::Null)
            .unwrap()
            .expect("lightprobes lighting data object 112000000 exists");
        let probes = data.probes.unwrap();
        assert_eq!(probes.occlusion.len(), probes.positions.len());
        // The sun (probe occlusion light 1) is baked into channel 0, the lamp (0) into 1.
        assert_eq!(
            probes.occlusion[0],
            ProbeOcclusion {
                light_index: [1, 0, -1, -1],
                occlusion: [1.0, 1.0, 0.0, 0.0],
                mask_channel: [0, 1, -1, -1],
            }
        );
    }

    #[test]
    fn missing_or_wrong_class_path_id_returns_none_while_corrupt_data_still_fails() {
        let file = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/projects/baked/Assets/Scenes/Baked/LightingData.asset");
        let bytes = std::fs::read(&file).unwrap();
        // Stale sub-asset fileID (e.g. a multi-scene bake overwritten by a single-scene bake):
        // the file only holds 112000000 and 25800002, so 112000002 resolves to None.
        let missing = BuiltinLightingImporter { path_id: 112000002 }
            .import(&file, &bytes, &Value::Null)
            .unwrap();
        assert!(missing.is_none());
        // Object 25800002 exists in the file but is a LightProbes (class 258), not a LightingDataAsset (1120).
        let wrong_class = BuiltinLightingImporter { path_id: 25800002 }
            .import(&file, &bytes, &Value::Null)
            .unwrap();
        assert!(wrong_class.is_none());
        // Truncated/corrupt serialized bytes still fail loudly.
        let corrupt = BuiltinLightingImporter { path_id: 112000000 }.import(
            &file,
            &bytes[..64],
            &Value::Null,
        );
        assert!(corrupt.is_err());
    }
}
