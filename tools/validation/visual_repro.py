#!/usr/bin/env python3
"""Archive detector findings, replay one gameplay frame and compare it to Unity.

See VISUAL_REPRO.md. A focused comparison is always diagnostic. Only the
original detector and the full gameplay run decide release readiness.
"""
from __future__ import annotations

import argparse
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import zipfile

import numpy as np
from PIL import Image

from check_android_apk_budget import check_head_to_head_fairness


FPS_MODES = ("det50_uncapped", "det50_native_fps")
# Pillow reports a bad PNG chunk checksum as SyntaxError during verify().
REPORT_ERRORS = (OSError, ValueError, KeyError, TypeError, AttributeError, SyntaxError, Image.DecompressionBombError)


def digest(path):
    result = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            result.update(chunk)
    return result.hexdigest()


def save(path, data):
    path.write_text(json.dumps(data, indent=2, allow_nan=False) + "\n", encoding="utf-8")


def run_detector(runner, args, root):
    """Archive a fresh report even if the detector rejected this run."""
    parser = argparse.ArgumentParser(add_help=False, allow_abbrev=False)
    parser.add_argument("--game", required=True)
    parser.add_argument("--out-dir", required=True, type=Path)
    opts, _ = parser.parse_known_args(args)
    if Path(opts.game).name != opts.game or opts.game in ("", ".", ".."):
        raise ValueError("expected a game name")
    path = opts.out_dir / opts.game / "detector_report.json"

    def stamp():
        if path.exists():
            st = path.stat()
            return st.st_ino, st.st_size, st.st_mtime_ns, st.st_ctime_ns

    previous = stamp()
    code = subprocess.call([sys.executable, str(runner), *args])
    try:
        if not path.is_file() or previous == stamp():
            raise ValueError(f"no fresh detector report at {path}")
        print(export(path, root))
    except REPORT_ERRORS as exc:
        if not code:
            raise
        print(f"cannot archive findings: {exc}", file=sys.stderr)
    return code


def edge_samples(summary, frames):
    # The detector reports persistence as the fraction of frames with a
    # discrepancy in the outer 8% of its 16-pixel tile grid on each side.
    for edge, fraction in (summary.get("persistent_edge_defects") or {}).items():
        if float(fraction) < 0.25:
            continue
        samples = {n: v["visual"]["edge_maxB16"][edge] for n, v in frames.items()
                   if edge in (v["visual"].get("edge_maxB16") or {})}
        if not samples:
            continue
        num = max(samples, key=samples.get)
        metrics = frames[num]["visual"]
        w, h = metrics["width"], metrics["height"]
        cols, rows = (w + 15) // 16, (h + 15) // 16
        dx, dy = max(1, round(cols * 0.08)) * 16, max(1, round(rows * 0.08)) * 16
        x, y = cols * 16 - dx, rows * 16 - dy
        box = {"left": [0, 0, min(w, dx), h], "right": [x, 0, w - x, h],
               "top": [0, 0, w, min(h, dy)], "bottom": [0, y, w, h - y]}[edge]
        yield int(num), "EDGE_SAFE_AREA", "aggregate", {"bbox": box, "edge": edge}


def findings(report):
    """Keep each detection, even when several overlap in the same frame."""
    visual = report["visual"]
    frames = visual["per_frame"]
    summary = visual["summary"]
    categories = set()
    for key, frame in frames.items():
        metrics = frame["visual"]
        for item in metrics.get("regions") or []:
            category = item["category"]
            categories.add(category)
            yield int(key), category, "region", item
        for category, items in (metrics.get("specialized_defects") or {}).items():
            if isinstance(items, list):
                for item in items:
                    categories.add(category)
                    yield int(key), category, "specialized", item
    for item in summary.get("persistent_regions") or []:
        categories.add(item["category"])
        yield item["sample_frame"], item["category"], "persistent", item
    # The aggregate gate can also identify global deltas without any region.
    axis = (report.get("resource_parity") or {}).get("visual_parity") or {}
    for category in axis.get("failing_defects") or []:
        if category == "EDGE_SAFE_AREA":
            samples = list(edge_samples(summary, frames))
            if samples:
                yield from samples
                continue
        if category in categories:
            continue
        key = {"STRICT_MAGENTA": "strict_magenta_a_pct", "SHADING_LUMA_BIAS": "mean_dLuma",
               "COLOR_TINT": "color_tint_max_ch_delta", "LOCAL_DIFF": "maxB32"}.get(category, "mae")
        num = max(frames, key=lambda n: abs(frames[n]["visual"].get(key) or 0))
        metrics = frames[num]["visual"]
        yield int(num), category, "aggregate", {"bbox": [0, 0, metrics["width"], metrics["height"]]}


def validate_box(box, size):
    if len(box) != 4 or not all(type(v) is int for v in box):
        raise ValueError(f"invalid bbox {box}")
    x, y, w, h = box
    if min(x, y) < 0 or min(w, h) <= 0 or x + w > size[0] or y + h > size[1]:
        raise ValueError(f"bbox {box} outside {size}")


def archive_frame(source, batch, report, number):
    frame = report["visual"]["per_frame"][str(number)]
    if frame["frame"] != number or number <= 0:
        raise ValueError("invalid sim frame")
    result = {"size": [frame["visual"][key] for key in ("width", "height")]}
    for side, suffix in (("a", "a"), ("u", "b")):
        capture = (report.get("runtime_" + side) or {}).get("det_captures", {}).get(str(number), {})
        if capture.get("frame", number) != number or capture.get("screenshot_valid") is False:
            raise ValueError(f"invalid {side} capture at {number}")
        name = Path(side) / f"f{number:04d}.png"
        shutil.copyfile(source / "frames" / name, batch / name)
        if capture.get("screenshot_bytes") and capture["screenshot_bytes"] != (batch / name).stat().st_size:
            raise ValueError(f"capture byte count differs from report at {name}")
        with Image.open(batch / name, formats=["PNG"]) as img:
            if list(img.size) != result["size"]:
                raise ValueError(f"size mismatch at {name}")
            img.verify()
        result[side] = {
            "sha256": digest(batch / name),
            "scene": capture.get("scene") or frame.get("scene_" + suffix),
            "cam": capture.get("cam") or frame.get("cam_" + suffix),
            "metrics": capture.get("metrics") or {},
        }
    return result


def driver_name(report, source, side):
    name = ((report.get("staging_" + side) or {}).get("injection") or {}).get("driver_file")
    if name:
        return name
    # A prebuilt APK has no staging record. Look only in the start of its
    # archived log, since logcat can reach several GB on long runs.
    log = (report.get("runtime_" + side) or {}).get("logcat_path")
    if log:
        local = source / "logs" / Path(log).name
        if local.is_file():
            with local.open("rb") as stream:
                match = re.search(rb"Runner initialized [^\n]*?driver=([^\s]+)", stream.read(1024 * 1024))
            if match:
                return match[1].decode(errors="replace")


def export(path, root):
    """Snapshot both sides once per affected frame, independent of the next run."""
    root.mkdir(parents=True, exist_ok=True)
    batch = Path(tempfile.mkdtemp(dir=root, prefix="capture-"))
    for side in ("a", "u"):
        (batch / side).mkdir()
    snapshot = batch / "detector_report.json"
    shutil.copyfile(path, snapshot)
    report = json.loads(snapshot.read_text(encoding="utf-8"))
    drivers = {s: driver_name(report, path.parent, s) for s in ("a", "u")}
    index = {"version": 1, "game": report["game"], "report_sha256": digest(snapshot),
             "unity_version": (report.get("side_u") or {}).get("unity_version"),
             "drivers": drivers, "frames": {}, "cases": {}, "errors": []}
    for number, category, source, item in findings(report):
        key = str(number)
        try:
            if key not in index["frames"]:
                index["frames"][key] = archive_frame(path.parent, batch, report, number)
            frame = index["frames"][key]
            validate_box(item["bbox"], frame["size"])
            seq = len(index["cases"]) + 1
            index["cases"][f"f{number:04d}-{seq:03d}"] = {
                "frame": number, "category": category, "source": source, "finding": item,
            }
        except REPORT_ERRORS as exc:
            index["errors"].append(f"{category} frame {number}: {exc}")
    save(batch / "index.json", index)
    if index["errors"]:
        raise ValueError(f"{batch}/index.json: " + "\n".join(index["errors"]))
    status = (report.get("verdict") or {}).get("status", "unknown")
    print(f"Original verdict: {status}, archived {len(index['cases'])} findings", file=sys.stderr)
    return batch


def load_case(batch, case):
    index = json.loads((batch / "index.json").read_text(encoding="utf-8"))
    if index["version"] != 1 or case not in index["cases"]:
        raise ValueError(f"unknown case or archive version: {case}")
    item = index["cases"][case]
    number = int(item["frame"])
    frame = index["frames"][str(number)]
    validate_box(item["finding"]["bbox"], frame["size"])
    for name, expected in [("detector_report.json", index["report_sha256"])] + [
        (f"{s}/f{number:04d}.png", frame[s]["sha256"]) for s in ("a", "u")
    ]:
        if digest(batch / name) != expected:
            raise ValueError(f"archive digest mismatch: {name}")
    report = json.loads((batch / "detector_report.json").read_text(encoding="utf-8"))
    if report.get("engine_proof", {}).get("side_u_is_real_unity_apk") is not True:
        raise ValueError("missing proof of Unity reference")
    if report.get("fairness", {}).get("valid") is not True:
        raise ValueError("original environment parity not verified")
    verify_environment(report["side_a"], report["side_u"])
    return report, item, frame


def measure(diff, box):
    """Match the detector's edge-replicated 16 px tile grid."""
    x, y, w, h = box
    mae = diff.mean(axis=2)
    padded = np.pad(mae, [(0, -n % 16) for n in mae.shape], mode="edge")
    tiles = padded.reshape(padded.shape[0] // 16, 16, -1, 16).mean(axis=(1, 3))
    return {"mae": float(mae.mean()), "maxB16": float(tiles.max()),
            "roi_mae": float(mae[y:y+h, x:x+w].mean()), "max_channel": int(diff.max())}


def check(batch, case, candidate, out=None):
    report, item, frame = load_case(batch, case)
    out = out or Path(tempfile.mkdtemp(dir=batch, prefix="check-"))
    name = f"f{item['frame']:04d}.png"
    shutil.copyfile(candidate, out / "candidate.png")

    def pixels(path):
        with Image.open(path, formats=["PNG"]) as img:
            if list(img.size) != frame["size"]:
                raise ValueError(f"candidate size {img.size} does not match {frame['size']}")
            return np.asarray(img.convert("RGB"))

    unity = pixels(batch / "u" / name)
    before = pixels(batch / "a" / name)
    after = pixels(out / "candidate.png")
    box = item["finding"]["bbox"]
    prior = np.abs(before.astype(np.int16) - unity)
    original = measure(prior, box)
    recorded = report["visual"]["per_frame"][str(item["frame"])]["visual"]
    for key in ("mae", "maxB16"):
        # Reports store three decimals. Detect a mix of images and reports
        # from different runs, even when the dimensions did not change.
        if key in recorded and abs(original[key] - recorded[key]) > 0.001:
            raise ValueError(f"archived {key} differs from detector report")
    diff = np.abs(after.astype(np.int16) - unity)
    heat = np.minimum(diff * 4, 255).astype(np.uint8)
    Image.fromarray(heat).save(out / "heatmap.png")
    x, y, w, h = box
    strip = np.concatenate([im[y:y+h, x:x+w] for im in (before, after, unity, heat)], axis=1)
    Image.fromarray(strip).save(out / "crop.png")
    result = {"scope": "diagnostic", "case": case, "output": str(out),
              "before": original, "candidate": measure(diff, box)}
    save(out / "comparison.json", result)
    return result


def verify_environment(candidate, reference):
    verdict = check_head_to_head_fairness(candidate, reference)
    if not verdict["valid"]:
        raise ValueError("environment mismatch: " + ", ".join(verdict["reasons"]))


def replay(batch, case, runner, apk, serial, fps_mode=None):
    """Use the existing deterministic harness and its normal capture barrier."""
    report, item, frame = load_case(batch, case)
    if not re.fullmatch(r"emulator-[0-9]+", serial):
        raise ValueError("provide a dedicated Android emulator serial")
    side = report["side_a"]
    reference = report["side_u"]
    runtime = report["runtime_a"]
    package = runtime.get("pkg") or report["package_id"]
    number = item["frame"]
    modes = {v for s in ("a", "u") for v in (
        (report.get("runtime_" + s) or {}).get("vsync_mode"),
        report["side_" + s].get("vsync_mode"),
        ((report.get("staging_" + s) or {}).get("injection") or {}).get("fps_mode"),
        fps_mode,
    ) if v}
    if not modes:
        raise ValueError("older report without FPS mode, specify the original --fps-mode")
    if len(modes) != 1 or not modes.issubset(FPS_MODES):
        raise ValueError(f"incompatible FPS modes: {sorted(modes)}")
    mode = modes.pop()
    manifest = json.loads(runner.MANIFEST_PATH.read_text(encoding="utf-8"))
    tools = runner.detect_unity_paths(reference["unity_version"], None, None, None, manifest,
                                      require_unity=False, require_ndk=False)
    # A build may replace the input while replay waits for the emulator.
    # Audit and install one private copy, and release the space even on failure.
    with tempfile.TemporaryDirectory(dir=batch, prefix=".apk-") as scratch:
        apk = Path(shutil.copyfile(apk, Path(scratch) / "candidate.apk"))
        audit = runner.inspect_unbound_apk(tools, apk, side["app_abi"], {}, os.environ.copy())
        if (not package or audit["package_name"] != package or not audit["matches_expected_abi"]
                or not audit["apksigner_ok"] or not audit["aapt2_ok"]):
            raise ValueError("wrong candidate package, signature or ABI")
        out = Path(tempfile.mkdtemp(dir=batch, prefix="replay-"))
        print(f"Replay evidence: {out}", flush=True)
        host = runner.normalize_host_arch()
        with runner.avd_lock(runner.DEFAULT_AVD_LOCK_FILE, tag="visual-repro"):
            previous = os.environ.get("ANDROID_SERIAL")
            os.environ["ANDROID_SERIAL"] = serial
            try:
                verify_environment({
                    "host_arch": host, "app_abi": side["app_abi"], "offline_mode": side["offline_mode"],
                    "android_api_level": runner.detect_device_api_level(tools["adb_bin"]),
                    "gpu_renderer": runner.detect_device_gpu_renderer(tools["adb_bin"]),
                }, reference)
                actual = runner.run_apk_on_device_uvsu(
                    manifest=tools, apk_path=apk, tag="visual-repro", provider=report["provider_a"],
                    frames_out_dir=out / "frames", log_dir=out / "logs", capture_frames=[number],
                    offline_mode=side["offline_mode"], timeout_s=runner.compute_emu_timeout_sec(number),
                    native_fps=mode == "det50_native_fps", package_name=package,
                )
            finally:
                if previous is None:
                    os.environ.pop("ANDROID_SERIAL", None)
                else:
                    os.environ["ANDROID_SERIAL"] = previous
    save(out / "runtime.json", actual)
    if not actual.get("install_ok") or any(actual.get(k) for k in ("died_early", "timed_out", "fatal_count", "anr_count")):
        raise ValueError(f"unsuccessful run, see {out}/runtime.json")
    if actual.get("pkg") != package:
        raise ValueError("replay package mismatch")
    verify_environment(dict(actual, host_arch=host, app_abi=side["app_abi"]), reference)
    if actual.get("vsync_mode") != mode:
        raise ValueError("replay FPS mode mismatch")
    current = actual.get("det_captures", {}).get(str(number))
    if not current or current.get("frame") != number or not current.get("screenshot_valid"):
        raise ValueError(f"missing capture at frame {number}")
    expected = frame["a"]
    for state in ("scene", "cam"):
        if expected[state] and expected[state] != current.get(state):
            raise ValueError(f"{state} mismatch at frame {number}")
    for key in ("phase", "actions"):
        if key in expected["metrics"] and expected["metrics"][key] != current.get("metrics", {}).get(key):
            raise ValueError(f"{key} mismatch at frame {number}")
    return check(batch, case, out / "frames" / f"f{number:04d}.png", out)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="action", required=True)
    run = commands.add_parser("run", help="run detection and archive its findings")
    run.add_argument("runner", type=Path)
    run.add_argument("args", nargs=argparse.REMAINDER)
    archive = commands.add_parser("export", help="archive an existing detector report")
    archive.add_argument("report", type=Path)
    fresh = commands.add_parser("check", help="compare a freshly captured candidate PNG")
    device = commands.add_parser("replay", help="reinstall a candidate APK on a dedicated emulator")
    for sub in (fresh, device):
        sub.add_argument("batch", type=Path)
        sub.add_argument("case")
    fresh.add_argument("candidate", type=Path)
    device.add_argument("--runner", required=True, type=Path)
    device.add_argument("--apk", required=True, type=Path)
    device.add_argument("--serial", required=True)
    device.add_argument("--fps-mode", choices=FPS_MODES, help="original mode for older reports")
    args = parser.parse_args(argv)
    cache = Path(os.getenv("XDG_CACHE_HOME") or Path.home() / ".cache")
    if not cache.is_absolute():
        cache = Path.home() / ".cache"
    root = cache / "unbound/validation/visual-repro"
    if args.action == "run":
        return run_detector(args.runner, args.args, root)
    if args.action == "export":
        print(export(args.report, root))
        return 0
    if args.action == "check":
        result = check(args.batch, args.case, args.candidate)
    else:
        spec = importlib.util.spec_from_file_location("capture_runner", args.runner)
        if not spec or not spec.loader:
            raise ValueError("expected a Python capture runner")
        runner = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(runner)
        result = replay(args.batch, args.case, runner, args.apk, args.serial, args.fps_mode)
    print(json.dumps(result, indent=2))
    return int(result["candidate"]["max_channel"] > 0)


if __name__ == "__main__":
    try:
        sys.exit(main())
    except REPORT_ERRORS + (RuntimeError, ImportError, zipfile.BadZipFile, subprocess.SubprocessError) as exc:
        print(f"visual repro: {exc}", file=sys.stderr)
        sys.exit(2)
