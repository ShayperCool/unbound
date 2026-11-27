#!/usr/bin/env python3
"""Record the Editor play-state controls in a private copy of the virtual-player fixture."""
import argparse
import os
from pathlib import Path
import sys

ROOT = Path(__file__).resolve().parent
REPO = ROOT.parents[2]
sys.path.insert(0, str(REPO / "tests"))
import editor_runner
from probe_paths import project_copy, run_root, unity_version

RELEASE = "6000.0.71f1"


def record(label):
    os.environ.setdefault("UNBOUND_PROBE_UNITY_VERSION", RELEASE)
    if unity_version() != RELEASE:
        raise ValueError(f"the play-state controls require Unity {RELEASE}")
    out = run_root(ROOT, "playstate-" + label)
    if out.exists():
        raise FileExistsError(out)
    project = project_copy(ROOT, out / "project", package_cache=False)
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


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=["record"])
    parser.add_argument("--label", required=True)
    args = parser.parse_args()
    if Path(args.label).name != args.label or args.label in ("", ".", ".."):
        parser.error("the label must be one directory name")
    record(args.label)
