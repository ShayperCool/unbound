//! Content-hash-keyed incremental build cache and surgical directory sync primitives for
//! `unbound build ios` (`--export-xcode`, macOS native builds, and `--build-exported-libs`).
//!
//! Every cache key incorporates an explicit format version plus blake3 hashes of all input bytes
//! (never mtime-only checks). Output staging preserves exact mtimes of unchanged files so Xcode
//! (`xcodebuild`) and CocoaPods avoid unnecessary recompilation, relinking, or `pod install`.

#[cfg(unix)]
pub use crate::incremental::sync_symlink_if_changed;
pub use crate::incremental::{
    SyncDirStats, blake3_file_hex, blake3_hex, copy_file_if_changed, hash_file_into,
    hash_len_prefixed, hash_str, prune_directory_to_expected, remove_dir_if_exists,
    remove_file_if_exists, sync_dir_exact, sync_dir_into_expected, sync_file_from_cache_if_changed,
    write_bytes_if_changed, write_executable_if_changed,
    write_file_atomic_replacing_dir as write_file_atomic, write_str_if_changed,
};
use crate::incremental::{load_versioned_json, manifest_path_for_root, save_json_if_changed};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

/// Format version for persisted iOS incremental output-state manifests.
pub const IOS_INCREMENTAL_FORMAT_VERSION: u32 = 2;
/// Format version for cached post-Cecil-IL managed iOS script + plugin assemblies.
pub const IOS_MANAGED_CACHE_VERSION: u32 = 1;
/// Format version for cached macOS NativeAOT static library fingerprints.
pub const IOS_AOT_CACHE_VERSION: u32 = 3;
/// Format version for cached resized iOS AppIcon PNGs.
pub const IOS_ICON_CACHE_VERSION: u32 = 1;
/// Format version for cached simulator-retagged arm64 static plugin archives.
pub const IOS_RETAG_CACHE_VERSION: u32 = 1;

const IOS_DIR_HASH_DOMAIN: &[u8] = b"unbound-ios-dir-hash\0";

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
    crate::incremental::hash_dir_contents_tagged(
        dir,
        IOS_DIR_HASH_DOMAIN,
        skip_meta,
        exclude_dir_names,
    )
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
        manifest_path_for_root(
            &ios_manifests_root(project_unbound_dir),
            out_dir,
            true,
            None,
        )
    }

    pub fn load(project_unbound_dir: &Path, out_dir: &Path) -> Option<Self> {
        let path = Self::manifest_path(project_unbound_dir, out_dir);
        load_versioned_json(&path, |s: &Self| {
            s.format_version == IOS_INCREMENTAL_FORMAT_VERSION
        })
    }

    pub fn save(&self, project_unbound_dir: &Path, out_dir: &Path) -> Result<()> {
        let path = Self::manifest_path(project_unbound_dir, out_dir);
        let _ = save_json_if_changed(&path, self, true)?;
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
        load_versioned_json(path, |fp: &Self| fp.format_version == IOS_AOT_CACHE_VERSION)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let _ = save_json_if_changed(path, self, true)?;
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
            "unbound_ios_inc_{tag}_{}",
            crate::incremental::unique_tmp_suffix()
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
