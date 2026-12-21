//! Engine module and build toolchain management via the selected engine's `unbound modules` CLI.
//! Hub owns zero installer logic: it queries, streams NDJSON progress from, and acquires the
//! engine version lease around `<unbound> modules list|install|remove`.
use crate::distribution::{self, Engine};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

pub const ANDROID_SDK_LICENSE_URL: &str = "https://developer.android.com/studio/terms";

const MAX_LIST_BYTES: u64 = 4 * 1024 * 1024;
const MAX_STDERR_BYTES: u64 = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModuleStatus {
    pub id: String,
    pub display_name: String,
    pub version: String,
    pub installed: bool,
    pub source: Option<String>,
    pub path: Option<PathBuf>,
    pub archive_filename: String,
    pub archive_url: String,
    pub archive_size: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolchainStatus {
    pub id: String,
    pub display_name: String,
    pub installed: bool,
    pub managed: bool,
    pub path: Option<PathBuf>,
    pub version: Option<String>,
    pub license_required: bool,
    pub install_hint: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModulesStatusReport {
    pub version: String,
    pub modules: Vec<ModuleStatus>,
    pub toolchains: Vec<ToolchainStatus>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModuleProgressEvent {
    pub event: String,
    pub target: String,
    pub stage: String,
    pub message: String,
    #[serde(default)]
    pub path: Option<PathBuf>,
    #[serde(default)]
    pub bytes_downloaded: Option<u64>,
    #[serde(default)]
    pub total_bytes: Option<u64>,
}

pub fn parse_status_report(raw: &str) -> Result<ModulesStatusReport> {
    let trimmed = raw.trim();
    ensure!(
        !trimmed.is_empty(),
        "Engine returned an empty modules report"
    );
    serde_json::from_str(trimmed).context("Could not parse engine modules status JSON")
}

pub fn parse_progress_line(line: &str) -> Option<ModuleProgressEvent> {
    let trimmed = line.trim();
    if !trimmed.starts_with('{') {
        return None;
    }
    serde_json::from_str(trimmed).ok()
}

pub fn requires_android_license(target: &str) -> bool {
    matches!(
        target.trim().to_ascii_lowercase().as_str(),
        "android-sdk" | "android-tools" | "android-ndk" | "ndk"
    )
}

pub fn is_managed_toolchain_target(id: &str) -> bool {
    matches!(id, "jdk" | "android-sdk" | "android-ndk" | "android-tools")
}

pub fn can_remove_module(module: &ModuleStatus) -> bool {
    module.installed && module.source.as_deref() == Some("cache")
}

pub fn can_remove_toolchain(toolchain: &ToolchainStatus) -> bool {
    toolchain.installed && toolchain.managed && is_managed_toolchain_target(&toolchain.id)
}

fn base_command(executable: &Path) -> Command {
    let mut cmd = Command::new(executable);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    cmd.stdin(Stdio::null())
        .env_remove("UNBOUND_HUB_ENGINE_LEASE")
        .env_remove("UNBOUND_HUB_STATUS")
        .env_remove("UNBOUND_ACCEPT_ANDROID_LICENSE");
    cmd
}

/// Drains `reader` to EOF without closing the pipe early (avoiding `SIGPIPE`/`EPIPE` in the child
/// if output exceeds `limit`), retaining at most `limit` bytes in memory and decoding lossily so
/// invalid UTF-8 bytes never abort collection.
fn drain_bounded<R: Read>(mut reader: R, limit: usize) -> String {
    let mut kept = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        match reader.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                if kept.len() < limit {
                    let take = (limit - kept.len()).min(n);
                    kept.extend_from_slice(&chunk[..take]);
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    String::from_utf8_lossy(&kept).into_owned()
}

fn run_capture(executable: &Path, args: &[&str], timeout: Duration) -> Result<String> {
    let mut cmd = base_command(executable);
    cmd.args(args).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = distribution::spawn_command(&mut cmd)
        .with_context(|| format!("Cannot start {}", executable.display()))?;

    let stdout_pipe = child.stdout.take().context("Missing child stdout pipe")?;
    let stderr_pipe = child.stderr.take().context("Missing child stderr pipe")?;
    let stdout_thread = thread::spawn(move || drain_bounded(stdout_pipe, MAX_LIST_BYTES as usize));
    let stderr_thread =
        thread::spawn(move || drain_bounded(stderr_pipe, MAX_STDERR_BYTES as usize));

    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if start.elapsed() > timeout {
            let _ = child.kill();
            let _ = child.wait();
            bail!(
                "Timed out running {} {}",
                executable.display(),
                args.join(" ")
            );
        }
        thread::sleep(Duration::from_millis(15));
    };

    let stdout = stdout_thread.join().unwrap_or_default();
    let stderr = stderr_thread.join().unwrap_or_default();
    if !status.success() {
        let detail = stderr.trim();
        if detail.is_empty() {
            bail!(
                "{} {} exited with {status}",
                executable.display(),
                args.join(" ")
            );
        }
        bail!("{detail}");
    }
    Ok(stdout)
}

/// Returns `true` only if `executable` supports `modules list --json`.
/// Uses `modules list --help` so probing performs zero disk or toolchain scans and stays fast
/// (~2 ms); older engines that predate `unbound modules` exit non-zero and return `false`.
pub fn probe_support(executable: &Path) -> bool {
    run_capture(
        executable,
        &["modules", "list", "--help"],
        Duration::from_secs(5),
    )
    .is_ok_and(|out| out.contains("--json"))
}

fn probe_dotnet_toolchain(executable: &Path) -> ToolchainStatus {
    let install_hint = format!(
        "Install .NET 10 Runtime ({})",
        unbound_project::launcher::DOTNET_DOWNLOAD_URL
    );
    match run_capture(executable, &["--hub-dotnet"], Duration::from_secs(5)) {
        Ok(out) => {
            let trimmed = out.trim();
            let path = (!trimmed.is_empty()).then(|| PathBuf::from(trimmed));
            ToolchainStatus {
                id: "dotnet".to_string(),
                display_name: ".NET 10 Runtime".to_string(),
                installed: true,
                managed: false,
                path,
                version: Some("10".to_string()),
                license_required: false,
                install_hint,
            }
        }
        Err(_) => ToolchainStatus {
            id: "dotnet".to_string(),
            display_name: ".NET 10 Runtime".to_string(),
            installed: false,
            managed: false,
            path: None,
            version: None,
            license_required: false,
            install_hint,
        },
    }
}

/// Queries the selected engine's installed modules and detected toolchains while holding its lease.
pub fn list(engine: &Engine) -> Result<ModulesStatusReport> {
    let _lease = distribution::lease(engine)?;
    let stdout = run_capture(
        &engine.executable,
        &["modules", "list", "--json"],
        Duration::from_secs(15),
    )?;
    let mut report = parse_status_report(&stdout)?;
    if !report.toolchains.iter().any(|tc| tc.id == "dotnet") {
        report
            .toolchains
            .push(probe_dotnet_toolchain(&engine.executable));
    }
    Ok(report)
}

/// Installs `target` via `<engine> modules install <target> --json-progress` while holding the
/// engine version lease so concurrent Repair/Update/Remove cannot race against module operations.
pub fn install(
    engine: &Engine,
    target: &str,
    accept_android_license: bool,
    on_event: &mut dyn FnMut(&ModuleProgressEvent),
    cancelled: &AtomicBool,
) -> Result<()> {
    ensure!(
        !requires_android_license(target) || accept_android_license,
        "Accept the Google Android SDK License ({ANDROID_SDK_LICENSE_URL}) before installing {target}."
    );
    let mut args = vec!["modules", "install", target, "--json-progress"];
    if accept_android_license {
        args.push("--accept-android-license");
    }
    run_streaming(engine, &args, on_event, cancelled)
}

/// Removes `target` via `<engine> modules remove <target> --json-progress` while holding the
/// engine version lease.
pub fn remove(
    engine: &Engine,
    target: &str,
    on_event: &mut dyn FnMut(&ModuleProgressEvent),
    cancelled: &AtomicBool,
) -> Result<()> {
    run_streaming(
        engine,
        &["modules", "remove", target, "--json-progress"],
        on_event,
        cancelled,
    )
}

fn run_streaming(
    engine: &Engine,
    args: &[&str],
    on_event: &mut dyn FnMut(&ModuleProgressEvent),
    cancelled: &AtomicBool,
) -> Result<()> {
    ensure!(!cancelled.load(Ordering::Acquire), "Cancelled");
    let _lease = distribution::lease(engine)?;

    let mut cmd = base_command(&engine.executable);
    cmd.args(args).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = distribution::spawn_command(&mut cmd)
        .with_context(|| format!("Cannot start {}", engine.executable.display()))?;

    let stdout_pipe = child.stdout.take().context("Missing child stdout pipe")?;
    let stderr_pipe = child.stderr.take().context("Missing child stderr pipe")?;

    let (line_tx, line_rx) = mpsc::channel::<String>();
    let stdout_thread = thread::spawn(move || {
        let mut reader = BufReader::new(stdout_pipe);
        let mut raw_line = Vec::new();
        loop {
            raw_line.clear();
            match reader.read_until(b'\n', &mut raw_line) {
                Ok(0) => break,
                Ok(_) => {
                    let text = String::from_utf8_lossy(&raw_line).into_owned();
                    if line_tx.send(text).is_err() {
                        break;
                    }
                }
                Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
    });
    let stderr_thread =
        thread::spawn(move || drain_bounded(stderr_pipe, MAX_STDERR_BYTES as usize));

    let mut non_json_lines: Vec<String> = Vec::new();
    let mut handle_line = |line: String| {
        if let Some(ev) = parse_progress_line(&line) {
            on_event(&ev);
        } else {
            let trimmed = line.trim();
            if !trimmed.is_empty() && non_json_lines.len() < 32 {
                non_json_lines.push(trimmed.to_owned());
            }
        }
    };

    let status = loop {
        while let Ok(line) = line_rx.try_recv() {
            handle_line(line);
        }
        if cancelled.load(Ordering::Acquire) {
            let _ = child.kill();
            let _ = child.wait();
            drop(line_rx);
            bail!("Cancelled");
        }
        if let Some(status) = child.try_wait()? {
            break status;
        }
        match line_rx.recv_timeout(Duration::from_millis(60)) {
            Ok(line) => handle_line(line),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                // Wait for process exit once stdout closes.
                thread::sleep(Duration::from_millis(20));
            }
        }
    };

    let _ = stdout_thread.join();
    while let Ok(line) = line_rx.try_recv() {
        handle_line(line);
    }
    let stderr = stderr_thread.join().unwrap_or_default();

    if !status.success() {
        let stderr_trimmed = stderr.trim();
        if !stderr_trimmed.is_empty() {
            bail!("{stderr_trimmed}");
        }
        if !non_json_lines.is_empty() {
            bail!("{}", non_json_lines.join("\n"));
        }
        bail!("Command exited with {status}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::{self, File};
    use std::sync::Arc;

    #[test]
    fn parses_modules_list_json_and_ndjson_progress_events() {
        let raw = r#"{
            "version": "6.0.6",
            "modules": [
                {
                    "id": "linux",
                    "displayName": "Linux Playback Engine",
                    "version": "6.0.6",
                    "installed": true,
                    "source": "adjacent",
                    "path": "/opt/unbound/playback-engines/linux",
                    "archiveFilename": "unbound-player-linux-x86_64.tar.gz",
                    "archiveUrl": "https://example.com/linux.tar.gz",
                    "archiveSize": 52428800
                },
                {
                    "id": "android",
                    "displayName": "Android Playback Engine",
                    "version": "6.0.6",
                    "installed": false,
                    "source": null,
                    "path": null,
                    "archiveFilename": "unbound-player-android.tar.gz",
                    "archiveUrl": "https://example.com/android.tar.gz",
                    "archiveSize": null
                }
            ],
            "toolchains": [
                {
                    "id": "jdk",
                    "displayName": "OpenJDK (17+)",
                    "installed": true,
                    "managed": true,
                    "path": "/cache/toolchains/jdk",
                    "version": "javac 17.0.13",
                    "licenseRequired": false,
                    "installHint": "unbound modules install jdk"
                },
                {
                    "id": "android-sdk",
                    "displayName": "Android SDK",
                    "installed": false,
                    "managed": false,
                    "path": null,
                    "version": null,
                    "licenseRequired": true,
                    "installHint": "unbound modules install android-tools --accept-android-license"
                }
            ]
        }"#;

        let report = parse_status_report(raw).unwrap();
        assert_eq!(report.version, "6.0.6");
        assert_eq!(report.modules.len(), 2);
        assert!(report.modules[0].installed);
        assert!(!can_remove_module(&report.modules[0]));
        assert!(!report.modules[1].installed);
        assert_eq!(report.toolchains.len(), 2);
        assert!(can_remove_toolchain(&report.toolchains[0]));
        assert!(report.toolchains[1].license_required);

        let cached = ModuleStatus {
            source: Some("cache".into()),
            ..report.modules[0].clone()
        };
        assert!(can_remove_module(&cached));

        let ev1 = parse_progress_line(
            r#"{"event":"progress","target":"android","stage":"download","message":"Downloading Android","bytesDownloaded":1048576,"totalBytes":4194304}"#,
        )
        .unwrap();
        assert_eq!(ev1.event, "progress");
        assert_eq!(ev1.target, "android");
        assert_eq!(ev1.stage, "download");
        assert_eq!(ev1.bytes_downloaded, Some(1048576));
        assert_eq!(ev1.total_bytes, Some(4194304));

        let ev2 = parse_progress_line(
            r#"{"event":"done","target":"android","stage":"install","message":"Installed","path":"/cache/android"}"#,
        )
        .unwrap();
        assert_eq!(ev2.event, "done");
        assert_eq!(ev2.path, Some(PathBuf::from("/cache/android")));

        assert!(parse_progress_line("").is_none());
        assert!(parse_progress_line("not json").is_none());
        assert!(parse_status_report("").is_err());
        assert!(parse_status_report("{invalid").is_err());
    }

    #[test]
    fn android_license_gating_rejects_unconsented_install_before_spawn() {
        assert!(requires_android_license("android-sdk"));
        assert!(requires_android_license("android-tools"));
        assert!(requires_android_license("android-ndk"));
        assert!(requires_android_license("ndk"));
        assert!(requires_android_license(" Android-SDK "));
        assert!(requires_android_license("NDK"));
        assert!(!requires_android_license("android"));
        assert!(!requires_android_license("ios"));
        assert!(!requires_android_license("jdk"));

        let fake_engine = Engine {
            version: "6.0.6".into(),
            executable: PathBuf::from("/nonexistent/unbound"),
            managed: false,
            protocol: 1,
            supports_modules: true,
        };
        let cancelled = AtomicBool::new(false);
        for target in [
            "android-sdk",
            "android-tools",
            "android-ndk",
            "ndk",
            " Android-Tools ",
        ] {
            let err = install(&fake_engine, target, false, &mut |_| {}, &cancelled).unwrap_err();
            assert!(
                err.to_string().contains(ANDROID_SDK_LICENSE_URL),
                "expected Android SDK license URL in error for {target}, got: {err:#}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn older_engine_fallback_streaming_eula_flag_and_lease_locking() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().unwrap();

        // 1. Older engine that does not understand `modules list --json` returns false cleanly.
        let legacy_exe = tmp.path().join("legacy-unbound");
        fs::write(
            &legacy_exe,
            "#!/bin/sh\ncase \"$1\" in\n--version) echo unbound 6.0.4;;\n--hub-protocol) echo 1;;\n*) echo 'unrecognized subcommand' >&2; exit 2;;\nesac\n",
        )
        .unwrap();
        fs::set_permissions(&legacy_exe, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(!probe_support(&legacy_exe));

        // 2. Managed modern engine with a real lease file, NDJSON progress streaming, and EULA check.
        let engines_dir = tmp.path().join("engines");
        let bin_dir = engines_dir.join("6.0.6/bin");
        fs::create_dir_all(&bin_dir).unwrap();
        let lease_file = engines_dir.join(".6.0.6.lease");
        File::create(&lease_file).unwrap();

        let marker = tmp.path().join("install-started");
        let gate = tmp.path().join("allow-finish");
        let argv_log = tmp.path().join("argv.txt");
        let modern_exe = bin_dir.join("unbound");
        let script = format!(
            r#"#!/bin/sh
if [ "$1" = "--hub-dotnet" ]; then
  echo "/opt/dotnet"
  exit 0
fi
if [ "$1" = "modules" ] && [ "$2" = "list" ] && [ "$3" = "--help" ]; then
  echo "List installed PlaybackEngine modules and toolchains"
  echo "  --json  Output structured JSON"
  exit 0
fi
if [ "$1" = "modules" ] && [ "$2" = "list" ] && [ "$3" = "--json" ]; then
  echo '{{"version":"6.0.6","modules":[{{"id":"android","displayName":"Android Playback Engine","version":"6.0.6","installed":false,"source":null,"path":null,"archiveFilename":"android.tar.gz","archiveUrl":"https://example.com/a.tar.gz","archiveSize":1024}}],"toolchains":[{{"id":"android-sdk","displayName":"Android SDK","installed":false,"managed":false,"path":null,"version":null,"licenseRequired":true,"installHint":"unbound modules install android-tools --accept-android-license"}}]}}'
  exit 0
fi
if [ "$1" = "modules" ] && [ "$2" = "install" ]; then
  printf '%s\n' "$@" > "{argv}"
  printf 'ENV=%s\n' "${{UNBOUND_ACCEPT_ANDROID_LICENSE:-unset}}" >> "{argv}"
  echo '{{"event":"start","target":"android-sdk","stage":"resolve","message":"Resolving Android SDK"}}'
  echo '{{"event":"progress","target":"android-sdk","stage":"download","message":"Downloading SDK","bytesDownloaded":512,"totalBytes":1024}}'
  : > "{marker}"
  i=0
  while [ ! -f "{gate}" ] && [ "$i" -lt 200 ]; do
    sleep 0.02
    i=$((i + 1))
  done
  echo '{{"event":"done","target":"android-sdk","stage":"install","message":"Installed Android SDK","path":"/cache/android-sdk"}}'
  exit 0
fi
exit 1
"#,
            argv = argv_log.display(),
            marker = marker.display(),
            gate = gate.display(),
        );
        fs::write(&modern_exe, script).unwrap();
        fs::set_permissions(&modern_exe, fs::Permissions::from_mode(0o755)).unwrap();

        assert!(probe_support(&modern_exe));
        let engine = Engine {
            version: "6.0.6".into(),
            executable: modern_exe,
            managed: true,
            protocol: 1,
            supports_modules: true,
        };
        assert_eq!(engine.lease_path().as_deref(), Some(lease_file.as_path()));

        let report = list(&engine).unwrap();
        assert_eq!(report.modules.len(), 1);
        assert!(
            report
                .toolchains
                .iter()
                .any(|tc| tc.id == "dotnet" && tc.installed),
            "expected .NET toolchain probed via --hub-dotnet"
        );

        // Start install in a background thread and verify the engine lease is held while running.
        let engine_bg = engine.clone();
        let cancelled = Arc::new(AtomicBool::new(false));
        let cancelled_bg = cancelled.clone();
        let handle = thread::spawn(move || {
            let mut events = Vec::new();
            install(
                &engine_bg,
                "android-sdk",
                true,
                &mut |ev| events.push(ev.clone()),
                &cancelled_bg,
            )
            .unwrap();
            events
        });

        let start = Instant::now();
        while !marker.exists() && start.elapsed() < Duration::from_secs(5) {
            thread::sleep(Duration::from_millis(15));
        }
        assert!(marker.exists(), "install child never reached marker");

        // Exclusive lock (used by Repair / Uninstall) must fail while modules install holds shared lease.
        let exclusive = File::options()
            .read(true)
            .write(true)
            .open(&lease_file)
            .unwrap();
        assert!(
            exclusive.try_lock().is_err(),
            "engine lease must block exclusive repair/remove lock during modules install"
        );

        // Release child and verify all NDJSON events + --accept-android-license flag.
        fs::write(&gate, b"go").unwrap();
        let events = handle.join().unwrap();
        assert_eq!(events.len(), 3);
        assert_eq!(events[0].event, "start");
        assert_eq!(events[1].bytes_downloaded, Some(512));
        assert_eq!(events[1].total_bytes, Some(1024));
        assert_eq!(events[2].event, "done");

        let argv_text = fs::read_to_string(&argv_log).unwrap();
        assert!(argv_text.contains("--accept-android-license"));
        assert!(argv_text.contains("ENV=unset"));

        // After install finishes, exclusive lock succeeds again.
        exclusive
            .try_lock()
            .expect("lease should be released after modules install completes");
    }

    #[cfg(unix)]
    #[test]
    fn cancellation_remove_errors_large_stderr_non_utf8_and_timeout() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().unwrap();
        let engines_dir = tmp.path().join("engines");
        let bin_dir = engines_dir.join("6.0.6/bin");
        fs::create_dir_all(&bin_dir).unwrap();
        let lease_file = engines_dir.join(".6.0.6.lease");
        File::create(&lease_file).unwrap();

        let started = tmp.path().join("started");
        let exe = bin_dir.join("unbound");
        let script = format!(
            r#"#!/bin/sh
if [ "$1" = "modules" ] && [ "$2" = "install" ] && [ "$3" = "hang" ]; then
  : > "{started}"
  exec sleep 30
fi
if [ "$1" = "modules" ] && [ "$2" = "install" ] && [ "$3" = "fail-stderr" ]; then
  echo "sdkmanager failed: checksum mismatch" >&2
  exit 3
fi
if [ "$1" = "modules" ] && [ "$2" = "install" ] && [ "$3" = "fail-stdout" ]; then
  echo "plain stdout failure line"
  exit 4
fi
if [ "$1" = "modules" ] && [ "$2" = "install" ] && [ "$3" = "noisy" ]; then
  # Write >100 KiB to stderr (must be drained without SIGPIPE) and invalid UTF-8 on stdout before valid NDJSON.
  dd if=/dev/zero bs=1024 count=100 2>/dev/null | tr '\0' 'E' >&2
  printf 'bad-utf8-\377-line\n'
  echo '{{"event":"done","target":"noisy","stage":"install","message":"Completed noisy install"}}'
  exit 0
fi
if [ "$1" = "modules" ] && [ "$2" = "remove" ]; then
  : > "{started}"
  echo '{{"event":"start","target":"android","stage":"remove","message":"Removing Android"}}'
  sleep 0.15
  echo '{{"event":"done","target":"android","stage":"remove","message":"Removed Android"}}'
  exit 0
fi
if [ "$1" = "slow-capture" ]; then
  exec sleep 5
fi
exit 1
"#,
            started = started.display()
        );
        fs::write(&exe, script).unwrap();
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).unwrap();

        let engine = Engine {
            version: "6.0.6".into(),
            executable: exe.clone(),
            managed: true,
            protocol: 1,
            supports_modules: true,
        };

        // 1. Cancellation kills the running child promptly and releases the engine lease.
        let engine_bg = engine.clone();
        let cancelled = Arc::new(AtomicBool::new(false));
        let cancelled_bg = cancelled.clone();
        let handle =
            thread::spawn(move || install(&engine_bg, "hang", false, &mut |_| {}, &cancelled_bg));
        let wait_start = Instant::now();
        while !started.exists() && wait_start.elapsed() < Duration::from_secs(5) {
            thread::sleep(Duration::from_millis(15));
        }
        assert!(started.exists(), "hang child never started");
        cancelled.store(true, Ordering::Release);
        let cancel_err = handle.join().unwrap().unwrap_err();
        assert!(cancel_err.to_string().contains("Cancelled"));
        let exclusive = File::options()
            .read(true)
            .write(true)
            .open(&lease_file)
            .unwrap();
        exclusive
            .try_lock()
            .expect("lease must be released after cancellation");
        drop(exclusive);

        // 2. Non-zero exit propagates stderr and falls back to non-JSON stdout lines.
        let no_cancel = AtomicBool::new(false);
        let err = install(&engine, "fail-stderr", false, &mut |_| {}, &no_cancel).unwrap_err();
        assert!(
            err.to_string().contains("checksum mismatch"),
            "got: {err:#}"
        );
        let err = install(&engine, "fail-stdout", false, &mut |_| {}, &no_cancel).unwrap_err();
        assert!(
            err.to_string().contains("plain stdout failure line"),
            "got: {err:#}"
        );

        // 3. >64 KiB stderr does not SIGPIPE the child, and non-UTF-8 stdout does not drop subsequent NDJSON.
        let mut noisy_events = Vec::new();
        install(
            &engine,
            "noisy",
            false,
            &mut |ev| noisy_events.push(ev.clone()),
            &no_cancel,
        )
        .expect("large stderr + invalid UTF-8 stdout must not fail child");
        assert_eq!(noisy_events.len(), 1);
        assert_eq!(noisy_events[0].event, "done");

        // 4. `remove` streams NDJSON progress and holds/releases the engine lease.
        let _ = fs::remove_file(&started);
        let engine_rm = engine.clone();
        let rm_handle = thread::spawn(move || {
            let mut events = Vec::new();
            let c = AtomicBool::new(false);
            remove(&engine_rm, "android", &mut |ev| events.push(ev.clone()), &c).unwrap();
            events
        });
        let rm_start = Instant::now();
        while !started.exists() && rm_start.elapsed() < Duration::from_secs(5) {
            thread::sleep(Duration::from_millis(10));
        }
        assert!(started.exists());
        let rm_events = rm_handle.join().unwrap();
        assert_eq!(rm_events.len(), 2);
        assert_eq!(rm_events[0].stage, "remove");
        assert_eq!(rm_events[1].event, "done");
        let exclusive = File::options()
            .read(true)
            .write(true)
            .open(&lease_file)
            .unwrap();
        exclusive
            .try_lock()
            .expect("lease must be released after remove");
        drop(exclusive);

        // 5. `run_capture` enforces timeout and kills hung child.
        let timeout_err =
            run_capture(&exe, &["slow-capture"], Duration::from_millis(120)).unwrap_err();
        assert!(
            timeout_err.to_string().contains("Timed out"),
            "got: {timeout_err:#}"
        );
    }
}
