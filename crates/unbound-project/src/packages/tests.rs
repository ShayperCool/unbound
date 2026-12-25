use super::*;

mod aliases;
mod core;
mod features;
mod mixed_providers;
mod providers;

fn header(name: &str, size: usize, kind: u8, magic: &[u8; 8], prefix: &str) -> Vec<u8> {
    let mut h = vec![0u8; 512];
    h[..name.len()].copy_from_slice(name.as_bytes());
    let size = format!("{size:011o}\0");
    h[124..136].copy_from_slice(size.as_bytes());
    h[156] = kind;
    h[257..265].copy_from_slice(magic);
    h[345..345 + prefix.len()].copy_from_slice(prefix.as_bytes());
    h
}

fn padded(data: &[u8]) -> Vec<u8> {
    let mut v = data.to_vec();
    v.resize(data.len().div_ceil(512) * 512, 0);
    v
}
fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn package(dir: &Path, name: &str, version: &str, dependencies: &str) {
    write(
        &dir.join("package.json"),
        &format!(
            r#"{{"name": "{name}", "version": "{version}", "dependencies": {{{dependencies}}}}}"#
        ),
    );
}

/// A lock-less project: an embedded package asks for `com.example.dep`, `com.example.free` and
/// `com.example.direct` 1.0.0, the project for `com.example.direct` 1.0.0 too; the installation's manifest names 2.0.0 as
/// each one's minimum but `com.example.free`'s (which has a version only).
fn minimum_project(root: &Path) -> (PathBuf, UnityInstall) {
    let _ = std::fs::remove_dir_all(root);
    let project = root.join("project");
    write(
        &project.join("Packages/manifest.json"),
        r#"{"dependencies": {"com.example.direct": "1.0.0"}}"#,
    );
    package(
        &project.join("Packages/com.example.embedded"),
        "com.example.embedded",
        "1.0.0",
        r#""com.example.dep": "1.0.0", "com.example.free": "1.0.0", "com.example.direct": "1.0.0""#,
    );
    let cache = project.join("Library/PackageCache");
    for name in ["com.example.dep", "com.example.direct", "com.example.free"] {
        for version in ["1.0.0", "2.0.0"] {
            package(&cache.join(format!("{name}@{version}")), name, version, "");
        }
    }
    let data = root.join("Data");
    write(
        &data.join("Resources/PackageManager/Editor/manifest.json"),
        r#"{"packages": {"com.example.dep": {"minimumVersion": "2.0.0", "version": "2.0.0"},
                "com.example.direct": {"minimumVersion": "2.0.0"}, "com.example.free": {"version": "2.0.0"}}}"#,
    );
    let install = UnityInstall {
        data,
        version: unbound_compat::UnityVersion::new(6000, 0, 71),
    };
    (project, install)
}

fn versions(resolution: &Resolution) -> BTreeMap<String, String> {
    resolution
        .packages
        .iter()
        .map(|p| (p.name.clone(), p.version.clone()))
        .collect()
}
/// A gzipped npm tarball of `files` under `package/`.
fn npm_tarball(files: &[(&str, &str)]) -> Vec<u8> {
    let mut tar = Vec::new();
    for (path, text) in files {
        tar.extend(header(
            &format!("package/{path}"),
            text.len(),
            b'0',
            b"ustar\x0000",
            "",
        ));
        tar.extend(padded(text.as_bytes()));
    }
    tar.extend(vec![0u8; 1024]);
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    std::io::Write::write_all(&mut encoder, &tar).unwrap();
    encoder.finish().unwrap()
}
/// Resolves a project with `offline` explicitly controlled so tests backed by an in-process
/// localhost [`serve_registry`] do not depend on whether `UNBOUND_OFFLINE` is set in the
/// environment.
fn resolve_with_offline(
    project: &Path,
    install: &UnityInstall,
    rules: PackageResolutionRules,
    policy: &PackagePolicy,
    offline: bool,
) -> Result<Resolution> {
    resolve_inner(project, install, rules, policy, None, None, offline)
}

struct MockRegistry {
    url: String,
    requests: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    server: Option<std::thread::JoinHandle<()>>,
}

impl MockRegistry {
    fn requests(&self) -> usize {
        self.requests.load(std::sync::atomic::Ordering::SeqCst)
    }
}

impl Drop for MockRegistry {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        if let Some(server) = self.server.take() {
            let _ = server.join();
        }
    }
}

fn serve_registry(responses: BTreeMap<String, String>) -> MockRegistry {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    };
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    let requests = Arc::new(AtomicUsize::new(0));
    let requests_thread = Arc::clone(&requests);
    let stop = Arc::new(AtomicBool::new(false));
    let stop_thread = Arc::clone(&stop);
    let handle = std::thread::spawn(move || {
        while !stop_thread.load(Ordering::Relaxed) {
            let Ok((mut stream, _)) = listener.accept() else {
                std::thread::sleep(std::time::Duration::from_millis(2));
                continue;
            };
            let _ = stream.set_nonblocking(false);
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap_or(0);
            requests_thread.fetch_add(1, Ordering::SeqCst);
            let req = String::from_utf8_lossy(&buf[..n]);
            let path = req
                .lines()
                .next()
                .and_then(|l| l.split_whitespace().nth(1))
                .unwrap_or("/");
            let (status, body) = match responses.get(path) {
                Some(body) => ("200 OK", body.as_str()),
                None => ("404 Not Found", "{}"),
            };
            let reply = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(reply.as_bytes());
        }
    });
    MockRegistry {
        url: format!("http://{addr}"),
        requests,
        stop,
        server: Some(handle),
    }
}
fn write_unbound_pkg(
    store: &Path,
    folder: &str,
    name: &str,
    version: &str,
    deps_json: &str,
    compat_json: Option<&str>,
) -> PathBuf {
    let dir = store.join(folder);
    package(&dir, name, version, deps_json);
    if let Some(compat) = compat_json {
        write(&dir.join("unbound-compat.json"), compat);
    }
    dir
}
