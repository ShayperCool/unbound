//! The documents of prefabs that ScriptedImporters make (SpeedTree 9 trees, a project's
//! importers): the importer runs in managed code, which writes the GameObjects and components of
//! the import's main hierarchy in Unity's text serialization. Scene and prefab instances of such
//! an asset then expand from these documents like any prefab's. Models and prefab files whose
//! imports the project's AssetPostprocessors change pass through the managed engine the same way
//! ([`postprocess`]).
use anyhow::{Context, Result, bail};
use rustc_hash::{FxHashMap, FxHashSet};
use std::ffi::c_void;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock, RwLock};
use unbound_yaml::{Document, Guid, Value};

/// (asset GUID as 32 hex digits, length, sink): writes the asset's documents (Unity YAML) into the
/// sink through [`write`] and returns 0, or writes an error message and returns 1.
pub type DocumentSource = extern "C" fn(*const u8, i32, *mut c_void) -> i32;

static SOURCE: RwLock<Option<DocumentSource>> = RwLock::new(None);

/// Where the documents come from: the managed engine registers this once it runs.
pub fn set_source(source: Option<DocumentSource>) {
    *SOURCE.write().unwrap() = source;
}

/// Appends bytes to the sink a [`DocumentSource`] was given.
///
/// # Safety
/// `sink` is the pointer the source was called with, during that call; `bytes` holds `length`
/// bytes.
pub unsafe fn write(sink: *mut c_void, bytes: *const u8, length: i32) {
    if sink.is_null() || bytes.is_null() || length <= 0 {
        return;
    }
    let out = unsafe { &mut *(sink as *mut Vec<u8>) };
    out.extend_from_slice(unsafe { std::slice::from_raw_parts(bytes, length as usize) });
}

/// The documents of the prefab the asset `guid` imports to (its ScriptedImporter runs in the
/// managed engine). The lock is not held while the managed side runs: importing can load other
/// documents.
pub fn documents(guid: Guid) -> Result<Vec<Document>> {
    let source = (*SOURCE.read().unwrap())
        .context("its ScriptedImporter runs in the managed engine, which has not started")?;
    let key = guid.to_string();
    let mut out: Vec<u8> = Vec::new();
    let status = source(
        key.as_ptr(),
        key.len() as i32,
        &mut out as *mut Vec<u8> as *mut c_void,
    );
    let text = String::from_utf8(out).context("the imported prefab's documents are not UTF-8")?;
    if status != 0 {
        bail!("{text}");
    }
    unbound_yaml::parse_documents(&text).context("parsing the imported prefab's documents")
}

/// Whether the managed engine's postprocessors change model imports (OnPostprocessModel and the
/// other model callbacks) and prefab imports (OnPostprocessPrefab): set as its editor domain
/// loads.
static POSTPROCESS_MODELS: AtomicBool = AtomicBool::new(false);
static POSTPROCESS_PREFABS: AtomicBool = AtomicBool::new(false);
/// True when `OnPreprocessAsset` exists without `OnPostprocessPrefab`: prefab documents never
/// change and remain eligible for persistent `yaml-docs` caching, while each expanded nested
/// prefab still receives `OnPreprocessAsset` once per session on the main thread.
static PREPROCESS_PREFABS: AtomicBool = AtomicBool::new(false);
static POSTPROCESS_ASSEMBLIES_HASH: RwLock<String> = RwLock::new(String::new());

fn preprocessed_prefabs() -> &'static Mutex<FxHashSet<Guid>> {
    static SET: OnceLock<Mutex<FxHashSet<Guid>>> = OnceLock::new();
    SET.get_or_init(|| Mutex::new(FxHashSet::default()))
}

/// Whether prefab import postprocessors (`OnPostprocessPrefab`) are active in this session.
pub fn postprocesses_prefabs() -> bool {
    POSTPROCESS_PREFABS.load(Ordering::SeqCst)
}

/// Whether prefab imports need an `OnPreprocessAsset` notification without `OnPostprocessPrefab`.
pub fn preprocesses_prefabs() -> bool {
    PREPROCESS_PREFABS.load(Ordering::SeqCst)
}

/// Returns whether `guid` has already received its `OnPreprocessAsset` callback in this session.
pub fn is_prefab_preprocessed(guid: Guid) -> bool {
    preprocessed_prefabs()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains(&guid)
}

/// Forgets `guid` from the per-session preprocessed-prefab set (e.g., on explicit reimport).
pub fn forget_preprocessed_prefab(guid: Option<Guid>) {
    let mut set = preprocessed_prefabs()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    match guid {
        Some(g) => {
            set.remove(&g);
        }
        None => {
            set.clear();
            set.shrink_to_fit();
        }
    }
}

/// Runs the managed `OnPreprocessAsset` callback for a prefab at most once per session when
/// `PREPROCESS_PREFABS` is active (never altering its expanded documents).
pub fn preprocess_prefab_if_needed(guid: Guid) {
    if !PREPROCESS_PREFABS.load(Ordering::SeqCst) || POSTPROCESS_PREFABS.load(Ordering::SeqCst) {
        return;
    }
    {
        let set = preprocessed_prefabs()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if set.contains(&guid) {
            return;
        }
    }
    let Some(source) = *SOURCE.read().unwrap() else {
        return;
    };
    let key = format!("postprocess:{guid}");
    let mut out: Vec<u8> = Vec::new();
    let status = source(
        key.as_ptr(),
        key.len() as i32,
        &mut out as *mut Vec<u8> as *mut c_void,
    );
    if status == 0 {
        preprocessed_prefabs()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(guid);
    }
}

/// Whether active postprocessors apply to `file` (models check `OnPostprocessModel`, prefabs check
/// `OnPostprocessPrefab`, and all other asset kinds receive neither).
pub fn postprocesses_file(file: &Path) -> bool {
    let models = POSTPROCESS_MODELS.load(Ordering::SeqCst);
    let prefabs = POSTPROCESS_PREFABS.load(Ordering::SeqCst);
    if !models && !prefabs {
        return false;
    }
    let Some(extension) = file.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    if extension.eq_ignore_ascii_case("prefab") {
        prefabs
    } else if models {
        unbound_assets::model::EXTENSIONS
            .iter()
            .any(|ext| extension.eq_ignore_ascii_case(ext))
    } else {
        false
    }
}

/// Sets which imports the postprocessors change; returns true when that differs from before.
pub fn set_postprocessing(models: bool, prefabs: bool) -> bool {
    set_postprocessing_full(models, prefabs, false, None)
}

/// Sets which imports the postprocessors change and the active assemblies content hash;
/// returns true when that differs from before (expanded prefabs are then stale).
pub fn set_postprocessing_with_hash(
    models: bool,
    prefabs: bool,
    assemblies_hash: Option<&str>,
) -> bool {
    set_postprocessing_full(models, prefabs, false, assemblies_hash)
}

/// Sets model/prefab postprocessor flags, prefab-only `OnPreprocessAsset` observation flag, and
/// the active assemblies content hash. Returns true only when document-mutating postprocessors or
/// assemblies changed (invalidating expanded prefab caches).
pub fn set_postprocessing_full(
    models: bool,
    prefabs: bool,
    preprocess_prefabs: bool,
    assemblies_hash: Option<&str>,
) -> bool {
    let before = (
        POSTPROCESS_MODELS.swap(models, Ordering::SeqCst),
        POSTPROCESS_PREFABS.swap(prefabs, Ordering::SeqCst),
    );
    let prev_preprocess = PREPROCESS_PREFABS.swap(preprocess_prefabs && !prefabs, Ordering::SeqCst);
    let mut hash_changed = false;
    if let Some(hash) = assemblies_hash {
        let mut guard = POSTPROCESS_ASSEMBLIES_HASH.write().unwrap();
        if *guard != hash {
            guard.clear();
            guard.push_str(hash);
            hash_changed = true;
        }
    }
    if before != (models, prefabs)
        || prev_preprocess != (preprocess_prefabs && !prefabs)
        || hash_changed
    {
        forget_preprocessed_prefab(None);
    }
    before != (models, prefabs) || hash_changed
}

/// Stable cache key describing the active postprocessor hooks and loaded script assemblies.
pub fn postprocessing_key() -> String {
    let models = POSTPROCESS_MODELS.load(Ordering::SeqCst);
    let prefabs = POSTPROCESS_PREFABS.load(Ordering::SeqCst);
    let hash = POSTPROCESS_ASSEMBLIES_HASH.read().unwrap();
    format!("{}:{}:{}", u8::from(models), u8::from(prefabs), *hash)
}

#[cfg(test)]
pub(crate) struct PostprocessingTestGuard(#[allow(dead_code)] std::sync::MutexGuard<'static, ()>);

#[cfg(test)]
impl Drop for PostprocessingTestGuard {
    fn drop(&mut self) {
        set_postprocessing(false, false);
        set_source(None);
    }
}

/// Serializes unit tests that read or mutate process-global postprocessor flags and document
/// source and guarantees they are reset on entry and drop.
#[cfg(test)]
pub(crate) fn lock_postprocessing_for_tests() -> PostprocessingTestGuard {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    set_postprocessing(false, false);
    set_source(None);
    PostprocessingTestGuard(guard)
}

/// The documents of a prefab source after the managed engine's import postprocessors, from its
/// expanded documents. `None` when no postprocessor is called on this kind of import, when they
/// failed (logged), and for a file that is neither a model nor a prefab (a ScriptedImporter's
/// prefab gets none: measured in the Unity 6000.0.71f1 Editor, tests/projects/assetpostprocessors
/// Calm.st9).
pub fn postprocess(
    guid: Guid,
    file: &Path,
    expanded: &[Document],
) -> Option<Result<Vec<Document>>> {
    let prefabs = POSTPROCESS_PREFABS.load(Ordering::SeqCst);
    let preprocess_prefabs = PREPROCESS_PREFABS.load(Ordering::SeqCst);
    let models = POSTPROCESS_MODELS.load(Ordering::SeqCst);
    if !prefabs && !preprocess_prefabs && !models {
        return None;
    }
    let extension = file.extension()?.to_str()?;
    let active = if extension.eq_ignore_ascii_case("prefab") {
        if prefabs {
            true
        } else {
            if preprocess_prefabs {
                preprocess_prefab_if_needed(guid);
            }
            false
        }
    } else if models
        && unbound_assets::model::EXTENSIONS
            .iter()
            .any(|ext| extension.eq_ignore_ascii_case(ext))
    {
        true
    } else {
        false
    };
    if !active {
        return None;
    }
    // A failure keeps the expansion without the postprocessors' changes (instances still expand).
    match postprocessed(guid, expanded) {
        Ok(docs) => Some(Ok(docs)),
        Err(error) => {
            tracing::warn!(
                "{}: expanded without its postprocessors' changes: {error:#}",
                file.display()
            );
            None
        }
    }
}

fn postprocessed(guid: Guid, expanded: &[Document]) -> Result<Vec<Document>> {
    let source = (*SOURCE.read().unwrap())
        .context("its postprocessors run in the managed engine, which has not started")?;
    let key = format!("postprocess:{guid}");
    let mut out: Vec<u8> = Vec::new();
    let status = source(
        key.as_ptr(),
        key.len() as i32,
        &mut out as *mut Vec<u8> as *mut c_void,
    );
    let text = String::from_utf8(out).context("the postprocessed documents are not UTF-8")?;
    if status != 0 {
        bail!("{text}");
    }
    merge(guid, expanded, &text)
}

/// Applies the managed engine's answer to the expanded documents of the asset `guid`: header
/// lines `# external: <ids>` (the import's objects outside the hierarchy: instances reference
/// the loaded ones, which the postprocessors may have changed, instead of copies), `# removed:
/// <ids>` (objects the postprocessors destroyed) and `# remap: <old>=<new> ...` (objects whose
/// fileID changed), then the documents of changed and added objects. Kept documents take the
/// new IDs, in their own ID and their local references; a changed one's keys replace theirs in
/// place; added ones follow.
fn merge(guid: Guid, expanded: &[Document], answer: &str) -> Result<Vec<Document>> {
    if answer.trim().is_empty() {
        return Ok(expanded.to_vec());
    }
    let mut external: FxHashSet<i64> = FxHashSet::default();
    let mut removed: FxHashSet<i64> = FxHashSet::default();
    let mut remap: FxHashMap<i64, i64> = FxHashMap::default();
    let mut yaml = answer;
    while let Some(line) = yaml.strip_prefix("# ") {
        let (header, rest) = line.split_once('\n').unwrap_or((line, ""));
        if let Some(ids) = header.strip_prefix("external:") {
            for id in ids.split_whitespace() {
                external.insert(id.parse::<i64>().context("an external fileID")?);
            }
        } else if let Some(ids) = header.strip_prefix("removed:") {
            for id in ids.split_whitespace() {
                removed.insert(id.parse::<i64>().context("a removed fileID")?);
            }
        } else if let Some(pairs) = header.strip_prefix("remap:") {
            for pair in pairs.split_whitespace() {
                let (old, new) = pair.split_once('=').context("a remapped fileID")?;
                remap.insert(old.parse::<i64>()?, new.parse::<i64>()?);
            }
        }
        yaml = rest;
    }
    let mut changed: Vec<Option<Document>> = if yaml.trim().is_empty() {
        Vec::new()
    } else {
        unbound_yaml::parse_documents(yaml)
            .context("parsing the postprocessed documents")?
            .into_iter()
            .map(Some)
            .collect()
    };
    let by_id: FxHashMap<i64, usize> = changed
        .iter()
        .enumerate()
        .map(|(i, d)| (d.as_ref().unwrap().file_id, i))
        .collect();
    let mut out = Vec::with_capacity(expanded.len() + changed.len());
    let needs_rewrite = !remap.is_empty() || !external.is_empty();
    let rewrite = References {
        remap: &remap,
        external: &external,
        guid: if external.is_empty() {
            String::new()
        } else {
            guid.to_string()
        },
    };
    for doc in expanded {
        if removed.contains(&doc.file_id) || external.contains(&doc.file_id) {
            continue;
        }
        let id = remap.get(&doc.file_id).copied().unwrap_or(doc.file_id);
        let mut doc = doc.clone();
        doc.file_id = id;
        if needs_rewrite {
            rewrite.apply(&mut doc.body);
        }
        // A changed object's document: its keys over the kept ones (what the writer leaves out,
        // such as a nested prefab's links, stays).
        if let Some(&i) = by_id.get(&id) {
            let changed = changed[i].take().unwrap();
            match (&mut doc.body, changed.body) {
                (Value::Map(kept), Value::Map(new)) => {
                    for (key, value) in new.0 {
                        kept.insert(&key, value);
                    }
                }
                (body, new) => *body = new,
            }
        }
        out.push(doc);
    }
    out.extend(changed.into_iter().flatten());
    Ok(out)
}

/// How a kept document's local references (`{fileID: n}` without a GUID) change: to remapped
/// objects' new IDs, and to the asset's own objects outside the hierarchy by its GUID.
struct References<'a> {
    remap: &'a FxHashMap<i64, i64>,
    external: &'a FxHashSet<i64>,
    guid: String,
}

impl References<'_> {
    fn apply(&self, value: &mut Value) {
        match value {
            Value::Map(map) => {
                if map.get("guid").is_none()
                    && let Some(Value::Scalar(text)) = map.get_mut("fileID")
                {
                    let Ok(id) = text.trim().parse::<i64>() else {
                        return;
                    };
                    if let Some(new) = self.remap.get(&id) {
                        *text = new.to_string();
                    } else if self.external.contains(&id) {
                        map.insert("guid", Value::Scalar(self.guid.clone()));
                        map.insert("type", Value::Scalar("3".into()));
                    }
                    return;
                }
                for (_, child) in &mut map.0 {
                    self.apply(child);
                }
            }
            Value::Seq(items) => items.iter_mut().for_each(|item| self.apply(item)),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    extern "C" fn answer(guid: *const u8, length: i32, sink: *mut c_void) -> i32 {
        let guid = unsafe { std::slice::from_raw_parts(guid, length as usize) };
        let (status, text): (i32, &[u8]) = if guid.starts_with(b"0000")
            || guid.starts_with(b"postprocess:0000")
        {
            (1, b"no such import")
        } else {
            (
                0,
                b"%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1 &5\nGameObject:\n  m_Name: Tree\n",
            )
        };
        unsafe { write(sink, text.as_ptr(), text.len() as i32) };
        status
    }

    #[test]
    fn documents_come_from_the_registered_source() {
        let _pp_guard = lock_postprocessing_for_tests();
        set_source(None);
        let guid = Guid::parse("9d7c89a9f6418f5886659b04a7e86b6b").unwrap();
        assert!(
            format!("{:#}", documents(guid).unwrap_err()).contains("has not started"),
            "without a source"
        );
        set_source(Some(answer));
        let docs = documents(guid).unwrap();
        assert_eq!(docs.len(), 1);
        assert_eq!((docs[0].class_id, docs[0].file_id), (1, 5));
        assert_eq!(
            docs[0].body.get("m_Name").and_then(|v| v.as_str()),
            Some("Tree")
        );
        let failing = Guid::parse("00000000000000000000000000000001").unwrap();
        assert_eq!(
            format!("{:#}", documents(failing).unwrap_err()),
            "no such import"
        );
        // A postprocessing failure keeps the expansion (instances still expand); a kind no
        // postprocessor is called on, and a file that is neither a model nor a prefab, get none.
        let expanded =
            unbound_yaml::parse_documents("%YAML 1.1\n--- !u!1 &5\nGameObject:\n  m_Name: P\n")
                .unwrap();
        set_postprocessing(false, true);
        assert!(postprocess(failing, Path::new("A.prefab"), &expanded).is_none());
        // The answer's document is laid over the expansion's.
        let changed = postprocess(guid, Path::new("A.prefab"), &expanded)
            .unwrap()
            .unwrap();
        assert_eq!(
            changed[0].body.get("m_Name").and_then(|v| v.as_str()),
            Some("Tree")
        );
        assert!(postprocess(guid, Path::new("A.st9"), &expanded).is_none());
        assert!(postprocess(guid, Path::new("A.fbx"), &expanded).is_none());
        set_postprocessing(false, false);
        set_source(None);
    }

    #[test]
    fn the_postprocessors_answer_removes_remaps_overlays_and_adds_documents() {
        let expanded = unbound_yaml::parse_documents(
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n\
             --- !u!1 &1\nGameObject:\n  m_Component:\n  - component: {fileID: 2}\n  - component: {fileID: 3}\n  m_Name: Node\n\
             --- !u!4 &2\nTransform:\n  m_GameObject: {fileID: 1}\n  m_Children: []\n  m_Father: {fileID: 0}\n\
             --- !u!95 &3\nAnimator:\n  m_GameObject: {fileID: 1}\n  m_Avatar: {fileID: 9, guid: 0000000000000000000000000000abcd, type: 3}\n\
             --- !u!114 &4\nMonoBehaviour:\n  m_GameObject: {fileID: 1}\n",
        )
        .unwrap();
        // The node renamed (new IDs), its behaviour destroyed, a collider added; the GameObject's
        // document changed (the writer leaves out m_PrefabInstance, which stays).
        let answer = "# removed: 4\n# remap: 1=10 2=20 3=30\n%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n\
             --- !u!1 &10\nGameObject:\n  m_Component:\n  - component: {fileID: 20}\n  - component: {fileID: 30}\n  - component: {fileID: 40}\n  m_Name: Renamed\n\
             --- !u!65 &40\nBoxCollider:\n  m_GameObject: {fileID: 10}\n";
        let mut expanded = expanded;
        if let Value::Map(map) = &mut expanded[0].body {
            map.insert("m_PrefabInstance", Value::Scalar("{fileID: 0}".into()));
        }
        let guid = Guid::parse("0000000000000000000000000000abcd").unwrap();
        let merged = merge(guid, &expanded, answer).unwrap();
        let ids: Vec<i64> = merged.iter().map(|d| d.file_id).collect();
        assert_eq!(ids, [10, 20, 30, 40]);
        assert_eq!(
            merged[0].body.get("m_Name").and_then(|v| v.as_str()),
            Some("Renamed")
        );
        assert!(merged[0].body.get("m_PrefabInstance").is_some());
        // A kept document's own references follow the new IDs; external ones stay.
        assert_eq!(
            merged[2].body.path("m_GameObject.fileID").unwrap().as_i64(),
            Some(10)
        );
        assert_eq!(
            merged[2].body.path("m_Avatar.fileID").unwrap().as_i64(),
            Some(9)
        );
        assert_eq!(
            merged[1].body.path("m_GameObject.fileID").unwrap().as_i64(),
            Some(10)
        );
        // Nothing changed: the expansion as it was.
        assert_eq!(merge(guid, &expanded, "").unwrap(), expanded);
        // The import's other objects: referenced by the asset's GUID, their documents left out.
        let mesh = unbound_yaml::parse_documents(
            "%YAML 1.1\n--- !u!33 &5\nMeshFilter:\n  m_GameObject: {fileID: 1}\n  m_Mesh: {fileID: 6}\n--- !u!43 &6\nMesh:\n  m_Name: M\n",
        )
        .unwrap();
        let merged = merge(guid, &mesh, "# external: 6\n").unwrap();
        assert_eq!(merged.len(), 1);
        assert_eq!(
            merged[0].body.path("m_Mesh.fileID").unwrap().as_i64(),
            Some(6)
        );
        assert_eq!(
            merged[0].body.path("m_Mesh.guid").unwrap().as_guid(),
            Some(guid)
        );
        assert!(merged[0].body.path("m_GameObject.guid").is_none());
    }

    #[test]
    fn preprocess_only_prefabs_keep_persistent_cache_eligibility_and_dedup_callbacks() {
        use std::sync::atomic::AtomicUsize;
        static CALLS: AtomicUsize = AtomicUsize::new(0);
        extern "C" fn stub_source(_key: *const u8, _len: i32, _sink: *mut c_void) -> i32 {
            CALLS.fetch_add(1, Ordering::SeqCst);
            0
        }

        let _guard = lock_postprocessing_for_tests();
        let prev = *SOURCE.read().unwrap();
        CALLS.store(0, Ordering::SeqCst);
        set_source(Some(stub_source));

        let guid = Guid::parse("00000000000000000000000000001234").unwrap();
        let prefab_path = Path::new("Assets/Nested.prefab");
        let changed = set_postprocessing_full(false, false, true, None);
        assert!(
            !changed,
            "preprocess-only prefabs do not invalidate expanded prefab caches"
        );
        assert!(!postprocesses_prefabs());
        assert!(!postprocesses_file(prefab_path));
        assert!(preprocesses_prefabs());

        // postprocess() notifies OnPreprocessAsset once and returns None (no document cloning).
        assert!(postprocess(guid, prefab_path, &[]).is_none());
        assert_eq!(CALLS.load(Ordering::SeqCst), 1);
        assert!(is_prefab_preprocessed(guid));

        // Second call is deduplicated in memory with zero FFI.
        assert!(postprocess(guid, prefab_path, &[]).is_none());
        assert_eq!(CALLS.load(Ordering::SeqCst), 1);

        // Explicit invalidation allows the next load to re-notify.
        forget_preprocessed_prefab(Some(guid));
        assert!(!is_prefab_preprocessed(guid));
        preprocess_prefab_if_needed(guid);
        assert_eq!(CALLS.load(Ordering::SeqCst), 2);

        set_source(prev);
        set_postprocessing(false, false);
    }

    #[test]
    #[ignore]
    fn bench_runtime_opt_imported_prefabs_hot_paths() {
        use std::time::Instant;
        let _guard = lock_postprocessing_for_tests();
        set_postprocessing(false, false);
        let paths = [
            Path::new("Assets/Prefabs/Hero.prefab"),
            Path::new("Assets/Models/Enemy.FBX"),
            Path::new("Assets/Textures/Albedo.png"),
        ];
        let t0 = Instant::now();
        let mut count = 0usize;
        for i in 0..200_000 {
            if postprocesses_file(paths[i % paths.len()]) {
                count += 1;
            }
        }
        assert_eq!(count, 0);
        let pp_ms = t0.elapsed().as_secs_f64() * 1000.0;

        let mut yaml = String::from("%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n");
        let mut remap_hdr = String::from("# remap:");
        for i in 1..=200i64 {
            yaml.push_str(&format!(
                "--- !u!1 &{i}\nGameObject:\n  m_Name: Obj{i}\n  m_Component:\n  - component: {{fileID: {}}}\n  m_Layer: 0\n  m_IsActive: 1\n",
                i + 1000
            ));
            remap_hdr.push_str(&format!(" {i}={}", i + 10000));
        }
        remap_hdr.push('\n');
        let expanded = unbound_yaml::parse_documents(&yaml).unwrap();
        let guid = Guid::parse("0000000000000000000000000000abcd").unwrap();
        let mut samples = Vec::new();
        for _ in 0..5 {
            let t1 = Instant::now();
            for _ in 0..25 {
                let merged = merge(guid, &expanded, &remap_hdr).unwrap();
                assert_eq!(merged.len(), 200);
            }
            samples.push(t1.elapsed().as_secs_f64() * 1000.0);
        }
        samples.sort_by(|a, b| a.total_cmp(b));
        eprintln!(
            "BENCH_OPT imported_prefabs: postprocesses_file_200k={:.2}ms merge_200x25_med={:.2}ms",
            pp_ms, samples[2]
        );
    }

    #[test]
    fn imported_prefabs_zero_alloc_filter_and_nested_merge_parity() {
        let _guard = lock_postprocessing_for_tests();
        set_postprocessing(false, false);
        assert!(!postprocesses_file(Path::new("Assets/A.prefab")));
        assert!(!postprocesses_file(Path::new("Assets/A.PREFAB")));
        assert!(!postprocesses_file(Path::new("Assets/A.FBX")));
        assert!(!postprocesses_file(Path::new("Assets/NoExt")));

        set_postprocessing(true, false);
        assert!(postprocesses_file(Path::new("Assets/A.FBX")));
        assert!(postprocesses_file(Path::new("Assets/A.Obj")));
        assert!(!postprocesses_file(Path::new("Assets/A.PREFAB")));
        assert!(!postprocesses_file(Path::new("Assets/A.png")));

        set_postprocessing(false, true);
        assert!(postprocesses_file(Path::new("Assets/A.PREFAB")));
        assert!(!postprocesses_file(Path::new("Assets/A.fbx")));

        // Nested maps & sequences rewrite local fileIDs in place and move overlay subtrees cleanly.
        let expanded = unbound_yaml::parse_documents(
            "%YAML 1.1\n--- !u!1 &10\nGameObject:\n  m_Name: Root\n  m_Keep: 42\n  m_Nested:\n    a: {fileID: 11}\n    list:\n    - {fileID: 12}\n    - {fileID: 11, guid: 11111111111111111111111111111111, type: 3}\n--- !u!4 &11\nTransform:\n  m_GameObject: {fileID: 10}\n--- !u!43 &12\nMesh:\n  m_Name: M\n",
        )
        .unwrap();
        let guid = Guid::parse("22222222222222222222222222222222").unwrap();
        // Whitespace-only answer returns identical documents via fast path.
        assert_eq!(merge(guid, &expanded, "   \n\t ").unwrap(), expanded);

        let answer = "# external: 12\n# remap: 10=100 11=110\n%YAML 1.1\n--- !u!1 &100\nGameObject:\n  m_Name: Overlayed\n";
        let merged = merge(guid, &expanded, answer).unwrap();
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].file_id, 100);
        assert_eq!(
            merged[0].body.get("m_Name").and_then(Value::as_str),
            Some("Overlayed")
        );
        assert_eq!(
            merged[0].body.get("m_Keep").and_then(Value::as_i64),
            Some(42)
        );
        assert_eq!(
            merged[0]
                .body
                .path("m_Nested.a.fileID")
                .and_then(Value::as_i64),
            Some(110)
        );
        let list = merged[0]
            .body
            .path("m_Nested.list")
            .and_then(Value::as_seq)
            .unwrap();
        assert_eq!(list[0].path("fileID").and_then(Value::as_i64), Some(12));
        assert_eq!(list[0].path("guid").and_then(Value::as_guid), Some(guid));
        // Existing external GUID reference must remain untouched.
        assert_eq!(list[1].path("fileID").and_then(Value::as_i64), Some(11));
        assert_eq!(
            list[1].path("guid").and_then(Value::as_str),
            Some("11111111111111111111111111111111")
        );
    }
}
