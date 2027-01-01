#!/usr/bin/env python3
"""Unit tests for tools/perf/run_perf_suite.py (schema, comparison, release notes, privacy)."""

from __future__ import annotations

import getpass
import json
import os
import shlex
import socket
import subprocess
import sys
import tempfile
import unittest
from copy import deepcopy
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))
import run_perf_suite as perf  # noqa: E402


def _sample_metrics(scale: float = 1.0, alloc_count: int = 0, native_astc: bool = True) -> dict:
    return {
        "schema_version": 1,
        "draw_batch_parse_1k_us": {
            "p50": round(30.0 * scale, 3),
            "p95": round(36.0 * scale, 3),
            "alloc_count": alloc_count,
            "alloc_bytes": alloc_count * 64,
        },
        "draw_batch_parse_5k_us": {
            "p50": round(150.0 * scale, 3),
            "p95": round(170.0 * scale, 3),
            "alloc_count": alloc_count,
            "alloc_bytes": alloc_count * 64,
        },
        "draw_prep_and_sort_1k_us": {
            "p50": round(80.0 * scale, 3),
            "p95": round(95.0 * scale, 3),
            "alloc_count": 0,
            "alloc_bytes": 0,
        },
        "draw_prep_and_sort_5k_us": {
            "p50": round(420.0 * scale, 3),
            "p95": round(480.0 * scale, 3),
            "alloc_count": 0,
            "alloc_bytes": 0,
        },
        "transform_hierarchy_1k_us": {
            "p50": round(12.0 * scale, 3),
            "p95": round(15.0 * scale, 3),
            "alloc_count": 0,
            "alloc_bytes": 0,
        },
        "transform_hierarchy_4k_us": {
            "p50": round(48.0 * scale, 3),
            "p95": round(55.0 * scale, 3),
            "alloc_count": 0,
            "alloc_bytes": 0,
        },
        "culling_frustum_4k_us": {
            "p50": round(40.0 * scale, 3),
            "p95": round(46.0 * scale, 3),
            "alloc_count": 0,
            "alloc_bytes": 0,
        },
        "utex_astc6x6_encode_256_ms": {
            "p50": round(18.5 * scale, 3),
            "p95": round(21.0 * scale, 3),
            "alloc_count": 12,
            "alloc_bytes": 32768,
            "compressed_bytes": 29628,
            "vram_bytes_1024": 467856 if native_astc else 4194304,
            "rgba8_vram_bytes_1024": 4194304,
            "native_block_upload": native_astc,
        },
        "utex_etc2_encode_256_ms": {
            "p50": round(12.0 * scale, 3),
            "p95": round(14.0 * scale, 3),
            "alloc_count": 10,
            "alloc_bytes": 65536,
            "compressed_bytes": 65580,
            "vram_bytes_1024": 1048576,
            "rgba8_vram_bytes_1024": 4194304,
            "native_block_upload": True,
        },
        "udoc_pack_and_read_1k_ms": {
            "p50": round(5.5 * scale, 3),
            "p95": round(6.2 * scale, 3),
            "alloc_count": 300,
            "alloc_bytes": 2500000,
            "compressed_bytes": 120000,
            "uncompressed_bytes": 1536000,
            "peak_live_bytes": 1800000,
        },
        "shader_parse_and_lower_ms": {
            "p50": round(9.2 * scale, 3),
            "p95": round(10.8 * scale, 3),
            "alloc_count": 800,
            "alloc_bytes": 512000,
            "wgsl_bytes": 4200,
        },
        "peak_rss_mb": round(64.5 * scale, 3),
    }


def _sample_doc(version: str, profile_id: str, scale: float = 1.0, **kwargs) -> dict:
    return {
        "schema_version": 1,
        "hardware": {
            "profile_id": profile_id,
            "os": "linux",
            "arch": "x86_64",
            "cpu_model": "Generic x86_64 CPU",
            "cpu_cores": 8,
            "ram_gb": 32,
            "gpu_model": "NVIDIA GeForce RTX 4060",
            "graphics_backend": "vulkan",
            "git_sha": "70f54971c9d9",
            "version": version,
            "timestamp_utc": "2026-12-28T00:00:00Z",
        },
        "tier1_gates": {
            "rust_perf_gates": {"passed": True, "exit_code": 0},
            "managed_alloc_gates": {"passed": True, "exit_code": 0},
        },
        "metrics": _sample_metrics(scale=scale, **kwargs),
    }


class PrivacySanitizerTests(unittest.TestCase):
    def test_accepts_anonymized_baseline_json(self):
        doc = _sample_doc("v6.0.7", "linux-x86_64-rtx4060")
        perf.assert_privacy_clean(json.dumps(doc, indent=2))

    def test_rejects_hostname(self):
        host = socket.gethostname()
        if len(host.strip()) >= 3:
            with self.assertRaises(perf.PrivacyViolationError):
                perf.assert_privacy_clean(f"host={host}")

    def test_rejects_username(self):
        user = getpass.getuser()
        if len(user.strip()) >= 3:
            with self.assertRaises(perf.PrivacyViolationError):
                perf.assert_privacy_clean(f"author: {user}")

    def test_rejects_home_env_and_path_patterns(self):
        home = os.environ.get("HOME") or str(Path.home())
        if len(home) >= 3:
            with self.assertRaises(perf.PrivacyViolationError):
                perf.assert_privacy_clean(f"path: {home}/project")

        for leaked in (
            "file=/home/alice/work/unbound",
            "file=/Users/bob/Desktop/report.md",
            "file=/users/bob/desktop/report.md",
            r"C:\Users\charlie\AppData\Local\unbound",
            json.dumps({"path": r"C:\Users\charlie\AppData\Local\unbound"}),
            "dir=/mnt/data/private-worktree",
        ):
            with self.assertRaises(perf.PrivacyViolationError, msg=f"should reject {leaked}"):
                perf.assert_privacy_clean(leaked)

        # JSON-escaped backslash variants of extra/env forbidden paths must also be caught.
        win_dir = r"D:\SecretWorkspace\build"
        with self.assertRaises(perf.PrivacyViolationError):
            perf.assert_privacy_clean(json.dumps({"dir": win_dir}), extra_forbidden=[win_dir])

    def test_gpu_slugify_produces_clean_profile_ids(self):
        self.assertEqual(perf.slugify_gpu("NVIDIA GeForce RTX 4060"), "rtx4060")
        self.assertEqual(perf.slugify_gpu("NVIDIA GeForce RTX 4060 Laptop GPU"), "rtx4060-laptop")
        self.assertEqual(perf.slugify_gpu("Apple M2 Pro"), "apple-m2-pro")
        self.assertEqual(perf.slugify_gpu("none"), "cpu")
        self.assertEqual(
            perf.make_profile_id("linux", "x86_64", "NVIDIA GeForce RTX 4060", mode="local"),
            "linux-x86_64-rtx4060",
        )
        with mock.patch.dict(os.environ, {"GITHUB_ACTIONS": "true", "CI": "true"}):
            self.assertEqual(
                perf.make_profile_id("linux", "x86_64", "NVIDIA GeForce RTX 4060", mode="local"),
                "linux-x86_64-rtx4060",
            )
            self.assertEqual(
                perf.make_profile_id("macos", "arm64", "Apple M2 Pro", mode="local"),
                "macos-arm64-apple-m2-pro",
            )
        self.assertEqual(
            perf.make_profile_id("linux", "x86_64", "NVIDIA GeForce RTX 4060", mode="ci"),
            "ci-linux-x86_64",
        )


class AggregationAndComparisonTests(unittest.TestCase):
    def test_release_p95_only(self):
        path = perf.BASELINES_DIR / "v6.0.7" / "linux-x86_64-rtx4060.json"
        base = json.loads(path.read_text(encoding="utf-8"))
        curr = deepcopy(base)
        for metric in curr["metrics"].values():
            if isinstance(metric, dict) and "p95" in metric:
                metric["p95"] *= 10
        comp = perf.compare_baselines(base, curr, fail_on_timing_regression_pct=100)
        self.assertFalse(comp["passed"])
        self.assertEqual(len(comp["timing_failures"]), 7)  # v1 sampled 7 frame metrics 25 times.
        self.assertTrue(all("p95" in msg for msg in comp["timing_failures"]))
        self.assertEqual(len(comp["p95_skipped"]), 4)  # v1 heavy metrics had only 7 samples.
        self.assertEqual(comp["deterministic_failures"], [])
        self.assertIn("Draw batch parse (1k) p95", perf.render_comparison_markdown(comp))

    def test_p95_threshold(self):
        base = _sample_doc("v6.0.7", "ci-linux-x86_64")
        key = "shader_parse_and_lower_ms"
        base["metrics"][key]["sample_count"] = 20
        for factor, status in ((1.05, "OK"), (1.2, "WARN"), (2, "WARN"), (10, "FAIL")):
            with self.subTest(factor=factor):
                curr = deepcopy(base)
                curr["metrics"][key]["p95"] *= factor
                comp = perf.compare_baselines(base, curr, fail_on_timing_regression_pct=100)
                rows = {r["field"]: r["status"] for r in comp["rows"] if r["key"] == key}
                self.assertEqual(rows, {"p50": "OK", "p95": status})
                self.assertEqual(comp["passed"], status != "FAIL")

    def test_short_p95(self):
        key = "draw_batch_parse_1k_us"
        for counts in ((19, 25), (25, 19)):
            with self.subTest(counts=counts):
                base = _sample_doc("v6.0.7", "linux-x86_64-rtx4060")
                curr = deepcopy(base)
                base["metrics"][key]["sample_count"], curr["metrics"][key]["sample_count"] = counts
                curr["metrics"][key]["p95"] *= 10
                comp = perf.compare_baselines(base, curr, fail_on_timing_regression_pct=100)
                self.assertTrue(comp["passed"])
                self.assertTrue(any(key in msg for msg in comp["p95_skipped"]))
                self.assertIn("p95 skipped", perf.render_comparison_markdown(comp))
                curr["metrics"][key]["p50"] *= 10
                curr["metrics"][key]["alloc_count"] = 1
                comp = perf.compare_baselines(base, curr, fail_on_timing_regression_pct=100)
                self.assertEqual(len(comp["timing_failures"]), 1)
                self.assertIn("p50", comp["timing_failures"][0])
                self.assertEqual(len(comp["deterministic_failures"]), 1)

    def test_invalid_tail(self):
        base = _sample_doc("v6.0.7", "ci-linux-x86_64")
        base["metrics"]["schema_version"] = 2
        for metric in base["metrics"].values():
            if isinstance(metric, dict):
                metric["sample_count"] = 25
        key = "transform_hierarchy_4k_us"
        for field in ("p95", "sample_count"):
            for value in (None, float("nan"), True, -1):
                with self.subTest(field=field, value=value):
                    curr = deepcopy(base)
                    curr["metrics"][key][field] = value
                    comp = perf.compare_baselines(base, curr, fail_on_timing_regression_pct=100)
                    self.assertFalse(comp["passed"])
                    self.assertEqual(comp["status"], "incomplete_metrics")
                    self.assertEqual(comp["missing_current_metrics"], [f"{key}.{field}"])

    def test_aggregate_uses_median_for_timings_and_max_for_allocs(self):
        runs = [
            _sample_metrics(scale=1.0, alloc_count=0),
            _sample_metrics(scale=2.0, alloc_count=3),
            _sample_metrics(scale=1.1, alloc_count=0),
        ]
        for run, count in zip(runs, (25, 19, 25)):
            run["draw_batch_parse_1k_us"]["sample_count"] = count
        agg = perf.aggregate_bench_runs(runs)
        self.assertAlmostEqual(agg["draw_batch_parse_1k_us"]["p50"], 33.0, places=2)
        self.assertEqual(agg["draw_batch_parse_1k_us"]["sample_count"], 19)
        self.assertEqual(agg["draw_batch_parse_1k_us"]["alloc_count"], 3)
        self.assertTrue(agg["utex_astc6x6_encode_256_ms"]["native_block_upload"])

    def test_compare_passing_within_threshold(self):
        base = _sample_doc("v6.0.7", "linux-x86_64-rtx4060", scale=1.0)
        curr = _sample_doc("v6.0.7", "linux-x86_64-rtx4060", scale=1.05)
        comp = perf.compare_baselines(base, curr, fail_on_timing_regression_pct=20.0)
        self.assertTrue(comp["passed"])
        self.assertEqual(comp["status"], "compared")
        self.assertEqual(comp["missing_baseline_metrics"], [])
        self.assertEqual(comp["missing_current_metrics"], [])
        self.assertEqual(comp["deterministic_failures"], [])
        self.assertEqual(comp["timing_failures"], [])
        md = perf.render_comparison_markdown(comp, tier1=curr["tier1_gates"])
        self.assertIn("| Metric | Baseline | Current | Delta % | Status |", md)
        self.assertIn("Draw batch parse (1k)", md)

    def test_compare_fails_with_incomplete_metrics_on_empty_partial_or_invalid_docs(self):
        full_base = _sample_doc("v6.0.7", "ci-linux-x86_64", scale=1.0)
        empty_curr = _sample_doc("v6.0.7", "ci-linux-x86_64", scale=1.0)
        empty_curr["metrics"] = {}

        # Empty current metrics must never silently pass.
        comp_empty_curr = perf.compare_baselines(
            full_base, empty_curr, fail_on_timing_regression_pct=100.0
        )
        self.assertFalse(comp_empty_curr["passed"])
        self.assertEqual(comp_empty_curr["status"], "incomplete_metrics")
        self.assertEqual(comp_empty_curr["rows"], [])
        self.assertEqual(comp_empty_curr["missing_baseline_metrics"], [])
        self.assertEqual(
            len(comp_empty_curr["missing_current_metrics"]),
            len(perf.METRIC_SPECS),
        )

        # Both empty must fail as incomplete_metrics.
        empty_base = _sample_doc("v6.0.7", "ci-linux-x86_64", scale=1.0)
        empty_base["metrics"] = {}
        comp_both_empty = perf.compare_baselines(
            empty_base, empty_curr, fail_on_timing_regression_pct=100.0
        )
        self.assertFalse(comp_both_empty["passed"])
        self.assertEqual(comp_both_empty["status"], "incomplete_metrics")
        self.assertEqual(
            len(comp_both_empty["missing_baseline_metrics"]),
            len(perf.METRIC_SPECS),
        )
        self.assertEqual(
            len(comp_both_empty["missing_current_metrics"]),
            len(perf.METRIC_SPECS),
        )

        # Missing a single required metric fails while still reporting present regressions.
        partial_curr = _sample_doc("v6.0.7", "ci-linux-x86_64", scale=1.5)
        del partial_curr["metrics"]["peak_rss_mb"]
        comp_partial = perf.compare_baselines(
            full_base, partial_curr, fail_on_timing_regression_pct=20.0
        )
        self.assertFalse(comp_partial["passed"])
        self.assertEqual(comp_partial["status"], "incomplete_metrics")
        self.assertEqual(comp_partial["missing_current_metrics"], ["peak_rss_mb"])
        self.assertEqual(comp_partial["missing_baseline_metrics"], [])
        self.assertTrue(len(comp_partial["timing_failures"]) > 0)
        md = perf.render_comparison_markdown(comp_partial)
        self.assertIn("incomplete_metrics", md)
        self.assertIn("peak_rss_mb", md)

        # Booleans and NaN/Inf must not be accepted as valid numeric metrics.
        bad_curr = _sample_doc("v6.0.7", "ci-linux-x86_64", scale=1.0)
        bad_curr["metrics"]["peak_rss_mb"] = True
        bad_curr["metrics"]["draw_batch_parse_1k_us"]["p50"] = float("nan")
        comp_bad = perf.compare_baselines(
            full_base, bad_curr, fail_on_timing_regression_pct=100.0
        )
        self.assertFalse(comp_bad["passed"])
        self.assertEqual(comp_bad["status"], "incomplete_metrics")
        self.assertIn("peak_rss_mb", comp_bad["missing_current_metrics"])
        self.assertIn("draw_batch_parse_1k_us", comp_bad["missing_current_metrics"])

    def test_compare_missing_baseline_distinguishes_missing_baseline_vs_incomplete_metrics(self):
        full_curr = _sample_doc("v6.0.7", "ci-linux-x86_64", scale=1.0)
        comp_missing = perf.compare_baselines(None, full_curr, fail_on_timing_regression_pct=100.0)
        self.assertFalse(comp_missing["passed"])
        self.assertEqual(comp_missing["status"], "missing_baseline")
        self.assertFalse(comp_missing["baseline_found"])
        self.assertEqual(comp_missing["rows"], [])
        self.assertEqual(comp_missing["missing_current_metrics"], [])

        empty_curr = _sample_doc("v6.0.7", "ci-linux-x86_64", scale=1.0)
        empty_curr["metrics"] = {}
        comp_missing_and_empty = perf.compare_baselines(
            None, empty_curr, fail_on_timing_regression_pct=100.0
        )
        self.assertFalse(comp_missing_and_empty["passed"])
        self.assertEqual(comp_missing_and_empty["status"], "incomplete_metrics")
        self.assertFalse(comp_missing_and_empty["baseline_found"])
        self.assertEqual(
            len(comp_missing_and_empty["missing_current_metrics"]),
            len(perf.METRIC_SPECS),
        )

    def test_compare_fails_on_timing_regression_past_threshold(self):
        base = _sample_doc("v6.0.7", "linux-x86_64-rtx4060", scale=1.0)
        curr = _sample_doc("v6.0.7", "linux-x86_64-rtx4060", scale=1.35)
        comp = perf.compare_baselines(base, curr, fail_on_timing_regression_pct=20.0)
        self.assertFalse(comp["passed"])
        self.assertTrue(len(comp["timing_failures"]) > 0)
        self.assertTrue(any(r["status"] == "FAIL" for r in comp["rows"]))

    def test_compare_fails_on_deterministic_alloc_and_vram_regressions(self):
        base = _sample_doc("v6.0.7", "linux-x86_64-rtx4060", scale=1.0, alloc_count=0, native_astc=True)
        curr = _sample_doc("v6.0.7", "linux-x86_64-rtx4060", scale=1.0, alloc_count=2, native_astc=False)
        comp = perf.compare_baselines(base, curr, fail_on_timing_regression_pct=100.0)
        self.assertFalse(comp["passed"])
        self.assertTrue(any("alloc_count" in f for f in comp["deterministic_failures"]))
        self.assertTrue(any("native_block_upload" in f for f in comp["deterministic_failures"]))
        self.assertTrue(any("vram_bytes_1024" in f for f in comp["deterministic_failures"]))


class ReleaseNotesRenderingTests(unittest.TestCase):
    def test_render_release_notes_standalone_and_with_previous_version(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            v606 = root / "v6.0.6"
            v607 = root / "v6.0.7"
            v606.mkdir()
            v607.mkdir()

            (v606 / "linux-x86_64-rtx4060.json").write_text(
                json.dumps(_sample_doc("v6.0.6", "linux-x86_64-rtx4060", scale=1.1)),
                encoding="utf-8",
            )
            (v607 / "linux-x86_64-rtx4060.json").write_text(
                json.dumps(_sample_doc("v6.0.7", "linux-x86_64-rtx4060", scale=1.0)),
                encoding="utf-8",
            )

            # Standalone (first version: no previous tag)
            md_first = perf.render_release_notes("v6.0.6", baselines_root=root)
            self.assertIn("## Performance & Memory Baseline (v6.0.6)", md_first)
            self.assertIn("Native ASTC 6x6 1024x1024 GPU footprint", md_first)
            self.assertIn("8.96x", md_first)

            # Delta against previous version
            md_next = perf.render_release_notes("v6.0.7", baselines_root=root)
            self.assertIn("## Performance & Memory Baseline (v6.0.7)", md_next)
            self.assertIn("| Metric | v6.0.6 | v6.0.7 | Delta % | Status |", md_next)
            self.assertIn("IMPROVED", md_next)

            # Latest resolution picks v6.0.7
            latest = perf.resolve_baseline_path("latest", "linux-x86_64-rtx4060", baselines_root=root)
            self.assertEqual(latest, v607 / "linux-x86_64-rtx4060.json")

            # Standalone summary renders all metrics cleanly when no CI baseline exists yet
            standalone = perf.render_standalone_markdown(
                "ci-linux-x86_64",
                _sample_metrics(),
                tier1={"rust_perf_gates": {"passed": True}},
                note="No matching baseline found yet.",
            )
            self.assertIn("Tier 1 gates: `rust_perf_gates`: PASS", standalone)
            self.assertIn("Draw batch parse (1k)", standalone)
            self.assertIn("Peak RSS", standalone)

    def test_record_baseline_refused_when_tier1_fails(self):
        with tempfile.TemporaryDirectory() as tmp:
            baselines_root = Path(tmp)
            existing_dir = baselines_root / "v9.9.9"
            existing_dir.mkdir(parents=True)
            existing_file = existing_dir / "linux-x86_64-rtx4060.json"
            sentinel = '{"sentinel": true}\n'
            existing_file.write_text(sentinel, encoding="utf-8")

            fake_hw = _sample_doc("v9.9.9", "linux-x86_64-rtx4060")["hardware"]
            with (
                mock.patch.object(perf, "BASELINES_DIR", baselines_root),
                mock.patch.object(perf, "build_hardware_passport", return_value=fake_hw),
                mock.patch.object(
                    perf,
                    "run_tier1_gates",
                    return_value={
                        "rust_perf_gates": {"passed": False, "exit_code": 1},
                        "managed_alloc_gates": {"passed": True, "exit_code": 0},
                    },
                ),
                mock.patch.object(perf, "build_tier2_benchmark"),
                mock.patch.object(perf, "run_tier2_benchmarks", return_value=_sample_metrics()),
            ):
                rc = perf.main(["--mode", "local", "--record-baseline", "v9.9.9"])

            self.assertEqual(rc, 1)
            self.assertEqual(existing_file.read_text(encoding="utf-8"), sentinel)


class MainBaselineGateTests(unittest.TestCase):
    def _run_main_mocked(
        self,
        argv: list[str],
        baselines_root: Path,
        profile_id: str = "ci-linux-x86_64",
        metrics: dict | None = None,
        tier1_passed: bool = True,
    ) -> tuple[int, dict | None, str | None]:
        fake_hw = _sample_doc("v6.0.7", profile_id)["hardware"]
        curr_metrics = _sample_metrics() if metrics is None else metrics
        with tempfile.TemporaryDirectory() as out_tmp:
            md_out = Path(out_tmp) / "perf-summary.md"
            json_out = Path(out_tmp) / "perf-summary.json"
            full_argv = [*argv, "--markdown-out", str(md_out), "--json-out", str(json_out)]
            with (
                mock.patch.object(perf, "BASELINES_DIR", baselines_root),
                mock.patch.object(perf, "build_hardware_passport", return_value=fake_hw),
                mock.patch.object(
                    perf,
                    "run_tier1_gates",
                    return_value={
                        "rust_perf_gates": {"passed": tier1_passed, "exit_code": 0 if tier1_passed else 1},
                    },
                ),
                mock.patch.object(perf, "build_tier2_benchmark"),
                mock.patch.object(perf, "run_tier2_benchmarks", return_value=curr_metrics),
            ):
                rc = perf.main(full_argv)
            json_doc = json.loads(json_out.read_text(encoding="utf-8")) if json_out.is_file() else None
            md_text = md_out.read_text(encoding="utf-8") if md_out.is_file() else None
            return rc, json_doc, md_text

    def test_ci_checkout(self):
        # Exercise the actual CI arguments, including the gate threshold and the two
        # builds. Stub only the native commands and the machine/revision identity.
        workflow = (perf.ROOT / ".github/workflows/ci.yml").read_text(encoding="utf-8")
        command = workflow.split("python3 tools/perf/run_perf_suite.py", 1)[1].split("||", 1)[0]
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            argv = shlex.split(command.replace("\\\n", " ").replace("${{ runner.temp }}", tmp))
            opts = perf.parse_args(argv)
            self.assertEqual(opts.mode, "ci")
            self.assertTrue(opts.require_baseline)
            self.assertEqual(opts.fail_on_timing_regression, 100)
            self.assertIn(f"path: {opts.compare_checkout}", workflow)
            base = root / opts.compare_checkout
            (base / ".git").mkdir(parents=True)
            argv[argv.index("--compare-checkout") + 1] = str(base)
            hw = _sample_doc("v6.0.7", "ci-linux-x86_64")["hardware"]
            head = _sample_metrics()
            head["draw_batch_parse_5k_us"]["p95"] *= 10
            seen = []

            def invoke(cmd, cwd, **kwargs):
                target = root / "head" if cwd == perf.ROOT else base / "target"
                binary = target / "release" / "examples" / "perf_bench"
                if cmd[0] == "cargo":
                    self.assertIn("--release", cmd)
                    self.assertEqual((kwargs["env"] or os.environ)["CARGO_TARGET_DIR"], str(target))
                    binary.parent.mkdir(parents=True)
                    binary.touch()
                    return subprocess.CompletedProcess(cmd, 0)
                self.assertEqual(cmd, [str(binary)])  # full samples on both sides
                seen.append(cwd)
                return subprocess.CompletedProcess(cmd, 0, json.dumps(head if cwd == perf.ROOT else _sample_metrics()))

            with (
                mock.patch.dict(os.environ, {"CARGO_TARGET_DIR": str(root / "head")}),
                mock.patch.object(perf, "build_hardware_passport", return_value=hw),
                mock.patch.object(perf, "detect_git_sha", return_value="abc123456789"),
                mock.patch.object(perf, "run_tier1_gates", return_value={}) as tier1,
                mock.patch.object(subprocess, "run", side_effect=invoke),
            ):
                self.assertEqual(perf.main(argv), 1)
            tier1.assert_called_once()
            # Warmup and three runs per side, then repeat in reverse order to confirm p95.
            self.assertEqual(seen, [base] * 4 + [perf.ROOT] * 8 + [base] * 4)
            doc = json.loads(opts.json_out.read_text(encoding="utf-8"))
            md = opts.markdown_out.read_text(encoding="utf-8")
            comp = doc["comparison"]
            self.assertEqual(comp["status"], "compared")
            self.assertFalse(comp["passed"])
            self.assertEqual(len(comp["timing_failures"]), 1)
            self.assertEqual(len(comp["first_attempt"]["timing_failures"]), 1)
            self.assertEqual(comp["baseline_profile"], "ci-linux-x86_64")
            self.assertEqual(comp["baseline_git_sha"], "abc123456789")
            self.assertIn("abc123456789", md)
            self.assertIn(hw["git_sha"], md)
            self.assertIn("Comparison status: `compared`", md)
            self.assertNotIn(tmp, md + json.dumps(doc))

    def test_p95_retry(self):
        baseline = _sample_metrics()
        for metric in baseline.values():
            if isinstance(metric, dict):
                metric["sample_count"] = 25
        spike = deepcopy(baseline)
        spike["draw_batch_parse_5k_us"]["p95"] *= 10
        other = deepcopy(baseline)
        other["transform_hierarchy_4k_us"]["p95"] *= 10
        alloc = deepcopy(spike)
        alloc["draw_batch_parse_1k_us"]["alloc_count"] = 1
        with tempfile.TemporaryDirectory() as tmp:
            (Path(tmp) / ".git").mkdir()
            out = Path(tmp) / "summary.json"
            for attempt, repeat, expected in ((spike, other, 0), (spike, alloc, 1), (alloc, None, 1)):
                samples = [baseline, attempt] + ([repeat, baseline] if repeat else [])
                with (
                    self.subTest(retry=repeat is not None, expected=expected),
                    mock.patch.object(perf, "detect_git_sha", side_effect=["123456789abc", "abc123456789"]),
                    mock.patch.object(perf, "build_tier2_benchmark"),
                    mock.patch.object(perf, "run_tier2_benchmarks", side_effect=samples) as run,
                ):
                    rc = perf.main(["--mode", "ci", "--skip-tier1", "--compare-checkout", tmp,
                                    "--fail-on-timing-regression", "100", "--json-out", str(out)])
                    self.assertEqual(rc, expected)
                    self.assertEqual(run.call_count, len(samples))
                    comp = json.loads(out.read_text(encoding="utf-8"))["comparison"]
                    self.assertEqual(bool(comp["deterministic_failures"]), bool(expected))
                    if not expected:
                        self.assertTrue(comp["passed"])
                        self.assertEqual(comp["timing_failures"], [])
                        self.assertEqual(len(comp["first_attempt"]["timing_failures"]), 1)
                        self.assertTrue(any(r["status"] == "WARN" for r in comp["rows"]))
                        self.assertIn("Draw batch parse (5k) p95", perf.render_comparison_markdown(comp))

    def test_ci_no_source(self):
        with tempfile.TemporaryDirectory() as tmp:
            rc, doc, md = self._run_main_mocked(["--mode", "ci"], Path(tmp))
            self.assertEqual(rc, 0)
            self.assertEqual(doc["comparison"]["status"], "not_requested")
            self.assertFalse(doc["comparison"]["passed"])
            self.assertIn("not_requested", md)
            with self.assertRaises(SystemExit):
                perf.parse_args(["--mode", "ci", "--require-baseline"])

    def test_missing_checkout(self):
        with tempfile.TemporaryDirectory() as tmp:
            rc, doc, md = self._run_main_mocked(
                ["--mode", "ci", "--compare-checkout", tmp, "--require-baseline"], Path(tmp)
            )
            self.assertEqual(rc, 1)
            self.assertEqual(doc["comparison"]["status"], "missing_baseline")
            self.assertIn("missing_baseline", md)
            self.assertNotIn(tmp, md + json.dumps(doc))

    def test_shared_target(self):
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            (base / ".git").mkdir()
            target = base / "target"
            target.mkdir()
            alias = base / "alias"
            alias.symlink_to(target, target_is_directory=True)
            for path in (target, alias):
                with (
                    self.subTest(path=path),
                    mock.patch.dict(os.environ, {"CARGO_TARGET_DIR": str(path)}),
                    mock.patch.object(perf, "run_tier1_gates", return_value={}) as tier1,
                    mock.patch.object(perf, "build_tier2_benchmark") as build,
                    mock.patch.object(perf, "run_tier2_benchmarks", return_value=_sample_metrics()),
                ):
                    with self.assertRaisesRegex(ValueError, "separate Cargo targets"):
                        perf.main(["--mode", "ci", "--compare-checkout", tmp])
                    tier1.assert_not_called()
                    build.assert_not_called()

    def test_ci_profile(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            folder = root / "v6.0.7"
            folder.mkdir()
            gpu = folder / "linux-x86_64-rtx4060.json"
            gpu.write_text(json.dumps(_sample_doc("v6.0.7", gpu.stem)), encoding="utf-8")
            argv = ["--mode", "ci", "--compare-baseline", "latest"]
            for policy, expected in (("--allow-missing-baseline", 0), ("--require-baseline", 1)):
                rc, doc, md = self._run_main_mocked([*argv, policy], root)
                self.assertEqual(rc, expected)
                self.assertEqual(doc["comparison"]["status"], "missing_baseline")
                self.assertFalse(doc["comparison"]["passed"])
                self.assertIn("missing_baseline", md)
            # A renamed GPU file must not masquerade as a CI baseline.
            gpu.rename(folder / "ci-linux-x86_64.json")
            rc, doc, md = self._run_main_mocked([*argv, "--allow-missing-baseline"], root)
            self.assertEqual(rc, 1)
            self.assertEqual(doc["comparison"]["status"], "profile_mismatch")
            self.assertEqual(doc["comparison"]["rows"], [])
            self.assertIn("profile_mismatch", md)

    def test_ci_missing_baseline_fails_strictly_by_default_and_writes_outputs(self):
        with tempfile.TemporaryDirectory() as tmp:
            rc, doc, md = self._run_main_mocked(
                [
                    "--mode",
                    "ci",
                    "--compare-baseline",
                    "latest",
                    "--fail-on-timing-regression",
                    "100",
                ],
                baselines_root=Path(tmp),
            )
            self.assertEqual(rc, 1)
            self.assertIsNotNone(doc)
            self.assertEqual(doc["comparison"]["status"], "missing_baseline")
            self.assertFalse(doc["comparison"]["passed"])
            self.assertFalse(doc["comparison"]["baseline_found"])
            self.assertIsNotNone(md)
            self.assertIn("missing_baseline", md)

    def test_allow_missing_baseline_warns_on_complete_metrics_but_fails_on_incomplete(self):
        with tempfile.TemporaryDirectory() as tmp:
            rc_ok, doc_ok, md_ok = self._run_main_mocked(
                [
                    "--mode",
                    "ci",
                    "--compare-baseline",
                    "latest",
                    "--fail-on-timing-regression",
                    "100",
                    "--allow-missing-baseline",
                ],
                baselines_root=Path(tmp),
            )
            self.assertEqual(rc_ok, 0)
            self.assertIsNotNone(doc_ok)
            self.assertEqual(doc_ok["comparison"]["status"], "missing_baseline")
            self.assertFalse(doc_ok["comparison"]["passed"])
            self.assertIsNotNone(md_ok)
            self.assertIn("missing_baseline", md_ok)
            self.assertIn("NOT enforced", md_ok)

            # Empty current metrics must STILL fail even with --allow-missing-baseline.
            rc_empty, doc_empty, md_empty = self._run_main_mocked(
                [
                    "--mode",
                    "ci",
                    "--compare-baseline",
                    "latest",
                    "--fail-on-timing-regression",
                    "100",
                    "--allow-missing-baseline",
                ],
                baselines_root=Path(tmp),
                metrics={},
            )
            self.assertEqual(rc_empty, 1)
            self.assertIsNotNone(doc_empty)
            self.assertEqual(doc_empty["comparison"]["status"], "incomplete_metrics")
            self.assertFalse(doc_empty["comparison"]["passed"])
            self.assertEqual(
                len(doc_empty["comparison"]["missing_current_metrics"]),
                len(perf.METRIC_SPECS),
            )
            self.assertIsNotNone(md_empty)
            self.assertIn("incomplete_metrics", md_empty)

    def test_explicit_missing_baseline_and_require_baseline_fail_and_write_outputs(self):
        with tempfile.TemporaryDirectory() as tmp:
            # Explicit version missing fails even if --allow-missing-baseline is passed.
            rc_explicit, doc_explicit, md_explicit = self._run_main_mocked(
                [
                    "--mode",
                    "local",
                    "--compare-baseline",
                    "v9.9.9",
                    "--allow-missing-baseline",
                ],
                baselines_root=Path(tmp),
            )
            self.assertEqual(rc_explicit, 1)
            self.assertIsNotNone(doc_explicit)
            self.assertEqual(doc_explicit["comparison"]["status"], "missing_baseline")
            self.assertFalse(doc_explicit["comparison"]["passed"])
            self.assertIsNotNone(md_explicit)
            self.assertIn("missing_baseline", md_explicit)

            # --require-baseline fails on local latest when no baseline exists.
            rc_req, doc_req, _ = self._run_main_mocked(
                [
                    "--mode",
                    "local",
                    "--compare-baseline",
                    "latest",
                    "--require-baseline",
                ],
                baselines_root=Path(tmp),
            )
            self.assertEqual(rc_req, 1)
            self.assertIsNotNone(doc_req)
            self.assertEqual(doc_req["comparison"]["status"], "missing_baseline")

            # Conflicting flags are rejected by argument parser.
            with self.assertRaises(SystemExit):
                perf.parse_args(
                    [
                        "--compare-baseline",
                        "latest",
                        "--require-baseline",
                        "--allow-missing-baseline",
                    ]
                )

    def test_compare_baseline_local_path_is_privacy_clean_and_writes_outputs(self):
        # Local file path containing a forbidden user-home prefix must be sanitized in JSON/Markdown
        # outputs for both existing and missing baseline files.
        with tempfile.TemporaryDirectory() as tmp:
            existing_baseline = Path(tmp) / "custom-baseline.json"
            existing_baseline.write_text(
                json.dumps(_sample_doc("v6.0.7", "ci-linux-x86_64", scale=1.0)),
                encoding="utf-8",
            )
            rc_found, doc_found, md_found = self._run_main_mocked(
                ["--mode", "local", "--compare-baseline", str(existing_baseline)],
                baselines_root=Path(tmp),
            )
            self.assertEqual(rc_found, 0)
            self.assertIsNotNone(doc_found)
            self.assertEqual(doc_found["comparison"]["status"], "compared")
            self.assertEqual(
                doc_found["comparison"]["requested_baseline"],
                "<local-file>/custom-baseline.json",
            )
            self.assertIsNotNone(md_found)

            missing_path = "/Users/alice/private/missing-baseline.json"
            rc_missing, doc_missing, md_missing = self._run_main_mocked(
                ["--mode", "local", "--compare-baseline", missing_path],
                baselines_root=Path(tmp),
            )
            self.assertEqual(rc_missing, 1)
            self.assertIsNotNone(doc_missing)
            self.assertEqual(doc_missing["comparison"]["status"], "missing_baseline")
            self.assertEqual(
                doc_missing["comparison"]["requested_baseline"],
                "<local-file>/missing-baseline.json",
            )
            self.assertEqual(doc_missing["comparison"]["missing_baseline_metrics"], [])
            self.assertIsNotNone(md_missing)
            self.assertNotIn("/Users/alice", md_missing)
            self.assertIn("<local-file>/missing-baseline.json", md_missing)


if __name__ == "__main__":
    unittest.main()
