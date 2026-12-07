#!/usr/bin/env python3
"""Live reload semantics of Lightmapping.lightingDataAsset and SetLightingDataAssetForScene.

    run.py create             # authoring: the Editor creates and bakes SceneA and SceneB
    run.py native --label L   # an Editor capture (Edit mode)
    run.py publish L1 L2      # two identical captures -> Reference/unity-<version>/values.jsonl
    run.py engine --label L   # Unbound (unbound test, Edit mode)
    run.py compare --candidate FILE
    run.py check              # engine run + compare
"""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys

PROBE = Path(__file__).resolve().parent
REPO = PROBE.parents[2]
sys.path.insert(0, str(REPO/'tests'))
import editor_runner  # noqa: E402
from probe_paths import editor_path, private_label, project_copy, reference_root, run_root  # noqa: E402

WORK = run_root(PROBE, 'lightingdatasetter')
HEAVY = Path.home()/'.cache/compat/with-heavy-job'
OUT = 'values.jsonl'


def reference():
    return reference_root(PROBE)/OUT


def editor(out, method, env, label, graphics=True, progress=None):
    job = editor_runner.EditorJob(out/'project', out/'editor.log', out, ['-executeMethod', method],
                                  batch=True, graphics=graphics, env=env,
                                  progress_files=[progress] if progress else [],
                                  progress_timeout=1200 if progress else None, timeout=2400,
                                  label='lightingdatasetter-'+label)
    result = editor_runner.run(job)
    print(editor_runner.summary(result))
    return int(result.get('exit_code') != 0 or bool(result.get('forced_exit')))


def create():
    scenes = PROBE/'Assets/Scenes'
    if scenes.exists():
        sys.exit(f'refusing to overwrite {scenes}')
    out = WORK/private_label('create')
    project_copy(PROBE, out/'project', package_cache=False)
    tools = str(editor_path().parent/'Data/Tools')
    env = {'LD_LIBRARY_PATH': tools + (':' + os.environ['LD_LIBRARY_PATH'] if os.environ.get('LD_LIBRARY_PATH') else '')}
    if editor(out, 'LightingDataSetterSetup.Create', env, 'create', graphics=True):
        return 1
    shutil.copytree(out/'project/Assets/Scenes', scenes)
    shutil.copy2(out/'project/Assets/Scenes.meta', PROBE/'Assets/Scenes.meta')
    return 0


def native(label):
    out = WORK/label
    if out.exists():
        sys.exit(f'refusing to overwrite {out}')
    project_copy(PROBE, out/'project', package_cache=False)
    env = {'LIGHTING_DATA_SETTER_OUT': str(out/OUT)}
    code = editor(out, 'LightingDataSetterRecord.Record', env, label, graphics=False, progress=out/OUT)
    return code or int(not (out/OUT).is_file())


def rows(path):
    result = {}
    for line in Path(path).read_text().splitlines():
        row = json.loads(line)
        if row['key'] in result:
            raise ValueError(f'duplicate key {row["key"]} in {path}')
        result[row['key']] = row['value']
    if result.get('complete') != '1':
        raise ValueError(f'incomplete capture {path}')
    return result


def engine(label):
    out = WORK/label
    if out.exists():
        sys.exit(f'refusing to overwrite {out}')
    project = project_copy(PROBE, out/'project')
    cli = os.environ.get('UNBOUND_CLI') or os.environ.get('UNBOUND') or str(REPO/'target/release/unbound')
    env = dict(os.environ, LIGHTING_DATA_SETTER_OUT=str(out/OUT), LIGHTING_DATA_SETTER_AUTO='1')
    command = [str(HEAVY), '--kind', 'engine-cpu', 'timeout', '600', cli, 'test', '-p', str(project),
               '--platform', 'EditMode']
    with (out/'engine.log').open('w') as log:
        code = subprocess.run(command, cwd=REPO, env=env, stdout=log, stderr=subprocess.STDOUT).returncode
    print('engine exit', code, 'log', out/'engine.log')
    if code or not (out/OUT).is_file():
        return code or 1
    rows(out/OUT)
    return 0


def publish(labels):
    if len(labels) < 2:
        sys.exit('publishing needs two independent repeats')
    captures = [(WORK/label/OUT).read_bytes() for label in labels]
    for label in labels:
        rows(WORK/label/OUT)
    if any(capture != captures[0] for capture in captures):
        sys.exit('the repeats differ; not publishing')
    target = reference()
    if target.exists():
        sys.exit(f'refusing to overwrite reference: {target}')
    target.parent.mkdir(parents=True, exist_ok=True)
    target.write_bytes(captures[0])
    return 0


def compare(candidate):
    expected, actual = rows(reference()), rows(candidate)
    failed = 0
    for key in sorted(expected.keys() | actual.keys()):
        if expected.get(key) != actual.get(key):
            print('FAIL', key, 'expected', repr(expected.get(key)), 'actual', repr(actual.get(key)))
            failed += 1
    matched = sum(actual.get(key) == value for key, value in expected.items())
    print(f'lightingdatasetter: {matched}/{len(expected)} records match; {failed} differ')
    return int(failed != 0)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('mode', choices=['create', 'native', 'engine', 'publish', 'compare', 'check'])
    parser.add_argument('labels', nargs='*')
    parser.add_argument('--label')
    parser.add_argument('--candidate', type=Path)
    args = parser.parse_args()
    labels = args.labels + ([args.label] if args.label else [])
    if any(Path(label).name != label or label in ('.', '..') for label in labels):
        sys.exit('labels are plain names')
    if args.mode == 'create':
        return create()
    if args.mode == 'native':
        return native(labels[0] if labels else private_label('native'))
    if args.mode == 'engine':
        return engine(labels[0] if labels else private_label('engine'))
    if args.mode == 'publish':
        return publish(labels)
    if args.mode == 'compare':
        return compare(args.candidate)
    label = private_label('check')
    code = engine(label)
    return code or compare(WORK/label/OUT)


if __name__ == '__main__':
    sys.exit(main())
