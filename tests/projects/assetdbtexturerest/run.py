#!/usr/bin/env python3
"""Record and verify TextureImporter.spritesheet/textureFormat, AssetDatabase.GetAssetDependencyHash/GetAllLabels, EditorUtility.SaveBuildPanel/OpenWithDefaultApp, and AssetImporterEditor.DrawPreview."""
import argparse
import json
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


def _merge_target_hash(capture, android_capture):
    main_rows = value_probe.read_values(capture / value_probe.VALUES)
    android_rows = value_probe.read_values(android_capture / value_probe.VALUES)
    plain_std = main_rows.pop('depHash/initialPlain')
    text_std = main_rows.pop('depHash/initialText')
    plain_and = android_rows['plainHash']
    text_and = android_rows['textHash']
    main_rows['assetdb/depHash/targetPlatform'] = (
        f'texChangesOnTarget={plain_and != plain_std};textChangesOnTarget={text_and != text_std}'
    )
    lines = [json.dumps({'k': k, 'v': v}, ensure_ascii=False) for k, v in main_rows.items()]
    lines.append(json.dumps({'k': 'complete', 'v': True}))
    (capture / value_probe.VALUES).write_text('\n'.join(lines) + '\n', encoding='utf-8')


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

    android_out = out / 'android'
    android_project = value_probe.assemble(PROBE, android_out, BASE)
    android_capture = android_out / 'capture'
    android_capture.mkdir(parents=True)
    android_job = editor_runner.EditorJob(
        android_project, android_out / 'editor.log', android_out,
        ['-buildTarget', 'Android', '-executeMethod', 'AssetDbTextureRestProbe.RecordAndExit'],
        batch=True, graphics=False,
        env={OUT_VAR: str(android_capture), 'ASSETDB_TEXTURE_REST_TARGET_ONLY': '1'},
        timeout=600, label=f'assetdbtexturerest-{label}-android',
    )
    print(editor_runner.summary(editor_runner.run(android_job)))
    android_problem = editor_runner.result_problem(android_out, gpu=False) or editor_runner.jsonl_complete()(android_capture)
    if android_problem:
        raise SystemExit(f'{android_out}: {android_problem}')

    _merge_target_hash(capture, android_capture)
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


def _run_engine(project, capture, out_dir, target, extra_env=None):
    capture.mkdir(parents=True)
    (project / 'Assets/Editor/AssetDbTextureRestEntry.cs').write_text(ENTRY_CS)
    cmd = [value_probe.engine_cli(), 'test', '-p', str(project), '--target', target, '--platform', 'EditMode',
           '--results', str(out_dir / 'results.xml')]
    env = {**os.environ, OUT_VAR: str(capture), **(extra_env or {})}
    if value_probe.LAUNCHER.exists():
        cmd = [str(value_probe.LAUNCHER), '--kind', 'engine-cpu', 'timeout', '300', *cmd]
    with (out_dir / 'engine.log').open('w') as log:
        return subprocess.run(cmd, env=env, stdout=log, stderr=subprocess.STDOUT).returncode


def gate(label):
    out = run_root(PROBE, label)
    project = value_probe.assemble(PROBE, out, BASE)
    capture = out / 'engine'
    code = _run_engine(project, capture, out, 'Standalone')

    android_out = out / 'android'
    android_project = value_probe.assemble(PROBE, android_out, BASE)
    android_capture = android_out / 'engine'
    android_code = _run_engine(android_project, android_capture, android_out, 'Android',
                               extra_env={'ASSETDB_TEXTURE_REST_TARGET_ONLY': '1'})

    expected = value_probe.read_values(value_probe.reference_dir(PROBE) / value_probe.VALUES)
    try:
        _merge_target_hash(capture, android_capture)
        actual = value_probe.read_values(capture / value_probe.VALUES)
    except (OSError, ValueError, KeyError) as error:
        print(f'assetdbtexturerest: no complete engine capture ({error}); engine exit {(code, android_code)}; log {out}/engine.log')
        return 1
    failures = 0
    for key in sorted(expected.keys() | actual.keys()):
        if expected.get(key) == actual.get(key):
            continue
        print(f'DIFF {key}\n  expected: {expected.get(key)!r}\n  actual:   {actual.get(key)!r}')
        failures += 1
    matched = sum(1 for k in expected if expected[k] == actual.get(k))
    print(f'assetdbtexturerest: {matched}/{len(expected)} values match, {failures} failures; engine exit {(code, android_code)}; logs {out}')
    return 1 if failures or code or android_code else 0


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
