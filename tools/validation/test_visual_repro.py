"""Exercise the detector report, case archive, and single-frame APK replay."""
import json
import os
from pathlib import Path
import sys
import tempfile
import unittest
from contextlib import nullcontext
from unittest.mock import Mock, patch

try:
    from PIL import Image
    import numpy
except ModuleNotFoundError as exc:
    if exc.name not in {"PIL", "numpy"}:
        raise
    raise unittest.SkipTest("Visual comparisons require Pillow and NumPy") from exc

sys.path.insert(0, str(Path(__file__).resolve().parent))
import visual_repro as repro


class VisualReproTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.source = self.root / "capture"
        self.report = self.source / "detector_report.json"
        self.reference = self.source / "frames/u/f0020.png"
        self.before = self.source / "frames/a/f0020.png"
        for path in (self.reference, self.before):
            path.parent.mkdir(parents=True)
            Image.new("RGB", (65, 65)).save(path)
        im = Image.new("RGB", (65, 65))
        im.putpixel((64, 64), (255, 255, 255))
        im.save(self.before)
        self.capture = {"frame": 20, "scene": "Level", "cam": "1,2,3",
                        "metrics": {"phase": "turn", "actions": 3}, "screenshot_valid": True}
        env = {"app_abi": "x86_64", "android_api_level": 35, "host_arch": "x86_64",
               "offline_mode": True, "translated": False, "gpu_renderer": "hardware"}
        region = {"category": "LOCAL_DIFF", "bbox": [60, 60, 5, 5]}
        self.data = {
            "game": "fixture", "package_id": "org.example.demo", "provider_a": "unbound",
            "capture_frames_requested": [10, 20, 40],
            "side_a": env, "side_u": dict(env, unity_version="6000.0.71f1"),
            "engine_proof": {"side_u_is_real_unity_apk": True},
            "fairness": {"valid": True}, "verdict": {"status": "FAIL"},
            "visual": {"per_frame": {"20": {"frame": 20, "visual": {
                "regions": [region], "width": 65, "height": 65, "mae": 0.06,
                "specialized_defects": {"UI_LAYOUT_SHIFT": [{"bbox": [10, 20, 4, 4]}]},
            }}}, "summary": {"persistent_regions": [dict(region, sample_frame=20)]},
                       "worst_frame": 20},
            "resource_parity": {"visual_parity": {"failing_defects": ["GLOBAL_DIVERGENCE"]}},
        }
        for side in ("a", "u"):
            self.data["runtime_" + side] = {"det_captures": {"20": self.capture},
                                            "vsync_mode": "det50_native_fps"}
            self.data["staging_" + side] = {"injection": {"driver_file": "Demo.cs"}}

    def export(self):
        self.report.write_text(json.dumps(self.data))
        return repro.export(self.report, self.root / "archive")

    def test_archive_multiple_findings_and_independent_reference(self):
        batch = self.export()
        index = json.loads((batch / "index.json").read_text())
        self.assertEqual(len(index["cases"]), 4)
        self.assertEqual(len(index["frames"]), 1)
        self.assertEqual(index["frames"]["20"]["a"]["metrics"]["phase"], "turn")
        self.assertEqual(index["frames"]["20"]["u"]["cam"], "1,2,3")
        self.assertEqual(index["drivers"]["a"], "Demo.cs")
        self.assertEqual(index["unity_version"], "6000.0.71f1")
        self.assertEqual(json.loads((batch / "detector_report.json").read_text()), self.data)
        self.assertNotEqual(batch, self.export())
        self.reference.unlink()
        results = repro.check(batch, "f0020-001", self.before)
        self.assertEqual(results["scope"], "diagnostic")
        self.assertGreater(results["candidate"]["mae"], 0)
        self.assertLess(results["candidate"]["mae"], 0.1)
        self.assertEqual(results["candidate"]["maxB16"], 255)
        self.assertEqual(results["candidate"]["roi_mae"], 255 / 25)

    def test_fixed_candidate_and_regression_outside_original_region(self):
        batch = self.export()
        fixed = repro.check(batch, "f0020-001", self.reference)
        self.assertEqual(fixed["candidate"]["maxB16"], 0)
        self.assertEqual(fixed["before"]["maxB16"], 255)
        im = Image.new("RGB", (65, 65))
        im.paste("red", (0, 0, 16, 16))
        im.save(self.before)
        new = repro.check(batch, "f0020-001", self.before)
        self.assertEqual(new["candidate"]["roi_mae"], 0)
        self.assertEqual(new["candidate"]["maxB16"], 85)
        self.assertNotEqual(new["output"], fixed["output"])
        self.assertTrue((Path(new["output"]) / "crop.png").is_file())

    def test_reject_invalid_or_missing_evidence(self):
        batch = self.export()
        Image.new("RGB", (66, 65)).save(self.before)
        with self.assertRaisesRegex(ValueError, "size"):
            repro.check(batch, "f0020-001", self.before)
        (batch / "u/f0020.png").write_bytes(b"changed")
        with self.assertRaisesRegex(ValueError, "digest"):
            repro.check(batch, "f0020-001", self.before)
        self.reference.unlink()
        with self.assertRaisesRegex(ValueError, "f0020.png"):
            self.export()

    def test_bad_region_not_silently_clipped(self):
        self.data["visual"]["per_frame"]["20"]["visual"]["regions"][0]["bbox"] = [63, 1, 5, 5]
        with self.assertRaisesRegex(ValueError, "bbox"):
            self.export()

    def test_corrupt_png_preserves_other_frames_and_detector_failure(self):
        frames = self.data["visual"]["per_frame"]
        frames["40"] = dict(frames["20"], frame=40)
        for path in (self.before, self.reference):
            path.with_name("f0040.png").write_bytes(path.read_bytes())
        png = bytearray(self.before.read_bytes())
        png[png.index(b"IDAT") + 4] ^= 1
        self.before.write_bytes(png)
        self.report.write_text(json.dumps(self.data))
        runner = self.root / "runner.py"
        runner.write_text(f"from pathlib import Path\np = Path({str(self.report)!r})\n"
                          "p.write_bytes(p.read_bytes() + b' ')\nraise SystemExit(9)\n")
        out = self.root / "archive"
        args = ["--game", "capture", "--out-dir", str(self.root)]
        self.assertEqual(repro.run_detector(runner, args, out), 9)
        index = json.loads(next(out.glob("capture-*/index.json")).read_text())
        self.assertIn("frame 20", index["errors"][0])
        self.assertEqual({case["frame"] for case in index["cases"].values()}, {40})

    def test_aggregate_edge_follows_the_failing_side(self):
        self.data["visual"] = {
            "summary": {"persistent_edge_defects": {"left": 0.1, "right": 0.5}},
            "per_frame": {
                "20": {"visual": {"width": 65, "height": 65, "mae": 60,
                                  "edge_maxB16": {"left": 99, "right": 0}}},
                "40": {"visual": {"width": 65, "height": 65, "mae": 1,
                                  "edge_maxB16": {"left": 0, "right": 66}}},
            },
        }
        self.data["resource_parity"]["visual_parity"]["failing_defects"] = ["EDGE_SAFE_AREA"]
        (number, category, source, item), = repro.findings(self.data)
        self.assertEqual((number, category, source), (40, "EDGE_SAFE_AREA", "aggregate"))
        self.assertEqual(item["bbox"], [64, 0, 1, 65])

    def test_empty_cache_setting_uses_home(self):
        with patch.dict(os.environ, XDG_CACHE_HOME="", HOME=str(self.root)), patch.object(repro, "run_detector") as run:
            repro.main(["run", "runner.py"])
            self.assertEqual(run.call_args.args[-1], self.root / ".cache/unbound/validation/visual-repro")

    def test_report_from_another_run(self):
        self.capture["screenshot_bytes"] = 123456
        with self.assertRaisesRegex(ValueError, "byte count"):
            self.export()
        del self.capture["screenshot_bytes"]
        self.data["visual"]["per_frame"]["20"]["visual"]["mae"] = 12
        with self.assertRaisesRegex(ValueError, "mae"):
            repro.check(self.export(), "f0020-001", self.reference)

    def test_invalid_environments_archived_but_not_compared(self):
        self.data["engine_proof"]["side_u_is_real_unity_apk"] = False
        with self.assertRaisesRegex(ValueError, "proof"):
            repro.check(self.export(), "f0020-001", self.reference)
        self.data["engine_proof"]["side_u_is_real_unity_apk"] = True
        self.data["fairness"]["valid"] = False
        with self.assertRaisesRegex(ValueError, "parity"):
            repro.check(self.export(), "f0020-001", self.reference)
        self.data["fairness"]["valid"] = True
        self.data["side_u"]["translated"] = True
        with self.assertRaisesRegex(ValueError, "translation"):
            repro.check(self.export(), "f0020-001", self.reference)

    def test_no_finding_creates_no_cases(self):
        self.data["visual"] = {"per_frame": {}, "summary": {}}
        self.data["resource_parity"] = {}
        self.data["verdict"] = {"status": "PASS"}
        self.assertFalse(json.loads((self.export() / "index.json").read_text())["cases"])

    def test_prebuilt_driver_from_relocated_log_or_unknown(self):
        del self.data["staging_a"], self.data["staging_u"]
        self.data["runtime_a"]["logcat_path"] = "/old/host/run.log"
        (self.source / "logs").mkdir()
        (self.source / "logs/run.log").write_text("Runner initialized mode=play driver=Demo screen=65x65")
        self.assertEqual(json.loads((self.export() / "index.json").read_text())["drivers"],
                         {"a": "Demo", "u": None})

    def test_wrapper_success_failure_and_stale_report(self):
        self.export()
        runner = self.root / "runner.py"
        runner.write_text("import sys\nsys.exit(7)\n")
        args = ["--game", "capture", "--out-dir", str(self.root)]
        out = self.root / "new"
        self.assertEqual(repro.run_detector(runner, args, out), 7)
        self.assertFalse(out.exists())
        runner.write_text("pass\n")
        with self.assertRaisesRegex(ValueError, "fresh"):
            repro.run_detector(runner, args, out)
        for code in (0, 5):
            runner.write_text(f"from pathlib import Path\np = Path({str(self.report)!r})\n"
                              f"p.write_bytes(p.read_bytes() + b' ')\nraise SystemExit({code})\n")
            with patch.dict(os.environ, XDG_CACHE_HOME=str(out)):
                self.assertEqual(repro.main(["run", str(runner), *args]), code)
        indexes = list((out / "unbound/validation/visual-repro").glob("capture-*/index.json"))
        self.assertEqual(len(indexes), 2)
        for path in indexes:
            self.assertEqual(len(json.loads(path.read_text())["cases"]), 4)
        runner.write_text(f"from pathlib import Path\nPath({str(self.report)!r}).write_text('[]')\n"
                          "raise SystemExit(6)\n")
        self.assertEqual(repro.run_detector(runner, args, out), 6)

    def test_replay_fresh_frame_and_mismatched_state(self):
        runner = Mock()
        runner.MANIFEST_PATH = self.root / "manifest.json"
        runner.MANIFEST_PATH.write_text("{}")
        runner.detect_unity_paths.return_value = {"adb_bin": "adb"}
        runner.normalize_host_arch.return_value = "x86_64"
        runner.detect_device_api_level.return_value = 35
        runner.detect_device_gpu_renderer.return_value = "hardware"
        runner.inspect_unbound_apk.return_value = {
            "package_name": self.data["package_id"], "matches_expected_abi": True,
            "apksigner_ok": True, "aapt2_ok": True,
        }
        apk = self.root / "candidate.apk"
        apk.write_bytes(b"dummy")
        capture = dict(self.capture)
        returned = {"pkg": self.data["package_id"]}

        def replace_after_audit(*args, **kwargs):
            apk.write_bytes(b"replacement")
            return nullcontext()
        runner.avd_lock.side_effect = replace_after_audit

        def device(**kw):
            self.assertEqual(os.environ["ANDROID_SERIAL"], "emulator-5554")
            self.assertEqual(kw["apk_path"], runner.inspect_unbound_apk.call_args.args[1])
            self.assertEqual(kw["apk_path"].read_bytes(), b"dummy")
            self.assertEqual(kw["capture_frames"], [20])
            self.assertTrue(kw["native_fps"])
            path = kw["frames_out_dir"] / "f0020.png"
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(self.reference.read_bytes())
            return dict(self.data["side_a"], **returned, install_ok=True, det_captures={"20": capture},
                        vsync_mode="det50_native_fps")

        runner.run_apk_on_device_uvsu.side_effect = device
        batch = self.export()
        with self.assertRaisesRegex(ValueError, "emulator"):
            repro.replay(batch, "f0020-001", runner, apk, "phone")
        with self.assertRaisesRegex(ValueError, "FPS"):
            repro.replay(batch, "f0020-001", runner, apk, "emulator-5554", "det50_uncapped")
        with patch.dict(runner.inspect_unbound_apk.return_value, package_name="org.other"):
            with self.assertRaisesRegex(ValueError, "package"):
                repro.replay(batch, "f0020-001", runner, apk, "emulator-5554")
        runner.avd_lock.assert_not_called()
        with patch.dict(os.environ, ANDROID_SERIAL="previous"):
            result = repro.replay(batch, "f0020-001", runner, apk, "emulator-5554")
            self.assertEqual(result["candidate"]["maxB16"], 0)
            self.assertEqual(os.environ["ANDROID_SERIAL"], "previous")
            self.assertFalse(runner.inspect_unbound_apk.call_args.args[1].exists())
            apk.write_bytes(b"dummy")
            with patch.dict(returned, pkg="org.other"), self.assertRaisesRegex(ValueError, "package"):
                repro.replay(batch, "f0020-001", runner, apk, "emulator-5554")
            apk.write_bytes(b"dummy")
            capture["scene"] = "Another scene"
            with self.assertRaisesRegex(ValueError, "scene"):
                repro.replay(batch, "f0020-001", runner, apk, "emulator-5554")
            self.assertEqual(os.environ["ANDROID_SERIAL"], "previous")
        runner.detect_device_api_level.return_value = 34
        with self.assertRaisesRegex(ValueError, "api_level"):
            repro.replay(batch, "f0020-001", runner, apk, "emulator-5554")
        self.assertEqual(runner.run_apk_on_device_uvsu.call_count, 3)
        del self.data["runtime_a"]["vsync_mode"], self.data["runtime_u"]["vsync_mode"]
        with self.assertRaisesRegex(ValueError, "--fps-mode"):
            repro.replay(self.export(), "f0020-001", runner, apk, "emulator-5554")


if __name__ == "__main__":
    unittest.main()
