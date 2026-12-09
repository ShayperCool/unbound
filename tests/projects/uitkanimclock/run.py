#!/usr/bin/env python3
"""Record independent Editor captures or verify UI Toolkit animation clock and UpdateAnimations parity.

    run.py create                                   author Assets/Scenes/Probe.unity in the Editor
    run.py native --label L                         record with the Unity Editor (GPU)
    run.py engine --label L                         record with Unbound
    run.py publish L1 L2                            two byte-identical native captures become
                                                    Reference/unity-<release>.jsonl
    run.py check                                    run Unbound and compare against the reference
"""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import time

ROOT = Path(__file__).resolve().parent
REPO = ROOT.parents[2]
sys.path.insert(0, str(REPO/'tests'))
import editor_runner
from probe_paths import reference_file, run_root

WORK = run_root(ROOT, 'runs')
HEAVY = Path.home()/'.cache/compat/with-heavy-job'
OUT = 'values.jsonl'
FLOAT_TOL = 1e-5
FLOAT_FIELDS = {'scale', 'opacity'}


def check_label(label):
    if not label or Path(label).name != label or label in ('.', '..'):
        raise SystemExit(f'invalid label {label!r}')
    return label


def project_at(out):
    project = out/'project'
    if out.exists():
        raise SystemExit(f'refusing to overwrite {out}')
    for folder in ('Assets', 'Packages', 'ProjectSettings'):
        shutil.copytree(ROOT/folder, project/folder)
    return project


def create():
    out = WORK/f'create-{time.time_ns()}'
    project = project_at(out)
    job = editor_runner.EditorJob(project, out/'editor.log', out, ['-quit', '-executeMethod', 'ProbeRunner.Create'],
                                  batch=True, graphics=True, timeout=600, label='uitkanimclock-create')
    result = editor_runner.run(job)
    print(editor_runner.summary(result))
    code = int(result.get('exit_code') != 0 or bool(result.get('forced_exit')))
    if code == 0:
        shutil.rmtree(ROOT/'Assets')
        shutil.copytree(project/'Assets', ROOT/'Assets')
        shutil.copyfile(project/'ProjectSettings'/'EditorBuildSettings.asset',
                        ROOT/'ProjectSettings'/'EditorBuildSettings.asset')
    return code


def native(label):
    out = WORK/check_label(label)
    project = project_at(out)
    values = out/OUT
    job = editor_runner.EditorJob(project, out/'editor.log', out, ['-executeMethod', 'ProbeRunner.Record'],
                                  batch=True, graphics=True, env={'UITK_ANIM_CLOCK_OUT': str(values)},
                                  progress_files=[values], progress_timeout=240, timeout=600,
                                  label=f'uitkanimclock-{label}')
    result = editor_runner.run(job)
    print(editor_runner.summary(result))
    return int(result.get('exit_code') != 0 or bool(result.get('forced_exit')) or not values.is_file())


def engine(label):
    out = WORK/check_label(label)
    project = project_at(out)
    values = out/OUT
    cli = os.environ.get('UNBOUND_CLI') or os.environ.get('UNBOUND') or str(REPO/'target/release/unbound')
    env = dict(os.environ, UITK_ANIM_CLOCK_OUT=str(values))
    command = [str(HEAVY), '--kind', 'engine-gpu', 'timeout', '300', cli, 'run', '-p', str(project),
               '--no-watch', '--frames', '120', '--size', '128x128']
    with (out/'engine.log').open('w') as log:
        code = subprocess.run(command, cwd=REPO, env=env, stdout=log, stderr=subprocess.STDOUT).returncode
    print('engine exit', code, 'log', out/'engine.log')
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
        shutil.copyfile(first/OUT, target)

    return editor_runner.publish([WORK/label for label in labels], reference_file(ROOT, 'jsonl'),
                                 lambda directory: [OUT], write,
                                 complete=[editor_runner.jsonl_complete(OUT, {'case': 'complete', 'value': 1})])


def values_match(field, rval, cval):
    if type(rval) is bool or type(cval) is bool:
        return type(rval) is type(cval) and rval == cval
    if field in FLOAT_FIELDS:
        if isinstance(rval, (int, float)) and isinstance(cval, (int, float)):
            return abs(float(rval) - float(cval)) <= FLOAT_TOL
        return False
    return type(rval) is type(cval) and rval == cval


def compare(ref_path, cand_path):
    ref_map = load_rows(ref_path)
    cand_map = load_rows(cand_path)
    total = 0
    matched = 0
    failed = 0
    for key, rrow in ref_map.items():
        if key not in cand_map:
            print(f'MISSING {key}')
            failed += 1
            total += 1
            continue
        crow = cand_map[key]
        for field, rval in rrow.items():
            if field == 'case':
                continue
            total += 1
            if field not in crow:
                print(f'MISSING {key}.{field}: ref={rval!r}')
                failed += 1
                continue
            cval = crow[field]
            if values_match(field, rval, cval):
                matched += 1
            else:
                print(f'DIFF {key}.{field}: ref={rval!r} cand={cval!r}')
                failed += 1
        for field in crow:
            if field == 'case' or field in rrow:
                continue
            print(f'EXTRA {key}.{field}: cand={crow[field]!r}')
            failed += 1
            total += 1
    for key in cand_map:
        if key not in ref_map:
            print(f'EXTRA {key}')
            failed += 1
            total += 1
    print(f'uitkanimclock: {matched}/{total} values match; {failed} differ')
    return int(failed != 0)


def check():
    label = f'check-{time.time_ns()}'
    code = engine(label)
    if code:
        return code
    return compare(reference_file(ROOT, 'jsonl'), WORK/label/OUT)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    sub = p.add_subparsers(dest='cmd', required=True)
    sub.add_parser('create')
    n = sub.add_parser('native')
    n.add_argument('--label', required=True)
    e = sub.add_parser('engine')
    e.add_argument('--label', required=True)
    pub = sub.add_parser('publish')
    pub.add_argument('labels', nargs='+')
    sub.add_parser('check')
    a = p.parse_args()
    if a.cmd == 'create':
        sys.exit(create())
    if a.cmd == 'native':
        sys.exit(native(a.label))
    if a.cmd == 'engine':
        sys.exit(engine(a.label))
    if a.cmd == 'publish':
        sys.exit(publish(a.labels))
    sys.exit(check())


if __name__ == '__main__':
    main()
