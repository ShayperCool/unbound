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

#[allow(unused_imports)]
pub use crate::incremental::CachedArtifactStamp;
pub use crate::incremental::{
    atomic_copy_file, blake3_file_hex as hash_file_blake3, blake3_hex as hash_bytes_blake3,
    mtime_nanos_u128 as mtime_nanos, prune_other_entries_in_dir, store_cached_artifact,
    try_reuse_cached_artifact, write_file_atomic as atomic_write_bytes,
};
use crate::incremental::{
    clear_blocking_file_ancestors, count_files_under, hash_tree_entries, is_under_preserved,
    load_versioned_json, normalize_rel_str as normalize_rel_path, prune_empty_dirs_deepest_first,
    save_json_atomic, unique_tmp_suffix,
};
use anyhow::{Context, Result};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::{self, File};
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use unbound_yaml::Guid;
use walkdir::WalkDir;
use zip::write::{PreparedZipFile, SimpleFileOptions, ZipFileBuilder};
use zip::{CompressionMethod, ZipArchive, ZipWriter};

/// Bump whenever the `<project-data>/android-build/` directory layout changes.
pub const ANDROID_STAGE_FORMAT_VERSION: u32 = 1;
/// Bump whenever [`StageManifest`] serialization or semantics change.
pub const STAGE_MANIFEST_VERSION: u32 = 2;
/// Bump whenever `.udoc` cache entry layout or baking logic changes.
pub const UDOC_CACHE_FORMAT_VERSION: u32 = 10;
/// Bump whenever ScriptedImporter cache layout changes.
pub const SCRIPTED_CACHE_FORMAT_VERSION: u32 = 4;
/// Bump whenever Cecil IL rewrite + PE normalization cache layout changes.
pub const IL_REWRITE_CACHE_FORMAT_VERSION: u32 = 2;
/// Bump whenever direct-mode `javac` + `d8` cache layout changes.
pub const DEX_CACHE_FORMAT_VERSION: u32 = 1;
/// Bump whenever direct-mode `aapt2` cache layout changes.
pub const AAPT2_CACHE_FORMAT_VERSION: u32 = 1;
/// Bump whenever resized Android app icon cache layout changes.
pub const ICON_CACHE_FORMAT_VERSION: u32 = 1;
/// Bump whenever direct-mode incremental zip / signed APK cache layout changes.
pub const APK_PACK_CACHE_FORMAT_VERSION: u32 = 7;
/// Bump whenever Gradle no-op output cache layout changes.
pub const GRADLE_OUTPUT_CACHE_FORMAT_VERSION: u32 = 10;
/// Bump whenever `publish_android_managed_runtime` cache layout changes.
pub const ANDROID_MANAGED_RUNTIME_CACHE_VERSION: u32 = 2;
/// Bump whenever AAR extraction cache stamp format changes.
pub const AAR_EXTRACT_CACHE_FORMAT_VERSION: u32 = 1;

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
        let prev = load_versioned_json::<StageManifest>(&manifest_path, |m| {
            m.format_version == STAGE_MANIFEST_VERSION
        })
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

    /// Removes every planned entry equal to `rel_prefix` or nested under `rel_prefix/`.
    /// Returns the number of planned entries removed.
    pub fn remove_prefix(&mut self, rel_prefix: &str) -> usize {
        let Ok(prefix) = normalize_rel_path(rel_prefix) else {
            return 0;
        };
        if prefix.is_empty() {
            return 0;
        }
        let dir_prefix = format!("{prefix}/");
        let before = self.planned.len();
        self.planned
            .retain(|k, _| k != &prefix && !k.starts_with(&dir_prefix));
        before - self.planned.len()
    }

    /// Strips non-allocatable debug and static `SHT_SYMTAB` sections from all planned Android
    /// release `.so` files under `lib/` using a versioned BLAKE3 cache in `cache_dir`.
    /// Returns `(stripped_count, total_bytes_before, total_bytes_after)`.
    pub fn strip_planned_release_elfs(&mut self, cache_dir: &Path) -> Result<(usize, u64, u64)> {
        let so_targets: Vec<(String, PathBuf)> = self
            .planned
            .iter()
            .filter_map(|(rel, src)| {
                if !rel.starts_with("lib/") || !rel.ends_with(".so") {
                    return None;
                }
                match src {
                    PlannedSource::File { path, .. } => Some((rel.clone(), path.clone())),
                    PlannedSource::Bytes { .. } => None,
                }
            })
            .collect();
        if so_targets.is_empty() {
            return Ok((0, 0, 0));
        }

        let results: Vec<(String, Option<crate::elf_strip::StrippedElfFile>)> = so_targets
            .into_par_iter()
            .map(|(rel, path)| {
                let stripped = crate::elf_strip::strip_elf_file_cached(&path, cache_dir);
                (rel, stripped)
            })
            .collect();

        let mut count = 0usize;
        let mut before = 0u64;
        let mut after = 0u64;
        for (rel, stripped) in results {
            if let Some(info) = stripped {
                count += 1;
                before += info.original_bytes;
                after += info.stripped_bytes;
                self.planned.insert(
                    rel,
                    PlannedSource::File {
                        path: info.path,
                        known_hash: None,
                    },
                );
            }
        }
        Ok((count, before, after))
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
        for entry in WalkDir::new(src_dir) {
            let entry = entry
                .with_context(|| format!("traversing source directory {}", src_dir.display()))?;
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
        let entries: Vec<(&str, String)> = self
            .planned
            .iter()
            .filter(|(rel, _)| {
                (prefix.is_empty() || rel.starts_with(prefix)) && exclude_rel != Some(rel.as_str())
            })
            .map(|(rel, src)| {
                let hash = match src {
                    PlannedSource::Bytes { data, known_hash } => known_hash
                        .clone()
                        .unwrap_or_else(|| hash_bytes_blake3(data)),
                    PlannedSource::File { path, known_hash } => known_hash
                        .clone()
                        .unwrap_or_else(|| hash_file_blake3(path).unwrap_or_default()),
                };
                (rel.as_str(), hash)
            })
            .collect();
        hash_tree_entries(
            STAGE_MANIFEST_VERSION,
            entries.iter().map(|(rel, h)| (*rel, h.as_str())),
        )
    }

    /// Commits all planned files to disk, pruning stale/untracked files outside `preserve_rel_dirs`
    /// and returning `(SyncStats, committed_manifest)`.
    ///
    /// The entire desired plan (normalized paths, case/path conflicts, protected-directory
    /// conflicts, and source readability/hashes) is validated BEFORE touching disk so any error
    /// leaves an existing staging tree and manifest completely intact.
    pub fn commit(self, preserve_rel_dirs: &[String]) -> Result<(SyncStats, StageManifest)> {
        // 1. Validate preserve list and desired plan paths BEFORE touching disk.
        let mut preserve_norm: Vec<String> = Vec::with_capacity(preserve_rel_dirs.len());
        for d in preserve_rel_dirs {
            preserve_norm.push(normalize_rel_path(d)?);
        }

        let manifest_lower = self.manifest_rel.to_ascii_lowercase();
        let preserve_lower: Vec<String> = preserve_norm
            .iter()
            .map(|p| p.to_ascii_lowercase())
            .collect();
        let mut seen_lower: HashMap<String, &str> = HashMap::with_capacity(self.planned.len());
        let mut ancestor_dirs_exact: HashMap<String, (&str, &str)> = HashMap::new();
        for rel in self.planned.keys() {
            let lower = rel.to_ascii_lowercase();
            if rel_paths_overlap_lower(&lower, &manifest_lower) {
                anyhow::bail!(
                    "planned sync path '{}' conflicts with manifest path '{}'",
                    rel,
                    self.manifest_rel
                );
            }
            for (preserved, p_lower) in preserve_norm.iter().zip(preserve_lower.iter()) {
                if rel_paths_overlap_lower(&lower, p_lower) {
                    anyhow::bail!(
                        "planned sync file '{}' conflicts with preserved path '{}'",
                        rel,
                        preserved
                    );
                }
            }
            if let Some(other) = seen_lower.insert(lower.clone(), rel.as_str()) {
                anyhow::bail!(
                    "conflicting case-differing planned sync paths: '{other}' and '{rel}'"
                );
            }
            let mut cur_exact = rel.as_str();
            let mut cur_lower = lower.as_str();
            while let Some((parent_exact, _)) = cur_exact.rsplit_once('/') {
                let (parent_lower, _) = cur_lower
                    .rsplit_once('/')
                    .expect("ascii lowercase preserves slash offsets");
                if let Some((prev_exact, prev_child)) = ancestor_dirs_exact.get(parent_lower) {
                    if *prev_exact != parent_exact {
                        anyhow::bail!(
                            "conflicting case-differing directory paths in sync plan: '{}' (from '{}') and '{}' (from '{}')",
                            prev_exact,
                            prev_child,
                            parent_exact,
                            rel
                        );
                    }
                } else {
                    ancestor_dirs_exact
                        .insert(parent_lower.to_string(), (parent_exact, rel.as_str()));
                }
                cur_exact = parent_exact;
                cur_lower = parent_lower;
            }
        }
        for (lower, rel) in &seen_lower {
            if let Some((_, child_rel)) = ancestor_dirs_exact.get(lower) {
                anyhow::bail!(
                    "conflicting file/directory planned sync paths: '{rel}' and '{child_rel}'"
                );
            }
        }

        // 2. Validate every source (existence, regular-file check, readability, content hash) in
        //    parallel and fail cleanly BEFORE any create/delete/write touches `self.root`.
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
                    if !meta.is_file() {
                        anyhow::bail!(
                            "planned sync source {} is not a regular file",
                            path.display()
                        );
                    }
                    let len = meta.len();
                    let hash = match known_hash {
                        Some(h) => {
                            // Confirm readability even when hashes were pre-resolved.
                            File::open(&path).with_context(|| {
                                format!("opening source file {}", path.display())
                            })?;
                            h
                        }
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

        let mut resolved_ok = Vec::with_capacity(resolved.len());
        for item in resolved {
            resolved_ok.push(item?);
        }

        // Plan is 100% validated; now we may touch `self.root`.
        fs::create_dir_all(&self.root)?;
        let canonical_root = fs::canonicalize(&self.root).ok();

        let mut new_files: BTreeMap<String, FileRecord> = BTreeMap::new();
        let mut stats = SyncStats::default();
        let mut removed = 0usize;

        // 3. Prune obsolete previously-tracked files BEFORE writing so path transitions
        //    between file and directory (`foo` <-> `foo/bar.txt`) and case-only renames
        //    (`Foo.txt` -> `foo.txt`) never collide.
        let desired_keys: BTreeSet<String> = resolved_ok
            .iter()
            .map(|(rel, _, _, _)| rel.clone())
            .collect();
        for old_rel in self.prev.files.keys() {
            if !desired_keys.contains(old_rel) && !is_under_preserved(old_rel, &preserve_norm) {
                let p = self.root.join(old_rel);
                if let Ok(meta) = fs::symlink_metadata(&p)
                    && !meta.is_dir()
                {
                    fs::remove_file(&p).with_context(|| {
                        format!("removing obsolete staged file {}", p.display())
                    })?;
                    removed += 1;
                }
            }
        }

        // 4a. Partition unchanged vs changed files in parallel. Always verify destination content
        //     bytes via BLAKE3 (never trusting mtime+size alone) while skipping writes when bytes
        //     match so Gradle UP-TO-DATE timestamps stay intact.
        let root_ref = &self.root;
        let canonical_root_ref = canonical_root.as_deref();
        enum SyncEntryAction {
            Unchanged(String, FileRecord),
            Write(String, PlannedSource, String, u64),
        }
        let actions: Vec<SyncEntryAction> = resolved_ok
            .into_par_iter()
            .map(|(rel, src, hash, len)| {
                let dest = root_ref.join(&rel);
                if let Ok(dest_meta) = fs::symlink_metadata(&dest)
                    && dest_meta.file_type().is_file()
                    && dest_meta.len() == len
                    && dest_casing_matches(canonical_root_ref, &dest, &rel)
                    && hash_file_blake3(&dest)
                        .ok()
                        .is_some_and(|dest_hash| dest_hash == hash)
                {
                    return SyncEntryAction::Unchanged(
                        rel,
                        FileRecord {
                            hash,
                            len,
                            mtime_nanos: mtime_nanos(&dest_meta),
                        },
                    );
                }
                SyncEntryAction::Write(rel, src, hash, len)
            })
            .collect();

        let mut to_write: Vec<(String, PlannedSource, String, u64)> = Vec::new();
        for action in actions {
            match action {
                SyncEntryAction::Unchanged(rel, rec) => {
                    new_files.insert(rel, rec);
                    stats.unchanged += 1;
                }
                SyncEntryAction::Write(rel, src, hash, len) => {
                    to_write.push((rel, src, hash, len));
                }
            }
        }

        // 4b. Prepare destination directories and clear any blocking file ancestors, case-mismatched
        //     ancestor directories (on case-insensitive filesystems), blocking directories, or
        //     case-mismatched files sequentially before parallel writes.
        let mut parent_rel_dirs: BTreeSet<(usize, String)> = BTreeSet::new();
        for (rel, _, _, _) in &to_write {
            let dest = self.root.join(rel);
            if let Some(parent) = dest.parent() {
                clear_blocking_file_ancestors(&self.root, parent, &preserve_norm, &mut removed)?;
            }
            let mut cur = rel.as_str();
            while let Some((parent_rel, _)) = cur.rsplit_once('/') {
                parent_rel_dirs.insert((parent_rel.matches('/').count(), parent_rel.to_string()));
                cur = parent_rel;
            }
        }
        for (_, dir_rel) in &parent_rel_dirs {
            let dir_path = self.root.join(dir_rel);
            ensure_dir_exact_casing(canonical_root_ref, &dir_path, dir_rel)?;
            fs::create_dir_all(&dir_path)?;
        }
        for (rel, _, _, _) in &to_write {
            let dest = self.root.join(rel);
            if let Ok(meta) = fs::symlink_metadata(&dest) {
                if meta.is_dir() && !is_under_preserved(rel, &preserve_norm) {
                    removed += count_files_under(&dest);
                    fs::remove_dir_all(&dest).with_context(|| {
                        format!(
                            "removing blocking directory {} before writing file",
                            dest.display()
                        )
                    })?;
                } else if !meta.is_dir() && !dest_casing_matches(canonical_root_ref, &dest, rel) {
                    fs::remove_file(&dest).with_context(|| {
                        format!(
                            "removing case-mismatched file {} before writing '{}'",
                            dest.display(),
                            rel
                        )
                    })?;
                    removed += 1;
                }
            }
        }

        // 4c. Write changed files in parallel (plan validation in step 1 already proved there are
        //     no case-insensitive duplicates or file/directory prefix conflicts).
        let write_one = |(rel, src, hash, len): (String, PlannedSource, String, u64)| {
            let dest = root_ref.join(&rel);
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
            Ok((
                rel,
                FileRecord {
                    hash,
                    len,
                    mtime_nanos: mtime_nanos(&written_meta),
                },
            ))
        };
        let written_records: Vec<Result<(String, FileRecord)>> = if to_write.len() >= 2 {
            to_write.into_par_iter().map(write_one).collect()
        } else {
            to_write.into_iter().map(write_one).collect()
        };
        for item in written_records {
            let (rel, rec) = item?;
            new_files.insert(rel, rec);
            stats.written += 1;
        }

        // 5. Prune any stray untracked files and empty directories outside `preserve_norm`.
        removed +=
            prune_untracked_tree(&self.root, &self.manifest_rel, &new_files, &preserve_norm)?;
        stats.removed = removed;
        stats.total = new_files.len();

        // 6. Persist manifest last so partial/failed syncs never advance manifest state.
        let manifest = StageManifest {
            format_version: STAGE_MANIFEST_VERSION,
            files: new_files,
        };
        let manifest_path = self.root.join(&self.manifest_rel);
        save_json_atomic(&manifest_path, &manifest, false)?;
        Ok((stats, manifest))
    }
}

/// Zero-allocation bidirectional path-overlap check on normalized lowercased relative paths.
/// Returns true if `a_lower == b_lower` or either is a directory ancestor of the other.
fn rel_paths_overlap_lower(a_lower: &str, b_lower: &str) -> bool {
    a_lower == b_lower
        || (a_lower.len() > b_lower.len()
            && a_lower.starts_with(b_lower)
            && a_lower.as_bytes()[b_lower.len()] == b'/')
        || (b_lower.len() > a_lower.len()
            && b_lower.starts_with(a_lower)
            && b_lower.as_bytes()[a_lower.len()] == b'/')
}

/// On case-insensitive filesystems (macOS/Windows), verifies that the actual on-disk relative path
/// casing of `dest` under `canonical_root` matches `expected_rel` verbatim so a stray/renamed file
/// differing only in case is never mistaken for an up-to-date destination and subsequently pruned.
fn dest_casing_matches(canonical_root: Option<&Path>, dest: &Path, expected_rel: &str) -> bool {
    if cfg!(any(target_os = "macos", target_os = "windows")) {
        let Some(canon_root) = canonical_root else {
            return true;
        };
        let Ok(canon_dest) = fs::canonicalize(dest) else {
            return false;
        };
        let Ok(rel) = canon_dest.strip_prefix(canon_root) else {
            return false;
        };
        rel.to_string_lossy().replace('\\', "/") == expected_rel
    } else {
        let _ = (canonical_root, dest, expected_rel);
        true
    }
}

/// On case-insensitive filesystems (macOS/Windows), if an existing directory at `dir_path` differs
/// only in case from `expected_rel` (e.g. `Assets` vs `assets`), renames it via a unique sibling
/// temp path so subsequent file writes land in the exact planned directory casing and are not
/// pruned by `prune_untracked_tree`.
fn ensure_dir_exact_casing(
    canonical_root: Option<&Path>,
    dir_path: &Path,
    expected_rel: &str,
) -> Result<()> {
    if !cfg!(any(target_os = "macos", target_os = "windows")) {
        let _ = (canonical_root, dir_path, expected_rel);
        return Ok(());
    }
    let Ok(meta) = fs::symlink_metadata(dir_path) else {
        return Ok(());
    };
    if !meta.is_dir() || dest_casing_matches(canonical_root, dir_path, expected_rel) {
        return Ok(());
    }
    let parent = dir_path
        .parent()
        .ok_or_else(|| anyhow::anyhow!("directory {} has no parent", dir_path.display()))?;
    let name = dir_path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| anyhow::anyhow!("invalid directory name {}", dir_path.display()))?;
    let canon_existing = fs::canonicalize(dir_path)
        .with_context(|| format!("canonicalizing case-mismatched dir {}", dir_path.display()))?;
    let pid = std::process::id();
    let mut tmp = parent.join(format!(".{name}.unbound-case-rename.{pid}"));
    let mut seq = 0u32;
    while tmp.exists() {
        seq += 1;
        tmp = parent.join(format!(".{name}.unbound-case-rename.{pid}.{seq}"));
    }
    fs::rename(&canon_existing, &tmp).with_context(|| {
        format!(
            "renaming case-mismatched directory {} -> {}",
            canon_existing.display(),
            tmp.display()
        )
    })?;
    if let Err(err) = fs::rename(&tmp, dir_path) {
        let _ = fs::rename(&tmp, &canon_existing);
        return Err(err).with_context(|| {
            format!(
                "renaming directory {} -> {}",
                tmp.display(),
                dir_path.display()
            )
        });
    }
    Ok(())
}

impl StageManifest {
    /// Deterministic BLAKE3 digest over all tracked `(rel_path, hash)` pairs matching optional
    /// prefix and exclusion filters.
    pub fn tree_hash(&self, prefix_filter: Option<&str>, exclude_rel: Option<&str>) -> String {
        hash_tree_entries(
            STAGE_MANIFEST_VERSION,
            self.files
                .iter()
                .filter(|(rel, _)| {
                    prefix_filter.is_none_or(|pfx| rel.starts_with(pfx))
                        && exclude_rel != Some(rel.as_str())
                })
                .map(|(rel, rec)| (rel.as_str(), rec.hash.as_str())),
        )
    }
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
    while let Some(next_entry) = iter.next() {
        let entry = next_entry.with_context(|| {
            format!(
                "traversing staging directory {} during prune",
                root.display()
            )
        })?;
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
            fs::remove_file(path)
                .with_context(|| format!("pruning untracked file {}", path.display()))?;
            removed += 1;
        }
    }
    // Remove empty directories deepest-first.
    let _ = prune_empty_dirs_deepest_first(dirs_to_check, &BTreeSet::new());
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
    /// Sorted, deduplicated Unity class IDs present in this YAML document (used by managed
    /// module trimming so scene/prefab-serialized components always root their owning module).
    #[serde(default)]
    pub class_ids: Vec<i32>,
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

/// Maximum cumulative uncompressed bytes queued per parallel DEFLATE batch during APK packaging.
/// Keeps peak compression RAM bounded (~64 MiB uncompressed + compressed output) while giving
/// Rayon plenty of files to saturate CPU cores.
const APK_PARALLEL_BATCH_BYTES: u64 = 64 * 1024 * 1024;

/// Copies `src` to `dst` atomically via a temporary file in `dst`'s parent directory while
/// streaming the bytes through a BLAKE3 hasher in a single pass (avoiding a second full-file read).
fn atomic_copy_file_and_hash(src: &Path, dst: &Path) -> Result<String> {
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = dst.with_file_name(format!(
        ".{}.{}.tmp",
        dst.file_name().and_then(|n| n.to_str()).unwrap_or("copy"),
        unique_tmp_suffix()
    ));
    let mut hasher = blake3::Hasher::new();
    let copy_res: Result<()> = (|| {
        let mut reader =
            File::open(src).with_context(|| format!("opening {} for copy+hash", src.display()))?;
        let mut writer = BufWriter::with_capacity(
            256 * 1024,
            File::create(&tmp).with_context(|| format!("creating temp copy {}", tmp.display()))?,
        );
        let mut buf = vec![0u8; 256 * 1024];
        loop {
            let n = match reader.read(&mut buf) {
                Ok(n) => n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e.into()),
            };
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
            writer.write_all(&buf[..n])?;
        }
        writer.flush()?;
        Ok(())
    })();
    if let Err(err) = copy_res {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    fs::rename(&tmp, dst).with_context(|| {
        let _ = fs::remove_file(&tmp);
        format!("renaming {} -> {}", tmp.display(), dst.display())
    })?;
    Ok(hasher.finalize().to_hex().to_string())
}

/// Packages `unaligned_apk` incrementally by raw-copying already-deflated entries from
/// `prev_unaligned_apk` whenever an entry's content hash and compression mode match
/// `prev_manifest_path`, and compressing changed/new entries in parallel batches using
/// [`ZipFileBuilder`] + [`ZipWriter::add_prepared_file`]. Unchanged entries incur zero zlib
/// re-compression while producing exact, deterministic APK entries matching a clean sequential
/// build byte-for-byte. If `prev_unaligned_apk` is corrupted mid-stream, aborts the temporary
/// zip cleanly and retries from scratch without `prev_zip`.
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
    let prev_manifest: CachedZipManifest =
        load_versioned_json::<CachedZipManifest>(prev_manifest_path, |m| {
            m.format_version == APK_PACK_CACHE_FORMAT_VERSION
        })
        .unwrap_or_default();

    if let Some(parent) = out_apk.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp_out = out_apk.with_file_name(format!(".unaligned.{}.tmp", unique_tmp_suffix()));

    // Collect all files to pack in deterministic sorted order once (reused on RawCopyError retry).
    struct PlannedApkFile {
        zip_path: String,
        src_path: PathBuf,
        is_stored: bool,
        desired: CachedZipEntry,
        raw_len: u64,
    }

    let mut raw_entries: Vec<(String, PathBuf, bool, Option<String>)> = Vec::new();

    // 2. classes*.dex
    let mut dex_files: Vec<PathBuf> = fs::read_dir(dex_dir)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("dex"))
        .collect();
    dex_files.sort();
    for dex in dex_files {
        if let Some(name) = dex.file_name().and_then(|n| n.to_str()) {
            raw_entries.push((name.to_string(), dex, false, None));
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
        raw_entries.push((zp, p, false, h));
    }

    // 4. assets/** (DEFLATE-compressed; Android reads `shaders.ushader` sequentially via
    // `AAssetManager::open` + `asset.buffer()` rather than mmap, so APK DEFLATE trims ~35%
    // off the v4 LZ4 shader bundle while keeping prebuilt PlaybackEngine compatibility).
    let mut asset_files: Vec<(String, PathBuf, bool, Option<String>)> = Vec::new();
    for entry in WalkDir::new(assets_stage)
        .into_iter()
        .filter_map(|e| e.ok())
    {
        if entry.file_type().is_file() {
            let rel = entry.path().strip_prefix(assets_stage)?;
            let rel_slash = rel.to_string_lossy().replace('\\', "/");
            let zip_path = format!("assets/{rel_slash}");
            let is_stored = zip_path.ends_with(".udocpack")
                || zip_path
                    .rsplit('.')
                    .next()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("bundle"));
            let known = known_stage_hashes.get(&zip_path).map(|r| r.hash.clone());
            asset_files.push((zip_path, entry.path().to_path_buf(), is_stored, known));
        }
    }
    asset_files.sort_by(|a, b| a.0.cmp(&b.0));
    raw_entries.extend(asset_files);

    // Resolve missing content hashes and raw file lengths in parallel.
    let planned_files: Vec<PlannedApkFile> = raw_entries
        .into_par_iter()
        .map(|(zip_path, src_path, is_stored, known_hash)| {
            let raw_len = fs::metadata(&src_path)
                .with_context(|| format!("stat apk input {}", src_path.display()))?
                .len();
            let hash = match known_hash {
                Some(h) => h,
                None => hash_file_blake3(&src_path)?,
            };
            Ok(PlannedApkFile {
                zip_path,
                src_path,
                is_stored,
                desired: CachedZipEntry {
                    hash,
                    stored: is_stored,
                },
                raw_len,
            })
        })
        .collect::<Result<Vec<_>>>()?;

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
        let out_file = BufWriter::with_capacity(256 * 1024, File::create(&tmp_out)?);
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

        let can_raw_copy: Vec<bool> = planned_files
            .iter()
            .map(|entry| {
                prev_zip.is_some()
                    && prev_manifest.entries.get(&entry.zip_path) == Some(&entry.desired)
            })
            .collect();

        // Process planned files in bounded-memory windows so entries needing compression run
        // DEFLATE in parallel across CPU cores (LPT-ordered within each batch) while writing
        // into the output archive in exact deterministic sorted order.
        let mut cursor = 0usize;
        while cursor < planned_files.len() {
            let mut end = cursor;
            let mut batch_compress_indices: Vec<usize> = Vec::new();
            let mut batch_raw_bytes = 0u64;
            while end < planned_files.len() {
                if !can_raw_copy[end] {
                    let file_len = planned_files[end].raw_len;
                    if !batch_compress_indices.is_empty()
                        && batch_raw_bytes.saturating_add(file_len) > APK_PARALLEL_BATCH_BYTES
                    {
                        break;
                    }
                    batch_compress_indices.push(end);
                    batch_raw_bytes = batch_raw_bytes.saturating_add(file_len);
                }
                end += 1;
            }

            // Compress multi-file batches in parallel using ZipFileBuilder (LPT: largest first).
            // Single files write directly into ZipWriter without buffering the compressed blob.
            let mut prepared_map: HashMap<usize, PreparedZipFile> = HashMap::new();
            if batch_compress_indices.len() >= 2 {
                batch_compress_indices.sort_by(|&a, &b| {
                    planned_files[b]
                        .raw_len
                        .cmp(&planned_files[a].raw_len)
                        .then_with(|| a.cmp(&b))
                });
                let prepared: Vec<Result<(usize, PreparedZipFile)>> = batch_compress_indices
                    .into_par_iter()
                    .map(|idx| {
                        let entry = &planned_files[idx];
                        let opts = if entry.is_stored {
                            stored_opts
                        } else {
                            deflated
                        };
                        let mut builder = ZipFileBuilder::new(&entry.zip_path, opts)?;
                        let bytes = fs::read(&entry.src_path).with_context(|| {
                            format!("reading {} for apk zip", entry.src_path.display())
                        })?;
                        builder.write_all(&bytes)?;
                        Ok((idx, builder.finish()?))
                    })
                    .collect();
                prepared_map.reserve(prepared.len());
                for item in prepared {
                    let (idx, pf) = item?;
                    prepared_map.insert(idx, pf);
                }
            }

            for idx in cursor..end {
                let entry = &planned_files[idx];
                if let Some(pf) = prepared_map.remove(&idx) {
                    writer.add_prepared_file(pf)?;
                    stats.recompressed += 1;
                } else {
                    let mut copied_raw = false;
                    if can_raw_copy[idx]
                        && let Some(ref mut pz) = prev_zip
                    {
                        let prev_entry = pz.by_name(&entry.zip_path).map_err(|_| {
                            anyhow::Error::new(RawCopyError(entry.zip_path.clone()))
                        })?;
                        let prev_stored = prev_entry.compression() == CompressionMethod::Stored;
                        if prev_stored == entry.is_stored {
                            writer.raw_copy_file(prev_entry).map_err(|_| {
                                anyhow::Error::new(RawCopyError(entry.zip_path.clone()))
                            })?;
                            copied_raw = true;
                            stats.raw_copied += 1;
                        }
                    }
                    if !copied_raw {
                        let opts = if entry.is_stored {
                            stored_opts
                        } else {
                            deflated
                        };
                        writer.start_file(&entry.zip_path, opts)?;
                        let bytes = fs::read(&entry.src_path)?;
                        writer.write_all(&bytes)?;
                        stats.recompressed += 1;
                    }
                }
                new_entries.insert(entry.zip_path.clone(), entry.desired.clone());
            }

            cursor = end;
        }

        let mut out_writer = writer.finish()?;
        out_writer.flush()?;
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

    // Persist unaligned APK & manifest for the next incremental build (single-pass copy + hash).
    let archive_hash = if out_apk != prev_unaligned_apk {
        atomic_copy_file_and_hash(out_apk, prev_unaligned_apk)?
    } else {
        hash_file_blake3(prev_unaligned_apk)?
    };
    let manifest = CachedZipManifest {
        format_version: APK_PACK_CACHE_FORMAT_VERSION,
        archive_hash,
        entries: new_entries,
    };
    save_json_atomic(prev_manifest_path, &manifest, false)?;
    Ok(stats)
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
        let dir =
            std::env::temp_dir().join(format!("unbound_android_inc_{tag}_{}", unique_tmp_suffix()));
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
        let ushader_payload = b"USHADER-LZ4-COMPRESSIBLE-PAYLOAD".repeat(512);
        fs::write(
            assets_stage.join("unbound/shaders.ushader"),
            &ushader_payload,
        )
        .unwrap();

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
            CompressionMethod::Deflated
        );
        assert_eq!(
            inc_entries["assets/unbound/shaders.ushader"].1,
            ushader_payload
        );
        {
            let mut z = ZipArchive::new(File::open(&out2).unwrap()).unwrap();
            let entry = z.by_name("assets/unbound/shaders.ushader").unwrap();
            assert!(
                entry.compressed_size() < entry.size(),
                "expected shaders.ushader to shrink under APK DEFLATE (compressed={}, raw={})",
                entry.compressed_size(),
                entry.size()
            );
        }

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

    #[test]
    fn package_apk_incremental_parallel_matches_sequential_zip_byte_for_byte() {
        let root = temp_test_dir("apk_parallel_det");
        let base_apk = root.join("base.apk");
        {
            let f = File::create(&base_apk).unwrap();
            let mut z = ZipWriter::new(f);
            z.start_file(
                "resources.arsc",
                SimpleFileOptions::default().compression_method(CompressionMethod::Stored),
            )
            .unwrap();
            z.write_all(b"ARSC-TABLE-DATA").unwrap();
            z.start_file(
                "AndroidManifest.xml",
                SimpleFileOptions::default().compression_method(CompressionMethod::Deflated),
            )
            .unwrap();
            z.write_all(b"BINARY-MANIFEST-DATA").unwrap();
            z.finish().unwrap();
        }
        let dex_dir = root.join("dex");
        let lib_stage = root.join("lib/arm64-v8a");
        let assets_stage = root.join("assets/unbound");
        fs::create_dir_all(&dex_dir).unwrap();
        fs::create_dir_all(&lib_stage).unwrap();
        fs::create_dir_all(&assets_stage).unwrap();
        fs::write(dex_dir.join("classes.dex"), b"DEX035".repeat(2048)).unwrap();
        fs::write(lib_stage.join("libunbound.so"), vec![0x42u8; 32 * 1024]).unwrap();
        for i in 0..24usize {
            let mut payload = Vec::with_capacity((i + 1) * 4096);
            for j in 0..((i + 1) * 1024) {
                payload.extend_from_slice(
                    &((i as u32).wrapping_mul(31).wrapping_add(j as u32)).to_le_bytes(),
                );
            }
            fs::write(assets_stage.join(format!("blob_{i:02}.bin")), &payload).unwrap();
        }

        // Run parallel packager twice independently; output must be byte-for-byte identical.
        let out_a = root.join("out_a.apk");
        let prev_a = root.join("cache_a/prev.apk");
        let man_a = root.join("cache_a/prev.json");
        let stats_a = package_apk_incremental(
            &base_apk,
            &dex_dir,
            &root.join("lib"),
            &root.join("assets"),
            &out_a,
            &prev_a,
            &man_a,
            &BTreeMap::new(),
        )
        .unwrap();
        assert_eq!(stats_a.raw_copied, 0);
        assert_eq!(stats_a.recompressed, 2 + 1 + 1 + 24);

        let out_b = root.join("out_b.apk");
        let prev_b = root.join("cache_b/prev.apk");
        let man_b = root.join("cache_b/prev.json");
        package_apk_incremental(
            &base_apk,
            &dex_dir,
            &root.join("lib"),
            &root.join("assets"),
            &out_b,
            &prev_b,
            &man_b,
            &BTreeMap::new(),
        )
        .unwrap();

        let bytes_a = fs::read(&out_a).unwrap();
        let bytes_b = fs::read(&out_b).unwrap();
        assert_eq!(
            bytes_a, bytes_b,
            "parallel APK packaging must be byte-for-byte deterministic across runs"
        );
        // Verify single-pass copy+hash persisted an exact copy in `prev_a`.
        assert_eq!(fs::read(&prev_a).unwrap(), bytes_a);

        // Compare against a clean sequential ZipWriter reference.
        let seq_apk = root.join("seq.apk");
        {
            let mut base_zip = ZipArchive::new(File::open(&base_apk).unwrap()).unwrap();
            let mut z = ZipWriter::new(File::create(&seq_apk).unwrap());
            for i in 0..base_zip.len() {
                let mut e = base_zip.by_index(i).unwrap();
                let name = e.name().unwrap().into_owned();
                let method = if name == "resources.arsc" {
                    CompressionMethod::Stored
                } else {
                    e.compression()
                };
                let mut data = Vec::new();
                e.read_to_end(&mut data).unwrap();
                z.start_file(
                    &name,
                    SimpleFileOptions::default().compression_method(method),
                )
                .unwrap();
                z.write_all(&data).unwrap();
            }
            let deflated =
                SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
            z.start_file("classes.dex", deflated).unwrap();
            z.write_all(&fs::read(dex_dir.join("classes.dex")).unwrap())
                .unwrap();
            z.start_file("lib/arm64-v8a/libunbound.so", deflated)
                .unwrap();
            z.write_all(&fs::read(lib_stage.join("libunbound.so")).unwrap())
                .unwrap();
            for i in 0..24usize {
                let name = format!("assets/unbound/blob_{i:02}.bin");
                z.start_file(&name, deflated).unwrap();
                z.write_all(&fs::read(assets_stage.join(format!("blob_{i:02}.bin"))).unwrap())
                    .unwrap();
            }
            z.finish().unwrap();
        }
        assert_eq!(
            bytes_a,
            fs::read(&seq_apk).unwrap(),
            "parallel ZipFileBuilder APK must match sequential ZipWriter byte-for-byte"
        );

        // Mutate 4 scattered files and verify incremental build raw-copies the 22 unchanged
        // entries and parallel-compresses the 4 modified entries to the exact same bytes as clean.
        for i in [1usize, 7, 13, 21] {
            fs::write(
                assets_stage.join(format!("blob_{i:02}.bin")),
                format!("modified-{i}").repeat(1024),
            )
            .unwrap();
        }
        let out_inc = root.join("out_inc.apk");
        let stats_inc = package_apk_incremental(
            &base_apk,
            &dex_dir,
            &root.join("lib"),
            &root.join("assets"),
            &out_inc,
            &prev_a,
            &man_a,
            &BTreeMap::new(),
        )
        .unwrap();
        assert_eq!(stats_inc.raw_copied, 1 + 1 + 20);
        assert_eq!(stats_inc.recompressed, 2 + 4);

        let out_clean = root.join("out_clean.apk");
        package_apk_incremental(
            &base_apk,
            &dex_dir,
            &root.join("lib"),
            &root.join("assets"),
            &out_clean,
            &root.join("cache_c/prev.apk"),
            &root.join("cache_c/prev.json"),
            &BTreeMap::new(),
        )
        .unwrap();
        assert_eq!(
            fs::read(&out_inc).unwrap(),
            fs::read(&out_clean).unwrap(),
            "incremental mixed raw-copy + parallel DEFLATE must match clean build byte-for-byte"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn surgical_sync_parallel_commit_handles_many_files_deterministically() {
        let root = temp_test_dir("surgical_parallel");
        let mut sync1 = SurgicalSync::open(&root, ".manifest.json").unwrap();
        for i in 0..64usize {
            sync1
                .add_bytes(
                    &format!("dir_{}/file_{i:02}.dat", i % 8),
                    format!("payload-v1-{i}").into_bytes(),
                )
                .unwrap();
        }
        let (s1, m1) = sync1.commit(&[]).unwrap();
        assert_eq!(s1.written, 64);
        assert_eq!(s1.unchanged, 0);
        assert_eq!(m1.files.len(), 64);

        let untouched_mtime = mtime_nanos(&fs::metadata(root.join("dir_0/file_00.dat")).unwrap());

        // Mutate 12 scattered files, remove 8, add 6 new ones.
        let mut sync2 = SurgicalSync::open(&root, ".manifest.json").unwrap();
        for i in 0..56usize {
            let payload = if i % 5 == 1 {
                format!("payload-v2-{i}").into_bytes()
            } else {
                format!("payload-v1-{i}").into_bytes()
            };
            sync2
                .add_bytes(&format!("dir_{}/file_{i:02}.dat", i % 8), payload)
                .unwrap();
        }
        for i in 64..70usize {
            sync2
                .add_bytes(
                    &format!("dir_new/file_{i:02}.dat"),
                    format!("new-{i}").into_bytes(),
                )
                .unwrap();
        }
        let (s2, m2) = sync2.commit(&[]).unwrap();
        let mutated_count = (0..56usize).filter(|i| i % 5 == 1).count();
        assert_eq!(s2.written, mutated_count + 6);
        assert_eq!(s2.unchanged, 56 - mutated_count);
        assert_eq!(s2.removed, 8);
        assert_eq!(m2.files.len(), 62);
        assert_eq!(
            mtime_nanos(&fs::metadata(root.join("dir_0/file_00.dat")).unwrap()),
            untouched_mtime
        );
        assert_eq!(
            fs::read_to_string(root.join("dir_1/file_01.dat")).unwrap(),
            "payload-v2-1"
        );
        assert!(!root.join("dir_0/file_64.dat").exists());
        assert!(root.join("dir_new/file_69.dat").is_file());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn udoc_cache_entry_preserves_serialized_class_ids_and_invalidates_on_version_mismatch() {
        let root = temp_test_dir("udoc_class_ids");
        let key = udoc_cache_key("scene", "Assets/Main.unity", "src-hash-1");
        let meta = UdocCacheEntryMeta {
            format_version: UDOC_CACHE_FORMAT_VERSION,
            udoc_format_version: unbound_bundle::udoc::UDOC_FORMAT_VERSION,
            binary_format_version: unbound_scene::BINARY_FORMAT_VERSION,
            deps: Vec::new(),
            produced_udoc: false,
            udoc_hash: None,
            prefab_root_id: 0,
            prefab_root_name: None,
            class_ids: vec![1, 4, 20, 54, 154, 218],
        };
        store_udoc_cache_entry(&root, &key, &meta, None).unwrap();

        let hit = load_udoc_cache_hit(&root, &key, &HashMap::new())
            .expect("expected cache hit for matching UDOC_CACHE_FORMAT_VERSION");
        assert_eq!(hit.meta.class_ids, vec![1, 4, 20, 54, 154, 218]);

        // Control: stale format_version must miss cache.
        let stale_meta = UdocCacheEntryMeta {
            format_version: UDOC_CACHE_FORMAT_VERSION - 1,
            ..meta
        };
        atomic_write_bytes(
            &root.join(format!("{key}.meta.json")),
            &serde_json::to_vec(&stale_meta).unwrap(),
        )
        .unwrap();
        assert!(load_udoc_cache_hit(&root, &key, &HashMap::new()).is_none());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn surgical_sync_detects_tampered_dest_with_identical_size_and_mtime() {
        let root = temp_test_dir("surgical_tamper_mtime");
        let src_dir = root.join("src");
        let stage = root.join("stage");
        fs::create_dir_all(&src_dir).unwrap();
        let src_a = src_dir.join("a.bin");
        let src_b = src_dir.join("b.bin");
        fs::write(&src_a, b"good").unwrap();
        fs::write(&src_b, b"stay").unwrap();

        let mut sync1 = SurgicalSync::open(&stage, ".manifest.json").unwrap();
        sync1.add_file("assets/a.bin", &src_a).unwrap();
        sync1.add_file("assets/b.bin", &src_b).unwrap();
        let (s1, _) = sync1.commit(&[]).unwrap();
        assert_eq!(s1.written, 2);
        assert_eq!(s1.unchanged, 0);

        let dest_a = stage.join("assets/a.bin");
        let dest_b = stage.join("assets/b.bin");
        let orig_modified_a = fs::metadata(&dest_a).unwrap().modified().unwrap();
        let orig_mtime_b = mtime_nanos(&fs::metadata(&dest_b).unwrap());

        // Tamper with dest_a using identical byte length and restored mtime!
        fs::write(&dest_a, b"xxxx").unwrap();
        File::options()
            .write(true)
            .open(&dest_a)
            .unwrap()
            .set_modified(orig_modified_a)
            .unwrap();
        assert_eq!(
            mtime_nanos(&fs::metadata(&dest_a).unwrap()),
            orig_modified_a
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        assert_eq!(fs::read(&dest_a).unwrap(), b"xxxx");

        // SurgicalSync MUST verify content bytes, repair a.bin, and leave b.bin's mtime untouched.
        let mut sync2 = SurgicalSync::open(&stage, ".manifest.json").unwrap();
        sync2.add_file("assets/a.bin", &src_a).unwrap();
        sync2.add_file("assets/b.bin", &src_b).unwrap();
        let (s2, _) = sync2.commit(&[]).unwrap();
        assert_eq!(s2.written, 1);
        assert_eq!(s2.unchanged, 1);
        assert_eq!(fs::read(&dest_a).unwrap(), b"good");
        assert_eq!(mtime_nanos(&fs::metadata(&dest_b).unwrap()), orig_mtime_b);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn surgical_sync_missing_or_unreadable_input_leaves_staging_and_manifest_untouched() {
        let root = temp_test_dir("surgical_fail_clean");
        let src_dir = root.join("src");
        let stage = root.join("stage");
        fs::create_dir_all(&src_dir).unwrap();
        let src_a = src_dir.join("a.txt");
        let src_b = src_dir.join("b.txt");
        fs::write(&src_a, b"alpha-v1").unwrap();
        fs::write(&src_b, b"beta-v1").unwrap();

        let mut sync1 = SurgicalSync::open(&stage, ".manifest.json").unwrap();
        sync1.add_file("assets/a.txt", &src_a).unwrap();
        sync1.add_file("assets/b.txt", &src_b).unwrap();
        let (s1, _) = sync1.commit(&[]).unwrap();
        assert_eq!(s1.written, 2);

        let manifest_before = fs::read(stage.join(".manifest.json")).unwrap();
        let mtime_a_before = mtime_nanos(&fs::metadata(stage.join("assets/a.txt")).unwrap());
        let mtime_b_before = mtime_nanos(&fs::metadata(stage.join("assets/b.txt")).unwrap());

        // Case 1: Remove one source file (and also drop b.txt from the desired plan):
        // commit MUST fail cleanly with ZERO deletions of a.txt or b.txt and manifest untouched!
        fs::remove_file(&src_a).unwrap();
        let mut sync_missing = SurgicalSync::open(&stage, ".manifest.json").unwrap();
        sync_missing.add_file("assets/a.txt", &src_a).unwrap();
        assert!(sync_missing.commit(&[]).is_err());

        assert_eq!(fs::read(stage.join("assets/a.txt")).unwrap(), b"alpha-v1");
        assert_eq!(fs::read(stage.join("assets/b.txt")).unwrap(), b"beta-v1");
        assert_eq!(
            fs::read(stage.join(".manifest.json")).unwrap(),
            manifest_before
        );
        assert_eq!(
            mtime_nanos(&fs::metadata(stage.join("assets/a.txt")).unwrap()),
            mtime_a_before
        );
        assert_eq!(
            mtime_nanos(&fs::metadata(stage.join("assets/b.txt")).unwrap()),
            mtime_b_before
        );

        // Case 2: Restore input -> subsequent sync succeeds cleanly.
        fs::write(&src_a, b"alpha-v2").unwrap();
        let mut sync_recovered = SurgicalSync::open(&stage, ".manifest.json").unwrap();
        sync_recovered.add_file("assets/a.txt", &src_a).unwrap();
        sync_recovered.add_file("assets/b.txt", &src_b).unwrap();
        let (s_rec, _) = sync_recovered.commit(&[]).unwrap();
        assert_eq!(s_rec.written, 1);
        assert_eq!(s_rec.unchanged, 1);
        assert_eq!(fs::read(stage.join("assets/a.txt")).unwrap(), b"alpha-v2");
        assert_eq!(fs::read(stage.join("assets/b.txt")).unwrap(), b"beta-v1");

        // Case 3 (Unix): Unreadable input file fails cleanly with zero staging mutations.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let manifest_v2 = fs::read(stage.join(".manifest.json")).unwrap();
            let mut perms = fs::metadata(&src_a).unwrap().permissions();
            perms.set_mode(0o000);
            fs::set_permissions(&src_a, perms).unwrap();
            // Skip if running as root where mode 000 is still readable.
            if File::open(&src_a).is_err() {
                let mut sync_unreadable = SurgicalSync::open(&stage, ".manifest.json").unwrap();
                sync_unreadable.add_file("assets/a.txt", &src_a).unwrap();
                assert!(sync_unreadable.commit(&[]).is_err());
                assert_eq!(fs::read(stage.join("assets/a.txt")).unwrap(), b"alpha-v2");
                assert_eq!(fs::read(stage.join("assets/b.txt")).unwrap(), b"beta-v1");
                assert_eq!(fs::read(stage.join(".manifest.json")).unwrap(), manifest_v2);
            }
            let mut restore = fs::metadata(&src_a).unwrap().permissions();
            restore.set_mode(0o644);
            fs::set_permissions(&src_a, restore).unwrap();
        }

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn surgical_sync_rejects_case_and_prefix_and_preserved_conflicts_and_handles_case_rename() {
        let root = temp_test_dir("surgical_conflicts");
        let stage = root.join("stage");
        let preserve = vec!["keep/sub".to_string()];

        let mut sync1 = SurgicalSync::open(&stage, ".manifest.json").unwrap();
        sync1
            .add_bytes("assets/Foo.txt", b"case-v1".to_vec())
            .unwrap();
        sync1.commit(&preserve).unwrap();
        fs::create_dir_all(stage.join("keep/sub")).unwrap();
        fs::write(stage.join("keep/sub/protected.bin"), b"keep-me").unwrap();
        let manifest_v1 = fs::read(stage.join(".manifest.json")).unwrap();

        // 1. Case-differing paths in the same plan must fail cleanly without mutating disk.
        let mut sync_case = SurgicalSync::open(&stage, ".manifest.json").unwrap();
        sync_case
            .add_bytes("assets/Foo.txt", b"one".to_vec())
            .unwrap();
        sync_case
            .add_bytes("assets/foo.txt", b"two".to_vec())
            .unwrap();
        assert!(sync_case.commit(&preserve).is_err());
        assert_eq!(fs::read(stage.join("assets/Foo.txt")).unwrap(), b"case-v1");
        assert_eq!(fs::read(stage.join(".manifest.json")).unwrap(), manifest_v1);

        // 2. File-vs-directory prefix conflict in the same plan must fail cleanly.
        let mut sync_prefix = SurgicalSync::open(&stage, ".manifest.json").unwrap();
        sync_prefix.add_bytes("assets/node", b"f".to_vec()).unwrap();
        sync_prefix
            .add_bytes("assets/node/child.txt", b"c".to_vec())
            .unwrap();
        assert!(sync_prefix.commit(&preserve).is_err());
        assert_eq!(fs::read(stage.join("assets/Foo.txt")).unwrap(), b"case-v1");
        assert_eq!(fs::read(stage.join(".manifest.json")).unwrap(), manifest_v1);

        // 3. Planned files conflicting with a preserved path (ancestor, exact, or descendant)
        //    must all fail cleanly before touching disk.
        let mut sync_preserved = SurgicalSync::open(&stage, ".manifest.json").unwrap();
        sync_preserved
            .add_bytes("keep", b"clobber".to_vec())
            .unwrap();
        assert!(sync_preserved.commit(&preserve).is_err());
        let mut sync_preserved_child = SurgicalSync::open(&stage, ".manifest.json").unwrap();
        sync_preserved_child
            .add_bytes("keep/sub/child.bin", b"clobber-child".to_vec())
            .unwrap();
        assert!(sync_preserved_child.commit(&preserve).is_err());
        assert_eq!(
            fs::read(stage.join("keep/sub/protected.bin")).unwrap(),
            b"keep-me"
        );
        assert_eq!(fs::read(stage.join(".manifest.json")).unwrap(), manifest_v1);

        // 3b. Case-differing ancestor directories in the same plan (`Assets/a.txt` + `assets/b.txt`)
        //     must be rejected cleanly before touching disk.
        let mut sync_dir_case = SurgicalSync::open(&stage, ".manifest.json").unwrap();
        sync_dir_case
            .add_bytes("Assets/a.txt", b"a".to_vec())
            .unwrap();
        sync_dir_case
            .add_bytes("assets/b.txt", b"b".to_vec())
            .unwrap();
        assert!(sync_dir_case.commit(&preserve).is_err());
        assert_eq!(fs::read(stage.join("assets/Foo.txt")).unwrap(), b"case-v1");
        assert_eq!(fs::read(stage.join(".manifest.json")).unwrap(), manifest_v1);

        // 4. Case-only file rename across commits with identical content succeeds cleanly without
        //    pruning the renamed file on case-insensitive filesystems.
        let mut sync_rename = SurgicalSync::open(&stage, ".manifest.json").unwrap();
        sync_rename
            .add_bytes("assets/foo.txt", b"case-v1".to_vec())
            .unwrap();
        let (s_ren, _) = sync_rename.commit(&preserve).unwrap();
        assert_eq!(s_ren.written, 1);
        assert_eq!(fs::read(stage.join("assets/foo.txt")).unwrap(), b"case-v1");
        assert_eq!(
            fs::read(stage.join("keep/sub/protected.bin")).unwrap(),
            b"keep-me"
        );
        let actual_names: Vec<String> = fs::read_dir(stage.join("assets"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(actual_names, vec!["foo.txt".to_string()]);

        // 5. Case-only directory rename across commits (`assets/foo.txt` -> `Assets/Sub/foo.txt`,
        //    then `Assets/Sub/foo.txt` -> `assets/sub/foo.txt` even with a stray file in `Assets`)
        //    must update directory casing on disk so `prune_untracked_tree` never deletes the
        //    newly written file.
        let mut sync_dir_upper = SurgicalSync::open(&stage, ".manifest.json").unwrap();
        sync_dir_upper
            .add_bytes("Assets/Sub/foo.txt", b"case-dir-v1".to_vec())
            .unwrap();
        let (s_up, _) = sync_dir_upper.commit(&preserve).unwrap();
        assert_eq!(s_up.written, 1);
        assert_eq!(
            fs::read(stage.join("Assets/Sub/foo.txt")).unwrap(),
            b"case-dir-v1"
        );
        fs::write(stage.join("Assets/stray.txt"), b"stray").unwrap();

        let mut sync_dir_lower = SurgicalSync::open(&stage, ".manifest.json").unwrap();
        sync_dir_lower
            .add_bytes("assets/sub/foo.txt", b"case-dir-v1".to_vec())
            .unwrap();
        let (s_lo, m_lo) = sync_dir_lower.commit(&preserve).unwrap();
        assert_eq!(s_lo.written, 1);
        assert!(m_lo.files.contains_key("assets/sub/foo.txt"));
        assert_eq!(
            fs::read(stage.join("assets/sub/foo.txt")).unwrap(),
            b"case-dir-v1"
        );
        assert!(!stage.join("assets/stray.txt").exists());
        let top_entries: Vec<String> = fs::read_dir(&stage)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(
            top_entries.contains(&"assets".to_string()),
            "expected exact lowercase 'assets' directory on disk, got {top_entries:?}"
        );
        let sub_entries: Vec<String> = fs::read_dir(stage.join("assets"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(sub_entries, vec!["sub".to_string()]);

        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn surgical_sync_surfaces_prune_traversal_errors() {
        use std::os::unix::fs::PermissionsExt;
        let root = temp_test_dir("surgical_prune_err");
        let stage = root.join("stage");
        let locked_dir = stage.join("locked_stray");
        fs::create_dir_all(&locked_dir).unwrap();
        fs::write(locked_dir.join("inner.txt"), b"x").unwrap();

        let mut perms = fs::metadata(&locked_dir).unwrap().permissions();
        perms.set_mode(0o000);
        fs::set_permissions(&locked_dir, perms).unwrap();

        // Only assert if non-root (root ignores mode 000).
        if fs::read_dir(&locked_dir).is_err() {
            let mut sync = SurgicalSync::open(&stage, ".manifest.json").unwrap();
            sync.add_bytes("assets/ok.txt", b"ok".to_vec()).unwrap();
            assert!(
                sync.commit(&[]).is_err(),
                "prune_untracked_tree must surface WalkDir traversal errors instead of returning Ok"
            );
        }

        let mut restore = fs::metadata(&locked_dir).unwrap().permissions();
        restore.set_mode(0o755);
        fs::set_permissions(&locked_dir, restore).unwrap();
        let _ = fs::remove_dir_all(&root);
    }
}
