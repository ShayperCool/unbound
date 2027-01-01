//! Content-hash-keyed incremental caching and surgical output bundle diff-sync for
//! standalone desktop player builds (`unbound build <linux|macos|windows>`).
//!
//! Design invariants:
//! - **Zero metadata leakage**: All incremental caches and bundle manifests live strictly under
//!   `<project-data>/desktop-build/` (resolved via `Project::unbound_dir()`). The shipped output
//!   bundle directory (`<OutDir>/<ProductName>[.app]`) contains ZERO cache/manifest metadata files.
//! - **Content-hash soundness**: Every cache entry is keyed by a BLAKE3 content hash of ALL its
//!   inputs (source bytes, `.meta` bytes, transitive dependencies, target OS, configuration,
//!   color-space/lighting flags, Unity version, and explicit `*_CACHE_VERSION` format constants).
//!   File mtime+size checks are used ONLY to verify that a destination file already produced by a
//!   previous manifest with a matching content-hash `input_key` was not externally modified.
//! - **Exact equivalence to clean builds**: At the end of every build, every file inside
//!   `bundle_root` not claimed by the current build is pruned (along with empty non-structural
//!   directories), so incremental builds produce the exact same file tree and byte contents as a
//!   clean build.

use crate::build_desktop::DesktopTarget;
use crate::il_passes::{
    MobileAssemblyBootMetadata, MobileIlRewriteReport, MobilePluginScriptMetadata,
    MobileRuntimeInitMethodMetadata,
};
pub(crate) use crate::incremental::{
    blake3_file_hex as hash_file_blake3, blake3_hex as hash_bytes_blake3,
    fingerprint_dll_directory, hash_files_parallel, publish_cache_dir_atomic,
    publish_cache_file_atomic, unique_tmp_suffix, write_cache_bytes_atomic,
    write_file_atomic as write_bytes_atomic,
};
use crate::incremental::{
    cache_dir, load_versioned_json, manifest_path_for_root, metadata_is_executable,
    mtime_nanos_i128 as metadata_mtime_nanos, normalize_rel_path, prepare_dest_for_overwrite,
    prune_empty_dirs_deepest_first, read_binary_payload_at, read_verified_binary_payload_at,
    save_json_atomic, set_file_executable,
};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

/// Manifest schema version for `<project-data>/desktop-build/manifests/*.json`.
pub(crate) const DESKTOP_INCREMENTAL_FORMAT_VERSION: u32 = 1;

/// Cache format version for per-asset `.udoc` scene/YAML/prefab cache entries.
pub(crate) const DESKTOP_UDOC_CACHE_VERSION: u32 = 8;

/// Cache format version for `ProjectSettings/*.asset.udoc` cache entries.
pub(crate) const DESKTOP_PROJECT_SETTINGS_CACHE_VERSION: u32 = 2;

/// Cecil IL-rewritten + PE-normalized game/plugin assembly batches.
/// Version 2 checks the full output inventory and key-bound manifest digest.
pub(crate) const DESKTOP_IL_CACHE_VERSION: u32 = 2;

/// Cache format version for stripped/PE-patched desktop player executables and stripped PhysX libs.
pub(crate) const DESKTOP_PLAYER_BIN_CACHE_VERSION: u32 = 1;

/// Cache format version for desktop window/app icons (`app_icon.png`, `AppIcon.icns`).
pub(crate) const DESKTOP_ICON_CACHE_VERSION: u32 = 1;

/// Cache format version for extracted built-in resources (`LegacyRuntime.ttf`, `ui_default_theme.bin`).
pub(crate) const DESKTOP_RESOURCE_CACHE_VERSION: u32 = 3;

/// Cache format version for Editor `RenderPipelineGlobalSettings` baking.
pub(crate) const DESKTOP_RP_GLOBAL_CACHE_VERSION: u32 = 2;

/// Cache format version for Editor `ScriptedImporter` baking.
pub(crate) const DESKTOP_SCRIPTED_IMPORTER_CACHE_VERSION: u32 = 6;

const UDOC_CACHE_MAGIC: &[u8; 4] = b"UDC2";

/// Per-target cache directories under `<project-data>/desktop-build/cache/<target>/`.
#[derive(Debug, Clone)]
pub(crate) struct DesktopCacheLayout {
    pub(crate) target_cache_dir: PathBuf,
    pub(crate) manifests_dir: PathBuf,
    pub(crate) udoc_dir: PathBuf,
    pub(crate) umesh_dir: PathBuf,
    pub(crate) utex_dir: PathBuf,
    pub(crate) audio_dir: PathBuf,
    pub(crate) il_passes_dir: PathBuf,
    pub(crate) project_settings_dir: PathBuf,
    pub(crate) player_bin_dir: PathBuf,
    pub(crate) icons_dir: PathBuf,
    pub(crate) resources_dir: PathBuf,
    pub(crate) rp_globals_dir: PathBuf,
    pub(crate) scripted_importers_dir: PathBuf,
}

impl DesktopCacheLayout {
    pub(crate) fn new(unbound_dir: &Path, target: DesktopTarget) -> Self {
        let root = unbound_dir.join("desktop-build");
        let target_cache_dir = root.join("cache").join(target.as_str());
        let manifests_dir = root.join("manifests");
        Self {
            udoc_dir: target_cache_dir.join("udoc"),
            umesh_dir: target_cache_dir.join("umesh"),
            utex_dir: target_cache_dir.join("utex"),
            audio_dir: target_cache_dir.join("audio"),
            il_passes_dir: target_cache_dir.join("il-passes"),
            project_settings_dir: target_cache_dir.join("project-settings"),
            player_bin_dir: target_cache_dir.join("player-bin"),
            icons_dir: target_cache_dir.join("icons"),
            resources_dir: target_cache_dir.join("resources"),
            rp_globals_dir: target_cache_dir.join("rp-globals"),
            scripted_importers_dir: target_cache_dir.join("scripted-importers"),
            target_cache_dir,
            manifests_dir,
        }
    }

    /// Removes the per-target incremental cache directory (used by `--clean`).
    pub(crate) fn wipe_target_cache(&self) -> Result<()> {
        if self.target_cache_dir.exists() {
            fs::remove_dir_all(&self.target_cache_dir).with_context(|| {
                format!(
                    "clearing desktop incremental cache at {}",
                    self.target_cache_dir.display()
                )
            })?;
        }
        Ok(())
    }

    pub(crate) fn manifest_path_for_bundle(&self, canonical_bundle_root: &Path) -> PathBuf {
        manifest_path_for_root(&self.manifests_dir, canonical_bundle_root, false, Some(32))
    }
}

/// Recorded metadata for one file owned by a standalone desktop output bundle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BundleFileRecord {
    /// BLAKE3 hex digest of the exact file bytes written to disk.
    pub(crate) content_hash: String,
    /// Optional content-hash key of the inputs that produced this derived file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) input_key: Option<String>,
    pub(crate) size: u64,
    pub(crate) mtime_nanos: i128,
    #[serde(default)]
    pub(crate) executable: bool,
}

/// Persisted output bundle manifest stored in `<project-data>/desktop-build/manifests/`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BundleManifest {
    pub(crate) format_version: u32,
    pub(crate) target: String,
    pub(crate) bundle_root: String,
    pub(crate) product_name: String,
    pub(crate) executable_name: String,
    pub(crate) development: bool,
    pub(crate) unity_version: String,
    pub(crate) files: BTreeMap<String, BundleFileRecord>,
}

/// Statistics accumulated during one incremental bundle sync pass.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct BundleSyncStats {
    pub(crate) reused_files: usize,
    pub(crate) written_files: usize,
    pub(crate) pruned_files: usize,
    pub(crate) pruned_dirs: usize,
}

/// Manages surgical diff-sync of every file inside `bundle_root` while persisting the manifest
/// strictly outside `bundle_root` under `<project-data>/desktop-build/manifests/`.
pub(crate) struct BundleSyncSession {
    bundle_root: PathBuf,
    canonical_bundle_root: PathBuf,
    manifest_path: PathBuf,
    target: DesktopTarget,
    product_name: String,
    executable_name: String,
    development: bool,
    unity_version: String,
    prev_files: BTreeMap<String, BundleFileRecord>,
    current_files: BTreeMap<String, BundleFileRecord>,
    bundle_mutated: bool,
    incremental_reused_bundle: bool,
    pub(crate) stats: BundleSyncStats,
}

impl BundleSyncSession {
    /// Opens an incremental sync session for `bundle_root`.
    ///
    /// If `clean` is true, or `bundle_root` has no matching valid manifest (e.g. first build,
    /// switched target OS, upgraded manifest format, or corrupt manifest), any existing
    /// `bundle_root` directory is cleanly wiped first (refusing symlinks).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn open(
        cache: &DesktopCacheLayout,
        bundle_root: &Path,
        canonical_bundle_root: &Path,
        target: DesktopTarget,
        product_name: &str,
        executable_name: &str,
        development: bool,
        unity_version: &str,
        clean: bool,
    ) -> Result<Self> {
        let manifest_path = cache.manifest_path_for_bundle(canonical_bundle_root);

        if let Ok(meta) = fs::symlink_metadata(bundle_root)
            && meta.file_type().is_symlink()
        {
            bail!(
                "refusing to remove symlink at output bundle path '{}'",
                bundle_root.display()
            );
        }

        if clean && manifest_path.is_file() {
            let _ = fs::remove_file(&manifest_path);
        }

        let canonical_str = canonical_bundle_root.to_string_lossy().into_owned();
        let prev_manifest: Option<BundleManifest> =
            if !clean && bundle_root.is_dir() && manifest_path.is_file() {
                load_versioned_json(&manifest_path, |m: &BundleManifest| {
                    m.format_version == DESKTOP_INCREMENTAL_FORMAT_VERSION
                        && m.target == target.as_str()
                        && m.bundle_root == canonical_str
                })
            } else {
                None
            };

        let (prev_files, incremental_reused_bundle) = match prev_manifest {
            Some(m) => (m.files, true),
            None => {
                if bundle_root.exists() {
                    fs::remove_dir_all(bundle_root).with_context(|| {
                        format!("removing previous bundle at {}", bundle_root.display())
                    })?;
                }
                (BTreeMap::new(), false)
            }
        };

        Ok(Self {
            bundle_root: bundle_root.to_path_buf(),
            canonical_bundle_root: canonical_bundle_root.to_path_buf(),
            manifest_path,
            target,
            product_name: product_name.to_string(),
            executable_name: executable_name.to_string(),
            development,
            unity_version: unity_version.to_string(),
            prev_files,
            current_files: BTreeMap::new(),
            bundle_mutated: !incremental_reused_bundle,
            incremental_reused_bundle,
            stats: BundleSyncStats::default(),
        })
    }

    pub(crate) fn is_incremental_reuse(&self) -> bool {
        self.incremental_reused_bundle
    }

    pub(crate) fn bundle_mutated(&self) -> bool {
        self.bundle_mutated
    }

    /// Converts an absolute path inside `bundle_root` into a normalized forward-slash relative key.
    pub(crate) fn rel_key(&self, abs_path: &Path) -> Result<String> {
        let rel = abs_path.strip_prefix(&self.bundle_root).with_context(|| {
            format!(
                "path '{}' is outside bundle root '{}'",
                abs_path.display(),
                self.bundle_root.display()
            )
        })?;
        normalize_rel_path(rel)
    }

    /// Returns true if `abs_dest` has already been staged during the current build.
    pub(crate) fn has_staged(&self, abs_dest: &Path) -> bool {
        self.rel_key(abs_dest)
            .ok()
            .is_some_and(|k| self.current_files.contains_key(&k))
    }

    fn verify_dest_matches_record(&self, abs_dest: &Path, rec: &BundleFileRecord) -> bool {
        let Ok(meta) = fs::symlink_metadata(abs_dest) else {
            return false;
        };
        if !meta.file_type().is_file() {
            return false;
        }
        if meta.len() != rec.size || metadata_mtime_nanos(&meta) != rec.mtime_nanos {
            return false;
        }
        #[cfg(unix)]
        {
            if metadata_is_executable(&meta) != rec.executable {
                return false;
            }
        }
        true
    }

    /// Returns true if `abs_dest` is present in the previous manifest AND still matches its
    /// recorded regular-file metadata (`size`, `mtime`, `executable`) on disk.
    pub(crate) fn is_dest_unchanged_on_disk(&self, abs_dest: &Path) -> bool {
        let Ok(key) = self.rel_key(abs_dest) else {
            return false;
        };
        let Some(prev) = self.prev_files.get(&key) else {
            return false;
        };
        self.verify_dest_matches_record(abs_dest, prev)
    }

    /// Returns true if the destination file on disk still matches the previous manifest record
    /// for `input_key` and `executable` (same input hash, size, mtime, and exec bit).
    pub(crate) fn is_dest_up_to_date_for_input_key(
        &self,
        abs_dest: &Path,
        input_key: &str,
        executable: bool,
    ) -> bool {
        let Ok(key) = self.rel_key(abs_dest) else {
            return false;
        };
        let Some(prev) = self.prev_files.get(&key) else {
            return false;
        };
        if prev.input_key.as_deref() != Some(input_key) || prev.executable != executable {
            return false;
        }
        self.verify_dest_matches_record(abs_dest, prev)
    }

    /// Retains an unchanged file from the previous manifest into the current manifest without
    /// touching disk.
    pub(crate) fn retain_unchanged(&mut self, abs_dest: &Path) -> Result<()> {
        let key = self.rel_key(abs_dest)?;
        let prev = self.prev_files.get(&key).cloned().with_context(|| {
            format!("cannot retain '{key}': missing from previous bundle manifest")
        })?;
        self.current_files.insert(key, prev);
        self.stats.reused_files += 1;
        Ok(())
    }

    /// Syncs a source file on disk to `abs_dest` using its precomputed BLAKE3 `src_hash`.
    /// Skips copying if `abs_dest` already matches in content hash, size, mtime, and permissions.
    pub(crate) fn sync_file_from_source_with_hash(
        &mut self,
        abs_dest: &Path,
        src_path: &Path,
        src_hash: &str,
        input_key: Option<String>,
        executable: bool,
    ) -> Result<bool> {
        let key = self.rel_key(abs_dest)?;
        let effective_executable = if cfg!(unix) {
            executable
                || fs::metadata(src_path)
                    .map(|m| metadata_is_executable(&m))
                    .unwrap_or(false)
        } else {
            executable
        };
        if let Some(prev) = self.prev_files.get(&key)
            && prev.content_hash == src_hash
            && prev.executable == effective_executable
            && self.verify_dest_matches_record(abs_dest, prev)
        {
            let mut retained = prev.clone();
            if input_key.is_some() {
                retained.input_key = input_key;
            }
            self.current_files.insert(key, retained);
            self.stats.reused_files += 1;
            return Ok(false);
        }

        if let Some(parent) = abs_dest.parent() {
            fs::create_dir_all(parent)?;
        }
        prepare_dest_for_overwrite(abs_dest, !effective_executable)?;
        fs::copy(src_path, abs_dest)
            .with_context(|| format!("copying {} -> {}", src_path.display(), abs_dest.display()))?;
        if executable {
            set_file_executable(abs_dest)?;
        }
        let meta = fs::symlink_metadata(abs_dest)?;
        self.current_files.insert(
            key,
            BundleFileRecord {
                content_hash: src_hash.to_string(),
                input_key,
                size: meta.len(),
                mtime_nanos: metadata_mtime_nanos(&meta),
                executable: if cfg!(unix) {
                    metadata_is_executable(&meta)
                } else {
                    executable
                },
            },
        );
        self.bundle_mutated = true;
        self.stats.written_files += 1;
        Ok(true)
    }

    /// Syncs a source file on disk to `abs_dest`, hashing `src_path` with BLAKE3 first.
    /// Returns `Ok(true)` if the file was written/updated, `Ok(false)` if skipped unchanged.
    pub(crate) fn sync_file_from_source(
        &mut self,
        abs_dest: &Path,
        src_path: &Path,
        input_key: Option<String>,
        executable: bool,
    ) -> Result<bool> {
        let src_hash = hash_file_blake3(src_path)?;
        self.sync_file_from_source_with_hash(abs_dest, src_path, &src_hash, input_key, executable)
    }

    /// Syncs an in-memory byte buffer to `abs_dest`. Skips writing if `abs_dest` already has
    /// identical BLAKE3 content hash, size, mtime, and permissions.
    pub(crate) fn sync_file_from_bytes(
        &mut self,
        abs_dest: &Path,
        bytes: &[u8],
        input_key: Option<String>,
        executable: bool,
    ) -> Result<bool> {
        let key = self.rel_key(abs_dest)?;
        let content_hash = hash_bytes_blake3(bytes);
        if let Some(prev) = self.prev_files.get(&key)
            && prev.content_hash == content_hash
            && prev.executable == executable
            && self.verify_dest_matches_record(abs_dest, prev)
        {
            let mut retained = prev.clone();
            if input_key.is_some() {
                retained.input_key = input_key;
            }
            self.current_files.insert(key, retained);
            self.stats.reused_files += 1;
            return Ok(false);
        }

        if let Some(parent) = abs_dest.parent() {
            fs::create_dir_all(parent)?;
        }
        prepare_dest_for_overwrite(abs_dest, !executable)?;
        fs::write(abs_dest, bytes).with_context(|| format!("writing {}", abs_dest.display()))?;
        if executable {
            set_file_executable(abs_dest)?;
        }
        let meta = fs::symlink_metadata(abs_dest)?;
        self.current_files.insert(
            key,
            BundleFileRecord {
                content_hash,
                input_key,
                size: meta.len(),
                mtime_nanos: metadata_mtime_nanos(&meta),
                executable: if cfg!(unix) {
                    metadata_is_executable(&meta)
                } else {
                    executable
                },
            },
        );
        self.bundle_mutated = true;
        self.stats.written_files += 1;
        Ok(true)
    }

    /// Records a file that was written directly to `abs_dest` by an external helper (such as
    /// `precompile_project_shaders` or `codesign`), comparing its BLAKE3 content hash against any
    /// previous record to track whether bundle content actually changed.
    pub(crate) fn record_written_file(
        &mut self,
        abs_dest: &Path,
        input_key: Option<String>,
        executable: bool,
    ) -> Result<()> {
        let key = self.rel_key(abs_dest)?;
        let content_hash = hash_file_blake3(abs_dest)?;
        let meta = fs::symlink_metadata(abs_dest)?;
        let changed = self
            .prev_files
            .get(&key)
            .is_none_or(|prev| prev.content_hash != content_hash);
        if changed {
            self.bundle_mutated = true;
            self.stats.written_files += 1;
        } else {
            self.stats.reused_files += 1;
        }
        self.current_files.insert(
            key,
            BundleFileRecord {
                content_hash,
                input_key,
                size: meta.len(),
                mtime_nanos: metadata_mtime_nanos(&meta),
                executable: if cfg!(unix) {
                    metadata_is_executable(&meta)
                } else {
                    executable
                },
            },
        );
        Ok(())
    }

    /// Removes every file (and symlink) inside `bundle_root` that is NOT present in
    /// `current_files` (plus any empty non-structural directories left behind).
    ///
    /// Pass `preserve_paths` for any relative paths that will be handled after pruning (e.g.
    /// `Contents/_CodeSignature/CodeResources` on macOS when the bundle was not mutated).
    pub(crate) fn prune_stale_files(
        &mut self,
        structural_dirs: &[PathBuf],
        preserve_rel_keys: &[&str],
    ) -> Result<()> {
        let preserve_set: BTreeSet<&str> = preserve_rel_keys.iter().copied().collect();
        let mut stale_files: Vec<PathBuf> = Vec::new();
        let mut all_dirs: Vec<PathBuf> = Vec::new();

        for entry in WalkDir::new(&self.bundle_root)
            .follow_links(false)
            .into_iter()
            .filter_map(|e| e.ok())
        {
            let path = entry.path();
            if path == self.bundle_root {
                continue;
            }
            if entry.file_type().is_dir() {
                all_dirs.push(path.to_path_buf());
                continue;
            }
            let Ok(key) = self.rel_key(path) else {
                continue;
            };
            if !self.current_files.contains_key(&key) && !preserve_set.contains(key.as_str()) {
                stale_files.push(path.to_path_buf());
            }
        }

        for file in stale_files {
            if fs::remove_file(&file).is_ok() {
                self.bundle_mutated = true;
                self.stats.pruned_files += 1;
            }
        }

        // Preserve required structural directories (and all their ancestors up to bundle_root).
        let mut keep_dirs: BTreeSet<PathBuf> = BTreeSet::new();
        keep_dirs.insert(self.bundle_root.clone());
        for dir in structural_dirs {
            let mut cur = dir.as_path();
            while cur.starts_with(&self.bundle_root) {
                keep_dirs.insert(cur.to_path_buf());
                let Some(parent) = cur.parent() else {
                    break;
                };
                if parent == cur {
                    break;
                }
                cur = parent;
            }
        }

        // Sort deepest directories first so nested empty trees collapse in one pass.
        self.stats.pruned_dirs += prune_empty_dirs_deepest_first(all_dirs, &keep_dirs);

        Ok(())
    }

    /// Persists the updated bundle manifest atomically into `<project-data>/desktop-build/manifests/`.
    pub(crate) fn save_manifest(&self) -> Result<()> {
        let manifest = BundleManifest {
            format_version: DESKTOP_INCREMENTAL_FORMAT_VERSION,
            target: self.target.as_str().to_string(),
            bundle_root: self.canonical_bundle_root.to_string_lossy().into_owned(),
            product_name: self.product_name.clone(),
            executable_name: self.executable_name.clone(),
            development: self.development,
            unity_version: self.unity_version.clone(),
            files: self.current_files.clone(),
        };
        save_json_atomic(&self.manifest_path, &manifest, false)
    }
}

// ---------------------------------------------------------------------------
// Per-asset .udoc cache (scenes, prefabs, materials, ScriptableObjects)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UdocCacheHeader {
    pub(crate) format_version: u32,
    pub(crate) binary_format_version: u32,
    pub(crate) udoc_format_version: u16,
    pub(crate) is_lighting_skip: bool,
    pub(crate) is_empty_skip: bool,
    pub(crate) prefab_root_id: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) prefab_root_name: Option<String>,
    /// Exact expected byte length of the `.udoc` payload (`0` for explicit skip records).
    pub(crate) payload_len: u64,
    /// Lowercase hex BLAKE3 digest of the `.udoc` payload (`blake3(b"")` for explicit skip records).
    pub(crate) payload_hash: String,
    /// Sorted list of `(guid_hex, Option<file_blake3_hex>)` for every transitive prefab dependency
    /// queried during flattening (including missing prefabs recorded as `None`).
    pub(crate) deps: Vec<(String, Option<String>)>,
}

impl UdocCacheHeader {
    pub(crate) fn for_skip(
        is_lighting_skip: bool,
        is_empty_skip: bool,
        deps: Vec<(String, Option<String>)>,
    ) -> Self {
        Self {
            format_version: DESKTOP_UDOC_CACHE_VERSION,
            binary_format_version: unbound_scene::BINARY_FORMAT_VERSION,
            udoc_format_version: unbound_bundle::udoc::UDOC_FORMAT_VERSION,
            is_lighting_skip,
            is_empty_skip,
            prefab_root_id: 0,
            prefab_root_name: None,
            payload_len: 0,
            payload_hash: hash_bytes_blake3(&[]),
            deps,
        }
    }

    pub(crate) fn for_payload(
        prefab_root_id: i64,
        prefab_root_name: Option<String>,
        deps: Vec<(String, Option<String>)>,
        udoc_payload: &[u8],
    ) -> Self {
        Self {
            format_version: DESKTOP_UDOC_CACHE_VERSION,
            binary_format_version: unbound_scene::BINARY_FORMAT_VERSION,
            udoc_format_version: unbound_bundle::udoc::UDOC_FORMAT_VERSION,
            is_lighting_skip: false,
            is_empty_skip: false,
            prefab_root_id,
            prefab_root_name,
            payload_len: udoc_payload.len() as u64,
            payload_hash: hash_bytes_blake3(udoc_payload),
            deps,
        }
    }
}

/// Encodes a `.udoc` cache entry: `UDC2` + `header_len: u32 LE` + JSON header (with body length
/// and BLAKE3 digest) + `.udoc` bytes.
pub(crate) fn encode_udoc_cache_entry(
    header: &UdocCacheHeader,
    udoc_payload: &[u8],
) -> Result<Vec<u8>> {
    let mut stamped = header.clone();
    stamped.format_version = DESKTOP_UDOC_CACHE_VERSION;
    stamped.payload_len = udoc_payload.len() as u64;
    stamped.payload_hash = hash_bytes_blake3(udoc_payload);
    if stamped.is_empty_skip || stamped.is_lighting_skip {
        anyhow::ensure!(
            udoc_payload.is_empty(),
            "skip udoc cache record must have empty payload"
        );
    } else {
        anyhow::ensure!(
            unbound_bundle::udoc::is_udoc(udoc_payload),
            "non-skip udoc cache payload must begin with a valid UDOC header"
        );
    }
    let header_json = serde_json::to_vec(&stamped)?;
    let header_len: u32 = header_json
        .len()
        .try_into()
        .context("udoc cache header exceeds u32::MAX")?;
    let mut out = Vec::with_capacity(8 + header_json.len() + udoc_payload.len());
    out.extend_from_slice(UDOC_CACHE_MAGIC);
    out.extend_from_slice(&header_len.to_le_bytes());
    out.extend_from_slice(&header_json);
    out.extend_from_slice(udoc_payload);
    Ok(out)
}

/// Reads and validates the JSON header (and payload byte offset) from a `.udoc` cache file without
/// loading the compressed `.udoc` payload into memory, rejecting truncated or trailing-garbage
/// cache files immediately by checking the on-disk file size against `header.payload_len`.
pub(crate) fn read_udoc_cache_header(path: &Path) -> Option<(UdocCacheHeader, u64)> {
    let mut f = fs::File::open(path).ok()?;
    let file_len = f.metadata().ok()?.len();
    let mut prefix = [0u8; 8];
    f.read_exact(&mut prefix).ok()?;
    if &prefix[..4] != UDOC_CACHE_MAGIC {
        return None;
    }
    let header_len = u32::from_le_bytes(prefix[4..8].try_into().ok()?) as usize;
    if header_len > 16 * 1024 * 1024 {
        return None;
    }
    let mut header_buf = vec![0u8; header_len];
    f.read_exact(&mut header_buf).ok()?;
    let header: UdocCacheHeader = serde_json::from_slice(&header_buf).ok()?;
    if header.format_version != DESKTOP_UDOC_CACHE_VERSION
        || header.binary_format_version != unbound_scene::BINARY_FORMAT_VERSION
        || header.udoc_format_version != unbound_bundle::udoc::UDOC_FORMAT_VERSION
    {
        return None;
    }
    let payload_offset = 8u64 + header_len as u64;
    let actual_payload_len = file_len.checked_sub(payload_offset)?;
    if actual_payload_len != header.payload_len {
        return None;
    }
    if header.is_empty_skip || header.is_lighting_skip {
        if header.payload_len != 0 || header.payload_hash != hash_bytes_blake3(&[]) {
            return None;
        }
    } else if header.payload_len < 8 || header.payload_hash.len() != 64 {
        return None;
    }
    Some((header, payload_offset))
}

/// Reads and verifies the `.udoc` payload starting at `payload_offset` against `header.payload_len`,
/// `header.payload_hash`, and `.udoc` magic. Returns `None` on truncation, bit-flip, or corruption
/// so callers treat it as a clean cache miss and re-bake.
pub(crate) fn read_udoc_cache_payload(
    path: &Path,
    payload_offset: u64,
    header: &UdocCacheHeader,
) -> Option<Vec<u8>> {
    let payload = read_verified_binary_payload_at(
        path,
        payload_offset,
        header.payload_len,
        &header.payload_hash,
    )?;
    if !header.is_empty_skip && !header.is_lighting_skip && !unbound_bundle::udoc::is_udoc(&payload)
    {
        return None;
    }
    Some(payload)
}

/// Validates that every recorded transitive dependency in `header.deps` still has the exact same
/// presence and BLAKE3 content hash in `current_dep_hashes`, and computes a combined input key
/// incorporating `src_key` and all dependency hashes.
pub(crate) fn validate_udoc_deps_and_key(
    src_key: &str,
    header: &UdocCacheHeader,
    current_dep_hashes: &HashMap<String, String>,
) -> Option<String> {
    let mut h = blake3::Hasher::new();
    h.update(src_key.as_bytes());
    h.update(b"\0deps\0");
    for (dep_guid, recorded_hash) in &header.deps {
        let current = current_dep_hashes.get(dep_guid).map(String::as_str);
        if current != recorded_hash.as_deref() {
            return None;
        }
        h.update(dep_guid.as_bytes());
        h.update(b"=");
        if let Some(ch) = current {
            h.update(ch.as_bytes());
        } else {
            h.update(b"<missing>");
        }
        h.update(b"\0");
    }
    Some(h.finalize().to_hex().to_string())
}

// ---------------------------------------------------------------------------
// Cecil IL Pass Cache (avoids re-running 11 Cecil passes when DLLs didn't change)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CachedPluginScriptMetadata {
    pub(crate) file_id: i64,
    pub(crate) type_full_name: String,
    pub(crate) is_script_class: bool,
    pub(crate) is_plugin_asset: bool,
    pub(crate) is_nested: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CachedAssemblyBootMetadata {
    pub(crate) identity_name: String,
    pub(crate) identity_version: String,
    pub(crate) is_reference_assembly: bool,
    pub(crate) plugin_scripts: Vec<CachedPluginScriptMetadata>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CachedRuntimeInitMethodMetadata {
    pub(crate) assembly_file_name: String,
    pub(crate) type_full_name: String,
    pub(crate) method_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CachedIlPassManifest {
    pub(crate) rewritten: usize,
    pub(crate) passes_executed: Vec<String>,
    pub(crate) engine_math_dll: Option<String>,
    pub(crate) has_boot_metadata: bool,
    pub(crate) assembly_metadata: BTreeMap<String, CachedAssemblyBootMetadata>,
    pub(crate) runtime_init_methods: Vec<CachedRuntimeInitMethodMetadata>,
    /// Output DLLs stored in `<entry_dir>/dlls/<file_name>` with their BLAKE3 content hashes.
    pub(crate) output_dlls: BTreeMap<String, String>,
}

impl CachedIlPassManifest {
    pub(crate) fn from_report(
        report: &MobileIlRewriteReport,
        output_dlls: BTreeMap<String, String>,
    ) -> Self {
        let assembly_metadata = report
            .assembly_metadata
            .iter()
            .map(|(k, v)| {
                (
                    k.clone(),
                    CachedAssemblyBootMetadata {
                        identity_name: v.identity_name.clone(),
                        identity_version: v.identity_version.clone(),
                        is_reference_assembly: v.is_reference_assembly,
                        plugin_scripts: v
                            .plugin_scripts
                            .iter()
                            .map(|ps| CachedPluginScriptMetadata {
                                file_id: ps.file_id,
                                type_full_name: ps.type_full_name.clone(),
                                is_script_class: ps.is_script_class,
                                is_plugin_asset: ps.is_plugin_asset,
                                is_nested: ps.is_nested,
                            })
                            .collect(),
                    },
                )
            })
            .collect();
        let runtime_init_methods = report
            .runtime_init_methods
            .iter()
            .map(|m| CachedRuntimeInitMethodMetadata {
                assembly_file_name: m.assembly_file_name.clone(),
                type_full_name: m.type_full_name.clone(),
                method_name: m.method_name.clone(),
            })
            .collect();
        Self {
            rewritten: report.rewritten,
            passes_executed: report.passes_executed.clone(),
            engine_math_dll: report.engine_math_dll.clone(),
            has_boot_metadata: report.has_boot_metadata,
            assembly_metadata,
            runtime_init_methods,
            output_dlls,
        }
    }

    pub(crate) fn to_report(&self) -> MobileIlRewriteReport {
        let assembly_metadata = self
            .assembly_metadata
            .iter()
            .map(|(k, v)| {
                (
                    k.clone(),
                    MobileAssemblyBootMetadata {
                        identity_name: v.identity_name.clone(),
                        identity_version: v.identity_version.clone(),
                        is_reference_assembly: v.is_reference_assembly,
                        plugin_scripts: v
                            .plugin_scripts
                            .iter()
                            .map(|ps| MobilePluginScriptMetadata {
                                file_id: ps.file_id,
                                type_full_name: ps.type_full_name.clone(),
                                is_script_class: ps.is_script_class,
                                is_plugin_asset: ps.is_plugin_asset,
                                is_nested: ps.is_nested,
                            })
                            .collect(),
                    },
                )
            })
            .collect();
        let runtime_init_methods = self
            .runtime_init_methods
            .iter()
            .map(|m| MobileRuntimeInitMethodMetadata {
                assembly_file_name: m.assembly_file_name.clone(),
                type_full_name: m.type_full_name.clone(),
                method_name: m.method_name.clone(),
            })
            .collect();
        MobileIlRewriteReport {
            rewritten: self.rewritten,
            passes_executed: self.passes_executed.clone(),
            engine_math_dll: self.engine_math_dll.clone(),
            has_boot_metadata: self.has_boot_metadata,
            assembly_metadata,
            runtime_init_methods,
        }
    }
}

/// Every input survives the in-place IL passes. They can also emit an engine
/// math assembly. An empty batch is valid only when no DLLs were requested.
pub(crate) fn cached_il_passes(
    entry: &Path,
    inputs: &BTreeMap<String, (PathBuf, bool)>,
    input_hashes: &HashMap<PathBuf, String>,
    rewrite: impl FnOnce(&Path) -> Result<MobileIlRewriteReport>,
) -> Result<(CachedIlPassManifest, bool)> {
    cache_dir::load_or_build(
        entry,
        DESKTOP_IL_CACHE_VERSION,
        |dir, manifest: &CachedIlPassManifest| {
            let mut expected: BTreeSet<_> = inputs.keys().collect();
            expected.extend(manifest.engine_math_dll.iter());
            manifest.output_dlls.keys().eq(expected)
                && cache_dir::hash_outputs(&dir.join("dlls"))
                    .is_ok_and(|files| files == manifest.output_dlls)
        },
        |work| {
            let dlls = work.join("dlls");
            fs::create_dir(&dlls)?;
            for (name, (src, _)) in inputs {
                if Path::new(name).file_name() != Some(name.as_ref()) {
                    bail!("invalid assembly file name {name:?}");
                }
                let dst = dlls.join(name);
                fs::copy(src, &dst).with_context(|| {
                    format!("staging input assembly {} for IL passes", src.display())
                })?;
                // fs::copy inherits the plugin's permissions. The rewrite and PE
                // normalization operate in place on this private copy.
                let mut permissions = fs::metadata(&dst)?.permissions();
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    permissions.set_mode(permissions.mode() | 0o600);
                }
                #[cfg(not(unix))]
                permissions.set_readonly(false);
                fs::set_permissions(&dst, permissions)?;
                // The source may have changed after the build computed the key.
                if input_hashes.get(src) != Some(&hash_file_blake3(&dst)?) {
                    bail!(
                        "input assembly changed while staging IL passes: {}",
                        src.display()
                    );
                }
            }
            let report = rewrite(&dlls)?;
            Ok(CachedIlPassManifest::from_report(
                &report,
                cache_dir::hash_outputs(&dlls)?,
            ))
        },
    )
}

// ---------------------------------------------------------------------------
// Editor RPGlobalSettings & ScriptedImporter Caches
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CachedSynthesizedRpGlobal {
    pub(crate) pipeline_type: String,
    pub(crate) guid: String,
    pub(crate) file_id: i64,
    pub(crate) rel_file: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CachedRpGlobalsManifest {
    pub(crate) format_version: u32,
    /// Map of `guid -> rel_file` under `<cache_entry>/populated/` for populated RPGlobalSettings.
    pub(crate) populated: BTreeMap<String, String>,
    pub(crate) synthesized: Vec<CachedSynthesizedRpGlobal>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum CachedScriptedItemOutcome {
    Skipped,
    BakedYaml {
        rel_file: String,
        main_file_id: i64,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        generated_shaders: BTreeMap<String, String>,
    },
    BakedSico {
        sico_rel_file: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hierarchy_rel_file: Option<String>,
        main_file_id: i64,
        external_guids: Vec<String>,
        /// Generated `.compute`/`.shader` files produced under `GeneratedShaders/` for this VFX
        /// asset, cached under `<entry_dir>/generated-shaders/<rel>` as `rel -> blake3_hex`.
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        generated_shaders: BTreeMap<String, String>,
    },
    /// `.shadergraph` / `.shadersubgraph` and any shader/compute-only `ScriptedImporter` (e.g.
    /// `.urtshader` or custom `Shader`/`ComputeShader` importers with no YAML/SICO side output):
    /// records the files this asset produced inside `GeneratedShaders/`, cached under
    /// `<entry_dir>/generated-shaders/<rel>` as `rel -> blake3_hex`.
    BakedShaderGraph {
        generated_shaders: BTreeMap<String, String>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CachedScriptedItemManifest {
    pub(crate) format_version: u32,
    pub(crate) outcome: CachedScriptedItemOutcome,
}

/// Computes a BLAKE3 fingerprint of a project's Editor C# / package / host environment so any
/// change to project scripts, asmdefs, packages, scripting defines, staged player assemblies, or
/// Unbound's own managed Editor/Host assemblies invalidates Editor `ScriptedImporter` and
/// `RenderPipelineGlobalSettings` caches.
pub(crate) fn compute_editor_bake_env_fingerprint(
    project: &unbound_project::Project,
    staged_assembly_hashes: &BTreeMap<String, String>,
) -> String {
    let mut files: Vec<(String, PathBuf)> = Vec::new();
    for rel in [
        "ProjectSettings/ProjectVersion.txt",
        "ProjectSettings/ProjectSettings.asset",
        "Packages/manifest.json",
        "Packages/packages-lock.json",
    ] {
        let p = project.root.join(rel);
        if p.is_file() {
            files.push((rel.to_string(), p));
        }
    }
    // Include all `.cs`, `.asmdef`, `.asmref`, and `.dll` files under `Assets/`.
    let assets_dir = project.root.join("Assets");
    if assets_dir.is_dir() {
        for entry in WalkDir::new(&assets_dir)
            .follow_links(false)
            .into_iter()
            .filter_map(|e| e.ok())
        {
            if !entry.file_type().is_file() {
                continue;
            }
            let p = entry.path();
            let is_code = p.extension().and_then(|e| e.to_str()).is_some_and(|e| {
                matches!(
                    e.to_ascii_lowercase().as_str(),
                    "cs" | "asmdef" | "asmref" | "dll"
                )
            });
            if !is_code {
                continue;
            }
            if let Ok(rel) = p.strip_prefix(&project.root) {
                files.push((rel.to_string_lossy().replace('\\', "/"), p.to_path_buf()));
            }
        }
    }
    // Include code files inside embedded/local/git/unbound packages (Registry and BuiltIn packages
    // are immutable and pinned by `Packages/packages-lock.json` + Unity version).
    for pkg in &project.packages {
        let scan_pkg = matches!(
            pkg.source,
            unbound_project::PackageSource::Embedded
                | unbound_project::PackageSource::Local
                | unbound_project::PackageSource::LocalTarball
                | unbound_project::PackageSource::Git
                | unbound_project::PackageSource::Unbound
        );
        if !scan_pkg || !pkg.root.is_dir() {
            continue;
        }
        for entry in WalkDir::new(&pkg.root)
            .follow_links(false)
            .into_iter()
            .filter_map(|e| e.ok())
        {
            if !entry.file_type().is_file() {
                continue;
            }
            let p = entry.path();
            let is_code = p.extension().and_then(|e| e.to_str()).is_some_and(|e| {
                matches!(
                    e.to_ascii_lowercase().as_str(),
                    "cs" | "asmdef" | "asmref" | "dll"
                )
            });
            if !is_code {
                continue;
            }
            if let Ok(rel) = p.strip_prefix(&pkg.root) {
                files.push((
                    format!(
                        "pkg/{}/{}",
                        pkg.name,
                        rel.to_string_lossy().replace('\\', "/")
                    ),
                    p.to_path_buf(),
                ));
            }
        }
    }
    files.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    let paths: Vec<PathBuf> = files.iter().map(|(_, p)| p.clone()).collect();
    let hashes = hash_files_parallel(&paths);

    // Include Unbound's own managed Editor/Host assemblies (`Unbound.Host.dll`, `UnityEditor*.dll`).
    let host_managed_fp = unbound_host::managed_dir()
        .ok()
        .and_then(|d| fingerprint_dll_directory(&d).ok())
        .unwrap_or_default();

    let mut h = blake3::Hasher::new();
    h.update(project.version.to_string().as_bytes());
    h.update(b"\0host_managed\0");
    h.update(host_managed_fp.as_bytes());
    h.update(b"\0pkgs\0");
    let mut pkg_rows: Vec<(String, String, &'static str)> = project
        .packages
        .iter()
        .map(|p| (p.name.clone(), p.version.clone(), p.source.as_str()))
        .collect();
    pkg_rows.sort();
    for (name, ver, src) in pkg_rows {
        h.update(name.as_bytes());
        h.update(b"=");
        h.update(ver.as_bytes());
        h.update(b"@");
        h.update(src.as_bytes());
        h.update(b"\0");
    }
    h.update(b"\0staged_asms\0");
    for (name, digest) in staged_assembly_hashes {
        h.update(name.as_bytes());
        h.update(b"=");
        h.update(digest.as_bytes());
        h.update(b"\0");
    }
    h.update(b"\0files\0");
    for (rel, p) in files {
        h.update(rel.as_bytes());
        h.update(b"\0");
        if let Some(digest) = hashes.get(&p) {
            h.update(digest.as_bytes());
        }
        h.update(b"\0");
    }
    h.finalize().to_hex().to_string()
}

/// Synchronizes `<project-data>/GeneratedShaders/` to contain the exact set of `desired` files
/// (`rel_path -> (cached_source_path, expected_blake3_hex)`), skipping unchanged files and pruning
/// orphaned generated shader files from deleted/edited assets.
pub(crate) fn sync_generated_shaders_dir(
    unbound_dir: &Path,
    desired: &BTreeMap<String, (PathBuf, String)>,
) -> Result<()> {
    let dir = unbound_dir.join("GeneratedShaders");
    if desired.is_empty() {
        if dir.is_dir() {
            let _ = fs::remove_dir_all(&dir);
        }
        return Ok(());
    }
    fs::create_dir_all(&dir)?;

    let existing = snapshot_generated_shaders(unbound_dir);
    for (rel, (src, expected_hash)) in desired {
        if existing.get(rel).is_some_and(|h| h == expected_hash) {
            continue;
        }
        let dest = dir.join(rel);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        let bytes = fs::read(src)
            .with_context(|| format!("reading cached generated shader {}", src.display()))?;
        write_bytes_atomic(&dest, &bytes)?;
    }
    for rel in existing.keys() {
        if !desired.contains_key(rel) {
            let _ = fs::remove_file(dir.join(rel));
        }
    }
    // Remove any empty subdirectories left behind.
    let dirs: Vec<PathBuf> = WalkDir::new(&dir)
        .follow_links(false)
        .into_iter()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_dir() && e.path() != dir)
        .map(|e| e.into_path())
        .collect();
    let _ = prune_empty_dirs_deepest_first(dirs, &BTreeSet::new());
    Ok(())
}

/// Snapshots all files under `<project-data>/GeneratedShaders/` as `rel_path -> blake3_hex`.
pub(crate) fn snapshot_generated_shaders(unbound_dir: &Path) -> BTreeMap<String, String> {
    let dir = unbound_dir.join("GeneratedShaders");
    if !dir.is_dir() {
        return BTreeMap::new();
    }
    let mut entries: Vec<(String, PathBuf)> = Vec::new();
    for entry in WalkDir::new(&dir)
        .follow_links(false)
        .into_iter()
        .filter_map(|e| e.ok())
    {
        if !entry.file_type().is_file() {
            continue;
        }
        if let Ok(rel) = entry.path().strip_prefix(&dir) {
            entries.push((
                rel.to_string_lossy().replace('\\', "/"),
                entry.path().to_path_buf(),
            ));
        }
    }
    let paths: Vec<PathBuf> = entries.iter().map(|(_, p)| p.clone()).collect();
    let hashes = hash_files_parallel(&paths);
    let mut out = BTreeMap::new();
    for (rel, p) in entries {
        if let Some(digest) = hashes.get(&p) {
            out.insert(rel, digest.clone());
        }
    }
    out
}

/// Reads only the metadata header (`DesktopPackedAudioMeta`, `ext_suffix`) and payload byte offset
/// from a `.uac` desktop audio cache file without reading the audio payload bytes.
pub(crate) fn read_audio_cache_header(
    path: &Path,
    magic: &[u8; 4],
) -> Option<(
    unbound_runtime::standalone_pack::DesktopPackedAudioMeta,
    String,
    u64,
)> {
    let mut f = fs::File::open(path).ok()?;
    let mut head = [0u8; 8];
    f.read_exact(&mut head).ok()?;
    if &head[..4] != magic {
        return None;
    }
    let meta_len = u32::from_le_bytes(head[4..8].try_into().ok()?) as usize;
    if meta_len > 1024 * 1024 {
        return None;
    }
    let mut meta_buf = vec![0u8; meta_len];
    f.read_exact(&mut meta_buf).ok()?;
    let meta: unbound_runtime::standalone_pack::DesktopPackedAudioMeta =
        serde_json::from_slice(&meta_buf).ok()?;
    let mut ext_len_buf = [0u8; 2];
    f.read_exact(&mut ext_len_buf).ok()?;
    let ext_len = u16::from_le_bytes(ext_len_buf) as usize;
    let mut ext_buf = vec![0u8; ext_len];
    f.read_exact(&mut ext_buf).ok()?;
    let ext_suffix = String::from_utf8(ext_buf).ok()?;
    let offset = 8u64 + meta_len as u64 + 2u64 + ext_len as u64;
    Some((meta, ext_suffix, offset))
}

/// Reads the audio payload bytes from a `.uac` file starting at `payload_offset`.
pub(crate) fn read_audio_cache_payload(path: &Path, payload_offset: u64) -> Result<Vec<u8>> {
    read_binary_payload_at(path, payload_offset)
}

#[cfg(test)]
mod il_cache_tests {
    use super::*;

    #[test]
    fn il_cache_recovers_in_one_retry() {
        let base = std::env::temp_dir().join(format!("unbound-il-retry-{}", unique_tmp_suffix()));
        let entry = base.join("entry");
        let dll = entry.join("dlls/Game.dll");
        let math = entry.join("dlls/Generated.dll");
        let json = entry.join("manifest.json");
        let input = base.join("Game.dll");
        fs::create_dir_all(&base).unwrap();
        fs::write(&input, b"unmodified").unwrap();
        let hashes = hash_files_parallel(std::slice::from_ref(&input));
        let inputs = BTreeMap::from([("Game.dll".to_owned(), (input, false))]);
        let build = |expect_hit| {
            let (loaded, hit) = cached_il_passes(&entry, &inputs, &hashes, |dir| {
                assert_eq!(fs::read(dir.join("Game.dll"))?, b"unmodified");
                fs::write(dir.join("Game.dll"), b"valid replacement")?;
                fs::write(dir.join("Generated.dll"), b"generated")?;
                Ok(MobileIlRewriteReport {
                    rewritten: 1,
                    passes_executed: vec!["PassA".to_string()],
                    engine_math_dll: Some("Generated.dll".to_owned()),
                    has_boot_metadata: true,
                    runtime_init_methods: vec![MobileRuntimeInitMethodMetadata {
                        assembly_file_name: "Game.dll".to_string(),
                        type_full_name: "Game.Boot".to_string(),
                        method_name: "Init".to_string(),
                    }],
                    ..Default::default()
                })
            })
            .unwrap();
            assert_eq!(hit, expect_hit);
            assert_eq!(loaded.rewritten, 1);
            assert_eq!(loaded.to_report().runtime_init_methods.len(), 1);
            assert_eq!(loaded.output_dlls.len(), 2);
            let files: BTreeMap<_, _> = loaded
                .output_dlls
                .iter()
                .map(|(name, digest)| {
                    let bytes = fs::read(entry.join("dlls").join(name)).unwrap();
                    assert_eq!(&crate::incremental::blake3_hex(&bytes), digest);
                    (name.clone(), bytes)
                })
                .collect();
            (fs::read(&json).unwrap(), files)
        };
        let clean = build(false);
        assert_eq!(build(true), clean);
        fs::remove_file(&dll).unwrap();
        assert_eq!(build(false), clean);
        fs::write(&dll, b"v").unwrap();
        assert_eq!(build(false), clean);
        fs::write(&dll, b"wrong replacement").unwrap();
        assert_eq!(build(false), clean);
        #[cfg(unix)]
        {
            let outside = base.join("outside");
            fs::rename(&dll, &outside).unwrap();
            std::os::unix::fs::symlink(&outside, &dll).unwrap();
            assert_eq!(build(false), clean);
            assert!(dll.symlink_metadata().unwrap().is_file());
            assert_eq!(fs::read(&outside).unwrap(), b"valid replacement");
        }
        fs::remove_file(&math).unwrap();
        assert_eq!(build(false), clean);
        fs::write(entry.join("dlls/Extra.dll"), b"foreign").unwrap();
        assert_eq!(build(false), clean);
        assert!(!entry.join("dlls/Extra.dll").exists());
        fs::write(&json, b"{").unwrap();
        assert_eq!(build(false), clean);
        fs::remove_file(&json).unwrap();
        assert_eq!(build(false), clean);
        fs::remove_file(entry.join("manifest.blake3")).unwrap();
        assert_eq!(build(false), clean);
        assert_eq!(build(true), clean);
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn il_cache_concurrent_publishers_return_the_winning_manifest() {
        let base = std::env::temp_dir().join(format!("unbound-il-writers-{}", unique_tmp_suffix()));
        let entry = base.join("entry");
        fs::create_dir_all(&entry).unwrap();
        fs::write(entry.join("manifest.json"), b"partial").unwrap();
        let input = base.join("Game.dll");
        fs::write(&input, b"original").unwrap();
        let hashes = hash_files_parallel(std::slice::from_ref(&input));
        let inputs = BTreeMap::from([("Game.dll".to_owned(), (input, true))]);
        let barrier = std::sync::Barrier::new(2);
        let publish = |id: u8| {
            let (manifest, _) = cached_il_passes(&entry, &inputs, &hashes, |dir| {
                fs::write(dir.join("Game.dll"), [id])?;
                barrier.wait();
                Ok(MobileIlRewriteReport {
                    rewritten: id.into(),
                    ..Default::default()
                })
            })
            .unwrap();
            manifest.rewritten
        };
        std::thread::scope(|s| {
            let other = s.spawn(|| publish(1));
            let winner = publish(2);
            assert_eq!(other.join().unwrap(), winner);
            assert_eq!(
                fs::read(entry.join("dlls/Game.dll")).unwrap(),
                [winner as u8]
            );
            let (again, hit) =
                cached_il_passes(&entry, &inputs, &hashes, |_| panic!("expected a cache hit"))
                    .unwrap();
            assert!(hit);
            assert_eq!(again.rewritten, winner);
        });
        assert_eq!(fs::read_dir(&base).unwrap().count(), 3); // input, entry, lock
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn il_cache_rejects_partial_batches_but_accepts_empty_input() {
        let base = std::env::temp_dir().join(format!("unbound-il-partial-{}", unique_tmp_suffix()));
        fs::create_dir_all(&base).unwrap();
        let entry = base.join("entry");
        let input = base.join("Game.dll");
        fs::write(&input, b"original").unwrap();
        let hashes = hash_files_parallel(std::slice::from_ref(&input));
        let inputs = BTreeMap::from([("Game.dll".to_owned(), (input, true))]);
        assert!(
            cached_il_passes(&entry, &inputs, &hashes, |dir| {
                fs::remove_file(dir.join("Game.dll"))?;
                Ok(Default::default())
            })
            .is_err()
        );
        assert!(!entry.exists());
        assert!(cached_il_passes(&entry, &inputs, &hashes, |_| bail!("failed rewrite")).is_err());
        assert!(!entry.exists());
        let empty = BTreeMap::new();
        let (_, hit) =
            cached_il_passes(&entry, &empty, &HashMap::new(), |_| Ok(Default::default())).unwrap();
        assert!(!hit);
        let (_, hit) = cached_il_passes(&entry, &empty, &HashMap::new(), |_| {
            panic!("expected a cache hit")
        })
        .unwrap();
        assert!(hit);
        let (repaired, hit) =
            cached_il_passes(&entry, &inputs, &hashes, |_| Ok(Default::default())).unwrap();
        assert!(!hit);
        assert_eq!(repaired.output_dlls.len(), 1);
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn il_cache_stages_read_only_plugins_as_writable_copies() {
        let base = std::env::temp_dir().join(format!("unbound-il-perms-{}", unique_tmp_suffix()));
        fs::create_dir_all(&base).unwrap();
        let entry = base.join("entry");
        let input = base.join("Plugin.dll");
        fs::write(&input, b"original").unwrap();
        let original = fs::metadata(&input).unwrap().permissions();
        let mut read_only = original.clone();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            read_only.set_mode(0o555);
        }
        #[cfg(not(unix))]
        read_only.set_readonly(true);
        fs::set_permissions(&input, read_only).unwrap();
        let inputs = BTreeMap::from([("Plugin.dll".to_owned(), (input.clone(), true))]);
        let hashes = hash_files_parallel(std::slice::from_ref(&input));
        cached_il_passes(&entry, &inputs, &hashes, |dir| {
            let staged = dir.join("Plugin.dll");
            let permissions = fs::metadata(&staged)?.permissions();
            assert!(!permissions.readonly());
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                assert_eq!(permissions.mode() & 0o777, 0o755);
            }
            fs::write(staged, b"rewritten")?;
            Ok(Default::default())
        })
        .unwrap();
        assert_eq!(
            fs::read(entry.join("dlls/Plugin.dll")).unwrap(),
            b"rewritten"
        );
        assert_eq!(fs::read(&input).unwrap(), b"original");
        assert!(fs::metadata(&input).unwrap().permissions().readonly());
        fs::set_permissions(&input, original).unwrap();
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn il_cache_rejects_inputs_replaced_after_hashing() {
        let base = std::env::temp_dir().join(format!("unbound-il-swap-{}", unique_tmp_suffix()));
        fs::create_dir_all(&base).unwrap();
        let entry = base.join("entry");
        let input = base.join("Plugin.dll");
        fs::write(&input, b"original").unwrap();
        let inputs = BTreeMap::from([("Plugin.dll".to_owned(), (input.clone(), true))]);
        let hashes = hash_files_parallel(std::slice::from_ref(&input));
        fs::write(&input, b"switched").unwrap();
        let result = cached_il_passes(&entry, &inputs, &hashes, |_| panic!("unexpected rewrite"));
        assert!(result.unwrap_err().to_string().contains("Plugin.dll"));
        assert!(!entry.exists());
        fs::write(&input, b"original").unwrap();
        let (_, hit) =
            cached_il_passes(&entry, &inputs, &hashes, |_| Ok(Default::default())).unwrap();
        assert!(!hit);
        assert_eq!(
            fs::read(entry.join("dlls/Plugin.dll")).unwrap(),
            b"original"
        );
        fs::remove_dir_all(base).unwrap();
    }
}
