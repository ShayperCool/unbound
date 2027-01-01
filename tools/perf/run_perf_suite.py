#!/usr/bin/env python3
"""Unbound CI Performance & Memory Regression Suite + Release Baseline System.

Two-tier benchmark and regression gate runner:
  - Tier 1: deterministic zero-noise allocation, VRAM, and algorithmic scaling gates
    (Rust `unbound-render --test perf_gates` + C# `PerfAllocationGateTests`).
  - Tier 2: `--release` timing and memory microbenchmarks (`unbound-render --example perf_bench`)
    aggregated across repeated runs via median, with anonymized hardware baselines and
    GitHub Release Notes rendering.

Privacy rule: zero hostnames, usernames, home directories, or absolute local paths may ever
appear in baseline JSONs or Markdown reports. Every output is validated by `assert_privacy_clean`.
"""

from __future__ import annotations

import argparse
import datetime as dt
import getpass
import json
import math
import os
import platform
import re
import socket
import statistics
import subprocess
import sys
from collections.abc import Sequence
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parents[2]
BASELINES_DIR = ROOT / "benchmarks" / "baselines"
SCHEMA_VERSION = 1
# perf_bench uses nearest rank. Below 20 observations p95 is the maximum.
MIN_P95_SAMPLES = 20

# Ordered display metadata for Tier 2 metrics: (key, label, value_field, unit, kind)
# kind: "timing" (lower is better), "memory" (lower is better), "size" (lower is better)
METRIC_SPECS: list[tuple[str, str, str | None, str, str]] = [
    ("draw_batch_parse_1k_us", "Draw batch parse (1k)", "p50", "us", "timing"),
    ("draw_batch_parse_5k_us", "Draw batch parse (5k)", "p50", "us", "timing"),
    ("draw_prep_and_sort_1k_us", "Draw prep & sort (1k)", "p50", "us", "timing"),
    ("draw_prep_and_sort_5k_us", "Draw prep & sort (5k)", "p50", "us", "timing"),
    ("transform_hierarchy_1k_us", "Transform hierarchy (1k)", "p50", "us", "timing"),
    ("transform_hierarchy_4k_us", "Transform hierarchy (4k)", "p50", "us", "timing"),
    ("culling_frustum_4k_us", "Frustum culling (4k)", "p50", "us", "timing"),
    ("utex_astc6x6_encode_256_ms", "UTEX ASTC 6x6 encode (256)", "p50", "ms", "timing"),
    ("utex_etc2_encode_256_ms", "UTEX ETC2 encode (256)", "p50", "ms", "timing"),
    ("udoc_pack_and_read_1k_ms", "UDOC pack & read (1k)", "p50", "ms", "timing"),
    ("shader_parse_and_lower_ms", "Shader parse & lower", "p50", "ms", "timing"),
    ("peak_rss_mb", "Peak RSS", None, "MiB", "memory"),
]

REQUIRED_METRIC_KEYS: tuple[str, ...] = tuple(spec[0] for spec in METRIC_SPECS)
_METRIC_FIELD_BY_KEY: dict[str, str | None] = {key: field for key, _, field, _, _ in METRIC_SPECS}

COMPARISON_STATUS_COMPARED = "compared"
COMPARISON_STATUS_MISSING_BASELINE = "missing_baseline"
COMPARISON_STATUS_PROFILE_MISMATCH = "profile_mismatch"
COMPARISON_STATUS_NOT_REQUESTED = "not_requested"
COMPARISON_STATUS_INCOMPLETE_METRICS = "incomplete_metrics"

FRAME_TIMING_KEYS = (
    "draw_batch_parse_1k_us",
    "draw_batch_parse_5k_us",
    "draw_prep_and_sort_1k_us",
    "draw_prep_and_sort_5k_us",
    "transform_hierarchy_1k_us",
    "transform_hierarchy_4k_us",
    "culling_frustum_4k_us",
)

TEXTURE_VRAM_KEYS = (
    "utex_astc6x6_encode_256_ms",
    "utex_etc2_encode_256_ms",
)

FORBIDDEN_PATH_PATTERNS = (
    re.compile(r"/home/[^\s\"'`]+", re.IGNORECASE),
    re.compile(r"/Users/[^\s\"'`]+", re.IGNORECASE),
    re.compile(r"[A-Za-z]:\\+Users\\+[^\s\"'`]+", re.IGNORECASE),
    re.compile(r"[A-Za-z]:/Users/[^\s\"'`]+", re.IGNORECASE),
    re.compile(r"/mnt/data/[^\s\"'`]+", re.IGNORECASE),
    re.compile(r"/root/[^\s\"'`]+", re.IGNORECASE),
)

PROFILE_ID_RE = re.compile(r"^[a-z0-9][a-z0-9_-]{1,63}$")


class PrivacyViolationError(ValueError):
    """Raised when an output report or baseline leaks personal or machine-identifying data."""


def _collect_forbidden_literals(extra_forbidden: list[str] | None = None) -> list[tuple[str, str]]:
    """Collect machine-specific literals that must never appear in persisted outputs."""
    items: list[tuple[str, str]] = []
    seen: set[str] = set()

    def add(label: str, value: str | None) -> None:
        if not value:
            return
        cleaned = value.strip()
        if len(cleaned) < 3:
            return
        for variant_label, variant in (
            (label, cleaned),
            (f"{label}:json_escaped", cleaned.replace("\\", "\\\\")),
        ):
            key = variant.lower()
            if key in seen:
                continue
            seen.add(key)
            items.append((variant_label, variant))

    try:
        host = socket.gethostname()
        add("hostname", host)
        if "." in host:
            add("short_hostname", host.split(".", 1)[0])
    except OSError:
        pass

    try:
        add("username", getpass.getuser())
    except Exception:
        pass

    for env_key in ("USER", "USERNAME", "LOGNAME"):
        add(f"env:{env_key}", os.environ.get(env_key))

    for env_key in ("HOME", "USERPROFILE"):
        add(f"env:{env_key}", os.environ.get(env_key))

    try:
        expanded_home = str(Path.home())
        if expanded_home not in ("/", "\\"):
            add("home_dir", expanded_home)
    except Exception:
        pass

    if extra_forbidden:
        for idx, literal in enumerate(extra_forbidden):
            add(f"extra:{idx}", literal)

    return items


def assert_privacy_clean(text: str, extra_forbidden: list[str] | None = None) -> None:
    """Validate that `text` contains no hostnames, usernames, home paths, or local paths."""
    violations: list[str] = []

    for pat in FORBIDDEN_PATH_PATTERNS:
        if pat.search(text):
            violations.append(f"matched forbidden path pattern {pat.pattern!r}")

    lower_text = text.lower()
    for label, literal in _collect_forbidden_literals(extra_forbidden):
        if literal.lower() in lower_text:
            # Guard against generic CI runner names like "runner" only when matched inside a path;
            # exact token matches on usernames/hostnames are still rejected everywhere.
            if label.startswith(("hostname", "short_hostname", "username", "env:USER", "env:USERNAME", "env:LOGNAME")):
                token_re = re.compile(rf"(?<![a-z0-9]){re.escape(literal)}(?![a-z0-9])", re.IGNORECASE)
                if token_re.search(text):
                    violations.append(f"leaked {label}")
            else:
                violations.append(f"leaked {label}")

    if violations:
        raise PrivacyViolationError("Privacy sanitizer blocked output: " + "; ".join(violations))


def _run_cmd_capture(cmd: list[str], cwd: Path = ROOT, timeout: int = 10) -> str:
    try:
        proc = subprocess.run(
            cmd,
            cwd=cwd,
            capture_output=True,
            text=True,
            timeout=timeout,
            check=False,
        )
        if proc.returncode == 0:
            return proc.stdout.strip()
    except Exception:
        pass
    return ""


def _clean_hw_label(raw: str, default: str = "unknown") -> str:
    text = re.sub(r"\s+", " ", (raw or "").strip())
    # Strip PCI bus addresses or serial-like bracketed codes.
    text = re.sub(r"\b[0-9a-fA-F]{4}:[0-9a-fA-F]{2}:[0-9a-fA-F]{2}\.[0-9]\b", "", text)
    text = re.sub(r"\s+", " ", text).strip(" -,:;")
    return text or default


def detect_os_name() -> str:
    sys_name = platform.system().lower()
    if sys_name == "darwin":
        return "macos"
    if sys_name.startswith("win"):
        return "windows"
    return "linux"


def detect_arch() -> str:
    machine = platform.machine().lower()
    if machine in ("amd64", "x86_64"):
        return "x86_64"
    if machine in ("aarch64", "arm64"):
        return "arm64"
    return re.sub(r"[^a-z0-9_]", "", machine) or "unknown"


def detect_cpu_model(os_name: str) -> str:
    if os_name == "linux":
        try:
            for line in Path("/proc/cpuinfo").read_text(encoding="utf-8", errors="ignore").splitlines():
                if line.lower().startswith("model name"):
                    return _clean_hw_label(line.split(":", 1)[1])
        except OSError:
            pass
    elif os_name == "macos":
        brand = _run_cmd_capture(["sysctl", "-n", "machdep.cpu.brand_string"])
        if brand:
            return _clean_hw_label(brand)
    return _clean_hw_label(platform.processor(), default="unknown")


def detect_ram_gb(os_name: str) -> int:
    if os_name == "linux":
        try:
            for line in Path("/proc/meminfo").read_text(encoding="utf-8", errors="ignore").splitlines():
                if line.startswith("MemTotal:"):
                    kb = int(line.split()[1])
                    return max(1, round(kb / (1024 * 1024)))
        except Exception:
            pass
    elif os_name == "macos":
        raw = _run_cmd_capture(["sysctl", "-n", "hw.memsize"])
        if raw.isdigit():
            return max(1, round(int(raw) / (1024**3)))
    return 0


def detect_gpu_model(os_name: str) -> str:
    if os_name == "linux":
        nv = _run_cmd_capture(
            ["nvidia-smi", "--query-gpu=name", "--format=csv,noheader"]
        )
        if nv:
            return _clean_hw_label(nv.splitlines()[0])
        lspci = _run_cmd_capture(["lspci"])
        for line in lspci.splitlines():
            if "VGA compatible controller" in line or "3D controller" in line:
                parts = line.split(":", 2)
                if len(parts) >= 3:
                    return _clean_hw_label(parts[2])
        return "none"
    if os_name == "macos":
        sp = _run_cmd_capture(["system_profiler", "SPDisplaysDataType"])
        for line in sp.splitlines():
            stripped = line.strip()
            if stripped.startswith("Chipset Model:"):
                return _clean_hw_label(stripped.split(":", 1)[1])
        return "apple-gpu"
    return "unknown"


def detect_graphics_backend(os_name: str, gpu_model: str, is_ci: bool) -> str:
    if is_ci or gpu_model.lower() in ("none", "unknown", ""):
        return "cpu"
    if os_name == "macos":
        return "metal"
    if os_name == "windows":
        return "dx12"
    return "vulkan"


def slugify_gpu(gpu_model: str) -> str:
    """Produce a compact anonymized GPU slug like `rtx4060` or `apple-m2-pro`."""
    low = (gpu_model or "").lower()
    if not low or low in ("none", "unknown"):
        return "cpu"

    # Match common NVIDIA/AMD/Intel/Apple marketing names cleanly.
    m = re.search(r"\b(rtx|gtx|rx)\s*([0-9]{3,4})(\s*(ti|super|xt|xtx))?(\s*laptop)?\b", low)
    if m:
        family = m.group(1)
        num = m.group(2)
        suffix = re.sub(r"\s+", "", (m.group(3) or ""))
        laptop = "-laptop" if m.group(5) else ""
        return f"{family}{num}{suffix}{laptop}"

    m_apple = re.search(r"\bapple\s+m([0-9]+)(\s+(pro|max|ultra))?\b", low)
    if m_apple:
        gen = m_apple.group(1)
        tier = f"-{m_apple.group(3)}" if m_apple.group(3) else ""
        return f"apple-m{gen}{tier}"

    slug = re.sub(r"[^a-z0-9]+", "-", low).strip("-")
    return slug[:28].rstrip("-") or "gpu"


def make_profile_id(
    os_name: str,
    arch: str,
    gpu_model: str,
    mode: str,
    override: str | None = None,
) -> str:
    if override:
        pid = override.strip().lower()
    elif mode == "ci":
        pid = f"ci-{os_name}-{arch}"
    else:
        pid = f"{os_name}-{arch}-{slugify_gpu(gpu_model)}"
    if not PROFILE_ID_RE.match(pid):
        raise ValueError(f"Invalid anonymized profile_id {pid!r} (must match {PROFILE_ID_RE.pattern})")
    return pid


def detect_git_sha(root: Path = ROOT) -> str:
    sha = _run_cmd_capture(["git", "rev-parse", "--short=12", "HEAD"], cwd=root)
    return sha or "unknown"


def detect_workspace_version(root: Path = ROOT) -> str:
    cargo_toml = root / "Cargo.toml"
    try:
        text = cargo_toml.read_text(encoding="utf-8")
        m = re.search(r'^\s*version\s*=\s*"([^"]+)"', text, re.MULTILINE)
        if m:
            return f"v{m.group(1)}"
    except OSError:
        pass
    return "v0.0.0"


def build_hardware_passport(
    mode: str,
    version: str | None = None,
    profile_override: str | None = None,
) -> dict[str, Any]:
    os_name = detect_os_name()
    arch = detect_arch()
    is_ci = mode == "ci" or os.environ.get("GITHUB_ACTIONS", "").lower() == "true"
    cpu_model = detect_cpu_model(os_name)
    cpu_cores = os.cpu_count() or 1
    ram_gb = detect_ram_gb(os_name)
    gpu_model = "none" if is_ci else detect_gpu_model(os_name)
    graphics_backend = detect_graphics_backend(os_name, gpu_model, is_ci)
    effective_mode = "ci" if is_ci else mode
    profile_id = make_profile_id(os_name, arch, gpu_model, effective_mode, override=profile_override)

    passport = {
        "profile_id": profile_id,
        "os": os_name,
        "arch": arch,
        "cpu_model": cpu_model,
        "cpu_cores": cpu_cores,
        "ram_gb": ram_gb,
        "gpu_model": gpu_model,
        "graphics_backend": graphics_backend,
        "git_sha": detect_git_sha(),
        "version": version or detect_workspace_version(),
        "timestamp_utc": dt.datetime.now(dt.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
    }
    assert_privacy_clean(json.dumps(passport))
    return passport


def _find_dotnet() -> str:
    for candidate in (
        os.environ.get("DOTNET_ROOT") and str(Path(os.environ["DOTNET_ROOT"]) / "dotnet"),
        str(Path.home() / ".dotnet" / "dotnet"),
        "/usr/local/share/dotnet/dotnet",
        "dotnet",
    ):
        if not candidate:
            continue
        if candidate == "dotnet" or Path(candidate).is_file():
            return candidate
    return "dotnet"


def _resolve_build_target_dir(use_direct_cargo: bool) -> Path:
    if os.environ.get("CARGO_TARGET_DIR"):
        return Path(os.environ["CARGO_TARGET_DIR"])
    if not use_direct_cargo:
        out = _run_cmd_capture([sys.executable, "tools/build.py", "--cache", "none", "--print-env"])
        if out:
            try:
                env_map = json.loads(out)
                if "CARGO_TARGET_DIR" in env_map:
                    return Path(env_map["CARGO_TARGET_DIR"])
            except json.JSONDecodeError:
                pass
    return ROOT / "target"


def _cargo_cmd(args: list[str], use_direct_cargo: bool) -> list[str]:
    if use_direct_cargo:
        return ["cargo", *args]
    return [sys.executable, "tools/build.py", "--", *args]


def run_tier1_gates(
    use_direct_cargo: bool,
    skip_managed: bool = False,
) -> dict[str, dict[str, Any]]:
    results: dict[str, dict[str, Any]] = {}

    rust_cmd = _cargo_cmd(
        [
            "test",
            "--release",
            "--locked",
            "-p",
            "unbound-render",
            "--test",
            "perf_gates",
            "--",
            "--test-threads=1",
        ],
        use_direct_cargo,
    )
    print(f"[tier1] running Rust perf_gates: {' '.join(rust_cmd)}", file=sys.stderr)
    rust_proc = subprocess.run(rust_cmd, cwd=ROOT, check=False)
    results["rust_perf_gates"] = {
        "passed": rust_proc.returncode == 0,
        "exit_code": rust_proc.returncode,
    }

    if not skip_managed:
        dotnet = _find_dotnet()
        managed_cmd = [
            dotnet,
            "test",
            "managed/UnityEngine.Tests/UnityEngine.Tests.csproj",
            "-c",
            "Release",
            "--filter",
            "FullyQualifiedName~PerfAllocationGateTests",
        ]
        print(f"[tier1] running C# PerfAllocationGateTests: {' '.join(managed_cmd)}", file=sys.stderr)
        managed_proc = subprocess.run(managed_cmd, cwd=ROOT, check=False)
        results["managed_alloc_gates"] = {
            "passed": managed_proc.returncode == 0,
            "exit_code": managed_proc.returncode,
        }

    return results


def aggregate_bench_runs(runs: list[dict[str, Any]]) -> dict[str, Any]:
    """Compute element-wise medians across multiple Tier 2 benchmark JSON outputs."""
    if not runs:
        raise ValueError("Cannot aggregate empty benchmark runs")

    def med_num(values: list[float | int], as_int: bool = False) -> float | int:
        m = statistics.median(values)
        if as_int:
            return int(round(m))
        return round(float(m), 3)

    first = runs[0]
    out: dict[str, Any] = {"schema_version": int(first.get("schema_version", SCHEMA_VERSION))}
    for key, sample_val in first.items():
        if key == "schema_version":
            continue
        if isinstance(sample_val, dict):
            sub: dict[str, Any] = {}
            for sub_key, sub_val in sample_val.items():
                col = [r[key][sub_key] for r in runs]
                if isinstance(sub_val, bool):
                    sub[sub_key] = all(bool(x) for x in col)
                elif isinstance(sub_val, int):
                    if sub_key == "sample_count":
                        # Each percentile comes from one run. Repeats do not increase its sample size.
                        sub[sub_key] = min(col)
                    elif "alloc" in sub_key or "peak" in sub_key:
                        # Preserve worst-case allocation count/bytes across runs so leaks cannot hide.
                        sub[sub_key] = max(int(x) for x in col)
                    else:
                        sub[sub_key] = med_num(col, as_int=True)
                elif isinstance(sub_val, float):
                    sub[sub_key] = med_num(col, as_int=False)
                else:
                    sub[sub_key] = sub_val
            out[key] = sub
        elif isinstance(sample_val, bool):
            out[key] = all(bool(r[key]) for r in runs)
        elif isinstance(sample_val, int):
            out[key] = med_num([r[key] for r in runs], as_int=True)
        elif isinstance(sample_val, float):
            out[key] = med_num([r[key] for r in runs], as_int=False)
        else:
            out[key] = sample_val
    return out


def build_tier2_benchmark(use_direct_cargo: bool, target_dir: Path, root: Path = ROOT) -> Path:
    build_cmd = _cargo_cmd(
        ["build", "--release", "--locked", "-p", "unbound-render", "--example", "perf_bench"],
        use_direct_cargo,
    )
    print(f"[tier2] building perf_bench (--release): {' '.join(build_cmd)}", file=sys.stderr)
    build_env = None
    if root != ROOT:
        # CI builds the other revision in its own target, even under a global target override.
        build_env = {**os.environ, "CARGO_TARGET_DIR": str(target_dir)}
        build_env.pop("CARGO_BUILD_BUILD_DIR", None)
    build_proc = subprocess.run(build_cmd, cwd=root, env=build_env, check=False)
    if build_proc.returncode != 0:
        raise RuntimeError(f"Building perf_bench failed with exit code {build_proc.returncode}")

    exe_suffix = ".exe" if os.name == "nt" else ""
    candidates = [
        target_dir / "release" / "examples" / f"perf_bench{exe_suffix}",
        target_dir / "build" / "release" / "examples" / f"perf_bench{exe_suffix}",
    ]
    bench_bin = next((p for p in candidates if p.is_file()), None)
    if bench_bin is None:
        raise FileNotFoundError(
            "Compiled perf_bench binary not found in expected release example directories"
        )

    return bench_bin


def run_tier2_benchmarks(
    mode: str,
    runs: int,
    bench_bin: Path,
    root: Path = ROOT,
) -> dict[str, Any]:
    # Even on CI, use full samples so p95 is not the slowest call in each run.
    bench_args = [str(bench_bin)]

    # One warmup run (discarded) before measured runs.
    print(f"[tier2] warmup run ({mode})", file=sys.stderr)
    subprocess.run(bench_args, cwd=root, check=True, stdout=subprocess.DEVNULL)

    samples: list[dict[str, Any]] = []
    for idx in range(runs):
        print(f"[tier2] measured run {idx + 1}/{runs}", file=sys.stderr)
        proc = subprocess.run(
            bench_args,
            cwd=root,
            capture_output=True,
            text=True,
            check=True,
        )
        samples.append(json.loads(proc.stdout))

    metrics = aggregate_bench_runs(samples)
    if metrics["schema_version"] == 1:
        # A base checkout can still have the v1 binary. This invocation always used full runs.
        for key, _, _, _, kind in METRIC_SPECS:
            if kind == "timing" and isinstance(metrics.get(key), dict):
                metrics[key].setdefault("sample_count", _v1_sample_count(key, quick=False))
    return metrics


def _v1_sample_count(key: str, quick: bool) -> int:
    """Fixed sample sizes in perf_bench schema 1, before per-metric counts were emitted."""
    if key in FRAME_TIMING_KEYS:
        return 11 if quick else 25
    return 3 if quick else 7


def _sample_count(metrics: dict[str, Any], key: str, profile: str | None = None) -> int | None:
    entry = metrics[key]
    if "sample_count" not in entry and metrics.get("schema_version") == 1 and profile and profile != "unknown":
        return _v1_sample_count(key, quick=profile.startswith("ci-"))
    count = entry.get("sample_count")
    return count if type(count) is int and count > 0 else None


def _as_finite_float(val: Any) -> float | None:
    if isinstance(val, bool) or not isinstance(val, (int, float)):
        return None
    f = float(val)
    return f if math.isfinite(f) else None


def extract_metric_value(metrics: Any, key: str, field: str | None) -> float | None:
    if not isinstance(metrics, dict) or key not in metrics:
        return None
    val = metrics[key]
    if field is None:
        return _as_finite_float(val)
    if isinstance(val, dict) and field in val:
        return _as_finite_float(val[field])
    return None


def sanitize_baseline_ref(value: str | None) -> str | None:
    """Anonymize path-like baseline references so persisted reports never leak local directories."""
    if value is None:
        return None
    if "/" in value or "\\" in value or ":" in value:
        name = Path(value.replace("\\", "/")).name or "baseline.json"
        return f"<local-file>/{name}"
    return value


def find_missing_required_metrics(
    metrics: Any,
    required_metrics: Sequence[str] = REQUIRED_METRIC_KEYS,
) -> list[str]:
    """Return required metric keys that are absent or have non-numeric/non-finite values."""
    missing: list[str] = []
    for key in required_metrics:
        field = _METRIC_FIELD_BY_KEY.get(key)
        if extract_metric_value(metrics, key, field) is None:
            missing.append(key)
        elif field == "p50":
            entry = metrics[key]
            needs_count = "sample_count" in entry or metrics.get("schema_version", 1) != 1
            if needs_count and _sample_count(metrics, key) is None:
                missing.append(f"{key}.sample_count")
            p95 = extract_metric_value(metrics, key, "p95")
            if p95 is None or p95 < 0:
                missing.append(f"{key}.p95")
    return missing


def compare_baselines(
    baseline_doc: dict[str, Any] | None,
    current_doc: dict[str, Any],
    fail_on_timing_regression_pct: float | None = None,
    required_metrics: Sequence[str] = REQUIRED_METRIC_KEYS,
    requested_baseline: str | None = None,
    confirm_p95: set[str] | None = None,
) -> dict[str, Any]:
    """Compare current metrics against a recorded baseline and classify regressions.

    Explicitly distinguishes:
      - ``"compared"``: baseline exists and all required metrics are present in both docs.
      - ``"missing_baseline"``: baseline is absent, current metrics are complete (``passed=False``).
      - ``"profile_mismatch"``: the baseline is for different hardware (``passed=False``).
      - ``"incomplete_metrics"``: one or more required metrics are missing/invalid in either doc,
        or zero comparable rows were produced (``passed=False``).
    """
    curr_metrics = current_doc.get("metrics", current_doc) if isinstance(current_doc, dict) else {}
    curr_hw = current_doc.get("hardware", {}) if isinstance(current_doc, dict) else {}
    curr_profile = curr_hw.get("profile_id", "unknown") if isinstance(curr_hw, dict) else "unknown"
    curr_version = curr_hw.get("version", "unknown") if isinstance(curr_hw, dict) else "unknown"
    safe_requested = sanitize_baseline_ref(requested_baseline)
    missing_current = find_missing_required_metrics(curr_metrics, required_metrics)
    base_metrics = baseline_doc.get("metrics", baseline_doc) if isinstance(baseline_doc, dict) else {}
    base_hw = baseline_doc.get("hardware", {}) if isinstance(baseline_doc, dict) else {}
    base_profile = base_hw.get("profile_id", "unknown") if isinstance(base_hw, dict) else "unknown"
    base_version = base_hw.get("version", "unknown") if isinstance(base_hw, dict) else "unknown"
    profiles = {
        "baseline_found": baseline_doc is not None,
        "requested_baseline": safe_requested,
        "baseline_profile": base_profile if baseline_doc is not None else None,
        "baseline_version": base_version if baseline_doc is not None else None,
        "current_profile": curr_profile,
        "current_version": curr_version,
        "baseline_git_sha": base_hw.get("git_sha") if isinstance(base_hw, dict) else None,
        "current_git_sha": curr_hw.get("git_sha") if isinstance(curr_hw, dict) else None,
        "timing_threshold_pct": fail_on_timing_regression_pct,
    }

    if baseline_doc is None or base_profile != curr_profile:
        if baseline_doc is not None:
            status = COMPARISON_STATUS_PROFILE_MISMATCH
            reason = f"Baseline profile {base_profile!r} does not match {curr_profile!r}."
        elif missing_current:
            status = COMPARISON_STATUS_INCOMPLETE_METRICS
            reason = (
                f"No baseline found for {safe_requested!r} (profile {curr_profile!r}) "
                f"and current metrics are missing {len(missing_current)} required metric(s)."
            )
        else:
            status = COMPARISON_STATUS_MISSING_BASELINE
            reason = (
                f"No matching baseline found for {safe_requested!r} "
                f"(profile {curr_profile!r})."
            )
        return {
            **profiles,
            "status": status,
            "passed": False,
            "rows": [],
            "missing_baseline_metrics": [],
            "missing_current_metrics": missing_current,
            "deterministic_failures": [],
            "timing_failures": [],
            "p95_skipped": [],
            "reason": reason,
        }

    missing_baseline = find_missing_required_metrics(base_metrics, required_metrics)

    rows: list[dict[str, Any]] = []
    deterministic_failures: list[str] = []
    timing_failures: list[str] = []
    p95_skipped: list[str] = []

    def compare_field(key: str, label: str, field: str | None, unit: str, kind: str) -> None:
        base_val = extract_metric_value(base_metrics, key, field)
        curr_val = extract_metric_value(curr_metrics, key, field)
        if base_val is None or curr_val is None:
            return
        if field == "p95":
            base_n = _sample_count(base_metrics, key, base_profile)
            curr_n = _sample_count(curr_metrics, key, curr_profile)
            if min(base_n or 0, curr_n or 0) < MIN_P95_SAMPLES:
                p95_skipped.append(
                    f"{key} (baseline {base_n or 'unknown'}, current {curr_n or 'unknown'} samples)"
                )
                return
        if field:
            label = f"{label} {field}"

        if base_val == 0.0:
            delta_pct = 0.0 if curr_val == 0.0 else 100.0
        else:
            delta_pct = ((curr_val - base_val) / base_val) * 100.0

        row_status = "OK"
        if kind == "timing" and fail_on_timing_regression_pct is not None and delta_pct > fail_on_timing_regression_pct:
            if field == "p95" and confirm_p95 is not None and key not in confirm_p95:
                # This spike appeared only on the second pair of measurements.
                row_status = "WARN"
            else:
                row_status = "FAIL"
                timing_failures.append(
                    f"{label}: +{delta_pct:.1f}% exceeds threshold +{fail_on_timing_regression_pct:.1f}%"
                )
        elif delta_pct > 15.0:
            row_status = "WARN"
        elif delta_pct < -5.0:
            row_status = "IMPROVED"

        rows.append(
            {
                "key": key,
                "field": field,
                "label": label,
                "unit": unit,
                "baseline": round(base_val, 3),
                "current": round(curr_val, 3),
                "delta_pct": round(delta_pct, 2),
                "status": row_status,
            }
        )

    for key, label, field, unit, kind in METRIC_SPECS:
        compare_field(key, label, field, unit, kind)
        if kind == "timing":
            compare_field(key, label, "p95", unit, kind)

    # Deterministic allocation & VRAM checks (zero tolerance for regressions).
    if isinstance(curr_metrics, dict) and isinstance(base_metrics, dict):
        for key in FRAME_TIMING_KEYS:
            curr_entry = curr_metrics.get(key)
            base_entry = base_metrics.get(key)
            if isinstance(curr_entry, dict) and isinstance(base_entry, dict):
                curr_allocs = int(curr_entry.get("alloc_count", 0))
                base_allocs = int(base_entry.get("alloc_count", 0))
                if curr_allocs > base_allocs:
                    deterministic_failures.append(
                        f"{key}.alloc_count regressed: {base_allocs} -> {curr_allocs}"
                    )

        for key in TEXTURE_VRAM_KEYS:
            curr_entry = curr_metrics.get(key)
            base_entry = base_metrics.get(key)
            if isinstance(curr_entry, dict):
                if curr_entry.get("native_block_upload") is False:
                    deterministic_failures.append(f"{key}.native_block_upload became false")
                if isinstance(base_entry, dict):
                    base_vram = int(base_entry.get("vram_bytes_1024", 0))
                    curr_vram = int(curr_entry.get("vram_bytes_1024", 0))
                    if base_vram > 0 and curr_vram > base_vram:
                        deterministic_failures.append(
                            f"{key}.vram_bytes_1024 regressed: {base_vram} -> {curr_vram}"
                        )

        curr_udoc = curr_metrics.get("udoc_pack_and_read_1k_ms")
        base_udoc = base_metrics.get("udoc_pack_and_read_1k_ms")
        if isinstance(curr_udoc, dict) and isinstance(base_udoc, dict):
            base_comp = int(base_udoc.get("compressed_bytes", 0))
            curr_comp = int(curr_udoc.get("compressed_bytes", 0))
            if base_comp > 0 and curr_comp > int(base_comp * 1.05):
                deterministic_failures.append(
                    f"udoc_pack_and_read_1k_ms.compressed_bytes regressed >5%: {base_comp} -> {curr_comp}"
                )

    if missing_baseline or missing_current or not rows:
        status = COMPARISON_STATUS_INCOMPLETE_METRICS
        passed = False
        parts: list[str] = []
        if missing_baseline:
            parts.append(f"baseline missing {len(missing_baseline)} required metric(s)")
        if missing_current:
            parts.append(f"current missing {len(missing_current)} required metric(s)")
        if not rows and not parts:
            parts.append("no comparable metrics were found")
        reason = "Incomplete metrics: " + "; ".join(parts) + "."
    else:
        status = COMPARISON_STATUS_COMPARED
        passed = not deterministic_failures and not timing_failures
        reason = None

    return {
        **profiles,
        "status": status,
        "passed": passed,
        "rows": rows,
        "missing_baseline_metrics": missing_baseline,
        "missing_current_metrics": missing_current,
        "deterministic_failures": deterministic_failures,
        "timing_failures": timing_failures,
        "p95_skipped": p95_skipped,
        "reason": reason,
    }


def _fmt_val(val: float, unit: str) -> str:
    if unit == "us":
        return f"{val:.2f} us"
    if unit == "ms":
        return f"{val:.3f} ms"
    if unit == "MiB":
        return f"{val:.1f} MiB"
    return f"{val:.2f} {unit}"


def render_standalone_markdown(
    profile_id: str,
    metrics: dict[str, Any],
    tier1: dict[str, Any] | None = None,
    note: str | None = None,
) -> str:
    lines: list[str] = [f"### Performance summary (`{profile_id}`)", ""]
    if note:
        lines.append(note)
        lines.append("")
    if tier1:
        gate_parts = [
            f"`{name}`: {'PASS' if info.get('passed') else 'FAIL'}"
            for name, info in tier1.items()
        ]
        lines.append("Tier 1 gates: " + ", ".join(gate_parts))
        lines.append("")
    lines.append("| Metric | Value | p95 | Allocs |")
    lines.append("| --- | ---: | ---: | ---: |")
    for key, label, field, unit, _ in METRIC_SPECS:
        val = extract_metric_value(metrics, key, field)
        if val is None:
            continue
        entry = metrics.get(key)
        p95_val = _as_finite_float(entry.get("p95")) if isinstance(entry, dict) else None
        p95_str = _fmt_val(p95_val, unit) if p95_val is not None else "-"
        allocs_str = str(entry.get("alloc_count", "-")) if isinstance(entry, dict) else "-"
        lines.append(f"| {label} | {_fmt_val(val, unit)} | {p95_str} | {allocs_str} |")
    md = "\n".join(lines) + "\n"
    assert_privacy_clean(md)
    return md


def render_comparison_markdown(comparison: dict[str, Any], tier1: dict[str, Any] | None = None) -> str:
    lines: list[str] = []
    if comparison.get("baseline_found", True) and comparison.get("baseline_profile"):
        lines.append(
            f"### Performance comparison (`{comparison['current_profile']}` vs "
            f"`{comparison['baseline_version']}/{comparison['baseline_profile']}`)"
        )
    else:
        lines.append(f"### Performance comparison (`{comparison['current_profile']}` — no baseline)")
    lines.append("")
    comp_status = comparison.get("status", COMPARISON_STATUS_COMPARED)
    verdict = "PASS" if comparison.get("passed") else "FAIL"
    lines.append(f"Comparison status: `{comp_status}` ({verdict})")
    if comparison.get("baseline_git_sha") and comparison.get("current_git_sha"):
        lines.append("")
        lines.append(f"Base `{comparison['baseline_git_sha']}` → current `{comparison['current_git_sha']}`")
    if comp_status == COMPARISON_STATUS_COMPARED:
        threshold = comparison.get("timing_threshold_pct")
        lines.append("")
        lines.append(
            f"Timing gate: p50 and eligible p95 fail above +{threshold:g}%. Smaller increases above +15% warn."
            if threshold is not None else "Timing changes are informational."
        )
    if comparison.get("reason"):
        lines.append(f"> {comparison['reason']}")
    if first := comparison.get("first_attempt"):
        lines.extend([
            "",
            "Repeated both measurements. A p95 regression must exceed the threshold twice to fail.",
            "The first measurement flagged these regressions.",
        ])
        lines.extend(f"- {msg}" for msg in first["timing_failures"])
        lines.extend(["", "#### Second measurement"])
    lines.append("")
    if tier1:
        gate_parts = [
            f"`{name}`: {'PASS' if info.get('passed') else 'FAIL'}"
            for name, info in tier1.items()
        ]
        lines.append("Tier 1 gates: " + ", ".join(gate_parts))
        lines.append("")

    if comparison["rows"]:
        lines.append("| Metric | Baseline | Current | Delta % | Status |")
        lines.append("| --- | ---: | ---: | ---: | :---: |")
        for row in comparison["rows"]:
            sign = "+" if row["delta_pct"] > 0 else ""
            lines.append(
                f"| {row['label']} | {_fmt_val(row['baseline'], row['unit'])} | "
                f"{_fmt_val(row['current'], row['unit'])} | {sign}{row['delta_pct']:.1f}% | {row['status']} |"
            )
    else:
        lines.append("No comparable metrics were evaluated.")

    if comparison.get("p95_skipped"):
        lines.extend(["", f"p95 skipped (requires at least {MIN_P95_SAMPLES} samples per run):"])
        lines.extend(f"- {reason}" for reason in comparison["p95_skipped"])

    if comparison.get("missing_baseline_metrics"):
        lines.append("")
        lines.append(
            "Missing baseline metrics: "
            + ", ".join(f"`{k}`" for k in comparison["missing_baseline_metrics"])
        )

    if comparison.get("missing_current_metrics"):
        lines.append("")
        lines.append(
            "Missing current metrics: "
            + ", ".join(f"`{k}`" for k in comparison["missing_current_metrics"])
        )

    if comparison["deterministic_failures"]:
        lines.append("")
        lines.append("Deterministic regressions:")
        for msg in comparison["deterministic_failures"]:
            lines.append(f"- {msg}")

    if comparison["timing_failures"]:
        lines.append("")
        lines.append("Timing threshold regressions:")
        for msg in comparison["timing_failures"]:
            lines.append(f"- {msg}")

    md = "\n".join(lines) + "\n"
    assert_privacy_clean(md)
    return md


def _version_sort_key(tag: str) -> tuple[int, ...]:
    nums = [int(n) for n in re.findall(r"\d+", tag)]
    return tuple(nums) if nums else (0,)


def find_previous_version(version: str, baselines_root: Path = BASELINES_DIR) -> str | None:
    if not baselines_root.is_dir():
        return None
    target_key = _version_sort_key(version)
    candidates = [
        p.name
        for p in baselines_root.iterdir()
        if p.is_dir() and p.name != version and _version_sort_key(p.name) < target_key
    ]
    if not candidates:
        return None
    candidates.sort(key=_version_sort_key)
    return candidates[-1]


def resolve_baseline_path(
    version_or_path: str,
    profile_id: str,
    baselines_root: Path = BASELINES_DIR,
) -> Path | None:
    direct = Path(version_or_path)
    if version_or_path != "latest" and direct.is_file():
        return direct

    if version_or_path == "latest":
        if not baselines_root.is_dir():
            return None
        versions = sorted(
            [p.name for p in baselines_root.iterdir() if p.is_dir()],
            key=_version_sort_key,
            reverse=True,
        )
        for ver in versions:
            candidate = baselines_root / ver / f"{profile_id}.json"
            if candidate.is_file():
                return candidate
        return None

    candidate = baselines_root / version_or_path / f"{profile_id}.json"
    return candidate if candidate.is_file() else None


def render_release_notes(
    version: str,
    baselines_root: Path = BASELINES_DIR,
) -> str:
    """Render a GitHub Release Notes Markdown section for all baselines in `version`."""
    ver_dir = baselines_root / version
    if not ver_dir.is_dir():
        raise FileNotFoundError(f"No baseline directory found for version {version}")

    json_files = sorted(ver_dir.glob("*.json"))
    if not json_files:
        raise FileNotFoundError(f"No baseline JSON files found for version {version}")

    prev_version = find_previous_version(version, baselines_root=baselines_root)
    lines: list[str] = [f"## Performance & Memory Baseline ({version})", ""]

    for jf in json_files:
        doc = json.loads(jf.read_text(encoding="utf-8"))
        hw = doc.get("hardware", {})
        metrics = doc.get("metrics", {})
        profile_id = hw.get("profile_id", jf.stem)

        prev_doc = None
        if prev_version:
            prev_path = baselines_root / prev_version / f"{profile_id}.json"
            if prev_path.is_file():
                prev_doc = json.loads(prev_path.read_text(encoding="utf-8"))

        lines.append(f"### `{profile_id}`")
        lines.append(
            f"- Hardware: `{hw.get('os', 'unknown')}/{hw.get('arch', 'unknown')}`, "
            f"{hw.get('cpu_model', 'unknown')} ({hw.get('cpu_cores', 0)} cores), "
            f"{hw.get('ram_gb', 0)} GB RAM, GPU `{hw.get('gpu_model', 'none')}` "
            f"(`{hw.get('graphics_backend', 'cpu')}`)"
        )
        lines.append(
            f"- Build: `{hw.get('version', version)}` (`{hw.get('git_sha', 'unknown')}`) "
            f"recorded `{hw.get('timestamp_utc', 'unknown')}`"
        )
        lines.append("")

        if prev_doc is not None:
            comp = compare_baselines(prev_doc, doc)
            lines.append(f"| Metric | {prev_version} | {version} | Delta % | Status |")
            lines.append("| --- | ---: | ---: | ---: | :---: |")
            for row in comp["rows"]:
                sign = "+" if row["delta_pct"] > 0 else ""
                lines.append(
                    f"| {row['label']} | {_fmt_val(row['baseline'], row['unit'])} | "
                    f"{_fmt_val(row['current'], row['unit'])} | {sign}{row['delta_pct']:.1f}% | {row['status']} |"
                )
        else:
            lines.append("| Metric | p50 / Value | p95 | Allocs (Steady) |")
            lines.append("| --- | ---: | ---: | ---: |")
            for key, label, field, unit, _ in METRIC_SPECS:
                val = extract_metric_value(metrics, key, field)
                if val is None:
                    continue
                entry = metrics.get(key)
                if isinstance(entry, dict):
                    p95_val = _as_finite_float(entry.get("p95"))
                    p95_str = _fmt_val(p95_val, unit) if p95_val is not None else "-"
                    allocs_str = str(entry.get("alloc_count", "-"))
                else:
                    p95_str = "-"
                    allocs_str = "-"
                lines.append(f"| {label} | {_fmt_val(val, unit)} | {p95_str} | {allocs_str} |")

        # Highlight ASTC 6x6 native VRAM savings explicitly.
        astc6 = metrics.get("utex_astc6x6_encode_256_ms")
        if isinstance(astc6, dict) and astc6.get("vram_bytes_1024") and astc6.get("rgba8_vram_bytes_1024"):
            vram = int(astc6["vram_bytes_1024"])
            rgba = int(astc6["rgba8_vram_bytes_1024"])
            ratio = rgba / max(vram, 1)
            lines.append("")
            lines.append(
                f"Native ASTC 6x6 1024x1024 GPU footprint: `{vram:,} B` vs `{rgba:,} B` RGBA8 "
                f"(`{ratio:.2f}x` smaller, native upload `{astc6.get('native_block_upload')}`)."
            )
        lines.append("")

    md = "\n".join(lines).rstrip() + "\n"
    assert_privacy_clean(md)
    return md


def build_report_document(
    hardware: dict[str, Any],
    tier1: dict[str, Any],
    metrics: dict[str, Any],
) -> dict[str, Any]:
    doc = {
        "schema_version": SCHEMA_VERSION,
        "hardware": hardware,
        "tier1_gates": tier1,
        "metrics": metrics,
    }
    assert_privacy_clean(json.dumps(doc, indent=2))
    return doc


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Run Unbound Tier 1 + Tier 2 performance & memory regression suite."
    )
    parser.add_argument("--mode", choices=("ci", "local"), default="local")
    parser.add_argument("--runs", type=int, default=None, help="Measured Tier 2 runs (default: 5 local, 3 ci)")
    parser.add_argument("--profile-id", default=None, help="Override anonymized hardware profile_id")
    parser.add_argument("--record-baseline", metavar="VERSION", default=None,
                        help="Write anonymized baseline JSON to benchmarks/baselines/<VERSION>/<profile_id>.json")
    source = parser.add_mutually_exclusive_group()
    source.add_argument("--compare-baseline", metavar="VERSION_OR_PATH", default=None,
                        help="Compare against baseline version (e.g. v6.0.7, latest) or JSON path")
    source.add_argument("--compare-checkout", type=Path, metavar="DIR",
                        help="Measure the base Git checkout and current revision on the same host. "
                             "Requires a distinct base commit. Repeat p95-only failures once.")
    baseline_policy = parser.add_mutually_exclusive_group()
    baseline_policy.add_argument(
        "--require-baseline",
        action="store_true",
        help="Fail with non-zero exit code if --compare-baseline cannot resolve a baseline.",
    )
    baseline_policy.add_argument(
        "--allow-missing-baseline",
        action="store_true",
        help=(
            "Allow exit code 0 when --compare-baseline latest finds no baseline for this profile "
            "(still records comparison.status='missing_baseline' and warns; never bypasses "
            "incomplete_metrics, explicit missing baselines, or Tier 1 failures)."
        ),
    )
    parser.add_argument("--fail-on-timing-regression", type=float, default=None, metavar="PCT",
                        help="Fail above +PCT%% for p50 and p95 (at least 20 samples each side for p95). "
                             "Smaller regressions above +15%% warn.")
    parser.add_argument("--render-release-notes", metavar="VERSION", default=None,
                        help="Render Markdown Performance & Memory Baseline release notes for VERSION")
    parser.add_argument("--markdown-out", type=Path, default=None, help="Write Markdown report to file")
    parser.add_argument("--json-out", type=Path, default=None, help="Write JSON report to file")
    parser.add_argument("--skip-tier1", action="store_true", help="Skip Tier 1 unit/allocation gates")
    parser.add_argument("--skip-managed", action="store_true", help="Skip managed C# Tier 1 tests")
    parser.add_argument("--direct-cargo", action="store_true",
                        help="Invoke cargo directly instead of tools/build.py (auto-enabled on CI)")
    args = parser.parse_args(argv)
    if not (args.compare_baseline or args.compare_checkout) and (
        args.require_baseline or args.fail_on_timing_regression is not None
    ):
        parser.error("A comparison gate requires --compare-baseline or --compare-checkout")
    return args


def main(argv: list[str] | None = None) -> int:
    args = parse_args(argv)

    if args.render_release_notes:
        md = render_release_notes(args.render_release_notes)
        if args.markdown_out:
            args.markdown_out.parent.mkdir(parents=True, exist_ok=True)
            args.markdown_out.write_text(md, encoding="utf-8")
        else:
            sys.stdout.write(md)
        return 0

    use_direct_cargo = args.direct_cargo or args.mode == "ci" or os.environ.get("GITHUB_ACTIONS", "").lower() == "true"
    runs = args.runs if args.runs is not None else (3 if args.mode == "ci" else 5)
    if runs < 1:
        raise ValueError("--runs must be >= 1")

    head_target = (ROOT / _resolve_build_target_dir(use_direct_cargo)).resolve()
    if args.compare_checkout:
        base = args.compare_checkout.resolve()
        base_target = (base / "target").resolve()
        # A shared target lets the second build replace the first executable.
        if head_target == base_target:
            raise ValueError("Base and current checkouts require separate Cargo targets")

    version = args.record_baseline or detect_workspace_version()
    hardware = build_hardware_passport(
        mode=args.mode,
        version=version,
        profile_override=args.profile_id,
    )

    tier1: dict[str, Any] = {}
    if not args.skip_tier1:
        tier1 = run_tier1_gates(use_direct_cargo=use_direct_cargo, skip_managed=args.skip_managed)

    exit_code = 0
    for gate_name, gate_info in tier1.items():
        if not gate_info.get("passed"):
            print(f"[FAIL] Tier 1 gate failed: {gate_name}", file=sys.stderr)
            exit_code = 1

    # Finish both builds before sampling. The same harness, hardware and run count
    # apply to both revisions. Only the current revision needs Tier 1 gates.
    def measure(hw: dict, binary: Path, root: Path = ROOT) -> dict:
        print(f"[tier2] measuring {hw['git_sha']}", file=sys.stderr)
        metrics = run_tier2_benchmarks(args.mode, runs, binary, root=root)
        return build_report_document(hw, tier1 if root == ROOT else {}, metrics)

    head_bin = build_tier2_benchmark(use_direct_cargo, head_target)
    baseline_doc = None
    if args.compare_checkout:
        base_sha = detect_git_sha(base) if (base / ".git").exists() else "unknown"
        if base_sha == "unknown" or base_sha == hardware["git_sha"] or hardware["git_sha"] == "unknown":
            print("[FAIL] A distinct Git checkout is required for the Tier 2 baseline.", file=sys.stderr)
        else:
            base_bin = build_tier2_benchmark(use_direct_cargo, base_target, root=base)
            base_hw = {**hardware, "git_sha": base_sha, "version": detect_workspace_version(base)}
            baseline_doc = measure(base_hw, base_bin, base)
    report = measure(hardware, head_bin)

    comparison = None
    if baseline_doc is not None:
        comparison = compare_baselines(
            baseline_doc, report, args.fail_on_timing_regression, requested_baseline="base checkout"
        )
        # A scheduling interruption can dominate a short p95. Confirm the same
        # metrics with a fresh pair in reverse order. Never retry away other failures.
        failures = {
            r["key"] for r in comparison["rows"] if r["field"] == "p95" and r["status"] == "FAIL"
        }
        if (
            exit_code == 0
            and failures
            and len(failures) == len(comparison["timing_failures"])
            and comparison["status"] == COMPARISON_STATUS_COMPARED
            and not comparison["deterministic_failures"]
        ):
            print("[WARN] Repeating both measurements to confirm p95 regressions.", file=sys.stderr)
            first = comparison
            report = measure(hardware, head_bin)
            baseline_doc = measure(base_hw, base_bin, base)
            comparison = compare_baselines(
                baseline_doc, report, args.fail_on_timing_regression,
                requested_baseline="base checkout", confirm_p95=failures,
            )
            comparison["first_attempt"] = first

    if args.record_baseline:
        missing_for_record = find_missing_required_metrics(report["metrics"])
        if exit_code != 0:
            print(
                "[FAIL] Refusing to record baseline because Tier 1 gates failed.",
                file=sys.stderr,
            )
        elif missing_for_record:
            print(
                "[FAIL] Refusing to record baseline because required metrics are missing: "
                + ", ".join(missing_for_record),
                file=sys.stderr,
            )
            exit_code = 1
        else:
            out_path = BASELINES_DIR / args.record_baseline / f"{hardware['profile_id']}.json"
            out_path.parent.mkdir(parents=True, exist_ok=True)
            payload = json.dumps(report, indent=2) + "\n"
            assert_privacy_clean(payload)
            out_path.write_text(payload, encoding="utf-8")
            print(f"Recorded anonymized baseline: {out_path.relative_to(ROOT)}", file=sys.stderr)

    markdown_text = ""
    if args.compare_baseline or args.compare_checkout:
        requested = args.compare_baseline or "base checkout"
        if args.compare_baseline:
            base_path = resolve_baseline_path(
                args.compare_baseline,
                hardware["profile_id"],
                baselines_root=BASELINES_DIR,
            )
            if base_path is not None:
                baseline_doc = json.loads(base_path.read_text(encoding="utf-8"))
        if comparison is None:
            comparison = compare_baselines(
                baseline_doc,
                report,
                fail_on_timing_regression_pct=args.fail_on_timing_regression,
                requested_baseline=requested,
            )
        report["comparison"] = comparison
        if baseline_doc is None:
            safe_requested = comparison["requested_baseline"]
            strict_missing = (
                args.require_baseline
                or args.compare_baseline != "latest"
                or (
                    (args.fail_on_timing_regression is not None or args.mode == "ci")
                    and not args.allow_missing_baseline
                )
            )
            if comparison["status"] == COMPARISON_STATUS_INCOMPLETE_METRICS:
                exit_code = 1
                print(
                    f"[FAIL] Performance comparison failed (status={comparison['status']}): "
                    f"{comparison['reason']}",
                    file=sys.stderr,
                )
                note = (
                    f"Comparison status: `{comparison['status']}` (FAIL). "
                    f"Missing current metrics: "
                    + ", ".join(f"`{k}`" for k in comparison["missing_current_metrics"])
                    + "."
                )
            elif strict_missing:
                exit_code = 1
                print(
                    f"[FAIL] Baseline not found for {safe_requested!r} "
                    f"(profile {hardware['profile_id']!r}); status={comparison['status']}.",
                    file=sys.stderr,
                )
                note = (
                    f"Comparison status: `{comparison['status']}` (FAIL — timing regression gate "
                    f"could not be enforced; no baseline found for `{safe_requested}` / "
                    f"`{hardware['profile_id']}`)."
                )
            else:
                warn_msg = (
                    f"Performance comparison status={comparison['status']}: timing regression gate "
                    f"NOT enforced (no baseline found for {safe_requested!r} / "
                    f"{hardware['profile_id']!r})."
                )
                print(f"[WARN] {warn_msg}", file=sys.stderr)
                if os.environ.get("GITHUB_ACTIONS", "").lower() == "true":
                    print(f"::warning::{warn_msg}")
                note = (
                    f"> [!WARNING]\n"
                    f"> Comparison status: `{comparison['status']}` — timing regression gate "
                    f"**NOT enforced** (no baseline found for `{safe_requested}` / "
                    f"`{hardware['profile_id']}` yet; displaying current measurements)."
                )
            markdown_text = render_standalone_markdown(
                hardware["profile_id"],
                report["metrics"],
                tier1=tier1,
                note=note,
            )
            sys.stdout.write(markdown_text)
        else:
            markdown_text = render_comparison_markdown(comparison, tier1=tier1)
            sys.stdout.write(markdown_text)
            if not comparison["passed"]:
                print(
                    f"[FAIL] Performance comparison failed (status={comparison['status']}).",
                    file=sys.stderr,
                )
                exit_code = 1
    else:
        note = None
        if args.mode == "ci":
            report["comparison"] = {
                "status": COMPARISON_STATUS_NOT_REQUESTED,
                "passed": False,
                "baseline_found": False,
            }
            note = f"Comparison status: `{COMPARISON_STATUS_NOT_REQUESTED}` — timing gate disabled."
        markdown_text = render_standalone_markdown(
            hardware["profile_id"],
            report["metrics"],
            tier1=tier1,
            note=note,
        )
        sys.stdout.write(markdown_text)

    if args.markdown_out:
        assert_privacy_clean(markdown_text)
        args.markdown_out.parent.mkdir(parents=True, exist_ok=True)
        args.markdown_out.write_text(markdown_text, encoding="utf-8")

    if args.json_out:
        json_text = json.dumps(report, indent=2) + "\n"
        assert_privacy_clean(json_text)
        args.json_out.parent.mkdir(parents=True, exist_ok=True)
        args.json_out.write_text(json_text, encoding="utf-8")

    return exit_code


if __name__ == "__main__":
    sys.exit(main())
