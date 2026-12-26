//! Shared `.umesh` model-packing helpers used across Android, iOS, and Desktop builders.

use anyhow::Result;
use std::path::Path;
use unbound_yaml::Guid;

/// Default root `fileID` used when an imported model produces no documents with `class_id == 1`
/// or any document at all (matches Unity's `ModelImporter` prefab root fallback).
pub(crate) const DEFAULT_MODEL_MAIN_FILE_ID: i64 = 919132149155446097;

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
pub(crate) fn encode_imported_model_umesh(
    guid: Guid,
    unity_path: &str,
    imported: &unbound_assets::model::ImportedModel,
    db: &unbound_project::AssetDb,
    skip_if_empty_docs: bool,
) -> Result<Option<EncodedUmesh>> {
    encode_imported_model_umesh_with_mode(guid, unity_path, imported, db, skip_if_empty_docs, false)
}

/// Encodes an already-imported 3D model into a ZIP-archive-friendly `.umesh` v5 container
/// (`CHUNK_CODEC_RAW` + lossless `UMB3`) so enclosing APK ZIP DEFLATE compresses once without
/// `DEFLATE(LZ4HC)` double-compression or extra runtime decompression passes.
#[allow(dead_code)] // Called by Android APK packaging (`build_android.rs`).
pub(crate) fn encode_imported_model_umesh_for_zip_archive(
    guid: Guid,
    unity_path: &str,
    imported: &unbound_assets::model::ImportedModel,
    db: &unbound_project::AssetDb,
    skip_if_empty_docs: bool,
) -> Result<Option<EncodedUmesh>> {
    encode_imported_model_umesh_with_mode(guid, unity_path, imported, db, skip_if_empty_docs, true)
}

fn encode_imported_model_umesh_with_mode(
    guid: Guid,
    unity_path: &str,
    imported: &unbound_assets::model::ImportedModel,
    db: &unbound_project::AssetDb,
    skip_if_empty_docs: bool,
    for_zip_archive: bool,
) -> Result<Option<EncodedUmesh>> {
    let docs = unbound_runtime::models::documents(guid, unity_path, imported, db);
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
    let mut mesh_payloads = Vec::with_capacity(imported.meshes.len());
    for mesh in &imported.meshes {
        let meta_json = serde_json::to_vec(&unbound_runtime::models::mesh_meta_json(
            mesh,
            imported.settings.is_readable,
        ))?;
        let payload =
            unbound_bundle::umesh::encode_binary_mesh(&unbound_bundle::umesh::BinaryMeshInput {
                positions: &mesh.positions,
                normals: &mesh.normals,
                tangents: &mesh.tangents,
                colors: &mesh.colors,
                uvs: &mesh.uvs,
                submeshes: &mesh.submeshes,
                meta_json: &meta_json,
            })?;
        mesh_payloads.push(payload);
    }
    let bytes = if for_zip_archive {
        unbound_bundle::umesh::encode_for_zip_archive(main_file_id, &docs_blob, &mesh_payloads)?
    } else {
        unbound_bundle::umesh::encode(main_file_id, &docs_blob, &mesh_payloads)?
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
}
