#!/usr/bin/env python3
"""Record the Editor play-state controls in a private copy of the virtual-player fixture."""
import argparse
import os
from pathlib import Path
import subprocess
import sys

ROOT = Path(__file__).resolve().parent
REPO = ROOT.parents[2]
sys.path.insert(0, str(REPO / "tests"))
import editor_runner
from probe_paths import project_copy, run_root, unity_version
import value_probe

RELEASE = "6000.0.71f1"
TRACES = ("main.txt", "clone.txt")
REFERENCE = ROOT / "Reference" / f"unity-{RELEASE}"


def prepare(label, native):
    os.environ.setdefault("UNBOUND_PROBE_UNITY_VERSION", RELEASE)
    if unity_version() != RELEASE:
        raise ValueError(f"the play-state controls require Unity {RELEASE}")
    out = run_root(ROOT, "playstate-" + label)
    if out.exists():
        raise FileExistsError(out)
    return out, project_copy(ROOT, out / "project", package_cache=not native)


def record(label):
    out, project = prepare(label, native=True)
    capture = out / "editor-controls.txt"
    job = editor_runner.EditorJob(
        project, out / "editor.log", out, batch=True, graphics=True,
        env={"EDITOR_PLAY_CONTROL_PROBE": str(capture)}, progress_files=[capture],
        progress_timeout=120, timeout=240, label="mppmclones-playstate-" + label,
    )
    print(editor_runner.summary(editor_runner.run(job)))
    if problem := editor_runner.result_problem(out, gpu=True):
        raise RuntimeError(problem)
    if not capture.is_file() or capture.read_text().splitlines()[-1:] != ["complete=True"]:
        raise RuntimeError(f"incomplete play-state capture in {out}")
    print(capture)


def workflow_traces(out):
    traces = {}
    for name in TRACES:
        trace = out / name
        if not trace.is_file():
            raise RuntimeError(f"missing {trace}")
        lines = trace.read_text().splitlines()
        if not lines or lines[-1] != "complete=true":
            raise RuntimeError(f"incomplete {trace}")
        records = dict(line.split("=", 1) for line in lines)
        if len(records) != len(lines) or "error" in records:
            raise RuntimeError(f"invalid records in {trace}")
        traces[name] = records
    return traces


def workflow(label, native):
    out, project = prepare(label, native)
    settings = project / "ProjectSettings/EditorSettings.asset"
    options = settings.read_text()
    original = "  m_EnterPlayModeOptions: 0\n"
    if options.count(original) != 1:
        raise RuntimeError("expected the fixture's default Enter Play Mode options")
    settings.write_text(options.replace(original, "  m_EnterPlayModeOptions: 1\n"))
    env = {"MPPM_PLAYSTATE_OUT": str(out)}
    if native:
        job = editor_runner.EditorJob(
            project, out / "editor.log", out, batch=False, graphics=True, env=env,
            label=f"mppmclones-playstate-{label}", timeout=240, progress_timeout=185,
            progress_files=[out / name for name in TRACES],
        )
        print(editor_runner.summary(editor_runner.run(job)))
        if problem := editor_runner.result_problem(out, gpu=True):
            raise RuntimeError(problem)
    else:
        with (out / "main.log").open("w") as log:
            subprocess.run(
                [str(value_probe.LAUNCHER), "--kind", "engine-gpu", "timeout", "240",
                 value_probe.engine_cli(), "--project-data", str(out / "main-data"), "run",
                 "-p", str(project), "--virtual-player", "2", "--headless", "10000000",
                 "--size", "320x240", "--no-watch"],
                env=dict(os.environ, **env), stdout=log, stderr=subprocess.STDOUT, check=True,
            )
    return out, workflow_traces(out)


def expected_workflow():
    # The paired engine check uses the matching values from the standalone Editor controls.
    # The start/restart handshakes exercise the installed Multiplayer Play Mode package.
    editor = dict(line.split("=", 1) for line in (REFERENCE / "editor-controls.txt").read_text().splitlines())
    assert editor["complete"] == "True"
    rows = {
        "step_one.frames": editor["play.step.settled.frames"],
        "step_two.frames": editor["play.step.settled.frames"],
        "stop.outgoing.scene": editor["stop.outgoing.scene"],
        "complete": "true",
    }
    for phase in ("playing", "paused", "resumed", "paused_again", "stopped", "second_playing", "second_stopped"):
        stopped = phase in ("stopped", "second_stopped")
        rows[phase + ".playing"] = "false" if stopped else "true"
        rows[phase + ".paused"] = (
            editor["stopped.pause"] if stopped else
            editor["play.step.settled.pause"] if phase in ("paused", "paused_again") else
            editor["play.initial.pause"]
        ).lower()
        rows[phase + ".scene"] = editor["stopped.scene"] if stopped else editor["edit.initial.scene"]
    return {"main.txt": rows, "clone.txt": {"initial.playing": "false", **rows}}


def check_workflow(label):
    if sys.platform != "linux":
        print("mppmclones play state: --virtual-player is Linux-only")
        return 0
    expected = expected_workflow()
    out, actual = workflow(label, native=False)
    differences = 0
    for name, rows in expected.items():
        for key in sorted(rows.keys() | actual[name].keys()):
            want, got = rows.get(key), actual[name].get(key)
            if want != got:
                print(f"{name} {key}: expected {want!r}, got {got!r}")
                differences += 1
    total = sum(len(rows) for rows in expected.values())
    print(f"mppmclones play state: {total} checks, {differences} differences, logs {out}")
    return 1 if differences else 0


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=["record", "record-workflow", "check-workflow"])
    parser.add_argument("--label", required=True)
    args = parser.parse_args()
    if Path(args.label).name != args.label or args.label in ("", ".", ".."):
        parser.error("the label must be one directory name")
    if args.mode == "record":
        record(args.label)
    elif args.mode == "record-workflow":
        out, _ = workflow(args.label, native=True)
        print(out)
    else:
        sys.exit(check_workflow(args.label))
