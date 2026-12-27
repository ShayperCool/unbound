//! Shared `.umesh` model-packing helpers used across Android, iOS, and Desktop builders.

use anyhow::Result;
use std::path::Path;
use unbound_yaml::Guid;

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
    let (docs, clip_payloads) =
        unbound_runtime::models::documents_and_clips_for_umesh(guid, unity_path, imported, db);
    if skip_if_empty_docs && docs.is_empty() {
        return Ok(None);
    }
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
    let mut mesh_payloads = Vec::with_capacity(imported.meshes.len());
    for mesh in &imported.meshes {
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
}
