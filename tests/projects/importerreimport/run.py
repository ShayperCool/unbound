#!/usr/bin/env python3
"""Record and verify TextureImporter/ModelImporter reimports, AssetDatabase.Refresh/ImportAsset, and ShaderUtil messages."""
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

BASE = [
    (PROBE.parent / 'lifecycle', ('Packages', 'ProjectSettings')),
]
OUT_VAR = 'IMPORTER_REIMPORT_OUT'
ENTRY_CS = (
    'using UnityEditor;\n'
    'public static class ImporterReimportEntry {\n'
    '    [InitializeOnLoadMethod]\n'
    '    static void Boot() => EditorApplication.delayCall += () => { try { ImporterReimportProbe.Record(); } finally { EditorApplication.Exit(0); } };\n'
    '}\n'
)


def record(label):
    out = run_root(PROBE, label)
    project = value_probe.assemble(PROBE, out, BASE)
    capture = out / 'capture'
    capture.mkdir(parents=True)
    job = editor_runner.EditorJob(project, out / 'editor.log', out,
                                  ['-executeMethod', 'ImporterReimportProbe.RecordAndExit'],
                                  batch=True, graphics=True, env={OUT_VAR: str(capture)},
                                  timeout=600, label=f'importerreimport-{label}')
    print(editor_runner.summary(editor_runner.run(job)))
    problem = editor_runner.result_problem(out, gpu=True) or editor_runner.jsonl_complete()(capture)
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
                                 names, write, complete=[editor_runner.jsonl_complete()], gpu=True)


def gate(label):
    out = run_root(PROBE, label)
    project = value_probe.assemble(PROBE, out, BASE)
    capture = out / 'engine'
    capture.mkdir(parents=True)
    (project / 'Assets/Editor/ImporterReimportEntry.cs').write_text(ENTRY_CS)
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
        print(f'importerreimport: no complete engine capture ({error}); engine exit {code}; log {out}/engine.log')
        return 1
    failures = 0
    matched = 0
    for key, exp in expected.items():
        if key not in actual:
            print(f'FAIL {key}: missing (expected {exp!r})')
            failures += 1
        elif isinstance(exp, (int, float)) and not isinstance(exp, bool) and isinstance(actual[key], (int, float)) and not isinstance(actual[key], bool):
            if abs(exp - actual[key]) > 1e-4:
                print(f'FAIL {key}: expected {exp!r}, got {actual[key]!r}')
                failures += 1
            else:
                matched += 1
        elif actual[key] != exp:
            print(f'FAIL {key}: expected {exp!r}, got {actual[key]!r}')
            failures += 1
        else:
            matched += 1
    for key in sorted(set(actual) - set(expected)):
        print(f'FAIL {key}: extra ({actual[key]!r})')
        failures += 1
    print(f'importerreimport: {matched}/{len(expected)} values match, {failures} failures; engine exit {code}; logs {out}')
    return 0 if failures == 0 and code == 0 else 1


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('mode', choices=['record', 'publish', 'gate'])
    parser.add_argument('labels', nargs='*')
    parser.add_argument('--label')
    args = parser.parse_args()
    if args.mode == 'record':
        return record(args.label or f'rec-{time.time_ns()}')
    if args.mode == 'publish':
        if len(args.labels) < 2:
            parser.error('publish needs at least two capture labels')
        return publish(args.labels)
    return gate(args.label or f'check-{time.time_ns()}')


if __name__ == '__main__':
    raise SystemExit(main())
