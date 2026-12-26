//! Shared YAML / `.udoc` document loading, scanning, and prefab metadata helpers.

use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use unbound_yaml::Guid;

/// Builds a `DocumentLoader` backed by `by_guid` with a `.umesh` binary-document synthesizer so
/// scenes and prefab variants referencing already-baked `.umesh` models flatten identically to raw
/// models.
pub(crate) fn build_umesh_document_loader(
    by_guid: Arc<HashMap<Guid, PathBuf>>,
) -> unbound_scene::DocumentLoader<impl Fn(Guid) -> Option<PathBuf> + Send + Sync> {
    unbound_scene::DocumentLoader::new(move |g: Guid| by_guid.get(&g).cloned()).with_synthesizer(
        Box::new(|_g: Guid, file: &Path| {
            if !file
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("umesh"))
            {
                return None;
            }
            Some(
                unbound_bundle::umesh::read_docs_blob_from_file(file)
                    .and_then(|blob| unbound_scene::decode_documents(&blob)),
            )
        }),
    )
}

/// Outcome of loading a Unity YAML scene, prefab, or asset through [`DocumentLoader`] with raw
/// `read_documents` fallback.
pub(crate) enum DocumentLoadOutcome {
    /// Non-empty documents loaded; `deps_tracked` is true when dependency tracking succeeded and
    /// the result may be stored in the `.udoc` cache.
    Loaded {
        docs: Vec<unbound_yaml::Document>,
        dep_guids: Vec<Guid>,
        deps_tracked: bool,
    },
    /// `loader.load_with_deps` succeeded with no documents and raw `read_documents` also yielded
    /// nothing (cacheable as an empty-skip entry when supported by the target).
    EmptyTracked { dep_guids: Vec<Guid> },
    /// Could not be loaded as Unity documents.
    Unavailable,
}

/// Loads `src` via `loader.load_with_deps`, falling back to `unbound_scene::read_documents` if the
/// flattener returns an empty set or an error.
pub(crate) fn load_documents_with_fallback<F>(
    loader: &unbound_scene::DocumentLoader<F>,
    src: &Path,
) -> DocumentLoadOutcome
where
    F: Fn(Guid) -> Option<PathBuf> + Send + Sync,
{
    match loader.load_with_deps(src) {
        Ok((docs, dep_guids)) if !docs.is_empty() => DocumentLoadOutcome::Loaded {
            docs,
            dep_guids,
            deps_tracked: true,
        },
        Ok((_, dep_guids)) => match unbound_scene::read_documents(src) {
            Ok(docs) if !docs.is_empty() => DocumentLoadOutcome::Loaded {
                docs,
                dep_guids,
                deps_tracked: true,
            },
            _ => DocumentLoadOutcome::EmptyTracked { dep_guids },
        },
        Err(_) => match unbound_scene::read_documents(src) {
            Ok(docs) if !docs.is_empty() => DocumentLoadOutcome::Loaded {
                docs,
                dep_guids: Vec::new(),
                deps_tracked: false,
            },
            _ => DocumentLoadOutcome::Unavailable,
        },
    }
}

/// Returns true when `docs` contains a `LightingDataAsset` (class 1120) or `LightProbes` (class
/// 258), which standalone targets keep accessible for the native `lighting-data` RPC parser.
pub(crate) fn is_lighting_or_probes_doc(docs: &[unbound_yaml::Document]) -> bool {
    docs.iter().any(|d| {
        d.class_id == unbound_bundle::lighting::LIGHTING_DATA_ASSET_CLASS_ID
            || d.class_id == unbound_bundle::lighting::LIGHT_PROBES_CLASS_ID
    })
}

/// Extracts `(root_file_id, custom_root_name)` for a prefab document list, omitting `root_name`
/// when it is empty or matches the prefab asset's file stem.
pub(crate) fn extract_prefab_root_info(
    unity_path: &str,
    docs: &[unbound_yaml::Document],
) -> (i64, Option<String>) {
    if let Some((fid, root_name)) = unbound_scene::prefab_root_game_object(docs) {
        let stem = Path::new(unity_path)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("");
        let custom_name =
            (!root_name.is_empty() && root_name != stem).then(|| root_name.to_string());
        (fid, custom_name)
    } else {
        (0, None)
    }
}

/// Streams Unity YAML document headers (`--- !u!<class> &<id>`) from `path` to determine its main
/// object's fileID without loading the full file into memory. Returns `0` for binary serialized
/// files, skips `stripped` headers, and prefers the first conventional main-object ID
/// (`class * 100000`, e.g. `2100000` for a Material preceded by an embedded `AssetVersion`
/// MonoBehaviour or `9100000` for an AnimatorController preceded by sub-objects) before falling
/// back to the first non-stripped `--- !u!` header.
pub(crate) fn read_yaml_first_file_id(path: &Path) -> i64 {
    use std::io::BufRead;
    let Ok(file) = fs::File::open(path) else {
        return 0;
    };
    let file_size = file.metadata().map(|m| m.len()).unwrap_or(0);
    let mut reader = std::io::BufReader::new(file);
    let Ok(head) = reader.fill_buf() else {
        return 0;
    };
    if head.is_empty() || unbound_bundle::serialized::looks_like_binary_header(head, file_size) {
        return 0;
    }

    let mut line_buf = Vec::new();
    let mut first_fallback: Option<i64> = None;
    loop {
        line_buf.clear();
        match reader.read_until(b'\n', &mut line_buf) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        if !line_buf.starts_with(b"--- !u!") {
            continue;
        }
        let Ok(header) = std::str::from_utf8(&line_buf[7..]) else {
            continue;
        };
        let mut parts = header.split_whitespace();
        let Some(class_str) = parts.next() else {
            continue;
        };
        let Some(id_tok) = parts.next() else {
            continue;
        };
        if parts.any(|tok| tok == "stripped") {
            continue;
        }
        let Ok(class_id) = class_str.parse::<i64>() else {
            continue;
        };
        let Some(id) = id_tok.strip_prefix('&').and_then(|s| s.parse::<i64>().ok()) else {
            continue;
        };
        if id == class_id.saturating_mul(100_000) {
            return id;
        }
        first_fallback.get_or_insert(id);
    }
    first_fallback.unwrap_or(0)
}

/// Scans a Unity YAML document for 32-hex `guid: <hex>` asset references.
pub(crate) fn scan_yaml_guid_references(text: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i + 37 <= bytes.len() {
        if &bytes[i..i + 5] == b"guid:" {
            let mut j = i + 5;
            while j < bytes.len() && bytes[j] == b' ' {
                j += 1;
            }
            if j + 32 <= bytes.len()
                && bytes[j..j + 32].iter().all(|b| b.is_ascii_hexdigit())
                && (j + 32 == bytes.len() || !bytes[j + 32].is_ascii_hexdigit())
            {
                if let Ok(s) = std::str::from_utf8(&bytes[j..j + 32]) {
                    out.insert(s.to_ascii_lowercase());
                }
                i = j + 32;
                continue;
            }
        }
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_lighting_or_probes_doc_detects_both_classes() {
        let lighting_doc = unbound_yaml::Document {
            class_id: unbound_bundle::lighting::LIGHTING_DATA_ASSET_CLASS_ID,
            file_id: 112000000,
            stripped: false,
            type_name: "LightingDataAsset".to_string(),
            body: unbound_yaml::Value::Null,
        };
        let probes_doc = unbound_yaml::Document {
            class_id: unbound_bundle::lighting::LIGHT_PROBES_CLASS_ID,
            file_id: 258000000,
            stripped: false,
            type_name: "LightProbes".to_string(),
            body: unbound_yaml::Value::Null,
        };
        let regular_doc = unbound_yaml::Document {
            class_id: 21,
            file_id: 2100000,
            stripped: false,
            type_name: "Material".to_string(),
            body: unbound_yaml::Value::Null,
        };
        assert!(is_lighting_or_probes_doc(&[lighting_doc]));
        assert!(is_lighting_or_probes_doc(&[probes_doc]));
        assert!(!is_lighting_or_probes_doc(&[regular_doc]));
    }

    #[test]
    fn read_yaml_first_file_id_parses_header() {
        let dir = std::env::temp_dir().join(format!(
            "unbound_pack_docs_test_{}",
            crate::incremental::unique_tmp_suffix()
        ));
        fs::create_dir_all(&dir).unwrap();
        let mat = dir.join("Test.mat");
        fs::write(
            &mat,
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!21 &2100000\nMaterial:\n",
        )
        .unwrap();
        assert_eq!(read_yaml_first_file_id(&mat), 2100000);

        // URP materials often store an embedded `AssetVersion` MonoBehaviour (`!u!114 &<negative>`)
        // before the main Material document (`!u!21 &2100000`). The conventional main-object fileID
        // must take precedence over the leading sub-object.
        let urp_mat = dir.join("UrpMat.mat");
        fs::write(
            &urp_mat,
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!114 &-5053571868404196523\nMonoBehaviour:\n  version: 8\n--- !u!21 &2100000\nMaterial:\n",
        )
        .unwrap();
        assert_eq!(read_yaml_first_file_id(&urp_mat), 2100000);

        // Large YAML asset: sub-objects exceeding 8 KiB before the conventional main object
        // (`!u!91 &9100000` AnimatorController) must still resolve to `9100000`.
        let large_ctrl = dir.join("Large.controller");
        let padding = "  m_Name: state_padding_line_for_streaming_scan\n".repeat(300);
        fs::write(
            &large_ctrl,
            format!(
                "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1102 &110200001\nAnimatorState:\n{padding}--- !u!91 &9100000\nAnimatorController:\n"
            ),
        )
        .unwrap();
        assert_eq!(read_yaml_first_file_id(&large_ctrl), 9100000);

        // Stripped headers must be skipped both for conventional main-object matching and fallback.
        let stripped = dir.join("Stripped.asset");
        fs::write(
            &stripped,
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!21 &2100000 stripped\nMaterial:\n--- !u!114 &-1 stripped\nMonoBehaviour:\n--- !u!114 &-99\nMonoBehaviour:\n",
        )
        .unwrap();
        assert_eq!(read_yaml_first_file_id(&stripped), -99);

        // Control: when no document has a conventional `class * 100000` ID, fall back to the first.
        let custom = dir.join("Custom.asset");
        fs::write(
            &custom,
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!114 &-42\nMonoBehaviour:\n",
        )
        .unwrap();
        assert_eq!(read_yaml_first_file_id(&custom), -42);

        // Control: binary serialized files return 0 without scanning as YAML, even when the payload
        // after `data_offset` contains a decoy YAML document header.
        let binary = dir.join("Binary.asset");
        let decoy = b"\n--- !u!21 &2100000\nMaterial:\n";
        let total_len = 48 + decoy.len();
        let mut bin_bytes = vec![0u8; total_len];
        // SerializedFile v22 big-endian header: version=22 at bytes 8..12,
        // 64-bit file_size at 24..32, 64-bit data_offset=48 at 32..40.
        bin_bytes[8..12].copy_from_slice(&22u32.to_be_bytes());
        bin_bytes[24..32].copy_from_slice(&(total_len as u64).to_be_bytes());
        bin_bytes[32..40].copy_from_slice(&48u64.to_be_bytes());
        bin_bytes[48..].copy_from_slice(decoy);
        assert!(unbound_bundle::serialized::looks_like_binary_header(
            &bin_bytes[..64.min(bin_bytes.len())],
            bin_bytes.len() as u64,
        ));
        fs::write(&binary, &bin_bytes).unwrap();
        assert_eq!(read_yaml_first_file_id(&binary), 0);

        let _ = fs::remove_dir_all(&dir);
    }
}
