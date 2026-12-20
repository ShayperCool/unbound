//! Content-addressed archive cache shared by engine, Hub and package downloads.
use super::*;
use anyhow::bail;
use sha2::{Digest, Sha256};
use std::io::{BufReader, Read, Seek};
use tempfile::TempDir;

const MAX_EXPANDED_BYTES: u64 = 16 * 1024 * 1024 * 1024;
const MAX_FILES: usize = 250_000;
const BUFFER: usize = 128 * 1024;

impl Release {
    pub(super) fn validate(&self, hub: bool) -> Result<()> {
        ensure!(
            self.platform == platform() && self.protocol == PROTOCOL,
            "Incompatible release"
        );
        let version = Version::parse(&self.version)?;
        ensure!(
            version.pre.is_empty() && version.build.is_empty(),
            "Expected a stable release"
        );
        self.artifact.validate()?;
        let (tag, file) = self.artifact.asset(Product::Releases)?;
        let ext = if cfg!(windows) { "zip" } else { "tar.gz" };
        let valid = if hub {
            let mirror = tag
                .strip_prefix('v')
                .and_then(|s| Version::parse(s).ok())
                .is_some_and(|v| v.pre.is_empty() && v.build.is_empty());
            (tag == format!("hub-v{version}") || mirror)
                && file == format!("unbound-hub-{version}-{}.{ext}", self.platform)
        } else {
            tag == format!("v{version}") && file == format!("unbound-{}.{ext}", self.platform)
        };
        ensure!(
            valid,
            "Unexpected GitHub release tag or archive name for version {version}"
        );
        Ok(())
    }
}

impl Artifact {
    pub(super) fn asset(&self, product: Product) -> Result<(&str, &str)> {
        let prefix = format!(
            "https://github.com/ShayperCool/{}/releases/download/",
            product.repo()
        );
        self.url
            .strip_prefix(&prefix)
            .and_then(|s| s.split_once('/'))
            .context("Expected an official Unbound GitHub release URL")
    }

    pub(crate) fn validate_package(&self, name: &str, version: &str) -> Result<()> {
        self.validate()?;
        Version::parse(version)?;
        let (tag, file) = self.asset(Product::Packages)?;
        ensure!(
            name.starts_with("com.unbound.")
                && name.len() > "com.unbound.".len()
                && name
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_'))
                && (tag == format!("{name}@{version}") || tag == format!("{name}%40{version}"))
                && (file == format!("{name}-{version}.tar.gz")
                    || file == format!("{name}-{version}.tgz")),
            "Unexpected GitHub package source for {name} {version}"
        );
        Ok(())
    }

    fn validate(&self) -> Result<()> {
        ensure!(
            self.size > 0 && self.size <= MAX_EXPANDED_BYTES,
            "Invalid archive size"
        );
        ensure!(
            self.sha256.len() == 64
                && self
                    .sha256
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()),
            "Invalid SHA-256 digest"
        );
        ensure!(
            self.url.starts_with("https://"),
            "Catalog downloads must use HTTPS"
        );
        ensure!(
            self.url.ends_with(".tar.gz")
                || self.url.ends_with(".tgz")
                || self.url.ends_with(".zip"),
            "Unsupported archive format"
        );
        Ok(())
    }
}

pub(super) fn digest(file: &mut File, cancelled: &AtomicBool) -> Result<String> {
    let mut sha = Sha256::new();
    file.rewind()?;
    let mut buf = vec![0; BUFFER];
    loop {
        check_cancelled(cancelled)?;
        let count = file.read(&mut buf)?;
        if count == 0 {
            break;
        }
        sha.update(&buf[..count]);
    }
    file.rewind()?;
    Ok(format!("{:x}", sha.finalize()))
}

impl Store {
    pub(super) fn unpack(
        &self,
        artifact: &Artifact,
        prefix: &str,
        parent: &Path,
        report: &Progress<'_>,
        cancelled: &AtomicBool,
    ) -> Result<TempDir> {
        artifact.validate()?;
        check_cancelled(cancelled)?;
        let cache = self.cache.join("archives-v1");
        fs::create_dir_all(&cache)?;
        let path = cache.join(&artifact.sha256);
        let _lock = lock(&path.with_extension("lock"))?;
        let part = path.with_extension("part");
        let mut file = if path.is_file() {
            File::open(&path)?
        } else {
            let offset = part.metadata().map(|m| m.len()).unwrap_or(0);
            if offset != artifact.size {
                report("Downloading", offset.min(artifact.size), artifact.size);
                check_cancelled(cancelled)?;
                self.download(artifact, &part, offset, report, cancelled)?;
            }
            File::open(&part)?
        };
        report("Verifying download", artifact.size, artifact.size);
        if file.metadata()?.len() != artifact.size
            || digest(&mut file, cancelled)? != artifact.sha256
        {
            drop(file);
            fs::remove_file(if path.is_file() { &path } else { &part })?;
            bail!("The downloaded file did not match the catalog. Retry the download.");
        }
        if !path.exists() {
            fs::rename(&part, &path)?;
        }
        check_cancelled(cancelled)?;
        report("Extracting files", 0, 0);
        fs::create_dir_all(parent)?;
        let staging = tempfile::Builder::new()
            .prefix(".staging-")
            .tempdir_in(parent)?;
        let mut target = Extraction {
            prefix,
            root: staging.path(),
            files: 0,
            bytes: 0,
            cancelled,
        };
        if artifact.url.ends_with(".zip") {
            target.zip(file)?;
        } else {
            target.tar(file)?;
        }
        check_cancelled(cancelled)?;
        ensure!(target.files > 0, "Empty release archive");
        Ok(staging)
    }

    fn download(
        &self,
        artifact: &Artifact,
        part: &Path,
        previous: u64,
        report: &Progress<'_>,
        cancelled: &AtomicBool,
    ) -> Result<()> {
        let mut offset = if previous < artifact.size {
            previous
        } else {
            0
        };
        let input: Box<dyn Read> = if let Some(dir) = &self.fixtures {
            let filename = artifact
                .url
                .rsplit('/')
                .next()
                .context("Missing file name")?;
            ensure!(!filename.contains(['\\', ':']), "Invalid fixture name");
            let tag = artifact
                .url
                .rsplit('/')
                .nth(1)
                .context("Missing release tag")?;
            ensure!(
                !tag.contains(['\\', ':']) && tag != "." && tag != "..",
                "Invalid fixture tag"
            );
            let specific = dir.join(tag).join(filename);
            let mut file = File::open(if specific.is_file() {
                specific
            } else {
                dir.join(filename)
            })?;
            file.seek(std::io::SeekFrom::Start(offset))?;
            Box::new(file)
        } else {
            online()?;
            let agent = http();
            let response = release_download(&agent, &artifact.url, offset)?;
            match response.status().as_u16() {
                200 => offset = 0,
                206 => {
                    let expected =
                        format!("bytes {offset}-{}/{}", artifact.size - 1, artifact.size);
                    ensure!(
                        response
                            .headers()
                            .get("content-range")
                            .is_some_and(|v| v == expected.as_str()),
                        "Unexpected download range"
                    );
                }
                status => bail!("Unexpected download response {status}"),
            }
            Box::new(response.into_body().into_reader())
        };
        check_cancelled(cancelled)?;
        let mut output = File::options()
            .create(true)
            .write(true)
            .truncate(offset == 0)
            .open(part)?;
        output.seek(std::io::SeekFrom::Start(offset))?;
        let mut buf = vec![0; BUFFER];
        let mut input = input.take(artifact.size - offset + 1);
        loop {
            check_cancelled(cancelled)?;
            let n = input.read(&mut buf)?;
            if n == 0 {
                break;
            }
            offset += n as u64;
            ensure!(offset <= artifact.size, "Download exceeded catalog size");
            output.write_all(&buf[..n])?;
            report("Downloading", offset, artifact.size);
        }
        ensure!(
            offset == artifact.size,
            "Download interrupted at {offset} of {} bytes. Retry to resume.",
            artifact.size
        );
        output.sync_all()?;
        Ok(())
    }
}

/// Both readers feed the same writer. Nothing can introduce links into the fresh
/// staging directory, and no archive entry can overwrite a previously written file.
struct Extraction<'a> {
    prefix: &'a str,
    root: &'a Path,
    files: usize,
    bytes: u64,
    cancelled: &'a AtomicBool,
}

impl Extraction<'_> {
    fn tar(&mut self, file: File) -> Result<()> {
        let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(BufReader::new(file)));
        for (index, entry) in tar.entries()?.enumerate() {
            ensure!(index < MAX_FILES, "Too many files in archive");
            check_cancelled(self.cancelled)?;
            let entry = entry?;
            let kind = entry.header().entry_type();
            ensure!(
                kind.is_dir() || kind.is_file(),
                "Unsupported archive link or special file"
            );
            let name = String::from_utf8(entry.path_bytes().into_owned())?;
            self.write(
                &name,
                kind.is_dir(),
                entry.header().mode()?,
                entry.size(),
                entry,
            )?;
        }
        Ok(())
    }

    fn zip(&mut self, file: File) -> Result<()> {
        let mut zip = zip::ZipArchive::new(BufReader::new(file))?;
        ensure!(zip.len() <= MAX_FILES, "Too many files in archive");
        for i in 0..zip.len() {
            check_cancelled(self.cancelled)?;
            let entry = zip.by_index(i)?;
            let mode = entry.unix_mode().unwrap_or(0);
            ensure!(
                !entry.is_symlink() && matches!(mode & 0o170000, 0 | 0o040000 | 0o100000),
                "Unsupported archive link or special file"
            );
            let name = entry.name()?.into_owned();
            self.write(&name, entry.is_dir(), mode, entry.size(), entry)?;
        }
        Ok(())
    }

    fn write(
        &mut self,
        name: &str,
        dir: bool,
        _unix_mode: u32,
        size: u64,
        input: impl Read,
    ) -> Result<()> {
        let mut components = name.strip_suffix('/').unwrap_or(name).split('/');
        ensure!(
            components.next() == Some(self.prefix),
            "Unexpected archive root in {name}"
        );
        let mut path = self.root.to_owned();
        for part in components {
            ensure!(
                !part.is_empty()
                    && !part.ends_with(['.', ' '])
                    && !part.contains(['\\', ':'])
                    && !part.chars().any(char::is_control),
                "Unsafe archive path {name}"
            );
            #[cfg(windows)]
            {
                let base = part.split('.').next().unwrap().to_ascii_uppercase();
                ensure!(
                    !matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL")
                        && !base
                            .starts_with("COM")
                            .then(|| &base[3..])
                            .is_some_and(|s| s.len() == 1 && s.as_bytes()[0].is_ascii_digit())
                        && !base
                            .starts_with("LPT")
                            .then(|| &base[3..])
                            .is_some_and(|s| s.len() == 1 && s.as_bytes()[0].is_ascii_digit()),
                    "Reserved archive path {name}"
                );
            }
            path.push(part);
        }
        if dir {
            ensure!(size == 0, "Invalid directory entry");
            fs::create_dir_all(path)?;
            return Ok(());
        }
        ensure!(path != self.root, "Invalid archive file name");
        self.files += 1;
        ensure!(
            self.files <= MAX_FILES && size <= MAX_EXPANDED_BYTES - self.bytes,
            "Archive exceeds extraction limits"
        );
        self.bytes += size;
        fs::create_dir_all(path.parent().unwrap())?;
        let mut output =
            File::create_new(&path).with_context(|| format!("Cannot create {name}"))?;
        let mut reader = input.take(size + 1);
        let mut copied = 0;
        loop {
            check_cancelled(self.cancelled)?;
            let n = std::io::copy(&mut reader.by_ref().take(512 * 1024), &mut output)?;
            if n == 0 {
                break;
            }
            copied += n;
        }
        ensure!(copied == size, "File size mismatch for {name}");
        #[cfg(unix)]
        if _unix_mode & 0o111 != 0 {
            use std::os::unix::fs::PermissionsExt;
            output.set_permissions(fs::Permissions::from_mode(0o755))?;
        }
        Ok(())
    }
}

// GitHub redirects release downloads to a temporary CDN URL. Never let a catalog
// or a redirect change the requested repository, scheme, or destination host.
fn release_download(
    agent: &ureq::Agent,
    url: &str,
    offset: u64,
) -> Result<ureq::http::Response<ureq::Body>> {
    let fetch = |url: &str| {
        let get = || agent.get(url).header("Accept-Encoding", "identity");
        if offset == 0 {
            get().call()
        } else {
            match get().header("Range", format!("bytes={offset}-")).call() {
                Err(ureq::Error::StatusCode(416)) => get().call(),
                result => result,
            }
        }
    };
    let response = fetch(url)?;
    if !response.status().is_redirection() {
        return Ok(response);
    }
    let location = response
        .headers()
        .get("location")
        .context("Missing GitHub release asset location")?
        .to_str()?;
    ensure!(asset_cdn(location), "Unexpected release download redirect");
    let file = fetch(location)?;
    ensure!(
        !file.status().is_redirection(),
        "Unexpected redirect from the GitHub release archive"
    );
    Ok(file)
}

pub(super) fn asset_cdn(url: &str) -> bool {
    [
        "release-assets.githubusercontent.com",
        "objects.githubusercontent.com",
    ]
    .iter()
    .any(|host| url.starts_with(&format!("https://{host}/github-production-release-asset/")))
}
