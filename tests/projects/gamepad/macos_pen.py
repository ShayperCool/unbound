#!/usr/bin/env python3
"""Record, publish, or check macOS legacy Pen API behavior."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import sys
import time

ROOT = Path(__file__).resolve().parent
REPO = ROOT.parents[2]
sys.path.insert(0, str(REPO / 'tests'))
import macos_editor  # noqa: E402
from probe_paths import project_copy, run_root, unity_version  # noqa: E402
from rumble_and_joystick import compare  # noqa: E402

RELEASE = '6000.0.71f1'
REFERENCE = ROOT / 'Reference' / f'unity-{RELEASE}' / 'macos-pen.jsonl'
LAUNCHER = Path.home() / '.cache/compat/with-heavy-job'
OUT = 'macos-pen.jsonl'


def load(path):
    records = [json.loads(line) for line in Path(path).read_text().splitlines() if line.strip()]
    for required in ('tablet-down', 'tablet-drag', 'tablet-up'):
        rows = [r for r in records if r.get('case') == required]
        if not rows or not rows[0].get('ok'):
            raise RuntimeError(f'{required} dispatch failed in {path}')
    during = [r for r in records if r.get('case') == 'during-contact']
    if not during or not during[0].get('downReceived'):
        raise RuntimeError(f'tablet down event was not positively received in {path}')
    after = [r for r in records if r.get('case') == 'after-release']
    if not after or not after[0].get('upReceived'):
        raise RuntimeError(f'tablet up event was not positively received in {path}')
    if not records or records[-1].get('case') != 'complete' or not records[-1].get('ok'):
        raise RuntimeError(f'incomplete recording in {path}')
    return records


def record(label):
    os.environ.setdefault('UNBOUND_PROBE_UNITY_VERSION', RELEASE)
    if unity_version() != RELEASE:
        raise ValueError(f'the macOS pen probe requires Unity {RELEASE}')
    ok = True
    for idx in (1, 2):
        run_label = f'macos-pen-{label}-{idx}'
        out = run_root(ROOT, run_label)
        if out.exists():
            raise FileExistsError(out)
        project = project_copy(ROOT, out / 'project', package_cache=False)
        env = {'GAMEPAD_PROBE_OUT': str(out), 'GAMEPAD_RUMBLE_JOYSTICK': 'macos-pen'}
        code = macos_editor.capture(
            project, out, ['-executeMethod', 'ProbeRunner.RecordMacPen'], env, windowed=True, timeout=300
        )
        print(f'{run_label}: exit {code} ({out / OUT})', flush=True)
        ok = ok and code == 0 and (out / OUT).is_file()
    return 0 if ok else 1


def publish(labels):
    if len(labels) != 2 or labels[0] == labels[1]:
        raise SystemExit('publish requires two distinct capture labels')
    dirs = [run_root(ROOT, f'macos-pen-{label}') for label in labels]
    for directory in dirs:
        exit_file = directory / macos_editor.EXIT
        code = exit_file.read_text().strip() if exit_file.exists() else 'missing'
        if code != '0':
            raise SystemExit(f'{directory.name}: Editor exit {code}; not publishing')
    p1, p2 = dirs[0] / OUT, dirs[1] / OUT
    r1, r2 = load(p1), load(p2)
    if compare('repeat', r1, r2):
        return 1
    if p1.read_bytes() != p2.read_bytes():
        raise SystemExit('the repeats differ bytewise; not publishing')
    if REFERENCE.exists():
        REFERENCE.unlink()
    REFERENCE.parent.mkdir(parents=True, exist_ok=True)
    REFERENCE.write_bytes(p1.read_bytes())
    print(f'published {REFERENCE}')
    return 0


def check(label, cli):
    if sys.platform != 'darwin':
        print('macos-pen: macOS legacy pen probe; not applicable on this OS (0 failures)')
        return 0
    os.environ.setdefault('UNBOUND_PROBE_UNITY_VERSION', RELEASE)
    if unity_version() != RELEASE:
        raise ValueError(f'the macOS pen probe requires Unity {RELEASE}')
    run_label = label or f'check-{time.time_ns()}'
    out = run_root(ROOT, f'macos-pen-{run_label}')
    if out.exists():
        raise FileExistsError(out)
    project = project_copy(ROOT, out / 'project', package_cache=True)
    env = dict(os.environ, GAMEPAD_PROBE_OUT=str(out), GAMEPAD_RUMBLE_JOYSTICK='macos-pen')
    launcher = [str(LAUNCHER), '--kind', 'engine-gpu'] if LAUNCHER.is_file() else []
    command = [*launcher, 'timeout', '120', str(Path(cli).resolve()), 'run', '-p', str(project),
               '--size', '640x360', '--frames', '120', '--no-watch']
    with (out / 'engine.log').open('w') as log:
        subprocess.run(command, env=env, stdout=log, stderr=subprocess.STDOUT, check=True)
    trace = out / OUT
    print(trace)
    actual = load(trace)
    expected = load(REFERENCE)
    return 1 if compare('macos-pen', expected, actual) else 0


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('mode', choices=('record', 'publish', 'check'))
    parser.add_argument('--label')
    parser.add_argument('--cli', default=os.environ.get('UNBOUND') or os.environ.get('UNBOUND_CLI'))
    parser.add_argument('labels', nargs='*')
    args = parser.parse_intermixed_args()
    if args.mode == 'check':
        cli = args.cli or str(REPO / 'target/release/unbound')
        if args.label and (Path(args.label).name != args.label or args.label in ('', '.', '..')):
            parser.error('the label must be one directory name')
        return check(args.label, cli)
    if sys.platform != 'darwin':
        raise SystemExit('macos_pen.py record/publish require macOS')
    if args.mode == 'record':
        if not args.label or Path(args.label).name != args.label or args.label in ('', '.', '..'):
            parser.error('the label must be one directory name')
        return record(args.label)
    return publish(args.labels)


if __name__ == '__main__':
    sys.exit(main())
