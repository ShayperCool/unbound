//! Loaded AssetBundles (AssetBundle.LoadFromFile / LoadFromMemory): opened archives held by id
//! until the managed side unloads them (`Archive` keeps chunked LZ4/uncompressed bundles lazy when
//! `crc == 0`, and shares a single contiguous buffer across files when eager); their serialized
//! files' documents load through [`crate::state::load_documents`] with the key `bundle:<id>/<file>`,
//! their clips' audio through [`crate::state::import_audio`] with the key
//! `bundle:<id>/<stream>:<offset>:<size>:<sound>`.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

use anyhow::{Context, Result};
use serde_json::json;
use unbound_assets::bundle::{Archive, OpenBundle, TextureInlineMode, parse_documents_key};

fn bundles() -> &'static Mutex<HashMap<u64, Arc<OpenBundle>>> {
    static BUNDLES: OnceLock<Mutex<HashMap<u64, Arc<OpenBundle>>>> = OnceLock::new();
    BUNDLES.get_or_init(|| Mutex::new(HashMap::new()))
}

fn next_id() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

fn register_archive(archive: Archive) -> String {
    let files: Vec<_> = archive
        .nodes
        .iter()
        .map(|f| {
            json!({
                "path": f.path,
                "serialized": f.flags & unbound_assets::bundle::NODE_SERIALIZED != 0
            })
        })
        .collect();
    let id = next_id();
    let version = archive.unity_version.clone();
    bundles()
        .lock()
        .unwrap()
        .insert(id, Arc::new(OpenBundle::new(archive)));
    json!({ "id": id, "files": files, "unityVersion": version }).to_string()
}

/// Opens an archive from its bytes: its id and files (path, whether serialized). A nonzero `crc` is
/// checked against its uncompressed content first ([`Archive::open_slice`]): a mismatch fails
/// before anything is registered.
pub fn open(data: &[u8], crc: u32) -> Result<String> {
    let archive = Archive::open_slice(data, crc)?;
    Ok(register_archive(archive))
}

/// Opens an archive from owned bytes without copying when lazy chunked storage is selected.
pub fn open_owned(data: Vec<u8>, crc: u32) -> Result<String> {
    let archive = Archive::open_bytes(data, crc)?;
    Ok(register_archive(archive))
}

pub fn open_file(path: &str, offset: u64, crc: u32) -> Result<String> {
    let archive = Archive::open_file(Path::new(path), offset, crc)?;
    Ok(register_archive(archive))
}

pub fn close(id: u64) {
    bundles().lock().unwrap().remove(&id);
}

/// Evicts rebuildable decoded-block and serialized-file header index caches across every
/// currently open AssetBundle without closing any bundle or losing incremental closure tracking.
pub fn evict_all_caches() -> usize {
    let open: Vec<Arc<OpenBundle>> = {
        let guard = bundles().lock().unwrap_or_else(|e| e.into_inner());
        guard.values().cloned().collect()
    };
    let mut freed = 0usize;
    for bundle in open {
        freed = freed.saturating_add(bundle.evict_caches());
    }
    freed
}

/// The documents of a serialized file of a loaded archive, encoded for the managed side.
/// Prefixing `key` with `header:` decodes only `AssetBundle` (142) and `MonoScript` (115)
/// objects so opening an archive does not eagerly decode every asset payload; prefixing with
/// `ids:` and suffixing `#id1,id2,...` decodes only those `path_id` objects; prefixing with
/// `closure:` and suffixing `#seed1,seed2,...[|skip1,skip2,...]` decodes the transitive local
/// PPtr closure reachable from `seeds` without touching unrelated assets in the archive.
pub fn documents(key: &str) -> Result<Vec<u8>> {
    documents_with_texture_mode(key, TextureInlineMode::CompactKeepDecodedSource)
}

/// Like [`documents`], for standalone players where non-readable CPU copies of decoded
/// non-block formats (PVRTC/Crunch) are dropped after GPU upload.
pub fn documents_standalone(key: &str) -> Result<Vec<u8>> {
    documents_with_texture_mode(key, TextureInlineMode::Compact)
}

fn documents_with_texture_mode(key: &str, texture_mode: TextureInlineMode) -> Result<Vec<u8>> {
    let (id, file, mode) = parse_documents_key(key)?;
    let bundle = bundles()
        .lock()
        .unwrap()
        .get(&id)
        .cloned()
        .with_context(|| format!("bundle {id} is not loaded"))?;
    let docs = bundle.documents_for_request_with_texture_mode(file, mode, texture_mode)?;
    Ok(unbound_scene::encode_documents(&docs))
}

/// The raw FSB5 bank bytes and subsound index for a clip in a loaded archive (`bundle:<id>/<stream>:<offset>:<size>:<sound>`).
pub fn audio_bytes(key: &str) -> Result<(Arc<[u8]>, usize)> {
    let key = key.strip_prefix("bundle:").unwrap_or(key);
    let (id, rest) = key
        .split_once('/')
        .context("a bundle audio key is bundle:<id>/<stream>:<offset>:<size>:<sound>")?;
    let mut parts = rest.rsplitn(4, ':');
    let (sound, size, offset, stream) = (parts.next(), parts.next(), parts.next(), parts.next());
    let (Some(sound), Some(size), Some(offset), Some(stream)) = (sound, size, offset, stream)
    else {
        anyhow::bail!("a bundle audio key is bundle:<id>/<stream>:<offset>:<size>:<sound>");
    };
    let id: u64 = id.parse().context("a bundle id is a number")?;
    let subsound: usize = sound
        .parse()
        .context("a bundle subsound index is a number")?;
    let bundle = bundles()
        .lock()
        .unwrap()
        .get(&id)
        .cloned()
        .with_context(|| format!("bundle {id} is not loaded"))?;
    let bytes = bundle
        .archive
        .stream(stream, offset.parse()?, size.parse()?)
        .with_context(|| {
            format!("the bundle has no audio data at {stream}:{offset} ({size} bytes)")
        })?;
    Ok((Arc::from(bytes), subsound))
}

/// The audio of a clip in a loaded archive: the FSB5 bank at `offset` (`size` bytes) of the stream
/// file, its sound `sound`, decoded.
pub fn audio(key: &str) -> Result<unbound_assets::fsb5::Decoded> {
    let (bytes, subsound) = audio_bytes(key)?;
    unbound_assets::fsb5::decode(&bytes, subsound)
}

#[cfg(test)]
mod tests {
    use super::*;
    use unbound_assets::bundle::Bundle;

    // Tests opening `lz4/things` share the process-global bundle registry; serialize them so
    // `a_crc_mismatch_registers_nothing` observes only its own archive handles.
    static THINGS_BUNDLE_LOCK: Mutex<()> = Mutex::new(());

    /// A mismatching CRC leaves no archive of those files loaded; the matching one registers it.
    #[test]
    fn a_crc_mismatch_registers_nothing() {
        let _guard = THINGS_BUNDLE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/projects/assetbundles/Reference/bundles/lz4/things");
        let manifest = std::fs::read_to_string(path.with_extension("manifest")).unwrap();
        let crc: u32 = manifest
            .lines()
            .find_map(|l| l.strip_prefix("CRC: "))
            .expect("a CRC line")
            .trim()
            .parse()
            .unwrap();
        let data = std::fs::read(&path).unwrap();
        let names: Vec<String> = Bundle::parse(&data)
            .unwrap()
            .files
            .into_iter()
            .map(|f| f.path)
            .collect();
        // Other tests open other archives concurrently: look for these files only.
        let loaded = || {
            bundles()
                .lock()
                .unwrap()
                .values()
                .filter(|b| b.archive.nodes.iter().any(|f| names.contains(&f.path)))
                .count()
        };
        assert_eq!(loaded(), 0);
        let error = open(&data, crc ^ 1).unwrap_err();
        assert!(format!("{error:#}").contains("CRC mismatch"));
        assert_eq!(loaded(), 0);
        let info: serde_json::Value = serde_json::from_str(&open(&data, crc).unwrap()).unwrap();
        assert_eq!(loaded(), 1);
        close(info["id"].as_u64().unwrap());
        assert_eq!(loaded(), 0);
    }

    #[test]
    fn non_fsb5_tracker_bytes_fail_loudly() {
        let xm = std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../tests/projects/audiotracker/Assets/Audio/tone.xm"),
        )
        .unwrap();
        let len = xm.len();
        let id = next_id();
        bundles().lock().unwrap().insert(
            id,
            Arc::new(OpenBundle::new(Archive::from_bundle(Bundle {
                unity_version: "6000.0.71f1".to_string(),
                files: vec![unbound_assets::bundle::BundleFile {
                    path: "tracker.resS".to_string(),
                    flags: 0,
                    data: xm,
                }],
            }))),
        );
        let result = audio(&format!("bundle:{id}/tracker.resS:0:{len}:0"));
        close(id);
        assert!(result.is_err());
    }

    #[test]
    fn desktop_bundle_documents_keep_non_readable_block_textures_compact() {
        use unbound_assets::bundle::Archive;

        let _guard = THINGS_BUNDLE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/projects/assetbundles/Reference/bundles/lz4/things");
        let data = std::fs::read(&path).expect("read lz4/things bundle");
        let opened: serde_json::Value =
            serde_json::from_str(&open(&data, 0).expect("open things bundle")).unwrap();
        let id = opened["id"].as_u64().unwrap();
        let serialized_file = opened["files"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["serialized"].as_bool() == Some(true))
            .expect("serialized file")["path"]
            .as_str()
            .unwrap()
            .to_string();

        let encoded_editor =
            documents(&format!("{id}/{serialized_file}")).expect("encode editor docs");
        let encoded_standalone = documents_standalone(&format!("{id}/{serialized_file}"))
            .expect("encode standalone docs");
        close(id);

        let archive = Archive::open_slice(&data, 0).unwrap();
        let compact =
            unbound_scene::encode_documents(&archive.documents_compact(&serialized_file).unwrap());
        let expanded =
            unbound_scene::encode_documents(&archive.documents(&serialized_file).unwrap());
        assert_eq!(
            encoded_standalone, compact,
            "desktop standalone bundles::documents_standalone must match compact mode"
        );
        assert_eq!(
            encoded_editor, compact,
            "desktop editor bundles::documents must keep plain block-compressed textures compact"
        );
        assert!(
            encoded_editor.len() <= expanded.len(),
            "compact bundle payload ({}) must not exceed expanded payload ({})",
            encoded_editor.len(),
            expanded.len()
        );
    }
}
