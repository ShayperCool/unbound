#!/usr/bin/env python3
"""Record and verify TextureImporter.spritesheet/textureFormat, AssetDatabase.GetAssetDependencyHash/GetAllLabels, EditorUtility.SaveBuildPanel/OpenWithDefaultApp, and AssetImporterEditor.DrawPreview."""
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
    (PROBE.parent / 'assetdependencies', (
        'Assets/Deps', 'Assets/Deps.meta',
        'Assets/Scripts.meta', 'Assets/Scripts/DepData.cs', 'Assets/Scripts/DepData.cs.meta',
        'Assets/Scripts/DepBehaviour.cs', 'Assets/Scripts/DepBehaviour.cs.meta',
        'Packages', 'ProjectSettings',
    )),
    (PROBE.parent / 'importerserialized', (
        'Assets/Tex', 'Assets/Tex.meta',
    )),
]
OUT_VAR = 'ASSETDB_TEXTURE_REST_OUT'
ENTRY_CS = (
    'using UnityEditor;\n'
    'public static class AssetDbTextureRestEntry {\n'
    '    [InitializeOnLoadMethod]\n'
    '    static void Boot() => EditorApplication.delayCall += () => { try { AssetDbTextureRestProbe.Record(); } finally { EditorApplication.Exit(0); } };\n'
    '}\n'
)


def record(label):
    out = run_root(PROBE, label)
    project = value_probe.assemble(PROBE, out, BASE)
    capture = out / 'capture'
    capture.mkdir(parents=True)
    job = editor_runner.EditorJob(project, out / 'editor.log', out,
                                  ['-executeMethod', 'AssetDbTextureRestProbe.RecordAndExit'],
                                  batch=True, graphics=False, env={OUT_VAR: str(capture)},
                                  timeout=600, label=f'assetdbtexturerest-{label}')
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
    project = value_probe.assemble(PROBE, out, BASE)
    capture = out / 'engine'
    capture.mkdir(parents=True)
    (project / 'Assets/Editor/AssetDbTextureRestEntry.cs').write_text(ENTRY_CS)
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
        print(f'assetdbtexturerest: no complete engine capture ({error}); engine exit {code}; log {out}/engine.log')
        return 1
    failures = 0
    for key in sorted(expected.keys() | actual.keys()):
        if expected.get(key) == actual.get(key):
            continue
        print(f'DIFF {key}\n  expected: {expected.get(key)!r}\n  actual:   {actual.get(key)!r}')
        failures += 1
    matched = sum(1 for k in expected if expected[k] == actual.get(k))
    print(f'assetdbtexturerest: {matched}/{len(expected)} values match, {failures} failures; engine exit {code}; logs {out}')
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
        return publish(args.labels)
    return gate(args.label)


if __name__ == '__main__':
    sys.exit(main())
