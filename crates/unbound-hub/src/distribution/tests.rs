use super::*;
use ring::signature::{Ed25519KeyPair, KeyPair};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::cell::Cell;
use tempfile::TempDir;

fn fixture() -> (TempDir, Store) {
    let temp = tempfile::tempdir().unwrap();
    let store = Store {
        root: temp.path().join("install"),
        cache: temp.path().join("cache"),
        fixtures: Some(temp.path().to_owned()),
    };
    (temp, store)
}

pub(crate) fn tar_file(dir: &Path, name: &str, files: &[(&str, &[u8])]) -> Artifact {
    let mut builder = tar::Builder::new(flate2::write::GzEncoder::new(
        Vec::new(),
        flate2::Compression::fast(),
    ));
    for &(path, content) in files {
        let mut header = tar::Header::new_gnu();
        header.set_size(content.len() as u64);
        header.set_mode(0o755);
        header.set_cksum();
        builder.append_data(&mut header, path, content).unwrap();
    }
    let data = builder.into_inner().unwrap().finish().unwrap();
    artifact(dir, name, &data)
}

fn artifact(dir: &Path, name: &str, data: &[u8]) -> Artifact {
    fs::write(dir.join(name), data).unwrap();
    Artifact {
        size: data.len() as u64,
        sha256: format!("{:x}", Sha256::digest(data)),
        url: format!("https://example.com/{name}"),
    }
}

pub(crate) fn signed_index(dir: &Path, index: serde_json::Value) -> PathBuf {
    let key = Ed25519KeyPair::from_seed_unchecked(&[3; 32]).unwrap();
    fs::create_dir_all(dir).unwrap();
    fs::write(dir.join("public.key"), STANDARD.encode(key.public_key())).unwrap();
    let data = serde_json::to_vec(&index).unwrap();
    let envelope =
        json!({"signature":STANDARD.encode(key.sign(&data)), "payload":STANDARD.encode(data)});
    let path = dir.join("index.json");
    fs::write(&path, envelope.to_string()).unwrap();
    path
}

#[test]
fn bad_or_unavailable_refresh_preserves_the_last_verified_version_list() {
    let (temp, store) = fixture();
    let archive = artifact(temp.path(), "test.tar.gz", b"dummy");
    let release = |version: &str| json!({"version":version,"platform":platform(),"protocol":PROTOCOL,"artifact":archive});
    let mut incompatible = release("10.0.0");
    incompatible["protocol"] = json!(42);
    let mut foreign = release("4.0.0");
    foreign["platform"] = json!("other");
    let dir = temp.path().join("unbound");
    let file = signed_index(
        &dir,
        json!({"schema":1, "engines":[release("1.9.0"),release("1.10.0"), release("3.0.0-alpha"),foreign,incompatible],"hub":[release("999.0.0")]}),
    );
    let load = |refresh| store.index(Product::Releases, refresh, Index::compatible);
    let current = load(true).unwrap();
    assert_eq!(current.engines.len(), 2);
    assert_eq!(current.engines[0].version, "1.10.0");
    assert_eq!(current.hub.unwrap().version, "999.0.0");
    let mut tampered: serde_json::Value =
        serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    tampered["payload"] = json!(STANDARD.encode(br#"{"schema":1,"engines":[],"hub":[]}"#));
    fs::write(&file, tampered.to_string()).unwrap();
    assert!(
        load(true)
            .unwrap_err()
            .to_string()
            .contains("Invalid signature")
    );
    signed_index(&dir, json!({"schema":2,"engines":[],"hub":[]}));
    assert!(load(true).is_err());
    fs::remove_file(&file).unwrap();
    assert!(load(true).is_err());
    assert_eq!(load(false).unwrap().engines.len(), 2);
    fs::write(
        store.cache.join("unbound-index-v1.json"),
        tampered.to_string(),
    )
    .unwrap();
    assert!(load(false).is_err());
}

#[test]
fn resumed_and_cached_archives_are_verified_again() {
    let (temp, store) = fixture();
    let data = tar_file(temp.path(), "demo.tgz", &[("package/test", b"ok")]);
    let bytes = fs::read(temp.path().join("demo.tgz")).unwrap();
    let cache = store.cache.join("archives-v1");
    fs::create_dir_all(&cache).unwrap();
    let path = cache.join(&data.sha256);
    fs::write(path.with_extension("part"), &bytes[..8]).unwrap();
    let first = Cell::new(None);
    let cancelled = AtomicBool::new(false);
    let unpack = || {
        store.unpack(
            &data,
            "package",
            &store.root,
            &|_, n, _| {
                if first.get().is_none() {
                    first.set(Some(n))
                }
            },
            &cancelled,
        )
    };
    assert_eq!(
        fs::read(unpack().unwrap().path().join("test")).unwrap(),
        b"ok"
    );
    assert_eq!(first.get(), Some(8));
    fs::remove_file(temp.path().join("demo.tgz")).unwrap();
    assert!(unpack().is_ok());
    fs::write(&path, vec![0; bytes.len()]).unwrap();
    let error = unpack().unwrap_err();
    assert!(error.to_string().contains("did not match"), "{error:#}");
    assert!(!path.exists());
    fs::write(temp.path().join("demo.tgz"), &bytes[..4]).unwrap();
    assert!(unpack().is_err());
    assert_eq!(fs::read(path.with_extension("part")).unwrap(), &bytes[..4]);
    cancelled.store(true, Ordering::Relaxed);
    assert_eq!(unpack().unwrap_err().to_string(), "Cancelled");
}

#[test]
fn zip_paths_are_confined_to_the_staged_product() {
    use zip::write::SimpleFileOptions;
    let (temp, store) = fixture();
    let zip = |file: &str| {
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        writer
            .start_file(file, SimpleFileOptions::default())
            .unwrap();
        writer.write_all(b"data").unwrap();
        let bytes = writer.finish().unwrap().into_inner();
        let data = artifact(temp.path(), "download.zip", &bytes);
        store.unpack(
            &data,
            "unbound",
            &store.root,
            &|_, _, _| {},
            &AtomicBool::new(false),
        )
    };
    assert!(
        zip("unbound/bin/unbound.exe")
            .unwrap()
            .path()
            .join("bin/unbound.exe")
            .is_file()
    );
    for name in [
        "unbound/../escaped",
        "unbound/dir/../../escaped",
        "unbound/..\\escaped",
        "unbound/c:/escaped",
        "unbound-hub/bin/unbound",
    ] {
        assert!(zip(name).is_err(), "{name}");
        assert!(!store.root.join("escaped").exists());
    }
}

#[test]
fn tar_links_and_duplicate_entries_are_rejected() {
    let (temp, store) = fixture();
    let mut builder = tar::Builder::new(flate2::write::GzEncoder::new(
        Vec::new(),
        flate2::Compression::fast(),
    ));
    let mut link = tar::Header::new_gnu();
    link.set_entry_type(tar::EntryType::Symlink);
    link.set_size(0);
    builder
        .append_link(&mut link, "package/out", "../elsewhere")
        .unwrap();
    let data = builder.into_inner().unwrap().finish().unwrap();
    let link = artifact(temp.path(), "link.tgz", &data);
    let duplicate = tar_file(
        temp.path(),
        "duplicate.tgz",
        &[("package/file", b"a"), ("package/file", b"b")],
    );
    for bad in [link, duplicate] {
        assert!(
            store
                .unpack(
                    &bad,
                    "package",
                    &store.root,
                    &|_, _, _| {},
                    &AtomicBool::new(false)
                )
                .is_err()
        );
    }
    assert_eq!(fs::read_dir(&store.root).unwrap().count(), 0);
}

#[cfg(unix)]
#[test]
fn versions_are_independent_and_repair_preserves_running_or_previous_installations() {
    let (temp, store) = fixture();
    let release = |version: &str, actual: &str| {
        let command = format!(
            "#!/bin/sh\ncase \"$1\" in\n--version) echo unbound {actual};;\n--hub-protocol) echo 1;;\n*) exit 1;; esac\n"
        );
        Release {
            platform: platform(),
            protocol: PROTOCOL,
            version: version.into(),
            artifact: tar_file(
                temp.path(),
                &format!("engine-{version}-{actual}.tar.gz"),
                &[
                    ("unbound/bin/unbound", command.as_bytes()),
                    ("unbound/managed/Unbound.Host.dll", b"runtime"),
                ],
            ),
        }
    };
    let install = |r: &Release| store.install(r, &|_, _, _| {}, &AtomicBool::new(false));
    let old = release("6.0.6", "6.0.6");
    let first = install(&old).unwrap();
    let next = install(&release("6.0.10", "6.0.10")).unwrap();
    assert_eq!(
        store.engines(Vec::new()).unwrap(),
        [next.clone(), first.clone()]
    );
    let running = lease(&first).unwrap().unwrap();
    assert!(lease(&first).unwrap().is_some());
    assert!(install(&old).is_err());
    assert!(store.remove(&first).is_err());
    drop(running);
    assert!(install(&release("6.0.6", "6.0.7")).is_err());
    verify(&first).unwrap();
    // Recovery after interruption of the atomic repair swap.
    let dir = first.executable.parent().unwrap().parent().unwrap();
    fs::rename(dir, dir.with_file_name(".recover-6.0.6")).unwrap();
    assert_eq!(store.engines(Vec::new()).unwrap().len(), 2);
    fs::remove_file(&first.executable).unwrap();
    assert_eq!(store.engines(Vec::new()).unwrap()[1].protocol, 0);
    assert_eq!(install(&old).unwrap(), first);
    verify(&first).unwrap();
    store.remove(&first).unwrap();
    assert!(!first.executable.exists());
    verify(&next).unwrap();
    assert_eq!(store.engines(Vec::new()).unwrap(), [next]);
}

#[cfg(unix)]
#[test]
fn importing_legacy_engines_neither_bypasses_consent_nor_takes_ownership() {
    use std::os::unix::fs::PermissionsExt;
    let (temp, store) = fixture();
    let bin = temp.path().join("separate install/bin");
    fs::create_dir_all(&bin).unwrap();
    let path = bin.join("unbound");
    fs::write(
        &path,
        b"#!/bin/sh\n[ \"$1\" = --version ] || exit 1\necho unbound 1.2.3\n",
    )
    .unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    let imported = store.import(bin.parent().unwrap()).unwrap();
    assert!(!imported.managed);
    assert_eq!(imported.protocol, 0);
    assert!(verify(&imported).is_err());
    assert_eq!(store.engines(Vec::new()).unwrap(), [imported.clone()]);
    store.remove(&imported).unwrap();
    assert!(path.is_file());
    assert!(store.engines(vec![path.clone()]).unwrap().is_empty());
    assert_eq!(store.import(&path).unwrap(), imported);
}

#[cfg(unix)]
fn hub_release(dir: &Path, version: &str, launch: &str) -> Release {
    let data = format!(
        "#!/bin/sh\nif [ \"$1\" = --version ]; then echo unbound-hub {version}; exit 0; fi\n{launch}\n"
    );
    Release {
        version: version.into(),
        protocol: PROTOCOL,
        platform: platform(),
        artifact: tar_file(
            dir,
            &format!("hub-{version}.tar.gz"),
            &[("unbound-hub/bin/unbound-hub", data.as_bytes())],
        ),
    }
}

#[cfg(unix)]
#[test]
fn hub_switch_requires_a_ready_window_and_rolls_back_to_the_working_child() {
    let (temp, store) = fixture();
    let stage = |version, command| {
        store
            .stage_hub(
                &hub_release(temp.path(), version, command),
                &|_, _, _| {},
                &AtomicBool::new(false),
            )
            .unwrap()
    };
    let state = || {
        serde_json::from_slice::<serde_json::Value>(
            &fs::read(store.root.join("updates/state.json")).unwrap(),
        )
        .unwrap()
    };
    let start = || store.bootstrap(Duration::from_secs(2));
    assert!(!start().unwrap());
    stage(
        "100.0.0",
        r#"echo "$UNBOUND_HUB_ROLLBACK" > "$(dirname "$0")/result"
: > "$UNBOUND_HUB_READY""#,
    );
    assert!(state()["active"].is_null());
    assert_eq!(state()["pending"]["version"], "100.0.0");
    assert!(start().unwrap());
    let active = state()["active"].clone();
    assert_eq!(active["version"], "100.0.0");
    assert!(state()["pending"].is_null());
    stage("100.0.1", "exit 9");
    assert!(start().unwrap());
    assert_eq!(state()["active"], active);
    assert_eq!(state()["failed"], "100.0.1");
    let bin = store
        .root
        .join("updates")
        .join(active["directory"].as_str().unwrap())
        .join("app/bin");
    assert!(
        fs::read_to_string(bin.join("result"))
            .unwrap()
            .contains("Restored the previous version")
    );
    fs::write(bin.join("unbound-hub"), b"changed").unwrap();
    assert!(
        start()
            .unwrap_err()
            .to_string()
            .contains("executable has changed")
    );
    assert!(!start().unwrap());
}

#[cfg(unix)]
#[test]
fn silent_hub_startup_cannot_replace_a_working_launcher_or_cause_a_loop() {
    let (temp, store) = fixture();
    let release = hub_release(temp.path(), "100.0.0", "exec sleep 10");
    store
        .stage_hub(&release, &|_, _, _| {}, &AtomicBool::new(false))
        .unwrap();
    let start = || store.bootstrap(Duration::from_millis(80));
    assert!(start().unwrap_err().to_string().contains("Timed out"));
    assert!(!start().unwrap());
}

#[cfg(unix)]
#[test]
fn changing_an_installation_releases_the_lock_even_with_a_pending_child() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("mutation.lock");
    let change = lock(&path).unwrap();
    assert!(lock(&path).is_err());
    // Like an inherited file descriptor in the interval before exec.
    let inherited = change.0.try_clone().unwrap();
    drop(change);
    let _next = lock(&path).unwrap();
    drop(inherited);
}

#[cfg(target_os = "linux")]
#[test]
fn a_short_lived_write_handle_does_not_invalidate_a_newly_extracted_engine() {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("unbound");
    let mut output = File::create_new(&path).unwrap();
    output
        .write_all(b"#!/bin/sh\necho unbound 1.0.0\n")
        .unwrap();
    output
        .set_permissions(fs::Permissions::from_mode(0o755))
        .unwrap();
    let waiter = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(35));
        drop(output);
    });
    assert_eq!(
        engines::output(&path, "--version").unwrap(),
        "unbound 1.0.0"
    );
    waiter.join().unwrap();
}
