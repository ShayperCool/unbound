use super::EditSession;
use anyhow::Context;
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    process::Command,
    sync::mpsc::SyncSender,
    time::{Duration, Instant},
};
use unbound_mcp::{ToolOutput, parse_nunit_xml};

impl EditSession {
    pub(super) fn spawn_tests_run(&self, args: Value, reply: SyncSender<ToolOutput>) {
        let mode = args
            .get("mode")
            .and_then(|v| v.as_str())
            .unwrap_or("EditMode")
            .to_string();
        let platform = match mode.to_ascii_lowercase().as_str() {
            "editmode" | "editor" => "EditMode".to_string(),
            "playmode" | "play" => "PlayMode".to_string(),
            other => {
                let _ = reply.send(self.error_out(
                    "invalid_argument",
                    &format!("tests_run 'mode' must be 'EditMode' or 'PlayMode', got '{other}'."),
                ));
                return;
            }
        };

        let filter = args
            .get("filter")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        let category = args
            .get("category")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        let assembly_names = args
            .get("assemblyNames")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());

        let project_root = self.project_root.clone();
        let unbound_dir = self.unbound_dir.clone();
        let target = self.target.clone();
        let phase_str = self.mcp.shared().phase().as_str().to_string();

        if let Err(e) = std::thread::Builder::new()
            .name("unbound-mcp-tests".into())
            .spawn(move || {
                let out = run_tests_subprocess(
                    &project_root,
                    &unbound_dir,
                    &target,
                    &platform,
                    filter.as_deref(),
                    category.as_deref(),
                    assembly_names.as_deref(),
                    &phase_str,
                );
                let _ = reply.send(out);
            })
        {
            tracing::error!("failed to spawn tests_run worker thread: {e}");
        }
    }

    pub(super) fn spawn_build_command(&self, args: Value, reply: SyncSender<ToolOutput>) {
        let action = args
            .get("action")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let phase_str = self.mcp.shared().phase().as_str().to_string();

        match action.as_str() {
            "list_targets" => {
                let err_reply = reply.clone();
                if let Err(e) = std::thread::Builder::new()
                    .name("unbound-mcp-build-targets".into())
                    .spawn(move || {
                        let host_os = unbound_build::targets::current_host_os();
                        let targets = unbound_build::targets::list_available_build_targets(host_os);
                        let _ = reply.send(ToolOutput::Json(json!({
                            "hostOs": host_os,
                            "targets": targets,
                        })));
                    })
                {
                    tracing::error!("failed to spawn build list_targets thread: {e}");
                    let _ = err_reply.send(self.error_out(
                        "build_spawn_failed",
                        &format!("Failed to start build target probe worker: {e}"),
                    ));
                }
            }
            "run" => {
                let target_raw = match args.get("target").and_then(|v| v.as_str()) {
                    Some(t) if !t.trim().is_empty() => t.trim().to_string(),
                    _ => {
                        let _ = reply.send(self.error_out(
                            "invalid_argument",
                            "build action 'run' requires string 'target'.",
                        ));
                        return;
                    }
                };
                let target_id = match unbound_build::targets::BuildTargetId::parse(&target_raw) {
                    Ok(t) => t,
                    Err(e) => {
                        let _ = reply.send(self.error_out("invalid_argument", &e.to_string()));
                        return;
                    }
                };
                let output_path = args
                    .get("outputPath")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(PathBuf::from);
                let development = args
                    .get("development")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let scenes: Vec<String> = match args.get("scenes") {
                    None | Some(Value::Null) => Vec::new(),
                    Some(Value::Array(arr)) => {
                        let mut out = Vec::with_capacity(arr.len());
                        for item in arr {
                            let Some(raw) = item.as_str().map(str::trim).filter(|s| !s.is_empty())
                            else {
                                let _ = reply.send(self.error_out(
                                    "invalid_argument",
                                    "Each entry in 'scenes' must be a non-empty string.",
                                ));
                                return;
                            };
                            let normalized = raw.replace('\\', "/");
                            let p = std::path::Path::new(&normalized);
                            if p.is_absolute()
                                || p.components().any(|c| {
                                    matches!(
                                        c,
                                        std::path::Component::ParentDir
                                            | std::path::Component::RootDir
                                            | std::path::Component::Prefix(_)
                                    )
                                })
                            {
                                let _ = reply.send(self.error_out(
                                    "invalid_argument",
                                    &format!("Invalid scene path '{raw}': must be project-relative without '..'."),
                                ));
                                return;
                            }
                            out.push(normalized);
                        }
                        out
                    }
                    Some(_) => {
                        let _ = reply.send(self.error_out(
                            "invalid_argument",
                            "Parameter 'scenes' must be an array of strings.",
                        ));
                        return;
                    }
                };
                let timeout_seconds = args
                    .get("timeoutSeconds")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(unbound_mcp::facade::DEFAULT_BUILD_TIMEOUT_SECONDS)
                    .clamp(
                        unbound_mcp::facade::MIN_BUILD_TIMEOUT_SECONDS,
                        unbound_mcp::facade::MAX_BUILD_TIMEOUT_SECONDS,
                    );
                let mut effective_timeout = Duration::from_secs(timeout_seconds);
                if let Some(timeout_ms) = args.get("timeoutMs").and_then(|v| v.as_u64()) {
                    effective_timeout = effective_timeout.min(Duration::from_millis(timeout_ms));
                }

                let project_root = self.project_root.clone();
                let unbound_dir = self.unbound_dir.clone();
                let err_reply = reply.clone();
                if let Err(e) = std::thread::Builder::new()
                    .name("unbound-mcp-build-run".into())
                    .spawn(move || {
                        let out = run_build_subprocess(
                            &project_root,
                            &unbound_dir,
                            target_id,
                            output_path.as_deref(),
                            development,
                            &scenes,
                            effective_timeout,
                            &phase_str,
                        );
                        let _ = reply.send(out);
                    })
                {
                    tracing::error!("failed to spawn build run thread: {e}");
                    let _ = err_reply.send(self.error_out(
                        "build_spawn_failed",
                        &format!("Failed to start build worker thread: {e}"),
                    ));
                }
            }
            other => {
                let _ = reply.send(self.error_out(
                    "invalid_argument",
                    &format!(
                        "Invalid action '{other}' for tool 'build'. Allowed actions: list_targets, run"
                    ),
                ));
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run_tests_subprocess(
    project_root: &PathBuf,
    unbound_dir: &PathBuf,
    target: &str,
    platform: &str,
    filter: Option<&str>,
    category: Option<&str>,
    assembly_names: Option<&str>,
    phase: &str,
) -> ToolOutput {
    let exe = match std::env::current_exe().context("locate unbound executable") {
        Ok(p) => p,
        Err(e) => {
            return ToolOutput::Error {
                code: "test_run_failed".into(),
                message: e.to_string(),
                stack_trace: None,
                phase: phase.into(),
                details: None,
            };
        }
    };

    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let results_dir = unbound_dir.join("TestResults");
    let _ = std::fs::create_dir_all(&results_dir);
    let xml_path = results_dir.join(format!("mcp-{platform}-{stamp}.xml"));

    let mut cmd = Command::new(&exe);
    cmd.arg("--project-data").arg(unbound_dir);
    if let Ok(unity) = std::env::var("UNBOUND_UNITY") {
        if !unity.is_empty() {
            cmd.arg("--unity").arg(unity);
        }
    }
    cmd.arg("test")
        .arg("-p")
        .arg(project_root)
        .arg("--target")
        .arg(target)
        .arg("--platform")
        .arg(platform)
        .arg("--results")
        .arg(&xml_path);
    if let Some(f) = filter {
        if !f.is_empty() {
            cmd.arg("--filter").arg(f);
        }
    }
    if let Some(c) = category {
        if !c.is_empty() {
            cmd.arg("--category").arg(c);
        }
    }
    if let Some(a) = assembly_names {
        if !a.is_empty() {
            cmd.arg("--assembly-names").arg(a);
        }
    }

    let output = match cmd.output() {
        Ok(o) => o,
        Err(e) => {
            return ToolOutput::Error {
                code: "test_run_failed".into(),
                message: format!("Failed to launch `unbound test`: {e}"),
                stack_trace: None,
                phase: phase.into(),
                details: None,
            };
        }
    };

    let exit_code = output.status.code().unwrap_or(-1);
    let stderr_tail = String::from_utf8_lossy(&output.stderr);
    let stdout_tail = String::from_utf8_lossy(&output.stdout);

    if xml_path.exists() {
        let xml_text = std::fs::read_to_string(&xml_path);
        let _ = std::fs::remove_file(&xml_path);
        match xml_text
            .and_then(|t| parse_nunit_xml(&t).map_err(|e| std::io::Error::other(e.to_string())))
        {
            Ok(report) => {
                return ToolOutput::Json(json!({
                    "mode": platform,
                    "exitCode": exit_code,
                    "result": report.result,
                    "total": report.total,
                    "passed": report.passed,
                    "failed": report.failed,
                    "skipped": report.skipped,
                    "inconclusive": report.inconclusive,
                    "duration": report.duration,
                    "tests": report.test_cases,
                }));
            }
            Err(e) => {
                return ToolOutput::Error {
                    code: "test_parse_failed".into(),
                    message: format!("Failed to parse NUnit XML results: {e}"),
                    stack_trace: None,
                    phase: phase.into(),
                    details: Some(json!({ "exitCode": exit_code })),
                };
            }
        }
    }

    let _ = std::fs::remove_file(&xml_path);
    ToolOutput::Error {
        code: "test_run_failed".into(),
        message: format!(
            "`unbound test --platform {platform}` exited with code {exit_code} without producing NUnit XML results."
        ),
        stack_trace: None,
        phase: phase.into(),
        details: Some(json!({
            "exitCode": exit_code,
            "stdout": stdout_tail.chars().rev().take(4000).collect::<String>().chars().rev().collect::<String>(),
            "stderr": stderr_tail.chars().rev().take(4000).collect::<String>().chars().rev().collect::<String>(),
        })),
    }
}

const MAX_BUILD_LOG_LINES: usize = 400;
const MAX_BUILD_LOG_BYTES: usize = 64 * 1024;

#[allow(clippy::too_many_arguments)]
fn run_build_subprocess(
    project_root: &std::path::Path,
    unbound_dir: &std::path::Path,
    target: unbound_build::targets::BuildTargetId,
    output_path: Option<&std::path::Path>,
    development: bool,
    scenes: &[String],
    timeout: Duration,
    phase: &str,
) -> ToolOutput {
    use std::process::Stdio;

    let started = Instant::now();
    let target_name = target.as_str();

    let resolved_out = match output_path {
        Some(p) if p.is_absolute() => p.to_path_buf(),
        Some(p) => project_root.join(p),
        None => {
            let base = unbound_dir.join("Builds").join(target_name);
            if target == unbound_build::targets::BuildTargetId::Android {
                base.join("player.apk")
            } else {
                base
            }
        }
    };

    if let Err(e) = unbound_build::build_desktop::validate_output_not_inside_project_sources(
        project_root,
        &resolved_out,
    ) {
        return ToolOutput::Error {
            code: "invalid_argument".into(),
            message: e.to_string(),
            stack_trace: None,
            phase: phase.into(),
            details: None,
        };
    }

    let exe = match std::env::current_exe().context("locate unbound executable") {
        Ok(p) => p,
        Err(e) => {
            return ToolOutput::Json(json!({
                "ok": false,
                "target": target_name,
                "artifactPath": Value::Null,
                "durationMs": started.elapsed().as_millis() as u64,
                "exitCode": -1,
                "timedOut": false,
                "error": e.to_string(),
                "logs": [],
                "logsTruncated": false,
            }));
        }
    };

    // Isolate the child build's project-data directory from the live EditSession's ProjectView.
    let build_project_data = unbound_dir.join("BuildRunnerData");
    let _ = std::fs::create_dir_all(&build_project_data);

    let mut cmd = Command::new(&exe);
    cmd.arg("--project-data").arg(&build_project_data);
    if let Ok(unity) = std::env::var("UNBOUND_UNITY")
        && !unity.is_empty()
    {
        cmd.arg("--unity").arg(unity);
    }
    cmd.arg("build")
        .arg("--target")
        .arg(target_name)
        .arg("-p")
        .arg(project_root)
        .arg("-o")
        .arg(&resolved_out);
    if development {
        cmd.arg("--development");
    } else {
        cmd.arg("--release");
    }
    for scene in scenes {
        cmd.arg("--scene").arg(scene);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // Place the build subprocess in its own Unix process group so a timeout cleanly terminates
    // any grandchildren (e.g. gradle, xcodebuild, iconutil) that inherited stdout/stderr pipes.
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            return ToolOutput::Json(json!({
                "ok": false,
                "target": target_name,
                "artifactPath": Value::Null,
                "durationMs": started.elapsed().as_millis() as u64,
                "exitCode": -1,
                "timedOut": false,
                "error": format!("Failed to spawn `unbound build`: {e}"),
                "logs": [],
                "logsTruncated": false,
            }));
        }
    };

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();

    let stdout_handle =
        std::thread::spawn(move || drain_bounded_pipe(stdout_pipe, MAX_BUILD_LOG_LINES));
    let stderr_handle =
        std::thread::spawn(move || drain_bounded_pipe(stderr_pipe, MAX_BUILD_LOG_LINES));

    let terminate_child_tree = |child: &mut std::process::Child| {
        #[cfg(unix)]
        {
            let pid = child.id() as libc::pid_t;
            if pid > 0 {
                unsafe {
                    let _ = libc::kill(-pid, libc::SIGKILL);
                }
            }
        }
        let _ = child.kill();
        let _ = child.wait();
    };

    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) => {
                if started.elapsed() >= timeout {
                    timed_out = true;
                    terminate_child_tree(&mut child);
                    break None;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(_) => {
                terminate_child_tree(&mut child);
                break None;
            }
        }
    };

    let (stdout_lines, stdout_truncated) = stdout_handle.join().unwrap_or_default();
    let (stderr_lines, stderr_truncated) = stderr_handle.join().unwrap_or_default();
    let duration_ms = started.elapsed().as_millis() as u64;
    let exit_code = status.and_then(|s| s.code()).unwrap_or(-1);
    let ok = !timed_out && exit_code == 0;

    let detected_artifact = stdout_lines
        .iter()
        .rev()
        .find_map(|line| line.strip_prefix("Artifact: ").map(str::trim))
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| (ok && resolved_out.exists()).then(|| resolved_out.clone()))
        .map(|p| std::fs::canonicalize(&p).unwrap_or(p));

    let mut combined_logs: Vec<String> =
        Vec::with_capacity(stdout_lines.len() + stderr_lines.len());
    combined_logs.extend(stdout_lines);
    for line in &stderr_lines {
        combined_logs.push(line.clone());
    }
    let (bounded_logs, combined_truncated) =
        bound_log_lines(combined_logs, MAX_BUILD_LOG_LINES, MAX_BUILD_LOG_BYTES);
    let logs_truncated = stdout_truncated || stderr_truncated || combined_truncated;

    let error_message = if timed_out {
        Some(format!(
            "`unbound build --target {target_name}` timed out after {:.1}s.",
            timeout.as_secs_f64()
        ))
    } else if !ok {
        stderr_lines
            .iter()
            .rev()
            .find(|l| !l.trim().is_empty())
            .cloned()
            .or_else(|| {
                bounded_logs
                    .iter()
                    .rev()
                    .find(|l| !l.trim().is_empty())
                    .cloned()
            })
            .or_else(|| {
                Some(format!(
                    "`unbound build --target {target_name}` failed with exit code {exit_code}."
                ))
            })
    } else {
        None
    };

    ToolOutput::Json(json!({
        "ok": ok,
        "target": target_name,
        "artifactPath": if ok {
            detected_artifact.map(|p| Value::String(p.display().to_string())).unwrap_or(Value::Null)
        } else {
            Value::Null
        },
        "durationMs": duration_ms,
        "exitCode": exit_code,
        "timedOut": timed_out,
        "error": error_message,
        "logs": bounded_logs,
        "logsTruncated": logs_truncated,
    }))
}

fn drain_bounded_pipe<R: std::io::Read>(pipe: Option<R>, max_lines: usize) -> (Vec<String>, bool) {
    use std::collections::VecDeque;
    use std::io::{BufRead, BufReader};

    let mut ring: VecDeque<String> = VecDeque::with_capacity(max_lines.min(64));
    let mut truncated = false;
    if let Some(pipe) = pipe {
        for line in BufReader::new(pipe).lines().map_while(Result::ok) {
            if ring.len() >= max_lines {
                ring.pop_front();
                truncated = true;
            }
            ring.push_back(line);
        }
    }
    (ring.into_iter().collect(), truncated)
}

fn bound_log_lines(lines: Vec<String>, max_lines: usize, max_bytes: usize) -> (Vec<String>, bool) {
    let mut truncated = false;
    let tail_slice = if lines.len() > max_lines {
        truncated = true;
        &lines[lines.len() - max_lines..]
    } else {
        &lines[..]
    };
    let mut out = Vec::with_capacity(tail_slice.len());
    let mut total_bytes = 0usize;
    for line in tail_slice.iter().rev() {
        let len = line.len() + 1;
        if total_bytes + len > max_bytes {
            truncated = true;
            if out.is_empty() && max_bytes > 0 {
                let mut end = max_bytes.min(line.len());
                while end > 0 && !line.is_char_boundary(end) {
                    end -= 1;
                }
                out.push(line[..end].to_string());
            }
            break;
        }
        total_bytes += len;
        out.push(line.clone());
    }
    out.reverse();
    (out, truncated)
}
