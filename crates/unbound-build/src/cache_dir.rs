//! Content-addressed directory entries. A cache supplies its own input key, version,
//! output inventory and builder. Reads, competing publishers and the final install
//! all use the same verifier. A verified entry is immutable.

use super::{blake3_file_hex, hash_len_prefixed, temp_sibling_path};
use anyhow::{Context, Result, bail, ensure};
use rayon::prelude::*;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

#[derive(Deserialize, Serialize)]
struct Manifest<M> {
    #[serde(rename = "formatVersion")]
    format_version: u32,
    contents: M,
}

/// Bind the entire manifest (including non-file outputs such as boot metadata)
/// to the requested key. Staging directories have different names from the key.
fn manifest_digest(key: &[u8], bytes: &[u8]) -> String {
    let mut hash = blake3::Hasher::new();
    hash_len_prefixed(&mut hash, key);
    hash.update(bytes);
    hash.finalize().to_hex().to_string()
}

/// Returns the manifest installed at `entry` and whether the build was skipped.
/// Build outside the publication lock, in an exclusively created sibling directory.
pub(crate) fn load_or_build<M: Serialize + DeserializeOwned>(
    entry: &Path,
    version: u32,
    verify: impl Fn(&Path, &M) -> bool,
    build: impl FnOnce(&Path) -> Result<M>,
) -> Result<(M, bool)> {
    let key = entry
        .file_name()
        .context("missing cache key")?
        .as_encoded_bytes();
    let load = |dir: &Path| {
        let json = dir.join("manifest.json");
        let checksum = dir.join("manifest.blake3");
        if !dir.symlink_metadata().ok()?.is_dir()
            || !json.symlink_metadata().ok()?.is_file()
            || !checksum.symlink_metadata().ok()?.is_file()
        {
            return None;
        }
        let bytes = fs::read(json).ok()?;
        if fs::read(checksum).ok()? != manifest_digest(key, &bytes).as_bytes() {
            return None;
        }
        let manifest: Manifest<M> = serde_json::from_slice(&bytes).ok()?;
        (manifest.format_version == version && verify(dir, &manifest.contents))
            .then_some(manifest.contents)
    };
    fs::create_dir_all(entry.parent().context("cache entry has no parent")?)?;
    {
        // A reader must not combine a displaced manifest with the new files,
        // or see a just-installed entry before its final verification.
        let lock = key_lock_file(entry)?;
        lock.lock_shared()?;
        if let Some(hit) = load(entry) {
            return Ok((hit, true));
        }
    }

    let work = StagingDir::create(entry)?;
    let manifest = Manifest {
        format_version: version,
        contents: build(&work.0)?,
    };
    let bytes = serde_json::to_vec(&manifest)?;
    fs::write(work.0.join("manifest.json"), &bytes)?;
    fs::write(work.0.join("manifest.blake3"), manifest_digest(key, &bytes))?;
    Ok((publish(&work.0, entry, load)?, false))
}

/// Inventory a flat output directory from disk, never by joining untrusted manifest
/// paths. A failed read, symlink or non-file must not silently shrink the inventory.
pub(crate) fn hash_outputs(dir: &Path) -> Result<BTreeMap<String, String>> {
    ensure!(
        dir.symlink_metadata()?.is_dir(),
        "expected output directory {}",
        dir.display()
    );
    fs::read_dir(dir)?
        .collect::<io::Result<Vec<_>>>()?
        .into_par_iter()
        .map(|file| {
            ensure!(
                file.file_type()?.is_file(),
                "expected regular file {}",
                file.path().display()
            );
            let name = file
                .file_name()
                .into_string()
                .map_err(|_| anyhow::anyhow!("non-UTF-8 output name"))?;
            Ok((name, blake3_file_hex(&file.path())?))
        })
        .collect()
}

struct StagingDir(PathBuf);

impl StagingDir {
    fn create(entry: &Path) -> Result<Self> {
        loop {
            let path = temp_sibling_path(entry);
            match fs::create_dir(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(err) => {
                    return Err(err).with_context(|| format!("creating {}", path.display()));
                }
            }
        }
    }
}

impl Drop for StagingDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Retain a stable lock file outside the entry. Dropping the handle (also on
/// process exit) releases the OS lock. Unlinking it would split waiting writers.
fn key_lock_file(entry: &Path) -> Result<File> {
    let mut path = entry.to_owned();
    path.add_extension("lock");
    File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&path)
        .with_context(|| format!("opening {}", path.display()))
}

fn publish<T>(work: &Path, entry: &Path, load: impl Fn(&Path) -> Option<T>) -> Result<T> {
    let lock = key_lock_file(entry)?;
    lock.lock()
        .with_context(|| format!("locking {}", entry.display()))?;
    if let Some(winner) = load(entry) {
        return Ok(winner);
    }
    ensure!(
        load(work).is_some(),
        "invalid staged cache entry {}",
        work.display()
    );

    // Only an invalid entry can be displaced. Readers see a miss or a complete
    // directory, even if the process exits between the two renames.
    let mut backup = temp_sibling_path(entry);
    // A previous process with a reused PID may have left a backup.
    while backup.try_exists()? {
        backup = temp_sibling_path(entry);
    }
    let displaced = match fs::rename(entry, &backup) {
        Ok(()) => true,
        Err(err) if err.kind() == io::ErrorKind::NotFound => false,
        Err(err) => return Err(err).with_context(|| format!("moving aside {}", entry.display())),
    };
    let install = fs::rename(work, entry);
    if install.is_ok() {
        if let Some(installed) = load(entry) {
            if displaced {
                if backup.symlink_metadata().is_ok_and(|m| m.is_dir()) {
                    let _ = fs::remove_dir_all(&backup);
                } else {
                    let _ = fs::remove_file(&backup);
                }
            }
            return Ok(installed);
        }
        fs::rename(entry, work).context("withdrawing invalid cache publication")?;
    }
    if displaced {
        fs::rename(&backup, entry)
            .with_context(|| format!("restoring {} from {}", entry.display(), backup.display()))?;
    }
    install.with_context(|| format!("publishing {}", entry.display()))?;
    bail!("verification failed after publishing {}", entry.display())
}

/// For callers with opaque manifests, require at least the entire staged file
/// inventory in a competing entry. Versioned caches should use `load_or_build`
/// to verify their own metadata and digests on every hit.
pub fn publish_cache_dir_atomic(work: &Path, entry: &Path, sentinel_file: &str) -> Result<()> {
    ensure!(
        work != entry,
        "cache publication requires a separate staging directory"
    );
    ensure!(
        work.join(sentinel_file).is_file(),
        "missing staged {sentinel_file}"
    );
    let mut required = Vec::new();
    ensure!(
        work.symlink_metadata()?.is_dir(),
        "expected a staging directory"
    );
    for item in WalkDir::new(work).min_depth(1) {
        let item = item?;
        let kind = item.file_type();
        ensure!(
            kind.is_dir() || kind.is_file(),
            "unexpected cache output {}",
            item.path().display()
        );
        required.push((item.path().strip_prefix(work)?.to_owned(), kind));
    }
    publish(work, entry, |dir| {
        (dir.symlink_metadata().ok()?.is_dir()
            && required.iter().all(|(path, kind)| {
                dir.join(path)
                    .symlink_metadata()
                    .is_ok_and(|m| m.file_type() == *kind)
            }))
        .then_some(())
    })?;
    let _ = fs::remove_dir_all(work);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_requires_matching_version_key_and_intact_metadata() {
        let base = StagingDir::create(&std::env::temp_dir().join("unbound-manifest")).unwrap();
        let entry = base.0.join("first");
        let build = |path: &Path, version, value| {
            load_or_build(path, version, |_, _: &u32| true, |_| Ok(value)).unwrap()
        };
        assert_eq!(build(&entry, 1, 10), (10, false));
        assert_eq!(build(&entry, 1, 11), (10, true));
        // The old version has a valid checksum.
        assert_eq!(build(&entry, 2, 12), (12, false));
        let moved = base.0.join("second");
        fs::rename(&entry, &moved).unwrap();
        assert_eq!(build(&moved, 2, 13), (13, false));
        // A bit flip can still leave valid, same-version JSON.
        let json = moved.join("manifest.json");
        fs::write(
            &json,
            fs::read_to_string(&json).unwrap().replace("13", "14"),
        )
        .unwrap();
        assert_eq!(build(&moved, 2, 15), (15, false));
    }

    #[test]
    fn publication_locks_only_its_key_and_releases_it_after_failure() {
        let base = StagingDir::create(&std::env::temp_dir().join("unbound-lock")).unwrap();
        let entry = base.0.join("entry");
        let same = key_lock_file(&entry).unwrap();
        let other = key_lock_file(&base.0.join("other")).unwrap();
        let result = publish(&base.0.join("stage"), &entry, |_| {
            assert!(matches!(
                same.try_lock(),
                Err(std::fs::TryLockError::WouldBlock)
            ));
            other.try_lock().unwrap();
            other.unlock().unwrap();
            None::<()>
        });
        assert!(result.is_err());
        same.try_lock().unwrap();
    }

    #[test]
    fn publication_rolls_back_failed_install_and_verification() {
        let base = StagingDir::create(&std::env::temp_dir().join("unbound-rollback")).unwrap();
        let entry = base.0.join("entry");
        let work = base.0.join("stage");
        fs::create_dir(&entry).unwrap();
        fs::write(entry.join("payload"), b"previous").unwrap();
        for fail_rename in [true, false] {
            fs::create_dir(&work).unwrap();
            fs::write(work.join("payload"), b"replacement").unwrap();
            let result = publish(&work, &entry, |dir| {
                if fs::read(dir.join("payload")).ok()? != b"replacement" {
                    return None;
                }
                if dir == &work && fail_rename {
                    // Lose the source between successful validation and rename.
                    fs::remove_dir_all(&work).unwrap();
                }
                (dir == &work).then_some(())
            });
            assert!(result.is_err());
            assert_eq!(fs::read(entry.join("payload")).unwrap(), b"previous");
        }
        // Failed verification put the candidate back in staging. A retry can install it.
        publish(&work, &entry, |dir| {
            (fs::read(dir.join("payload")).ok()? == b"replacement").then_some(())
        })
        .unwrap();
        assert_eq!(fs::read(entry.join("payload")).unwrap(), b"replacement");
        assert!(!work.exists());
    }

    #[test]
    fn incomplete_staging_preserves_a_valid_winner() {
        let base = StagingDir::create(&std::env::temp_dir().join("unbound-winner")).unwrap();
        let entry = base.0.join("entry");
        let work = base.0.join("stage");
        fs::create_dir(&work).unwrap();
        fs::write(work.join("manifest.json"), b"partial").unwrap();
        let load = |dir: &Path| fs::read(dir.join("payload")).ok();
        assert!(publish(&work, &entry, load).is_err());
        assert!(!entry.exists());
        fs::create_dir(&entry).unwrap();
        fs::write(entry.join("payload"), b"valid").unwrap();
        assert_eq!(publish(&work, &entry, load).unwrap(), b"valid");
        assert_eq!(fs::read(entry.join("payload")).unwrap(), b"valid");
    }
}
