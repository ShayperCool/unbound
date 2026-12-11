#!/usr/bin/env python3
"""Record independent Editor captures or verify humanoid motion curves and Avatar auto-mapping parity.

    run.py create                                   author clips, controllers, and Probe.unity in the Editor
    run.py native --label L                         record with the Unity Editor (GPU)
    run.py engine --label L                         record with Unbound
    run.py publish L1 L2                            two byte-identical native captures become
                                                    Reference/unity-<release>.jsonl
    run.py check                                    run Unbound and compare against the reference
"""
import argparse
import json
import math
import os
from pathlib import Path
import shutil
import subprocess
import sys
import time

ROOT = Path(__file__).resolve().parent
REPO = ROOT.parents[2]
sys.path.insert(0, str(REPO / 'tests'))
import editor_runner
from probe_paths import reference_file, run_root

WORK = run_root(ROOT, 'runs')
HEAVY = Path.home() / '.cache/compat/with-heavy-job'
OUT = 'values.jsonl'
FLOAT_TOL = 2e-4
QUAT_FIELDS = {'rootRot', 'deltaRot', 'hipsRot'}
VEC_FIELDS = {'avgSpeed', 'rootPos', 'deltaPos', 'vel', 'angVel', 'pivotPos', 'hipsPos', 'headPos', 'lhandPos', 'lfootPos'}
SCALAR_FLOAT_FIELDS = {'avgAngSpeed', 'apparentSpeed', 'pivotWeight', 'humanScale', 'leftFootH', 'rightFootH'}


def check_label(label):
    if not label or Path(label).name != label or label in ('.', '..'):
        raise SystemExit(f'invalid label {label!r}')
    return label


def project_at(out):
    project = out / 'project'
    if out.exists():
        raise SystemExit(f'refusing to overwrite {out}')
    for folder in ('Assets', 'Packages', 'ProjectSettings'):
        shutil.copytree(ROOT / folder, project / folder)
    return project


def create():
    out = WORK / f'create-{time.time_ns()}'
    project = project_at(out)
    job = editor_runner.EditorJob(project, out / 'editor.log', out, ['-quit', '-executeMethod', 'ProbeRunner.Create'],
                                  batch=True, graphics=True, timeout=600, label='humanmotionavatar-create')
    result = editor_runner.run(job)
    print(editor_runner.summary(result))
    code = int(result.get('exit_code') != 0 or bool(result.get('forced_exit')))
    if code == 0:
        # Copy back generated clips, controllers, scene, and metas without touching AutoMap*.fbx.meta.
        res_src = project / 'Assets/Resources'
        res_dst = ROOT / 'Assets/Resources'
        for ext in ('*.anim', '*.anim.meta', '*.controller', '*.controller.meta'):
            for p in res_src.glob(ext):
                shutil.copyfile(p, res_dst / p.name)
        for rel in ('Assets/Scenes/Probe.unity', 'Assets/Scenes/Probe.unity.meta',
                    'ProjectSettings/EditorBuildSettings.asset'):
            src = project / rel
            if src.is_file():
                dst = ROOT / rel
                dst.parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(src, dst)
        for p in (project / 'Assets').rglob('*.cs.meta'):
            rel = p.relative_to(project)
            shutil.copyfile(p, ROOT / rel)
        for d in ('Editor.meta', 'Resources.meta', 'Scenes.meta', 'Scripts.meta'):
            src = project / 'Assets' / d
            if src.is_file():
                shutil.copyfile(src, ROOT / 'Assets' / d)
    return code


def native(label):
    out = WORK / check_label(label)
    project = project_at(out)
    values = out / OUT
    job = editor_runner.EditorJob(project, out / 'editor.log', out, ['-executeMethod', 'ProbeRunner.Record'],
                                  batch=True, graphics=True, env={'HUMAN_MOTION_AVATAR_OUT': str(values)},
                                  progress_files=[values], progress_timeout=240, timeout=600,
                                  label=f'humanmotionavatar-{label}')
    result = editor_runner.run(job)
    print(editor_runner.summary(result))
    return int(result.get('exit_code') != 0 or bool(result.get('forced_exit')) or not values.is_file())


def engine(label):
    out = WORK / check_label(label)
    project = project_at(out)
    values = out / OUT
    cli = os.environ.get('UNBOUND_CLI') or os.environ.get('UNBOUND') or str(REPO / 'target/release/unbound')
    env = dict(os.environ, HUMAN_MOTION_AVATAR_OUT=str(values))
    command = [str(HEAVY), '--kind', 'engine-gpu', 'timeout', '300', cli, 'run', '-p', str(project),
               '--no-watch', '--frames', '10', '--size', '128x128']
    with (out / 'engine.log').open('w') as log:
        code = subprocess.run(command, cwd=REPO, env=env, stdout=log, stderr=subprocess.STDOUT).returncode
    print('engine exit', code, 'log', out / 'engine.log')
    return code or int(not values.is_file())


def load_rows(path):
    records = {}
    for line in Path(path).read_text().splitlines():
        if not line.strip():
            continue
        row = json.loads(line)
        key = row['case']
        if key in records:
            raise ValueError(f'duplicate case {key!r} in {path}')
        records[key] = row
    if records.get('complete', {}).get('value') != 1:
        raise ValueError(f'incomplete capture {path}')
    return records


def publish(labels):
    if len(labels) < 2:
        sys.exit('publishing needs two independent repeats')
    labels = [check_label(label) for label in labels]

    def write(target, first):
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(first / OUT, target)

    return editor_runner.publish([WORK / label for label in labels], reference_file(ROOT, 'jsonl'),
                                 lambda directory: [OUT], write,
                                 complete=[editor_runner.jsonl_complete(OUT, {'case': 'complete', 'value': 1})])


def close(a, b, tol=FLOAT_TOL):
    return abs(float(a) - float(b)) <= tol


def values_match(field, rval, cval):
    if field in SCALAR_FLOAT_FIELDS:
        return close(rval, cval)
    if field in VEC_FIELDS:
        return len(rval) == len(cval) and all(close(a, b) for a, b in zip(rval, cval))
    if field in QUAT_FIELDS:
        if len(rval) != 4 or len(cval) != 4:
            return False
        same = all(close(a, b) for a, b in zip(rval, cval))
        neg = all(close(a, -b) for a, b in zip(rval, cval))
        return same or neg
    return rval == cval


def compare(ref_path, cand_path):
    ref = load_rows(ref_path)
    cand = load_rows(cand_path)
    matched = 0
    total = 0
    diffs = []
    for key in sorted(set(ref) | set(cand)):
        if key == 'complete':
            continue
        if key not in ref:
            diffs.append(f'EXTRA {key}')
            continue
        if key not in cand:
            diffs.append(f'MISSING {key}')
            continue
        rrow, crow = ref[key], cand[key]
        for field in sorted((set(rrow) | set(crow)) - {'case'}):
            total += 1
            if field not in rrow:
                diffs.append(f'{key}.{field}: EXTRA {crow[field]!r}')
            elif field not in crow:
                diffs.append(f'{key}.{field}: MISSING (ref={rrow[field]!r})')
            elif values_match(field, rrow[field], crow[field]):
                matched += 1
            else:
                diffs.append(f'{key}.{field}: ref={rrow[field]!r} got={crow[field]!r}')
    print(f'humanmotionavatar: {matched}/{total} values match; {len(diffs)} differ')
    for d in diffs:
        print(' ', d)
    return int(bool(diffs))


def check():
    label = f'check-{time.time_ns()}'
    code = engine(label)
    if code:
        return code
    return compare(reference_file(ROOT, 'jsonl'), WORK / label / OUT)


def main():
    p = argparse.ArgumentParser()
    sub = p.add_subparsers(dest='cmd', required=True)
    sub.add_parser('create')
    n = sub.add_parser('native')
    n.add_argument('--label', required=True)
    e = sub.add_parser('engine')
    e.add_argument('--label', required=True)
    pub = sub.add_parser('publish')
    pub.add_argument('labels', nargs='+')
    sub.add_parser('check')
    args = p.parse_args()
    if args.cmd == 'create':
        return create()
    if args.cmd == 'native':
        return native(args.label)
    if args.cmd == 'engine':
        return engine(args.label)
    if args.cmd == 'publish':
        return publish(args.labels)
    if args.cmd == 'check':
        return check()
    return 2


if __name__ == '__main__':
    sys.exit(main())
