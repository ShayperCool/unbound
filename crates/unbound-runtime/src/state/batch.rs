use super::*;

pub(super) fn format_bundle_open_result(
    opened: Result<String>,
    report_crc: bool,
) -> Result<String> {
    match opened {
        Err(error) if report_crc => {
            match error.downcast_ref::<unbound_assets::bundle::CrcMismatch>() {
                Some(m) => Ok(serde_json::json!({
                    "crcMismatch": { "expected": m.expected, "actual": m.actual }
                })
                .to_string()),
                None => Err(error),
            }
        }
        other => other,
    }
}

pub(super) fn decode_bundle_base64(text: &str) -> Result<Vec<u8>> {
    use base64::Engine as _;
    if text.bytes().any(|b| b == b'\n' || b == b'\r') {
        let cleaned: Vec<u8> = text.bytes().filter(|&b| b != b'\n' && b != b'\r').collect();
        base64::engine::general_purpose::STANDARD
            .decode(&cleaned)
            .context("bundle data is not base64")
    } else {
        base64::engine::general_purpose::STANDARD
            .decode(text)
            .context("bundle data is not base64")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum MainTypePeek {
    Fallback,
    Default,
    Texture2D,
    Cubemap,
    Texture2DArray,
    Texture3D,
    Object {
        class_id: i32,
        file_id: i64,
        script_guid: Option<String>,
        script_file_id: i64,
    },
}

pub(super) const MAIN_TYPE_CACHE_MAGIC: &[u8; 8] = b"UBMTC001";
pub(super) const MAIN_TYPE_CACHE_VERSION: u32 = 2;
pub(super) const MAIN_TYPE_CACHE_FILE: &str = "MainTypeCache.bin";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct MainTypeStamp {
    file_size: u64,
    file_mtime_ns: u128,
    meta_size: u64,
    meta_mtime_ns: u128,
    identity_hash: u64,
    kind_tag: u8,
}

#[derive(Debug, Clone)]
pub(super) struct CachedMainTypeEntry {
    stamp: MainTypeStamp,
    peek: MainTypePeek,
}

#[derive(Debug, Clone, Default)]
pub(super) struct MainTypeCache {
    pub(super) entries: HashMap<Guid, CachedMainTypeEntry>,
}

pub(super) fn main_type_kind_tag(kind: &str) -> u8 {
    match kind {
        "texture" => 1,
        "yaml" => 2,
        _ => 0,
    }
}

pub(super) fn stat_size_mtime(path: &Path) -> (u64, u128) {
    let Ok(meta) = std::fs::metadata(path) else {
        return (0, 0);
    };
    let mtime_ns = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    (meta.len(), mtime_ns)
}

pub(super) fn fnv1a_64_mix(mut hash: u64, bytes: &[u8]) -> u64 {
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

pub(super) fn main_type_stamp(
    kind: &str,
    asset: &unbound_project::assetdb::Asset,
) -> MainTypeStamp {
    let (file_size, file_mtime_ns) = stat_size_mtime(&asset.file);
    let mut meta_os = asset.file.as_os_str().to_owned();
    meta_os.push(".meta");
    let (meta_size, meta_mtime_ns) = stat_size_mtime(Path::new(&meta_os));
    // Include file name (for multi-doc YAML stem selection) and resolved importer name (for
    // IHV vs TextureImporter distinction) so renames or importer changes invalidate the cache.
    let file_name = asset
        .file
        .file_name()
        .map(|n| n.as_encoded_bytes())
        .unwrap_or(&[]);
    let importer = asset_importer(asset);
    let mut identity_hash = 0xcbf29ce484222325u64;
    identity_hash = fnv1a_64_mix(identity_hash, file_name);
    identity_hash = fnv1a_64_mix(identity_hash, &[0]);
    identity_hash = fnv1a_64_mix(identity_hash, importer.as_bytes());
    MainTypeStamp {
        file_size,
        file_mtime_ns,
        meta_size,
        meta_mtime_ns,
        identity_hash,
        kind_tag: main_type_kind_tag(kind),
    }
}

pub(super) fn main_type_cache_path(project_root: &Path) -> PathBuf {
    unbound_project::unbound_dir(project_root).join(MAIN_TYPE_CACHE_FILE)
}

impl MainTypeCache {
    pub(super) fn load(path: &Path) -> Self {
        let Ok(bytes) = std::fs::read(path) else {
            return Self::default();
        };
        Self::decode(&bytes).unwrap_or_default()
    }

    pub(super) fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() < 16 || &bytes[0..8] != MAIN_TYPE_CACHE_MAGIC {
            return None;
        }
        let version = u32::from_le_bytes(bytes[8..12].try_into().ok()?);
        if version != MAIN_TYPE_CACHE_VERSION {
            return None;
        }
        let count = u32::from_le_bytes(bytes[12..16].try_into().ok()?) as usize;
        if count > (bytes.len() - 16) / 74 {
            return None;
        }
        let mut entries = HashMap::with_capacity(count);
        let mut pos = 16usize;
        for _ in 0..count {
            if bytes.len().saturating_sub(pos) < 16 + 8 + 16 + 8 + 16 + 8 + 1 + 1 {
                return None;
            }
            let guid = Guid(u128::from_le_bytes(bytes[pos..pos + 16].try_into().ok()?));
            pos += 16;
            let file_size = u64::from_le_bytes(bytes[pos..pos + 8].try_into().ok()?);
            pos += 8;
            let file_mtime_ns = u128::from_le_bytes(bytes[pos..pos + 16].try_into().ok()?);
            pos += 16;
            let meta_size = u64::from_le_bytes(bytes[pos..pos + 8].try_into().ok()?);
            pos += 8;
            let meta_mtime_ns = u128::from_le_bytes(bytes[pos..pos + 16].try_into().ok()?);
            pos += 16;
            let identity_hash = u64::from_le_bytes(bytes[pos..pos + 8].try_into().ok()?);
            pos += 8;
            let kind_tag = bytes[pos];
            pos += 1;
            let peek_tag = bytes[pos];
            pos += 1;
            let peek = match peek_tag {
                0 => MainTypePeek::Fallback,
                1 => MainTypePeek::Default,
                2 => MainTypePeek::Texture2D,
                3 => MainTypePeek::Cubemap,
                4 => MainTypePeek::Texture2DArray,
                5 => MainTypePeek::Texture3D,
                6 => {
                    if bytes.len().saturating_sub(pos) < 4 + 8 + 1 + 8 {
                        return None;
                    }
                    let class_id = i32::from_le_bytes(bytes[pos..pos + 4].try_into().ok()?);
                    pos += 4;
                    let file_id = i64::from_le_bytes(bytes[pos..pos + 8].try_into().ok()?);
                    pos += 8;
                    let sg_len = bytes[pos] as usize;
                    pos += 1;
                    if bytes.len().saturating_sub(pos) < sg_len + 8 {
                        return None;
                    }
                    let script_guid = if sg_len > 0 {
                        Some(
                            std::str::from_utf8(&bytes[pos..pos + sg_len])
                                .ok()?
                                .to_string(),
                        )
                    } else {
                        None
                    };
                    pos += sg_len;
                    let script_file_id = i64::from_le_bytes(bytes[pos..pos + 8].try_into().ok()?);
                    pos += 8;
                    MainTypePeek::Object {
                        class_id,
                        file_id,
                        script_guid,
                        script_file_id,
                    }
                }
                _ => return None,
            };
            entries.insert(
                guid,
                CachedMainTypeEntry {
                    stamp: MainTypeStamp {
                        file_size,
                        file_mtime_ns,
                        meta_size,
                        meta_mtime_ns,
                        identity_hash,
                        kind_tag,
                    },
                    peek,
                },
            );
        }
        (pos == bytes.len()).then_some(Self { entries })
    }

    pub(super) fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(16 + self.entries.len() * 80);
        out.extend_from_slice(MAIN_TYPE_CACHE_MAGIC);
        out.extend_from_slice(&MAIN_TYPE_CACHE_VERSION.to_le_bytes());
        out.extend_from_slice(&(self.entries.len() as u32).to_le_bytes());
        for (guid, entry) in &self.entries {
            out.extend_from_slice(&guid.0.to_le_bytes());
            out.extend_from_slice(&entry.stamp.file_size.to_le_bytes());
            out.extend_from_slice(&entry.stamp.file_mtime_ns.to_le_bytes());
            out.extend_from_slice(&entry.stamp.meta_size.to_le_bytes());
            out.extend_from_slice(&entry.stamp.meta_mtime_ns.to_le_bytes());
            out.extend_from_slice(&entry.stamp.identity_hash.to_le_bytes());
            out.push(entry.stamp.kind_tag);
            match &entry.peek {
                MainTypePeek::Fallback => out.push(0),
                MainTypePeek::Default => out.push(1),
                MainTypePeek::Texture2D => out.push(2),
                MainTypePeek::Cubemap => out.push(3),
                MainTypePeek::Texture2DArray => out.push(4),
                MainTypePeek::Texture3D => out.push(5),
                MainTypePeek::Object {
                    class_id,
                    file_id,
                    script_guid,
                    script_file_id,
                } => {
                    out.push(6);
                    out.extend_from_slice(&class_id.to_le_bytes());
                    out.extend_from_slice(&file_id.to_le_bytes());
                    let sg = script_guid.as_deref().unwrap_or("");
                    let sg_bytes = sg.as_bytes();
                    let sg_len = sg_bytes.len().min(255);
                    out.push(sg_len as u8);
                    out.extend_from_slice(&sg_bytes[..sg_len]);
                    out.extend_from_slice(&script_file_id.to_le_bytes());
                }
            }
        }
        out
    }

    fn save(&self, path: &Path) {
        static SAVE_SEQ: AtomicU64 = AtomicU64::new(0);
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let data = self.encode();
        let seq = SAVE_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp = path.with_extension(format!("bin.{}.{seq}.tmp", std::process::id()));
        if std::fs::write(&tmp, &data).is_ok() {
            if std::fs::rename(&tmp, path).is_err() {
                let _ = std::fs::remove_file(&tmp);
            }
        }
    }
}

pub(super) fn ensure_main_type_cache_loaded(s: &RuntimeState) {
    if s.main_type_cache.read_or_recover().is_some() {
        return;
    }
    let loaded = MainTypeCache::load(&main_type_cache_path(&s.project_root));
    let mut guard = s.main_type_cache.write_or_recover();
    if guard.is_none() {
        *guard = Some(loaded);
    }
}

pub(super) fn peek_main_type_cached(
    s: &RuntimeState,
    kind: &str,
    asset: &unbound_project::assetdb::Asset,
) -> MainTypePeek {
    if !matches!(kind, "texture" | "yaml") {
        return MainTypePeek::Fallback;
    }
    ensure_main_type_cache_loaded(s);
    let stamp = main_type_stamp(kind, asset);
    if stamp.file_mtime_ns != 0
        && let Some(cache) = s.main_type_cache.read_or_recover().as_ref()
        && let Some(entry) = cache.entries.get(&asset.guid)
        && entry.stamp == stamp
    {
        return entry.peek.clone();
    }
    let peek = peek_main_type_for_asset(kind, asset);
    if stamp.file_mtime_ns != 0
        && let Some(cache) = s.main_type_cache.write_or_recover().as_mut()
    {
        cache.entries.insert(
            asset.guid,
            CachedMainTypeEntry {
                stamp,
                peek: peek.clone(),
            },
        );
    }
    peek
}

pub(super) fn peek_main_type_for_asset(
    kind: &str,
    asset: &unbound_project::assetdb::Asset,
) -> MainTypePeek {
    match kind {
        "texture" => {
            if asset_importer(asset) == "IHVImageFormatImporter" {
                match unbound_assets::texture::ihv::peek_shape(&asset.file) {
                    Some(unbound_assets::texture::TextureShape::Cube) => MainTypePeek::Cubemap,
                    Some(unbound_assets::texture::TextureShape::Texture2D) => {
                        MainTypePeek::Texture2D
                    }
                    _ => MainTypePeek::Default,
                }
            } else if !unbound_assets::texture::has_valid_image_header(&asset.file) {
                MainTypePeek::Default
            } else {
                match unbound_assets::meta::peek_texture_meta_shape(&asset.file) {
                    Some(unbound_assets::texture::TextureShape::Texture2D) => {
                        MainTypePeek::Texture2D
                    }
                    Some(unbound_assets::texture::TextureShape::Cube) => MainTypePeek::Cubemap,
                    Some(unbound_assets::texture::TextureShape::Texture2DArray) => {
                        MainTypePeek::Texture2DArray
                    }
                    Some(unbound_assets::texture::TextureShape::Texture3D) => {
                        MainTypePeek::Texture3D
                    }
                    None => MainTypePeek::Fallback,
                }
            }
        }
        "yaml" => match unbound_assets::meta::peek_main_object(&asset.file) {
            unbound_assets::meta::MainObjectPeek::Found(h) => MainTypePeek::Object {
                class_id: h.class_id,
                file_id: h.file_id,
                script_guid: h.script_guid,
                script_file_id: h.script_file_id,
            },
            unbound_assets::meta::MainObjectPeek::EmptyOrInvalid => MainTypePeek::Default,
            unbound_assets::meta::MainObjectPeek::Unsupported => MainTypePeek::Fallback,
        },
        _ => MainTypePeek::Fallback,
    }
}

/// Binary `asset-main-types-batch` (`Native.CallBinary`): parallel header-only inspection of
/// unloaded assets in `AssetDb`.
/// - `mode == 0`: peeks main types for all `"texture"` and `"yaml"` assets (zero asset loads).
/// - `mode == 1`: peeks `(script_guid, file_id)` for all `.asset` files (for `FindAssets("t:...")`).
pub(super) fn asset_main_types_batch_binary(request: &str, _blob: &[u8]) -> Result<Vec<u8>> {
    #[derive(serde::Deserialize, Default)]
    struct Request {
        #[serde(default)]
        mode: u8,
    }
    let r: Request = if request.is_empty() || request == "{}" {
        Request::default()
    } else {
        serde_json::from_str(request)?
    };
    let s = state();
    let db = s.db();
    ensure_main_type_cache_loaded(s);
    if r.mode == 1 {
        let targets: Vec<unbound_project::assetdb::Asset> = db
            .iter()
            .filter(|a| {
                !a.is_folder
                    && a.file
                        .extension()
                        .and_then(|e| e.to_str())
                        .is_some_and(|e| e.eq_ignore_ascii_case("asset"))
            })
            .cloned()
            .collect();
        return Ok(encode_asset_scripts_batch_cached(s, &targets));
    }
    let targets: Vec<(&'static str, unbound_project::assetdb::Asset)> = db
        .iter()
        .filter_map(|a| {
            if a.is_folder {
                return None;
            }
            let summary = meta_summary_from_asset(a);
            let (kind, _) = effective_kind_with_summary(s, a, Some(&summary));
            matches!(kind, "texture" | "yaml").then(|| (kind, a.clone()))
        })
        .collect();
    Ok(encode_main_types_batch_cached(s, &targets))
}

#[cfg(test)]
pub(super) fn encode_main_types_batch_with_cache(
    cache: &mut MainTypeCache,
    targets: &[(&'static str, unbound_project::assetdb::Asset)],
) -> Vec<u8> {
    let (blob, updates) = encode_main_types_batch_from_map(Some(&cache.entries), targets);
    for (guid, entry) in updates {
        cache.entries.insert(guid, entry);
    }
    blob
}

pub(super) fn encode_main_types_batch_cached(
    s: &RuntimeState,
    targets: &[(&'static str, unbound_project::assetdb::Asset)],
) -> Vec<u8> {
    let cache_guard = s.main_type_cache.read_or_recover();
    let (blob, updates) =
        encode_main_types_batch_from_map(cache_guard.as_ref().map(|c| &c.entries), targets);
    drop(cache_guard);

    if !updates.is_empty() {
        let mut guard = s.main_type_cache.write_or_recover();
        if let Some(cache) = guard.as_mut() {
            for (guid, entry) in updates {
                cache.entries.insert(guid, entry);
            }
            cache.save(&main_type_cache_path(&s.project_root));
        }
    }
    blob
}

pub(super) fn encode_main_types_batch_from_map(
    cached_map: Option<&HashMap<Guid, CachedMainTypeEntry>>,
    targets: &[(&'static str, unbound_project::assetdb::Asset)],
) -> (Vec<u8>, Vec<(Guid, CachedMainTypeEntry)>) {
    use rayon::prelude::*;

    let inspect_one = |(kind, asset): &(&'static str, unbound_project::assetdb::Asset)| -> (Guid, MainTypePeek, Option<CachedMainTypeEntry>) {
        let stamp = main_type_stamp(kind, asset);
        if stamp.file_mtime_ns != 0
            && let Some(map) = cached_map
            && let Some(entry) = map.get(&asset.guid)
            && entry.stamp == stamp
        {
            return (asset.guid, entry.peek.clone(), None);
        }
        let peek = peek_main_type_for_asset(kind, asset);
        let updated = (stamp.file_mtime_ns != 0).then(|| CachedMainTypeEntry {
            stamp,
            peek: peek.clone(),
        });
        (asset.guid, peek, updated)
    };

    let results: Vec<(Guid, MainTypePeek, Option<CachedMainTypeEntry>)> = if targets.len() >= 16 {
        targets.par_iter().map(inspect_one).collect()
    } else {
        targets.iter().map(inspect_one).collect()
    };

    let mut updates = Vec::new();
    let mut out = Vec::with_capacity(4 + results.len() * 40);
    out.extend_from_slice(&(results.len() as u32).to_le_bytes());
    for (guid, peek, updated) in results {
        if let Some(entry) = updated {
            updates.push((guid, entry));
        }
        let guid_hex = guid.to_string();
        out.extend_from_slice(guid_hex.as_bytes());
        match peek {
            MainTypePeek::Fallback => out.push(0),
            MainTypePeek::Default => out.push(1),
            MainTypePeek::Texture2D => out.push(2),
            MainTypePeek::Cubemap => out.push(3),
            MainTypePeek::Texture2DArray => out.push(4),
            MainTypePeek::Texture3D => out.push(5),
            MainTypePeek::Object {
                class_id,
                script_guid,
                script_file_id,
                ..
            } => {
                out.push(6);
                out.extend_from_slice(&class_id.to_le_bytes());
                let sg = script_guid.as_deref().unwrap_or("");
                let sg_bytes = sg.as_bytes();
                let sg_len = sg_bytes.len().min(255);
                out.push(sg_len as u8);
                out.extend_from_slice(&sg_bytes[..sg_len]);
                out.extend_from_slice(&script_file_id.to_le_bytes());
            }
        }
    }
    (out, updates)
}

#[cfg(test)]
pub(super) fn encode_asset_scripts_batch_with_cache(
    cache: &mut MainTypeCache,
    targets: &[unbound_project::assetdb::Asset],
) -> Vec<u8> {
    let (blob, updates) = encode_asset_scripts_batch_from_map(Some(&cache.entries), targets);
    for (guid, entry) in updates {
        cache.entries.insert(guid, entry);
    }
    blob
}

pub(super) fn encode_asset_scripts_batch_cached(
    s: &RuntimeState,
    targets: &[unbound_project::assetdb::Asset],
) -> Vec<u8> {
    let cache_guard = s.main_type_cache.read_or_recover();
    let (blob, updates) =
        encode_asset_scripts_batch_from_map(cache_guard.as_ref().map(|c| &c.entries), targets);
    drop(cache_guard);

    if !updates.is_empty() {
        let mut guard = s.main_type_cache.write_or_recover();
        if let Some(cache) = guard.as_mut() {
            for (guid, entry) in updates {
                cache.entries.insert(guid, entry);
            }
            cache.save(&main_type_cache_path(&s.project_root));
        }
    }
    blob
}

pub(super) fn encode_asset_scripts_batch_from_map(
    cached_map: Option<&HashMap<Guid, CachedMainTypeEntry>>,
    targets: &[unbound_project::assetdb::Asset],
) -> (Vec<u8>, Vec<(Guid, CachedMainTypeEntry)>) {
    use rayon::prelude::*;

    let extract_script = |peek: &MainTypePeek| -> (String, i64) {
        match peek {
            MainTypePeek::Object {
                class_id: 114,
                script_guid: Some(g),
                script_file_id,
                ..
            } if !g.is_empty() && *script_file_id != 0 => (g.clone(), *script_file_id),
            _ => (String::new(), 0),
        }
    };

    let inspect_one = |asset: &unbound_project::assetdb::Asset| -> (Guid, String, i64, Option<CachedMainTypeEntry>) {
        let stamp = main_type_stamp("yaml", asset);
        if stamp.file_mtime_ns != 0
            && let Some(map) = cached_map
            && let Some(entry) = map.get(&asset.guid)
            && entry.stamp == stamp
        {
            let (sg, sf) = extract_script(&entry.peek);
            return (asset.guid, sg, sf, None);
        }
        let peek = peek_main_type_for_asset("yaml", asset);
        let (sg, sf) = extract_script(&peek);
        let updated = (stamp.file_mtime_ns != 0).then(|| CachedMainTypeEntry { stamp, peek });
        (asset.guid, sg, sf, updated)
    };

    let results: Vec<(Guid, String, i64, Option<CachedMainTypeEntry>)> = if targets.len() >= 16 {
        targets.par_iter().map(inspect_one).collect()
    } else {
        targets.iter().map(inspect_one).collect()
    };

    let mut updates = Vec::new();
    let mut out = Vec::with_capacity(4 + results.len() * 48);
    out.extend_from_slice(&(results.len() as u32).to_le_bytes());
    for (guid, script, file_id, updated) in results {
        if let Some(entry) = updated {
            updates.push((guid, entry));
        }
        let guid_hex = guid.to_string();
        out.extend_from_slice(guid_hex.as_bytes());
        out.push(7);
        let sg_bytes = script.as_bytes();
        let sg_len = sg_bytes.len().min(255);
        out.push(sg_len as u8);
        out.extend_from_slice(&sg_bytes[..sg_len]);
        out.extend_from_slice(&file_id.to_le_bytes());
    }
    (out, updates)
}

/// Binary `project-imports-stat` (`Native.CallBinary`): parallel file `stat` + SIMD BLAKE3
/// content hashing for `UnityEditor.ProjectImports`, avoiding managed `FileInfo`/`SHA256` overhead
/// and warming [`unbound_assets::AssetCache`] with the freshly computed BLAKE3 stamps.
///
/// Request blob layout (little-endian):
/// - `count: u32`
/// - Repeated `count` times: `path_len: u32`, `path_utf8: [u8; path_len]`,
///   `has_known_blake3: u8`, `known_size: i64`, `known_ticks: i64`
///
/// Response blob layout (little-endian, fixed 49 bytes per entry):
/// - `status: u8` (`0`=Missing, `1`=Folder, `2`=Unchanged, `3`=Blake3, `4`=Unreadable)
/// - `size: i64`, `ticks: i64`, `hash: [u8; 32]`
pub(super) fn project_imports_stat_binary(blob: &[u8]) -> Result<Vec<u8>> {
    let cache = STATE.get().map(|s| &s.imports);
    project_imports_stat_binary_with_cache(blob, cache)
}

pub(super) fn system_time_to_dotnet_ticks(time: std::time::SystemTime) -> (i64, u128) {
    const UNIX_EPOCH_TICKS: i64 = 621_355_968_000_000_000;
    const TICKS_PER_SEC: i64 = 10_000_000;
    match time.duration_since(std::time::UNIX_EPOCH) {
        Ok(d) => {
            let ticks = UNIX_EPOCH_TICKS
                .saturating_add((d.as_secs() as i64).saturating_mul(TICKS_PER_SEC))
                .saturating_add((d.subsec_nanos() / 100) as i64);
            (ticks, d.as_nanos())
        }
        Err(err) => {
            let d = err.duration();
            let sub_ticks = (d.subsec_nanos() as i64 + 99) / 100;
            let ticks = UNIX_EPOCH_TICKS
                .saturating_sub((d.as_secs() as i64).saturating_mul(TICKS_PER_SEC))
                .saturating_sub(sub_ticks);
            (ticks, 0)
        }
    }
}

pub(super) fn hash_file_blake3(
    path: &std::path::Path,
    size: u64,
) -> std::io::Result<([u8; 32], u64)> {
    const SMALL_READ_LIMIT: u64 = 256 * 1024;
    if size <= SMALL_READ_LIMIT {
        let bytes = std::fs::read(path)?;
        return Ok((*blake3::hash(&bytes).as_bytes(), bytes.len() as u64));
    }
    let mut file = std::fs::File::open(path)?;
    let mut hasher = blake3::Hasher::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total_read = 0u64;
    loop {
        let n = match std::io::Read::read(&mut file, &mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        total_read += n as u64;
        hasher.update(&buf[..n]);
    }
    Ok((*hasher.finalize().as_bytes(), total_read))
}

pub(super) fn project_imports_stat_binary_with_cache(
    blob: &[u8],
    cache: Option<&unbound_assets::AssetCache>,
) -> Result<Vec<u8>> {
    use rayon::prelude::*;

    const RESP_ENTRY_BYTES: usize = 1 + 8 + 8 + 32;
    const STATUS_MISSING: u8 = 0;
    const STATUS_FOLDER: u8 = 1;
    const STATUS_UNCHANGED: u8 = 2;
    const STATUS_BLAKE3: u8 = 3;
    const STATUS_UNREADABLE: u8 = 4;
    const STATUS_DEFERRED: u8 = 5;
    const FLAG_HAS_KNOWN: u8 = 1;
    const FLAG_ALLOW_DEFERRED_LARGE: u8 = 2;
    const PROJECT_IMPORTS_DEFER_HASH_BYTES: u64 = 64 * 1024;

    if blob.len() < 4 {
        anyhow::bail!("project-imports-stat blob truncated (missing count)");
    }
    let count = u32::from_le_bytes(blob[0..4].try_into().unwrap()) as usize;
    if count > (blob.len() - 4) / 21 {
        anyhow::bail!("project-imports-stat blob truncated (count exceeds payload)");
    }
    let mut pos = 4usize;
    struct Item<'a> {
        path: &'a str,
        has_known: bool,
        allow_deferred_large: bool,
        known_size: i64,
        known_ticks: i64,
    }
    let mut items = Vec::with_capacity(count);
    for _ in 0..count {
        if blob.len().saturating_sub(pos) < 4 {
            anyhow::bail!("project-imports-stat blob truncated (path_len)");
        }
        let path_len = u32::from_le_bytes(blob[pos..pos + 4].try_into().unwrap()) as usize;
        pos += 4;
        if blob.len().saturating_sub(pos) < path_len.saturating_add(17) {
            anyhow::bail!("project-imports-stat blob truncated (entry body)");
        }
        let path = std::str::from_utf8(&blob[pos..pos + path_len])
            .context("project-imports-stat path is not UTF-8")?;
        pos += path_len;
        let flags = blob[pos];
        let has_known = (flags & FLAG_HAS_KNOWN) != 0;
        let allow_deferred_large = (flags & FLAG_ALLOW_DEFERRED_LARGE) != 0;
        pos += 1;
        let known_size = i64::from_le_bytes(blob[pos..pos + 8].try_into().unwrap());
        pos += 8;
        let known_ticks = i64::from_le_bytes(blob[pos..pos + 8].try_into().unwrap());
        pos += 8;
        items.push(Item {
            path,
            has_known,
            allow_deferred_large,
            known_size,
            known_ticks,
        });
    }

    let stat_one = |item: &Item<'_>| -> (
        u8,
        i64,
        i64,
        [u8; 32],
        Option<(String, unbound_assets::FileMetadataStamp, [u8; 32])>,
    ) {
        if item.path.is_empty() {
            return (STATUS_MISSING, -1, 0, [0u8; 32], None);
        }
        let path = std::path::Path::new(item.path);
        let meta = match std::fs::metadata(path) {
            Ok(m) => m,
            Err(e) => {
                if e.kind() == std::io::ErrorKind::NotFound
                    && let Some(c) = cache
                {
                    c.invalidate_path(path);
                }
                return (STATUS_MISSING, -1, 0, [0u8; 32], None);
            }
        };
        if meta.is_dir() {
            return (STATUS_FOLDER, 0, 0, [0u8; 32], None);
        }
        let size_u64 = meta.len();
        let size = size_u64 as i64;
        let (ticks, mtime_ns) = meta
            .modified()
            .map(system_time_to_dotnet_ticks)
            .unwrap_or((0, 0));
        if item.has_known && item.known_size == size && item.known_ticks == ticks {
            return (STATUS_UNCHANGED, size, ticks, [0u8; 32], None);
        }
        let meta_stamp =
            unbound_assets::FileMetadataStamp::from_metadata_with_mtime(&meta, mtime_ns);
        if let Some(c) = cache
            && let Some(hash) = c.cached_hash(path, meta_stamp)
        {
            return (STATUS_BLAKE3, size, ticks, hash, None);
        }
        if item.allow_deferred_large && size_u64 > PROJECT_IMPORTS_DEFER_HASH_BYTES {
            return (STATUS_DEFERRED, size, ticks, [0u8; 32], None);
        }
        match hash_file_blake3(path, size_u64) {
            Ok((hash, read_len)) => {
                let record = (cache.is_some() && mtime_ns != 0 && read_len == size_u64)
                    .then(|| (item.path.to_string(), meta_stamp, hash));
                (STATUS_BLAKE3, size, ticks, hash, record)
            }
            Err(e) => {
                if e.kind() == std::io::ErrorKind::NotFound
                    && let Some(c) = cache
                {
                    c.invalidate_path(path);
                }
                (STATUS_UNREADABLE, size, ticks, [0u8; 32], None)
            }
        }
    };

    let results: Vec<_> = if items.len() >= 32 {
        items.par_iter().map(stat_one).collect()
    } else {
        items.iter().map(stat_one).collect()
    };

    let mut out = Vec::with_capacity(results.len() * RESP_ENTRY_BYTES);
    let mut to_record = Vec::new();
    for (status, size, ticks, hash, record) in results {
        out.push(status);
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&ticks.to_le_bytes());
        out.extend_from_slice(&hash);
        if let Some(r) = record {
            to_record.push(r);
        }
    }
    if let Some(c) = cache
        && !to_record.is_empty()
    {
        c.record_hashes(to_record);
    }
    Ok(out)
}

/// Binary `bundle-open` (`Native.CallBinary`): raw archive bytes arrive directly in `blob`,
/// avoiding Base64 encoding/decoding and giant JSON payloads on `LoadFromMemory`/`LoadFromStream`.
pub(super) fn open_bundle_binary(request: &str, blob: &[u8]) -> Result<String> {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Request {
        #[serde(default)]
        crc: u32,
        #[serde(default)]
        report_crc: bool,
    }
    let r: Request = serde_json::from_str(request)?;
    let opened = crate::bundles::open(blob, r.crc);
    format_bundle_open_result(opened, r.report_crc)
}

/// `bundle-open`: an AssetBundle from a file (at `offset`) or from base64 `data`; a nonzero `crc`
/// is checked against its uncompressed content before it is registered (0, or none, skips it).
/// With `reportCrc` a mismatch answers `{"crcMismatch": {"expected", "actual"}}` instead of failing.
pub(super) fn open_bundle(request: &str) -> Result<String> {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Request {
        #[serde(default)]
        path: Option<String>,
        #[serde(default)]
        offset: u64,
        #[serde(default)]
        data: Option<String>,
        #[serde(default)]
        crc: u32,
        #[serde(default)]
        report_crc: bool,
    }
    let r: Request = serde_json::from_str(request)?;
    let opened = match (r.path, r.data) {
        (Some(path), _) => crate::bundles::open_file(&path, r.offset, r.crc),
        (None, Some(data)) => {
            let bytes = decode_bundle_base64(&data)?;
            crate::bundles::open_owned(bytes, r.crc)
        }
        _ => anyhow::bail!("bundle-open needs a path or data"),
    };
    format_bundle_open_result(opened, r.report_crc)
}

/// `bundle-cache-form`: writes the archive at `source` to `dest` in the form the AssetBundle cache
/// keeps it (LZ4 when `compress`, else uncompressed;
/// [`unbound_assets::bundle_cache::cache_form`]) and answers the room it needs (`required`) and
/// whether it was rewritten.
pub(super) fn bundle_cache_form(request: &str) -> Result<String> {
    #[derive(serde::Deserialize)]
    struct Request {
        source: String,
        dest: String,
        compress: bool,
    }
    let r: Request = serde_json::from_str(request)?;
    let data =
        std::fs::read(&r.source).with_context(|| format!("reading the download {}", r.source))?;
    let form = unbound_assets::bundle_cache::cache_form(&data, r.compress)?;
    std::fs::write(&r.dest, &form.data).with_context(|| format!("writing {}", r.dest))?;
    Ok(
        serde_json::json!({ "required": form.required_space, "rewritten": form.rewritten })
            .to_string(),
    )
}

/// A .meta tree as the managed side sends it (maps as objects, sequences as arrays, scalars as
/// text).
pub(super) fn json_to_yaml(value: &serde_json::Value) -> unbound_yaml::Value {
    use serde_json::Value as Json;
    use unbound_yaml::Value;
    match value {
        Json::Null => Value::Null,
        Json::String(text) => Value::Scalar(text.clone()),
        Json::Bool(b) => Value::Scalar(if *b { "1" } else { "0" }.to_string()),
        Json::Number(n) => Value::Scalar(n.to_string()),
        Json::Array(items) => Value::Seq(items.iter().map(json_to_yaml).collect()),
        Json::Object(map) => Value::Map(
            map.iter()
                .map(|(k, v)| (k.clone(), json_to_yaml(v)))
                .collect::<Vec<_>>()
                .into(),
        ),
    }
}
