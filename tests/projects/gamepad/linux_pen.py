#!/usr/bin/env python3
"""Record, publish, or check Linux legacy Pen and virtual uinput stylus behavior."""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys

ROOT = Path(__file__).resolve().parent
sys.path.insert(0, str(ROOT.parents[1]))
import editor_runner
from probe_paths import project_copy, run_root, unity_version
import value_probe
from rumble_and_joystick import compare

RELEASE = "6000.0.71f1"
REFERENCE = ROOT / "Reference" / f"unity-{RELEASE}" / "linux-pen.jsonl"


def load(path):
    records = [json.loads(line) for line in path.read_text().splitlines()]
    create_rows = [r for r in records if r.get("case") == "create"]
    if not create_rows or not create_rows[0].get("ok"):
        raise RuntimeError(f"virtual stylus creation failed in {path}")
    if not records or records[-1].get("case") != "complete" or not records[-1].get("ok"):
        raise RuntimeError(f"incomplete recording in {path}")
    return records


def capture(mode, label):
    os.environ.setdefault("UNBOUND_PROBE_UNITY_VERSION", RELEASE)
    if unity_version() != RELEASE:
        raise ValueError(f"the linux pen probe requires Unity {RELEASE}")
    out = run_root(ROOT, f"linux-pen-{label}")
    if out.exists():
        raise FileExistsError(out)
    native = mode == "record"
    project = project_copy(ROOT, out / "project", package_cache=not native)
    trace = out / "linux-pen.jsonl"
    env = {"GAMEPAD_PROBE_OUT": str(out), "GAMEPAD_RUMBLE_JOYSTICK": "pen"}
    if native:
        job = editor_runner.EditorJob(
            project, out / "editor.log", out, batch=False, graphics=True, env=env,
            label=f"linux-pen-{label}", progress_files=[trace],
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
    parser.add_argument("mode", choices=("record", "publish", "check"))
    parser.add_argument("--label")
    parser.add_argument("labels", nargs="*")
    args = parser.parse_args()
    if args.mode == "publish":
        if len(args.labels) != 2 or args.labels[0] == args.labels[1]:
            parser.error("publish requires two distinct capture labels")
        p1 = run_root(ROOT, f"linux-pen-{args.labels[0]}") / "linux-pen.jsonl"
        p2 = run_root(ROOT, f"linux-pen-{args.labels[1]}") / "linux-pen.jsonl"
        for p in (p1, p2):
            if problem := editor_runner.result_problem(p.parent, gpu=True):
                raise SystemExit(f"{p.parent.name}: {problem}; not publishing")
        r1, r2 = load(p1), load(p2)
        if compare("repeat", r1, r2):
            return 1
        REFERENCE.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(p1, REFERENCE)
        print(f"published {REFERENCE}")
        return 0
    if not args.label or Path(args.label).name != args.label or args.label in ("", ".", ".."):
        parser.error("the label must be one directory name")
    if sys.platform != "linux":
        parser.error("this Linux pen probe requires /dev/uinput")
    if not os.access("/dev/uinput", os.W_OK):
        parser.error("this probe requires write access to /dev/uinput")
    actual = capture(args.mode, args.label)
    if args.mode == "check":
        expected = load(REFERENCE)
        return 1 if compare("linux-pen", expected, actual) else 0
    return 0


if __name__ == "__main__":
    sys.exit(main())
