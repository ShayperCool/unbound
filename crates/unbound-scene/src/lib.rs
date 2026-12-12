//! Scenes, prefabs and YAML assets as the engine loads them: parsed, with prefab instances
//! expanded, encoded for the managed side.
mod encode;
mod flatten;
pub mod path;

pub use encode::{
    BINARY_FORMAT_VERSION, BINARY_MAGIC, decode_documents, encode_documents, encode_value,
};
pub use flatten::{
    ADDED_COMPONENT_LAYERS, MISSING_PREFAB_NAME, MISSING_PREFAB_ROOT, MODIFICATION_LAYERS,
    MissingPrefab, PrefabSource, flatten, flatten_owned, read_prefab_inputs,
    root_is_missing_prefab,
};

use anyhow::{Context, Result};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex},
};
use unbound_yaml::{Document, Guid};

/// Makes the documents of an asset that is not in Unity's text serialization but acts as a prefab
/// (an imported model): `None` when the file is not one.
pub type Synthesizer =
    Box<dyn Fn(Guid, &std::path::Path) -> Option<Result<Vec<Document>>> + Send + Sync>;

/// Changes the expanded documents of a prefab source (a model's or a prefab file's), as the
/// Editor's import postprocessors change the import: `None` keeps them.
pub type Postprocessor =
    Box<dyn Fn(Guid, &std::path::Path, &[Document]) -> Option<Result<Vec<Document>>> + Send + Sync>;

/// Loads files and expands their prefab instances, keeping recently expanded prefabs for reuse.
pub struct DocumentLoader<F> {
    /// Finds the file of an asset GUID.
    locate: F,
    synthesize: Option<Synthesizer>,
    postprocess: Option<Postprocessor>,
    prefabs: Mutex<PrefabCache>,
}

/// The expanded prefabs kept for reuse, least recently used first out once their documents pass
/// [`PREFAB_CACHE_BYTES`]: a nested prefab is expanded once per burst of loads, while a project's
/// hundreds of prefabs do not all stay in memory (a large project kept 500 MB).
#[derive(Default)]
struct PrefabCache {
    entries: HashMap<Guid, (Arc<Vec<Document>>, Arc<Vec<Guid>>, usize, u64)>,
    /// Variants found to have a missing parent: they do not load (until the content changes).
    missing: std::collections::HashSet<Guid>,
    bytes: usize,
    clock: u64,
    /// Monotonic counter incremented on every `clear()` so in-flight background expansions cannot
    /// insert stale results after an invalidation.
    generation: u64,
}

/// The budget of [`PrefabCache`], in heap bytes of documents.
pub const PREFAB_CACHE_BYTES: usize = 16 << 20;

impl PrefabCache {
    fn get(&mut self, guid: &Guid) -> Option<(Arc<Vec<Document>>, Arc<Vec<Guid>>)> {
        self.clock += 1;
        let clock = self.clock;
        self.entries.get_mut(guid).map(|(docs, deps, _, used)| {
            *used = clock;
            (docs.clone(), deps.clone())
        })
    }

    fn insert(&mut self, guid: Guid, docs: Arc<Vec<Document>>, deps: Arc<Vec<Guid>>) {
        let size = documents_size(&docs);
        self.clock += 1;
        if let Some((_, _, old, _)) = self.entries.insert(guid, (docs, deps, size, self.clock)) {
            self.bytes -= old;
        }
        self.bytes += size;
        while self.bytes > PREFAB_CACHE_BYTES && self.entries.len() > 1 {
            let oldest = *self
                .entries
                .iter()
                .filter(|(g, _)| **g != guid)
                .min_by_key(|(_, (_, _, _, used))| *used)
                .map(|(g, _)| g)
                .unwrap();
            let (_, _, size, _) = self.entries.remove(&oldest).unwrap();
            self.bytes -= size;
        }
    }

    fn clear(&mut self) {
        self.entries.clear();
        self.missing.clear();
        self.bytes = 0;
        self.generation = self.generation.wrapping_add(1);
    }
}

/// The heap bytes of documents, roughly.
fn documents_size(docs: &[Document]) -> usize {
    docs.iter()
        .map(|d| d.body.heap_size() + d.type_name.capacity() + std::mem::size_of::<Document>())
        .sum()
}

/// Returned internally when a background load encounters an uncached prefab whose expansion
/// requires a main-thread callback (e.g. a ScriptedImporter or AssetPostprocessor).
#[derive(Debug)]
struct NeedsMainThread;

impl std::fmt::Display for NeedsMainThread {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("prefab expansion requires main thread")
    }
}

impl std::error::Error for NeedsMainThread {}

impl<F> DocumentLoader<F>
where
    F: Fn(Guid) -> Option<PathBuf> + Send + Sync,
{
    pub fn new(locate: F) -> Self {
        Self {
            locate,
            synthesize: None,
            postprocess: None,
            prefabs: Mutex::new(PrefabCache::default()),
        }
    }

    /// Expanded prefab sources pass through `postprocess` before they are used (and kept).
    pub fn with_postprocessor(mut self, postprocess: Postprocessor) -> Self {
        self.postprocess = Some(postprocess);
        self
    }

    /// The expanded documents of a prefab source without its own postprocessing (the prefabs it
    /// nests have theirs): what the postprocessors are given. Not kept.
    pub fn prefab_unprocessed(&self, guid: Guid) -> Result<Vec<Document>> {
        let mut stack = Vec::new();
        self.expand(guid, &mut stack, None)
            .map(|(_, docs, _, _)| docs)
    }

    fn expand(
        &self,
        guid: Guid,
        stack: &mut Vec<Guid>,
        allow_callbacks: Option<&(dyn Fn(Guid, &std::path::Path) -> bool + Send + Sync)>,
    ) -> Result<(PathBuf, Vec<Document>, Vec<Guid>, bool)> {
        let Some(file) = (self.locate)(guid) else {
            return Err(MissingPrefab(format!("no asset has guid {guid}")).into());
        };
        if let Some(check) = allow_callbacks
            && !check(guid, &file)
        {
            return Err(NeedsMainThread.into());
        }
        let synthesized = self.synthesize.as_ref().and_then(|s| s(guid, &file));
        let is_prefab = synthesized.is_none() && is_prefab_file(&file);
        let docs = match synthesized {
            Some(docs) => docs.with_context(|| format!("importing {}", file.display()))?,
            None => read_documents(&file)?,
        };
        let tracker = DepTracker::new(self, allow_callbacks);
        stack.push(guid);
        let expanded = flatten_owned(docs, &tracker, stack);
        stack.pop();
        let mut expanded = expanded.with_context(|| format!("expanding {}", file.display()))?;
        if is_prefab && !root_is_missing_prefab(&expanded) {
            name_prefab_root(&mut expanded, &file);
        }
        Ok((file, expanded, tracker.into_deps(), is_prefab))
    }

    /// Prefab sources that are not YAML files (models) come from `synthesize`.
    pub fn with_synthesizer(mut self, synthesize: Synthesizer) -> Self {
        self.synthesize = Some(synthesize);
        self
    }

    /// The expanded documents of a scene, prefab or asset file.
    pub fn load(&self, file: &std::path::Path) -> Result<Vec<Document>> {
        self.load_with_deps(file).map(|(docs, _)| docs)
    }

    /// The expanded documents of a scene, prefab or asset file, along with the deduplicated list
    /// of every transitive prefab GUID requested while expanding it (including missing prefabs).
    pub fn load_with_deps(&self, file: &std::path::Path) -> Result<(Vec<Document>, Vec<Guid>)> {
        self.load_with_deps_inner(file, None)
    }

    /// Like [`Self::load_with_deps`], but returns `Ok(None)` without invoking callbacks if any
    /// uncached transitive prefab fails the `can_expand_off_main_thread` predicate.
    pub fn try_load_with_deps_off_main(
        &self,
        file: &std::path::Path,
        can_expand_off_main_thread: &(dyn Fn(Guid, &std::path::Path) -> bool + Send + Sync),
    ) -> Result<Option<(Vec<Document>, Vec<Guid>)>> {
        match self.load_with_deps_inner(file, Some(can_expand_off_main_thread)) {
            Ok(pair) => Ok(Some(pair)),
            Err(err) if err.chain().any(|e| e.is::<NeedsMainThread>()) => Ok(None),
            Err(err) => Err(err),
        }
    }

    fn load_with_deps_inner(
        &self,
        file: &std::path::Path,
        allow_callbacks: Option<&(dyn Fn(Guid, &std::path::Path) -> bool + Send + Sync)>,
    ) -> Result<(Vec<Document>, Vec<Guid>)> {
        let docs = read_documents(file)?;
        let mut stack = Vec::new();
        let tracker = DepTracker::new(self, allow_callbacks);
        let mut expanded = flatten_owned(docs, &tracker, &mut stack)
            .with_context(|| format!("expanding {}", file.display()))?;
        let deps = tracker.into_deps();
        let prefab = is_prefab_file(file);
        if prefab && root_is_missing_prefab(&expanded) {
            tracing::warn!(
                "{}: the prefab's root is an instance of a missing prefab; it has no objects",
                file.display()
            );
            return Ok((Vec::new(), deps));
        }
        if prefab {
            name_prefab_root(&mut expanded, file);
        }
        Ok((expanded, deps))
    }

    /// Returns true if `guid` is currently present in the in-memory expanded prefab cache.
    pub fn is_prefab_cached(&self, guid: Guid) -> bool {
        let prefabs = self.prefabs.lock().unwrap();
        prefabs.entries.contains_key(&guid) || prefabs.missing.contains(&guid)
    }

    /// Returns true if `guid` was recorded as a variant whose parent prefab is missing.
    pub fn is_prefab_missing(&self, guid: Guid) -> bool {
        self.prefabs.lock().unwrap().missing.contains(&guid)
    }

    fn prefab_with_deps(
        &self,
        guid: Guid,
        stack: &mut Vec<Guid>,
        allow_callbacks: Option<&(dyn Fn(Guid, &std::path::Path) -> bool + Send + Sync)>,
    ) -> Result<(Arc<Vec<Document>>, Arc<Vec<Guid>>)> {
        let generation = {
            let mut prefabs = self.prefabs.lock().unwrap();
            if let Some(cached) = prefabs.get(&guid) {
                return Ok(cached);
            }
            if prefabs.missing.contains(&guid) {
                return Err(MissingPrefab(format!("prefab {guid} is missing")).into());
            }
            prefabs.generation
        };
        let (file, mut expanded, deps, is_prefab) = self.expand(guid, stack, allow_callbacks)?;
        if root_is_missing_prefab(&expanded) {
            let mut prefabs = self.prefabs.lock().unwrap();
            if prefabs.generation == generation {
                prefabs.missing.insert(guid);
            } else if allow_callbacks.is_some() {
                return Err(NeedsMainThread.into());
            }
            return Err(MissingPrefab(format!(
                "{}: the prefab's root is an instance of a missing prefab",
                file.display()
            ))
            .into());
        }
        if (is_prefab || !is_prefab_file(&file))
            && let Some(postprocess) = self.postprocess.as_ref()
        {
            if let Some(pred) = allow_callbacks {
                // Off-main expansions never invoke postprocessor callbacks (even if a postprocessor
                // flag toggles concurrently); bail to main thread whenever the predicate rejects.
                if !pred(guid, &file) {
                    return Err(NeedsMainThread.into());
                }
            } else if let Some(postprocessed) = postprocess(guid, &file, &expanded) {
                expanded =
                    postprocessed.with_context(|| format!("postprocessing {}", file.display()))?;
                if is_prefab {
                    name_prefab_root(&mut expanded, &file);
                }
            }
        }
        expanded.shrink_to_fit();
        for d in &mut expanded {
            d.shrink_to_fit();
        }
        let expanded = Arc::new(expanded);
        let deps = Arc::new(deps);
        {
            let mut prefabs = self.prefabs.lock().unwrap();
            if prefabs.generation == generation {
                prefabs.insert(guid, expanded.clone(), deps.clone());
            } else if allow_callbacks.is_some() {
                return Err(NeedsMainThread.into());
            }
        }
        Ok((expanded, deps))
    }

    /// The expanded prefabs kept: how many, and their documents' heap bytes (roughly).
    pub fn cached_prefabs(&self) -> (usize, usize) {
        let prefabs = self.prefabs.lock().unwrap();
        (prefabs.entries.len(), prefabs.bytes)
    }

    /// Forgets expanded prefabs (after a content change).
    pub fn invalidate(&self, guid: Option<Guid>) {
        let mut prefabs = self.prefabs.lock().unwrap();
        match guid {
            // A prefab change can affect every prefab nesting it; drop all to stay correct.
            Some(_) | None => prefabs.clear(),
        }
    }
}

struct DepTracker<'a, F> {
    loader: &'a DocumentLoader<F>,
    allow_callbacks: Option<&'a (dyn Fn(Guid, &std::path::Path) -> bool + Send + Sync)>,
    deps: Mutex<Vec<Guid>>,
}

impl<'a, F> DepTracker<'a, F> {
    fn new(
        loader: &'a DocumentLoader<F>,
        allow_callbacks: Option<&'a (dyn Fn(Guid, &std::path::Path) -> bool + Send + Sync)>,
    ) -> Self {
        Self {
            loader,
            allow_callbacks,
            deps: Mutex::new(Vec::new()),
        }
    }

    fn record(&self, guid: Guid) {
        let mut deps = self.deps.lock().unwrap();
        if !deps.contains(&guid) {
            deps.push(guid);
        }
    }

    fn into_deps(self) -> Vec<Guid> {
        self.deps.into_inner().unwrap()
    }
}

impl<F> PrefabSource for DepTracker<'_, F>
where
    F: Fn(Guid) -> Option<PathBuf> + Send + Sync,
{
    fn prefab(&self, guid: Guid, stack: &mut Vec<Guid>) -> Result<Arc<Vec<Document>>> {
        self.record(guid);
        let (docs, child_deps) = self
            .loader
            .prefab_with_deps(guid, stack, self.allow_callbacks)?;
        if !child_deps.is_empty() {
            let mut deps = self.deps.lock().unwrap();
            for &g in child_deps.iter() {
                if !deps.contains(&g) {
                    deps.push(g);
                }
            }
        }
        Ok(docs)
    }
}

impl<F> PrefabSource for DocumentLoader<F>
where
    F: Fn(Guid) -> Option<PathBuf> + Send + Sync,
{
    fn prefab(&self, guid: Guid, stack: &mut Vec<Guid>) -> Result<Arc<Vec<Document>>> {
        self.prefab_with_deps(guid, stack, None)
            .map(|(docs, _)| docs)
    }
}

fn is_prefab_file(file: &std::path::Path) -> bool {
    file.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("prefab"))
}

/// Names a `.prefab` asset's root `GameObject` after the asset file's stem, matching how the
/// Unity 6000.0.71f1 Editor's PrefabImporter names the imported main object (tests/projects/prefabrootname,
/// tests/projects/scenesave prefab-dirty-saves).
fn name_prefab_root(docs: &mut [Document], file: &std::path::Path) {
    let Some(stem) = file.file_stem().and_then(|s| s.to_str()) else {
        return;
    };
    if stem.is_empty() {
        return;
    }
    let transform_ids: std::collections::HashSet<i64> = docs
        .iter()
        .filter(|d| !d.stripped && (d.class_id == 4 || d.class_id == 224))
        .map(|d| d.file_id)
        .collect();
    let game_object_ids: std::collections::HashSet<i64> = docs
        .iter()
        .filter(|d| !d.stripped && d.class_id == 1)
        .map(|d| d.file_id)
        .collect();
    let mut best_root: Option<(i64, usize, i64)> = None;
    let mut non_root_gos = std::collections::HashSet::new();
    for (idx, doc) in docs.iter().enumerate() {
        if doc.stripped || (doc.class_id != 4 && doc.class_id != 224) {
            continue;
        }
        let go_id = doc
            .body
            .get("m_GameObject")
            .and_then(|v| v.get("fileID"))
            .and_then(unbound_yaml::Value::as_i64)
            .unwrap_or(0);
        let father_id = doc
            .body
            .get("m_Father")
            .and_then(|v| v.get("fileID"))
            .and_then(unbound_yaml::Value::as_i64)
            .unwrap_or(0);
        if father_id != 0 && transform_ids.contains(&father_id) {
            non_root_gos.insert(go_id);
            continue;
        }
        if !game_object_ids.contains(&go_id) {
            continue;
        }
        let order = doc
            .body
            .get("m_RootOrder")
            .and_then(unbound_yaml::Value::as_i64)
            .unwrap_or(0);
        let candidate = (order, idx, go_id);
        if best_root.is_none_or(|b| (candidate.0, candidate.1) < (b.0, b.1)) {
            best_root = Some(candidate);
        }
    }
    let root_go_id = best_root.map(|(_, _, id)| id).or_else(|| {
        docs.iter()
            .find(|d| !d.stripped && d.class_id == 1 && !non_root_gos.contains(&d.file_id))
            .map(|d| d.file_id)
    });
    let Some(root_go_id) = root_go_id else {
        return;
    };
    if let Some(root_doc) = docs
        .iter_mut()
        .find(|d| !d.stripped && d.class_id == 1 && d.file_id == root_go_id)
        && let Some(map) = root_doc.body.as_map_mut()
    {
        map.insert("m_Name", unbound_yaml::Value::Scalar(stem.to_string()));
    }
}

pub fn read_documents(file: &std::path::Path) -> Result<Vec<Document>> {
    let text =
        std::fs::read_to_string(file).with_context(|| format!("reading {}", file.display()))?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    if !text.starts_with("%YAML") {
        anyhow::bail!(
            "{} is not in Unity's text serialization (binary assets are not supported)",
            file.display()
        );
    }
    unbound_yaml::parse_documents(text).with_context(|| format!("parsing {}", file.display()))
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod cache_tests {
    use super::*;
    use unbound_yaml::Value;

    fn docs(bytes: usize) -> Arc<Vec<Document>> {
        Arc::new(vec![Document {
            class_id: 1,
            file_id: 1,
            stripped: false,
            type_name: String::new(),
            body: Value::Scalar("x".repeat(bytes)),
        }])
    }

    #[test]
    fn the_prefab_cache_drops_the_least_recently_used_past_its_budget() {
        let mut cache = PrefabCache::default();
        let guid = |n: u8| Guid::parse(&format!("{n:032x}")).unwrap();
        let no_deps = Arc::new(Vec::new());
        cache.insert(guid(1), docs(PREFAB_CACHE_BYTES / 2), no_deps.clone());
        cache.insert(guid(2), docs(PREFAB_CACHE_BYTES / 3), no_deps.clone());
        assert!(cache.get(&guid(1)).is_some()); // 1 is now the most recent
        cache.insert(guid(3), docs(PREFAB_CACHE_BYTES / 3), no_deps.clone());
        assert!(cache.get(&guid(2)).is_none());
        assert!(cache.get(&guid(1)).is_some() && cache.get(&guid(3)).is_some());
        assert!(cache.bytes <= PREFAB_CACHE_BYTES);
        // One prefab over the budget alone still stays (it is being used).
        cache.insert(guid(4), docs(PREFAB_CACHE_BYTES * 2), no_deps);
        assert!(cache.get(&guid(4)).is_some());
        assert_eq!(cache.entries.len(), 1);
    }

    #[test]
    fn prefab_root_is_named_after_file_stem_on_load_expand_and_postprocess() {
        let dir =
            std::env::temp_dir().join(format!("unbound-prefab-root-name-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let plain_yaml = "\
%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!1 &100
GameObject:
  m_Component:
  - component: {fileID: 200}
  m_Name: OriginalRoot
--- !u!4 &200
Transform:
  m_GameObject: {fileID: 100}
  m_Children:
  - {fileID: 201}
  m_Father: {fileID: 0}
--- !u!1 &101
GameObject:
  m_Component:
  - component: {fileID: 201}
  m_Name: ChildObj
--- !u!4 &201
Transform:
  m_GameObject: {fileID: 101}
  m_Children: []
  m_Father: {fileID: 200}
";
        let plain_path = dir.join("Dot.Space Name.prefab");
        std::fs::write(&plain_path, plain_yaml).unwrap();

        let plain_guid = Guid::parse("11111111111111111111111111111101").unwrap();
        let variant_guid = Guid::parse("11111111111111111111111111111102").unwrap();
        let variant_yaml = format!(
            "\
%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!1001 &500
PrefabInstance:
  m_Modification:
    m_TransformParent: {{fileID: 0}}
    m_Modifications:
    - target: {{fileID: 100, guid: {plain_guid}, type: 3}}
      propertyPath: m_Name
      value: OldVariantName
      objectReference: {{fileID: 0}}
    m_RemovedComponents: []
    m_RemovedGameObjects: []
    m_AddedGameObjects: []
    m_AddedComponents: []
  m_SourcePrefab: {{fileID: 100100000, guid: {plain_guid}, type: 3}}
"
        );
        let variant_path = dir.join("RenamedVariant.prefab");
        std::fs::write(&variant_path, &variant_yaml).unwrap();

        let scene_yaml = format!(
            "\
%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!1 &10
GameObject:
  m_Component:
  - component: {{fileID: 20}}
  m_Name: SceneOwnRoot
--- !u!4 &20
Transform:
  m_GameObject: {{fileID: 10}}
  m_Children: []
  m_Father: {{fileID: 0}}
--- !u!1001 &600
PrefabInstance:
  m_Modification:
    m_TransformParent: {{fileID: 0}}
    m_Modifications: []
    m_RemovedComponents: []
    m_RemovedGameObjects: []
    m_AddedGameObjects: []
    m_AddedComponents: []
  m_SourcePrefab: {{fileID: 100100000, guid: {plain_guid}, type: 3}}
--- !u!1001 &601
PrefabInstance:
  m_Modification:
    m_TransformParent: {{fileID: 0}}
    m_Modifications: []
    m_RemovedComponents: []
    m_RemovedGameObjects: []
    m_AddedGameObjects: []
    m_AddedComponents: []
  m_SourcePrefab: {{fileID: 100100000, guid: {variant_guid}, type: 3}}
--- !u!1001 &602
PrefabInstance:
  m_Modification:
    m_TransformParent: {{fileID: 0}}
    m_Modifications:
    - target: {{fileID: 100, guid: {plain_guid}, type: 3}}
      propertyPath: m_Name
      value: ExplicitSceneName
      objectReference: {{fileID: 0}}
    m_RemovedComponents: []
    m_RemovedGameObjects: []
    m_AddedGameObjects: []
    m_AddedComponents: []
  m_SourcePrefab: {{fileID: 100100000, guid: {plain_guid}, type: 3}}
"
        );
        let scene_path = dir.join("TestScene.unity");
        std::fs::write(&scene_path, &scene_yaml).unwrap();

        let p_plain = plain_path.clone();
        let p_var = variant_path.clone();
        let loader = DocumentLoader::new(move |g| {
            if g == plain_guid {
                Some(p_plain.clone())
            } else if g == variant_guid {
                Some(p_var.clone())
            } else {
                None
            }
        })
        .with_postprocessor(Box::new(|_guid, _path, expanded| {
            let mut changed = expanded.to_vec();
            for doc in &mut changed {
                if doc.class_id == 1
                    && let Some(map) = doc.body.as_map_mut()
                    && map.get("m_Name").and_then(Value::as_str) == Some("Dot.Space Name")
                {
                    map.insert("m_Name", Value::Scalar("PostRenamed".into()));
                }
            }
            Some(Ok(changed))
        }));

        // Direct load of plain prefab renames root only, leaves child untouched.
        let loaded = loader.load(&plain_path).unwrap();
        let names: HashMap<i64, &str> = loaded
            .iter()
            .filter(|d| d.class_id == 1)
            .map(|d| (d.file_id, d.body.get("m_Name").unwrap().as_str().unwrap()))
            .collect();
        assert_eq!(names[&100], "Dot.Space Name");
        assert_eq!(names[&101], "ChildObj");

        // Variant load renames expanded root to variant's file stem.
        let variant_loaded = loader.load(&variant_path).unwrap();
        let v_root = variant_loaded
            .iter()
            .find(|d| d.class_id == 1 && d.file_id == (500 ^ 100))
            .unwrap();
        assert_eq!(
            v_root.body.get("m_Name").and_then(Value::as_str),
            Some("RenamedVariant")
        );

        // Scene load keeps its own root name, inherits renamed prefab & variant roots when
        // unoverridden (even if postprocess renamed the root), and honors explicit m_Name mods.
        let scene_loaded = loader.load(&scene_path).unwrap();
        let scene_go_names: Vec<&str> = scene_loaded
            .iter()
            .filter(|d| d.class_id == 1)
            .filter_map(|d| d.body.get("m_Name").and_then(Value::as_str))
            .collect();
        assert!(scene_go_names.contains(&"SceneOwnRoot"));
        assert!(scene_go_names.contains(&"Dot.Space Name"));
        assert!(scene_go_names.contains(&"RenamedVariant"));
        assert!(scene_go_names.contains(&"ExplicitSceneName"));
        assert!(!scene_go_names.contains(&"OriginalRoot"));
        assert!(!scene_go_names.contains(&"PostRenamed"));

        // A .prefab file overridden by a ScriptedImporter (synthesized) keeps its custom root name
        // even when a prefab postprocessor is registered.
        let custom_guid = Guid::parse("cccccccccccccccccccccccccccccccc").unwrap();
        let custom_path = dir.join("CustomOverride.prefab");
        let p_custom = custom_path.clone();
        let synth_loader = DocumentLoader::new(move |g| {
            if g == custom_guid {
                Some(p_custom.clone())
            } else {
                None
            }
        })
        .with_synthesizer(Box::new(|_guid, _path| {
            let docs = unbound_yaml::parse_documents(
                "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n\
                 --- !u!1 &100\nGameObject:\n  m_Name: CustomImporterName\n\
                 --- !u!4 &200\nTransform:\n  m_GameObject: {fileID: 100}\n  m_Children: []\n  m_Father: {fileID: 0}\n",
            )
            .unwrap();
            Some(Ok(docs))
        }))
        .with_postprocessor(Box::new(|_guid, _path, expanded| {
            Some(Ok(expanded.to_vec()))
        }));
        let synth_docs = synth_loader.prefab(custom_guid, &mut Vec::new()).unwrap();
        let synth_root = synth_docs.iter().find(|d| d.class_id == 1).unwrap();
        assert_eq!(
            synth_root.body.get("m_Name").and_then(Value::as_str),
            Some("CustomImporterName")
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
