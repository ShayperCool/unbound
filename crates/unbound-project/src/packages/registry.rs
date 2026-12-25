use super::lockfile::{PackageJson, UTF8_BOM, package_name, read_package_json};
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

/// The format of the store's `git/` and `tarballs/` entries, part of their keys: bump it when
/// what an entry holds changes, so an older entry is never used.
pub(crate) const STORE_FORMAT: u32 = 1;

/// The installation's tarball of `name@version` unpacked into the store (`name@version`, its
/// `package/` folder's contents); None when the installation does not ship that version.
pub(super) fn unpack_bundled(
    bundled: &Path,
    store: &Path,
    name: &str,
    version: &str,
) -> Result<Option<PathBuf>> {
    let tarball = bundled.join(format!("{name}-{version}.tgz"));
    if !tarball.is_file() {
        return Ok(None);
    }
    let root = store.join(format!("{name}@{version}"));
    if read_package_json(&root).is_some_and(|json| json.name == name && json.version == version) {
        return Ok(Some(root));
    }
    let bytes =
        std::fs::read(&tarball).with_context(|| format!("opening {}", tarball.display()))?;
    unpack_tarball(&bytes, store, name, version, "the Unity installation").map(Some)
}

/// `name@version` downloaded from `registry` (an npm registry: the package's document names its
/// tarball) and unpacked into the store; None when the registry does not have that version.
/// `UNBOUND_OFFLINE` forbids the download.
pub(super) fn download_package(
    registry: &str,
    store: &Path,
    name: &str,
    version: &str,
) -> Result<Option<PathBuf>> {
    let root = store.join(format!("{name}@{version}"));
    if read_package_json(&root).is_some_and(|json| json.name == name && json.version == version) {
        return Ok(Some(root));
    }
    if std::env::var_os("UNBOUND_OFFLINE").is_some() {
        return Ok(None);
    }
    let credentials = crate::upm_config::user();
    let Some(document) = registry_document(registry, name, credentials)? else {
        return Ok(None);
    };
    let Some(tarball) = document["versions"][version]["dist"]["tarball"].as_str() else {
        return Ok(None);
    };
    if crate::launcher::launched_from_hub() {
        crate::launcher::report_status(&format!("Downloading {name} {version}"));
    }
    tracing::info!("package {name}@{version}: downloading {tarball}");
    let bytes = crate::net::get_authorized(
        tarball,
        credentials.tarball_authorization(registry, tarball),
        |mut response| {
            Ok(response
                .body_mut()
                .with_config()
                .limit(1 << 30)
                .read_to_vec()?)
        },
    )
    .with_context(|| format!("downloading {tarball}"))?;
    unpack_tarball(&bytes, store, name, version, registry).map(Some)
}

pub(super) fn registry_document(
    registry: &str,
    name: &str,
    credentials: &crate::upm_config::UpmConfig,
) -> Result<Option<serde_json::Value>> {
    let url = format!("{}/{name}", registry.trim_end_matches('/'));
    let text = match crate::net::get_authorized(
        &url,
        credentials.document_authorization(registry),
        |mut response| {
            Ok(response
                .body_mut()
                .with_config()
                .limit(64 << 20)
                .read_to_string()?)
        },
    ) {
        Ok(text) => text,
        Err(e) if crate::net::is_not_found(&e) => return Ok(None),
        Err(e) => {
            let hint = if crate::net::is_unauthorized(&e)
                && credentials.document_authorization(registry).is_none()
            {
                format!(
                    " (the Package Manager's user configuration, {}, has no [npmAuth.\"{registry}\"] section)",
                    crate::upm_config::user_config_path().display()
                )
            } else {
                String::new()
            };
            return Err(e).with_context(|| format!("querying {url}{hint}"));
        }
    };
    Ok(Some(
        serde_json::from_str(&text).with_context(|| format!("reading {url}"))?,
    ))
}

/// A package's gzipped npm tarball unpacked into the store as `name@version` (the contents of its
/// `package/` folder).
fn unpack_tarball(
    gzipped: &[u8],
    store: &Path,
    name: &str,
    version: &str,
    origin: &str,
) -> Result<PathBuf> {
    unpack_tarball_at(gzipped, &store.join(format!("{name}@{version}")))?;
    let root = store.join(format!("{name}@{version}"));
    tracing::info!(
        "package {name}@{version}: unpacked from {origin} into {}",
        root.display()
    );
    Ok(root)
}

/// A gzipped npm tarball's `package/` folder unpacked as `root` (staged beside it, then moved).
fn unpack_tarball_at(gzipped: &[u8], root: &Path) -> Result<()> {
    let parent = root.parent().context("a store entry has a parent")?;
    std::fs::create_dir_all(parent)?;
    let file_name = root
        .file_name()
        .context("a store entry has a name")?
        .to_string_lossy();
    let staging = parent.join(format!(".{file_name}.{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&staging);
    let mut data = Vec::new();
    std::io::Read::read_to_end(&mut flate2::read::GzDecoder::new(gzipped), &mut data)
        .context("not a gzipped tarball")?;
    let result = extract_tar(&data, "package", &staging).and_then(|()| {
        let _ = std::fs::remove_dir_all(root);
        Ok(std::fs::rename(&staging, root)?)
    });
    if result.is_err() {
        let _ = std::fs::remove_dir_all(&staging);
    }
    result
}

/// The files and folders of tar archive `data` under its folder `prefix` ("" for all of it)
/// written to `target`; nothing may leave `target`, and links are skipped.
fn extract_tar(data: &[u8], prefix: &str, target: &Path) -> Result<()> {
    std::fs::create_dir_all(target)?;
    for (path, kind, contents) in tar_entries(data)? {
        let Ok(relative) = Path::new(&path).strip_prefix(prefix) else {
            continue;
        };
        if relative.as_os_str().is_empty()
            || relative
                .components()
                .any(|c| !matches!(c, std::path::Component::Normal(_)))
        {
            continue;
        }
        let destination = target.join(relative);
        match kind {
            b'5' => std::fs::create_dir_all(&destination)?,
            b'0' | 0 | b'7' => {
                if let Some(parent) = destination.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::write(&destination, contents)?;
            }
            _ => {}
        }
    }
    Ok(())
}

/// Whether a `file:` dependency names a tarball rather than a folder (the Editor's
/// `local-tarball`).
pub(super) fn is_tarball(version: &str) -> bool {
    let path = version.to_ascii_lowercase();
    path.ends_with(".tgz") || path.ends_with(".tar.gz")
}

/// A `file:` dependency's path: absolute, or relative to the `Packages` folder (the Unity 6000.0
/// Manual's "Local folder or local tarball paths").
pub(super) fn local_path(packages_dir: &Path, version: &str) -> PathBuf {
    let path = version.trim_start_matches("file:");
    if Path::new(path).is_absolute() {
        PathBuf::from(path)
    } else {
        packages_dir.join(path)
    }
}

/// A local tarball unpacked into the store's `tarballs/` folder, keyed by a hash of its contents
/// (and the store format), so a replaced archive is unpacked again whatever its size and time.
pub(super) fn unpack_local_tarball(tarball: &Path, store: &Path, name: &str) -> Result<PathBuf> {
    let bytes = std::fs::read(tarball).with_context(|| format!("opening {}", tarball.display()))?;
    let mut hasher = blake3::Hasher::new();
    hasher.update(&STORE_FORMAT.to_le_bytes());
    hasher.update(&bytes);
    let key = hasher.finalize().to_hex();
    let root = store
        .join("tarballs")
        .join(format!("{name}@{}", &key[..16]));
    if package_name(&root).as_deref() == Some(name) {
        return Ok(root);
    }
    unpack_tarball_at(&bytes, &root).with_context(|| format!("unpacking {}", tarball.display()))?;
    anyhow::ensure!(
        package_name(&root).as_deref() == Some(name),
        "{} holds no package/package.json naming {name}",
        tarball.display()
    );
    tracing::info!(
        "package {name}: unpacked {} into {}",
        tarball.display(),
        root.display()
    );
    Ok(root)
}

/// Reads `package/package.json` directly from a gzipped `.tgz` tarball without unpacking it to
/// disk. Used to obtain the actual semver version of `local-tarball` dependencies.
pub(super) fn read_tarball_package_json(tarball: &Path) -> Option<PackageJson> {
    let gzipped = std::fs::read(tarball).ok()?;
    let mut data = Vec::new();
    std::io::Read::read_to_end(
        &mut flate2::read::GzDecoder::new(gzipped.as_slice()),
        &mut data,
    )
    .ok()?;
    let entries = tar_entries(&data).ok()?;
    for (path, kind, contents) in entries {
        if !matches!(kind, b'0' | 0 | b'7') {
            continue;
        }
        let normalized = path.trim_start_matches("./");
        if normalized == "package/package.json" {
            let bytes = contents.strip_prefix(UTF8_BOM).unwrap_or(contents);
            return serde_json::from_slice(bytes).ok();
        }
    }
    None
}

/// A tar archive's entries: path, type flag, contents. Reads ustar names with their prefix, GNU
/// long names (`L` entries, whatever the header's magic: npm's tarballs of Unity packages carry
/// `ustar\0 \0`, which stricter readers take for neither format) and PAX `path` records.
pub(super) fn tar_entries(data: &[u8]) -> Result<Vec<(String, u8, &[u8])>> {
    fn field(bytes: &[u8]) -> &[u8] {
        let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
        &bytes[..end]
    }
    fn octal(bytes: &[u8]) -> Result<usize> {
        let text = std::str::from_utf8(field(bytes))?.trim();
        if text.is_empty() {
            return Ok(0);
        }
        usize::from_str_radix(text, 8).with_context(|| format!("bad tar number `{text}`"))
    }
    let mut entries = Vec::new();
    let mut offset = 0;
    let mut long_name: Option<String> = None;
    while offset + 512 <= data.len() {
        let header = &data[offset..offset + 512];
        if header.iter().all(|&b| b == 0) {
            break;
        }
        let size = octal(&header[124..136])?;
        let kind = header[156];
        let start = offset + 512;
        let end = start + size;
        anyhow::ensure!(end <= data.len(), "a truncated tar entry");
        let contents = &data[start..end];
        offset = start + size.div_ceil(512) * 512;
        match kind {
            b'L' => {
                long_name = Some(String::from_utf8_lossy(field(contents)).into_owned());
                continue;
            }
            b'x' => {
                // PAX records: "<length> <key>=<value>\n".
                let text = String::from_utf8_lossy(contents);
                for record in text.split('\n') {
                    if let Some((_, pair)) = record.split_once(' ')
                        && let Some(path) = pair.strip_prefix("path=")
                    {
                        long_name = Some(path.to_string());
                    }
                }
                continue;
            }
            b'g' => continue,
            _ => {}
        }
        let path = match long_name.take() {
            Some(name) => name,
            None => {
                let name = String::from_utf8_lossy(field(&header[0..100])).into_owned();
                let prefix = if header[257..262] == *b"ustar" {
                    String::from_utf8_lossy(field(&header[345..500])).into_owned()
                } else {
                    String::new()
                };
                if prefix.is_empty() {
                    name
                } else {
                    format!("{prefix}/{name}")
                }
            }
        };
        entries.push((path, kind, contents));
    }
    Ok(entries)
}
