//! Pre-preprocess disk cache index: maps raw shader inputs plus the exact content hashes of all
//! resolved `#include` files (and the absence of any higher-priority shadowed candidates) directly
//! to cached pragmas and compiled shader/kernel cache hashes.
//!
//! On a warm lookup, validating the recorded dependencies lets [`crate::ShaderCompiler`] return the
//! cached pragmas or compiled shader directly without running HLSL `#include` expansion or macro
//! preprocessing. Any change to the main source, a direct or transitive `#include`, a shadowing
//! file appearing at a higher-priority include path, a define/keyword, target/device settings, or
//! [`crate::FORMAT_VERSION`] / [`crate::COMPILER`] misses cleanly and falls back to full
//! preprocessing and compilation.

use crate::{Includes, Pragmas, Program, Settings, cache_key_hasher, compute, targets};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

/// Minimum age a file must have since its last modification before an in-memory
/// `(len, mtime, ino, dev) -> blake3` entry may be reused without re-reading the file.
/// Files modified more recently than this are always re-read and re-hashed so rapid edits within a
/// coarse filesystem timestamp tick can never produce a stale hit.
const STABLE_AGE: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct FileDep {
    pub(crate) path: PathBuf,
    pub(crate) hash: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Deps {
    pub(crate) files: Vec<FileDep>,
    pub(crate) absent: Vec<PathBuf>,
}

/// Collects every resolved include file (with its BLAKE3 content hash) and every higher-priority
/// candidate path that was probed and not found during one or more preprocessing passes.
#[derive(Default)]
pub(crate) struct DepRecorder {
    resolved: BTreeMap<PathBuf, String>,
    absent: BTreeSet<PathBuf>,
}

impl DepRecorder {
    pub(crate) fn record_resolved(&mut self, path: PathBuf, content_bytes: &[u8]) {
        self.resolved
            .entry(path)
            .or_insert_with(|| blake3::hash(content_bytes).to_hex().to_string());
    }

    pub(crate) fn record_absent(&mut self, path: PathBuf) {
        self.absent.insert(path);
    }

    pub(crate) fn into_deps(self) -> Deps {
        Deps {
            files: self
                .resolved
                .into_iter()
                .map(|(path, hash)| FileDep { path, hash })
                .collect(),
            absent: self.absent.into_iter().collect(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct CachedPragmas {
    pub(crate) deps: Deps,
    pub(crate) pragmas: Pragmas,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct CachedGraphicsIndex {
    pub(crate) deps: Deps,
    pub(crate) compiled_hash: String,
    pub(crate) has_rw_texture: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct CachedComputePragmas {
    pub(crate) deps: Deps,
    pub(crate) pragmas: compute::ComputePragmas,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct CachedComputeIndex {
    pub(crate) deps: Deps,
    pub(crate) compiled_hash: String,
}

#[derive(Debug, Clone)]
struct CachedFileHash {
    len: u64,
    modified: SystemTime,
    #[cfg(unix)]
    ino: u64,
    #[cfg(unix)]
    dev: u64,
    hash: String,
}

/// Per-compiler-session cache of include-file BLAKE3 hashes keyed by file metadata, guarded by the
/// racy-clean age threshold ([`STABLE_AGE`]).
#[derive(Default)]
pub(crate) struct FileHashCache {
    entries: HashMap<PathBuf, CachedFileHash>,
}

impl FileHashCache {
    pub(crate) fn deps_valid(&mut self, deps: &Deps) -> bool {
        for path in &deps.absent {
            if std::fs::metadata(path).is_ok_and(|m| m.is_file()) {
                return false;
            }
        }
        for dep in &deps.files {
            if !self.matches(dep) {
                return false;
            }
        }
        true
    }

    fn matches(&mut self, dep: &FileDep) -> bool {
        let Ok(meta) = std::fs::metadata(&dep.path) else {
            self.entries.remove(&dep.path);
            return false;
        };
        if !meta.is_file() {
            self.entries.remove(&dep.path);
            return false;
        }
        let len = meta.len();
        let modified = meta.modified().ok();
        #[cfg(unix)]
        let (ino, dev) = {
            use std::os::unix::fs::MetadataExt;
            (meta.ino(), meta.dev())
        };
        let stable = modified
            .and_then(|m| SystemTime::now().duration_since(m).ok())
            .is_some_and(|age| age >= STABLE_AGE);
        if stable && let Some(cached) = self.entries.get(&dep.path) {
            let same_meta = cached.len == len && Some(cached.modified) == modified;
            #[cfg(unix)]
            let same_meta = same_meta && cached.ino == ino && cached.dev == dev;
            if same_meta {
                return cached.hash == dep.hash;
            }
        }
        let Ok(bytes) = std::fs::read(&dep.path) else {
            self.entries.remove(&dep.path);
            return false;
        };
        let hash = blake3::hash(&bytes).to_hex().to_string();
        let ok = hash == dep.hash;
        if stable && let Some(modified) = modified {
            self.entries.insert(
                dep.path.clone(),
                CachedFileHash {
                    len,
                    modified,
                    #[cfg(unix)]
                    ino,
                    #[cfg(unix)]
                    dev,
                    hash,
                },
            );
        } else {
            self.entries.remove(&dep.path);
        }
        ok
    }
}

fn hash_bytes(h: &mut blake3::Hasher, bytes: &[u8]) {
    h.update(&(bytes.len() as u64).to_le_bytes());
    h.update(bytes);
}

fn hash_str(h: &mut blake3::Hasher, s: &str) {
    hash_bytes(h, s.as_bytes());
}

fn hash_opt_str(h: &mut blake3::Hasher, s: Option<&str>) {
    match s {
        Some(v) => {
            h.update(&[1]);
            hash_str(h, v);
        }
        None => {
            h.update(&[0]);
        }
    }
}

fn hash_path(h: &mut blake3::Hasher, p: &Path) {
    hash_bytes(h, p.as_os_str().as_encoded_bytes());
}

fn hash_includes(h: &mut blake3::Hasher, includes: &Includes) {
    hash_path(h, &includes.project);
    h.update(&(includes.packages.len() as u64).to_le_bytes());
    for (name, root) in &includes.packages {
        hash_str(h, name);
        hash_path(h, root);
    }
    match &includes.cg_includes {
        Some(cg) => {
            h.update(&[1]);
            hash_path(h, cg);
        }
        None => {
            h.update(&[0]);
        }
    }
}

fn hash_common_settings(h: &mut blake3::Hasher, settings: &Settings) {
    hash_str(h, settings.device.name());
    h.update(&settings.unity_version.to_le_bytes());
    h.update(&(settings.platform_defines.len() as u64).to_le_bytes());
    for d in &settings.platform_defines {
        hash_str(h, d);
    }
    hash_includes(h, &settings.includes);
}

fn hash_program(h: &mut blake3::Hasher, program: &Program) {
    hash_path(h, &program.file);
    hash_str(h, &program.source);
    h.update(&[program.cg as u8]);
    hash_opt_str(h, program.light_mode.as_deref());
}

pub(crate) fn pragmas_key(settings: &Settings, program: &Program, linear: bool) -> String {
    let mut h = cache_key_hasher();
    h.update(b"pre-pragmas-v1");
    hash_common_settings(&mut h, settings);
    hash_program(&mut h, program);
    h.update(&[linear as u8]);
    h.finalize().to_hex().to_string()
}

pub(crate) fn graphics_key(
    settings: &Settings,
    program: &Program,
    selected: &[String],
    linear: bool,
    uav_formats: &[(u32, String)],
    pragmas: &Pragmas,
    variant: &targets::Variant,
) -> String {
    let mut h = cache_key_hasher();
    h.update(b"pre-gfx-v1");
    hash_common_settings(&mut h, settings);
    h.update(&[settings.opengl_shading_language as u8]);
    hash_program(&mut h, program);
    h.update(&[linear as u8]);
    h.update(&(selected.len() as u64).to_le_bytes());
    for k in selected {
        hash_str(&mut h, k);
    }
    h.update(&(uav_formats.len() as u64).to_le_bytes());
    for (reg, fmt) in uav_formats {
        h.update(&reg.to_le_bytes());
        hash_str(&mut h, fmt);
    }
    hash_opt_str(&mut h, pragmas.vertex.as_deref());
    hash_opt_str(&mut h, pragmas.hull.as_deref());
    hash_opt_str(&mut h, pragmas.domain.as_deref());
    hash_opt_str(&mut h, pragmas.geometry.as_deref());
    hash_opt_str(&mut h, pragmas.fragment.as_deref());
    match &pragmas.surface {
        Some(words) => {
            h.update(&[1]);
            h.update(&(words.len() as u64).to_le_bytes());
            for w in words {
                hash_str(&mut h, w);
            }
        }
        None => {
            h.update(&[0]);
        }
    }
    h.update(&variant.target.to_le_bytes());
    h.update(&variant.available.bits().to_le_bytes());
    h.finalize().to_hex().to_string()
}

pub(crate) fn compute_pragmas_key(
    settings: &Settings,
    program: &compute::ComputeProgram,
) -> String {
    let mut h = cache_key_hasher();
    h.update(b"pre-compute-pragmas-v1");
    hash_common_settings(&mut h, settings);
    hash_path(&mut h, &program.file);
    hash_str(&mut h, &program.source);
    h.finalize().to_hex().to_string()
}

pub(crate) fn compute_kernel_key(
    settings: &Settings,
    program: &compute::ComputeProgram,
    kernel: &str,
    kernel_defines: &[(String, String)],
    selected: &[String],
    storage_formats: &[(String, String)],
) -> String {
    let mut h = cache_key_hasher();
    h.update(b"pre-kernel-v1");
    hash_common_settings(&mut h, settings);
    h.update(&[settings.opengl_shading_language as u8]);
    hash_path(&mut h, &program.file);
    hash_str(&mut h, &program.source);
    hash_str(&mut h, kernel);
    h.update(&(kernel_defines.len() as u64).to_le_bytes());
    for (k, v) in kernel_defines {
        hash_str(&mut h, k);
        hash_str(&mut h, v);
    }
    h.update(&(selected.len() as u64).to_le_bytes());
    for k in selected {
        hash_str(&mut h, k);
    }
    h.update(&(storage_formats.len() as u64).to_le_bytes());
    for (name, fmt) in storage_formats {
        hash_str(&mut h, name);
        hash_str(&mut h, fmt);
    }
    h.finalize().to_hex().to_string()
}

pub(crate) fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Option<T> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

pub(crate) fn write_json<T: Serialize>(path: &Path, value: &T) {
    static NEXT_TEMP: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let Ok(bytes) = serde_json::to_vec(value) else {
        return;
    };
    let seq = NEXT_TEMP.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let temp = path.with_extension(format!("{}.{}.tmp", std::process::id(), seq));
    if std::fs::write(&temp, bytes).is_err() || std::fs::rename(&temp, path).is_err() {
        let _ = std::fs::remove_file(&temp);
    }
}
