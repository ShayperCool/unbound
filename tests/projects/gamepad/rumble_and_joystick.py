#!/usr/bin/env python3
"""Record or check Linux SDL gamepad rumble and unmapped SDL joysticks in Input System."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import sys

ROOT = Path(__file__).resolve().parent
sys.path.insert(0, str(ROOT.parents[1]))
import editor_runner
from probe_paths import project_copy, run_root, unity_version
import value_probe

RELEASE = "6000.0.71f1"
REFERENCE = ROOT / "Reference" / f"unity-{RELEASE}"
MODES = ("rumble", "rumble-nohaptic", "joystick")


def load(path):
    records = [json.loads(line) for line in path.read_text().splitlines()]
    if not records or records[0].get("case") != "create" or not records[0].get("ok"):
        raise RuntimeError(f"virtual device creation failed in {path}")
    if records[-1].get("case") != "complete" or not records[-1].get("ok"):
        raise RuntimeError(f"incomplete recording in {path}")
    return records


def compare_values(path, expected, actual):
    if isinstance(expected, bool) or isinstance(actual, bool):
        if type(expected) is not type(actual) or expected != actual:
            return [f"{path}: expected {expected!r}, got {actual!r}"]
        return []
    if type(expected) is float or type(actual) is float:
        if isinstance(expected, (int, float)) and isinstance(actual, (int, float)):
            if abs(float(expected) - float(actual)) <= 1e-4:
                return []
        return [f"{path}: expected {expected!r}, got {actual!r}"]
    if type(expected) is not type(actual):
        return [f"{path}: expected {expected!r}, got {actual!r}"]
    if isinstance(expected, dict):
        errs = []
        for k in sorted(expected.keys() | actual.keys()):
            if k not in expected:
                errs.append(f"{path}.{k}: extra {actual[k]!r}")
            elif k not in actual:
                errs.append(f"{path}.{k}: missing (expected {expected[k]!r})")
            else:
                errs.extend(compare_values(f"{path}.{k}", expected[k], actual[k]))
        return errs
    if isinstance(expected, list):
        if len(expected) != len(actual):
            return [f"{path}: expected {len(expected)} items ({expected!r}), got {len(actual)} ({actual!r})"]
        errs = []
        for i, (e, a) in enumerate(zip(expected, actual)):
            errs.extend(compare_values(f"{path}[{i}]", e, a))
        return errs
    if expected != actual:
        return [f"{path}: expected {expected!r}, got {actual!r}"]
    return []


def compare(mode, expected, actual):
    errors = []
    if len(expected) != len(actual):
        errors.append(f"{mode}: expected {len(expected)} rows, got {len(actual)}")
    for want, got in zip(expected, actual):
        case = want.get("case", "?")
        errors.extend(compare_values(f"{mode}.{case}", want, got))
    for e in errors[:40]:
        print("DIFF", e)
    print(f"{mode}: {len(expected)} rows, {len(errors)} failures")
    return len(errors)


def capture(mode, kind, label):
    os.environ.setdefault("UNBOUND_PROBE_UNITY_VERSION", RELEASE)
    if unity_version() != RELEASE:
        raise ValueError(f"the rumble/joystick probe requires Unity {RELEASE}")
    out = run_root(ROOT, f"rumble-joystick-{label}-{kind}")
    if out.exists():
        raise FileExistsError(out)
    native = mode == "record"
    project = project_copy(ROOT, out / "project", package_cache=not native)
    trace = out / "rumble-joystick.jsonl"
    env = {"GAMEPAD_PROBE_OUT": str(out), "GAMEPAD_RUMBLE_JOYSTICK": kind}
    if native:
        job = editor_runner.EditorJob(
            project, out / "editor.log", out, batch=False, graphics=True, env=env,
            label=f"rumble-joystick-{label}-{kind}", progress_files=[trace],
            progress_timeout=150, timeout=240,
        )
        print(editor_runner.summary(editor_runner.run(job)))
        if problem := editor_runner.result_problem(out, gpu=True):
            raise RuntimeError(problem)
    else:
        with (out / "engine.log").open("w") as log:
            subprocess.run(
                [str(value_probe.LAUNCHER), "--kind", "engine-cpu", "timeout", "120",
                 value_probe.engine_cli(), "run", "-p", str(project), "--headless", "300000",
                 "--fixed-fps", "60", "--no-watch"],
                env=dict(os.environ, **env), stdout=log, stderr=subprocess.STDOUT, check=True,
            )
    print(trace)
    return load(trace)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=("record", "check"))
    parser.add_argument("--label", required=True)
    parser.add_argument("--kind", choices=MODES)
    args = parser.parse_args()
    if Path(args.label).name != args.label or args.label in ("", ".", ".."):
        parser.error("the label must be one directory name")
    if sys.platform != "linux":
        parser.error("this Linux joystick/rumble probe requires /dev/uinput")
    if not os.access("/dev/uinput", os.W_OK):
        parser.error("this probe requires write access to /dev/uinput")
    kinds = (args.kind,) if args.kind else MODES
    errors = 0
    for kind in kinds:
        actual = capture(args.mode, kind, args.label)
        if args.mode == "check":
            expected = load(REFERENCE / f"rumble-joystick-{kind}.jsonl")
            errors += compare(kind, expected, actual)
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main())
