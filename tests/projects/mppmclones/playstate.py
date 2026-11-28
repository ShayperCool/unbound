#!/usr/bin/env python3
"""Record the Editor play-state controls in a private copy of the virtual-player fixture."""
import argparse
import json
import os
from pathlib import Path
import shutil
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
GRAPH_QUEUE = ROOT.parent / "graphqueue"


def prepare(label, native):
    os.environ.setdefault("UNBOUND_PROBE_UNITY_VERSION", RELEASE)
    if unity_version() != RELEASE:
        raise ValueError(f"the play-state controls require Unity {RELEASE}")
    out = run_root(ROOT, "playstate-" + label)
    if out.exists():
        raise FileExistsError(out)
    return out, project_copy(ROOT, out / "project", package_cache=not native)


def configure_pipeline(project):
    shutil.copytree(GRAPH_QUEUE / "Assets" / "Settings", project / "Assets" / "Settings")
    for path in ("Assets/UniversalRenderPipelineGlobalSettings.asset",
                 "Assets/UniversalRenderPipelineGlobalSettings.asset.meta",
                 "ProjectSettings/GraphicsSettings.asset"):
        shutil.copyfile(GRAPH_QUEUE / path, project / path)
    manifest = "Packages/manifest.json"
    packages = json.loads((project / manifest).read_text())
    packages["dependencies"].update(json.loads((GRAPH_QUEUE / manifest).read_text())["dependencies"])
    (project / manifest).write_text(json.dumps(packages, indent=2) + "\n")


def configure_play_options(project, options):
    settings = project / "ProjectSettings/EditorSettings.asset"
    text = settings.read_text()
    original = "  m_EnterPlayModeOptions: 0\n"
    if text.count(original) != 1:
        raise RuntimeError("expected the fixture's default Enter Play Mode options")
    settings.write_text(text.replace(original, f"  m_EnterPlayModeOptions: {options}\n"))


def configure_callback_pipeline(project):
    path = project / "ProjectSettings/GraphicsSettings.asset"
    text = path.read_text()
    original = "  m_CustomRenderPipeline: {fileID: 0}"
    if text.count(original) != 1:
        raise RuntimeError("expected the fixture's built-in render pipeline setting")
    path.write_text(text.replace(
        original, "  m_CustomRenderPipeline: {fileID: 11400000, guid: 2ca9a61deaf94702ace8fc127310c48d, type: 2}"
    ))


def edit_entry_case(label, case, native):
    out, project = prepare(f"{label}-{case}", native)
    capture = out / "edit-entry.txt"
    logpath = out / ("editor.log" if native else "engine.log")
    env = {"MPPM_EDIT_ENTRY_MODE": case, "MPPM_EDIT_ENTRY_OUT": str(capture)}
    if case == "pipeline":
        configure_callback_pipeline(project)
    configure_play_options(project, 3 if case == "dirty" else 1)
    if native:
        job = editor_runner.EditorJob(
            project, logpath, out, batch=True, graphics=True, env=env,
            label=f"mppmclones-{label}-{case}", progress_files=[capture],
            progress_timeout=120, timeout=240,
        )
        print(editor_runner.summary(editor_runner.run(job)))
        if problem := editor_runner.result_problem(out, gpu=True):
            raise RuntimeError(problem)
    else:
        args = []
        if case == "dirty":
            args = ["--virtual-player", "2"]
            env["MPPM_EDIT_ENTRY_CHECK_STOP"] = "1"
        else:
            # Launch an isolated clone entry point. The paired workflow exercises the package.
            manifest = project / "Packages/manifest.json"
            packages = json.loads(manifest.read_text())
            del packages["dependencies"]["com.unity.multiplayer.playmode"]
            manifest.write_text(json.dumps(packages, indent=2) + "\n")
            for filename in ("MppmCloneProbe.cs", "MppmCloneProbe.cs.meta"):
                (project / "Assets/Scripts" / filename).unlink()
            args = ["--scene", "Assets/Scenes/Probe.unity",
                    "--", "--virtual-project-clone", "-editor-mode", "com.unity.mppm.clone"]
        with logpath.open("w") as log:
            subprocess.run(
                [str(value_probe.LAUNCHER), "--kind", "engine-gpu", "timeout", "120",
                 value_probe.engine_cli(), "--project-data", str(out / "data"), "run",
                 "-p", str(project), "--headless", "10000000", "--size", "320x240",
                 "--no-watch", *args],
                env=dict(os.environ, **env), stdout=log, stderr=subprocess.STDOUT, check=True,
            )
    print(capture)
    rows = capture.read_text().splitlines()
    if rows[-1:] != ["complete=True"]:
        raise RuntimeError(f"incomplete Edit entry capture in {out}")
    return rows


def check_edit_entry(label):
    if sys.platform != "linux":
        print("mppmclones Edit entry: virtual players are Linux-only")
        return 0
    expected = {
        case: (REFERENCE / f"editor-entry-{case}.txt").read_text().splitlines()
        for case in ("pipeline", "dirty")
    }
    expected["dirty"][-1:-1] = [
        "dirty.afterStopRequest.playing=True",
        "dirty.afterStopRequest.sceneObject=True",
    ]
    expected["missing"] = [
        "missing.exitingEdit=False",
        "missing.playing=False", "missing.scene=Assets/Scenes/Probe.unity",
        "missing.sceneObject=True", "complete=True",
    ]
    checks = differences = 0
    for case, want in expected.items():
        got = edit_entry_case(label, case, native=False)
        checks += len(want)
        if got != want:
            print(f"{case}: expected {want!r}, observed {got!r}")
            differences += 1
    print(f"mppmclones Edit entry: {checks} checks, {differences} cases differ")
    return 1 if differences else 0


def record(label, lifecycle=False):
    out, project = prepare(label, native=True)
    capture = out / "editor-controls.txt"
    env = {"EDITOR_PLAY_CONTROL_PROBE": str(capture)}
    if lifecycle:
        env["EDITOR_PLAY_LIFECYCLE_CONTROL"] = "1"
    job = editor_runner.EditorJob(
        project, out / "editor.log", out, batch=True, graphics=True,
        env=env, progress_files=[capture],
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
    configure_pipeline(project)
    configure_play_options(project, 1)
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
    lines = (REFERENCE / "editor-controls.txt").read_text().splitlines()
    editor = dict(line.split("=", 1) for line in lines)
    assert editor["complete"] == "True"
    unpause = lines.index("stop.unpause.scene=" + editor["stop.unpause.scene"])
    assert lines[unpause - 1] == "pause.event=Unpaused/False"
    assert lines[unpause + 1] == "play.event=EnteredEditMode"
    lifecycle = dict(line.split("=", 1) for line in (REFERENCE / "editor-lifecycle-controls.txt").read_text().splitlines())
    assert lifecycle["complete"] == "True"
    graph_reference = GRAPH_QUEUE / "Reference" / f"unity-{RELEASE}" / "values.jsonl"
    graph_rows = [json.loads(line) for line in graph_reference.read_text().splitlines()]
    pipeline = next(row["v"].split()[1] for row in graph_rows if row["k"] == "early")
    rows = {
        "step_one.frames": editor["play.step.settled.frames"],
        "step_two.frames": editor["play.step.settled.frames"],
        "stop.outgoing.scene": editor["stop.outgoing.scene"],
        "play.awoke": lifecycle["play.awoke"].lower(),
        "play.pipeline": pipeline,
        "play.initializers": lifecycle["play.initializers"],
        "play.initializersAtAwake": lifecycle["play.initializersAtAwake"],
        "stop.unpause.scene": editor["stop.unpause.scene"],
        "stop.unpause.playing": "false",
        "stop.edit.hadUnpaused": "true",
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
    return {
        "main.txt": {**rows, "stop.additive.restored": lifecycle["stop.additive.restored"].lower()},
        "clone.txt": {"initial.playing": "false",
                      "play.additive.loaded": lifecycle["play.additive.loaded"].lower(),
                      "play.sceneLoaded": lifecycle["play.sceneLoaded"], **rows},
    }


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


def check_ordinary_stop(label):
    out, project = prepare(label, native=False)
    capture = out / "editor-controls.txt"
    with (out / "engine.log").open("w") as log:
        subprocess.run(
            [str(value_probe.LAUNCHER), "--kind", "engine-cpu", "timeout", "120",
             value_probe.engine_cli(), "--project-data", str(out / "main-data"), "test",
             "-p", str(project), "--platform", "editmode"],
            env=dict(os.environ, EDITOR_PLAY_CONTROL_PROBE=str(capture)),
            stdout=log, stderr=subprocess.STDOUT, check=True,
        )
    rows = capture.read_text().splitlines()
    begin = rows.index("play.event=ExitingPlayMode")
    end = rows.index("play.event=EnteredEditMode", begin)
    checks = (rows[-1] == "complete=True",
              "pause.event=Unpaused/False" in rows[begin:end],
              "stopped.pause=False" in rows[end:])
    failures = checks.count(False)
    print(f"mppmclones ordinary Stop: {len(checks)} checks, {failures} differences, logs {out}")
    return 1 if failures else 0


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=["record", "record-lifecycle", "record-workflow", "record-edit-entry",
                                         "check-workflow", "check-ordinary-stop", "check-edit-entry"])
    parser.add_argument("--case", choices=["pipeline", "dirty"])
    parser.add_argument("--label", required=True)
    args = parser.parse_args()
    if Path(args.label).name != args.label or args.label in ("", ".", ".."):
        parser.error("the label must be one directory name")
    if args.mode in ("record", "record-lifecycle"):
        record(args.label, lifecycle=args.mode == "record-lifecycle")
    elif args.mode == "record-workflow":
        out, _ = workflow(args.label, native=True)
        print(out)
    elif args.mode == "record-edit-entry":
        if args.case is None:
            parser.error("record-edit-entry requires --case")
        edit_entry_case(args.label, args.case, native=True)
    elif args.mode == "check-edit-entry":
        sys.exit(check_edit_entry(args.label))
    elif args.mode == "check-workflow":
        sys.exit(check_workflow(args.label))
    else:
        sys.exit(check_ordinary_stop(args.label))
