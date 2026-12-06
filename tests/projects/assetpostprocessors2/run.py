#!/usr/bin/env python3
"""Record and verify AssetPostprocessor callbacks, ordering, descriptions, layered textures,
OnPreprocessAsset across asset kinds, and preprocessor .meta persistence."""
import argparse
import os
from pathlib import Path
import shutil
import subprocess
import sys
import time

PROBE = Path(__file__).resolve().parent
sys.path.insert(0, str(PROBE.parents[1]))
sys.dont_write_bytecode = True
import editor_runner  # noqa: E402
import value_probe  # noqa: E402
from probe_paths import run_root  # noqa: E402

BASE = [
    (PROBE.parent / 'lifecycle', ('ProjectSettings',)),
]
FONT_SRC = PROBE.parent / 'textcore' / 'Assets' / 'SubsetFonts' / 'TextCoreNoCaps.ttf'
OUT_VAR = 'ASSET_POSTPROCESSORS2_OUT'
ENTRY_CS = (
    'using UnityEditor;\n'
    'public static class Postprocessor2Entry {\n'
    '    [InitializeOnLoadMethod]\n'
    '    static void Boot() => EditorApplication.delayCall += () => { try { Postprocessor2Probe.Record(); } finally { EditorApplication.Exit(0); } };\n'
    '}\n'
)


def stage_project(out):
    project = value_probe.assemble(PROBE, out, BASE)
    # Copy reusable font asset into Assets/Misc/Sample.ttf (keeps repo small)
    dst = project / 'Assets' / 'Misc' / 'Sample.ttf'
    dst.parent.mkdir(parents=True, exist_ok=True)
    shutil.copy2(FONT_SRC, dst)
    # Write Packages/manifest.json referencing the embedded test package
    (project / 'Packages').mkdir(parents=True, exist_ok=True)
    (project / 'Packages' / 'manifest.json').write_text(
        '{\n  "dependencies": {\n    "com.unity.modules.jsonserialize": "1.0.0",\n    "com.unbound.testpkg": "file:com.unbound.testpkg"\n  }\n}\n'
    )
    return project


def record(label):
    out = run_root(PROBE, label)
    project = stage_project(out)
    capture = out / 'capture'
    capture.mkdir(parents=True)
    job = editor_runner.EditorJob(project, out / 'editor.log', out,
                                  ['-executeMethod', 'Postprocessor2Probe.RecordAndExit'],
                                  batch=True, graphics=False, env={OUT_VAR: str(capture)},
                                  timeout=600, label=f'assetpostprocessors2-{label}')
    print(editor_runner.summary(editor_runner.run(job)))
    problem = editor_runner.result_problem(out, gpu=False) or editor_runner.jsonl_complete()(capture)
    if problem:
        raise SystemExit(f'{out}: {problem}')
    print('captured', capture)
    return 0


def publish(labels):
    roots = [run_root(PROBE, label) for label in labels]
    captures = [r / 'capture' for r in roots]
    names = lambda _: [value_probe.VALUES]

    def write(target, first):
        target.mkdir(parents=True)
        (target / value_probe.VALUES).write_bytes((first / value_probe.VALUES).read_bytes())
        print('published', target)

    for capture, root in zip(captures, roots):
        (capture / editor_runner.RESULT).write_bytes((root / editor_runner.RESULT).read_bytes())
    return editor_runner.publish(captures, value_probe.reference_dir(PROBE),
                                 names, write, complete=[editor_runner.jsonl_complete()], gpu=False)


def gate(label):
    out = run_root(PROBE, label)
    project = stage_project(out)
    capture = out / 'engine'
    capture.mkdir(parents=True)
    (project / 'Assets/Editor/Postprocessor2Entry.cs').write_text(ENTRY_CS)
    cmd = [value_probe.engine_cli(), 'test', '-p', str(project), '--platform', 'EditMode',
           '--results', str(out / 'results.xml')]
    env = {**os.environ, OUT_VAR: str(capture)}
    if value_probe.LAUNCHER.exists():
        cmd = [str(value_probe.LAUNCHER), '--kind', 'engine-cpu', 'timeout', '300', *cmd]
    with (out / 'engine.log').open('w') as log:
        code = subprocess.run(cmd, env=env, stdout=log, stderr=subprocess.STDOUT).returncode
    expected = value_probe.read_values(value_probe.reference_dir(PROBE) / value_probe.VALUES)
    try:
        actual = value_probe.read_values(capture / value_probe.VALUES)
    except (OSError, ValueError) as error:
        print(f'assetpostprocessors2: no complete engine capture ({error}); engine exit {code}; log {out}/engine.log')
        return 1
    failures = 0
    matched = 0
    for key in sorted(expected.keys() | actual.keys()):
        if expected.get(key) == actual.get(key):
            matched += 1
            continue
        print(f'DIFF {key}\n  expected: {expected.get(key)!r}\n  actual:   {actual.get(key)!r}')
        failures += 1
    print(f'assetpostprocessors2: {matched}/{len(expected)} values match, {failures} failures; engine exit {code}; logs {out}')
    return 1 if failures or code else 0


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('mode', choices=('record', 'publish', 'gate'))
    parser.add_argument('labels', nargs='*')
    parser.add_argument('--label', default=f'check-{time.time_ns()}')
    args = parser.parse_intermixed_args()
    if any(not l or Path(l).name != l or l in ('.', '..') for l in (args.label, *args.labels)):
        parser.error('labels must be single directory names')
    if args.mode == 'record':
        return record(args.label)
    if args.mode == 'publish':
        if len(args.labels) < 2:
            parser.error('publish needs at least two capture labels')
        return publish(args.labels)
    return gate(args.label)


if __name__ == '__main__':
    sys.exit(main())
