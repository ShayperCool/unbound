//! Shared build-time Editor `OnValidate()` document validation and surgical YAML field patching
//! for standalone/mobile player builders (Android, iOS, Desktop).
//!
//! Matches Unity 6000.0.71f1 `BuildPipeline.BuildPlayer`: scenes, prefabs, and `ScriptableObject`
//! assets are loaded in the Editor domain so `OnValidate()` populates or updates serialized fields
//! before binary `.udoc` packing, while standalone players never invoke `OnValidate()` at runtime.

use crate::build_callbacks::{prepare_editor_domain_for_validation, read_cli_strings_heap};
use crate::execute_method::RuntimeHandle;
use crate::incremental::unique_tmp_suffix;
use crate::pack::{is_editor_path, is_excluded_player_assembly};
use anyhow::{Context, Result};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{BTreeSet, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use unbound_project::Project;
use unbound_yaml::{Document, Value};
use walkdir::WalkDir;

const ON_VALIDATE_NEEDLE: &[u8] = b"OnValidate";
const ON_BEFORE_SERIALIZE_NEEDLE: &[u8] = b"OnBeforeSerialize";
const SERIALIZATION_CALLBACK_NEEDLE: &[u8] = b"ISerializationCallbackReceiver";

#[derive(Clone, Copy)]
enum FingerprintFileKind {
    Cs,
    Dll,
    BuildConfig,
}

/// Returns a deterministic content-addressed fingerprint over runtime scripts, plugins, and
/// compilation config files (`.asmdef`, `.asmref`, `.rsp`, `ProjectSettings.asset`) when any
/// non-Editor `.cs` source or runtime `.dll` plugin in the project or its packages declares or
/// references `OnValidate`; returns `None` when no runtime script mentions `OnValidate`.
///
/// Builders fold this fingerprint into `.udoc` cache keys so editing an `OnValidate()` script (or
/// any runtime helper or scripting define it depends on) invalidates cached `.udoc` files while
/// warm rebuilds hit cache without booting CoreCLR.
pub(crate) fn compute_on_validate_scripts_fingerprint(
    project: &Project,
    platform: &str,
) -> Option<String> {
    let mut candidates: Vec<(String, PathBuf, FingerprintFileKind)> = Vec::new();
    let mut collect_root = |label: &str, root: &Path| {
        if !root.is_dir() {
            return;
        }
        for entry in WalkDir::new(root)
            .follow_links(true)
            .into_iter()
            .filter_entry(|e| {
                if e.depth() == 0 {
                    return true;
                }
                let Some(name) = e.file_name().to_str() else {
                    return true;
                };
                !unbound_project::assetdb::is_hidden(name)
            })
            .filter_map(|e| e.ok())
        {
            if !entry.file_type().is_file() {
                continue;
            }
            let path = entry.path();
            let Ok(rel) = path.strip_prefix(root) else {
                continue;
            };
            if is_editor_path(rel) {
                continue;
            }
            let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
                continue;
            };
            let kind = if ext.eq_ignore_ascii_case("cs") {
                FingerprintFileKind::Cs
            } else if ext.eq_ignore_ascii_case("dll") {
                let fname = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                if is_excluded_player_assembly(fname) {
                    continue;
                }
                FingerprintFileKind::Dll
            } else if ext.eq_ignore_ascii_case("asmdef")
                || ext.eq_ignore_ascii_case("asmref")
                || ext.eq_ignore_ascii_case("rsp")
            {
                FingerprintFileKind::BuildConfig
            } else {
                continue;
            };
            let key = format!("{label}/{}", rel.to_string_lossy().replace('\\', "/"));
            candidates.push((key, path.to_path_buf(), kind));
        }
    };

    collect_root("Assets", &project.assets);
    let mut pkgs: Vec<_> = project.packages.iter().collect();
    pkgs.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.root.cmp(&b.root)));
    for pkg in pkgs {
        let label = format!("Packages/{}", pkg.name);
        collect_root(&label, &pkg.root);
    }

    if candidates.is_empty() {
        return None;
    }
    candidates.sort_by(|a, b| a.0.cmp(&b.0));
    candidates.dedup_by(|a, b| a.0 == b.0);

    let scanned: Vec<(String, String, bool)> = candidates
        .into_par_iter()
        .filter_map(|(key, path, kind)| match kind {
            FingerprintFileKind::Cs => {
                let bytes = fs::read(&path).ok()?;
                let mentions = cs_bytes_mention_on_validate(&path, &bytes);
                let hash = blake3::hash(&bytes).to_hex().to_string();
                Some((key, hash, mentions))
            }
            FingerprintFileKind::Dll => {
                let mentions = read_cli_strings_heap(&path).is_some_and(|heap| {
                    heap.split(|&b| b == 0).any(|tok| {
                        tok == ON_VALIDATE_NEEDLE
                            || tok == ON_BEFORE_SERIALIZE_NEEDLE
                            || tok == SERIALIZATION_CALLBACK_NEEDLE
                    })
                });
                let hash = crate::incremental::blake3_file_hex(&path).ok()?;
                Some((key, hash, mentions))
            }
            FingerprintFileKind::BuildConfig => {
                let hash = crate::incremental::blake3_file_hex(&path).ok()?;
                Some((key, hash, false))
            }
        })
        .collect();

    if !scanned.iter().any(|(_, _, mentions)| *mentions) {
        return None;
    }

    let mut hasher = blake3::Hasher::new();
    hasher.update(b"unbound-on-validate-scripts-v3\0");
    hasher.update(project.version.to_string().as_bytes());
    hasher.update(b"\0");
    hasher.update(platform.as_bytes());
    hasher.update(b"\0");
    let project_settings = project.root.join("ProjectSettings/ProjectSettings.asset");
    if let Ok(settings_hash) = crate::incremental::blake3_file_hex(&project_settings) {
        hasher.update(settings_hash.as_bytes());
    }
    hasher.update(b"\0");
    for (key, hash, _) in &scanned {
        hasher.update(key.as_bytes());
        hasher.update(b"\0");
        hasher.update(hash.as_bytes());
        hasher.update(b"\n");
    }
    Some(hasher.finalize().to_hex().to_string())
}

fn cs_bytes_mention_on_validate(path: &Path, bytes: &[u8]) -> bool {
    if bytes.starts_with(&[0xFF, 0xFE]) || bytes.starts_with(&[0xFE, 0xFF]) {
        return unbound_project::script_class::read_source_text(path).is_some_and(|text| {
            text.contains("OnValidate")
                || text.contains("OnBeforeSerialize")
                || text.contains("ISerializationCallbackReceiver")
        });
    }
    contains_ascii_subslice(bytes, ON_VALIDATE_NEEDLE)
        || contains_ascii_subslice(bytes, ON_BEFORE_SERIALIZE_NEEDLE)
        || contains_ascii_subslice(bytes, SERIALIZATION_CALLBACK_NEEDLE)
}

fn contains_ascii_subslice(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() {
        return true;
    }
    if haystack.len() < needle.len() {
        return false;
    }
    let first = needle[0];
    let mut i = 0;
    let limit = haystack.len() - needle.len();
    while i <= limit {
        if haystack[i] == first && &haystack[i..i + needle.len()] == needle {
            return true;
        }
        i += 1;
    }
    false
}

/// Extracts all unique `(guid_lower, file_id)` `m_Script` references from non-stripped
/// `MonoBehaviour` / `ScriptableObject` (`class_id == 114`) documents.
pub(crate) fn collect_doc_script_refs(docs: &[Document]) -> Vec<(String, i64)> {
    let mut refs: BTreeSet<(String, i64)> = BTreeSet::new();
    for doc in docs {
        if doc.stripped || doc.class_id != 114 {
            continue;
        }
        let Some(script_map) = doc.body.get("m_Script").and_then(Value::as_map) else {
            continue;
        };
        let Some(guid) = script_map.get("guid").and_then(Value::as_str) else {
            continue;
        };
        if guid.is_empty() {
            continue;
        }
        let Some(file_id) = script_map.get("fileID").and_then(Value::as_i64) else {
            continue;
        };
        refs.insert((guid.to_ascii_lowercase(), file_id));
    }
    refs.into_iter().collect()
}

/// Applies minimal per-object YAML field patches returned by `BuildDocumentValidator` onto
/// flattened `Document` bodies, leaving all untouched keys and documents intact.
pub(crate) fn apply_validated_field_patches(
    docs: &mut [Document],
    patches: &[(i64, String)],
) -> Result<usize> {
    unbound_yaml::apply_field_patches(docs, patches)
}

/// One cache-missed flattened document eligible for Editor `OnValidate()` baking before `.udoc`
/// encoding.
pub(crate) struct ValidationCandidate<'a> {
    pub kind: &'a str,
    pub guid: String,
    pub unity_path: String,
    pub docs: &'a mut Vec<Document>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ScriptRefDto {
    guid: String,
    file_id: i64,
}

/// Extracts `(replay_script_refs, has_absent_nested_or_array)` for non-stripped `class_id == 114`
/// documents carrying `m_UnboundModificationLayers.replay` layers that may need Editor-domain
/// prefab modification replay before standalone `.udoc` packing.
pub(crate) fn collect_replay_doc_info(docs: &[Document]) -> (Vec<(String, i64)>, bool) {
    let mut replay_refs: BTreeSet<(String, i64)> = BTreeSet::new();
    let mut has_absent_nested_or_array = false;
    for doc in docs {
        if doc.stripped || doc.class_id != 114 {
            continue;
        }
        let Some(mod_layers) = doc
            .body
            .get(unbound_scene::MODIFICATION_LAYERS)
            .and_then(Value::as_map)
        else {
            continue;
        };
        let Some(replay) = mod_layers.get("replay").and_then(Value::as_seq) else {
            continue;
        };
        if replay.is_empty() {
            continue;
        }
        if let Some(script_map) = doc.body.get("m_Script").and_then(Value::as_map)
            && let Some(guid) = script_map.get("guid").and_then(Value::as_str)
            && !guid.is_empty()
            && let Some(file_id) = script_map.get("fileID").and_then(Value::as_i64)
        {
            replay_refs.insert((guid.to_ascii_lowercase(), file_id));
        }
        if !has_absent_nested_or_array {
            let base_map = mod_layers.get("base").and_then(Value::as_map);
            'layers: for layer in replay {
                let Some(ops) = layer.as_seq() else {
                    continue;
                };
                for op in ops {
                    let Some(pair) = op.as_seq() else {
                        continue;
                    };
                    let Some(path) = pair.first().and_then(Value::as_str) else {
                        continue;
                    };
                    if path.find('.').is_none_or(|d| d == 0) {
                        continue;
                    }
                    if is_path_parent_absent(base_map, path) {
                        has_absent_nested_or_array = true;
                        break 'layers;
                    }
                }
            }
        }
    }
    (
        replay_refs.into_iter().collect(),
        has_absent_nested_or_array,
    )
}

fn is_path_parent_absent(base_map: Option<&unbound_yaml::Map>, path: &str) -> bool {
    let Some(base_map) = base_map else {
        return true;
    };
    if path.starts_with("managedReferences[") {
        return base_map.get("references").is_none();
    }
    let parts: Vec<&str> = path.split('.').collect();
    if parts.len() < 2 {
        return false;
    }
    let mut cur_map = Some(base_map);
    let mut cur_val: Option<&Value> = None;
    let mut i = 0;
    while i < parts.len() {
        let part = parts[i];
        if part == "Array" {
            let Some(&next) = parts.get(i + 1) else {
                return false;
            };
            if next == "size" {
                return cur_val.is_none_or(|v| matches!(v, Value::Null));
            }
            if let Some(rest) = next.strip_prefix("data[").and_then(|s| s.strip_suffix(']'))
                && let Ok(idx) = rest.parse::<usize>()
            {
                let Some(val) = cur_val else {
                    return true;
                };
                if matches!(val, Value::Null) {
                    return true;
                }
                if i + 2 >= parts.len() {
                    return false;
                }
                if let Some(seq) = val.as_seq() {
                    let Some(elem) = seq.get(idx) else {
                        return true;
                    };
                    cur_val = Some(elem);
                    cur_map = elem.as_map();
                    i += 2;
                    continue;
                }
                return false;
            }
            return false;
        }
        let is_leaf = i + 1 >= parts.len();
        if is_leaf {
            return cur_map.is_none();
        }
        let Some(map) = cur_map else {
            return true;
        };
        let Some(next_val) = map.get(part) else {
            return true;
        };
        if matches!(next_val, Value::Null) {
            return true;
        }
        cur_val = Some(next_val);
        cur_map = next_val.as_map();
        i += 1;
    }
    false
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FilterOnValidateScriptsResponse {
    #[serde(default)]
    matching: Vec<ScriptRefDto>,
    #[serde(default)]
    matching_replay: Vec<ScriptRefDto>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ValidateDocItemDto {
    id: String,
    kind: String,
    guid: String,
    path: String,
    uyb2_path: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ValidatedObjectPatchDto {
    file_id: i64,
    fields_yaml: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ValidateDocResultDto {
    id: String,
    #[serde(default)]
    patches: Vec<ValidatedObjectPatchDto>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ValidateDocumentsResponse {
    #[serde(default)]
    results: Vec<ValidateDocResultDto>,
}

/// Runs Editor-domain `OnValidate()` on the subset of cache-missed `candidates` whose scripts
/// declare or inherit `OnValidate()`, patching each candidate's `docs` in place before `.udoc`
/// encoding.
///
/// Lazy & zero-cost when unnecessary: returns immediately without booting CoreCLR if
/// `skip_scripts` is set, no runtime script mentions `OnValidate`, or no candidate contains any
/// `MonoBehaviour` / `ScriptableObject` (`class_id == 114`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn validate_documents_batch(
    project: &Project,
    platform: &str,
    ios_sdk: Option<&str>,
    skip_scripts: bool,
    defer_initialize_on_load: bool,
    scripts_fingerprint: Option<&str>,
    scratch_dir: &Path,
    managed_runtime: &mut RuntimeHandle<'_>,
    editor_domain_prepared: &mut bool,
    candidates: &mut [ValidationCandidate<'_>],
) -> Result<usize> {
    if skip_scripts || candidates.is_empty() {
        return Ok(0);
    }

    let per_candidate_replay: Vec<(Vec<(String, i64)>, bool)> = candidates
        .par_iter()
        .map(|c| collect_replay_doc_info(c.docs))
        .collect();
    let any_has_absent_replay = per_candidate_replay.iter().any(|(_, absent)| *absent);
    if scripts_fingerprint.is_none() && !any_has_absent_replay {
        return Ok(0);
    }

    let per_candidate_refs: Vec<Vec<(String, i64)>> = if scripts_fingerprint.is_some() {
        candidates
            .par_iter()
            .map(|c| collect_doc_script_refs(c.docs))
            .collect()
    } else {
        vec![Vec::new(); candidates.len()]
    };
    let mut all_refs: BTreeSet<(String, i64)> = BTreeSet::new();
    for refs in &per_candidate_refs {
        for r in refs {
            all_refs.insert(r.clone());
        }
    }
    let mut all_replay_refs: BTreeSet<(String, i64)> = BTreeSet::new();
    if scripts_fingerprint.is_some() {
        for (refs, _) in &per_candidate_replay {
            for r in refs {
                all_replay_refs.insert(r.clone());
            }
        }
    }
    if all_refs.is_empty() && all_replay_refs.is_empty() && !any_has_absent_replay {
        return Ok(0);
    }

    if !*editor_domain_prepared && let RuntimeHandle::Owned(owned_slot) = managed_runtime {
        let prep = prepare_editor_domain_for_validation(
            project,
            platform,
            ios_sdk,
            defer_initialize_on_load,
            owned_slot,
        )?;
        *editor_domain_prepared = prep.editor_domain_loaded;
    }
    let Some(runtime) = managed_runtime.as_ref().filter(|_| *editor_domain_prepared) else {
        return Ok(0);
    };

    let mut matching_scripts: HashSet<(String, i64)> = HashSet::new();
    let mut matching_replay_scripts: HashSet<(String, i64)> = HashSet::new();
    if !all_refs.is_empty() || !all_replay_refs.is_empty() {
        let filter_req: Vec<ScriptRefDto> = all_refs
            .into_iter()
            .map(|(guid, file_id)| ScriptRefDto { guid, file_id })
            .collect();
        let replay_filter_req: Vec<ScriptRefDto> = all_replay_refs
            .into_iter()
            .map(|(guid, file_id)| ScriptRefDto { guid, file_id })
            .collect();
        let filter_resp: FilterOnValidateScriptsResponse = runtime
            .call(
                "filter-on-validate-scripts",
                &json!({ "scripts": filter_req, "replayScripts": replay_filter_req }),
            )
            .context("filtering scripts with OnValidate() / serialization callbacks")?;

        matching_scripts = filter_resp
            .matching
            .into_iter()
            .map(|s| (s.guid.to_ascii_lowercase(), s.file_id))
            .collect();
        matching_replay_scripts = filter_resp
            .matching_replay
            .into_iter()
            .map(|s| (s.guid.to_ascii_lowercase(), s.file_id))
            .collect();
    }

    let matching_indices: Vec<usize> = (0..candidates.len())
        .filter(|&idx| {
            per_candidate_replay[idx].1
                || per_candidate_refs[idx]
                    .iter()
                    .any(|r| matching_scripts.contains(r))
                || per_candidate_replay[idx]
                    .0
                    .iter()
                    .any(|r| matching_replay_scripts.contains(r))
        })
        .collect();
    if matching_indices.is_empty() {
        return Ok(0);
    }

    let tmp_dir = scratch_dir.join(format!("on-validate-{}", unique_tmp_suffix()));
    fs::create_dir_all(&tmp_dir)
        .with_context(|| format!("creating OnValidate scratch dir {}", tmp_dir.display()))?;

    let rpc_result = (|| -> Result<ValidateDocumentsResponse> {
        let encoded_items: Vec<Result<ValidateDocItemDto>> = matching_indices
            .par_iter()
            .map(|&idx| {
                let c = &candidates[idx];
                let uyb2_path = tmp_dir.join(format!("{idx}.uyb2"));
                let uyb2_bytes = unbound_scene::encode_documents(c.docs);
                fs::write(&uyb2_path, &uyb2_bytes).with_context(|| {
                    format!("writing temporary OnValidate UYB2 for '{}'", c.unity_path)
                })?;
                Ok(ValidateDocItemDto {
                    id: idx.to_string(),
                    kind: c.kind.to_string(),
                    guid: c.guid.clone(),
                    path: c.unity_path.clone(),
                    uyb2_path: uyb2_path.to_string_lossy().into_owned(),
                })
            })
            .collect();
        let mut items = Vec::with_capacity(encoded_items.len());
        for item in encoded_items {
            items.push(item?);
        }

        runtime
            .call("validate-build-documents", &json!({ "documents": items }))
            .context("running Editor OnValidate() build document validation")
    })();

    let _ = fs::remove_dir_all(&tmp_dir);
    let resp = rpc_result?;

    let mut patched_docs = 0usize;
    let mut patched_objects = 0usize;
    for res in resp.results {
        let Ok(idx) = res.id.parse::<usize>() else {
            continue;
        };
        let Some(candidate) = candidates.get_mut(idx) else {
            continue;
        };
        let patches: Vec<(i64, String)> = res
            .patches
            .into_iter()
            .map(|p| (p.file_id, p.fields_yaml))
            .collect();
        let count = apply_validated_field_patches(candidate.docs, &patches)?;
        if count > 0 {
            patched_docs += 1;
            patched_objects += count;
        }
    }

    if patched_docs > 0 {
        println!(
            "Baked Editor OnValidate() state into {patched_docs} document(s) ({patched_objects} object(s))"
        );
    }
    Ok(patched_docs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn test_project(root: &Path) -> Project {
        let version = unbound_compat::UnityVersion::new(6000, 0, 71);
        Project {
            root: root.to_path_buf(),
            assets: root.join("Assets"),
            packages_root: root.to_path_buf(),
            library_redirect: None,
            open_options: unbound_project::OpenOptions::default(),
            version,
            profile: unbound_compat::Profile::for_version(version).unwrap(),
            install: unbound_project::UnityInstall {
                data: root.join("install/Data"),
                version,
            },
            settings: unbound_project::Settings::default(),
            packages: Vec::new(),
            missing_packages: Vec::new(),
            inexact_packages: Vec::new(),
            package_policy: unbound_project::PackagePolicy::default(),
            unreplaced_unity_packages: Vec::new(),
            package_version_upgrades: Vec::new(),
            replaced_package_aliases: BTreeMap::new(),
            package_feature_lock: Default::default(),
        }
    }

    #[test]
    fn collect_doc_script_refs_extracts_non_stripped_class_114_only() {
        let yaml = r#"%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!1 &100
GameObject:
  m_Name: Root
--- !u!114 &200
MonoBehaviour:
  m_GameObject: {fileID: 100}
  m_Script: {fileID: 11500000, guid: AABBCCDD11223344556677889900AABB, type: 3}
--- !u!114 &300 stripped
MonoBehaviour:
  m_Script: {fileID: 11500000, guid: 11111111111111111111111111111111, type: 3}
--- !u!114 &400
MonoBehaviour:
  m_GameObject: {fileID: 100}
  m_Script: {fileID: 11500000, guid: aabbccdd11223344556677889900aabb, type: 3}
--- !u!23 &500
MeshRenderer:
  m_GameObject: {fileID: 100}
"#;
        let docs = unbound_yaml::parse_documents(yaml).unwrap();
        let refs = collect_doc_script_refs(&docs);
        assert_eq!(
            refs,
            vec![("aabbccdd11223344556677889900aabb".to_string(), 11500000)]
        );
    }

    #[test]
    fn apply_validated_field_patches_upserts_new_and_updated_fields_preserving_others() {
        let yaml = r#"%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!1 &100
GameObject:
  m_Name: Item
--- !u!23 &200
MeshRenderer:
  m_GameObject: {fileID: 100}
  m_Enabled: 1
--- !u!114 &300
MonoBehaviour:
  m_GameObject: {fileID: 100}
  m_Script: {fileID: 11500000, guid: aabbccdd11223344556677889900aabb, type: 3}
  _untouched: keep-me
  _overwritten: 5
"#;
        let mut docs = unbound_yaml::parse_documents(yaml).unwrap();
        let patches = vec![(
            300i64,
            "_renderer: {fileID: 200}\n_overwritten: 99\n_items:\n- 10\n- 20\n".to_string(),
        )];

        let count = apply_validated_field_patches(&mut docs, &patches).unwrap();
        assert_eq!(count, 1);

        let mb = docs.iter().find(|d| d.file_id == 300).unwrap();
        assert_eq!(
            mb.body.get("_untouched").and_then(Value::as_str),
            Some("keep-me")
        );
        assert_eq!(
            mb.body.get("_overwritten").and_then(Value::as_i64),
            Some(99)
        );
        let r = mb.body.get("_renderer").and_then(Value::as_map).unwrap();
        assert_eq!(r.get("fileID").and_then(Value::as_i64), Some(200));
        let items = mb.body.get("_items").and_then(Value::as_seq).unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].as_i64(), Some(10));
        assert_eq!(items[1].as_i64(), Some(20));

        // Untouched documents remain unchanged.
        let go = docs.iter().find(|d| d.file_id == 100).unwrap();
        assert_eq!(go.body.get("m_Name").and_then(Value::as_str), Some("Item"));
    }

    #[test]
    fn scripts_fingerprint_tracks_edits_defines_and_symlinks() {
        let base = std::env::temp_dir().join(format!(
            "unbound-on-validate-fp-{}-{}",
            std::process::id(),
            unique_tmp_suffix()
        ));
        fs::create_dir_all(base.join("Assets/Scripts/Editor")).unwrap();
        fs::write(
            base.join("Assets/Scripts/Plain.cs"),
            "public class Plain : UnityEngine.MonoBehaviour { void Start() {} }\n",
        )
        .unwrap();
        // Editor-only script mentioning OnValidate must not trigger runtime validation.
        fs::write(
            base.join("Assets/Scripts/Editor/EditorTool.cs"),
            "public class EditorTool { void OnValidate() {} }\n",
        )
        .unwrap();
        // Build config files alone must not trigger runtime validation.
        let asmdef_path = base.join("Assets/Scripts/Game.asmdef");
        fs::write(&asmdef_path, r#"{"name":"Game","defineConstraints":[]}"#).unwrap();
        let rsp_path = base.join("Assets/csc.rsp");
        fs::write(&rsp_path, "-define:FLAG_A\n").unwrap();

        let project = test_project(&base);
        assert_eq!(
            compute_on_validate_scripts_fingerprint(&project, "Android"),
            None
        );

        let runtime_script = base.join("Assets/Scripts/Validated.cs");
        fs::write(
            &runtime_script,
            "public class Validated : UnityEngine.MonoBehaviour { void OnValidate() { int x = 1; } }\n",
        )
        .unwrap();
        let fp1 = compute_on_validate_scripts_fingerprint(&project, "Android")
            .expect("expected fingerprint when runtime script defines OnValidate");
        let fp_ios = compute_on_validate_scripts_fingerprint(&project, "iOS")
            .expect("expected iOS fingerprint");
        assert_ne!(fp1, fp_ios, "platform must be folded into fingerprint");

        // Editing .rsp or .asmdef must invalidate the fingerprint.
        fs::write(&rsp_path, "-define:FLAG_B\n").unwrap();
        let fp_rsp = compute_on_validate_scripts_fingerprint(&project, "Android").unwrap();
        assert_ne!(fp1, fp_rsp, "editing csc.rsp must invalidate fingerprint");

        fs::write(
            &asmdef_path,
            r#"{"name":"Game","defineConstraints":["FLAG_B"]}"#,
        )
        .unwrap();
        let fp_asmdef = compute_on_validate_scripts_fingerprint(&project, "Android").unwrap();
        assert_ne!(
            fp_rsp, fp_asmdef,
            "editing .asmdef must invalidate fingerprint"
        );

        fs::write(
            &runtime_script,
            "public class Validated : UnityEngine.MonoBehaviour { void OnValidate() { int x = 2; } }\n",
        )
        .unwrap();
        let fp2 = compute_on_validate_scripts_fingerprint(&project, "Android")
            .expect("expected updated fingerprint");
        assert_ne!(
            fp_asmdef, fp2,
            "editing OnValidate script must invalidate fingerprint"
        );

        // Unix symlinked script test: deleting the direct file and exposing an OnValidate script
        // via a symlink must still be discovered and invalidate on edit.
        #[cfg(unix)]
        {
            fs::remove_file(&runtime_script).unwrap();
            assert_eq!(
                compute_on_validate_scripts_fingerprint(&project, "Android"),
                None
            );
            let external = base.join("External/LinkedValidated.cs");
            fs::create_dir_all(external.parent().unwrap()).unwrap();
            fs::write(
                &external,
                "public class LinkedValidated : UnityEngine.MonoBehaviour { void OnValidate() {} }\n",
            )
            .unwrap();
            std::os::unix::fs::symlink(&external, base.join("Assets/Scripts/LinkedValidated.cs"))
                .unwrap();
            assert!(
                compute_on_validate_scripts_fingerprint(&project, "Android").is_some(),
                "symlinked runtime script with OnValidate must be discovered"
            );
        }

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn scripts_fingerprint_detects_serialization_callback_receiver() {
        let base = std::env::temp_dir().join(format!(
            "unbound-ser-cb-fp-{}-{}",
            std::process::id(),
            unique_tmp_suffix()
        ));
        fs::create_dir_all(base.join("Assets/Scripts")).unwrap();
        let cb_script = base.join("Assets/Scripts/CustomSerializer.cs");
        fs::write(
            &cb_script,
            "public class CustomSerializer : UnityEngine.MonoBehaviour, UnityEngine.ISerializationCallbackReceiver { public void OnBeforeSerialize() {} public void OnAfterDeserialize() {} }\n",
        )
        .unwrap();

        let project = test_project(&base);
        let fp1 = compute_on_validate_scripts_fingerprint(&project, "Android")
            .expect("ISerializationCallbackReceiver must trigger build validation fingerprint");
        fs::write(
            &cb_script,
            "public class CustomSerializer : UnityEngine.MonoBehaviour, UnityEngine.ISerializationCallbackReceiver { public void OnBeforeSerialize() { int x = 1; } public void OnAfterDeserialize() {} }\n",
        )
        .unwrap();
        let fp2 = compute_on_validate_scripts_fingerprint(&project, "Android")
            .expect("updated fingerprint expected");
        assert_ne!(fp1, fp2);

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn collect_replay_doc_info_detects_replay_scripts_and_absent_nested_overrides() {
        let yaml_absent = r#"%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!114 &100
MonoBehaviour:
  m_Script: {fileID: 11500000, guid: aabbccdd11223344556677889900aabb, type: 3}
  m_UnboundModificationLayers:
    base: {}
    replay:
    - - - data.nodes.Array.size
        - 1
"#;
        let docs_absent = unbound_yaml::parse_documents(yaml_absent).unwrap();
        let (refs, has_absent) = collect_replay_doc_info(&docs_absent);
        assert_eq!(
            refs,
            vec![("aabbccdd11223344556677889900aabb".to_string(), 11500000)]
        );
        assert!(
            has_absent,
            "dotted path absent from base must set has_absent"
        );

        // Control: root key `data` IS present in `base`, so `has_absent` is false while script ref is still reported.
        let yaml_present = r#"%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!114 &100
MonoBehaviour:
  m_Script: {fileID: 11500000, guid: aabbccdd11223344556677889900aabb, type: 3}
  m_UnboundModificationLayers:
    base:
      data:
        format: 0
    replay:
    - - - data.format
        - 2
"#;
        let docs_present = unbound_yaml::parse_documents(yaml_present).unwrap();
        let (refs_present, has_absent_present) = collect_replay_doc_info(&docs_present);
        assert_eq!(refs_present, refs);
        assert!(
            !has_absent_present,
            "control: present parent in base must not flag has_absent"
        );

        // Nested sub-field absent beneath an existing root map (`data.scores` absent while `data` exists).
        let yaml_sub_absent = r#"%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!114 &100
MonoBehaviour:
  m_Script: {fileID: 11500000, guid: aabbccdd11223344556677889900aabb, type: 3}
  m_UnboundModificationLayers:
    base:
      data:
        format: 0
    replay:
    - - - data.scores.Array.size
        - 2
"#;
        let docs_sub_absent = unbound_yaml::parse_documents(yaml_sub_absent).unwrap();
        let (_, has_sub_absent) = collect_replay_doc_info(&docs_sub_absent);
        assert!(
            has_sub_absent,
            "absent nested array beneath an existing root map must set has_absent"
        );
    }
}
