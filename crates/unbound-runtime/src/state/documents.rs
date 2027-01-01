use super::*;

/// Returns true when `key` is an absolute filesystem path on POSIX or Windows
/// (`/foo`, `C:\foo`, `C:/foo`, `\\server\share\foo`, `\\?\C:\foo`), as opposed to a
/// Unity project-relative path (`Assets/...`, `Packages/...`), GUID, or prefixed key.
pub(crate) fn is_absolute_filesystem_path(key: &str) -> bool {
    if Path::new(key).is_absolute()
        || key.starts_with('/')
        || (key.starts_with("\\\\") && key.len() > 2)
    {
        return true;
    }
    let bytes = key.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/')
}

/// Resolves a document key (32-hex GUID, absolute filesystem path, or project-relative
/// asset path) to its file on disk and optional asset GUID.
pub(super) fn resolve_document_key(db: &AssetDb, key: &str) -> Option<(PathBuf, Option<Guid>)> {
    if let Some(guid) = Guid::parse(key) {
        db.by_guid(guid).map(|a| (a.file.clone(), Some(a.guid)))
    } else if is_absolute_filesystem_path(key) {
        Some((PathBuf::from(key), None))
    } else {
        db.by_path(key).map(|a| (a.file.clone(), Some(a.guid)))
    }
}

/// The expanded documents of a file named by an `Assets/...` path, a 32-hex GUID or an
/// absolute path, encoded for the managed side.
pub fn load_documents(key: &str) -> Result<Vec<u8>> {
    let s = state();
    if let Some(pack) = &s.standalone_pack {
        return pack.load_documents(key);
    }
    if let Some((file_id, target)) = unbound_scene::parse_subdoc_key(key) {
        let (file, guid) =
            resolve_document_key(&s.db(), target).with_context(|| format!("no asset {target}"))?;
        if let Some(guid) = guid
            && file.extension().and_then(|e| e.to_str()).is_some_and(|e| {
                unbound_assets::model::EXTENSIONS.contains(&e.to_ascii_lowercase().as_str())
            })
        {
            use unbound_scene::PrefabSource;
            let docs = s.loader.prefab(guid, &mut Vec::new())?;
            let guid_str = guid.to_string();
            if let Some(doc) = docs.iter().find(|d| {
                d.file_id == file_id
                    && unbound_scene::is_standalone_model_subasset_doc(d, Some(&guid_str))
            }) {
                return Ok(unbound_scene::encode_documents(std::slice::from_ref(doc)));
            }
        }
        return Ok(unbound_scene::empty_uyb2());
    }
    if let Some(inner) = key.strip_prefix("offmain:") {
        return load_documents_off_main(s, inner);
    }
    if let Some(guid) = key.strip_prefix("meta:") {
        return load_importer_settings(guid);
    }
    if let Some(bundle) = key.strip_prefix("bundle:") {
        return crate::bundles::documents(bundle);
    }
    // A model or prefab as its postprocessors get it: expanded, without their changes.
    if let Some(guid) = key.strip_prefix("raw:") {
        let guid = Guid::parse(guid).context("bad guid")?;
        let docs = s.loader.prefab_unprocessed(guid)?;
        return Ok(unbound_scene::encode_documents(&docs));
    }
    let (file, guid) =
        resolve_document_key(&s.db(), key).with_context(|| format!("no asset {key}"))?;
    // A model loads as the prefab it imports to.
    if let Some(guid) = guid
        && file.extension().and_then(|e| e.to_str()).is_some_and(|e| {
            unbound_assets::model::EXTENSIONS.contains(&e.to_ascii_lowercase().as_str())
        })
    {
        use unbound_scene::PrefabSource;
        let docs = s.loader.prefab(guid, &mut Vec::new())?;
        return Ok(unbound_scene::encode_documents(&docs));
    }
    // A model format Unbound does not import (and no ScriptedImporter takes) fails as such: it
    // is no text asset.
    let asset_path = guid.and_then(|g| s.db().by_guid(g).map(|a| a.path.clone()));
    if let Some(reason) = unbound_assets::model::unsupported_format(&file)
        && effective_scripted_importer(s, asset_path.as_deref(), &file).is_none()
    {
        return Err(anyhow::anyhow!("{}: {reason}", file.display()));
    }
    // A binary asset (TerrainData, NavMeshData, ...) reads by its type trees and caches its
    // encoded YBinary documents in the import cache keyed by source content hash.
    if file
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("asset"))
        && is_binary_asset_file(&file)?
    {
        match load_binary_asset_documents(&s.imports, &file) {
            Ok(encoded) => return Ok(encoded),
            Err(err) if err.is::<NotBinarySerializedFile>() => {}
            Err(err) => return Err(err),
        }
    }
    load_yaml_documents_cached(s, &file)
}

/// Reads up to 64 leading bytes and the file length, retrying `EINTR` and short reads until 64
/// bytes or EOF so binary header probes do not misclassify partial reads.
pub(super) fn read_header_prefix(file: &Path) -> Result<(u64, [u8; 64], usize)> {
    use std::io::{ErrorKind, Read};
    let mut f = std::fs::File::open(file).with_context(|| format!("reading {}", file.display()))?;
    let size = f
        .metadata()
        .with_context(|| format!("reading {}", file.display()))?
        .len();
    let mut head = [0u8; 64];
    let mut filled = 0;
    while filled < head.len() {
        match f.read(&mut head[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(e).with_context(|| format!("reading {}", file.display())),
        }
    }
    Ok((size, head, filled))
}

/// Checks whether `file` starts with a Unity binary SerializedFile header by reading only its
/// leading 64 bytes (avoiding a redundant full-file read on YAML `.asset` files).
pub(crate) fn is_binary_asset_file(file: &Path) -> Result<bool> {
    let (size, head, n) = read_header_prefix(file)?;
    Ok(unbound_assets::serialized::looks_like_binary_header(
        &head[..n],
        size,
    ))
}

/// Marker error returned when a file passed the 64-byte header probe but is not a valid Unity
/// binary `SerializedFile`, allowing callers to fall back to the YAML loader without swallowing
/// genuine binary deserialization errors.
#[derive(Debug)]
pub(crate) struct NotBinarySerializedFile;

impl std::fmt::Display for NotBinarySerializedFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("not a binary serialized file")
    }
}

impl std::error::Error for NotBinarySerializedFile {}

/// Raw byte buffer encoded via serde's byte-slice path for fast postcard serialization.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RawBytes(pub(crate) Vec<u8>);

impl serde::Serialize for RawBytes {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_bytes(&self.0)
    }
}

impl<'de> serde::Deserialize<'de> for RawBytes {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        struct Visitor;
        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = RawBytes;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("byte buffer")
            }
            fn visit_bytes<E: serde::de::Error>(
                self,
                v: &[u8],
            ) -> std::result::Result<Self::Value, E> {
                Ok(RawBytes(v.to_vec()))
            }
            fn visit_byte_buf<E: serde::de::Error>(
                self,
                v: Vec<u8>,
            ) -> std::result::Result<Self::Value, E> {
                Ok(RawBytes(v))
            }
        }
        deserializer.deserialize_byte_buf(Visitor)
    }
}

/// Content-addressed importer caching pre-encoded `YBinary` bytes of binary `.asset` files.
pub(crate) struct BinaryAssetDocsImporter;

impl unbound_assets::Importer for BinaryAssetDocsImporter {
    type Output = RawBytes;
    const KIND: &'static str = "binary-docs";
    const VERSION: u32 = 1;

    fn options_key(&self) -> String {
        format!(
            "uyb{}-docs{}",
            unbound_scene::BINARY_FORMAT_VERSION,
            unbound_assets::serialized::DOCUMENTS_FORMAT_VERSION
        )
    }

    fn is_cache_valid(&self, output: &RawBytes) -> bool {
        output.0.starts_with(unbound_scene::BINARY_MAGIC)
    }

    fn import(&self, source: &Path, bytes: &[u8], _meta: &unbound_yaml::Value) -> Result<RawBytes> {
        if !unbound_assets::serialized::is_binary(bytes) {
            return Err(NotBinarySerializedFile.into());
        }
        let docs = unbound_assets::serialized::documents(bytes)
            .with_context(|| format!("reading {}", source.display()))?;
        Ok(RawBytes(unbound_scene::encode_documents(&docs)))
    }
}

pub(super) fn load_binary_asset_documents(cache: &AssetCache, file: &Path) -> Result<Vec<u8>> {
    let encoded = cache.get_or_import(&BinaryAssetDocsImporter, file, Path::new(""))?;
    Ok(Arc::try_unwrap(encoded)
        .map(|raw| raw.0)
        .unwrap_or_else(|shared| shared.0.clone()))
}

/// Cache kind for pre-flattened YAML scenes, prefabs, and large `.asset` documents encoded as
/// `YBinary`.
pub(crate) const YAML_DOCS_CACHE_KIND: &str = "yaml-docs";
/// Session-scoped on-disk cache kind for scenes whose prefab/model dependencies invoke active
/// postprocessors or scripted importers; overwritten per file path and validated by
/// `session_nonce` + `postprocess_key` + `root_hash` + dep hashes so zero extra RAM is retained
/// and fresh processes always run first-load postprocessors.
pub(super) const YAML_DOCS_SESSION_CACHE_KIND: &str = "yaml-docs-session";
/// Bump whenever [`CachedYamlMeta`] layout, flattening output, or invalidation rules change.
pub(super) const YAML_DOCS_FORMAT_VERSION: u32 = 11;
/// Minimum source file size (in bytes) for caching non-scene YAML files on disk.
pub(crate) const YAML_DOCS_MIN_CACHE_BYTES: u64 = 16 * 1024;

pub(super) fn next_session_nonce() -> u64 {
    static COUNTER: AtomicU64 = AtomicU64::new(1);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0u64, |d| d.as_nanos() as u64);
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id() as u64;
    let mixed = nanos ^ (pid.wrapping_mul(0x9E37_79B9_7F4A_7C15)) ^ (seq << 32);
    if mixed == 0 { 1 } else { mixed }
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct CachedMaskDep {
    pub(crate) guid: u128,
    pub(crate) path: Option<PathBuf>,
    pub(crate) hash: Option<[u8; 32]>,
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) enum CachedYamlDep {
    Prefab {
        guid: u128,
        path: PathBuf,
        hash: [u8; 32],
    },
    Model {
        guid: u128,
        path: PathBuf,
        entry_key: String,
        mask_deps: Vec<CachedMaskDep>,
    },
    SessionFile {
        guid: u128,
        path: PathBuf,
        hash: [u8; 32],
        meta_hash: Option<[u8; 32]>,
        scripted_importer: Option<(String, i64)>,
        model_entry_key: Option<String>,
        mask_deps: Vec<CachedMaskDep>,
    },
    Missing {
        guid: u128,
    },
}

/// Fast-read validation metadata stored in the uncompressed header of `yaml-docs` /
/// `yaml-docs-session` blobs (payload is [`RawBytes`]) and reused as the validation token for
/// the opt-in Play Mode decoded-document RAM cache.
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct CachedYamlMeta {
    pub(crate) root_hash: [u8; 32],
    pub(crate) deps: Vec<CachedYamlDep>,
    /// Present when `deps` includes at least one [`CachedYamlDep::Model`] or
    /// [`CachedYamlDep::SessionFile`]: captures the `ModelImporter` options key and `AssetDb`
    /// fingerprint used when synthesizing prefab documents.
    pub(crate) model_options_key: Option<String>,
    pub(crate) db_fingerprint: Option<[u8; 32]>,
    /// Present for session-scoped entries (`YAML_DOCS_SESSION_CACHE_KIND`).
    pub(crate) session_nonce: Option<u64>,
    /// Monotonic session epoch guarding in-memory import settings, prefab writes, postprocessors,
    /// and scripted importer registrations.
    pub(crate) session_epoch: Option<u64>,
    pub(crate) postprocess_key: Option<String>,
}

pub(super) fn yaml_docs_session_cache_key(file: &Path) -> String {
    // Canonicalize so the project view symlink path (`<UnboundDir>/View/Assets/...`) and the
    // real project path (`<ProjectRoot>/Assets/...`) share one session cache slot on Cycle 1.
    let canonical = std::fs::canonicalize(file).unwrap_or_else(|_| file.to_path_buf());
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"unbound-yaml-docs-session\0");
    hasher.update(&YAML_DOCS_FORMAT_VERSION.to_le_bytes());
    hasher.update(&unbound_scene::BINARY_FORMAT_VERSION.to_le_bytes());
    hasher.update(canonical.to_string_lossy().as_bytes());
    hasher.finalize().to_hex().to_string()
}

pub(super) fn is_prefab_file(file: &Path) -> bool {
    file.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("prefab"))
}

pub(crate) fn should_cache_yaml_file(file: &Path) -> bool {
    if file
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("unity"))
    {
        return true;
    }
    std::fs::metadata(file).is_ok_and(|m| m.len() >= YAML_DOCS_MIN_CACHE_BYTES)
}

/// Whether `file` may have an on-disk `yaml-docs` cache entry: scenes, files at or above
/// [`YAML_DOCS_MIN_CACHE_BYTES`], and `.prefab` files (whose variants can be small on disk yet
/// expand large base prefabs or models).
pub(crate) fn may_cache_yaml_file(file: &Path) -> bool {
    is_prefab_file(file) || should_cache_yaml_file(file)
}

pub(crate) fn yaml_docs_cache_key(file: &Path, root_hash: &[u8; 32]) -> String {
    yaml_docs_cache_key_with_version_and_identity(
        file,
        root_hash,
        YAML_DOCS_FORMAT_VERSION,
        unbound_source_identity::YAML_SCENE,
    )
}

pub(super) fn yaml_docs_cache_key_with_version_and_identity(
    file: &Path,
    root_hash: &[u8; 32],
    format_version: u32,
    source_identity: &str,
) -> String {
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"unbound-yaml-docs\0");
    hasher.update(&unbound_assets::IMPORTER_FORMAT_VERSION.to_le_bytes());
    hasher.update(
        &<unbound_assets::ModelImporter as unbound_assets::Importer>::VERSION.to_le_bytes(),
    );
    hasher.update(&format_version.to_le_bytes());
    hasher.update(&unbound_scene::BINARY_FORMAT_VERSION.to_le_bytes());
    hasher.update(&unbound_assets::serialized::DOCUMENTS_FORMAT_VERSION.to_le_bytes());
    hasher.update(source_identity.as_bytes());
    hasher.update(b"\0");
    hasher.update(unbound_source_identity::ASSET_IMPORTERS.as_bytes());
    hasher.update(b"\0");
    let is_prefab = file
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("prefab"));
    hasher.update(&[u8::from(is_prefab)]);
    if is_prefab && let Some(stem) = file.file_stem().and_then(|s| s.to_str()) {
        hasher.update(&(stem.len() as u64).to_le_bytes());
        hasher.update(stem.as_bytes());
    }
    hasher.update(root_hash);
    hasher.finalize().to_hex().to_string()
}

pub(super) fn collect_model_mask_deps_from_model(
    imports: &AssetCache,
    db: &AssetDb,
    model: &unbound_assets::ImportedModel,
) -> Vec<CachedMaskDep> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for clip in &model.clips {
        if let unbound_assets::model::ClipMask::Asset {
            guid: mask_guid_str,
            ..
        } = &clip.mask
            && let Some(mask_guid) = Guid::parse(mask_guid_str)
            && seen.insert(mask_guid)
        {
            match db.by_guid(mask_guid) {
                Some(mask_asset) => {
                    let hash = imports.content_hash_of(&mask_asset.file).ok();
                    out.push(CachedMaskDep {
                        guid: mask_guid.0,
                        path: Some(mask_asset.file.clone()),
                        hash,
                    });
                }
                None => out.push(CachedMaskDep {
                    guid: mask_guid.0,
                    path: None,
                    hash: None,
                }),
            }
        }
    }
    out
}

pub(super) fn collect_model_mask_deps(
    s: &RuntimeState,
    db: &AssetDb,
    guid: Guid,
    file: &Path,
    meta_path: &Path,
) -> Option<Vec<CachedMaskDep>> {
    let model = s.models.lock_or_recover().get(guid).or_else(|| {
        s.imports
            .get_or_import(&s.model_importer, file, meta_path)
            .ok()
    })?;
    Some(collect_model_mask_deps_from_model(&s.imports, db, &model))
}

pub(super) fn mask_deps_valid_with(
    imports: &AssetCache,
    db: &AssetDb,
    mask_deps: &[CachedMaskDep],
) -> bool {
    for mask in mask_deps {
        match (&mask.path, db.by_guid(Guid(mask.guid))) {
            (None, None) => {}
            (Some(expected_path), Some(asset)) => {
                if asset.file != *expected_path {
                    return false;
                }
                if imports.content_hash_of(expected_path).ok() != mask.hash {
                    return false;
                }
            }
            _ => return false,
        }
    }
    true
}

pub(super) fn mask_deps_valid(s: &RuntimeState, db: &AssetDb, mask_deps: &[CachedMaskDep]) -> bool {
    mask_deps_valid_with(&s.imports, db, mask_deps)
}

/// Validates a persistent `yaml-docs` [`CachedYamlMeta`] header outside an active [`RuntimeState`]
/// (used by upfront pre-warming to verify warm cache entries in O(1) without decompressing).
pub(crate) fn cached_yaml_meta_valid_standalone(
    imports: &AssetCache,
    db: &AssetDb,
    model_importer: &unbound_assets::ModelImporter,
    db_fp: &[u8; 32],
    cached: &CachedYamlMeta,
    expected_root_hash: &[u8; 32],
) -> bool {
    if cached.root_hash != *expected_root_hash
        || cached.session_nonce.is_some()
        || cached.session_epoch.is_some()
        || cached.postprocess_key.is_some()
    {
        return false;
    }
    if let Some(expected_opts) = &cached.model_options_key {
        use unbound_assets::Importer;
        if model_importer.options_key() != *expected_opts {
            return false;
        }
    }
    if let Some(expected_fp) = cached.db_fingerprint
        && *db_fp != expected_fp
    {
        return false;
    }
    for dep in &cached.deps {
        match dep {
            CachedYamlDep::Prefab { guid, path, hash } => {
                let Some(asset) = db.by_guid(Guid(*guid)) else {
                    return false;
                };
                if asset.file != *path || asset.importer.as_deref() == Some("ScriptedImporter") {
                    return false;
                }
                if imports.content_hash_of(path).ok().as_ref() != Some(hash) {
                    return false;
                }
            }
            CachedYamlDep::Model {
                guid,
                path,
                entry_key,
                mask_deps,
            } => {
                let Some(asset) = db.by_guid(Guid(*guid)) else {
                    return false;
                };
                if asset.file != *path || asset.importer.as_deref() == Some("ScriptedImporter") {
                    return false;
                }
                let meta_path = PathBuf::from(format!("{}.meta", path.display()));
                if imports
                    .entry_key(model_importer, path, &meta_path)
                    .ok()
                    .as_deref()
                    != Some(entry_key.as_str())
                {
                    return false;
                }
                if !mask_deps_valid_with(imports, db, mask_deps) {
                    return false;
                }
            }
            CachedYamlDep::SessionFile { .. } => return false,
            CachedYamlDep::Missing { guid } => {
                if db.by_guid(Guid(*guid)).is_some() {
                    return false;
                }
            }
        }
    }
    true
}

/// Builds a persistent `yaml-docs` [`CachedYamlMeta`] header outside an active [`RuntimeState`]
/// for upfront pre-warming. Returns `None` if any dependency cannot be persistently cached (e.g.
/// scripted importers or missing prefab markers).
pub(crate) fn build_standalone_yaml_meta(
    imports: &AssetCache,
    db: &AssetDb,
    model_importer: &unbound_assets::ModelImporter,
    db_fp: [u8; 32],
    root_hash: [u8; 32],
    deps: &[Guid],
    is_prefab_missing: impl Fn(Guid) -> bool,
    lookup_model: impl Fn(Guid, &Path, &Path) -> Option<Arc<unbound_assets::ImportedModel>>,
) -> Option<CachedYamlMeta> {
    let mut cached_deps = Vec::with_capacity(deps.len());
    let mut has_model = false;
    for &guid in deps {
        if is_prefab_missing(guid) {
            return None;
        }
        match db.by_guid(guid) {
            None => cached_deps.push(CachedYamlDep::Missing { guid: guid.0 }),
            Some(asset) => {
                if asset.importer.as_deref() == Some("ScriptedImporter") {
                    return None;
                }
                if asset
                    .file
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("prefab"))
                {
                    let hash = imports.content_hash_of(&asset.file).ok()?;
                    cached_deps.push(CachedYamlDep::Prefab {
                        guid: guid.0,
                        path: asset.file.clone(),
                        hash,
                    });
                    continue;
                }
                let is_model = asset
                    .file
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| {
                        unbound_assets::model::EXTENSIONS.contains(&e.to_ascii_lowercase().as_str())
                    });
                if is_model {
                    let meta_path = PathBuf::from(format!("{}.meta", asset.file.display()));
                    let entry_key = imports
                        .entry_key(model_importer, &asset.file, &meta_path)
                        .ok()?;
                    let model = lookup_model(guid, &asset.file, &meta_path)?;
                    let mask_deps = collect_model_mask_deps_from_model(imports, db, &model);
                    has_model = true;
                    cached_deps.push(CachedYamlDep::Model {
                        guid: guid.0,
                        path: asset.file.clone(),
                        entry_key,
                        mask_deps,
                    });
                    continue;
                }
                // Non-prefab, non-model dependency (e.g. SpeedTree): leave for session runtime.
                return None;
            }
        }
    }
    use unbound_assets::Importer;
    Some(CachedYamlMeta {
        root_hash,
        deps: cached_deps,
        model_options_key: has_model.then(|| model_importer.options_key()),
        db_fingerprint: has_model.then_some(db_fp),
        session_nonce: None,
        session_epoch: None,
        postprocess_key: None,
    })
}

pub(super) fn cached_yaml_meta_valid(
    s: &RuntimeState,
    cached: &CachedYamlMeta,
    expected_root_hash: &[u8; 32],
) -> bool {
    if cached.root_hash != *expected_root_hash {
        return false;
    }
    if let Some(nonce) = cached.session_nonce
        && nonce != s.session_nonce
    {
        return false;
    }
    if let Some(epoch) = cached.session_epoch
        && epoch != s.session_yaml_epoch.load(Ordering::Acquire)
    {
        return false;
    }
    if let Some(expected_pp) = &cached.postprocess_key
        && crate::imported_prefabs::postprocessing_key() != *expected_pp
    {
        return false;
    }
    if let Some(expected_opts) = &cached.model_options_key {
        use unbound_assets::Importer;
        if s.model_importer.options_key() != *expected_opts {
            return false;
        }
    }
    if let Some(expected_fp) = cached.db_fingerprint
        && s.db_fingerprint() != expected_fp
    {
        return false;
    }
    cached_yaml_deps_valid(s, &cached.deps, cached.session_nonce.is_some())
}

pub(super) fn cached_yaml_deps_valid(
    s: &RuntimeState,
    deps: &[CachedYamlDep],
    session_scoped: bool,
) -> bool {
    if !session_scoped && !deps.is_empty() && crate::imported_prefabs::postprocesses_prefabs() {
        return false;
    }
    let db = s.db();
    for dep in deps {
        match dep {
            CachedYamlDep::Prefab { guid, path, hash } => {
                let Some(asset) = db.by_guid(Guid(*guid)) else {
                    return false;
                };
                if asset.file != *path {
                    return false;
                }
                if effective_scripted_importer(s, Some(&asset.path), &asset.file).is_some() {
                    return false;
                }
                if s.imports.content_hash_of(path).ok().as_ref() != Some(hash) {
                    return false;
                }
            }
            CachedYamlDep::Model {
                guid,
                path,
                entry_key,
                mask_deps,
            } => {
                if !session_scoped && crate::imported_prefabs::postprocesses_file(path) {
                    return false;
                }
                let Some(asset) = db.by_guid(Guid(*guid)) else {
                    return false;
                };
                if asset.file != *path {
                    return false;
                }
                if effective_scripted_importer(s, Some(&asset.path), &asset.file).is_some() {
                    return false;
                }
                let meta_path = PathBuf::from(format!("{}.meta", path.display()));
                if !session_scoped && s.imports.has_settings_override(&meta_path) {
                    return false;
                }
                if s.imports
                    .entry_key(&s.model_importer, path, &meta_path)
                    .ok()
                    .as_deref()
                    != Some(entry_key.as_str())
                {
                    return false;
                }
                if !mask_deps_valid(s, &db, mask_deps) {
                    return false;
                }
            }
            CachedYamlDep::SessionFile {
                guid,
                path,
                hash,
                meta_hash,
                scripted_importer,
                model_entry_key,
                mask_deps,
            } => {
                if !session_scoped {
                    return false;
                }
                let Some(asset) = db.by_guid(Guid(*guid)) else {
                    return false;
                };
                if asset.file != *path {
                    return false;
                }
                if effective_scripted_importer(s, Some(&asset.path), &asset.file)
                    != *scripted_importer
                {
                    return false;
                }
                if s.imports.content_hash_of(path).ok().as_ref() != Some(hash) {
                    return false;
                }
                let meta_path = PathBuf::from(format!("{}.meta", path.display()));
                if s.imports.effective_meta_hash(&meta_path) != *meta_hash {
                    return false;
                }
                if let Some(expected_key) = model_entry_key
                    && s.imports
                        .entry_key(&s.model_importer, path, &meta_path)
                        .ok()
                        .as_deref()
                        != Some(expected_key.as_str())
                {
                    return false;
                }
                if !mask_deps_valid(s, &db, mask_deps) {
                    return false;
                }
            }
            CachedYamlDep::Missing { guid } => {
                if db.by_guid(Guid(*guid)).is_some() {
                    return false;
                }
            }
        }
    }
    true
}

pub(super) fn build_cacheable_yaml_deps(
    s: &RuntimeState,
    deps: &[Guid],
) -> Option<(Vec<CachedYamlDep>, bool, bool)> {
    let pp_prefabs = crate::imported_prefabs::postprocesses_prefabs();
    let db = s.db();
    let mut out = Vec::with_capacity(deps.len());
    let mut has_model_or_session = false;
    let mut needs_session_scope = false;
    for &guid in deps {
        if s.loader.is_prefab_missing(guid) {
            return None;
        }
        match db.by_guid(guid) {
            None => out.push(CachedYamlDep::Missing { guid: guid.0 }),
            Some(asset) => {
                let scripted_importer =
                    effective_scripted_importer(s, Some(&asset.path), &asset.file);
                let is_scripted = scripted_importer.is_some();
                let is_plain_prefab = asset
                    .file
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("prefab"));
                if is_plain_prefab && !is_scripted && !pp_prefabs {
                    let hash = s.imports.content_hash_of(&asset.file).ok()?;
                    out.push(CachedYamlDep::Prefab {
                        guid: guid.0,
                        path: asset.file.clone(),
                        hash,
                    });
                    continue;
                }
                let is_model = asset
                    .file
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| {
                        unbound_assets::model::EXTENSIONS.contains(&e.to_ascii_lowercase().as_str())
                    });
                let meta_path = PathBuf::from(format!("{}.meta", asset.file.display()));
                let has_override = s.imports.has_settings_override(&meta_path);
                if is_model
                    && !is_scripted
                    && !has_override
                    && !crate::imported_prefabs::postprocesses_file(&asset.file)
                {
                    let entry_key = s
                        .imports
                        .entry_key(&s.model_importer, &asset.file, &meta_path)
                        .ok()?;
                    let mask_deps = collect_model_mask_deps(s, &db, guid, &asset.file, &meta_path)?;
                    has_model_or_session = true;
                    out.push(CachedYamlDep::Model {
                        guid: guid.0,
                        path: asset.file.clone(),
                        entry_key,
                        mask_deps,
                    });
                    continue;
                }
                // Postprocessed prefabs/models, in-memory `set_settings` overrides, and
                // scripted-importer prefabs are cached only in the session-scoped on-disk cache
                // (`YAML_DOCS_SESSION_CACHE_KIND`) so persistent `yaml-docs` is never poisoned.
                let hash = s.imports.content_hash_of(&asset.file).ok()?;
                let meta_hash = s.imports.effective_meta_hash(&meta_path);
                let (model_entry_key, mask_deps) = if is_model && !is_scripted {
                    let key = s
                        .imports
                        .entry_key(&s.model_importer, &asset.file, &meta_path)
                        .ok()?;
                    let masks = collect_model_mask_deps(s, &db, guid, &asset.file, &meta_path)?;
                    (Some(key), masks)
                } else {
                    (None, Vec::new())
                };
                has_model_or_session = true;
                needs_session_scope = true;
                out.push(CachedYamlDep::SessionFile {
                    guid: guid.0,
                    path: asset.file.clone(),
                    hash,
                    meta_hash,
                    scripted_importer,
                    model_entry_key,
                    mask_deps,
                });
            }
        }
    }
    Some((out, has_model_or_session, needs_session_scope))
}

pub(super) fn write_cached_yaml_docs(
    s: &RuntimeState,
    file: &Path,
    cache_key: &str,
    root_hash: [u8; 32],
    deps: &[Guid],
    encoded: &[u8],
) {
    let Some((cached_deps, has_model_or_session, needs_session_scope)) =
        build_cacheable_yaml_deps(s, deps)
    else {
        return;
    };
    use unbound_assets::Importer;
    let (kind, blob_key) = if needs_session_scope {
        (
            YAML_DOCS_SESSION_CACHE_KIND,
            yaml_docs_session_cache_key(file),
        )
    } else {
        (YAML_DOCS_CACHE_KIND, cache_key.to_string())
    };
    let meta = CachedYamlMeta {
        root_hash,
        deps: cached_deps,
        model_options_key: has_model_or_session.then(|| s.model_importer.options_key()),
        db_fingerprint: has_model_or_session.then(|| s.db_fingerprint()),
        session_nonce: needs_session_scope.then_some(s.session_nonce),
        session_epoch: needs_session_scope.then(|| s.session_yaml_epoch.load(Ordering::Acquire)),
        postprocess_key: needs_session_scope.then(crate::imported_prefabs::postprocessing_key),
    };
    let payload = RawBytes(encoded.to_vec());
    if let Err(e) = s
        .imports
        .put_keyed_blob_with_header(kind, &blob_key, &meta, &payload)
    {
        tracing::warn!("cannot cache yaml documents for {}: {e:#}", file.display());
    }
}

pub(super) fn read_valid_cached_yaml_meta(
    s: &RuntimeState,
    file: &Path,
    root_hash: &[u8; 32],
) -> Option<(CachedYamlMeta, &'static str, String)> {
    let cache_key = may_cache_yaml_file(file).then(|| yaml_docs_cache_key(file, root_hash))?;
    if let Some(meta) = s
        .imports
        .read_header::<CachedYamlMeta>(YAML_DOCS_CACHE_KIND, &cache_key)
        && cached_yaml_meta_valid(s, &meta, root_hash)
    {
        return Some((meta, YAML_DOCS_CACHE_KIND, cache_key));
    }
    let session_key = yaml_docs_session_cache_key(file);
    if let Some(meta) = s
        .imports
        .read_header::<CachedYamlMeta>(YAML_DOCS_SESSION_CACHE_KIND, &session_key)
        && cached_yaml_meta_valid(s, &meta, root_hash)
    {
        return Some((meta, YAML_DOCS_SESSION_CACHE_KIND, session_key));
    }
    None
}

pub(super) fn yaml_docs_stamp(s: &RuntimeState, request: &str) -> Result<String> {
    #[derive(Deserialize)]
    struct Request {
        path: String,
    }
    let r: Request = serde_json::from_str(request)?;
    let file = PathBuf::from(&r.path);
    let Ok(root_hash) = s.imports.content_hash_of(&file) else {
        return Ok(json!({ "token": serde_json::Value::Null }).to_string());
    };
    let Some((mut meta, _, _)) = read_valid_cached_yaml_meta(s, &file, &root_hash) else {
        return Ok(json!({ "token": serde_json::Value::Null }).to_string());
    };
    // Tag the returned RAM-cache token with the current session epoch even for persistent blobs
    // so in-memory import settings, prefab writes, postprocessors, or scripted importer updates
    // invalidate cached RAM documents immediately.
    if meta.session_epoch.is_none() {
        meta.session_epoch = Some(s.session_yaml_epoch.load(Ordering::Acquire));
    }
    match serde_json::to_string(&meta) {
        Ok(token) => Ok(json!({ "token": token }).to_string()),
        Err(_) => Ok(json!({ "token": serde_json::Value::Null }).to_string()),
    }
}

pub(super) fn yaml_docs_stamp_valid(s: &RuntimeState, request: &str) -> Result<String> {
    #[derive(Deserialize)]
    struct Request {
        path: String,
        token: String,
    }
    let r: Request = serde_json::from_str(request)?;
    let file = PathBuf::from(&r.path);
    let Ok(root_hash) = s.imports.content_hash_of(&file) else {
        return Ok(json!({ "valid": false }).to_string());
    };
    let Ok(meta) = serde_json::from_str::<CachedYamlMeta>(&r.token) else {
        return Ok(json!({ "valid": false }).to_string());
    };
    let valid = cached_yaml_meta_valid(s, &meta, &root_hash);
    Ok(json!({ "valid": valid }).to_string())
}

/// Loads encoded `YBinary` documents for a YAML scene/asset without invoking any main-thread
/// managed callbacks. Returns an empty buffer when a main-thread callback is still required.
pub(super) fn load_documents_off_main(s: &RuntimeState, key: &str) -> Result<Vec<u8>> {
    if key.starts_with("meta:") || key.starts_with("bundle:") || key.starts_with("raw:") {
        return Ok(Vec::new());
    }
    let db = s.db();
    let Some((file, _)) = resolve_document_key(&db, key) else {
        return Ok(Vec::new());
    };
    if !file.is_file() {
        return Ok(Vec::new());
    }
    if file.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        unbound_assets::model::EXTENSIONS.contains(&e.to_ascii_lowercase().as_str())
    }) {
        return Ok(Vec::new());
    }
    if file
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("asset"))
        && is_binary_asset_file(&file)?
    {
        match load_binary_asset_documents(&s.imports, &file) {
            Err(err) if err.is::<NotBinarySerializedFile>() => {}
            result => return result,
        }
    }
    Ok(load_yaml_documents_cached_inner(s, &file, true)?.unwrap_or_default())
}

pub(super) fn load_yaml_documents_cached(s: &RuntimeState, file: &Path) -> Result<Vec<u8>> {
    Ok(load_yaml_documents_cached_inner(s, file, false)?.unwrap_or_default())
}

pub(super) fn load_yaml_documents_cached_inner(
    s: &RuntimeState,
    file: &Path,
    off_main: bool,
) -> Result<Option<Vec<u8>>> {
    let may_cache = may_cache_yaml_file(file);
    let root_hash = may_cache
        .then(|| s.imports.content_hash_of(file).ok())
        .flatten();
    if let Some(root_hash) = root_hash
        && let Some(prefetched) = s
            .scene_prefetch
            .lock_or_recover()
            .take_documents(file, &root_hash)
        && prefetched_doc_deps_valid(s, &prefetched.deps)
    {
        if crate::imported_prefabs::preprocesses_prefabs() {
            if off_main {
                let any_pending = prefetched.deps.iter().any(|dep| {
                    matches!(
                        dep,
                        crate::scene_prefetch::PrefetchedDocDep::File { guid, path, .. }
                            if path
                                .extension()
                                .is_some_and(|e| e.eq_ignore_ascii_case("prefab"))
                                && !crate::imported_prefabs::is_prefab_preprocessed(*guid)
                    )
                });
                if any_pending {
                    return Ok(None);
                }
            } else {
                for dep in &prefetched.deps {
                    if let crate::scene_prefetch::PrefetchedDocDep::File { guid, path, .. } = dep
                        && path
                            .extension()
                            .is_some_and(|e| e.eq_ignore_ascii_case("prefab"))
                    {
                        crate::imported_prefabs::preprocess_prefab_if_needed(*guid);
                    }
                }
            }
        }
        return Ok(Some(prefetched.bytes));
    }
    if let Some(rh) = root_hash
        && let Some((meta, kind, blob_key)) = read_valid_cached_yaml_meta(s, file, &rh)
        && let Ok(encoded) = s.imports.get_blob::<RawBytes>(kind, &blob_key)
        && encoded.0.starts_with(unbound_scene::BINARY_MAGIC)
    {
        if crate::imported_prefabs::preprocesses_prefabs() {
            if off_main {
                let any_pending = meta.deps.iter().any(|dep| {
                    matches!(dep, CachedYamlDep::Prefab { guid, .. }
                        if !crate::imported_prefabs::is_prefab_preprocessed(Guid(*guid)))
                });
                if any_pending {
                    return Ok(None);
                }
            } else {
                for dep in &meta.deps {
                    if let CachedYamlDep::Prefab { guid, .. } = dep {
                        crate::imported_prefabs::preprocess_prefab_if_needed(Guid(*guid));
                    }
                }
            }
        }
        return Ok(Some(encoded.0));
    }
    let (docs, deps) = if off_main {
        let Some(pair) = s
            .loader
            .try_load_with_deps_off_main(file, &|dep_guid, dep_file| {
                can_expand_prefab_off_main(s, dep_guid, dep_file)
            })?
        else {
            return Ok(None);
        };
        pair
    } else {
        s.loader.load_with_deps(file)?
    };
    let encoded = unbound_scene::encode_documents(&docs);
    if may_cache
        && !docs.is_empty()
        && let Some(rh) = root_hash
        && (should_cache_yaml_file(file)
            || !deps.is_empty()
            || encoded.len() as u64 >= YAML_DOCS_MIN_CACHE_BYTES)
    {
        let key = yaml_docs_cache_key(file, &rh);
        write_cached_yaml_docs(s, file, &key, rh, &deps, &encoded);
    }
    Ok(Some(encoded))
}
