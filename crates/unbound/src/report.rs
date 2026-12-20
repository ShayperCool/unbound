//! `unbound report`: generates a single, privacy-redacted diagnostic block ready to paste into a
//! GitHub issue (`Project is not launching` or `Package Request`).

use crate::{
    ProjectArgs,
    commands::{self, GapReport},
    doctor::{self, ReportDoctorSummary},
};
use anyhow::{Context, Result};
use serde::Serialize;
use std::{
    collections::{BTreeMap, VecDeque},
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Command as ProcessCommand, Stdio},
    thread,
    time::{Duration, Instant},
};
use unbound_build::package_gate::UnboundReadinessReport;
use unbound_compat::CompileMode;
use unbound_project::Project;

const BEGIN_LAUNCH_MARKER: &str = "===== BEGIN UNBOUND DIAGNOSTIC REPORT =====";
const END_LAUNCH_MARKER: &str = "===== END UNBOUND DIAGNOSTIC REPORT =====";
const BEGIN_PACKAGE_MARKER: &str = "===== BEGIN UNBOUND PACKAGE REPORT =====";
const END_PACKAGE_MARKER: &str = "===== END UNBOUND PACKAGE REPORT =====";

const MAX_COMPILE_ERROR_GROUPS: usize = 40;
const MAX_API_GAP_TYPES: usize = 15;
const MAX_API_GAP_MEMBERS: usize = 20;
const MAX_DOCTOR_ITEMS: usize = 20;
const MAX_UNSUPPORTED_MESSAGES: usize = 15;
const MAX_PACKAGES_LISTED: usize = 60;
const MAX_ASSET_PROBLEMS: usize = 10;
const MAX_SHADER_SUBS_SHOWN: usize = 10;
const MAX_SMOKE_TAIL_LINES: usize = 60;
const MAX_SMOKE_TAIL_BYTES: usize = 12 * 1024;
const POLL_INTERVAL_MS: u64 = 50;

pub struct ReportArgs {
    pub project: ProjectArgs,
    pub packages: bool,
    pub scene: Option<String>,
    pub frames: u32,
    pub timeout_secs: u64,
    pub no_compile: bool,
    pub no_api_gaps: bool,
    pub no_doctor: bool,
    pub no_run: bool,
    pub no_redact: bool,
    pub full: bool,
    pub output: Option<PathBuf>,
    pub json: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DiagnosticReport {
    kind: &'static str,
    redacted: bool,
    full: bool,
    environment: EnvironmentInfo,
    project: ProjectSummary,
    #[serde(skip_serializing_if = "Option::is_none")]
    package_readiness: Option<UnboundReadinessReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    compile: Option<CompileSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    api_gaps: Option<ApiGapsSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    doctor: Option<DoctorSection>,
    #[serde(skip_serializing_if = "Option::is_none")]
    launch_smoke: Option<LaunchSmokeSummary>,
    elapsed_seconds: f64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct EnvironmentInfo {
    unbound_version: String,
    os: String,
    arch: String,
    os_version: Option<String>,
    dotnet_version: String,
    target: String,
    compile_mode: String,
    graphics_device: String,
    package_provider: String,
    package_overrides: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ProjectSummary {
    path: String,
    open_ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    open_error: Option<String>,
    unity_version: Option<String>,
    compat_profile: Option<String>,
    render_pipeline: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    modules_installed: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    asset_count: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    asset_problem_count: Option<usize>,
    asset_problems_sample: Vec<String>,
    build_scenes: Vec<String>,
    manifest_module_count: usize,
    manifest_packages: Vec<ManifestPackageEntry>,
    resolved_package_count: Option<usize>,
    missing_packages: Vec<String>,
    inexact_packages: Vec<String>,
    replaced_packages: Vec<String>,
    unreplaced_packages: Vec<String>,
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct ManifestPackageEntry {
    name: String,
    spec: String,
    category: &'static str,
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct CompileErrorGroup {
    assembly: String,
    id: String,
    message: String,
    count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    first_location: Option<String>,
}

impl CompileErrorGroup {
    fn format_line(&self) -> String {
        let code_prefix = if self.id.is_empty() {
            String::new()
        } else {
            format!("{}: ", self.id)
        };
        match (self.count, self.first_location.as_deref()) {
            (1, Some(loc)) => format!("[{}] {loc}: {code_prefix}{}", self.assembly, self.message),
            (1, None) => format!("[{}] {code_prefix}{}", self.assembly, self.message),
            (n, Some(loc)) => format!(
                "[{}] (x{n}, first at {loc}) {code_prefix}{}",
                self.assembly, self.message
            ),
            (n, None) => format!("[{}] (x{n}) {code_prefix}{}", self.assembly, self.message),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CompileSummary {
    status: String,
    total_assemblies: usize,
    compiled: usize,
    cached: usize,
    failed: usize,
    skipped: usize,
    failed_assemblies: Vec<String>,
    total_errors: usize,
    unique_errors: usize,
    error_groups: Vec<CompileErrorGroup>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ApiGapsSummary {
    status: String,
    assemblies_analyzed: usize,
    skipped_assemblies: usize,
    types_coverage: String,
    members_coverage: String,
    missing_types_total: usize,
    top_missing_types: Vec<String>,
    missing_members_total: usize,
    top_missing_members: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DoctorSection {
    status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    summary: Option<ReportDoctorSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LaunchSmokeSummary {
    status: String,
    frames_requested: u32,
    timeout_seconds: u64,
    elapsed_seconds: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    exit_code: Option<i32>,
    timed_out: bool,
    output_lines_total: usize,
    output_truncated: bool,
    tail_lines: Vec<String>,
}

/// Replaces local filesystem roots (`<PROJECT>`, `<HOME>`) in report text so users can paste
/// diagnostics into public GitHub issues without leaking local usernames or directory layouts.
struct Redactor {
    enabled: bool,
    replacements: Vec<(String, &'static str)>,
}

impl Redactor {
    fn new(enabled: bool, project_root: &Path, home_dir: Option<&Path>) -> Self {
        let mut replacements = Vec::new();
        if enabled {
            let mut push_path = |path: &Path, token: &'static str| {
                let raw = path.to_string_lossy().to_string();
                Self::push_variants(&mut replacements, &raw, token);
                if let Ok(canon) = std::fs::canonicalize(path) {
                    let canon_str = canon.to_string_lossy().to_string();
                    Self::push_variants(&mut replacements, &canon_str, token);
                }
            };
            push_path(project_root, "<PROJECT>");
            if let Some(home) = home_dir {
                push_path(home, "<HOME>");
            }
            // Longest prefixes first so `<PROJECT>` inside `<HOME>` is replaced before `<HOME>`.
            replacements.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then_with(|| a.0.cmp(&b.0)));
            replacements.dedup_by(|a, b| a.0 == b.0);
        }
        Self {
            enabled,
            replacements,
        }
    }

    fn push_variants(out: &mut Vec<(String, &'static str)>, raw: &str, token: &'static str) {
        let trimmed = raw.trim_end_matches(['/', '\\']);
        if trimmed.is_empty() || trimmed == "/" || trimmed.len() <= 2 {
            return;
        }
        out.push((trimmed.to_string(), token));
        let forward = trimmed.replace('\\', "/");
        if forward != trimmed {
            out.push((forward, token));
        }
        if let Some(stripped) = trimmed.strip_prefix(r"\\?\") {
            out.push((stripped.to_string(), token));
            let stripped_fwd = stripped.replace('\\', "/");
            if stripped_fwd != stripped {
                out.push((stripped_fwd, token));
            }
        }
    }

    fn redact(&self, input: &str) -> String {
        let mut out = strip_ansi_escapes(input);
        if !self.enabled {
            return out;
        }
        for (needle, token) in &self.replacements {
            if out.contains(needle.as_str()) {
                out = out.replace(needle.as_str(), token);
            }
        }
        out
    }
}

fn strip_ansi_escapes(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();
            for next in chars.by_ref() {
                if ('@'..='~').contains(&next) {
                    break;
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

fn detect_os_version() -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        let out = ProcessCommand::new("sw_vers")
            .arg("-productVersion")
            .output()
            .ok()?;
        if out.status.success() {
            let v = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !v.is_empty() {
                return Some(format!("macOS {v}"));
            }
        }
        None
    }
    #[cfg(target_os = "linux")]
    {
        let content = std::fs::read_to_string("/etc/os-release").ok()?;
        for line in content.lines() {
            if let Some(rest) = line.strip_prefix("PRETTY_NAME=") {
                let cleaned = rest.trim().trim_matches('"');
                if !cleaned.is_empty() {
                    return Some(cleaned.to_string());
                }
            }
        }
        None
    }
    #[cfg(target_os = "windows")]
    {
        let out = ProcessCommand::new("cmd")
            .args(["/C", "ver"])
            .output()
            .ok()?;
        if out.status.success() {
            let v = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !v.is_empty() {
                return Some(v);
            }
        }
        None
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        None
    }
}

fn detect_dotnet_version(redactor: &Redactor) -> String {
    if let Ok(out) = ProcessCommand::new("dotnet").arg("--version").output()
        && out.status.success()
    {
        let v = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if !v.is_empty() {
            return format!("SDK {v}");
        }
    }
    match unbound_host::dotnet_root() {
        Ok(root) => format!(
            "runtime at {}",
            redactor.redact(&root.display().to_string())
        ),
        Err(err) => format!("not found ({})", redactor.redact(&err.to_string())),
    }
}

fn read_project_version_fallback(project_root: &Path) -> Option<String> {
    let text =
        std::fs::read_to_string(project_root.join("ProjectSettings/ProjectVersion.txt")).ok()?;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("m_EditorVersion:") {
            let v = rest.trim();
            if !v.is_empty() {
                return Some(v.to_string());
            }
        }
    }
    None
}

fn read_manifest_dependencies(project_root: &Path) -> (usize, Vec<ManifestPackageEntry>) {
    let Ok(bytes) = std::fs::read(project_root.join("Packages/manifest.json")) else {
        return (0, Vec::new());
    };
    let Ok(json) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return (0, Vec::new());
    };
    let Some(deps) = json.get("dependencies").and_then(|v| v.as_object()) else {
        return (0, Vec::new());
    };
    let mut modules = 0usize;
    let mut entries = Vec::new();
    for (name, val) in deps {
        let spec = val.as_str().unwrap_or("").to_string();
        if name.starts_with("com.unity.modules.") {
            modules += 1;
            continue;
        }
        let category = if name.starts_with("com.unbound.") {
            "unbound"
        } else if name.starts_with("com.unity.") {
            "unity"
        } else if spec.starts_with("file:") {
            "local"
        } else if spec.starts_with("http://")
            || spec.starts_with("https://")
            || spec.starts_with("git+")
            || spec.starts_with("ssh://")
            || spec.ends_with(".git")
        {
            "git"
        } else {
            "third-party"
        };
        entries.push(ManifestPackageEntry {
            name: name.clone(),
            spec,
            category,
        });
    }
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    (modules, entries)
}

fn has_non_null_pipeline_ref(yaml_text: &str, key: &str) -> bool {
    for line in yaml_text.lines() {
        let trimmed = line.trim();
        let candidate = trimmed.strip_prefix("- ").unwrap_or(trimmed);
        if let Some(rest) = candidate.strip_prefix(key) {
            let value = rest.trim();
            if value.starts_with("{fileID:")
                && !value.starts_with("{fileID: 0}")
                && !value.starts_with("{fileID: 0,")
            {
                return true;
            }
        }
    }
    false
}

fn detect_render_pipeline(project_root: &Path, manifest_pkgs: &[ManifestPackageEntry]) -> String {
    let gs_text =
        std::fs::read_to_string(project_root.join("ProjectSettings/GraphicsSettings.asset"))
            .unwrap_or_default();
    let qs_text =
        std::fs::read_to_string(project_root.join("ProjectSettings/QualitySettings.asset"))
            .unwrap_or_default();
    let has_custom_rp = has_non_null_pipeline_ref(&gs_text, "m_CustomRenderPipeline:")
        || has_non_null_pipeline_ref(&qs_text, "customRenderPipeline:");

    let hdrp = manifest_pkgs
        .iter()
        .find(|p| p.name == "com.unity.render-pipelines.high-definition");
    let urp = manifest_pkgs
        .iter()
        .find(|p| p.name == "com.unity.render-pipelines.universal");

    if let Some(pkg) = hdrp {
        if has_custom_rp {
            return format!("HDRP ({}) [unsupported]", pkg.spec);
        }
        return format!(
            "HDRP package installed ({}), no SRP asset assigned",
            pkg.spec
        );
    }
    if let Some(pkg) = urp {
        if has_custom_rp {
            return format!("URP ({})", pkg.spec);
        }
        return format!(
            "Built-in (URP {} installed, no SRP asset assigned)",
            pkg.spec
        );
    }
    if has_custom_rp {
        return "Custom SRP".to_string();
    }
    "Built-in".to_string()
}

fn tail_lines_bounded(lines: &[String], max_lines: usize, max_bytes: usize) -> (Vec<String>, bool) {
    if lines.is_empty() {
        return (Vec::new(), false);
    }
    let mut selected: VecDeque<String> = VecDeque::new();
    let mut bytes = 0usize;
    let mut truncated = lines.len() > max_lines;

    for line in lines.iter().rev().take(max_lines) {
        let line_bytes = line.len() + 1;
        if bytes + line_bytes > max_bytes && !selected.is_empty() {
            truncated = true;
            break;
        }
        if line_bytes > max_bytes {
            // Single very long line: clip cleanly on a UTF-8 char boundary.
            let mut end = max_bytes.saturating_sub(4);
            while end > 0 && !line.is_char_boundary(end) {
                end -= 1;
            }
            selected.push_front(format!("{}...", &line[..end]));
            truncated = true;
            break;
        }
        bytes += line_bytes;
        selected.push_front(line.clone());
    }
    (selected.into_iter().collect(), truncated)
}

fn run_launch_smoke_test(
    args: &ReportArgs,
    target: &str,
    redactor: &Redactor,
    full_output: bool,
) -> LaunchSmokeSummary {
    let start = Instant::now();
    let exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(err) => {
            return LaunchSmokeSummary {
                status: format!("skipped (could not resolve unbound executable: {err})"),
                frames_requested: args.frames,
                timeout_seconds: args.timeout_secs,
                elapsed_seconds: start.elapsed().as_secs_f64(),
                exit_code: None,
                timed_out: false,
                output_lines_total: 0,
                output_truncated: false,
                tail_lines: Vec::new(),
            };
        }
    };

    let mut cmd = ProcessCommand::new(exe);
    cmd.arg("run")
        .arg("-p")
        .arg(&args.project.project)
        .arg("--target")
        .arg(target)
        .arg("--headless")
        .arg(args.frames.to_string())
        .arg("--no-watch");
    if args.project.player {
        cmd.arg("--player");
    }
    if let Some(scene) = &args.scene {
        cmd.arg("--scene").arg(scene);
    }
    // Never write `.meta`, `packages-lock.json`, or `ProjectVersion.txt` while diagnosing.
    cmd.args(["--", "-readonly"]);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(err) => {
            return LaunchSmokeSummary {
                status: format!("failed to spawn child process: {err}"),
                frames_requested: args.frames,
                timeout_seconds: args.timeout_secs,
                elapsed_seconds: start.elapsed().as_secs_f64(),
                exit_code: None,
                timed_out: false,
                output_lines_total: 0,
                output_truncated: false,
                tail_lines: Vec::new(),
            };
        }
    };

    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let stdout_thread = thread::spawn(move || {
        let mut lines = Vec::new();
        if let Some(out) = stdout {
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                lines.push(line);
            }
        }
        lines
    });
    let stderr_thread = thread::spawn(move || {
        let mut lines = Vec::new();
        if let Some(err) = stderr {
            for line in BufReader::new(err).lines().map_while(Result::ok) {
                lines.push(line);
            }
        }
        lines
    });

    let timeout = Duration::from_secs(args.timeout_secs.max(1));
    let mut timed_out = false;
    let exit_status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {
                if start.elapsed() >= timeout {
                    timed_out = true;
                    let _ = child.kill();
                    break child.wait().ok();
                }
                thread::sleep(Duration::from_millis(POLL_INTERVAL_MS));
            }
            Err(_) => break None,
        }
    };

    let mut combined = stdout_thread.join().unwrap_or_default();
    combined.extend(stderr_thread.join().unwrap_or_default());
    let redacted_lines: Vec<String> = combined.iter().map(|l| redactor.redact(l)).collect();
    let (tail_lines, output_truncated) = if full_output {
        (redacted_lines.clone(), false)
    } else {
        tail_lines_bounded(&redacted_lines, MAX_SMOKE_TAIL_LINES, MAX_SMOKE_TAIL_BYTES)
    };

    let exit_code = exit_status.and_then(|s| s.code());
    let status = if timed_out {
        format!("timed out after {}s", args.timeout_secs)
    } else if let Some(status) = exit_status {
        if status.success() {
            format!("ok (ran {} headless frames)", args.frames)
        } else if let Some(code) = status.code() {
            format!("failed (exit code {code})")
        } else {
            #[cfg(unix)]
            {
                use std::os::unix::process::ExitStatusExt;
                if let Some(sig) = status.signal() {
                    format!("crashed (signal {sig})")
                } else {
                    "failed (terminated)".to_string()
                }
            }
            #[cfg(not(unix))]
            {
                "failed (terminated)".to_string()
            }
        }
    } else {
        "failed (unknown exit status)".to_string()
    };

    LaunchSmokeSummary {
        status,
        frames_requested: args.frames,
        timeout_seconds: args.timeout_secs,
        elapsed_seconds: start.elapsed().as_secs_f64(),
        exit_code,
        timed_out,
        output_lines_total: redacted_lines.len(),
        output_truncated,
        tail_lines,
    }
}

pub fn report(args: ReportArgs) -> Result<()> {
    let total_start = Instant::now();
    let project_path = &args.project.project;
    if !project_path.exists() {
        anyhow::bail!(
            "project directory does not exist: {}",
            project_path.display()
        );
    }

    let home = unbound_project::install::home();
    let redactor = Redactor::new(!args.no_redact, project_path, Some(&home));
    let full_output = args.full || args.output.is_some();
    let target = args.project.resolved_target();
    let compile_mode = commands::mode(&args.project);

    let (manifest_module_count, manifest_packages) = read_manifest_dependencies(project_path);
    let render_pipeline = detect_render_pipeline(project_path, &manifest_packages);

    let open_result = Project::open_with_options(
        project_path,
        &unbound_project::OpenOptions {
            read_only: true,
            allow_unreplaced_unity: true,
            ..Default::default()
        },
    );

    let mut project_opt: Option<Project> = None;
    let mut open_error: Option<String> = None;
    let mut unity_version = read_project_version_fallback(project_path);
    let mut compat_profile: Option<String> = None;
    let mut modules_installed: Option<Vec<String>> = None;
    let mut asset_count: Option<usize> = None;
    let mut asset_problem_count: Option<usize> = None;
    let mut asset_problems_sample = Vec::new();
    let mut build_scenes = Vec::new();
    let mut resolved_package_count = None;
    let mut missing_packages = Vec::new();
    let mut inexact_packages = Vec::new();
    let mut replaced_packages = Vec::new();
    let mut unreplaced_packages = Vec::new();
    let mut package_provider_str = std::env::var(unbound_project::packages::ENV_PACKAGE_PROVIDER)
        .unwrap_or_else(|_| "unity".to_string());
    let mut package_overrides_list = Vec::new();
    let mut graphics_device = unbound_compat::select_device(
        &unbound_compat::DeviceRequest::default(),
        unbound_compat::HostOs::current(),
        |_| true,
    )
    .map(|d| d.to_string())
    .unwrap_or_else(|e| format!("unavailable ({e})"));

    match open_result {
        Ok(project) => {
            unity_version = Some(project.version.to_string());
            compat_profile = Some(format!(
                "{}{}",
                project.profile.data.family,
                if project.profile.approximate {
                    " (nearest/unmeasured)"
                } else {
                    ""
                }
            ));
            let mods = unbound_assets::new_meta::MetaContext::for_install(
                &unbound_project::install::playback_engines(&project.install.data),
            )
            .platforms;
            modules_installed = Some(mods);
            package_provider_str = project.package_policy.provider.to_string();
            if !project.package_policy.overrides.is_empty() {
                package_overrides_list = project
                    .package_policy
                    .overrides
                    .iter()
                    .map(|(k, v)| format!("{k}={v}"))
                    .collect();
            }
            graphics_device = unbound_compat::select_device(
                &project.settings.device_request(None),
                unbound_compat::HostOs::current(),
                |_| true,
            )
            .map(|d| d.to_string())
            .unwrap_or_else(|e| format!("unavailable ({e})"));

            resolved_package_count = Some(project.packages.len());
            for (name, ver, source) in &project.missing_packages {
                missing_packages.push(format!("{name} {ver} ({source})"));
            }
            for (name, ver) in &project.inexact_packages {
                inexact_packages.push(format!("{name} ({ver})"));
            }
            for pkg in &project.packages {
                if let Some(orig) = &pkg.replaces {
                    let asked = pkg
                        .replaced_requested_version
                        .as_deref()
                        .unwrap_or_else(|| pkg.compat_version_or_version());
                    replaced_packages.push(format!(
                        "{orig} ({asked}) -> {} ({})",
                        pkg.name, pkg.version
                    ));
                }
            }
            for unrep in &project.unreplaced_unity_packages {
                unreplaced_packages.push(format!(
                    "{} ({}, major.minor {}): {}",
                    unrep.name, unrep.requested_version, unrep.requested_major_minor, unrep.reason
                ));
            }
            build_scenes = project
                .settings
                .build_scenes
                .iter()
                .map(|s| s.path.clone())
                .collect();
            project_opt = Some(project);
        }
        Err(err) => {
            open_error = Some(redactor.redact(&format!("{err:#}")));
        }
    }

    let environment = EnvironmentInfo {
        unbound_version: env!("CARGO_PKG_VERSION").to_string(),
        os: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
        os_version: detect_os_version(),
        dotnet_version: detect_dotnet_version(&redactor),
        target: target.clone(),
        compile_mode: match compile_mode {
            CompileMode::EditorPlayMode => "EditorPlayMode".to_string(),
            CompileMode::Player => "Player".to_string(),
        },
        graphics_device,
        package_provider: package_provider_str,
        package_overrides: package_overrides_list,
    };

    let package_readiness = project_opt
        .as_ref()
        .map(unbound_build::package_gate::audit_unbound_readiness);

    let mut compile_summary: Option<CompileSummary> = None;
    let mut api_gaps_summary: Option<ApiGapsSummary> = None;
    let mut doctor_section: Option<DoctorSection> = None;
    let mut launch_smoke: Option<LaunchSmokeSummary> = None;

    if let Some(project) = &project_opt {
        if !args.packages {
            let db = project.asset_db();
            asset_count = Some(db.len());
            asset_problem_count = Some(db.problems.len());
            let problem_limit = if full_output {
                usize::MAX
            } else {
                MAX_ASSET_PROBLEMS
            };
            asset_problems_sample = db
                .problems
                .iter()
                .take(problem_limit)
                .map(|p| redactor.redact(&p.to_string()))
                .collect();

            let need_runtime = !args.no_compile || !args.no_doctor;
            let runtime_res = if need_runtime {
                Some(unbound_host::ManagedRuntime::start())
            } else {
                None
            };

            let mut compile_succeeded = false;
            if !args.no_compile {
                let (c_sum, compiled_pair) = run_compile_section(
                    project,
                    compile_mode,
                    &target,
                    runtime_res.as_ref().expect("runtime initialized"),
                    &redactor,
                    full_output,
                );
                compile_succeeded = c_sum.failed == 0 && c_sum.error.is_none();
                compile_summary = Some(c_sum);

                if !args.no_api_gaps
                    && let Some((runtime, compiled, request)) = compiled_pair
                {
                    api_gaps_summary = Some(run_api_gaps_section(
                        project,
                        runtime,
                        &compiled,
                        &request,
                        &redactor,
                        full_output,
                    ));
                }
            }

            if !args.no_doctor {
                doctor_section = Some(match runtime_res.as_ref().expect("runtime initialized") {
                    Ok(runtime) => match doctor::summarize_for_report(
                        project,
                        &db,
                        &args.project,
                        &target,
                        runtime,
                    ) {
                        Ok(summary) => DoctorSection {
                            status: "ok".to_string(),
                            summary: Some(summary),
                            error: None,
                        },
                        Err(err) => DoctorSection {
                            status: "error".to_string(),
                            summary: None,
                            error: Some(redactor.redact(&format!("{err:#}"))),
                        },
                    },
                    Err(err) => DoctorSection {
                        status: "error".to_string(),
                        summary: None,
                        error: Some(
                            redactor.redact(&format!("managed runtime start failed: {err:#}")),
                        ),
                    },
                });
            }

            if !args.no_run {
                if !args.no_compile && !compile_succeeded {
                    launch_smoke = Some(LaunchSmokeSummary {
                        status: "skipped (script compilation failed)".to_string(),
                        frames_requested: args.frames,
                        timeout_seconds: args.timeout_secs,
                        elapsed_seconds: 0.0,
                        exit_code: None,
                        timed_out: false,
                        output_lines_total: 0,
                        output_truncated: false,
                        tail_lines: Vec::new(),
                    });
                } else {
                    launch_smoke = Some(run_launch_smoke_test(
                        &args,
                        &target,
                        &redactor,
                        full_output,
                    ));
                }
            }
        }
    }

    let project_summary = ProjectSummary {
        path: redactor.redact(&project_path.display().to_string()),
        open_ok: project_opt.is_some(),
        open_error,
        unity_version,
        compat_profile,
        render_pipeline,
        modules_installed,
        asset_count,
        asset_problem_count,
        asset_problems_sample,
        build_scenes,
        manifest_module_count,
        manifest_packages,
        resolved_package_count,
        missing_packages,
        inexact_packages,
        replaced_packages,
        unreplaced_packages,
    };

    let report = DiagnosticReport {
        kind: if args.packages { "packages" } else { "launch" },
        redacted: !args.no_redact,
        full: full_output,
        environment,
        project: project_summary,
        package_readiness,
        compile: compile_summary,
        api_gaps: api_gaps_summary,
        doctor: doctor_section,
        launch_smoke,
        elapsed_seconds: total_start.elapsed().as_secs_f64(),
    };

    let rendered = if args.json {
        serde_json::to_string_pretty(&report)?
    } else if args.packages {
        format_package_report(&report)
    } else {
        format_launch_report(&report)
    };

    if let Some(out_path) = &args.output {
        std::fs::write(out_path, &rendered)
            .with_context(|| format!("writing report to {}", out_path.display()))?;
        eprintln!("Wrote report to {}", out_path.display());
    } else {
        if !args.json {
            let (begin, end) = if args.packages {
                (BEGIN_PACKAGE_MARKER, END_PACKAGE_MARKER)
            } else {
                (BEGIN_LAUNCH_MARKER, END_LAUNCH_MARKER)
            };
            eprintln!(
                "Copy everything from `{begin}` through `{end}` and paste it into the GitHub issue.\n"
            );
        }
        println!("{rendered}");
    }

    Ok(())
}

type CompiledBundle<'a> = (
    &'a unbound_host::ManagedRuntime,
    unbound_project::compile::CompileResponse,
    unbound_project::compile::CompileRequest,
);

fn group_compile_errors(
    assemblies: &[unbound_project::compile::AssemblyResult],
    redactor: &Redactor,
    limit: Option<usize>,
) -> (Vec<String>, usize, usize, usize, Vec<CompileErrorGroup>) {
    let mut failed_assemblies = Vec::new();
    let mut total_errors = 0usize;
    let mut skipped = 0usize;
    // Key: (assembly_name, diagnostic_id, redacted_message) -> (first_order, CompileErrorGroup)
    let mut grouped: BTreeMap<(String, String, String), (usize, CompileErrorGroup)> =
        BTreeMap::new();
    let mut next_order = 0usize;

    for assembly in assemblies {
        if assembly.status == "failed" {
            failed_assemblies.push(assembly.name.clone());
            for err in &assembly.errors {
                total_errors += 1;
                let msg = redactor.redact(&err.message);
                let key = (assembly.name.clone(), err.id.clone(), msg.clone());
                let entry = grouped.entry(key).or_insert_with(|| {
                    let order = next_order;
                    next_order += 1;
                    let first_location = err.file.as_deref().map(|f| {
                        let f = redactor.redact(f);
                        if err.line > 0 {
                            format!("{f}({},{})", err.line, err.column)
                        } else {
                            f
                        }
                    });
                    (
                        order,
                        CompileErrorGroup {
                            assembly: assembly.name.clone(),
                            id: err.id.clone(),
                            message: msg,
                            count: 0,
                            first_location,
                        },
                    )
                });
                entry.1.count += 1;
            }
        } else if assembly.status == "skipped" {
            skipped += 1;
        }
    }

    let mut ordered: Vec<(usize, CompileErrorGroup)> = grouped.into_values().collect();
    ordered.sort_by(|a, b| b.1.count.cmp(&a.1.count).then_with(|| a.0.cmp(&b.0)));
    let unique_errors = ordered.len();
    let groups = match limit {
        Some(max) => ordered.into_iter().take(max).map(|(_, g)| g).collect(),
        None => ordered.into_iter().map(|(_, g)| g).collect(),
    };
    (
        failed_assemblies,
        skipped,
        total_errors,
        unique_errors,
        groups,
    )
}

fn run_compile_section<'a>(
    project: &Project,
    compile_mode: CompileMode,
    target: &str,
    runtime_res: &'a Result<unbound_host::ManagedRuntime>,
    redactor: &Redactor,
    full_output: bool,
) -> (CompileSummary, Option<CompiledBundle<'a>>) {
    let runtime = match runtime_res {
        Ok(rt) => rt,
        Err(err) => {
            return (
                CompileSummary {
                    status: "error".to_string(),
                    total_assemblies: 0,
                    compiled: 0,
                    cached: 0,
                    failed: 0,
                    skipped: 0,
                    failed_assemblies: Vec::new(),
                    total_errors: 0,
                    unique_errors: 0,
                    error_groups: Vec::new(),
                    error: Some(redactor.redact(&format!("managed runtime start failed: {err:#}"))),
                },
                None,
            );
        }
    };
    let plugins = unbound_runtime::prepare_plugins(project);
    let graph = match project.script_graph_with_plugins(compile_mode, target, &plugins) {
        Ok(g) => g,
        Err(err) => {
            return (
                CompileSummary {
                    status: "error".to_string(),
                    total_assemblies: 0,
                    compiled: 0,
                    cached: 0,
                    failed: 0,
                    skipped: 0,
                    failed_assemblies: Vec::new(),
                    total_errors: 0,
                    unique_errors: 0,
                    error_groups: Vec::new(),
                    error: Some(redactor.redact(&format!("script graph failed: {err:#}"))),
                },
                None,
            );
        }
    };
    let mut request = project.compile_request(
        &graph,
        compile_mode,
        false,
        unbound_project::CodeOptimization::at_startup(&[]),
    );
    request.path_map = unbound_runtime::view::compile_path_map(project);
    let response: unbound_project::compile::CompileResponse =
        match runtime.call("compile", &request) {
            Ok(r) => r,
            Err(err) => {
                return (
                    CompileSummary {
                        status: "error".to_string(),
                        total_assemblies: request.assemblies.len(),
                        compiled: 0,
                        cached: 0,
                        failed: 0,
                        skipped: 0,
                        failed_assemblies: Vec::new(),
                        total_errors: 0,
                        unique_errors: 0,
                        error_groups: Vec::new(),
                        error: Some(redactor.redact(&format!("compile call failed: {err:#}"))),
                    },
                    None,
                );
            }
        };

    let limit = (!full_output).then_some(MAX_COMPILE_ERROR_GROUPS);
    let (failed_assemblies, skipped, total_errors, unique_errors, error_groups) =
        group_compile_errors(&response.assemblies, redactor, limit);

    let status = if response.failed == 0 {
        "ok".to_string()
    } else {
        format!("failed ({} assemblies failed)", response.failed)
    };

    let summary = CompileSummary {
        status,
        total_assemblies: request.assemblies.len(),
        compiled: response.compiled as usize,
        cached: response.cached as usize,
        failed: response.failed as usize,
        skipped,
        failed_assemblies,
        total_errors,
        unique_errors,
        error_groups,
        error: None,
    };
    let any_dll = response.assemblies.iter().any(|a| a.dll.is_some());
    let bundle = any_dll.then_some((runtime, response, request));
    (summary, bundle)
}

fn run_api_gaps_section(
    project: &Project,
    runtime: &unbound_host::ManagedRuntime,
    compiled: &unbound_project::compile::CompileResponse,
    request: &unbound_project::compile::CompileRequest,
    redactor: &Redactor,
    full_output: bool,
) -> ApiGapsSummary {
    let raw = match commands::query_api_gaps_raw(project, runtime, compiled, request) {
        Ok(b) => b,
        Err(err) => {
            return ApiGapsSummary {
                status: "error".to_string(),
                assemblies_analyzed: 0,
                skipped_assemblies: 0,
                types_coverage: String::new(),
                members_coverage: String::new(),
                missing_types_total: 0,
                top_missing_types: Vec::new(),
                missing_members_total: 0,
                top_missing_members: Vec::new(),
                error: Some(redactor.redact(&format!("{err:#}"))),
            };
        }
    };
    let report: GapReport = match serde_json::from_slice(&raw) {
        Ok(r) => r,
        Err(err) => {
            return ApiGapsSummary {
                status: "error".to_string(),
                assemblies_analyzed: 0,
                skipped_assemblies: 0,
                types_coverage: String::new(),
                members_coverage: String::new(),
                missing_types_total: 0,
                top_missing_types: Vec::new(),
                missing_members_total: 0,
                top_missing_members: Vec::new(),
                error: Some(format!("decoding api-gaps response: {err}")),
            };
        }
    };

    let type_limit = if full_output {
        usize::MAX
    } else {
        MAX_API_GAP_TYPES
    };
    let member_limit = if full_output {
        usize::MAX
    } else {
        MAX_API_GAP_MEMBERS
    };

    let top_missing_types = report
        .missing_types
        .iter()
        .take(type_limit)
        .map(|t| {
            format!(
                "{:>5}x  {} [{}] ({}){}",
                t.uses,
                t.name,
                t.module,
                commands::users(&t.assemblies),
                if t.stub { " (stub)" } else { "" }
            )
        })
        .collect();

    let mut members: Vec<_> = report
        .missing_members
        .iter()
        .flat_map(|g| g.members.iter().map(move |m| (g.type_name.as_str(), m)))
        .collect();
    members.sort_by_key(|m| std::cmp::Reverse(m.1.uses));
    let missing_members_total = members.len();
    let top_missing_members = members
        .into_iter()
        .take(member_limit)
        .map(|(type_name, m)| {
            let mut kind = if m.kind == "method" {
                String::new()
            } else {
                format!(" [{}]", m.kind)
            };
            if m.stub {
                kind.push_str(" (stub)");
            }
            format!(
                "{:>5}x  {type_name}::{}{kind} ({})",
                m.uses,
                m.signature,
                commands::users(&m.assemblies)
            )
        })
        .collect();

    ApiGapsSummary {
        status: "ok".to_string(),
        assemblies_analyzed: report.assemblies.len(),
        skipped_assemblies: report.skipped.len(),
        types_coverage: report.types.to_string(),
        members_coverage: report.members.to_string(),
        missing_types_total: report.missing_types.len(),
        top_missing_types,
        missing_members_total,
        top_missing_members,
        error: None,
    }
}

fn push_env_header(out: &mut String, report: &DiagnosticReport) {
    use std::fmt::Write;
    let env = &report.environment;
    let os_desc = match &env.os_version {
        Some(v) => format!("{}/{} ({v})", env.os, env.arch),
        None => format!("{}/{}", env.os, env.arch),
    };
    let _ = writeln!(out, "Unbound:         {}", env.unbound_version);
    let _ = writeln!(out, "OS:              {os_desc}");
    let _ = writeln!(out, ".NET:            {}", env.dotnet_version);
    let _ = writeln!(
        out,
        "Target / Mode:   {} / {}",
        env.target, env.compile_mode
    );
    let _ = writeln!(out, "Graphics Device: {}", env.graphics_device);
    let _ = writeln!(out, "Pkg Provider:    {}", env.package_provider);
    if !env.package_overrides.is_empty() {
        let _ = writeln!(out, "Pkg Overrides:   {}", env.package_overrides.join(", "));
    }
    let _ = writeln!(
        out,
        "Unity Version:   {}{}",
        report.project.unity_version.as_deref().unwrap_or("unknown"),
        report
            .project
            .compat_profile
            .as_deref()
            .map(|p| format!(" (profile {p})"))
            .unwrap_or_default()
    );
    let _ = writeln!(out, "Render Pipeline: {}", report.project.render_pipeline);
    if !report.project.open_ok
        && let Some(err) = &report.project.open_error
    {
        let _ = writeln!(out, "Project Open:    FAILED — {err}");
    }
}

fn format_package_report(report: &DiagnosticReport) -> String {
    use std::fmt::Write;
    let mut out = String::new();
    let _ = writeln!(out, "{BEGIN_PACKAGE_MARKER}");
    push_env_header(&mut out, report);

    let pkg_limit = if report.full {
        usize::MAX
    } else {
        MAX_PACKAGES_LISTED
    };

    if let Some(readiness) = &report.package_readiness {
        let _ = writeln!(
            out,
            "\n[Unbound Package Readiness] {} replaced, {} runtime missing, {} editor-only missing",
            readiness.replaced.len(),
            readiness.missing_runtime.len(),
            readiness.missing_editor_only.len()
        );
        if !readiness.missing_runtime.is_empty() {
            let _ = writeln!(
                out,
                "\nRuntime com.unity.* packages needing com.unbound.* replacement:"
            );
            for entry in &readiness.missing_runtime {
                let _ = writeln!(
                    out,
                    "  - {}@{} (major.minor {}) — {}",
                    entry.name, entry.requested_version, entry.requested_major_minor, entry.reason
                );
            }
        }
        if !readiness.missing_editor_only.is_empty() {
            let _ = writeln!(out, "\nEditor-only com.unity.* packages:");
            for entry in &readiness.missing_editor_only {
                let _ = writeln!(
                    out,
                    "  - {}@{} (major.minor {})",
                    entry.name, entry.requested_version, entry.requested_major_minor
                );
            }
        }
        if !readiness.replaced.is_empty() {
            let _ = writeln!(out, "\nAlready replaced with com.unbound.*:");
            for rep in &readiness.replaced {
                let _ = writeln!(
                    out,
                    "  - {}@{} -> {}@{}",
                    rep.unity_name, rep.requested_version, rep.unbound_name, rep.unbound_version
                );
            }
        }
    } else {
        let _ = writeln!(
            out,
            "\n[Manifest Packages] {} non-module entries ({} built-in com.unity.modules.* omitted)",
            report.project.manifest_packages.len(),
            report.project.manifest_module_count
        );
        for pkg in report.project.manifest_packages.iter().take(pkg_limit) {
            let _ = writeln!(out, "  - {}@{} [{}]", pkg.name, pkg.spec, pkg.category);
        }
        if report.project.manifest_packages.len() > pkg_limit {
            let _ = writeln!(
                out,
                "  ... (+{} more packages; re-run with --full or -o report.txt for all)",
                report.project.manifest_packages.len() - pkg_limit
            );
        }
    }

    let other_pkgs: Vec<&ManifestPackageEntry> = report
        .project
        .manifest_packages
        .iter()
        .filter(|p| !p.name.starts_with("com.unity.") && !p.name.starts_with("com.unbound."))
        .collect();
    if !other_pkgs.is_empty() {
        let _ = writeln!(
            out,
            "\nThird-party / Git / local packages in manifest.json:"
        );
        for pkg in other_pkgs.iter().take(pkg_limit) {
            let _ = writeln!(out, "  - {}@{} [{}]", pkg.name, pkg.spec, pkg.category);
        }
        if other_pkgs.len() > pkg_limit {
            let _ = writeln!(
                out,
                "  ... (+{} more; re-run with --full or -o report.txt for all)",
                other_pkgs.len() - pkg_limit
            );
        }
    }

    if !report.project.missing_packages.is_empty() {
        let _ = writeln!(out, "\nMissing / unresolved packages:");
        for m in &report.project.missing_packages {
            let _ = writeln!(out, "  - {m}");
        }
    }

    let _ = writeln!(out, "\nReport generated in {:.2}s", report.elapsed_seconds);
    let _ = write!(out, "{END_PACKAGE_MARKER}");
    out
}

fn format_launch_report(report: &DiagnosticReport) -> String {
    use std::fmt::Write;
    let mut out = String::new();
    let _ = writeln!(out, "{BEGIN_LAUNCH_MARKER}");
    push_env_header(&mut out, report);

    // Project summary
    let proj = &report.project;
    if let Some(count) = proj.asset_count {
        let problems = proj.asset_problem_count.unwrap_or(0);
        let _ = writeln!(
            out,
            "Assets:          {count} ({problems} AssetDB problems)"
        );
    }
    if !proj.build_scenes.is_empty() {
        let shown: Vec<&str> = proj
            .build_scenes
            .iter()
            .take(5)
            .map(String::as_str)
            .collect();
        let extra = proj.build_scenes.len().saturating_sub(shown.len());
        let suffix = if extra > 0 {
            format!(" (+{extra} more)")
        } else {
            String::new()
        };
        let _ = writeln!(out, "Build Scenes:    {}{suffix}", shown.join(", "));
    } else if proj.open_ok {
        let _ = writeln!(out, "Build Scenes:    (none enabled)");
    }
    if let Some(resolved) = proj.resolved_package_count {
        let _ = writeln!(
            out,
            "Packages:        {resolved} resolved, {} missing, {} inexact, {} unreplaced ({} built-in modules)",
            proj.missing_packages.len(),
            proj.inexact_packages.len(),
            proj.unreplaced_packages.len(),
            proj.manifest_module_count
        );
    }
    for m in &proj.missing_packages {
        let _ = writeln!(out, "  missing:    {m}");
    }
    for u in &proj.unreplaced_packages {
        let _ = writeln!(out, "  unreplaced: {u}");
    }
    for p in &proj.asset_problems_sample {
        let _ = writeln!(out, "  asset problem: {p}");
    }

    let pkg_limit = if report.full {
        usize::MAX
    } else {
        MAX_PACKAGES_LISTED
    };
    let doctor_limit = if report.full {
        usize::MAX
    } else {
        MAX_DOCTOR_ITEMS
    };
    let msg_limit = if report.full {
        usize::MAX
    } else {
        MAX_UNSUPPORTED_MESSAGES
    };
    let shader_sub_limit = if report.full {
        usize::MAX
    } else {
        MAX_SHADER_SUBS_SHOWN
    };

    // Manifest packages (compact)
    if !proj.manifest_packages.is_empty() {
        let _ = writeln!(
            out,
            "\n[Packages ({} non-module)]",
            proj.manifest_packages.len()
        );
        for pkg in proj.manifest_packages.iter().take(pkg_limit) {
            let _ = writeln!(out, "  {}@{} [{}]", pkg.name, pkg.spec, pkg.category);
        }
        if proj.manifest_packages.len() > pkg_limit {
            let _ = writeln!(
                out,
                "  ... (+{} more packages; re-run with --full or -o report.txt for all)",
                proj.manifest_packages.len() - pkg_limit
            );
        }
    }

    // Compile section
    if let Some(compile) = &report.compile {
        let error_counts = if compile.total_errors > 0 {
            format!(
                "; {} errors, {} unique",
                compile.total_errors, compile.unique_errors
            )
        } else {
            String::new()
        };
        let _ = writeln!(
            out,
            "\n[Compile] {} ({} total: {} compiled, {} cached, {} failed, {} skipped{error_counts})",
            compile.status,
            compile.total_assemblies,
            compile.compiled,
            compile.cached,
            compile.failed,
            compile.skipped
        );
        if !compile.failed_assemblies.is_empty() {
            let _ = writeln!(
                out,
                "  failed assemblies: {}",
                compile.failed_assemblies.join(", ")
            );
        }
        if let Some(err) = &compile.error {
            let _ = writeln!(out, "  error: {err}");
        }
        for group in &compile.error_groups {
            let _ = writeln!(out, "  {}", group.format_line());
        }
        if compile.unique_errors > compile.error_groups.len() {
            let _ = writeln!(
                out,
                "  ... (+{} more unique compile errors; re-run with --full or -o report.txt for all)",
                compile.unique_errors - compile.error_groups.len()
            );
        }
    }

    // API gaps section
    if let Some(gaps) = &report.api_gaps {
        if let Some(err) = &gaps.error {
            let _ = writeln!(out, "\n[API Gaps] error: {err}");
        } else {
            let _ = writeln!(
                out,
                "\n[API Gaps] {} assemblies ({} skipped)",
                gaps.assemblies_analyzed, gaps.skipped_assemblies
            );
            let _ = writeln!(out, "  types:   {}", gaps.types_coverage);
            let _ = writeln!(out, "  members: {}", gaps.members_coverage);
            if !gaps.top_missing_types.is_empty() {
                let _ = writeln!(
                    out,
                    "  missing types (top {} of {}):",
                    gaps.top_missing_types.len(),
                    gaps.missing_types_total
                );
                for line in &gaps.top_missing_types {
                    let _ = writeln!(out, "    {line}");
                }
            }
            if !gaps.top_missing_members.is_empty() {
                let _ = writeln!(
                    out,
                    "  missing members (top {} of {}):",
                    gaps.top_missing_members.len(),
                    gaps.missing_members_total
                );
                for line in &gaps.top_missing_members {
                    let _ = writeln!(out, "    {line}");
                }
            }
        }
    }

    // Doctor summary
    if let Some(doc) = &report.doctor {
        if let Some(err) = &doc.error {
            let _ = writeln!(out, "\n[Doctor] error: {err}");
        } else if let Some(s) = &doc.summary {
            let _ = writeln!(
                out,
                "\n[Doctor] {} serialized files, {}/{} classes read ({} unsupported, {} unread, {} unknown)",
                s.serialized_files,
                s.read_classes,
                s.total_classes,
                s.unsupported_classes.len(),
                s.unread_classes.len(),
                s.unknown_classes.len()
            );
            for (label, list) in [
                ("unsupported classes", &s.unsupported_classes),
                ("unread classes", &s.unread_classes),
                ("unknown classes", &s.unknown_classes),
            ] {
                if !list.is_empty() {
                    let _ = writeln!(out, "  {label}:");
                    for item in list.iter().take(doctor_limit) {
                        let _ = writeln!(
                            out,
                            "    - {} (class {}, {} objs in {} files): {}",
                            item.type_name,
                            item.class_id,
                            item.objects,
                            item.file_count,
                            item.detail
                        );
                    }
                    if list.len() > doctor_limit {
                        let _ = writeln!(
                            out,
                            "    ... (+{} more; re-run with --full or -o report.txt for all)",
                            list.len() - doctor_limit
                        );
                    }
                }
            }
            if !s.unimported_models.is_empty() {
                let _ = writeln!(out, "  unimported models:");
                for item in &s.unimported_models {
                    let _ = writeln!(
                        out,
                        "    - {} ({} files: {})",
                        item.reason,
                        item.count,
                        item.sample_files.join(", ")
                    );
                }
            }
            if !s.unimported_textures.is_empty() {
                let _ = writeln!(out, "  unimported textures:");
                for item in &s.unimported_textures {
                    let _ = writeln!(
                        out,
                        "    - {} ({} files: {})",
                        item.reason,
                        item.count,
                        item.sample_files.join(", ")
                    );
                }
            }
            if !s.unsupported_messages.is_empty() {
                let _ = writeln!(
                    out,
                    "  unsupported script messages ({}):",
                    s.unsupported_messages.len()
                );
                for msg in s.unsupported_messages.iter().take(msg_limit) {
                    let _ = writeln!(out, "    - {msg}");
                }
                if s.unsupported_messages.len() > msg_limit {
                    let _ = writeln!(
                        out,
                        "    ... (+{} more; re-run with --full or -o report.txt for all)",
                        s.unsupported_messages.len() - msg_limit
                    );
                }
            }
            if !s.failed_message_assemblies.is_empty() {
                let _ = writeln!(
                    out,
                    "  message-analysis failed assemblies: {}",
                    s.failed_message_assemblies.join(", ")
                );
            }
            if s.shader_substitutions_total > 0 {
                let _ = writeln!(
                    out,
                    "  shader substitutions on {}: {} ({} unmeasured)",
                    s.shader_device,
                    s.shader_substitutions_total,
                    s.shader_substitutions_unmeasured.len()
                );
                for sub in s
                    .shader_substitutions_unmeasured
                    .iter()
                    .take(shader_sub_limit)
                {
                    let _ = writeln!(out, "    - [unmeasured] {sub}");
                }
                if s.shader_substitutions_unmeasured.len() > shader_sub_limit {
                    let _ = writeln!(
                        out,
                        "    ... (+{} more unmeasured; re-run with --full or -o report.txt for all)",
                        s.shader_substitutions_unmeasured.len() - shader_sub_limit
                    );
                }
            }
            if let Some(atlases) = &s.play_mode_sprite_atlases {
                let _ = writeln!(out, "  sprite atlases: {atlases}");
            }
        }
    }

    // Headless launch smoke test
    if let Some(smoke) = &report.launch_smoke {
        let _ = writeln!(
            out,
            "\n[Launch Smoke Test] {} ({:.2}s)",
            smoke.status, smoke.elapsed_seconds
        );
        if !smoke.tail_lines.is_empty() {
            if smoke.output_truncated {
                let _ = writeln!(
                    out,
                    "  (showing last {} of {} output lines)",
                    smoke.tail_lines.len(),
                    smoke.output_lines_total
                );
            }
            for line in &smoke.tail_lines {
                let _ = writeln!(out, "  {line}");
            }
        }
    }

    let _ = writeln!(out, "\nReport generated in {:.2}s", report.elapsed_seconds);
    let _ = write!(out, "{END_LAUNCH_MARKER}");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redactor_replaces_project_before_home_and_strips_ansi() {
        let home = Path::new("/Users/alice");
        let project = Path::new("/Users/alice/projects/secret-game");
        let redactor = Redactor::new(true, project, Some(home));

        let input = "\x1b[31mError\x1b[0m in /Users/alice/projects/secret-game/Assets/Player.cs (cache: /Users/alice/.cache/unbound)";
        assert_eq!(
            redactor.redact(input),
            "Error in <PROJECT>/Assets/Player.cs (cache: <HOME>/.cache/unbound)"
        );

        let unredacted = Redactor::new(false, project, Some(home));
        assert_eq!(
            unredacted.redact(input),
            "Error in /Users/alice/projects/secret-game/Assets/Player.cs (cache: /Users/alice/.cache/unbound)"
        );
    }

    #[test]
    fn redactor_handles_windows_paths_and_extended_prefix() {
        let mut variants = Vec::new();
        Redactor::push_variants(&mut variants, r"\\?\C:\Users\bob\Game\", "<PROJECT>");
        let redactor = Redactor {
            enabled: true,
            replacements: variants,
        };
        assert_eq!(
            redactor.redact(r"C:\Users\bob\Game\Assets\Foo.cs and C:/Users/bob/Game/Packages"),
            r"<PROJECT>\Assets\Foo.cs and <PROJECT>/Packages"
        );
    }

    #[test]
    fn detect_render_pipeline_handles_builtin_urp_hdrp_and_quality_override() {
        let tmp = std::env::temp_dir().join(format!("unbound-report-rp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let ps = tmp.join("ProjectSettings");
        std::fs::create_dir_all(&ps).unwrap();

        // 1. Built-in (no custom pipeline, no RP packages)
        std::fs::write(
            ps.join("GraphicsSettings.asset"),
            "GraphicsSettings:\n  m_CustomRenderPipeline: {fileID: 0}\n",
        )
        .unwrap();
        assert_eq!(detect_render_pipeline(&tmp, &[]), "Built-in");

        // 2. URP via QualitySettings customRenderPipeline even when GraphicsSettings is null
        std::fs::write(
            ps.join("QualitySettings.asset"),
            "QualitySettings:\n  m_QualitySettings:\n  - customRenderPipeline: {fileID: 11400000, guid: abcdef0123456789abcdef0123456789, type: 2}\n",
        )
        .unwrap();
        let urp_pkg = vec![ManifestPackageEntry {
            name: "com.unity.render-pipelines.universal".to_string(),
            spec: "17.0.3".to_string(),
            category: "unity",
        }];
        assert_eq!(detect_render_pipeline(&tmp, &urp_pkg), "URP (17.0.3)");

        // 3. HDRP flagged as unsupported
        let hdrp_pkg = vec![ManifestPackageEntry {
            name: "com.unity.render-pipelines.high-definition".to_string(),
            spec: "17.0.3".to_string(),
            category: "unity",
        }];
        assert_eq!(
            detect_render_pipeline(&tmp, &hdrp_pkg),
            "HDRP (17.0.3) [unsupported]"
        );

        // 4. Custom SRP without URP/HDRP packages
        assert_eq!(detect_render_pipeline(&tmp, &[]), "Custom SRP");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn fallback_readers_extract_version_and_categorize_manifest_packages() {
        let tmp = std::env::temp_dir().join(format!("unbound-report-fb-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(tmp.join("ProjectSettings")).unwrap();
        std::fs::create_dir_all(tmp.join("Packages")).unwrap();

        std::fs::write(
            tmp.join("ProjectSettings/ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.71f1\nm_EditorVersionWithRevision: 6000.0.71f1 (abc)\n",
        )
        .unwrap();
        std::fs::write(
            tmp.join("Packages/manifest.json"),
            r#"{
  "dependencies": {
    "com.unity.modules.physics": "1.0.0",
    "com.unity.ugui": "2.0.0",
    "com.unbound.mathematics": "1.3.0",
    "com.cysharp.unitask": "https://github.com/Cysharp/UniTask.git?path=src/UniTask/Assets/Plugins/UniTask",
    "com.example.local": "file:../LocalPkg"
  }
}"#,
        )
        .unwrap();

        assert_eq!(
            read_project_version_fallback(&tmp).as_deref(),
            Some("6000.0.71f1")
        );
        let (modules, pkgs) = read_manifest_dependencies(&tmp);
        assert_eq!(modules, 1);
        assert_eq!(pkgs.len(), 4);
        let by_name: BTreeMap<&str, &str> =
            pkgs.iter().map(|p| (p.name.as_str(), p.category)).collect();
        assert_eq!(by_name.get("com.unity.ugui"), Some(&"unity"));
        assert_eq!(by_name.get("com.unbound.mathematics"), Some(&"unbound"));
        assert_eq!(by_name.get("com.cysharp.unitask"), Some(&"git"));
        assert_eq!(by_name.get("com.example.local"), Some(&"local"));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn tail_lines_bounded_respects_line_and_utf8_byte_limits() {
        let lines: Vec<String> = (1..=10).map(|i| format!("line-{i}")).collect();
        let (tail, truncated) = tail_lines_bounded(&lines, 3, 1024);
        assert!(truncated);
        assert_eq!(tail, vec!["line-8", "line-9", "line-10"]);

        // Single huge UTF-8 line clips cleanly without panicking.
        let multibyte = vec!["🔥".repeat(40)];
        let (clipped, trunc2) = tail_lines_bounded(&multibyte, 5, 24);
        assert!(trunc2);
        assert_eq!(clipped.len(), 1);
        assert!(clipped[0].ends_with("..."));
        assert!(clipped[0].len() <= 24);
    }

    #[test]
    fn group_compile_errors_deduplicates_sorts_by_count_and_honors_limit() {
        use unbound_project::compile::{AssemblyResult, DiagnosticInfo};

        let project = Path::new("/Users/alice/MyGame");
        let redactor = Redactor::new(true, project, Some(Path::new("/Users/alice")));

        let mut asm_a_errors = Vec::new();
        for i in 1..=50u32 {
            asm_a_errors.push(DiagnosticInfo {
                id: "CS0246".to_string(),
                message: "The type or namespace name 'MissingType' could not be found".to_string(),
                file: Some(format!("/Users/alice/MyGame/Assets/File{i}.cs")),
                line: i,
                column: 10,
            });
        }
        asm_a_errors.push(DiagnosticInfo {
            id: "CS0103".to_string(),
            message: "The name 'Foo' does not exist".to_string(),
            file: Some("/Users/alice/MyGame/Assets/Other.cs".to_string()),
            line: 7,
            column: 4,
        });

        let assemblies = vec![
            AssemblyResult {
                name: "Assembly-A".to_string(),
                status: "failed".to_string(),
                errors: asm_a_errors,
                ..Default::default()
            },
            AssemblyResult {
                name: "Assembly-B".to_string(),
                status: "failed".to_string(),
                errors: vec![
                    DiagnosticInfo {
                        id: "CS0234".to_string(),
                        message: "Namespace 'Bar' does not exist".to_string(),
                        file: Some("/Users/alice/MyGame/Assets/B1.cs".to_string()),
                        line: 2,
                        column: 1,
                    },
                    DiagnosticInfo {
                        id: "CS0234".to_string(),
                        message: "Namespace 'Bar' does not exist".to_string(),
                        file: Some("/Users/alice/MyGame/Assets/B2.cs".to_string()),
                        line: 3,
                        column: 1,
                    },
                ],
                ..Default::default()
            },
            AssemblyResult {
                name: "Assembly-C".to_string(),
                status: "skipped".to_string(),
                ..Default::default()
            },
        ];

        // With limit = Some(2), both Assembly-A (x50) and Assembly-B (x2) appear before the x1 error.
        let (failed_asms, skipped, total, unique, limited) =
            group_compile_errors(&assemblies, &redactor, Some(2));
        assert_eq!(failed_asms, vec!["Assembly-A", "Assembly-B"]);
        assert_eq!(skipped, 1);
        assert_eq!(total, 53);
        assert_eq!(unique, 3);
        assert_eq!(limited.len(), 2);
        assert_eq!(limited[0].assembly, "Assembly-A");
        assert_eq!(limited[0].count, 50);
        assert_eq!(
            limited[0].format_line(),
            "[Assembly-A] (x50, first at <PROJECT>/Assets/File1.cs(1,10)) CS0246: The type or namespace name 'MissingType' could not be found"
        );
        assert_eq!(limited[1].assembly, "Assembly-B");
        assert_eq!(limited[1].count, 2);

        // With limit = None (--full or -o), all 3 unique groups are kept.
        let (_, _, _, _, unlimited) = group_compile_errors(&assemblies, &redactor, None);
        assert_eq!(unlimited.len(), 3);
        assert_eq!(
            unlimited[2].format_line(),
            "[Assembly-A] <PROJECT>/Assets/Other.cs(7,4): CS0103: The name 'Foo' does not exist"
        );
    }

    #[test]
    fn formatted_reports_emit_copy_paste_markers() {
        let sample = DiagnosticReport {
            kind: "packages",
            redacted: true,
            full: false,
            environment: EnvironmentInfo {
                unbound_version: "6.0.3".to_string(),
                os: "macos".to_string(),
                arch: "aarch64".to_string(),
                os_version: Some("macOS 15.0".to_string()),
                dotnet_version: "SDK 10.0.100".to_string(),
                target: "Standalone".to_string(),
                compile_mode: "EditorPlayMode".to_string(),
                graphics_device: "Metal".to_string(),
                package_provider: "unity".to_string(),
                package_overrides: Vec::new(),
            },
            project: ProjectSummary {
                path: "<PROJECT>".to_string(),
                open_ok: true,
                open_error: None,
                unity_version: Some("6000.0.71f1".to_string()),
                compat_profile: Some("6000.0".to_string()),
                render_pipeline: "Built-in".to_string(),
                modules_installed: None,
                asset_count: Some(12),
                asset_problem_count: Some(0),
                asset_problems_sample: Vec::new(),
                build_scenes: vec!["Assets/Scenes/Main.unity".to_string()],
                manifest_module_count: 10,
                manifest_packages: Vec::new(),
                resolved_package_count: Some(12),
                missing_packages: Vec::new(),
                inexact_packages: Vec::new(),
                replaced_packages: Vec::new(),
                unreplaced_packages: Vec::new(),
            },
            package_readiness: None,
            compile: None,
            api_gaps: None,
            doctor: None,
            launch_smoke: None,
            elapsed_seconds: 0.42,
        };

        let pkg_text = format_package_report(&sample);
        assert!(pkg_text.starts_with(BEGIN_PACKAGE_MARKER));
        assert!(pkg_text.ends_with(END_PACKAGE_MARKER));

        let launch_text = format_launch_report(&sample);
        assert!(launch_text.starts_with(BEGIN_LAUNCH_MARKER));
        assert!(launch_text.ends_with(END_LAUNCH_MARKER));
    }
}
