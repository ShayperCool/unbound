//! Shared content-hash incremental build primitives across Android, iOS, and Desktop targets.
//!
//! Provides deterministic BLAKE3 hashing/fingerprinting, atomic temp-file writes and copies,
//! change-detecting file and directory sync, versioned JSON manifest load/save, content-addressed
//! cache publication, and stale-entry / empty-directory pruning.
//!
//! Platform-specific incremental modules (`android_incremental`, `desktop_incremental`,
//! `ios_incremental`) retain their own cache version constants, cache key formulas, and platform
//! layout/session types on top of these primitives.

use anyhow::{Context, Result, bail};
use rayon::prelude::*;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::collections::{BTreeSet, HashMap};
use std::fs::{self, File};
use std::io::{self, Read, Seek};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::UNIX_EPOCH;
use walkdir::WalkDir;

static ATOMIC_TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Returns a process- and thread-unique suffix (`<pid>.<seq>`) for temporary files and
/// directories created inside parallel build stages or concurrent processes.
pub fn unique_tmp_suffix() -> String {
    format!(
        "{}.{}",
        std::process::id(),
        ATOMIC_TMP_COUNTER.fetch_add(1, Ordering::Relaxed)
    )
}

/// Returns a unique hidden sibling temporary path next to `dest`.
pub fn temp_sibling_path(dest: &Path) -> PathBuf {
    let fname = dest
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("unbound");
    let tmp_name = format!(".{fname}.tmp.{}", unique_tmp_suffix());
    match dest.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(tmp_name),
        _ => PathBuf::from(tmp_name),
    }
}

// =============================================================================
// BLAKE3 Hashing & Fingerprinting
// =============================================================================

/// Computes the lowercase hex BLAKE3 digest of an in-memory byte slice.
pub fn blake3_hex(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

/// Computes the lowercase hex BLAKE3 digest of a file on disk using 64 KiB streaming reads.
pub fn blake3_file_hex(path: &Path) -> Result<String> {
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

/// Computes BLAKE3 hex digests for a list of unique file paths in parallel.
pub fn hash_files_parallel(paths: &[PathBuf]) -> HashMap<PathBuf, String> {
    let unique: BTreeSet<&PathBuf> = paths.iter().collect();
    let unique_vec: Vec<&PathBuf> = unique.into_iter().collect();
    unique_vec
        .into_par_iter()
        .filter_map(|p| blake3_file_hex(p).ok().map(|h| (p.clone(), h)))
        .collect()
}

/// Updates a `blake3::Hasher` with length-prefixed bytes so adjacent fields cannot collide.
pub fn hash_len_prefixed(hasher: &mut blake3::Hasher, bytes: &[u8]) {
    hasher.update(&(bytes.len() as u64).to_le_bytes());
    hasher.update(bytes);
}

/// Updates a `blake3::Hasher` with a length-prefixed UTF-8 string.
pub fn hash_str(hasher: &mut blake3::Hasher, s: &str) {
    hash_len_prefixed(hasher, s.as_bytes());
}

/// Streams a file's presence and contents into a `blake3::Hasher` with length framing.
pub fn hash_file_into(hasher: &mut blake3::Hasher, path: &Path) -> Result<()> {
    match File::open(path) {
        Ok(mut file) => {
            hasher.update(&[1u8]);
            let mut file_hasher = blake3::Hasher::new();
            let mut buf = [0u8; 64 * 1024];
            let mut total: u64 = 0;
            loop {
                let n = file
                    .read(&mut buf)
                    .with_context(|| format!("reading {} for hashing", path.display()))?;
                if n == 0 {
                    break;
                }
                file_hasher.update(&buf[..n]);
                total += n as u64;
            }
            hasher.update(&total.to_le_bytes());
            hasher.update(file_hasher.finalize().as_bytes());
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            hasher.update(&[0u8]);
        }
        Err(err) => {
            return Err(err).with_context(|| format!("opening {} for hashing", path.display()));
        }
    }
    Ok(())
}

/// Computes a deterministic BLAKE3 hex digest over every file and symlink under `dir`,
/// domain-separated by `domain_tag` and skipping any subdirectory whose component name
/// matches `exclude_dir_names` (e.g. `["bin", "obj"]`).
pub fn hash_dir_contents_tagged(
    dir: &Path,
    domain_tag: &[u8],
    skip_meta: bool,
    exclude_dir_names: &[&str],
) -> Result<String> {
    let mut hasher = blake3::Hasher::new();
    hasher.update(domain_tag);
    if !dir.is_dir() {
        hasher.update(&[0u8]);
        return Ok(hasher.finalize().to_hex().to_string());
    }
    hasher.update(&[1u8]);
    let mut entries: Vec<(String, PathBuf, fs::FileType)> = Vec::new();
    let walker = WalkDir::new(dir).into_iter().filter_entry(|entry| {
        if entry.path() == dir {
            return true;
        }
        if entry.file_type().is_dir()
            && !exclude_dir_names.is_empty()
            && let Some(name) = entry.file_name().to_str()
            && exclude_dir_names.contains(&name)
        {
            return false;
        }
        true
    });
    for entry in walker.filter_map(|e| e.ok()) {
        let p = entry.path();
        if p == dir {
            continue;
        }
        let Ok(rel) = p.strip_prefix(dir) else {
            continue;
        };
        if skip_meta
            && rel.components().any(|c| {
                c.as_os_str()
                    .to_str()
                    .is_some_and(|n| n.ends_with(".meta") || n == ".DS_Store")
            })
        {
            continue;
        }
        let ft = entry.file_type();
        if ft.is_file() || ft.is_symlink() {
            let rel_norm = rel.to_string_lossy().replace('\\', "/");
            entries.push((rel_norm, p.to_path_buf(), ft));
        }
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    hasher.update(&(entries.len() as u64).to_le_bytes());
    for (rel_norm, p, ft) in entries {
        hash_str(&mut hasher, &rel_norm);
        if ft.is_symlink() {
            hasher.update(&[2u8]);
            let target = fs::read_link(&p).unwrap_or_default();
            hash_str(&mut hasher, &target.to_string_lossy());
        } else {
            hash_file_into(&mut hasher, &p)?;
        }
    }
    Ok(hasher.finalize().to_hex().to_string())
}

/// Computes a deterministic BLAKE3 fingerprint of all `.dll` files directly inside `dir`.
pub fn fingerprint_dll_directory(dir: &Path) -> Result<String> {
    if !dir.is_dir() {
        return Ok(String::new());
    }
    let mut entries: Vec<(String, PathBuf)> = fs::read_dir(dir)
        .with_context(|| format!("reading DLL directory {}", dir.display()))?
        .filter_map(|e| {
            let p = e.ok()?.path();
            if !p.is_file() {
                return None;
            }
            let name = p.file_name()?.to_str()?.to_string();
            if !name.to_ascii_lowercase().ends_with(".dll") {
                return None;
            }
            Some((name, p))
        })
        .collect();
    entries.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    let paths: Vec<PathBuf> = entries.iter().map(|(_, p)| p.clone()).collect();
    let hashes = hash_files_parallel(&paths);
    let mut h = blake3::Hasher::new();
    for (name, p) in entries {
        h.update(name.as_bytes());
        h.update(b"\0");
        if let Some(digest) = hashes.get(&p) {
            h.update(digest.as_bytes());
        }
        h.update(b"\0");
    }
    Ok(h.finalize().to_hex().to_string())
}

/// Computes a deterministic BLAKE3 digest over a sorted sequence of `(rel_path, content_hash)`
/// entries prefixed by `version`.
pub fn hash_tree_entries<'a>(
    version: u32,
    entries: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> String {
    let mut hasher = blake3::Hasher::new();
    hasher.update(&version.to_le_bytes());
    for (rel, hash) in entries {
        hasher.update(&(rel.len() as u64).to_le_bytes());
        hasher.update(rel.as_bytes());
        hasher.update(b"\0");
        hasher.update(hash.as_bytes());
        hasher.update(b"\n");
    }
    hasher.finalize().to_hex().to_string()
}

// =============================================================================
// File Metadata & Permissions
// =============================================================================

/// Extracts a file's modification time in nanoseconds since `UNIX_EPOCH` (`0` if unavailable).
pub fn mtime_nanos_u128(meta: &fs::Metadata) -> u128 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

/// Extracts a file's modification time in nanoseconds since `UNIX_EPOCH` as `i128` (`0` on error).
pub fn mtime_nanos_i128(meta: &fs::Metadata) -> i128 {
    mtime_nanos_u128(meta) as i128
}

/// Returns whether any Unix execute bit is set on `meta` (always `false` on non-Unix).
pub fn metadata_is_executable(meta: &fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        (meta.permissions().mode() & 0o111) != 0
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        false
    }
}

/// Sets Unix permissions on `path` to `0o755` (no-op on non-Unix).
pub fn set_file_executable(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(path)?.permissions();
        perms.set_mode(0o755);
        fs::set_permissions(path, perms)?;
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}

/// Prepares `abs_dest` for overwrite when an existing path is a directory, symlink, read-only file,
/// or (on Unix) an executable file being replaced by a non-executable one.
pub fn prepare_dest_for_overwrite(abs_dest: &Path, drop_exec: bool) -> Result<()> {
    let Ok(meta) = fs::symlink_metadata(abs_dest) else {
        return Ok(());
    };
    if meta.file_type().is_dir() {
        fs::remove_dir_all(abs_dest).with_context(|| {
            format!(
                "removing existing directory at destination file {}",
                abs_dest.display()
            )
        })?;
        return Ok(());
    }
    let needs_remove = meta.file_type().is_symlink()
        || meta.permissions().readonly()
        || (drop_exec && metadata_is_executable(&meta));
    if needs_remove {
        if !meta.file_type().is_symlink() && meta.permissions().readonly() {
            let mut perms = meta.permissions();
            #[allow(clippy::permissions_set_readonly_false)]
            perms.set_readonly(false);
            let _ = fs::set_permissions(abs_dest, perms);
        }
        fs::remove_file(abs_dest).with_context(|| {
            format!(
                "removing existing destination {} before overwrite",
                abs_dest.display()
            )
        })?;
    }
    Ok(())
}

// =============================================================================
// Atomic File Writes, Copies & Content-Addressed Cache Publication
// =============================================================================

fn ensure_parent_dir(dest: &Path) -> Result<()> {
    if let Some(parent) = dest.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .with_context(|| format!("creating parent directory {}", parent.display()))?;
    }
    Ok(())
}

fn write_file_atomic_impl(dest: &Path, bytes: &[u8], replace_dir: bool) -> Result<()> {
    ensure_parent_dir(dest)?;
    let tmp = temp_sibling_path(dest);
    if let Err(err) = fs::write(&tmp, bytes) {
        let _ = fs::remove_file(&tmp);
        return Err(err).with_context(|| format!("writing temp file {}", tmp.display()));
    }
    if replace_dir && dest.symlink_metadata().is_ok_and(|m| m.is_dir()) {
        let _ = fs::remove_dir_all(dest);
    }
    if let Err(err) = fs::rename(&tmp, dest) {
        let _ = fs::remove_file(&tmp);
        return Err(err).with_context(|| {
            format!("renaming temp file {} -> {}", tmp.display(), dest.display())
        });
    }
    Ok(())
}

/// Writes `bytes` to `dest` atomically via a unique sibling temp file and rename.
pub fn write_file_atomic(dest: &Path, bytes: &[u8]) -> Result<()> {
    write_file_atomic_impl(dest, bytes, false)
}

/// Writes `bytes` to `dest` atomically via a unique sibling temp file and rename, removing an
/// existing directory at `dest` if present.
pub fn write_file_atomic_replacing_dir(dest: &Path, bytes: &[u8]) -> Result<()> {
    write_file_atomic_impl(dest, bytes, true)
}

fn copy_file_atomic_impl(src: &Path, dest: &Path, replace_dir: bool) -> Result<()> {
    ensure_parent_dir(dest)?;
    let tmp = temp_sibling_path(dest);
    if let Err(err) = fs::copy(src, &tmp) {
        let _ = fs::remove_file(&tmp);
        return Err(err)
            .with_context(|| format!("copying {} -> {}", src.display(), dest.display()));
    }
    if replace_dir && dest.symlink_metadata().is_ok_and(|m| m.is_dir()) {
        let _ = fs::remove_dir_all(dest);
    }
    if let Err(err) = fs::rename(&tmp, dest) {
        let _ = fs::remove_file(&tmp);
        return Err(err).with_context(|| {
            format!(
                "renaming staged copy {} -> {}",
                tmp.display(),
                dest.display()
            )
        });
    }
    Ok(())
}

/// Copies `src` to `dest` atomically via a unique sibling temp file and rename.
pub fn atomic_copy_file(src: &Path, dest: &Path) -> Result<()> {
    copy_file_atomic_impl(src, dest, false)
}

/// Copies `src` to `dest` atomically via a unique sibling temp file and rename, removing an
/// existing directory at `dest` if present.
pub fn atomic_copy_file_replacing_dir(src: &Path, dest: &Path) -> Result<()> {
    copy_file_atomic_impl(src, dest, true)
}

/// Writes `bytes` to an immutable, content-addressed cache file `dest` atomically, tolerating a
/// concurrent writer publishing the exact same key.
pub fn write_cache_bytes_atomic(dest: &Path, bytes: &[u8]) -> Result<()> {
    ensure_parent_dir(dest)?;
    let tmp = temp_sibling_path(dest);
    if let Err(err) = fs::write(&tmp, bytes) {
        let _ = fs::remove_file(&tmp);
        return Err(err).with_context(|| format!("writing temporary file {}", tmp.display()));
    }
    publish_cache_file_atomic(&tmp, dest)
}

/// Publishes a temporary file `tmp_file` into content-addressed `cache_file` atomically without
/// pre-deleting an existing valid cache file.
pub fn publish_cache_file_atomic(tmp_file: &Path, cache_file: &Path) -> Result<()> {
    if let Err(err) = fs::rename(tmp_file, cache_file) {
        let _ = fs::remove_file(tmp_file);
        if cache_file.is_file() {
            return Ok(());
        }
        return Err(err).with_context(|| {
            format!(
                "publishing cache file {} -> {}",
                tmp_file.display(),
                cache_file.display()
            )
        });
    }
    Ok(())
}

/// Publishes a populated temporary directory `work_dir` into content-addressed `entry_dir`
/// without pre-deleting a valid concurrent entry.
///
/// If `rename` fails because `entry_dir` already exists and contains `sentinel_file`, the
/// concurrent winner is preserved and `work_dir` is discarded. If `entry_dir` exists but is
/// incomplete (missing `sentinel_file`), it is removed and publication is retried once.
pub fn publish_cache_dir_atomic(
    work_dir: &Path,
    entry_dir: &Path,
    sentinel_file: &str,
) -> Result<()> {
    match fs::rename(work_dir, entry_dir) {
        Ok(()) => Ok(()),
        Err(first_err) => {
            if entry_dir.join(sentinel_file).is_file() {
                let _ = fs::remove_dir_all(work_dir);
                return Ok(());
            }
            if entry_dir.exists() {
                let _ = fs::remove_dir_all(entry_dir);
            }
            if let Err(retry_err) = fs::rename(work_dir, entry_dir) {
                let _ = fs::remove_dir_all(work_dir);
                if entry_dir.join(sentinel_file).is_file() {
                    return Ok(());
                }
                bail!(
                    "failed to publish cache directory {} (initial: {first_err}; retry: {retry_err})",
                    entry_dir.display()
                );
            }
            Ok(())
        }
    }
}

// =============================================================================
// Change-Detecting File & Directory Sync Helpers
// =============================================================================

/// Writes `bytes` to `dest` ONLY when `dest` does not exist or its contents differ.
/// Preserves the exact mtime and inode of `dest` when unchanged.
/// Returns `Ok(true)` if `dest` was written, `Ok(false)` if skipped.
pub fn write_bytes_if_changed(dest: &Path, bytes: &[u8]) -> Result<bool> {
    if let Ok(meta) = fs::symlink_metadata(dest)
        && meta.file_type().is_file()
        && meta.len() == bytes.len() as u64
    {
        if bytes.len() <= 4 * 1024 * 1024 {
            if let Ok(existing) = fs::read(dest)
                && existing == bytes
            {
                return Ok(false);
            }
        } else if let Ok(existing_hash) = blake3_file_hex(dest)
            && existing_hash == blake3_hex(bytes)
        {
            return Ok(false);
        }
    }
    write_file_atomic_replacing_dir(dest, bytes)?;
    Ok(true)
}

/// Writes UTF-8 `text` to `dest` only when changed, preserving mtime on no-op.
pub fn write_str_if_changed(dest: &Path, text: &str) -> Result<bool> {
    write_bytes_if_changed(dest, text.as_bytes())
}

/// Writes an executable script to `dest` only when contents or Unix `0o755` permissions differ.
pub fn write_executable_if_changed(dest: &Path, text: &str) -> Result<bool> {
    let mut changed = write_bytes_if_changed(dest, text.as_bytes())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let meta = fs::metadata(dest)?;
        let mode = meta.permissions().mode() & 0o777;
        if changed || mode != 0o755 {
            let mut perms = meta.permissions();
            perms.set_mode(0o755);
            fs::set_permissions(dest, perms)?;
            changed = true;
        }
    }
    Ok(changed)
}

/// Copies `src` to `dest` atomically ONLY when `dest` does not exist, differs in size/BLAKE3
/// content hash, or differs in Unix executable bit. Preserves `dest` mtime when unchanged.
pub fn copy_file_if_changed(src: &Path, dest: &Path) -> Result<bool> {
    let src_meta =
        fs::metadata(src).with_context(|| format!("reading metadata for {}", src.display()))?;
    if let Ok(dest_meta) = fs::symlink_metadata(dest)
        && dest_meta.file_type().is_file()
        && dest_meta.len() == src_meta.len()
    {
        let src_hash = blake3_file_hex(src)?;
        let dest_hash = blake3_file_hex(dest)?;
        if src_hash == dest_hash {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let src_exec = (src_meta.permissions().mode() & 0o111) != 0;
                let dest_exec = (dest_meta.permissions().mode() & 0o111) != 0;
                if src_exec != dest_exec {
                    let mut perms = dest_meta.permissions();
                    perms.set_mode(src_meta.permissions().mode() & 0o777);
                    fs::set_permissions(dest, perms)?;
                    return Ok(true);
                }
            }
            return Ok(false);
        }
    }

    atomic_copy_file_replacing_dir(src, dest)?;
    Ok(true)
}

/// Syncs `cached_src` into `dest` using the precomputed `expected_blake3` of `cached_src`.
/// If `dest` already exists as a regular file with matching BLAKE3 hash, skips reading
/// `cached_src` and preserves `dest`'s exact mtime.
pub fn sync_file_from_cache_if_changed(
    cached_src: &Path,
    dest: &Path,
    expected_blake3: &str,
) -> Result<bool> {
    if let Ok(dest_meta) = fs::symlink_metadata(dest)
        && dest_meta.file_type().is_file()
        && let Ok(dest_hash) = blake3_file_hex(dest)
        && dest_hash == expected_blake3
    {
        return Ok(false);
    }
    copy_file_if_changed(cached_src, dest)
}

/// Creates or updates a Unix symlink at `dest` pointing to `target` only if it does not already
/// match `target`, preserving mtime when unchanged.
#[cfg(unix)]
pub fn sync_symlink_if_changed(target: &Path, dest: &Path) -> Result<bool> {
    if let Ok(meta) = fs::symlink_metadata(dest) {
        if meta.file_type().is_symlink()
            && let Ok(existing_target) = fs::read_link(dest)
            && existing_target == target
        {
            return Ok(false);
        }
        if meta.is_dir() {
            fs::remove_dir_all(dest)?;
        } else {
            fs::remove_file(dest)?;
        }
    }
    ensure_parent_dir(dest)?;
    std::os::unix::fs::symlink(target, dest).with_context(|| {
        format!(
            "creating symlink {} -> {}",
            dest.display(),
            target.display()
        )
    })?;
    Ok(true)
}

/// Summary counters returned by surgical directory sync helpers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SyncDirStats {
    pub files_written: usize,
    pub files_unchanged: usize,
    pub files_pruned: usize,
}

/// Recursively copies `src` into `dst` using content-hash-skip (`copy_file_if_changed` and
/// symlink target comparison) and records every synced entry's relative path (relative to
/// `rel_base`) into `expected_rel_files`.
pub fn sync_dir_into_expected(
    src: &Path,
    dst: &Path,
    skip_meta: bool,
    expected_rel_files: &mut BTreeSet<PathBuf>,
    rel_base: &Path,
) -> Result<SyncDirStats> {
    let mut stats = SyncDirStats::default();
    if let Ok(meta) = fs::symlink_metadata(dst)
        && !meta.file_type().is_dir()
    {
        fs::remove_file(dst)
            .with_context(|| format!("replacing non-directory {} with directory", dst.display()))?;
    }
    fs::create_dir_all(dst)?;
    let mut entries: Vec<_> = fs::read_dir(src)
        .with_context(|| format!("reading directory {}", src.display()))?
        .collect::<io::Result<Vec<_>>>()?;
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let src_path = entry.path();
        let name = entry.file_name();
        if skip_meta
            && name
                .to_str()
                .is_some_and(|n| n.ends_with(".meta") || n == ".DS_Store")
        {
            continue;
        }
        let dst_path = dst.join(&name);
        let ft = entry.file_type()?;
        if ft.is_dir() {
            let sub = sync_dir_into_expected(
                &src_path,
                &dst_path,
                skip_meta,
                expected_rel_files,
                rel_base,
            )?;
            stats.files_written += sub.files_written;
            stats.files_unchanged += sub.files_unchanged;
        } else if ft.is_symlink() {
            #[cfg(unix)]
            {
                let target = fs::read_link(&src_path)?;
                let changed = sync_symlink_if_changed(&target, &dst_path)?;
                if changed {
                    stats.files_written += 1;
                } else {
                    stats.files_unchanged += 1;
                }
                if let Ok(rel) = dst_path.strip_prefix(rel_base) {
                    expected_rel_files.insert(rel.to_path_buf());
                }
            }
            #[cfg(not(unix))]
            {
                if src_path.is_dir() {
                    let sub = sync_dir_into_expected(
                        &src_path,
                        &dst_path,
                        skip_meta,
                        expected_rel_files,
                        rel_base,
                    )?;
                    stats.files_written += sub.files_written;
                    stats.files_unchanged += sub.files_unchanged;
                } else if src_path.is_file() {
                    let changed = copy_file_if_changed(&src_path, &dst_path)?;
                    if changed {
                        stats.files_written += 1;
                    } else {
                        stats.files_unchanged += 1;
                    }
                    if let Ok(rel) = dst_path.strip_prefix(rel_base) {
                        expected_rel_files.insert(rel.to_path_buf());
                    }
                }
            }
        } else if ft.is_file() {
            let changed = copy_file_if_changed(&src_path, &dst_path)?;
            if changed {
                stats.files_written += 1;
            } else {
                stats.files_unchanged += 1;
            }
            if let Ok(rel) = dst_path.strip_prefix(rel_base) {
                expected_rel_files.insert(rel.to_path_buf());
            }
        }
    }
    Ok(stats)
}

/// Surgically mirrors `src` into `dst` (preserving mtimes of unchanged files/symlinks and
/// pruning any stale files or directories no longer present in `src`).
pub fn sync_dir_exact(src: &Path, dst: &Path, skip_meta: bool) -> Result<SyncDirStats> {
    let mut expected = BTreeSet::new();
    let mut stats = sync_dir_into_expected(src, dst, skip_meta, &mut expected, dst)?;
    stats.files_pruned = prune_directory_to_expected(dst, &expected, false)?;
    Ok(stats)
}

// =============================================================================
// Path Normalization & Stale-Entry / Empty-Directory Pruning
// =============================================================================

/// Normalizes a non-empty relative path string to forward slashes, rejecting traversal (`..`),
/// root prefixes, non-UTF-8 components, and empty paths.
pub fn normalize_rel_str(rel: &str) -> Result<String> {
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

/// Normalizes a relative `Path` to forward slashes, rejecting traversal (`..`) and root prefixes.
pub fn normalize_rel_path(rel: &Path) -> Result<String> {
    let mut parts: Vec<String> = Vec::new();
    for comp in rel.components() {
        match comp {
            Component::Normal(s) => parts.push(s.to_string_lossy().into_owned()),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                bail!("unsafe relative path '{}'", rel.display());
            }
        }
    }
    Ok(parts.join("/"))
}

/// Returns whether normalized path `rel` equals or sits inside any normalized directory in
/// `preserve_norm`.
pub fn is_under_preserved(rel: &str, preserve_norm: &[String]) -> bool {
    preserve_norm
        .iter()
        .any(|p| rel == p || rel.starts_with(&format!("{p}/")))
}

/// Removes any non-directory file blocking an ancestor of `parent` under `root` outside
/// `preserve_norm`, incrementing `removed` for each removed file.
pub fn clear_blocking_file_ancestors(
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

/// Counts regular files recursively under `dir`.
pub fn count_files_under(dir: &Path) -> usize {
    WalkDir::new(dir)
        .into_iter()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file())
        .count()
}

/// Removes all direct child entries in `dir` whose file name is not in `keep_names`.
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

/// Removes empty directories from `dirs` deepest-first, skipping any directory in `keep_dirs`.
/// Returns the number of directories removed.
pub fn prune_empty_dirs_deepest_first(
    mut dirs: Vec<PathBuf>,
    keep_dirs: &BTreeSet<PathBuf>,
) -> usize {
    dirs.sort_by(|a, b| b.components().count().cmp(&a.components().count()));
    let mut removed = 0usize;
    for dir in dirs {
        if keep_dirs.contains(&dir) {
            continue;
        }
        if fs::read_dir(&dir).is_ok_and(|mut it| it.next().is_none())
            && fs::remove_dir(&dir).is_ok()
        {
            removed += 1;
        }
    }
    removed
}

/// Removes every file and symlink under `root` whose relative path is not in
/// `expected_rel_files`, then removes any resulting empty subdirectories.
/// Does not follow symlinks.
pub fn prune_directory_to_expected(
    root: &Path,
    expected_rel_files: &BTreeSet<PathBuf>,
    remove_root_if_empty: bool,
) -> Result<usize> {
    if !root.exists() {
        return Ok(0);
    }
    let mut pruned = 0usize;
    for entry in WalkDir::new(root)
        .contents_first(true)
        .follow_links(false)
        .into_iter()
        .filter_map(|e| e.ok())
    {
        let p = entry.path();
        if p == root {
            continue;
        }
        let Ok(rel) = p.strip_prefix(root) else {
            continue;
        };
        let ft = entry.file_type();
        if ft.is_file() || ft.is_symlink() {
            if !expected_rel_files.contains(rel) {
                fs::remove_file(p)
                    .with_context(|| format!("pruning stale file {}", p.display()))?;
                pruned += 1;
            }
        } else if ft.is_dir() {
            let is_empty = fs::read_dir(p)
                .map(|mut it| it.next().is_none())
                .unwrap_or(false);
            if is_empty {
                let _ = fs::remove_dir(p);
            }
        }
    }
    if remove_root_if_empty && expected_rel_files.is_empty() {
        let is_empty = fs::read_dir(root)
            .map(|mut it| it.next().is_none())
            .unwrap_or(false);
        if is_empty {
            let _ = fs::remove_dir(root);
        }
    }
    Ok(pruned)
}

/// Removes a file, symlink, or directory at `path` if it exists. Returns `Ok(true)` if removed.
pub fn remove_file_if_exists(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.is_dir() {
                fs::remove_dir_all(path)
                    .with_context(|| format!("removing stale directory {}", path.display()))?;
            } else {
                fs::remove_file(path)
                    .with_context(|| format!("removing stale file {}", path.display()))?;
            }
            Ok(true)
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(err).with_context(|| format!("inspecting {}", path.display())),
    }
}

/// Removes a directory if it exists. Returns `Ok(true)` if removed.
pub fn remove_dir_if_exists(path: &Path) -> Result<bool> {
    if path.exists() {
        fs::remove_dir_all(path)
            .with_context(|| format!("removing stale directory {}", path.display()))?;
        return Ok(true);
    }
    Ok(false)
}

// =============================================================================
// Manifest Load/Save, Cached Artifact Stamps & Binary Cache Payloads
// =============================================================================

/// Computes `<manifests_dir>/<blake3_hex(root)[..prefix]>.json` for a target output directory.
pub fn manifest_path_for_root(
    manifests_dir: &Path,
    root: &Path,
    canonicalize: bool,
    hash_prefix_len: Option<usize>,
) -> PathBuf {
    let resolved = if canonicalize {
        fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf())
    } else {
        root.to_path_buf()
    };
    let key = blake3_hex(resolved.to_string_lossy().as_bytes());
    let slice = match hash_prefix_len {
        Some(len) => &key[..len.min(key.len())],
        None => key.as_str(),
    };
    manifests_dir.join(format!("{slice}.json"))
}

/// Reads and deserializes a JSON manifest at `path`, returning `None` if missing, malformed, or
/// rejected by `is_valid` (e.g. a format-version check).
pub fn load_versioned_json<T: DeserializeOwned>(
    path: &Path,
    is_valid: impl FnOnce(&T) -> bool,
) -> Option<T> {
    let bytes = fs::read(path).ok()?;
    let parsed: T = serde_json::from_slice(&bytes).ok()?;
    is_valid(&parsed).then_some(parsed)
}

/// Serializes `value` as JSON and writes it atomically to `path`.
pub fn save_json_atomic<T: Serialize>(path: &Path, value: &T, pretty: bool) -> Result<()> {
    let bytes = if pretty {
        serde_json::to_vec_pretty(value)?
    } else {
        serde_json::to_vec(value)?
    };
    write_file_atomic(path, &bytes)
}

/// Serializes `value` as JSON and writes it atomically to `path` only when its contents changed.
pub fn save_json_if_changed<T: Serialize>(path: &Path, value: &T, pretty: bool) -> Result<bool> {
    let bytes = if pretty {
        serde_json::to_vec_pretty(value)?
    } else {
        serde_json::to_vec(value)?
    };
    write_bytes_if_changed(path, &bytes)
}

/// Reads a binary payload from `path` starting at `payload_offset`.
pub fn read_binary_payload_at(path: &Path, payload_offset: u64) -> Result<Vec<u8>> {
    let mut f = File::open(path)?;
    f.seek(io::SeekFrom::Start(payload_offset))?;
    let mut payload = Vec::new();
    f.read_to_end(&mut payload)?;
    Ok(payload)
}

/// Reads a binary payload from `path` starting at `payload_offset` and verifies that its exact
/// byte length matches `expected_len` and its BLAKE3 hex digest matches `expected_blake3`.
/// Returns `None` on any I/O error, truncation, trailing bytes, or bit-flip.
pub fn read_verified_binary_payload_at(
    path: &Path,
    payload_offset: u64,
    expected_len: u64,
    expected_blake3: &str,
) -> Option<Vec<u8>> {
    let mut f = File::open(path).ok()?;
    let file_len = f.metadata().ok()?.len();
    let actual_len = file_len.checked_sub(payload_offset)?;
    if actual_len != expected_len {
        return None;
    }
    f.seek(io::SeekFrom::Start(payload_offset)).ok()?;
    let cap = usize::try_from(expected_len).ok()?;
    let mut payload = Vec::with_capacity(cap);
    f.read_to_end(&mut payload).ok()?;
    if payload.len() as u64 != expected_len {
        return None;
    }
    if blake3_hex(&payload) != expected_blake3 {
        return None;
    }
    Some(payload)
}

/// Persisted input/output hash stamp for a cached built artifact.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CachedArtifactStamp {
    pub format_version: u32,
    pub input_hash: String,
    pub output_hash: String,
}

/// Checks if a cached artifact matches `format_version` and `input_hash` and is intact on disk.
/// If so, ensures `out_path` contains the exact same bytes (skipping copy if `out_path` already
/// matches) and returns `Ok(true)`.
pub fn try_reuse_cached_artifact(
    format_version: u32,
    stamp_path: &Path,
    cached_artifact_path: &Path,
    input_hash: &str,
    out_path: &Path,
) -> Result<bool> {
    let Some(stamp) = load_versioned_json::<CachedArtifactStamp>(stamp_path, |s| {
        s.format_version == format_version && s.input_hash == input_hash
    }) else {
        return Ok(false);
    };
    if !cached_artifact_path.is_file() {
        return Ok(false);
    }
    if blake3_file_hex(cached_artifact_path).ok().as_deref() != Some(stamp.output_hash.as_str()) {
        return Ok(false);
    }
    if out_path.is_file()
        && blake3_file_hex(out_path).ok().as_deref() == Some(stamp.output_hash.as_str())
    {
        return Ok(true);
    }
    atomic_copy_file(cached_artifact_path, out_path)?;
    Ok(true)
}

/// Persists a freshly built and verified artifact into the cache along with its input/output
/// BLAKE3 hashes.
pub fn store_cached_artifact(
    format_version: u32,
    stamp_path: &Path,
    cached_artifact_path: &Path,
    input_hash: &str,
    built_artifact_path: &Path,
) -> Result<()> {
    let output_hash = blake3_file_hex(built_artifact_path)?;
    if built_artifact_path != cached_artifact_path {
        atomic_copy_file(built_artifact_path, cached_artifact_path)?;
    }
    let stamp = CachedArtifactStamp {
        format_version,
        input_hash: input_hash.to_string(),
        output_hash,
    };
    save_json_atomic(stamp_path, &stamp, false)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_test_dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("unbound_shared_inc_{tag}_{}", unique_tmp_suffix()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn blake3_helpers_and_parallel_hashing_agree() {
        let dir = temp_test_dir("blake3");
        let a = dir.join("a.bin");
        let b = dir.join("b.bin");
        let payload_a = vec![0x3Cu8; 100_000];
        let payload_b = b"short-payload".to_vec();
        fs::write(&a, &payload_a).unwrap();
        fs::write(&b, &payload_b).unwrap();

        assert_eq!(blake3_file_hex(&a).unwrap(), blake3_hex(&payload_a));
        assert_eq!(blake3_file_hex(&b).unwrap(), blake3_hex(&payload_b));

        let map = hash_files_parallel(&[a.clone(), b.clone(), a.clone()]);
        assert_eq!(map.len(), 2);
        assert_eq!(map[&a], blake3_hex(&payload_a));
        assert_eq!(map[&b], blake3_hex(&payload_b));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_versioned_json_and_save_json_if_changed_round_trip() {
        #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
        struct SampleManifest {
            version: u32,
            label: String,
        }

        let dir = temp_test_dir("json_manifest");
        let path = dir.join("nested/manifest.json");
        let m1 = SampleManifest {
            version: 2,
            label: "alpha".into(),
        };

        assert!(save_json_if_changed(&path, &m1, true).unwrap());
        assert!(!save_json_if_changed(&path, &m1, true).unwrap());

        let loaded = load_versioned_json::<SampleManifest>(&path, |m| m.version == 2);
        assert_eq!(loaded, Some(m1));

        // Version mismatch returns None.
        assert!(load_versioned_json::<SampleManifest>(&path, |m| m.version == 3).is_none());

        // Corrupt JSON returns None.
        fs::write(&path, b"{not valid json").unwrap();
        assert!(load_versioned_json::<SampleManifest>(&path, |_| true).is_none());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn normalize_rel_helpers_reject_traversal_and_normalize_slashes() {
        assert_eq!(normalize_rel_str(r"a\b\.\c.txt").unwrap(), "a/b/c.txt");
        assert!(normalize_rel_str("").is_err());
        assert!(normalize_rel_str("../escape").is_err());
        assert!(normalize_rel_str("/abs/path").is_err());

        assert_eq!(normalize_rel_path(Path::new("a/./b")).unwrap(), "a/b");
        assert_eq!(normalize_rel_path(Path::new("")).unwrap(), "");
        assert!(normalize_rel_path(Path::new("../escape")).is_err());
        assert!(normalize_rel_path(Path::new("/abs/path")).is_err());
    }

    #[test]
    fn prune_empty_dirs_deepest_first_preserves_keep_dirs_and_collapses_nested_empty() {
        let dir = temp_test_dir("prune_dirs");
        let keep = dir.join("keep");
        let empty_nested = dir.join("a/b/c");
        let non_empty = dir.join("x/y");
        fs::create_dir_all(&keep).unwrap();
        fs::create_dir_all(&empty_nested).unwrap();
        fs::create_dir_all(&non_empty).unwrap();
        fs::write(non_empty.join("file.txt"), b"hi").unwrap();

        let keep_set = BTreeSet::from([keep.clone()]);
        let candidates = vec![
            keep.clone(),
            dir.join("a"),
            dir.join("a/b"),
            empty_nested.clone(),
            dir.join("x"),
            non_empty.clone(),
        ];
        let removed = prune_empty_dirs_deepest_first(candidates, &keep_set);
        assert_eq!(removed, 3);
        assert!(keep.is_dir());
        assert!(!dir.join("a").exists());
        assert!(non_empty.join("file.txt").is_file());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn read_binary_payload_at_reads_exact_slice_after_header() {
        let dir = temp_test_dir("bin_payload");
        let path = dir.join("entry.bin");
        fs::write(&path, b"HDR12345PAYLOAD_BYTES").unwrap();
        assert_eq!(read_binary_payload_at(&path, 8).unwrap(), b"PAYLOAD_BYTES");

        let expected_hash = blake3_hex(b"PAYLOAD_BYTES");
        assert_eq!(
            read_verified_binary_payload_at(&path, 8, 13, &expected_hash),
            Some(b"PAYLOAD_BYTES".to_vec())
        );
        // Truncated by 1 byte, truncated to 0 bytes, trailing byte, and 1-byte bit-flip all reject.
        fs::write(&path, b"HDR12345PAYLOAD_BYTE").unwrap();
        assert!(read_verified_binary_payload_at(&path, 8, 13, &expected_hash).is_none());
        fs::write(&path, b"HDR12345").unwrap();
        assert!(read_verified_binary_payload_at(&path, 8, 13, &expected_hash).is_none());
        assert_eq!(
            read_verified_binary_payload_at(&path, 8, 0, &blake3_hex(b"")),
            Some(Vec::new())
        );
        fs::write(&path, b"HDR12345PAYLOAD_BYTES!").unwrap();
        assert!(read_verified_binary_payload_at(&path, 8, 13, &expected_hash).is_none());
        fs::write(&path, b"HDR12345PAYLOAD_BYTEZ").unwrap();
        assert!(read_verified_binary_payload_at(&path, 8, 13, &expected_hash).is_none());

        let _ = fs::remove_dir_all(&dir);
    }
}
