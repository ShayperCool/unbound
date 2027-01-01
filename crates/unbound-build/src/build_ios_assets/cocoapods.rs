//! CocoaPods availability and local dependency checks for the iOS build.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;

/// Checks if every pod in `edm` is a local `:path` pod (allowing offline `pod install`).
pub fn all_pods_are_local(pods: &BTreeMap<String, crate::build_ios::IosPodSpec>) -> bool {
    !pods.is_empty() && pods.values().all(|p| p.path.is_some())
}

/// Locates the `pod` (CocoaPods) executable on PATH or standard macOS/Ruby gem locations.
pub fn find_pod_executable() -> Option<PathBuf> {
    // Prefer modern Homebrew/system CocoaPods installs over legacy `~/.gem/ruby/2.6.0/bin/pod`
    // shims that may appear earlier on PATH on macOS.
    for fixed in [
        "/opt/homebrew/bin/pod",
        "/usr/local/bin/pod",
        "/opt/homebrew/opt/cocoapods/bin/pod",
    ] {
        let p = PathBuf::from(fixed);
        if p.is_file() {
            return Some(p);
        }
    }
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            let cand = dir.join("pod");
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        let gem_ruby = PathBuf::from(home).join(".gem/ruby");
        if let Ok(entries) = fs::read_dir(&gem_ruby) {
            let mut versions: BTreeSet<PathBuf> = BTreeSet::new();
            for entry in entries.filter_map(|e| e.ok()) {
                let cand = entry.path().join("bin/pod");
                if cand.is_file() {
                    versions.insert(cand);
                }
            }
            if let Some(newest) = versions.into_iter().next_back() {
                return Some(newest);
            }
        }
    }
    None
}
