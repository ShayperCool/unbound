//! Content-addressed archive cache shared by engine, Hub and package downloads.
use super::*;
use anyhow::bail;
use sha2::{Digest, Sha256};
use std::io::{BufReader, Read, Seek};
use tempfile::TempDir;

const MAX_EXPANDED_BYTES: u64 = 16 * 1024 * 1024 * 1024;
const MAX_FILES: usize = 250_000;
const BUFFER: usize = 128 * 1024;

impl Artifact {
    pub(crate) fn validate(&self) -> Result<()> {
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
            bail!("The downloaded file did not match the signed catalog. Retry the download.");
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
            let mut file = File::open(dir.join(filename))?;
            file.seek(std::io::SeekFrom::Start(offset))?;
            Box::new(file)
        } else {
            online()?;
            let agent = http();
            let get = || {
                agent
                    .get(&artifact.url)
                    .header("Accept-Encoding", "identity")
            };
            let response = if offset > 0 {
                match get().header("Range", format!("bytes={offset}-")).call() {
                    Err(ureq::Error::StatusCode(416)) => get().call()?,
                    other => other?,
                }
            } else {
                get().call()?
            };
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
        let mut output = File::options().create(true).append(true).open(part)?;
        if offset == 0 {
            output.set_len(0)?;
        }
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
        for entry in tar.entries()? {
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
            self.write(
                &entry.name()?.into_owned(),
                entry.is_dir(),
                mode,
                entry.size(),
                entry,
            )?;
        }
        Ok(())
    }

    fn write(
        &mut self,
        name: &str,
        dir: bool,
        mode: u32,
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
        if mode & 0o111 != 0 {
            use std::os::unix::fs::PermissionsExt;
            output.set_permissions(fs::Permissions::from_mode(0o755))?;
        }
        Ok(())
    }
}
