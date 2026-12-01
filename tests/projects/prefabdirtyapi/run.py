#!/usr/bin/env python3
"""Component, GameObject, RectTransform, and Transform API dirtying on prefab assets and scenes; see README.md.

    run.py record --label L     one Editor capture (batch mode, no graphics, Edit mode)
    run.py publish A B          two identical captures -> Reference/unity-<release>/values.jsonl
    run.py gate [--label L]     Unbound (unbound test, Edit mode) on a fresh copy, compared with it
"""
import argparse
import os
from pathlib import Path
import subprocess
import sys
import time

PROBE = Path(__file__).resolve().parent
sys.path.insert(0, str(PROBE.parents[1]))
sys.dont_write_bytecode = True
import editor_runner  # noqa: E402
import value_probe  # noqa: E402
from probe_paths import run_root  # noqa: E402

BASE = [(PROBE.parent / 'fileutildelete', ('Assets/Scenes', 'ProjectSettings')),
        (PROBE.parent / 'scenesave', ('Packages',))]
VARIABLE = 'PREFAB_DIRTY_API_OUT'
ENTRY = ('using NUnit.Framework;\n'
         'public static class PrefabDirtyApiEntry { [Test] public static void Run() { PrefabDirtyApiProbe.Record(); } }\n')


def record(label):
    out = run_root(PROBE, label)
    project = value_probe.assemble(PROBE, out, BASE)
    capture = out / 'capture'
    capture.mkdir(parents=True)
    job = editor_runner.EditorJob(project, out / 'editor.log', out,
                                  ['-executeMethod', 'PrefabDirtyApiProbe.RecordAndExit'],
                                  batch=True, graphics=False, env={VARIABLE: str(capture)},
                                  timeout=600, label='prefabdirtyapi-' + label)
    print(editor_runner.summary(editor_runner.run(job)))
    problem = editor_runner.result_problem(out, gpu=False) or editor_runner.jsonl_complete()(capture)
    if problem:
        raise SystemExit(f'{out}: {problem}')
    print('captured', capture)
    return 0


def gate(label):
    known = value_probe.residuals(PROBE)
    out = run_root(PROBE, label)
    project = value_probe.assemble(PROBE, out, BASE)
    (project / 'Assets/Editor/PrefabDirtyApiEntry.cs').write_text(ENTRY)
    capture = out / 'engine'
    capture.mkdir(parents=True)
    cmd = [value_probe.engine_cli(), 'test', '-p', str(project), '--platform', 'EditMode', '--filter', 'PrefabDirtyApiEntry.Run']
    if value_probe.LAUNCHER.exists():
        cmd = [str(value_probe.LAUNCHER), '--kind', 'engine-cpu', 'timeout', '600', *cmd]
    with (out / 'engine.log').open('w') as log:
        code = subprocess.run(cmd, env={**os.environ, VARIABLE: str(capture)}, stdout=log, stderr=subprocess.STDOUT).returncode
    expected = value_probe.read_values(value_probe.reference_dir(PROBE) / value_probe.VALUES)
    try:
        actual = value_probe.read_values(capture / value_probe.VALUES)
    except (OSError, ValueError) as error:
        print(f'prefabdirtyapi: no complete engine capture ({error}); engine exit {code}; log {out}/engine.log')
        return 1
    failures, residual = 0, 0
    for key in sorted(expected.keys() | actual.keys()):
        if expected.get(key) == actual.get(key):
            continue
        reason = known.get(key)
        print(f'{"known" if reason else "DIFF"} {key}\n  expected: {expected.get(key)!r}\n  actual:   {actual.get(key)!r}')
        if reason:
            residual += 1
        else:
            failures += 1
    matched = sum(1 for k in expected if expected[k] == actual.get(k))
    print(f'prefabdirtyapi: {matched}/{len(expected)} values match, {failures} failures, {residual} known residuals; engine exit {code}; logs {out}')
    return 1 if failures or code else 0


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('mode', choices=('record', 'publish', 'gate'))
    parser.add_argument('labels', nargs='*')
    parser.add_argument('--label', default=f'check-{time.time_ns()}')
    args = parser.parse_args()
    if any(Path(label).name != label or label in ('.', '..') for label in (args.label, *args.labels)):
        parser.error('labels must be single directory names')
    if args.mode == 'record':
        return record(args.label)
    if args.mode == 'publish':
        roots = [run_root(PROBE, label) for label in args.labels]
        captures = [r / 'capture' for r in roots]
        names = lambda _: [value_probe.VALUES]
        def write(target, first):
            target.mkdir(parents=True)
            (target / value_probe.VALUES).write_bytes((first / value_probe.VALUES).read_bytes())
            print('published', target)
        for capture, root in zip(captures, roots):
            (capture / editor_runner.RESULT).write_bytes((root / editor_runner.RESULT).read_bytes())
        return editor_runner.publish(captures, value_probe.reference_dir(PROBE), names, write,
                                     complete=[editor_runner.jsonl_complete()], gpu=False)
    return gate(args.label)


if __name__ == '__main__':
    sys.exit(main())
