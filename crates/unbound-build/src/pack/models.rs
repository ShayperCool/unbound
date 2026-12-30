//! Shared `.umesh` model-packing helpers used across Android, iOS, and Desktop builders.

use anyhow::Result;
use std::collections::{BTreeSet, HashSet};
use std::path::Path;
use unbound_yaml::{Guid, Value};

use crate::pack::mesh_strip::{REQ_COLOR, REQ_TANGENT, req_uv_bit};

/// Default root `fileID` used when an imported model produces no documents with `class_id == 1`
/// or any document at all (matches Unity's `ModelImporter` prefab root fallback).
pub(crate) const DEFAULT_MODEL_MAIN_FILE_ID: i64 = 919132149155446097;

/// Per-model `.umesh` packing policy controlling `UMB4` channel compression and conservative
/// `StripUnusedMeshComponents` channel stripping on non-readable meshes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct ModelPackOptions {
    /// `PlayerSettings.vertexChannelCompressionMask` (0 disables `UMB4` channel compression).
    pub(crate) vertex_channel_compression_mask: u32,
    /// Optional required-channel bitmask (`REQ_*`) from [`crate::pack::mesh_strip`]. When `Some`
    /// and the model has `isReadable == false`, optional channels absent from this bitmask
    /// (`Tangent`, `Color`, `UV1..UV7`) are stripped before packing.
    pub(crate) required_channels: Option<u32>,
}

#[cfg(test)]
impl ModelPackOptions {
    pub(crate) const fn lossless() -> Self {
        Self {
            vertex_channel_compression_mask: 0,
            required_channels: None,
        }
    }
}

/// Encoded `.umesh` payload alongside its resolved `main_file_id` and synthesized Unity documents.
pub(crate) struct EncodedUmesh {
    pub(crate) main_file_id: i64,
    pub(crate) bytes: Vec<u8>,
    pub(crate) docs: Vec<unbound_yaml::Document>,
}

/// Encodes an already-imported 3D model into a binary `.umesh` container (synthesized Unity
/// documents + per-mesh binary geometry payloads) for standalone disk/bundle storage.
///
/// When `skip_if_empty_docs` is true (used by iOS), returns `Ok(None)` if
/// `unbound_runtime::models::documents` yields an empty document list.
#[cfg(test)]
pub(crate) fn encode_imported_model_umesh(
    guid: Guid,
    unity_path: &str,
    imported: &unbound_assets::model::ImportedModel,
    db: &unbound_project::AssetDb,
    skip_if_empty_docs: bool,
) -> Result<Option<EncodedUmesh>> {
    encode_imported_model_umesh_with_options(
        guid,
        unity_path,
        imported,
        db,
        skip_if_empty_docs,
        false,
        ModelPackOptions::lossless(),
    )
}

/// Encodes an already-imported 3D model into a ZIP-archive-friendly `.umesh` v7 container
/// (`CHUNK_CODEC_RAW` + `UMB3`/`UMB4` + `UMC2` deferred clips with unreferenced preview clips
/// stripped) so enclosing APK ZIP DEFLATE compresses once without `DEFLATE(LZ4HC)`
/// double-compression or extra runtime decompression passes.
#[cfg(test)]
pub(crate) fn encode_imported_model_umesh_for_zip_archive(
    guid: Guid,
    unity_path: &str,
    imported: &unbound_assets::model::ImportedModel,
    db: &unbound_project::AssetDb,
    skip_if_empty_docs: bool,
) -> Result<Option<EncodedUmesh>> {
    encode_imported_model_umesh_with_options(
        guid,
        unity_path,
        imported,
        db,
        skip_if_empty_docs,
        true,
        ModelPackOptions::lossless(),
    )
}

/// Encodes an already-imported 3D model into a `.umesh` v7 container honoring
/// `VertexChannelCompressionMask`, `ModelImporter.meshCompression`, and conservative
/// `StripUnusedMeshComponents` channel stripping on non-readable (`isReadable == false`) models.
pub(crate) fn encode_imported_model_umesh_with_options(
    guid: Guid,
    unity_path: &str,
    imported: &unbound_assets::model::ImportedModel,
    db: &unbound_project::AssetDb,
    skip_if_empty_docs: bool,
    for_zip_archive: bool,
    options: ModelPackOptions,
) -> Result<Option<EncodedUmesh>> {
    encode_imported_model_umesh_with_options_and_refs(
        guid,
        unity_path,
        imported,
        db,
        skip_if_empty_docs,
        for_zip_archive,
        options,
        None,
    )
}

/// Plan for pruning unreferenced sub-meshes from a `.umesh` container based on the complete set
/// of external `fileID`s referencing the model across the build.
enum MeshPruningPlan {
    /// Keep all imported meshes and documents (e.g., model is referenced as a prefab/GameObject,
    /// via `Resources/`/`StreamingAssets/`/Addressables, by an unknown/unresolvable `fileID`, or
    /// every mesh in the model is referenced).
    KeepAll,
    /// Retain only the specified `Mesh` (`43`) and `Material` (`21`) `fileID`s and encode only
    /// `kept_mesh_indices` (in ascending dense order, remapping `m_UnboundMesh` on each retained
    /// `Mesh` document to its new dense index). Unreferenced `Mesh`, `Material`, and renderer /
    /// filter documents (`23 | 33 | 137`) are removed while keeping `GameObject`/`Transform`/
    /// `Animator`/`Avatar`/`AnimationClip` intact.
    Prune {
        kept_mesh_fids: HashSet<i64>,
        kept_material_fids: HashSet<i64>,
        kept_mesh_indices: Vec<usize>,
    },
}

/// Computes a conservative per-mesh pruning plan for `docs` and `imported.meshes` given the
/// complete set of external `fileID` references (`referenced_file_ids`).
///
/// Pruning activates only when `referenced_file_ids` is non-empty, EVERY referenced `fileID`
/// resolves to a non-stripped leaf sub-asset (`Material` 21, `Mesh` 43, `AnimationClip` 74, or
/// `Avatar` 90), and strictly fewer than `imported.meshes.len()` meshes are referenced. Any
/// reference to a `GameObject`, `Transform`, renderer/filter, `PrefabInstance` (`100100000`), or
/// unresolved `fileID` conservatively falls back to `KeepAll`.
fn plan_mesh_pruning(
    docs: &[unbound_yaml::Document],
    mesh_count: usize,
    referenced_file_ids: Option<&BTreeSet<i64>>,
) -> MeshPruningPlan {
    let Some(ref_fids) = referenced_file_ids else {
        return MeshPruningPlan::KeepAll;
    };
    if ref_fids.is_empty() || mesh_count == 0 {
        return MeshPruningPlan::KeepAll;
    }

    let mut kept_mesh_fids = HashSet::new();
    let mut kept_material_fids = HashSet::new();
    for &fid in ref_fids {
        let Some(doc) = docs.iter().find(|d| !d.stripped && d.file_id == fid) else {
            return MeshPruningPlan::KeepAll;
        };
        match doc.class_id {
            43 => {
                kept_mesh_fids.insert(fid);
            }
            21 => {
                kept_material_fids.insert(fid);
            }
            74 | 90 => {}
            _ => return MeshPruningPlan::KeepAll,
        }
    }

    if kept_mesh_fids.len() >= mesh_count {
        return MeshPruningPlan::KeepAll;
    }

    // Collect the original mesh payload indices of retained Mesh docs in deterministic doc order,
    // verifying every retained Mesh doc references a valid `m_UnboundMesh` index.
    let mut kept_mesh_indices = Vec::with_capacity(kept_mesh_fids.len());
    for doc in docs {
        if doc.stripped || doc.class_id != 43 || !kept_mesh_fids.contains(&doc.file_id) {
            continue;
        }
        let Some(mesh_idx) = doc
            .body
            .get("m_UnboundMesh")
            .and_then(Value::as_i64)
            .and_then(|v| usize::try_from(v).ok())
            .filter(|&i| i < mesh_count)
        else {
            return MeshPruningPlan::KeepAll;
        };
        if !kept_mesh_indices.contains(&mesh_idx) {
            kept_mesh_indices.push(mesh_idx);
        }
    }

    if kept_mesh_indices.len() >= mesh_count {
        return MeshPruningPlan::KeepAll;
    }

    MeshPruningPlan::Prune {
        kept_mesh_fids,
        kept_material_fids,
        kept_mesh_indices,
    }
}

/// Drops unreferenced mesh/renderer/material documents (`Material` 21 not in `kept_material_fids`,
/// `Mesh` 43 not in `kept_mesh_fids`, and `MeshRenderer` 23 / `MeshFilter` 33 /
/// `SkinnedMeshRenderer` 137), remaps `m_UnboundMesh` on retained `Mesh` documents to their new
/// dense payload indices, and prunes removed component entries from `GameObject.m_Component`.
fn prune_unreferenced_mesh_docs(
    docs: &mut Vec<unbound_yaml::Document>,
    kept_mesh_fids: &HashSet<i64>,
    kept_material_fids: &HashSet<i64>,
    kept_mesh_indices: &[usize],
) {
    let index_remap: std::collections::HashMap<usize, usize> = kept_mesh_indices
        .iter()
        .enumerate()
        .map(|(new_idx, &old_idx)| (old_idx, new_idx))
        .collect();
    let should_remove = |d: &unbound_yaml::Document| -> bool {
        if d.stripped {
            return false;
        }
        match d.class_id {
            23 | 33 | 137 => true,
            43 => !kept_mesh_fids.contains(&d.file_id),
            21 => !kept_material_fids.contains(&d.file_id),
            _ => false,
        }
    };
    let removed_ids: HashSet<i64> = docs
        .iter()
        .filter(|d| should_remove(d))
        .map(|d| d.file_id)
        .collect();
    if !removed_ids.is_empty() {
        docs.retain(|d| !should_remove(d));
    }
    for doc in docs.iter_mut() {
        if doc.stripped {
            continue;
        }
        if doc.class_id == 43
            && let Some(map) = doc.body.as_map_mut()
            && let Some(old_idx) = map
                .get("m_UnboundMesh")
                .and_then(Value::as_i64)
                .and_then(|v| usize::try_from(v).ok())
            && let Some(&new_idx) = index_remap.get(&old_idx)
        {
            map.insert("m_UnboundMesh", Value::Scalar(new_idx.to_string()));
        } else if doc.class_id == 1
            && !removed_ids.is_empty()
            && let Some(map) = doc.body.as_map_mut()
            && let Some(Value::Seq(components)) = map.get_mut("m_Component")
        {
            components.retain(|entry| {
                let comp_fid = entry
                    .get("component")
                    .and_then(|v| v.get("fileID"))
                    .and_then(Value::as_i64);
                comp_fid.is_none_or(|fid| !removed_ids.contains(&fid))
            });
        }
    }
}

/// Like [`encode_imported_model_umesh_with_options`], additionally accepting the complete set of
/// external `fileID`s referencing this model across the build. When every reference targets only
/// leaf sub-assets (`Mesh` `43`, `Material` `21`, `AnimationClip` `74`, or `Avatar` `90`) and the
/// model is not dynamically loaded, unreferenced `Mesh` binary payloads and unreferenced
/// mesh/renderer/material sub-documents are pruned while keeping referenced `Mesh`es (with
/// remapped dense `m_UnboundMesh` indices), `Material`s, `AnimationClip` (`UMC2`) payloads,
/// `Avatar`, and the bone `GameObject`/`Transform` hierarchy intact.
#[allow(clippy::too_many_arguments)]
pub(crate) fn encode_imported_model_umesh_with_options_and_refs(
    guid: Guid,
    unity_path: &str,
    imported: &unbound_assets::model::ImportedModel,
    db: &unbound_project::AssetDb,
    skip_if_empty_docs: bool,
    for_zip_archive: bool,
    options: ModelPackOptions,
    referenced_file_ids: Option<&BTreeSet<i64>>,
) -> Result<Option<EncodedUmesh>> {
    let (mut docs, clip_payloads) =
        unbound_runtime::models::documents_and_clips_for_umesh(guid, unity_path, imported, db);
    if skip_if_empty_docs && docs.is_empty() {
        return Ok(None);
    }
    let kept_mesh_indices: Option<Vec<usize>> =
        match plan_mesh_pruning(&docs, imported.meshes.len(), referenced_file_ids) {
            MeshPruningPlan::KeepAll => None,
            MeshPruningPlan::Prune {
                kept_mesh_fids,
                kept_material_fids,
                kept_mesh_indices,
            } => {
                prune_unreferenced_mesh_docs(
                    &mut docs,
                    &kept_mesh_fids,
                    &kept_material_fids,
                    &kept_mesh_indices,
                );
                Some(kept_mesh_indices)
            }
        };
    let main_file_id = docs
        .iter()
        .find(|d| d.class_id == 1)
        .or_else(|| docs.first())
        .map(|d| d.file_id)
        .unwrap_or(DEFAULT_MODEL_MAIN_FILE_ID);
    let docs_blob = unbound_scene::encode_documents(&docs);
    let strip_req = if imported.settings.is_readable {
        None
    } else {
        options.required_channels
    };
    let mesh_indices_to_pack: Vec<usize> = match kept_mesh_indices {
        Some(indices) => indices,
        None => (0..imported.meshes.len()).collect(),
    };
    let mut mesh_payloads = Vec::with_capacity(mesh_indices_to_pack.len());
    for mesh_idx in mesh_indices_to_pack {
        let mesh = &imported.meshes[mesh_idx];
        let meta_json = serde_json::to_vec(&unbound_runtime::models::mesh_meta_json(
            mesh,
            imported.settings.is_readable,
        ))?;
        let tangents: &[[f32; 4]] = match strip_req {
            Some(req) if req & REQ_TANGENT == 0 => &[],
            _ => &mesh.tangents,
        };
        let colors: &[[f32; 4]] = match strip_req {
            Some(req) if req & REQ_COLOR == 0 => &[],
            _ => &mesh.colors,
        };
        let filtered_uvs;
        let uvs: &[Vec<[f32; 2]>] = if let Some(req) = strip_req {
            let mut v: Vec<Vec<[f32; 2]>> = mesh
                .uvs
                .iter()
                .enumerate()
                .map(|(ch, ch_uvs)| {
                    if ch == 0 || (req & req_uv_bit(ch)) != 0 {
                        ch_uvs.clone()
                    } else {
                        Vec::new()
                    }
                })
                .collect();
            while v.last().is_some_and(Vec::is_empty) {
                v.pop();
            }
            filtered_uvs = v;
            &filtered_uvs
        } else {
            &mesh.uvs
        };
        let payload =
            unbound_bundle::umesh::encode_binary_mesh(&unbound_bundle::umesh::BinaryMeshInput {
                positions: &mesh.positions,
                normals: &mesh.normals,
                tangents,
                colors,
                uvs,
                submeshes: &mesh.submeshes,
                meta_json: &meta_json,
            })?;
        mesh_payloads.push(payload);
    }
    let mesh_opts = if imported.settings.is_readable {
        unbound_bundle::umesh::MeshEncodeOptions::lossless()
    } else {
        unbound_bundle::umesh::MeshEncodeOptions {
            is_readable: false,
            vertex_channel_compression_mask: options.vertex_channel_compression_mask,
            mesh_compression: imported.settings.mesh_compression,
        }
    };
    let bytes = if for_zip_archive {
        unbound_bundle::umesh::encode_for_zip_archive_with_clips_and_options(
            main_file_id,
            &docs_blob,
            &mesh_payloads,
            &clip_payloads,
            mesh_opts,
        )?
    } else {
        unbound_bundle::umesh::encode_with_clips_and_options(
            main_file_id,
            &docs_blob,
            &mesh_payloads,
            &clip_payloads,
            mesh_opts,
        )?
    };
    Ok(Some(EncodedUmesh {
        main_file_id,
        bytes,
        docs,
    }))
}

/// Deterministic `AssetDb` entry consulted when fingerprinting model-document dependencies
/// (textures, `.mat` materials, and `.mask` `AvatarMask` YAML files).
pub(crate) struct ScopedModelDbEntry<'a> {
    pub(crate) unity_path: &'a str,
    pub(crate) guid: String,
    pub(crate) mask_file: Option<&'a Path>,
}

/// Collects and deterministically sorts the `AssetDb` entries that
/// `unbound_runtime::models::documents` can consult (textures, `.mat` materials, and `.mask`
/// files). Callers supply their target's exact texture-extension predicate and hash framing so
/// platform cache fingerprints remain byte-for-byte unchanged.
pub(crate) fn collect_scoped_model_db_entries<'a>(
    db: &'a unbound_project::AssetDb,
    is_texture: impl Fn(&Path, &str) -> bool,
) -> Vec<ScopedModelDbEntry<'a>> {
    let mut entries: Vec<ScopedModelDbEntry<'a>> = db
        .iter()
        .filter(|a| !a.is_folder)
        .filter_map(|a| {
            let ext = a
                .file
                .extension()
                .and_then(|e| e.to_str())
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_default();
            let is_mask = ext == "mask";
            let is_tex_or_mat = ext == "mat" || is_texture(&a.file, &ext);
            (is_mask || is_tex_or_mat).then(|| ScopedModelDbEntry {
                unity_path: a.path.as_str(),
                guid: a.guid.to_string(),
                mask_file: is_mask.then_some(a.file.as_path()),
            })
        })
        .collect();
    entries.sort_unstable_by(|a, b| {
        a.unity_path
            .cmp(b.unity_path)
            .then_with(|| a.guid.cmp(&b.guid))
    });
    entries
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_imported_model_umesh_roundtrips_minimal_obj() {
        let obj = b"v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n";
        let mtl = unbound_compat::MtlRules::of(&unbound_compat::UnityVersion::new(6000, 0, 71));
        let imported = unbound_assets::model::import_model(
            Path::new("Assets/Tri.obj"),
            obj,
            &unbound_yaml::Value::Null,
            mtl,
        )
        .expect("import minimal obj");
        let db = unbound_project::AssetDb::default();
        let guid = Guid::parse("0123456789abcdef0123456789abcdef").unwrap();

        let encoded = encode_imported_model_umesh(guid, "Assets/Tri.obj", &imported, &db, true)
            .expect("encode umesh")
            .expect("non-empty docs");
        assert!(!encoded.docs.is_empty());
        assert_ne!(encoded.main_file_id, 0);

        assert!(unbound_bundle::umesh::is_umesh(&encoded.bytes));
        assert_eq!(
            unbound_bundle::umesh::read_main_file_id(&encoded.bytes).expect("main file id"),
            encoded.main_file_id
        );
        assert!(
            !unbound_bundle::umesh::read_docs_blob(&encoded.bytes)
                .expect("docs blob")
                .is_empty()
        );
        for i in 0..imported.meshes.len() {
            assert!(
                !unbound_bundle::umesh::read_mesh_payload(&encoded.bytes, i)
                    .expect("mesh payload")
                    .is_empty()
            );
        }

        let encoded_zip = encode_imported_model_umesh_for_zip_archive(
            guid,
            "Assets/Tri.obj",
            &imported,
            &db,
            true,
        )
        .expect("encode zip umesh")
        .expect("non-empty docs");
        assert_eq!(encoded_zip.main_file_id, encoded.main_file_id);
        assert_eq!(
            unbound_bundle::umesh::read_docs_blob(&encoded_zip.bytes).expect("zip docs blob"),
            unbound_bundle::umesh::read_docs_blob(&encoded.bytes).expect("docs blob")
        );
        for i in 0..imported.meshes.len() {
            assert_eq!(
                unbound_bundle::umesh::read_mesh_payload(&encoded_zip.bytes, i)
                    .expect("zip mesh payload"),
                unbound_bundle::umesh::read_mesh_payload(&encoded.bytes, i).expect("mesh payload")
            );
        }
    }

    #[test]
    fn encode_imported_model_umesh_v6_strips_unreferenced_previews_and_shrinks_animated_models() {
        use std::io::Write as _;
        use unbound_assets::meta::FileIdSource;
        use unbound_assets::model::{
            AdditiveReference, ClipMask, ClipSettings, FileId, ImportedModel, Key, ModelClip,
            ModelSettings, NodeCurves,
        };

        fn deflate6(bytes: &[u8]) -> Vec<u8> {
            let mut enc =
                flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::new(6));
            enc.write_all(bytes).unwrap();
            enc.finish().unwrap()
        }

        // Build a synthetic 24-bone, 60-frame Humanoid-style animated model with:
        // - Constant Position & Scale tracks on every bone (typical of Humanoid clips).
        // - Smooth animated Rotation tracks on every bone.
        // - An unreferenced `__preview__TakeMain` clip (MUST be stripped).
        // - A referenced `__preview__TakeAdditive` clip referenced by `additive_reference.clip`
        //   (MUST be kept!).
        // - Two partial-take clips sharing identical take curves (deduplicated in v6 clip_dir).
        let n_bones = 24usize;
        let n_frames = 60usize;
        let make_curves = |phase_offset: f32| -> Vec<NodeCurves> {
            (0..n_bones)
                .map(|b| {
                    let mut positions = Vec::with_capacity(n_frames);
                    let mut rotations = Vec::with_capacity(n_frames);
                    let mut scales = Vec::with_capacity(n_frames);
                    for f in 0..n_frames {
                        let t = f as f32 / 30.0;
                        positions.push(Key {
                            time: t,
                            value: [0.0, 0.1 * (b as f32 + 1.0), 0.0],
                        });
                        let angle = (t * 2.0 + b as f32 * 0.2 + phase_offset).sin() * 0.4;
                        let (s, c) = (angle * 0.5).sin_cos();
                        rotations.push(Key {
                            time: t,
                            value: [0.0, s, 0.0, c],
                        });
                        scales.push(Key {
                            time: t,
                            value: [1.0, 1.0, 1.0],
                        });
                    }
                    NodeCurves {
                        path: format!("Root/Hips/Spine/Bone_{b:02}"),
                        positions,
                        rotations,
                        scales,
                        position_slopes: Vec::new(),
                        rotation_slopes: Vec::new(),
                        scale_slopes: Vec::new(),
                    }
                })
                .collect()
        };

        let main_curves = make_curves(0.0);
        let add_curves = make_curves(1.5);

        let make_clip = |name: &str,
                         file_id: i64,
                         preview: bool,
                         curves: Vec<NodeCurves>,
                         additive_clip: Option<i64>| {
            ModelClip {
                name: name.into(),
                file_id: FileId {
                    id: file_id,
                    source: FileIdSource::Fixed,
                },
                legacy: false,
                sample_rate: 30.0,
                take_start: 0.0,
                length: (n_frames - 1) as f32 / 30.0,
                wrap_mode: 0,
                loop_time: true,
                loop_blend: false,
                cycle_offset: 0.0,
                curves,
                floats: Vec::new(),
                events: Vec::new(),
                parameters: Vec::new(),
                mask: ClipMask::None,
                additive_reference: AdditiveReference {
                    enabled: additive_clip.is_some(),
                    clip: additive_clip,
                    time: 0.0,
                },
                settings: ClipSettings::default(),
                preview,
                smooth: true,
                human_key_reduction: None,
                human_transforms: None,
                human_transform_channels: Vec::new(),
                human_parts_off: 0,
                human_clip_range: None,
            }
        };

        let unref_preview_id = 7400000i64;
        let ref_preview_id = 7400002i64;
        let idle_id = 7400004i64;
        let walk_id = 7400006i64;
        let additive_id = 7400008i64;

        let model = ImportedModel {
            name: "RiggedChar".to_string(),
            settings: ModelSettings::read(&unbound_yaml::Value::Null),
            nodes: Vec::new(),
            meshes: Vec::new(),
            materials: Vec::new(),
            clips: vec![
                make_clip(
                    "__preview__TakeMain",
                    unref_preview_id,
                    true,
                    main_curves.clone(),
                    None,
                ),
                make_clip(
                    "__preview__TakeAdditive",
                    ref_preview_id,
                    true,
                    add_curves.clone(),
                    None,
                ),
                // Two partial-take clips sharing identical full-take curves -> deduplicated.
                make_clip("Idle", idle_id, false, main_curves.clone(), None),
                make_clip("Walk", walk_id, false, main_curves, None),
                make_clip(
                    "AimAdditive",
                    additive_id,
                    false,
                    add_curves,
                    Some(ref_preview_id),
                ),
            ],
            avatar: None,
            animator: None,
            lod_group: None,
            file_order: Vec::new(),
            human_description: None,
            scale: 1.0,
            warnings: Vec::new(),
            user_properties: Vec::new(),
            animated_user_properties: Vec::new(),
            takes: Vec::new(),
            root_node_name: None,
            file_id_table: Default::default(),
            read_error: None,
        };

        let guid = Guid::parse("0123456789abcdef0123456789abcdef").unwrap();
        let db = unbound_project::AssetDb::default();

        // Baseline: eager UYB2 docs inside v5/raw container (all clips serialized as YAML maps).
        let eager_docs =
            unbound_runtime::models::documents(guid, "Assets/RiggedChar.fbx", &model, &db);
        let eager_docs_blob = unbound_scene::encode_documents(&eager_docs);
        let eager_umesh_zip =
            unbound_bundle::umesh::encode_for_zip_archive(idle_id, &eager_docs_blob, &[]).unwrap();
        let eager_deflate_len = deflate6(&eager_umesh_zip).len();

        // New v6 + UMC2 + preview-stripped containers (both ZIP-archive and disk modes).
        let v6_zip = encode_imported_model_umesh_for_zip_archive(
            guid,
            "Assets/RiggedChar.fbx",
            &model,
            &db,
            false,
        )
        .unwrap()
        .unwrap();
        let v6_disk =
            encode_imported_model_umesh(guid, "Assets/RiggedChar.fbx", &model, &db, false)
                .unwrap()
                .unwrap();
        let v6_zip_deflate_len = deflate6(&v6_zip.bytes).len();

        // 1. Preview stripping contract: unreferenced preview omitted, referenced preview kept.
        let clip_docs: Vec<&unbound_yaml::Document> =
            v6_zip.docs.iter().filter(|d| d.class_id == 74).collect();
        let kept_ids: Vec<i64> = clip_docs.iter().map(|d| d.file_id).collect();
        assert!(
            !kept_ids.contains(&unref_preview_id),
            "unreferenced __preview__ clip must be stripped"
        );
        assert_eq!(
            kept_ids,
            vec![ref_preview_id, idle_id, walk_id, additive_id],
            "referenced __preview__ clip and non-preview clips must be kept in order"
        );

        // 2. Every kept clip stub points at the exact lowercase GUID and dense clip index, and
        //    reading via `read_clip_payload_from_file` returns bit-exact `UMC1` curves.
        let tmp = std::env::temp_dir().join(format!(
            "unbound_pack_umesh_v6_anim_{}.umesh",
            std::process::id()
        ));
        std::fs::write(&tmp, &v6_zip.bytes).unwrap();
        assert_eq!(
            unbound_bundle::umesh::read_clip_count_from_file(&tmp).unwrap(),
            4
        );
        for (expected_idx, clip_doc) in clip_docs.iter().enumerate() {
            assert_eq!(
                clip_doc.body.get("m_UnboundModel").and_then(|v| v.as_str()),
                Some("0123456789abcdef0123456789abcdef"),
                "m_UnboundModel must be exact 32-char lowercase GUID"
            );
            assert_eq!(
                clip_doc.body.get("m_UnboundClip").and_then(|v| v.as_str()),
                Some(expected_idx.to_string().as_str())
            );
            let orig_clip = model
                .clips
                .iter()
                .find(|c| c.file_id.id == clip_doc.file_id)
                .unwrap();
            let expected_umc1 = unbound_runtime::models::encode_clip_curves_binary(orig_clip, None);
            assert_eq!(
                unbound_bundle::umesh::read_clip_payload_from_file(&tmp, expected_idx).unwrap(),
                expected_umc1,
                "v6 zip clip[{expected_idx}] must round-trip bit-exact UMC1"
            );
            assert_eq!(
                unbound_bundle::umesh::read_clip_payload(&v6_disk.bytes, expected_idx).unwrap(),
                expected_umc1,
                "v6 disk clip[{expected_idx}] must round-trip bit-exact UMC1"
            );
        }
        let _ = std::fs::remove_file(&tmp);

        // 3. Compression ratios: >5x raw AND >3x ZIP DEFLATE reduction vs eager UYB2.
        let raw_ratio = eager_umesh_zip.len() as f64 / v6_zip.bytes.len() as f64;
        let deflate_ratio = eager_deflate_len as f64 / v6_zip_deflate_len as f64;
        eprintln!(
            "umesh v6 animated compression: raw {} -> {} B ({raw_ratio:.2}x), ZIP-DEFLATE {} -> {} B ({deflate_ratio:.2}x), disk {} B",
            eager_umesh_zip.len(),
            v6_zip.bytes.len(),
            eager_deflate_len,
            v6_zip_deflate_len,
            v6_disk.bytes.len(),
        );
        assert!(
            raw_ratio > 5.0,
            "expected >5x raw compression (eager {} B -> v6 {} B, ratio {raw_ratio:.2}x)",
            eager_umesh_zip.len(),
            v6_zip.bytes.len()
        );
        assert!(
            deflate_ratio > 3.0,
            "expected >3x ZIP DEFLATE compression (eager {eager_deflate_len} B -> v6 {v6_zip_deflate_len} B, ratio {deflate_ratio:.2}x)"
        );
    }

    #[test]
    fn animation_only_model_strips_unreferenced_meshes_and_preserves_clips_and_hierarchy() {
        use unbound_assets::meta::FileIdSource;
        use unbound_assets::model::{
            AdditiveReference, ClipMask, ClipSettings, FileId, Key, ModelClip, NodeCurves,
        };

        // Start from a real imported OBJ mesh (gives us valid GameObject, Transform, MeshFilter,
        // MeshRenderer, and Mesh documents + binary geometry payload) and attach an AnimationClip.
        let mut obj = String::new();
        for i in 0..200 {
            let x = (i as f32) * 0.1;
            obj.push_str(&format!("v {x} 0 0\nv {x} 1 0\nv {x} 0 1\n"));
        }
        for i in 0..200 {
            let a = i * 3 + 1;
            obj.push_str(&format!("f {a} {} {}\n", a + 1, a + 2));
        }
        let mtl = unbound_compat::MtlRules::of(&unbound_compat::UnityVersion::new(6000, 0, 71));
        let mut imported = unbound_assets::model::import_model(
            Path::new("Assets/AnimOnly.obj"),
            obj.as_bytes(),
            &unbound_yaml::Value::Null,
            mtl,
        )
        .expect("import obj");
        let clip_id = 7400000i64;
        imported.clips.push(ModelClip {
            name: "Run".into(),
            file_id: FileId {
                id: clip_id,
                source: FileIdSource::Fixed,
            },
            legacy: false,
            sample_rate: 30.0,
            take_start: 0.0,
            length: 0.5,
            wrap_mode: 0,
            loop_time: true,
            loop_blend: false,
            cycle_offset: 0.0,
            curves: vec![NodeCurves {
                path: "Root".into(),
                positions: vec![
                    Key {
                        time: 0.0,
                        value: [0.0, 0.0, 0.0],
                    },
                    Key {
                        time: 0.5,
                        value: [0.0, 1.0, 0.0],
                    },
                ],
                rotations: Vec::new(),
                scales: Vec::new(),
                position_slopes: Vec::new(),
                rotation_slopes: Vec::new(),
                scale_slopes: Vec::new(),
            }],
            floats: Vec::new(),
            events: Vec::new(),
            parameters: Vec::new(),
            mask: ClipMask::None,
            additive_reference: AdditiveReference {
                enabled: false,
                clip: None,
                time: 0.0,
            },
            settings: ClipSettings::default(),
            preview: false,
            smooth: true,
            human_key_reduction: None,
            human_transforms: None,
            human_transform_channels: Vec::new(),
            human_parts_off: 0,
            human_clip_range: None,
        });

        let guid = Guid::parse("fedcba9876543210fedcba9876543210").unwrap();
        let db = unbound_project::AssetDb::default();

        // Control: no ref restriction (None) keeps full mesh payloads & Mesh docs.
        let full = encode_imported_model_umesh_with_options_and_refs(
            guid,
            "Assets/AnimOnly.obj",
            &imported,
            &db,
            false,
            true,
            ModelPackOptions::lossless(),
            None,
        )
        .unwrap()
        .unwrap();
        let mesh_file_id = full
            .docs
            .iter()
            .find(|d| d.class_id == 43)
            .expect("full model has Mesh doc")
            .file_id;
        assert!(
            unbound_bundle::umesh::read_mesh_payload(&full.bytes, 0).is_ok(),
            "full model must include mesh payload 0"
        );

        // Control: referencing both AnimationClip and Mesh keeps full mesh payloads.
        let mixed_refs = BTreeSet::from([clip_id, mesh_file_id]);
        let mixed = encode_imported_model_umesh_with_options_and_refs(
            guid,
            "Assets/AnimOnly.obj",
            &imported,
            &db,
            false,
            true,
            ModelPackOptions::lossless(),
            Some(&mixed_refs),
        )
        .unwrap()
        .unwrap();
        assert_eq!(mixed.bytes.len(), full.bytes.len());

        // Animation-only refs: strips all mesh payloads and Mesh/MeshFilter/MeshRenderer docs,
        // keeps AnimationClip doc + UMC2 clip payload + GameObject/Transform hierarchy.
        let anim_only_refs = BTreeSet::from([clip_id]);
        let stripped = encode_imported_model_umesh_with_options_and_refs(
            guid,
            "Assets/AnimOnly.obj",
            &imported,
            &db,
            false,
            true,
            ModelPackOptions::lossless(),
            Some(&anim_only_refs),
        )
        .unwrap()
        .unwrap();
        assert!(
            stripped.bytes.len() < full.bytes.len() / 2,
            "expected >50% reduction when stripping unreferenced mesh payloads: {} vs {}",
            stripped.bytes.len(),
            full.bytes.len()
        );
        assert!(
            unbound_bundle::umesh::read_mesh_payload(&stripped.bytes, 0).is_err(),
            "stripped animation-only model must have 0 mesh payloads"
        );
        assert!(
            stripped
                .docs
                .iter()
                .all(|d| !matches!(d.class_id, 21 | 23 | 33 | 43 | 137)),
            "Mesh/MeshFilter/MeshRenderer/Material docs must be pruned"
        );
        assert!(
            stripped
                .docs
                .iter()
                .any(|d| d.class_id == 74 && d.file_id == clip_id),
            "AnimationClip doc must be preserved"
        );
        assert!(
            stripped.docs.iter().any(|d| d.class_id == 1),
            "GameObject hierarchy must remain intact for Avatar/Transform lookup"
        );
        assert_eq!(
            unbound_bundle::umesh::read_clip_payload(&stripped.bytes, 0).unwrap(),
            unbound_bundle::umesh::read_clip_payload(&full.bytes, 0).unwrap(),
            "AnimationClip binary curves must remain bit-identical"
        );
    }

    #[test]
    fn multi_mesh_model_prunes_unreferenced_submeshes_and_preserves_controls() {
        // Multi-group OBJ producing 3 distinct Mesh sub-assets (ShardA, ShardB, ShardC).
        let mut obj = String::new();
        let mut v_base = 1usize;
        for (idx, name) in ["ShardA", "ShardB", "ShardC"].iter().enumerate() {
            obj.push_str(&format!("g {name}\n"));
            let tris = 120usize;
            for t in 0..tris {
                let x = (idx as f32) * 10.0 + (t as f32) * 0.05;
                obj.push_str(&format!("v {x} 0 0\nv {x} 1 0\nv {x} 0 1\n"));
            }
            for t in 0..tris {
                let a = v_base + t * 3;
                obj.push_str(&format!("f {a} {} {}\n", a + 1, a + 2));
            }
            v_base += tris * 3;
        }
        let mtl = unbound_compat::MtlRules::of(&unbound_compat::UnityVersion::new(6000, 0, 71));
        let imported = unbound_assets::model::import_model(
            Path::new("Assets/MultiShard.obj"),
            obj.as_bytes(),
            &unbound_yaml::Value::Null,
            mtl,
        )
        .expect("import multi-mesh obj");
        assert_eq!(imported.meshes.len(), 3, "expected 3 distinct sub-meshes");

        let guid = Guid::parse("11223344556677889900aabbccddeeff").unwrap();
        let db = unbound_project::AssetDb::default();

        let full = encode_imported_model_umesh_with_options_and_refs(
            guid,
            "Assets/MultiShard.obj",
            &imported,
            &db,
            false,
            true,
            ModelPackOptions::lossless(),
            None,
        )
        .unwrap()
        .unwrap();
        let mesh_fids: Vec<(i64, usize)> = full
            .docs
            .iter()
            .filter(|d| d.class_id == 43)
            .map(|d| {
                let idx = d.body.get("m_UnboundMesh").and_then(Value::as_i64).unwrap() as usize;
                (d.file_id, idx)
            })
            .collect();
        assert_eq!(mesh_fids.len(), 3);

        // Positive case: reference ONLY the middle sub-mesh (index 1).
        let (mid_fid, mid_orig_idx) = mesh_fids[1];
        let only_mid = BTreeSet::from([mid_fid]);
        let pruned = encode_imported_model_umesh_with_options_and_refs(
            guid,
            "Assets/MultiShard.obj",
            &imported,
            &db,
            false,
            true,
            ModelPackOptions::lossless(),
            Some(&only_mid),
        )
        .unwrap()
        .unwrap();
        assert!(
            pruned.bytes.len() < (full.bytes.len() * 2) / 3,
            "pruning 2 of 3 equal sub-meshes must cut size by >33% ({} vs {})",
            pruned.bytes.len(),
            full.bytes.len()
        );
        let pruned_mesh_docs: Vec<&unbound_yaml::Document> =
            pruned.docs.iter().filter(|d| d.class_id == 43).collect();
        assert_eq!(pruned_mesh_docs.len(), 1);
        assert_eq!(pruned_mesh_docs[0].file_id, mid_fid);
        assert_eq!(
            pruned_mesh_docs[0]
                .body
                .get("m_UnboundMesh")
                .and_then(Value::as_i64),
            Some(0),
            "retained Mesh doc must remap m_UnboundMesh to dense index 0"
        );
        assert_eq!(
            unbound_bundle::umesh::read_mesh_payload(&pruned.bytes, 0).unwrap(),
            unbound_bundle::umesh::read_mesh_payload(&full.bytes, mid_orig_idx).unwrap(),
            "retained sub-mesh payload must match original sub-mesh bit-for-bit"
        );
        assert!(
            unbound_bundle::umesh::read_mesh_payload(&pruned.bytes, 1).is_err(),
            "unreferenced sub-meshes must be omitted from mesh payload table"
        );

        // Negative control 1: PrefabInstance source ref (`100100000`, absent from docs) keeps all.
        let prefab_ref = BTreeSet::from([100100000i64, mid_fid]);
        let kept_prefab = encode_imported_model_umesh_with_options_and_refs(
            guid,
            "Assets/MultiShard.obj",
            &imported,
            &db,
            false,
            true,
            ModelPackOptions::lossless(),
            Some(&prefab_ref),
        )
        .unwrap()
        .unwrap();
        assert_eq!(kept_prefab.bytes.len(), full.bytes.len());

        // Negative control 2: GameObject ref keeps all sub-meshes (prefab/hierarchy usage).
        let go_fid = full.docs.iter().find(|d| d.class_id == 1).unwrap().file_id;
        let go_ref = BTreeSet::from([go_fid]);
        let kept_go = encode_imported_model_umesh_with_options_and_refs(
            guid,
            "Assets/MultiShard.obj",
            &imported,
            &db,
            false,
            true,
            ModelPackOptions::lossless(),
            Some(&go_ref),
        )
        .unwrap()
        .unwrap();
        assert_eq!(kept_go.bytes.len(), full.bytes.len());

        // Negative control 3: referencing all 3 sub-meshes keeps full container unchanged.
        let all_mesh_refs: BTreeSet<i64> = mesh_fids.iter().map(|&(fid, _)| fid).collect();
        let kept_all = encode_imported_model_umesh_with_options_and_refs(
            guid,
            "Assets/MultiShard.obj",
            &imported,
            &db,
            false,
            true,
            ModelPackOptions::lossless(),
            Some(&all_mesh_refs),
        )
        .unwrap()
        .unwrap();
        assert_eq!(kept_all.bytes.len(), full.bytes.len());
    }
}
