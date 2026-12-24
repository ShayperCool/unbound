//! Content-hash-keyed incremental build cache and surgical directory sync primitives for
//! `unbound build ios` (`--export-xcode`, macOS native builds, and `--build-exported-libs`).
//!
//! Every cache key incorporates an explicit format version plus blake3 hashes of all input bytes
//! (never mtime-only checks). Output staging preserves exact mtimes of unchanged files so Xcode
//! (`xcodebuild`) and CocoaPods avoid unnecessary recompilation, relinking, or `pod install`.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use walkdir::WalkDir;

/// Format version for persisted iOS incremental output-state manifests.
pub const IOS_INCREMENTAL_FORMAT_VERSION: u32 = 2;
/// Format version for cached post-Cecil-IL managed iOS script + plugin assemblies.
pub const IOS_MANAGED_CACHE_VERSION: u32 = 1;
/// Format version for cached macOS NativeAOT static library fingerprints.
pub const IOS_AOT_CACHE_VERSION: u32 = 2;
/// Format version for cached resized iOS AppIcon PNGs.
pub const IOS_ICON_CACHE_VERSION: u32 = 1;
/// Format version for cached simulator-retagged arm64 static plugin archives.
pub const IOS_RETAG_CACHE_VERSION: u32 = 1;

static ATOMIC_TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Root directory for iOS incremental build caches and output manifests inside `<project-data>`.
pub fn ios_build_root(project_unbound_dir: &Path) -> PathBuf {
    project_unbound_dir.join("ios-build")
}

/// Per-project content-addressed cache directory (`<project-data>/ios-build/cache`).
pub fn ios_cache_root(project_unbound_dir: &Path) -> PathBuf {
    ios_build_root(project_unbound_dir).join("cache")
}

/// Directory holding output-directory state manifests (`<project-data>/ios-build/manifests`).
pub fn ios_manifests_root(project_unbound_dir: &Path) -> PathBuf {
    ios_build_root(project_unbound_dir).join("manifests")
}

/// Wipes all iOS incremental build caches (including legacy texture/model cache directories)
/// under `<project-data>`.
pub fn wipe_ios_build_caches(project_unbound_dir: &Path) -> Result<()> {
    for subdir in ["ios-build", "ios-texture-cache", "ios-model-cache"] {
        let p = project_unbound_dir.join(subdir);
        if p.exists() {
            fs::remove_dir_all(&p)
                .with_context(|| format!("removing iOS build cache {}", p.display()))?;
        }
    }
    Ok(())
}

/// Computes the lowercase hex blake3 digest of an in-memory byte slice.
pub fn blake3_hex(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

/// Computes the lowercase hex blake3 digest of a file on disk using streaming reads.
pub fn blake3_file_hex(path: &Path) -> Result<String> {
    let mut file =
        fs::File::open(path).with_context(|| format!("opening {} for hashing", path.display()))?;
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
    match fs::File::open(path) {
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
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            hasher.update(&[0u8]);
        }
        Err(err) => {
            return Err(err).with_context(|| format!("opening {} for hashing", path.display()));
        }
    }
    Ok(())
}

/// Computes a deterministic blake3 hex digest over every file and symlink under `dir`.
pub fn hash_dir_contents(dir: &Path, skip_meta: bool) -> Result<String> {
    hash_dir_contents_excluding(dir, skip_meta, &[])
}

/// Computes a deterministic blake3 hex digest over every file and symlink under `dir`,
/// skipping any subdirectory whose component name matches `exclude_dir_names` (e.g. `["bin", "obj"]`).
pub fn hash_dir_contents_excluding(
    dir: &Path,
    skip_meta: bool,
    exclude_dir_names: &[&str],
) -> Result<String> {
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"unbound-ios-dir-hash\0");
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

fn temp_sibling_path(dest: &Path) -> PathBuf {
    let seq = ATOMIC_TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let fname = dest
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("unbound");
    let tmp_name = format!(".{fname}.tmp.{}.{seq}", std::process::id());
    match dest.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(tmp_name),
        _ => PathBuf::from(tmp_name),
    }
}

/// Writes `bytes` to `dest` atomically via a sibling temp file + rename.
pub fn write_file_atomic(dest: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = dest.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .with_context(|| format!("creating parent directory {}", parent.display()))?;
    }
    let tmp = temp_sibling_path(dest);
    if let Err(err) = fs::write(&tmp, bytes) {
        let _ = fs::remove_file(&tmp);
        return Err(err).with_context(|| format!("writing temp file {}", tmp.display()));
    }
    if dest.symlink_metadata().is_ok_and(|m| m.is_dir()) {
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
    write_file_atomic(dest, bytes)?;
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

/// Copies `src` to `dest` atomically ONLY when `dest` does not exist, differs in size/blake3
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

    if let Some(parent) = dest.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    let tmp = temp_sibling_path(dest);
    if let Err(err) = fs::copy(src, &tmp) {
        let _ = fs::remove_file(&tmp);
        return Err(err)
            .with_context(|| format!("copying {} -> {}", src.display(), dest.display()));
    }
    if dest.symlink_metadata().is_ok_and(|m| m.is_dir()) {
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
    Ok(true)
}

/// Syncs `cached_src` into `dest` using the precomputed `expected_blake3` of `cached_src`.
/// If `dest` already exists as a regular file with matching blake3 hash, skips reading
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
    if let Some(parent) = dest.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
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
        .collect::<std::io::Result<Vec<_>>>()?;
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

/// Removes a file or symlink if it exists. Returns `Ok(true)` if removed.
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
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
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

/// Persisted incremental build state for one iOS output directory, stored under
/// `<project-data>/ios-build/manifests/` (outside the exported Xcode directory).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct IosOutputState {
    pub format_version: u32,
    pub sdk: String,
    pub configuration: String,
    pub product_name: String,
    pub bundle_identifier: String,
    pub deployment_target: String,
    #[serde(default)]
    pub podfile_fingerprint: Option<String>,
    #[serde(default)]
    pub raw_pbxproj_blake3: Option<String>,
    #[serde(default)]
    pub integrated_pbxproj_blake3: Option<String>,
    #[serde(default)]
    pub exported_managed_fingerprint: Option<String>,
    #[serde(default)]
    pub fallback_bundle_icons: BTreeSet<String>,
}

impl IosOutputState {
    pub fn manifest_path(project_unbound_dir: &Path, out_dir: &Path) -> PathBuf {
        let canon = fs::canonicalize(out_dir).unwrap_or_else(|_| out_dir.to_path_buf());
        let key = blake3_hex(canon.to_string_lossy().as_bytes());
        ios_manifests_root(project_unbound_dir).join(format!("{key}.json"))
    }

    pub fn load(project_unbound_dir: &Path, out_dir: &Path) -> Option<Self> {
        let path = Self::manifest_path(project_unbound_dir, out_dir);
        let text = fs::read_to_string(path).ok()?;
        let state: Self = serde_json::from_str(&text).ok()?;
        (state.format_version == IOS_INCREMENTAL_FORMAT_VERSION).then_some(state)
    }

    pub fn save(&self, project_unbound_dir: &Path, out_dir: &Path) -> Result<()> {
        let path = Self::manifest_path(project_unbound_dir, out_dir);
        let json = serde_json::to_string_pretty(self)?;
        let _ = write_str_if_changed(&path, &json)?;
        Ok(())
    }
}

/// Persisted NativeAOT static library fingerprint for skipping redundant `dotnet publish`
/// invocations on macOS (`build_managed_ios_aot` and `build_exported_ios_libs`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct IosAotFingerprint {
    pub format_version: u32,
    pub input_hash: String,
    pub managed_lib_blake3: String,
    pub bootstrap_lib_blake3: String,
}

impl IosAotFingerprint {
    pub fn load(path: &Path) -> Option<Self> {
        let text = fs::read_to_string(path).ok()?;
        let fp: Self = serde_json::from_str(&text).ok()?;
        (fp.format_version == IOS_AOT_CACHE_VERSION).then_some(fp)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let json = serde_json::to_string_pretty(self)?;
        let _ = write_str_if_changed(path, &json)?;
        Ok(())
    }

    /// Returns `true` iff `input_hash` matches and both output static archives exist on disk
    /// with blake3 digests matching this fingerprint.
    pub fn matches_outputs(&self, expected_input_hash: &str, libs_dir: &Path) -> bool {
        if self.format_version != IOS_AOT_CACHE_VERSION || self.input_hash != expected_input_hash {
            return false;
        }
        let managed = libs_dir.join("libunbound_managed.a");
        let bootstrap = libs_dir.join("libunbound_managed_bootstrap.a");
        matches!(blake3_file_hex(&managed), Ok(h) if h == self.managed_lib_blake3)
            && matches!(blake3_file_hex(&bootstrap), Ok(h) if h == self.bootstrap_lib_blake3)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;
    use std::time::Duration;

    fn temp_test_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "unbound_ios_inc_{tag}_{}_{}",
            std::process::id(),
            ATOMIC_TMP_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn write_bytes_if_changed_preserves_mtime_when_identical_and_updates_on_change() {
        let dir = temp_test_dir("write_if_changed");
        let file = dir.join("project.pbxproj");

        assert!(write_str_if_changed(&file, "hello world").unwrap());
        let m1 = fs::metadata(&file).unwrap().modified().unwrap();

        thread::sleep(Duration::from_millis(25));
        assert!(!write_str_if_changed(&file, "hello world").unwrap());
        let m2 = fs::metadata(&file).unwrap().modified().unwrap();
        assert_eq!(m1, m2, "unchanged write must preserve exact mtime");

        thread::sleep(Duration::from_millis(25));
        assert!(write_str_if_changed(&file, "hello changed").unwrap());
        let m3 = fs::metadata(&file).unwrap().modified().unwrap();
        assert_ne!(m2, m3, "changed write must update file");
        assert_eq!(fs::read_to_string(&file).unwrap(), "hello changed");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn copy_file_if_changed_preserves_mtime_and_detects_same_length_edit() {
        let dir = temp_test_dir("copy_if_changed");
        let src = dir.join("src.bin");
        let dst = dir.join("dst.bin");
        fs::write(&src, b"ABCDEFGH").unwrap();

        assert!(copy_file_if_changed(&src, &dst).unwrap());
        let m1 = fs::metadata(&dst).unwrap().modified().unwrap();

        thread::sleep(Duration::from_millis(25));
        assert!(!copy_file_if_changed(&src, &dst).unwrap());
        let m2 = fs::metadata(&dst).unwrap().modified().unwrap();
        assert_eq!(m1, m2);

        // Same byte length, different content — must detect via blake3 and overwrite!
        thread::sleep(Duration::from_millis(25));
        fs::write(&src, b"ABCDWXYZ").unwrap();
        assert!(copy_file_if_changed(&src, &dst).unwrap());
        let m3 = fs::metadata(&dst).unwrap().modified().unwrap();
        assert_ne!(m2, m3);
        assert_eq!(fs::read(&dst).unwrap(), b"ABCDWXYZ");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sync_dir_exact_preserves_unchanged_mtimes_and_prunes_deleted_files() {
        let dir = temp_test_dir("sync_dir_exact");
        let src = dir.join("src");
        let dst = dir.join("dst");
        fs::create_dir_all(src.join("sub")).unwrap();
        fs::write(src.join("keep.txt"), b"keep").unwrap();
        fs::write(src.join("sub/remove_me.txt"), b"bye").unwrap();
        fs::write(src.join("keep.txt.meta"), b"meta").unwrap();

        let s1 = sync_dir_exact(&src, &dst, true).unwrap();
        assert_eq!(s1.files_written, 2);
        assert_eq!(s1.files_pruned, 0);
        assert!(!dst.join("keep.txt.meta").exists());

        let keep_m1 = fs::metadata(dst.join("keep.txt"))
            .unwrap()
            .modified()
            .unwrap();
        thread::sleep(Duration::from_millis(25));

        fs::remove_file(src.join("sub/remove_me.txt")).unwrap();
        let s2 = sync_dir_exact(&src, &dst, true).unwrap();
        assert_eq!(s2.files_written, 0);
        assert_eq!(s2.files_unchanged, 1);
        assert_eq!(s2.files_pruned, 1);
        assert!(!dst.join("sub/remove_me.txt").exists());
        assert!(!dst.join("sub").exists(), "empty subdir should be pruned");

        let keep_m2 = fs::metadata(dst.join("keep.txt"))
            .unwrap()
            .modified()
            .unwrap();
        assert_eq!(keep_m1, keep_m2, "unchanged file mtime must be preserved");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn aot_fingerprint_validates_both_hash_and_archive_bytes() {
        let dir = temp_test_dir("aot_fp");
        let libs = dir.join("Libraries");
        fs::create_dir_all(&libs).unwrap();
        let managed = libs.join("libunbound_managed.a");
        let boot = libs.join("libunbound_managed_bootstrap.a");
        fs::write(&managed, b"managed-archive-v1").unwrap();
        fs::write(&boot, b"bootstrap-archive-v1").unwrap();

        let fp = IosAotFingerprint {
            format_version: IOS_AOT_CACHE_VERSION,
            input_hash: "input-hash-1".into(),
            managed_lib_blake3: blake3_hex(b"managed-archive-v1"),
            bootstrap_lib_blake3: blake3_hex(b"bootstrap-archive-v1"),
        };
        let fp_path = dir.join("aot-fp.json");
        fp.save(&fp_path).unwrap();

        let loaded = IosAotFingerprint::load(&fp_path).unwrap();
        assert!(loaded.matches_outputs("input-hash-1", &libs));
        assert!(!loaded.matches_outputs("input-hash-2", &libs));

        // Corrupting the staged archive invalidates the match even if input_hash matches.
        fs::write(&managed, b"tampered").unwrap();
        assert!(!loaded.matches_outputs("input-hash-1", &libs));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sync_dir_exact_handles_file_to_dir_and_dir_to_file_transitions() {
        let dir = temp_test_dir("type_transitions");
        let src = dir.join("src");
        let dst = dir.join("dst");
        fs::create_dir_all(&src).unwrap();
        fs::write(src.join("node"), b"file-content").unwrap();

        sync_dir_exact(&src, &dst, false).unwrap();
        assert!(dst.join("node").is_file());

        // Replace file with directory of the same name.
        fs::remove_file(src.join("node")).unwrap();
        fs::create_dir_all(src.join("node")).unwrap();
        fs::write(src.join("node/child.txt"), b"inside-dir").unwrap();
        sync_dir_exact(&src, &dst, false).unwrap();
        assert!(dst.join("node").is_dir());
        assert_eq!(fs::read(dst.join("node/child.txt")).unwrap(), b"inside-dir");

        // Replace directory back with regular file of the same name.
        fs::remove_dir_all(src.join("node")).unwrap();
        fs::write(src.join("node"), b"back-to-file").unwrap();
        sync_dir_exact(&src, &dst, false).unwrap();
        assert!(dst.join("node").is_file());
        assert_eq!(fs::read(dst.join("node")).unwrap(), b"back-to-file");

        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn write_executable_if_changed_reports_mode_repair_as_changed() {
        use std::os::unix::fs::PermissionsExt;

        let dir = temp_test_dir("exec_mode");
        let script = dir.join("run.sh");
        assert!(write_executable_if_changed(&script, "#!/bin/sh\necho hi\n").unwrap());
        assert!(!write_executable_if_changed(&script, "#!/bin/sh\necho hi\n").unwrap());

        // Strip executable bit without changing contents: helper must restore 0o755 and return true.
        let mut perms = fs::metadata(&script).unwrap().permissions();
        perms.set_mode(0o644);
        fs::set_permissions(&script, perms).unwrap();

        assert!(write_executable_if_changed(&script, "#!/bin/sh\necho hi\n").unwrap());
        let mode = fs::metadata(&script).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o755);
        assert!(!write_executable_if_changed(&script, "#!/bin/sh\necho hi\n").unwrap());

        let _ = fs::remove_dir_all(&dir);
    }
}
