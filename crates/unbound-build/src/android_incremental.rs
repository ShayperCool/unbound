//! Content-hash incremental build cache and manifest-tracked surgical directory sync for
//! `unbound build android`.
//!
//! Every cached artifact is keyed by a deterministic BLAKE3 digest over all inputs (source bytes,
//! `.meta` bytes, relevant build settings, toolchain/runtime versions, and explicit
//! `*_FORMAT_VERSION` constants). Directories that feed Gradle (`gradle-project/`) or direct APK
//! packaging (`android-build/{assets,lib,res,java}`) are synchronized surgically via
//! [`SurgicalSync`]: unchanged files are never rewritten (preserving mtimes for Gradle UP-TO-DATE
//! checks), overlaid destinations are resolved in memory before touching disk, and removed/stale
//! files are always pruned.

use anyhow::{Context, Result, bail};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::UNIX_EPOCH;
use unbound_yaml::Guid;
use walkdir::WalkDir;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

/// Bump whenever the `<project-data>/android-build/` directory layout changes.
pub const ANDROID_STAGE_FORMAT_VERSION: u32 = 1;
/// Bump whenever [`StageManifest`] serialization or semantics change.
pub const STAGE_MANIFEST_VERSION: u32 = 1;
/// Bump whenever `.udoc` cache entry layout or baking logic changes.
pub const UDOC_CACHE_FORMAT_VERSION: u32 = 2;
/// Bump whenever ScriptedImporter cache layout changes.
pub const SCRIPTED_CACHE_FORMAT_VERSION: u32 = 2;
/// Bump whenever Cecil IL rewrite + PE normalization cache layout changes.
pub const IL_REWRITE_CACHE_FORMAT_VERSION: u32 = 2;
/// Bump whenever direct-mode `javac` + `d8` cache layout changes.
pub const DEX_CACHE_FORMAT_VERSION: u32 = 1;
/// Bump whenever direct-mode `aapt2` cache layout changes.
pub const AAPT2_CACHE_FORMAT_VERSION: u32 = 1;
/// Bump whenever resized Android app icon cache layout changes.
pub const ICON_CACHE_FORMAT_VERSION: u32 = 1;
/// Bump whenever direct-mode incremental zip / signed APK cache layout changes.
pub const APK_PACK_CACHE_FORMAT_VERSION: u32 = 2;
/// Bump whenever Gradle no-op output cache layout changes.
pub const GRADLE_OUTPUT_CACHE_FORMAT_VERSION: u32 = 2;
/// Bump whenever `publish_android_managed_runtime` cache layout changes.
pub const ANDROID_MANAGED_RUNTIME_CACHE_VERSION: u32 = 2;
/// Bump whenever AAR extraction cache stamp format changes.
pub const AAR_EXTRACT_CACHE_FORMAT_VERSION: u32 = 1;

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Returns the BLAKE3 hex digest of an in-memory byte slice.
pub fn hash_bytes_blake3(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

/// Streams a file through BLAKE3 in 64 KiB chunks and returns its lowercase hex digest.
pub fn hash_file_blake3(path: &Path) -> Result<String> {
    let mut file =
        File::open(path).with_context(|| format!("opening {} for hashing", path.display()))?;
    let mut hasher = blake3::Hasher::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file
            .read(&mut buf)
            .with_context(|| format!("reading {} for hashing", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize().to_hex().to_string())
}

/// Writes `bytes` to `dest` atomically using a sibling temporary file and rename.
pub fn atomic_write_bytes(dest: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("creating parent dir for {}", dest.display()))?;
    }
    let id = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let file_name = dest
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("unbound");
    let tmp = dest.with_file_name(format!(".{file_name}.{}.{}.tmp", std::process::id(), id));
    let write_res = (|| -> Result<()> {
        let mut f =
            File::create(&tmp).with_context(|| format!("creating temp file {}", tmp.display()))?;
        f.write_all(bytes)
            .with_context(|| format!("writing temp file {}", tmp.display()))?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    fs::rename(&tmp, dest).with_context(|| {
        let _ = fs::remove_file(&tmp);
        format!("renaming {} -> {}", tmp.display(), dest.display())
    })
}

/// Copies `src` to `dest` atomically via a sibling temporary file and rename.
pub fn atomic_copy_file(src: &Path, dest: &Path) -> Result<()> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("creating parent dir for {}", dest.display()))?;
    }
    let id = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let file_name = dest
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("unbound");
    let tmp = dest.with_file_name(format!(".{file_name}.{}.{}.tmp", std::process::id(), id));
    if let Err(err) = fs::copy(src, &tmp) {
        let _ = fs::remove_file(&tmp);
        return Err(err)
            .with_context(|| format!("copying {} -> {}", src.display(), dest.display()));
    }
    fs::rename(&tmp, dest).with_context(|| {
        let _ = fs::remove_file(&tmp);
        format!("renaming {} -> {}", tmp.display(), dest.display())
    })
}

/// Extracts a file's modification time in nanoseconds since UNIX_EPOCH (0 if unavailable).
pub fn mtime_nanos(meta: &fs::Metadata) -> u128 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

/// Ensures `stage_dir` matches [`ANDROID_STAGE_FORMAT_VERSION`], wiping it cleanly whenever
/// `clean` is true or the stored format stamp is missing/mismatched. Returns `true` if wiped.
pub fn ensure_stage_format(stage_dir: &Path, clean: bool) -> Result<bool> {
    let stamp_path = stage_dir.join("stage-format.txt");
    let expected = format!("v{ANDROID_STAGE_FORMAT_VERSION}\n");
    let matches = !clean
        && stamp_path.is_file()
        && fs::read_to_string(&stamp_path)
            .ok()
            .is_some_and(|s| s == expected);
    if !matches {
        if stage_dir.exists() {
            fs::remove_dir_all(stage_dir).with_context(|| {
                format!("cleaning stale Android build dir {}", stage_dir.display())
            })?;
        }
        fs::create_dir_all(stage_dir)?;
        atomic_write_bytes(&stamp_path, expected.as_bytes())?;
        return Ok(true);
    }
    Ok(false)
}

/// Removes all entries in `dir` whose file name is not in `keep_names`.
pub fn prune_other_entries_in_dir(dir: &Path, keep_names: &BTreeSet<String>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if keep_names.contains(&name) {
            continue;
        }
        let path = entry.path();
        if path.is_dir() {
            let _ = fs::remove_dir_all(&path);
        } else {
            let _ = fs::remove_file(&path);
        }
    }
}

// =============================================================================
// Manifest-Tracked Surgical Directory Sync
// =============================================================================

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileRecord {
    pub hash: String,
    pub len: u64,
    pub mtime_nanos: u128,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StageManifest {
    pub format_version: u32,
    pub files: BTreeMap<String, FileRecord>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SyncStats {
    pub written: usize,
    pub unchanged: usize,
    pub removed: usize,
    pub total: usize,
}

#[derive(Debug, Clone)]
enum PlannedSource {
    Bytes {
        data: Vec<u8>,
        known_hash: Option<String>,
    },
    File {
        path: PathBuf,
        known_hash: Option<String>,
    },
}

/// Planned, manifest-tracked surgical directory synchronizer.
///
/// Callers register desired files via [`Self::add_bytes`], [`Self::add_file`], or [`Self::add_dir`].
/// Later registrations for the same relative path cleanly replace earlier ones in memory (so
/// overlay directories like `Assets/Plugins/Android/res` never cause double-writes or mtime churn).
/// Calling [`Self::commit`] hashes sources in parallel, writes only files whose content actually
/// changed (preserving mtimes on unchanged files), prunes every removed or untracked file outside
/// `preserve_rel_dirs`, and atomically saves the manifest.
pub struct SurgicalSync {
    root: PathBuf,
    manifest_rel: String,
    prev: StageManifest,
    planned: BTreeMap<String, PlannedSource>,
}

impl SurgicalSync {
    pub fn open(root: &Path, manifest_rel: &str) -> Result<Self> {
        let manifest_rel = normalize_rel_path(manifest_rel)?;
        let manifest_path = root.join(&manifest_rel);
        let prev = fs::read(&manifest_path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<StageManifest>(&bytes).ok())
            .filter(|m| m.format_version == STAGE_MANIFEST_VERSION)
            .unwrap_or_default();
        Ok(Self {
            root: root.to_path_buf(),
            manifest_rel,
            prev,
            planned: BTreeMap::new(),
        })
    }

    pub fn add_bytes(&mut self, rel_path: &str, bytes: impl Into<Vec<u8>>) -> Result<()> {
        let rel = normalize_rel_path(rel_path)?;
        self.planned.insert(
            rel,
            PlannedSource::Bytes {
                data: bytes.into(),
                known_hash: None,
            },
        );
        Ok(())
    }

    pub fn add_file(&mut self, rel_path: &str, src: &Path) -> Result<()> {
        let rel = normalize_rel_path(rel_path)?;
        self.planned.insert(
            rel,
            PlannedSource::File {
                path: src.to_path_buf(),
                known_hash: None,
            },
        );
        Ok(())
    }

    pub fn has_planned(&self, rel_path: &str) -> bool {
        normalize_rel_path(rel_path)
            .ok()
            .is_some_and(|rel| self.planned.contains_key(&rel))
    }

    /// Recursively schedules all files under `src_dir` into `rel_prefix` (skipping any file whose
    /// forward-slash relative path inside `src_dir` is in `excluded_rel`).
    pub fn add_dir(
        &mut self,
        rel_prefix: &str,
        src_dir: &Path,
        excluded_rel: &[&str],
    ) -> Result<()> {
        if !src_dir.is_dir() {
            return Ok(());
        }
        let prefix = if rel_prefix.is_empty() {
            String::new()
        } else {
            normalize_rel_path(rel_prefix)?
        };
        let mut entries: Vec<(String, PathBuf)> = Vec::new();
        for entry in WalkDir::new(src_dir).into_iter().filter_map(|e| e.ok()) {
            if !entry.file_type().is_file() {
                continue;
            }
            if let Some(name) = entry.file_name().to_str()
                && (name.ends_with(".meta") || name == ".DS_Store")
            {
                continue;
            }
            let rel = entry.path().strip_prefix(src_dir)?;
            let rel_str = rel.to_string_lossy().replace('\\', "/");
            if excluded_rel.iter().any(|ex| *ex == rel_str) {
                continue;
            }
            let full_rel = if prefix.is_empty() {
                rel_str
            } else {
                format!("{prefix}/{rel_str}")
            };
            entries.push((full_rel, entry.path().to_path_buf()));
        }
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        for (full_rel, path) in entries {
            self.add_file(&full_rel, &path)?;
        }
        Ok(())
    }

    /// Computes and caches BLAKE3 content hashes for every currently planned file in parallel so
    /// [`Self::planned_tree_hash`] can be computed deterministically before [`Self::commit`]
    /// without hashing files twice.
    pub fn resolve_hashes(&mut self) -> Result<()> {
        let to_hash: Vec<(String, PathBuf)> = self
            .planned
            .iter()
            .filter_map(|(rel, src)| match src {
                PlannedSource::File {
                    path,
                    known_hash: None,
                } => Some((rel.clone(), path.clone())),
                _ => None,
            })
            .collect();
        let file_hashes: Vec<Result<(String, String)>> = to_hash
            .into_par_iter()
            .map(|(rel, path)| Ok((rel, hash_file_blake3(&path)?)))
            .collect();
        for item in file_hashes {
            let (rel, hash) = item?;
            if let Some(PlannedSource::File { known_hash, .. }) = self.planned.get_mut(&rel) {
                *known_hash = Some(hash);
            }
        }
        for src in self.planned.values_mut() {
            if let PlannedSource::Bytes { data, known_hash } = src
                && known_hash.is_none()
            {
                *known_hash = Some(hash_bytes_blake3(data));
            }
        }
        Ok(())
    }

    /// Computes a deterministic BLAKE3 digest over all currently planned entries whose relative
    /// path starts with `prefix` (excluding `exclude_rel` if provided). Call
    /// [`Self::resolve_hashes`] first so every entry has its hash populated.
    pub fn planned_tree_hash(&self, prefix: &str, exclude_rel: Option<&str>) -> String {
        let mut hasher = blake3::Hasher::new();
        hasher.update(&STAGE_MANIFEST_VERSION.to_le_bytes());
        for (rel, src) in &self.planned {
            if !prefix.is_empty() && !rel.starts_with(prefix) {
                continue;
            }
            if exclude_rel == Some(rel.as_str()) {
                continue;
            }
            let hash = match src {
                PlannedSource::Bytes { data, known_hash } => known_hash
                    .clone()
                    .unwrap_or_else(|| hash_bytes_blake3(data)),
                PlannedSource::File { path, known_hash } => known_hash
                    .clone()
                    .unwrap_or_else(|| hash_file_blake3(path).unwrap_or_default()),
            };
            hasher.update(&(rel.len() as u64).to_le_bytes());
            hasher.update(rel.as_bytes());
            hasher.update(b"\0");
            hasher.update(hash.as_bytes());
            hasher.update(b"\n");
        }
        hasher.finalize().to_hex().to_string()
    }

    /// Commits all planned files to disk, pruning stale/untracked files outside `preserve_rel_dirs`
    /// and returning `(SyncStats, committed_manifest)`.
    pub fn commit(self, preserve_rel_dirs: &[String]) -> Result<(SyncStats, StageManifest)> {
        fs::create_dir_all(&self.root)?;
        let preserve_norm: Vec<String> = preserve_rel_dirs
            .iter()
            .filter_map(|d| normalize_rel_path(d).ok())
            .collect();

        // 1. Compute content hashes & lengths for every planned entry in parallel.
        let planned_vec: Vec<(String, PlannedSource)> = self.planned.into_iter().collect();
        let resolved: Vec<Result<(String, PlannedSource, String, u64)>> = planned_vec
            .into_par_iter()
            .map(|(rel, src)| match src {
                PlannedSource::Bytes { data, known_hash } => {
                    let hash = known_hash.unwrap_or_else(|| hash_bytes_blake3(&data));
                    let len = data.len() as u64;
                    Ok((
                        rel,
                        PlannedSource::Bytes {
                            data,
                            known_hash: Some(hash.clone()),
                        },
                        hash,
                        len,
                    ))
                }
                PlannedSource::File { path, known_hash } => {
                    let meta = fs::metadata(&path)
                        .with_context(|| format!("stat source file {}", path.display()))?;
                    let len = meta.len();
                    let hash = match known_hash {
                        Some(h) => h,
                        None => hash_file_blake3(&path)?,
                    };
                    Ok((
                        rel,
                        PlannedSource::File {
                            path,
                            known_hash: Some(hash.clone()),
                        },
                        hash,
                        len,
                    ))
                }
            })
            .collect();

        let mut new_files: BTreeMap<String, FileRecord> = BTreeMap::new();
        let mut stats = SyncStats::default();
        let mut removed = 0usize;

        // 1b. Prune obsolete previously-tracked files BEFORE writing so path transitions
        //     between file and directory (`foo` <-> `foo/bar.txt`) never collide.
        let desired_keys: BTreeSet<String> = resolved
            .iter()
            .filter_map(|item| item.as_ref().ok().map(|(rel, _, _, _)| rel.clone()))
            .collect();
        for old_rel in self.prev.files.keys() {
            if !desired_keys.contains(old_rel) && !is_under_preserved(old_rel, &preserve_norm) {
                let p = self.root.join(old_rel);
                if p.is_file() && fs::remove_file(&p).is_ok() {
                    removed += 1;
                }
            }
        }

        // 2. Write only changed files (preserving mtime on unchanged files).
        for item in resolved {
            let (rel, src, hash, len) = item?;
            let dest = self.root.join(&rel);
            let mut unchanged = false;

            if let Ok(dest_meta) = fs::metadata(&dest)
                && dest_meta.is_file()
                && dest_meta.len() == len
            {
                let cur_mtime = mtime_nanos(&dest_meta);
                if let Some(prev_rec) = self.prev.files.get(&rel)
                    && prev_rec.hash == hash
                    && prev_rec.len == len
                    && prev_rec.mtime_nanos == cur_mtime
                {
                    unchanged = true;
                } else if let Ok(dest_hash) = hash_file_blake3(&dest)
                    && dest_hash == hash
                {
                    unchanged = true;
                }
                if unchanged {
                    new_files.insert(
                        rel,
                        FileRecord {
                            hash,
                            len,
                            mtime_nanos: cur_mtime,
                        },
                    );
                    stats.unchanged += 1;
                    continue;
                }
            }

            // Clear any blocking file ancestor (`file -> dir/file`) or existing directory at
            // `dest` (`dir/file -> file`) outside preserved directories.
            if let Some(parent) = dest.parent() {
                clear_blocking_file_ancestors(&self.root, parent, &preserve_norm, &mut removed)?;
                fs::create_dir_all(parent)?;
            }
            if let Ok(meta) = fs::symlink_metadata(&dest)
                && meta.is_dir()
                && !is_under_preserved(&rel, &preserve_norm)
            {
                removed += count_files_under(&dest);
                fs::remove_dir_all(&dest).with_context(|| {
                    format!(
                        "removing blocking directory {} before writing file",
                        dest.display()
                    )
                })?;
            }
            match src {
                PlannedSource::Bytes { data, .. } => {
                    atomic_write_bytes(&dest, &data)?;
                }
                PlannedSource::File { path, .. } => {
                    atomic_copy_file(&path, &dest)?;
                }
            }
            let written_meta = fs::metadata(&dest)
                .with_context(|| format!("stat synced file {}", dest.display()))?;
            new_files.insert(
                rel,
                FileRecord {
                    hash,
                    len,
                    mtime_nanos: mtime_nanos(&written_meta),
                },
            );
            stats.written += 1;
        }

        // 3. Prune any stray untracked files and empty directories outside `preserve_norm`.
        removed +=
            prune_untracked_tree(&self.root, &self.manifest_rel, &new_files, &preserve_norm)?;
        stats.removed = removed;
        stats.total = new_files.len();

        let manifest = StageManifest {
            format_version: STAGE_MANIFEST_VERSION,
            files: new_files,
        };
        let manifest_path = self.root.join(&self.manifest_rel);
        atomic_write_bytes(&manifest_path, &serde_json::to_vec(&manifest)?)?;
        Ok((stats, manifest))
    }
}

impl StageManifest {
    /// Deterministic BLAKE3 digest over all tracked `(rel_path, hash)` pairs matching optional
    /// prefix and exclusion filters.
    pub fn tree_hash(&self, prefix_filter: Option<&str>, exclude_rel: Option<&str>) -> String {
        let mut hasher = blake3::Hasher::new();
        hasher.update(&STAGE_MANIFEST_VERSION.to_le_bytes());
        for (rel, rec) in &self.files {
            if let Some(pfx) = prefix_filter
                && !rel.starts_with(pfx)
            {
                continue;
            }
            if exclude_rel == Some(rel.as_str()) {
                continue;
            }
            hasher.update(&(rel.len() as u64).to_le_bytes());
            hasher.update(rel.as_bytes());
            hasher.update(b"\0");
            hasher.update(rec.hash.as_bytes());
            hasher.update(b"\n");
        }
        hasher.finalize().to_hex().to_string()
    }
}

fn normalize_rel_path(rel: &str) -> Result<String> {
    let replaced = rel.replace('\\', "/");
    let mut parts = Vec::new();
    for comp in Path::new(&replaced).components() {
        match comp {
            Component::Normal(os) => {
                let s = os
                    .to_str()
                    .ok_or_else(|| anyhow::anyhow!("non-UTF-8 relative path: {rel}"))?;
                if !s.is_empty() {
                    parts.push(s);
                }
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                bail!("invalid relative sync path: {rel}");
            }
        }
    }
    if parts.is_empty() {
        bail!("empty relative sync path");
    }
    Ok(parts.join("/"))
}

fn is_under_preserved(rel: &str, preserve_norm: &[String]) -> bool {
    preserve_norm
        .iter()
        .any(|p| rel == p || rel.starts_with(&format!("{p}/")))
}

fn clear_blocking_file_ancestors(
    root: &Path,
    parent: &Path,
    preserve_norm: &[String],
    removed: &mut usize,
) -> Result<()> {
    let Ok(rel_parent) = parent.strip_prefix(root) else {
        return Ok(());
    };
    let mut cur = root.to_path_buf();
    let mut rel_parts = Vec::new();
    for comp in rel_parent.components() {
        if let Component::Normal(os) = comp {
            cur.push(os);
            rel_parts.push(os.to_string_lossy().into_owned());
            let rel_str = rel_parts.join("/");
            if is_under_preserved(&rel_str, preserve_norm) {
                break;
            }
            if let Ok(meta) = fs::symlink_metadata(&cur)
                && !meta.is_dir()
            {
                fs::remove_file(&cur).with_context(|| {
                    format!(
                        "removing blocking file {} before creating directory",
                        cur.display()
                    )
                })?;
                *removed += 1;
            }
        }
    }
    Ok(())
}

fn count_files_under(dir: &Path) -> usize {
    WalkDir::new(dir)
        .into_iter()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file())
        .count()
}

fn prune_untracked_tree(
    root: &Path,
    manifest_rel: &str,
    desired: &BTreeMap<String, FileRecord>,
    preserve_norm: &[String],
) -> Result<usize> {
    let mut removed = 0usize;
    let mut dirs_to_check: Vec<PathBuf> = Vec::new();
    let mut iter = WalkDir::new(root).into_iter();
    while let Some(Ok(entry)) = iter.next() {
        let path = entry.path();
        if path == root {
            continue;
        }
        let Ok(rel) = path.strip_prefix(root) else {
            continue;
        };
        let rel_str = rel.to_string_lossy().replace('\\', "/");
        if is_under_preserved(&rel_str, preserve_norm) {
            if entry.file_type().is_dir() {
                iter.skip_current_dir();
            }
            continue;
        }
        if entry.file_type().is_dir() {
            dirs_to_check.push(path.to_path_buf());
            continue;
        }
        if rel_str == manifest_rel {
            continue;
        }
        if !desired.contains_key(&rel_str) {
            if fs::remove_file(path).is_ok() {
                removed += 1;
            }
        }
    }
    // Remove empty directories deepest-first.
    dirs_to_check.sort_by(|a, b| b.components().count().cmp(&a.components().count()));
    for dir in dirs_to_check {
        if let Ok(mut rd) = fs::read_dir(&dir)
            && rd.next().is_none()
        {
            let _ = fs::remove_dir(&dir);
        }
    }
    Ok(removed)
}

// =============================================================================
// Per-File `.udoc` Cache with Exact Transitive Dependency Verification
// =============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UdocCacheEntryMeta {
    pub format_version: u32,
    pub udoc_format_version: u16,
    pub binary_format_version: u32,
    /// Every transitive prefab/model GUID requested while flattening this document:
    /// `(guid_hex, Option<dep_content_hash>)`. `None` records that the GUID was missing.
    pub deps: Vec<(String, Option<String>)>,
    pub produced_udoc: bool,
    /// BLAKE3 digest of `{key}.udoc` when `produced_udoc` is `true`, verified on cache hit so a
    /// crash between updating `.udoc` and `.meta.json` can never serve a torn pair.
    pub udoc_hash: Option<String>,
    pub prefab_root_id: i64,
    pub prefab_root_name: Option<String>,
}

pub struct UdocCacheHit {
    pub meta: UdocCacheEntryMeta,
}

/// Computes the cache key for a single scene or YAML asset `.udoc` bake.
pub fn udoc_cache_key(kind: &str, unity_path: &str, source_hash: &str) -> String {
    let mut h = blake3::Hasher::new();
    h.update(&UDOC_CACHE_FORMAT_VERSION.to_le_bytes());
    h.update(&unbound_bundle::udoc::UDOC_FORMAT_VERSION.to_le_bytes());
    h.update(&unbound_scene::BINARY_FORMAT_VERSION.to_le_bytes());
    h.update(kind.as_bytes());
    h.update(b"\0");
    h.update(unity_path.as_bytes());
    h.update(b"\0");
    h.update(source_hash.as_bytes());
    h.finalize().to_hex().to_string()
}

/// Looks up a cached `.udoc` entry and validates all recorded transitive GUID dependencies against
/// `current_guid_hashes`.
pub fn load_udoc_cache_hit(
    cache_dir: &Path,
    key: &str,
    current_guid_hashes: &HashMap<Guid, String>,
) -> Option<UdocCacheHit> {
    let meta_path = cache_dir.join(format!("{key}.meta.json"));
    let meta_bytes = fs::read(&meta_path).ok()?;
    let meta: UdocCacheEntryMeta = serde_json::from_slice(&meta_bytes).ok()?;
    if meta.format_version != UDOC_CACHE_FORMAT_VERSION
        || meta.udoc_format_version != unbound_bundle::udoc::UDOC_FORMAT_VERSION
        || meta.binary_format_version != unbound_scene::BINARY_FORMAT_VERSION
    {
        return None;
    }
    for (guid_str, recorded_hash) in &meta.deps {
        let guid = Guid::parse(guid_str)?;
        let current = current_guid_hashes.get(&guid).map(String::as_str);
        if recorded_hash.as_deref() != current {
            return None;
        }
    }
    if meta.produced_udoc {
        let expected_hash = meta.udoc_hash.as_deref()?;
        let udoc_path = cache_dir.join(format!("{key}.udoc"));
        let mut f = File::open(&udoc_path).ok()?;
        let mut header = [0u8; 8];
        f.read_exact(&mut header).ok()?;
        if !unbound_bundle::udoc::is_udoc(&header) {
            return None;
        }
        if hash_file_blake3(&udoc_path).ok().as_deref() != Some(expected_hash) {
            return None;
        }
        Some(UdocCacheHit { meta })
    } else {
        Some(UdocCacheHit { meta })
    }
}

/// Atomically stores a `.udoc` cache entry (metadata + optional `.udoc` payload).
pub fn store_udoc_cache_entry(
    cache_dir: &Path,
    key: &str,
    meta: &UdocCacheEntryMeta,
    udoc_bytes: Option<&[u8]>,
) -> Result<()> {
    fs::create_dir_all(cache_dir)?;
    let meta_path = cache_dir.join(format!("{key}.meta.json"));
    // Remove any stale metadata first so an interrupted write between `.udoc` and `.meta.json`
    // can never leave an older `.meta.json` paired with newer `.udoc` bytes.
    let _ = fs::remove_file(&meta_path);
    let mut stored_meta = meta.clone();
    if let Some(bytes) = udoc_bytes {
        stored_meta.udoc_hash = Some(hash_bytes_blake3(bytes));
        atomic_write_bytes(&cache_dir.join(format!("{key}.udoc")), bytes)?;
    } else {
        stored_meta.udoc_hash = None;
    }
    atomic_write_bytes(&meta_path, &serde_json::to_vec(&stored_meta)?)?;
    Ok(())
}

// =============================================================================
// Incremental Direct-Mode APK Zip Packager (raw_copy_file for Unchanged Entries)
// =============================================================================

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CachedZipEntry {
    pub hash: String,
    pub stored: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CachedZipManifest {
    pub format_version: u32,
    #[serde(default)]
    pub archive_hash: String,
    pub entries: BTreeMap<String, CachedZipEntry>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ApkPackStats {
    pub raw_copied: usize,
    pub recompressed: usize,
}

#[derive(Debug)]
struct RawCopyError(String);

impl std::fmt::Display for RawCopyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "raw_copy_file failed for {}", self.0)
    }
}

impl std::error::Error for RawCopyError {}

/// Packages `unaligned_apk` incrementally by raw-copying already-deflated entries from
/// `prev_unaligned_apk` whenever an entry's content hash and compression mode match
/// `prev_manifest_path`. Unchanged entries incur zero zlib re-compression while producing exact,
/// deterministic APK entries matching a clean build. If `prev_unaligned_apk` is corrupted
/// mid-stream, aborts the temporary zip cleanly and retries from scratch without `prev_zip`.
pub fn package_apk_incremental(
    base_apk: &Path,
    dex_dir: &Path,
    lib_stage: &Path,
    assets_stage: &Path,
    out_apk: &Path,
    prev_unaligned_apk: &Path,
    prev_manifest_path: &Path,
    known_stage_hashes: &BTreeMap<String, FileRecord>,
) -> Result<ApkPackStats> {
    let prev_manifest: CachedZipManifest = fs::read(prev_manifest_path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .filter(|m: &CachedZipManifest| m.format_version == APK_PACK_CACHE_FORMAT_VERSION)
        .unwrap_or_default();

    if let Some(parent) = out_apk.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp_out = out_apk.with_file_name(format!(
        ".unaligned.{}.{}.tmp",
        std::process::id(),
        TMP_COUNTER.fetch_add(1, Ordering::Relaxed)
    ));

    let try_pack = |use_prev: bool| -> Result<(ApkPackStats, BTreeMap<String, CachedZipEntry>)> {
        let mut prev_zip = if use_prev
            && !prev_manifest.entries.is_empty()
            && !prev_manifest.archive_hash.is_empty()
            && prev_unaligned_apk.is_file()
            && hash_file_blake3(prev_unaligned_apk).ok().as_deref()
                == Some(prev_manifest.archive_hash.as_str())
        {
            File::open(prev_unaligned_apk)
                .ok()
                .and_then(|f| ZipArchive::new(f).ok())
        } else {
            None
        };
        let mut new_entries: BTreeMap<String, CachedZipEntry> = BTreeMap::new();
        let mut stats = ApkPackStats::default();

        let base_file = File::open(base_apk)?;
        let mut base_zip = ZipArchive::new(base_file)?;
        let out_file = File::create(&tmp_out)?;
        let mut writer = ZipWriter::new(out_file);

        // 1. Copy compiled resources.arsc and binary AndroidManifest.xml from aapt2 link output.
        for i in 0..base_zip.len() {
            let mut entry = base_zip.by_index(i)?;
            let name = entry.name()?.into_owned();
            let method = if name == "resources.arsc" {
                CompressionMethod::Stored
            } else {
                entry.compression()
            };
            let stored = method == CompressionMethod::Stored;
            let mut buf = Vec::new();
            entry.read_to_end(&mut buf)?;
            let hash = hash_bytes_blake3(&buf);
            let options = SimpleFileOptions::default().compression_method(method);
            writer.start_file(&name, options)?;
            writer.write_all(&buf)?;
            new_entries.insert(name, CachedZipEntry { hash, stored });
            stats.recompressed += 1;
        }

        let deflated = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        let stored_opts =
            SimpleFileOptions::default().compression_method(CompressionMethod::Stored);

        // Collect all files to pack in deterministic sorted order.
        let mut file_entries: Vec<(String, PathBuf, bool, Option<String>)> = Vec::new();

        // 2. classes*.dex
        let mut dex_files: Vec<PathBuf> = fs::read_dir(dex_dir)?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("dex"))
            .collect();
        dex_files.sort();
        for dex in dex_files {
            if let Some(name) = dex.file_name().and_then(|n| n.to_str()) {
                file_entries.push((name.to_string(), dex, false, None));
            }
        }

        // 3. lib/<abi>/*.so
        let mut lib_files: Vec<(String, PathBuf, Option<String>)> = Vec::new();
        for entry in WalkDir::new(lib_stage).into_iter().filter_map(|e| e.ok()) {
            if entry.file_type().is_file() {
                let rel = entry.path().strip_prefix(lib_stage)?;
                let rel_slash = rel.to_string_lossy().replace('\\', "/");
                let zip_path = format!("lib/{rel_slash}");
                let known = known_stage_hashes.get(&zip_path).map(|r| r.hash.clone());
                lib_files.push((zip_path, entry.path().to_path_buf(), known));
            }
        }
        lib_files.sort_by(|a, b| a.0.cmp(&b.0));
        for (zp, p, h) in lib_files {
            file_entries.push((zp, p, false, h));
        }

        // 4. assets/** (`.ushader` stored uncompressed for direct AAssetManager mmap).
        let mut asset_files: Vec<(String, PathBuf, bool, Option<String>)> = Vec::new();
        for entry in WalkDir::new(assets_stage)
            .into_iter()
            .filter_map(|e| e.ok())
        {
            if entry.file_type().is_file() {
                let rel = entry.path().strip_prefix(assets_stage)?;
                let rel_slash = rel.to_string_lossy().replace('\\', "/");
                let zip_path = format!("assets/{rel_slash}");
                let is_stored = zip_path.ends_with(".ushader");
                let known = known_stage_hashes.get(&zip_path).map(|r| r.hash.clone());
                asset_files.push((zip_path, entry.path().to_path_buf(), is_stored, known));
            }
        }
        asset_files.sort_by(|a, b| a.0.cmp(&b.0));
        file_entries.extend(asset_files);

        for (zip_path, src_path, is_stored, known_hash) in file_entries {
            let hash = match known_hash {
                Some(h) => h,
                None => hash_file_blake3(&src_path)?,
            };
            let desired = CachedZipEntry {
                hash,
                stored: is_stored,
            };
            let mut copied_raw = false;
            if prev_manifest.entries.get(&zip_path) == Some(&desired)
                && let Some(ref mut pz) = prev_zip
            {
                let prev_entry = pz
                    .by_name(&zip_path)
                    .map_err(|_| anyhow::Error::new(RawCopyError(zip_path.clone())))?;
                let prev_stored = prev_entry.compression() == CompressionMethod::Stored;
                if prev_stored == is_stored {
                    writer
                        .raw_copy_file(prev_entry)
                        .map_err(|_| anyhow::Error::new(RawCopyError(zip_path.clone())))?;
                    copied_raw = true;
                    stats.raw_copied += 1;
                }
            }
            if !copied_raw {
                let opts = if is_stored { stored_opts } else { deflated };
                writer.start_file(&zip_path, opts)?;
                let bytes = fs::read(&src_path)?;
                writer.write_all(&bytes)?;
                stats.recompressed += 1;
            }
            new_entries.insert(zip_path, desired);
        }

        writer.finish()?;
        Ok((stats, new_entries))
    };

    let (stats, new_entries) = match try_pack(true) {
        Ok(res) => res,
        Err(err) if err.is::<RawCopyError>() => {
            let _ = fs::remove_file(&tmp_out);
            match try_pack(false) {
                Ok(res) => res,
                Err(retry_err) => {
                    let _ = fs::remove_file(&tmp_out);
                    return Err(retry_err);
                }
            }
        }
        Err(err) => {
            let _ = fs::remove_file(&tmp_out);
            return Err(err);
        }
    };

    fs::rename(&tmp_out, out_apk).with_context(|| {
        let _ = fs::remove_file(&tmp_out);
        format!("renaming {} -> {}", tmp_out.display(), out_apk.display())
    })?;

    // Persist unaligned APK & manifest for the next incremental build.
    if out_apk != prev_unaligned_apk {
        atomic_copy_file(out_apk, prev_unaligned_apk)?;
    }
    let archive_hash = hash_file_blake3(prev_unaligned_apk)?;
    let manifest = CachedZipManifest {
        format_version: APK_PACK_CACHE_FORMAT_VERSION,
        archive_hash,
        entries: new_entries,
    };
    atomic_write_bytes(prev_manifest_path, &serde_json::to_vec(&manifest)?)?;
    Ok(stats)
}

// =============================================================================
// Signed Artifact No-Op Cache (Direct APK & Gradle APK/AAB)
// =============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CachedArtifactStamp {
    pub format_version: u32,
    pub input_hash: String,
    pub output_hash: String,
}

/// Checks if a cached signed artifact matches `input_hash` and is intact on disk. If so, ensures
/// `out_path` contains the exact same bytes (skipping copy if `out_path` already matches!) and
/// returns `Ok(true)`.
pub fn try_reuse_cached_artifact(
    format_version: u32,
    stamp_path: &Path,
    cached_artifact_path: &Path,
    input_hash: &str,
    out_path: &Path,
) -> Result<bool> {
    let Ok(bytes) = fs::read(stamp_path) else {
        return Ok(false);
    };
    let Ok(stamp) = serde_json::from_slice::<CachedArtifactStamp>(&bytes) else {
        return Ok(false);
    };
    if stamp.format_version != format_version || stamp.input_hash != input_hash {
        return Ok(false);
    }
    if !cached_artifact_path.is_file() {
        return Ok(false);
    }
    if hash_file_blake3(cached_artifact_path).ok().as_deref() != Some(stamp.output_hash.as_str()) {
        return Ok(false);
    }
    if out_path.is_file()
        && hash_file_blake3(out_path).ok().as_deref() == Some(stamp.output_hash.as_str())
    {
        return Ok(true);
    }
    atomic_copy_file(cached_artifact_path, out_path)?;
    Ok(true)
}

/// Persists a freshly built & verified artifact into the cache along with its input/output hashes.
pub fn store_cached_artifact(
    format_version: u32,
    stamp_path: &Path,
    cached_artifact_path: &Path,
    input_hash: &str,
    built_artifact_path: &Path,
) -> Result<()> {
    let output_hash = hash_file_blake3(built_artifact_path)?;
    if built_artifact_path != cached_artifact_path {
        atomic_copy_file(built_artifact_path, cached_artifact_path)?;
    }
    let stamp = CachedArtifactStamp {
        format_version,
        input_hash: input_hash.to_string(),
        output_hash,
    };
    atomic_write_bytes(stamp_path, &serde_json::to_vec(&stamp)?)?;
    Ok(())
}

/// Hashes all source/project files under `workspace_root/managed/` (excluding `bin/`, `obj/`, and
/// test projects) and embedded profile tables under `workspace_root/data/profiles/` together with
/// `rid`, `uses_coreclr`, `enable_r2r`, `dotnet_version`, and stub-generation environment overrides
/// so `publish_android_managed_runtime` can safely skip `dotnet publish` on repeated builds.
pub fn compute_android_managed_runtime_fingerprint(
    workspace_root: &Path,
    rid: &str,
    uses_coreclr: bool,
    enable_r2r: bool,
    dotnet_version: &str,
) -> Result<String> {
    let managed_root = workspace_root.join("managed");
    let mut files: Vec<(String, PathBuf)> = Vec::new();
    if managed_root.is_dir() {
        let mut iter = WalkDir::new(&managed_root).into_iter();
        while let Some(Ok(entry)) = iter.next() {
            let p = entry.path();
            if entry.file_type().is_dir() {
                if let Some(name) = p.file_name().and_then(|n| n.to_str())
                    && (name == "bin"
                        || name == "obj"
                        || name.starts_with('.')
                        || name.ends_with(".Tests"))
                {
                    iter.skip_current_dir();
                }
                continue;
            }
            if !entry.file_type().is_file() {
                continue;
            }
            let ext = p
                .extension()
                .and_then(|e| e.to_str())
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_default();
            if matches!(
                ext.as_str(),
                "cs" | "csproj" | "props" | "targets" | "xml" | "json" | "resx" | "snk" | "config"
            ) {
                let rel = p
                    .strip_prefix(&managed_root)
                    .unwrap_or(p)
                    .to_string_lossy()
                    .replace('\\', "/");
                files.push((format!("managed/{rel}"), p.to_path_buf()));
            }
        }
    }
    // `managed/UnityEngine/UnityEngine.csproj` embeds `data/profiles/*` as EmbeddedResources.
    let profiles_root = workspace_root.join("data/profiles");
    if profiles_root.is_dir() {
        for entry in WalkDir::new(&profiles_root)
            .into_iter()
            .filter_map(|e| e.ok())
        {
            if !entry.file_type().is_file() {
                continue;
            }
            let p = entry.path();
            let rel = p
                .strip_prefix(&profiles_root)
                .unwrap_or(p)
                .to_string_lossy()
                .replace('\\', "/");
            files.push((format!("data/profiles/{rel}"), p.to_path_buf()));
        }
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));

    let hashed: Vec<Result<(String, String)>> = files
        .into_par_iter()
        .map(|(rel, p)| Ok((rel, hash_file_blake3(&p)?)))
        .collect();

    let mut hasher = blake3::Hasher::new();
    hasher.update(b"unbound-android-managed-runtime-v");
    hasher.update(&ANDROID_MANAGED_RUNTIME_CACHE_VERSION.to_le_bytes());
    hasher.update(rid.as_bytes());
    hasher.update(&[u8::from(uses_coreclr), u8::from(enable_r2r)]);
    hasher.update(dotnet_version.as_bytes());
    hasher.update(b"\0");
    for env_key in ["UnboundStubFamily", "UNBOUND_UNITY"] {
        hasher.update(env_key.as_bytes());
        hasher.update(b"=");
        if let Some(val) = std::env::var_os(env_key) {
            hasher.update(val.to_string_lossy().as_bytes());
        }
        hasher.update(b"\0");
    }
    for item in hashed {
        let (rel, fh) = item?;
        hasher.update(&(rel.len() as u64).to_le_bytes());
        hasher.update(rel.as_bytes());
        hasher.update(b"\0");
        hasher.update(fh.as_bytes());
        hasher.update(b"\n");
    }
    Ok(hasher.finalize().to_hex().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_test_dir(tag: &str) -> PathBuf {
        let id = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "unbound_android_inc_{tag}_{}_{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn surgical_sync_preserves_mtimes_resolves_overlays_and_prunes_stale() {
        let root = temp_test_dir("surgical");
        let preserve = vec![".gradle".to_string(), "app/build".to_string()];

        // 1. Initial sync with overlay resolution in memory.
        let mut sync1 = SurgicalSync::open(&root, ".manifest.json").unwrap();
        sync1.add_bytes("a.txt", b"alpha".to_vec()).unwrap();
        sync1.add_bytes("sub/b.txt", b"beta".to_vec()).unwrap();
        sync1.add_bytes("sub/c.txt", b"gamma".to_vec()).unwrap();
        sync1.add_bytes("overlay.txt", b"base".to_vec()).unwrap();
        sync1
            .add_bytes("overlay.txt", b"override".to_vec())
            .unwrap();
        let (stats1, _) = sync1.commit(&preserve).unwrap();
        assert_eq!(stats1.written, 4);
        assert_eq!(stats1.unchanged, 0);
        assert_eq!(stats1.removed, 0);
        assert_eq!(
            fs::read_to_string(root.join("overlay.txt")).unwrap(),
            "override"
        );

        let mtime_a = mtime_nanos(&fs::metadata(root.join("a.txt")).unwrap());
        let mtime_c = mtime_nanos(&fs::metadata(root.join("sub/c.txt")).unwrap());
        let mtime_overlay = mtime_nanos(&fs::metadata(root.join("overlay.txt")).unwrap());

        // Create preserved Gradle dirs and an untracked stray file.
        fs::create_dir_all(root.join(".gradle")).unwrap();
        fs::write(root.join(".gradle/cache.bin"), b"gradle-cache").unwrap();
        fs::create_dir_all(root.join("app/build/outputs")).unwrap();
        fs::write(root.join("app/build/outputs/out.apk"), b"prev-apk").unwrap();
        fs::create_dir_all(root.join("stray")).unwrap();
        fs::write(root.join("stray/junk.txt"), b"junk").unwrap();

        // 2. No-op sync: zero writes, mtimes preserved, stray file pruned, preserved dirs kept.
        let mut sync2 = SurgicalSync::open(&root, ".manifest.json").unwrap();
        sync2.add_bytes("a.txt", b"alpha".to_vec()).unwrap();
        sync2.add_bytes("sub/b.txt", b"beta".to_vec()).unwrap();
        sync2.add_bytes("sub/c.txt", b"gamma".to_vec()).unwrap();
        sync2.add_bytes("overlay.txt", b"base".to_vec()).unwrap();
        sync2
            .add_bytes("overlay.txt", b"override".to_vec())
            .unwrap();
        let (stats2, _) = sync2.commit(&preserve).unwrap();
        assert_eq!(stats2.written, 0);
        assert_eq!(stats2.unchanged, 4);
        assert_eq!(stats2.removed, 1); // stray/junk.txt
        assert!(!root.join("stray/junk.txt").exists());
        assert!(!root.join("stray").exists());
        assert!(root.join(".gradle/cache.bin").is_file());
        assert!(root.join("app/build/outputs/out.apk").is_file());
        assert_eq!(
            mtime_nanos(&fs::metadata(root.join("a.txt")).unwrap()),
            mtime_a
        );
        assert_eq!(
            mtime_nanos(&fs::metadata(root.join("overlay.txt")).unwrap()),
            mtime_overlay
        );

        // 3. Edit 1 file and remove 1 file: only edited file rewritten, removed file pruned.
        let mut sync3 = SurgicalSync::open(&root, ".manifest.json").unwrap();
        sync3.add_bytes("a.txt", b"alpha".to_vec()).unwrap();
        sync3.add_bytes("sub/b.txt", b"beta-v2".to_vec()).unwrap();
        sync3
            .add_bytes("overlay.txt", b"override".to_vec())
            .unwrap();
        let (stats3, _) = sync3.commit(&preserve).unwrap();
        assert_eq!(stats3.written, 1);
        assert_eq!(stats3.unchanged, 2);
        assert_eq!(stats3.removed, 1); // sub/c.txt
        assert_eq!(
            fs::read_to_string(root.join("sub/b.txt")).unwrap(),
            "beta-v2"
        );
        assert!(!root.join("sub/c.txt").exists());
        assert_eq!(
            mtime_nanos(&fs::metadata(root.join("a.txt")).unwrap()),
            mtime_a
        );
        assert_eq!(
            mtime_nanos(&fs::metadata(root.join("overlay.txt")).unwrap()),
            mtime_overlay
        );
        assert_ne!(mtime_c, 0);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn ensure_stage_format_wipes_on_clean_and_version_mismatch() {
        let root = temp_test_dir("stage_fmt");
        let stage = root.join("android-build");
        assert!(ensure_stage_format(&stage, false).unwrap());
        fs::write(stage.join("keep.txt"), b"ok").unwrap();
        assert!(!ensure_stage_format(&stage, false).unwrap());
        assert!(stage.join("keep.txt").is_file());

        // Format mismatch must wipe cleanly.
        fs::write(stage.join("stage-format.txt"), b"v0\n").unwrap();
        assert!(ensure_stage_format(&stage, false).unwrap());
        assert!(!stage.join("keep.txt").exists());

        // Explicit --clean must wipe cleanly.
        fs::write(stage.join("keep.txt"), b"ok").unwrap();
        assert!(ensure_stage_format(&stage, true).unwrap());
        assert!(!stage.join("keep.txt").exists());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn package_apk_incremental_raw_copies_unchanged_and_matches_clean_apk() {
        let root = temp_test_dir("apk_zip");
        let base_apk = root.join("base.apk");
        {
            let f = File::create(&base_apk).unwrap();
            let mut z = ZipWriter::new(f);
            z.start_file(
                "resources.arsc",
                SimpleFileOptions::default().compression_method(CompressionMethod::Stored),
            )
            .unwrap();
            z.write_all(b"ARSC-BYTES").unwrap();
            z.start_file(
                "AndroidManifest.xml",
                SimpleFileOptions::default().compression_method(CompressionMethod::Deflated),
            )
            .unwrap();
            z.write_all(b"MANIFEST-BYTES").unwrap();
            z.finish().unwrap();
        }
        let dex_dir = root.join("dex");
        let lib_stage = root.join("lib");
        let assets_stage = root.join("assets");
        fs::create_dir_all(&dex_dir).unwrap();
        fs::create_dir_all(lib_stage.join("arm64-v8a")).unwrap();
        fs::create_dir_all(assets_stage.join("unbound")).unwrap();
        fs::write(dex_dir.join("classes.dex"), b"DEX-PAYLOAD").unwrap();
        fs::write(lib_stage.join("arm64-v8a/libunbound.so"), b"ELF-PAYLOAD").unwrap();
        fs::write(assets_stage.join("unbound/a.txt"), b"asset-a").unwrap();
        fs::write(assets_stage.join("unbound/b.txt"), b"asset-b").unwrap();
        fs::write(assets_stage.join("unbound/shaders.ushader"), b"USHADER-LZ4").unwrap();

        let prev_apk = root.join("cache/last-unaligned.apk");
        let prev_manifest = root.join("cache/last-entries.json");
        let out1 = root.join("out1.apk");
        let s1 = package_apk_incremental(
            &base_apk,
            &dex_dir,
            &lib_stage,
            &assets_stage,
            &out1,
            &prev_apk,
            &prev_manifest,
            &BTreeMap::new(),
        )
        .unwrap();
        assert_eq!(s1.raw_copied, 0);
        assert!(s1.recompressed >= 7);

        // Edit b.txt, delete a.txt, add c.txt.
        fs::write(assets_stage.join("unbound/b.txt"), b"asset-b-modified").unwrap();
        fs::remove_file(assets_stage.join("unbound/a.txt")).unwrap();
        fs::write(assets_stage.join("unbound/c.txt"), b"asset-c-new").unwrap();

        let out2 = root.join("out2.apk");
        let s2 = package_apk_incremental(
            &base_apk,
            &dex_dir,
            &lib_stage,
            &assets_stage,
            &out2,
            &prev_apk,
            &prev_manifest,
            &BTreeMap::new(),
        )
        .unwrap();
        // classes.dex + libunbound.so + shaders.ushader must all be raw-copied!
        assert_eq!(s2.raw_copied, 3);

        // Compare incremental APK entry-for-entry against a completely clean pack.
        let clean_out = root.join("clean.apk");
        let clean_prev = root.join("clean-cache/last.apk");
        let clean_man = root.join("clean-cache/last.json");
        package_apk_incremental(
            &base_apk,
            &dex_dir,
            &lib_stage,
            &assets_stage,
            &clean_out,
            &clean_prev,
            &clean_man,
            &BTreeMap::new(),
        )
        .unwrap();

        let read_zip_entries = |p: &Path| -> BTreeMap<String, (CompressionMethod, Vec<u8>)> {
            let mut z = ZipArchive::new(File::open(p).unwrap()).unwrap();
            let mut out = BTreeMap::new();
            for i in 0..z.len() {
                let mut e = z.by_index(i).unwrap();
                let name = e.name().unwrap().into_owned();
                let method = e.compression();
                let mut data = Vec::new();
                e.read_to_end(&mut data).unwrap();
                out.insert(name, (method, data));
            }
            out
        };

        let inc_entries = read_zip_entries(&out2);
        let clean_entries = read_zip_entries(&clean_out);
        assert_eq!(inc_entries, clean_entries);
        assert!(!inc_entries.contains_key("assets/unbound/a.txt"));
        assert_eq!(
            inc_entries["assets/unbound/b.txt"].1,
            b"asset-b-modified".to_vec()
        );
        assert_eq!(
            inc_entries["assets/unbound/shaders.ushader"].0,
            CompressionMethod::Stored
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn cached_artifact_reuse_checks_input_and_output_integrity() {
        let root = temp_test_dir("artifact_reuse");
        let stamp = root.join("stamp.json");
        let cached = root.join("cached.apk");
        let out = root.join("out.apk");
        fs::write(&out, b"signed-apk-v1").unwrap();

        store_cached_artifact(1, &stamp, &cached, "hash-a", &out).unwrap();
        assert!(try_reuse_cached_artifact(1, &stamp, &cached, "hash-a", &out).unwrap());

        // Removing output restores it from cache.
        fs::remove_file(&out).unwrap();
        assert!(try_reuse_cached_artifact(1, &stamp, &cached, "hash-a", &out).unwrap());
        assert_eq!(fs::read(&out).unwrap(), b"signed-apk-v1");

        // Changing input hash misses cache.
        assert!(!try_reuse_cached_artifact(1, &stamp, &cached, "hash-b", &out).unwrap());

        // Format version mismatch misses cache.
        assert!(!try_reuse_cached_artifact(2, &stamp, &cached, "hash-a", &out).unwrap());

        // Corrupting cached file misses cache.
        fs::write(&cached, b"corrupted").unwrap();
        assert!(!try_reuse_cached_artifact(1, &stamp, &cached, "hash-a", &out).unwrap());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn surgical_sync_handles_file_to_dir_and_dir_to_file_transitions() {
        let root = temp_test_dir("file_dir_transition");

        // 1. Start with a regular file at `assets/node`.
        let mut sync1 = SurgicalSync::open(&root, ".manifest.json").unwrap();
        sync1
            .add_bytes("assets/node", b"plain-file".to_vec())
            .unwrap();
        let (s1, _) = sync1.commit(&[]).unwrap();
        assert_eq!(s1.written, 1);
        assert!(root.join("assets/node").is_file());

        // 2. Replace `assets/node` with a directory containing `assets/node/child.txt`.
        let mut sync2 = SurgicalSync::open(&root, ".manifest.json").unwrap();
        sync2
            .add_bytes("assets/node/child.txt", b"nested-file".to_vec())
            .unwrap();
        let (s2, _) = sync2.commit(&[]).unwrap();
        assert_eq!(s2.written, 1);
        assert!(root.join("assets/node").is_dir());
        assert_eq!(
            fs::read_to_string(root.join("assets/node/child.txt")).unwrap(),
            "nested-file"
        );

        // Also leave an untracked file inside `assets/node/` to verify directory -> file clears
        // non-empty directories as well as tracked children.
        fs::write(root.join("assets/node/untracked.txt"), b"stray").unwrap();

        // 3. Replace directory `assets/node/` back with a regular file `assets/node`.
        let mut sync3 = SurgicalSync::open(&root, ".manifest.json").unwrap();
        sync3
            .add_bytes("assets/node", b"back-to-file".to_vec())
            .unwrap();
        let (s3, _) = sync3.commit(&[]).unwrap();
        assert_eq!(s3.written, 1);
        assert!(root.join("assets/node").is_file());
        assert_eq!(
            fs::read_to_string(root.join("assets/node")).unwrap(),
            "back-to-file"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn package_apk_incremental_recovers_cleanly_from_corrupt_prev_apk() {
        let root = temp_test_dir("apk_corrupt_prev");
        let base_apk = root.join("base.apk");
        {
            let f = File::create(&base_apk).unwrap();
            let mut z = ZipWriter::new(f);
            z.start_file(
                "resources.arsc",
                SimpleFileOptions::default().compression_method(CompressionMethod::Stored),
            )
            .unwrap();
            z.write_all(b"ARSC").unwrap();
            z.finish().unwrap();
        }
        let dex_dir = root.join("dex");
        let lib_stage = root.join("lib");
        let assets_stage = root.join("assets");
        fs::create_dir_all(&dex_dir).unwrap();
        fs::create_dir_all(lib_stage.join("arm64-v8a")).unwrap();
        fs::create_dir_all(assets_stage.join("unbound")).unwrap();
        fs::write(dex_dir.join("classes.dex"), b"DEX").unwrap();
        fs::write(
            lib_stage.join("arm64-v8a/libunbound.so"),
            vec![0x55u8; 4096],
        )
        .unwrap();
        fs::write(assets_stage.join("unbound/data.bin"), vec![0xAAu8; 4096]).unwrap();

        let prev_apk = root.join("cache/last-unaligned.apk");
        let prev_manifest = root.join("cache/last-entries.json");
        let out1 = root.join("out1.apk");
        package_apk_incremental(
            &base_apk,
            &dex_dir,
            &lib_stage,
            &assets_stage,
            &out1,
            &prev_apk,
            &prev_manifest,
            &BTreeMap::new(),
        )
        .unwrap();

        // Case 1: Corrupt cached previous APK bytes without updating prev_manifest.archive_hash;
        // upfront archive_hash verification must reject prev_apk and repack cleanly.
        let mut corrupt_bytes = fs::read(&prev_apk).unwrap();
        for b in corrupt_bytes.iter_mut().take(128) {
            *b ^= 0xFF;
        }
        fs::write(&prev_apk, &corrupt_bytes).unwrap();

        let out2 = root.join("out2.apk");
        let stats = package_apk_incremental(
            &base_apk,
            &dex_dir,
            &lib_stage,
            &assets_stage,
            &out2,
            &prev_apk,
            &prev_manifest,
            &BTreeMap::new(),
        )
        .unwrap();
        assert_eq!(stats.raw_copied, 0);

        // Verify the recovered APK is a completely valid zip with exact entry payloads.
        let mut z = ZipArchive::new(File::open(&out2).unwrap()).unwrap();
        let mut got = Vec::new();
        z.by_name("assets/unbound/data.bin")
            .unwrap()
            .read_to_end(&mut got)
            .unwrap();
        assert_eq!(got, vec![0xAAu8; 4096]);

        // Case 2: Corrupt the local header of a mid-archive entry (`lib/arm64-v8a/libunbound.so`)
        // while keeping the central directory intact AND updating `prev_manifest.archive_hash` to
        // match the corrupted bytes. This forces `archive_hash` and `ZipArchive::new` to pass,
        // `classes.dex` to raw-copy, and `lib/arm64-v8a/libunbound.so` to trigger `RawCopyError`,
        // exercising the partial-output cleanup and `try_pack(false)` retry path.
        let lib_header_offset = {
            let mut prev_z = ZipArchive::new(File::open(&prev_apk).unwrap()).unwrap();
            let entry = prev_z.by_name("lib/arm64-v8a/libunbound.so").unwrap();
            entry.header_start() as usize
        };
        let mut corrupt_mid = fs::read(&prev_apk).unwrap();
        for b in &mut corrupt_mid[lib_header_offset..lib_header_offset + 16] {
            *b ^= 0xFF;
        }
        fs::write(&prev_apk, &corrupt_mid).unwrap();
        // Confirm ZipArchive::new still opens the archive (central directory intact).
        assert!(ZipArchive::new(File::open(&prev_apk).unwrap()).is_ok());
        // Update prev_manifest.archive_hash so upfront hash validation passes.
        let mut manifest_json: CachedZipManifest =
            serde_json::from_slice(&fs::read(&prev_manifest).unwrap()).unwrap();
        manifest_json.archive_hash = hash_file_blake3(&prev_apk).unwrap();
        fs::write(
            &prev_manifest,
            serde_json::to_vec_pretty(&manifest_json).unwrap(),
        )
        .unwrap();

        let out3 = root.join("out3.apk");
        let stats3 = package_apk_incremental(
            &base_apk,
            &dex_dir,
            &lib_stage,
            &assets_stage,
            &out3,
            &prev_apk,
            &prev_manifest,
            &BTreeMap::new(),
        )
        .unwrap();
        // Partial try_pack(true) raw-copied `classes.dex` before hitting RawCopyError and retrying
        // cleanly with try_pack(false), so the returned stats must report zero raw copies.
        assert_eq!(stats3.raw_copied, 0);
        let mut z3 = ZipArchive::new(File::open(&out3).unwrap()).unwrap();
        let mut got_lib = Vec::new();
        z3.by_name("lib/arm64-v8a/libunbound.so")
            .unwrap()
            .read_to_end(&mut got_lib)
            .unwrap();
        assert_eq!(got_lib, vec![0x55u8; 4096]);
        let mut got_data = Vec::new();
        z3.by_name("assets/unbound/data.bin")
            .unwrap()
            .read_to_end(&mut got_data)
            .unwrap();
        assert_eq!(got_data, vec![0xAAu8; 4096]);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn managed_runtime_fingerprint_invalidates_on_data_profiles_edit() {
        let root = temp_test_dir("rt_profiles");
        fs::create_dir_all(root.join("managed/UnityEngine")).unwrap();
        fs::create_dir_all(root.join("data/profiles")).unwrap();
        fs::write(root.join("managed/UnityEngine/Core.cs"), b"class Core {}").unwrap();
        fs::write(
            root.join("data/profiles/class-ids-unity-6000.0.jsonl"),
            b"{\"id\":1}\n",
        )
        .unwrap();

        let fp1 =
            compute_android_managed_runtime_fingerprint(&root, "android-arm64", true, true, "10.0")
                .unwrap();

        fs::write(
            root.join("data/profiles/class-ids-unity-6000.0.jsonl"),
            b"{\"id\":1}\n{\"id\":2}\n",
        )
        .unwrap();
        let fp2 =
            compute_android_managed_runtime_fingerprint(&root, "android-arm64", true, true, "10.0")
                .unwrap();
        assert_ne!(
            fp1, fp2,
            "editing embedded data/profiles/* must invalidate managed runtime fingerprint"
        );

        let _ = fs::remove_dir_all(&root);
    }
}
