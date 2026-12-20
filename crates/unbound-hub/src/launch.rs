//! The Hub retains the editor process until it exits, including after the first frame.
//! A user decision is scoped to this launch. No input or a closed window means cancel.
use crate::task::{Reporter, Task};
use anyhow::{Context, Result, bail, ensure};
use std::{
    fs::{self, File},
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use unbound_compat::UnityVersion;
use unbound_hub::{
    distribution::{self, Engine},
    packages::{self, Notice},
};
use unbound_project::{
    PackageProvider as Mode, UnityInstall,
    editor_archive::{self, DownloadPlan},
    launcher,
};

#[derive(Clone)]
pub struct Request {
    pub path: PathBuf,
    pub engine: Engine,
    pub mode: Mode,
    pub approval: Option<String>,
    pub unity: Option<PathBuf>,
    pub theme: Option<String>,
}

pub struct PackageReview {
    pub mode: Mode,
    pub unity: Vec<Notice>,
    pub fingerprint: String,
}

pub enum Event {
    Runtime(String),
    References {
        release: UnityVersion,
        plan: Result<DownloadPlan>,
    },
    Packages(PackageReview),
    Remember(Mode, String),
    Forget,
    Located(PathBuf),
    Ready,
}

pub enum Decision {
    Retry,
    Download,
    Locate(PathBuf),
    Choose(Mode),
    Approve { fingerprint: String, remember: bool },
}

pub struct Session {
    pub request: Request,
    pub task: Task<()>,
    pub ready: bool,
    pub events: mpsc::Receiver<Event>,
    input: mpsc::Sender<Decision>,
}

impl Session {
    pub fn start(request: Request) -> Self {
        let (send, events) = mpsc::channel();
        let (input, receive) = mpsc::channel();
        let background = request.clone();
        let task = Task::start("Check project", move |status| {
            let bridge = Bridge {
                send,
                receive,
                status,
            };
            run(&background, &bridge)
        });
        Self {
            request,
            task,
            ready: false,
            events,
            input,
        }
    }

    pub fn answer(&self, decision: Decision) {
        let _ = self.input.send(decision);
    }
}

struct Bridge<'a> {
    send: mpsc::Sender<Event>,
    receive: mpsc::Receiver<Decision>,
    status: &'a Reporter,
}

impl Bridge<'_> {
    fn emit(&self, event: Event) -> Result<()> {
        self.send
            .send(event)
            .map_err(|_| anyhow::anyhow!("Hub closed"))
    }

    fn ask(&self, event: Event) -> Result<Decision> {
        self.emit(event)?;
        loop {
            self.status.check()?;
            match self.receive.recv_timeout(Duration::from_millis(150)) {
                Ok(answer) => return Ok(answer),
                Err(mpsc::RecvTimeoutError::Timeout) => (),
                Err(mpsc::RecvTimeoutError::Disconnected) => bail!("Cancelled"),
            }
        }
    }
}

fn editor_command(executable: &Path) -> Command {
    let mut command = Command::new(executable);
    command
        .stdin(Stdio::null())
        .env_remove("UNBOUND_HUB_STATUS")
        .env_remove("UNBOUND_HUB_READY")
        .env_remove("UNBOUND_HUB_ENGINE_LEASE")
        .env_remove("UNBOUND_ACCEPT_UNITY_DOWNLOAD");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    command
}

fn check_dotnet(executable: &Path, bridge: &Bridge<'_>) -> Result<()> {
    loop {
        bridge.status.check()?;
        let mut errors = tempfile::tempfile()?;
        let mut probe = editor_command(executable)
            .arg("--hub-dotnet")
            .stdout(Stdio::null())
            .stderr(errors.try_clone()?)
            .spawn()
            .context("Could not check the selected engine's .NET runtime")?;
        let start = Instant::now();
        loop {
            if let Some(status) = probe.try_wait()? {
                if status.success() {
                    return Ok(());
                }
                break;
            }
            if start.elapsed() > Duration::from_secs(15) || bridge.status.check().is_err() {
                let _ = probe.kill();
                let _ = probe.wait();
                bridge.status.check()?;
                bail!("The selected engine did not respond to the .NET runtime check.");
            }
            thread::sleep(Duration::from_millis(40));
        }
        errors.rewind()?;
        let mut text = String::new();
        errors.take(8192).read_to_string(&mut text)?;
        ensure!(
            matches!(bridge.ask(Event::Runtime(text))?, Decision::Retry),
            "Cancelled"
        );
    }
}

fn references(req: &Request, bridge: &Bridge<'_>) -> Result<UnityInstall> {
    let (project, release) = launcher::resolve_project_versions(&req.path);
    if let Some(path) =
        launcher::effective_custom_unity(req.unity.as_deref(), launcher::has_explicit_unity_env())
        && let Ok(installed) = UnityInstall::at(path, project)
    {
        return Ok(installed);
    }
    if let Some(installed) = UnityInstall::find_existing(project, release)? {
        return Ok(installed);
    }
    choose_references(project, release, bridge, editor_archive::plan_download)
}

fn choose_references(
    project: UnityVersion,
    release: UnityVersion,
    bridge: &Bridge<'_>,
    plan_download: impl Fn(UnityVersion) -> Result<DownloadPlan>,
) -> Result<UnityInstall> {
    let mut issue = None;
    loop {
        bridge.status.stage("Check Unity reference files");
        let plan = if let Some(error) = issue.take() {
            Err(error)
        } else {
            plan_download(release)
        };
        let available = plan.is_ok();
        match bridge.ask(Event::References { release, plan })? {
            Decision::Download if available => {
                let data = editor_archive::fetch_with_progress(
                    release,
                    |p| {
                        bridge.status.report(
                            &format!("{} · {}", p.stage, p.part_label),
                            p.overall_bytes,
                            p.overall_total_bytes.unwrap_or(0),
                        );
                    },
                    &bridge.status.cancelled,
                )?;
                return Ok(UnityInstall {
                    data,
                    version: release,
                });
            }
            Decision::Locate(path) => {
                let path = launcher::canonical_clean(&path);
                match UnityInstall::at(&path, project) {
                    Ok(install) => {
                        bridge.emit(Event::Located(path))?;
                        return Ok(install);
                    }
                    Err(err) => issue = Some(err),
                }
            }
            Decision::Retry => (),
            _ => bail!("Cancelled"),
        }
    }
}

fn prepare(
    req: &Request,
    install: &UnityInstall,
    cmd: &mut Command,
    bridge: &Bridge<'_>,
) -> Result<()> {
    let status = bridge.status;
    let report = |s: &str, n, t| status.report(s, n, t);
    let mut mode = req.mode;
    let mut approval = req.approval.clone();
    loop {
        status.check()?;
        status.stage("Resolve project packages");
        let plan = packages::plan(
            &req.path,
            &req.engine.version,
            install,
            mode,
            &report,
            &status.cancelled,
        )?;
        if approval
            .as_deref()
            .is_some_and(|saved| saved != plan.fingerprint)
        {
            bridge.emit(Event::Forget)?;
            approval = None;
        }
        if !plan.unity.is_empty() && (mode == Mode::Unbound || approval.is_none()) {
            match bridge.ask(Event::Packages(PackageReview {
                mode: plan.mode,
                unity: plan.unity.clone(),
                fingerprint: plan.fingerprint.clone(),
            }))? {
                Decision::Choose(next @ (Mode::Hybrid | Mode::Unity)) => {
                    mode = next;
                    approval = None;
                    continue;
                }
                Decision::Approve {
                    fingerprint,
                    remember,
                } if mode != Mode::Unbound && fingerprint == plan.fingerprint => {
                    if remember {
                        bridge.emit(Event::Remember(mode, fingerprint.clone()))?;
                    }
                    approval = Some(fingerprint);
                }
                _ => bail!("The package selection changed. Review the package list again."),
            }
        }
        status.check()?;
        return plan.prepare(cmd, approval.as_deref(), &report, &status.cancelled);
    }
}

fn run(req: &Request, bridge: &Bridge<'_>) -> Result<()> {
    launcher::inspect_unity_project(&req.path).map_err(anyhow::Error::msg)?;
    let _lease = distribution::lease(&req.engine)?;
    distribution::verify(&req.engine)?;
    bridge.status.stage("Check .NET runtime");
    check_dotnet(&req.engine.executable, bridge)?;
    bridge.status.check()?;
    let install = references(req, bridge)?;
    let mut cmd = editor_command(&req.engine.executable);
    cmd.arg("edit")
        .arg("-p")
        .arg(&req.path)
        .arg("--unity")
        .arg(&install.data);
    if let Some(path) = req.engine.lease_path() {
        cmd.env("UNBOUND_HUB_ENGINE_LEASE", path);
    }
    if let Some(theme) = &req.theme {
        cmd.arg("--theme").arg(theme);
    }
    prepare(req, &install, &mut cmd, bridge)?;
    supervise(
        &mut cmd,
        &unbound_project::cache_root().join("hub/logs"),
        bridge,
    )
}

fn tail(path: &Path) -> Result<String> {
    let mut file = File::open(path)?;
    let start = file.metadata()?.len().saturating_sub(16384);
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    file.take(16384).read_to_end(&mut bytes)?;
    Ok(String::from_utf8_lossy(&bytes).trim().to_owned())
}

fn supervise(cmd: &mut Command, logs: &Path, bridge: &Bridge<'_>) -> Result<()> {
    bridge.status.check()?;
    fs::create_dir_all(logs)?;
    let file = tempfile::NamedTempFile::new_in(logs)?;
    let mut reader = BufReader::new(file.reopen()?);
    let (log, path) = tempfile::Builder::new()
        .prefix("editor-")
        .suffix(".log")
        .tempfile_in(logs)?
        .keep()?;
    cmd.env("UNBOUND_HUB_STATUS", file.path())
        .stdout(log.try_clone()?)
        .stderr(log);
    bridge.status.stage("Start editor");
    let mut child = cmd.spawn().context("Could not start the editor process")?;
    let mut ready = false;
    let mut line = String::new();
    loop {
        let exit = child.try_wait()?;
        while reader.read_line(&mut line)? != 0 {
            if !line.ends_with('\n') {
                break;
            }
            let message = line.trim();
            if message == "READY" && !ready {
                ready = true;
                bridge.status.stage("Editor ready");
                bridge.emit(Event::Ready)?;
            } else if !message.is_empty() {
                bridge.status.stage(message);
            }
            line.clear();
        }
        if let Some(exit) = exit {
            if !ready || !exit.success() {
                let detail = tail(&path).unwrap_or_default();
                let reason = if ready {
                    "The editor exited unexpectedly"
                } else {
                    "The editor closed before it was ready"
                };
                bail!("{reason} ({exit}).\n{detail}\n\nLog: {}", path.display());
            }
            return Ok(());
        }
        if !ready && bridge.status.check().is_err() {
            let _ = child.kill();
            let _ = child.wait();
            bail!("Cancelled");
        }
        thread::sleep(Duration::from_millis(if ready { 500 } else { 80 }));
    }
}

#[cfg(test)]
mod reference_tests {
    use super::*;

    #[test]
    fn bad_folder_keeps_the_reference_prompt_open_until_a_valid_installation_is_located() {
        let root = tempfile::tempdir().unwrap();
        let invalid = root.path().join("empty");
        fs::create_dir(&invalid).unwrap();
        let good = root.path().join("Unity");
        for folder in ["Managed", "Resources"] {
            fs::create_dir_all(good.join("Editor/Data").join(folder)).unwrap();
        }
        let version = unbound_compat::DEFAULT_RELEASE.parse().unwrap();
        let (send, events) = mpsc::channel();
        let (actions, receive) = mpsc::channel();
        let status = Reporter::default();
        let bridge = Bridge {
            send,
            receive,
            status: &status,
        };
        actions.send(Decision::Locate(invalid)).unwrap();
        actions.send(Decision::Locate(good.clone())).unwrap();
        drop(actions);
        let install = choose_references(version, version, &bridge, |release| {
            Ok(DownloadPlan {
                release,
                target_dir: root.path().join("cache"),
                parts: vec![],
                total_bytes: None,
            })
        })
        .unwrap();
        let expected = launcher::canonical_clean(&good);
        assert!(matches!(
            events.try_recv(),
            Ok(Event::References { plan: Ok(_), .. })
        ));
        assert!(matches!(
            events.try_recv(),
            Ok(Event::References { plan: Err(_), .. })
        ));
        assert!(matches!(events.try_recv(),Ok(Event::Located(path)) if path==expected));
        assert_eq!(install.data, expected.join("Editor/Data"));
        assert_eq!(
            launcher::effective_custom_unity(Some(&expected), false),
            Some(expected.as_path())
        );
        assert!(launcher::effective_custom_unity(Some(&expected), true).is_none());
        assert!(!root.path().join("cache").exists());
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn readiness_is_explicit_and_early_exit_shows_the_real_error() {
        let tmp = tempfile::tempdir().unwrap();
        let (send, events) = mpsc::channel();
        let (_tx, receive) = mpsc::channel();
        let status = Reporter::default();
        let bridge = Bridge {
            send,
            receive,
            status: &status,
        };
        let mut cmd = Command::new("sh");
        cmd.args(["-c",r#"echo 'Compile C#' >> "$UNBOUND_HUB_STATUS"; echo 'CS1010: Newline in constant' >&2; exit 1"#]);
        let err = supervise(&mut cmd, tmp.path(), &bridge)
            .unwrap_err()
            .to_string();
        assert!(err.contains("CS1010"));
        assert_eq!(status.snapshot().stage, "Compile C#");
        assert!(events.try_recv().is_err());
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "exit 0"]);
        assert!(supervise(&mut cmd, tmp.path(), &bridge).is_err());
        let mut cmd = Command::new("sh");
        cmd.args(["-c", r#"echo READY >> "$UNBOUND_HUB_STATUS"; exit 0"#]);
        supervise(&mut cmd, tmp.path(), &bridge).unwrap();
        assert!(matches!(events.try_recv(), Ok(Event::Ready)));
    }
}

#[cfg(test)]
mod dotnet_tests {
    use super::*;

    fn failing_command(dir: &Path) -> PathBuf {
        #[cfg(unix)]
        {
            for candidate in ["/usr/bin/false", "/bin/false"] {
                let path = Path::new(candidate);
                if path.is_file() {
                    return path.to_path_buf();
                }
            }
            use std::os::unix::fs::PermissionsExt;
            let script = dir.join("fail.sh");
            fs::write(&script, "#!/bin/sh\nexit 1\n").unwrap();
            fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
            script
        }
        #[cfg(windows)]
        {
            let script = dir.join("fail.cmd");
            fs::write(&script, "@echo off\r\nexit /b 1\r\n").unwrap();
            script
        }
    }

    #[test]
    fn missing_runtime_waits_for_user_and_a_closed_prompt_cancels() {
        let tmp = tempfile::tempdir().unwrap();
        let command = failing_command(tmp.path());
        let (send, events) = mpsc::channel();
        let (tx, receive) = mpsc::channel();
        drop(tx);
        let status = Reporter::default();
        let bridge = Bridge {
            send,
            receive,
            status: &status,
        };
        let err = check_dotnet(&command, &bridge).unwrap_err();
        assert!(
            err.to_string().contains("Cancelled"),
            "expected prompt cancellation after non-zero exit, got: {err:#}"
        );
        drop(bridge);
        let event = events
            .recv_timeout(Duration::from_secs(5))
            .expect("expected Event::Runtime before timeout");
        assert!(matches!(event, Event::Runtime(_)));
    }
}
