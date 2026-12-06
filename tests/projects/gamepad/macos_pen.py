#!/usr/bin/env python3
"""Record, publish, or check macOS legacy Pen and Input System Pen parity."""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import time

ROOT = Path(__file__).resolve().parent
REPO = ROOT.parents[2]
sys.path.insert(0, str(REPO / 'tests'))
import macos_editor  # noqa: E402
from probe_paths import project_copy, run_root, unity_version  # noqa: E402
from rumble_and_joystick import compare_values  # noqa: E402

RELEASE = '6000.0.71f1'
REF_DIR = ROOT / 'Reference' / f'unity-{RELEASE}'
LAUNCHER = Path.home() / '.cache/compat/with-heavy-job'

PROFILES = {
    'legacy': {
        'probe': 'macos-pen',
        'out': 'macos-pen.jsonl',
        'handler': 2,
        'windowed': True,
        'frames': 120,
    },
    'inputsystem': {
        'probe': 'macos-pen-inputsystem',
        'out': 'macos-pen-inputsystem.jsonl',
        'handler': 1,
        'windowed': True,
        'frames': 120,
    },
    'batch-h1': {
        'probe': 'macos-pen-batch-h1',
        'out': 'macos-pen-batch-h1.jsonl',
        'handler': 1,
        'windowed': False,
        'frames': 60,
    },
    'legacy-only': {
        'probe': 'macos-pen-legacy-only',
        'out': 'macos-pen-legacy-only.jsonl',
        'handler': 0,
        'windowed': False,
        'frames': 60,
    },
    'both-batch': {
        'probe': 'macos-pen-both-batch',
        'out': 'macos-pen-both-batch.jsonl',
        'handler': 2,
        'windowed': False,
        'frames': 60,
    },
}


def compare(mode, expected, actual):
    """Compare all expected and actual rows, reporting every mismatch and trailing row."""
    errors = []
    if len(expected) != len(actual):
        errors.append(f'{mode}: expected {len(expected)} rows, got {len(actual)}')
    common = min(len(expected), len(actual))
    for i in range(common):
        want, got = expected[i], actual[i]
        case = want.get('case', f'row[{i}]')
        errors.extend(compare_values(f'{mode}.{case}', want, got))
    for i in range(common, len(expected)):
        want = expected[i]
        case = want.get('case', f'row[{i}]')
        errors.append(f'{mode}.{case}: missing row {want!r}')
    for i in range(common, len(actual)):
        got = actual[i]
        case = got.get('case', f'row[{i}]')
        errors.append(f'{mode}.{case}: extra row {got!r}')
    for err in errors:
        print('DIFF', err)
    print(f'{mode}: {len(expected)} rows, {len(errors)} failures')
    return len(errors)


def set_active_input_handler(project, handler):
    settings = Path(project) / 'ProjectSettings' / 'ProjectSettings.asset'
    text = settings.read_text(encoding='utf-8')
    updated, count = re.subn(r'(activeInputHandler:\s*)\d+', rf'\g<1>{handler}', text, count=1)
    if count != 1:
        raise RuntimeError(f'activeInputHandler entry not found in {settings}')
    settings.write_text(updated, encoding='utf-8')


def read_rows(path):
    return [json.loads(line) for line in Path(path).read_text().splitlines() if line.strip()]


def validate(profile_name, path, records):
    errors = []
    if profile_name == 'legacy':
        for required in ('tablet-down', 'tablet-drag', 'tablet-up'):
            rows = [r for r in records if r.get('case') == required]
            if not rows or not rows[0].get('ok'):
                errors.append(f'{required} dispatch failed in {path}')
        during = [r for r in records if r.get('case') == 'during-contact']
        if not during or not during[0].get('downReceived'):
            errors.append(f'tablet down event was not positively received in {path}')
        after = [r for r in records if r.get('case') == 'after-release']
        if not after or not after[0].get('upReceived'):
            errors.append(f'tablet up event was not positively received in {path}')
    elif profile_name == 'inputsystem':
        for required in (
            'ev-prox-in', 'ev-tip-down', 'ev-barrel', 'ev-tip-up',
            'ev-interleaved', 'ev-eraser-down', 'ev-prox-out', 'ev-post-rset-tip',
        ):
            rows = [r for r in records if r.get('case') == required]
            if not rows or not rows[0].get('ok'):
                errors.append(f'{required} dispatch failed in {path}')
        rset = [r for r in records if r.get('case') == 'ev-rset']
        if not rset or rset[0].get('rc') != 1:
            errors.append(f'ev-rset did not succeed in {path}')
    else:
        for required in ('pen-discovery', 'legacy-main', 'legacy-worker'):
            if not any(r.get('case') == required for r in records):
                errors.append(f'missing {required} in {path}')
    if not records or records[-1].get('case') != 'complete' or not records[-1].get('ok'):
        errors.append(f'incomplete recording in {path}')
    return errors


def load(profile_name, path):
    records = read_rows(path)
    errors = validate(profile_name, path, records)
    if errors:
        raise RuntimeError('; '.join(errors))
    return records


def record_profile(profile_name, label):
    cfg = PROFILES[profile_name]
    ok = True
    for idx in (1, 2):
        run_label = f'macos-pen-{profile_name}-{label}-{idx}'
        out = run_root(ROOT, run_label)
        if out.exists():
            raise FileExistsError(out)
        project = project_copy(ROOT, out / 'project', package_cache=False)
        set_active_input_handler(project, cfg['handler'])
        env = {'GAMEPAD_PROBE_OUT': str(out), 'GAMEPAD_RUMBLE_JOYSTICK': cfg['probe']}
        code = macos_editor.capture(
            project, out, ['-executeMethod', 'ProbeRunner.RecordMacPen'], env,
            windowed=cfg['windowed'], nographics=False, timeout=300,
        )
        print(f'{run_label}: exit {code} ({out / cfg["out"]})', flush=True)
        ok = ok and code == 0 and (out / cfg['out']).is_file()
    return 0 if ok else 1


def publish_profile(profile_name, labels):
    if len(labels) != 2 or labels[0] == labels[1]:
        raise SystemExit('publish requires two distinct capture labels')
    cfg = PROFILES[profile_name]
    dirs = [run_root(ROOT, f'macos-pen-{profile_name}-{label}') for label in labels]
    for directory in dirs:
        exit_file = directory / macos_editor.EXIT
        code = exit_file.read_text().strip() if exit_file.exists() else 'missing'
        if code != '0':
            raise SystemExit(f'{directory.name}: Editor exit {code}; not publishing')
    p1, p2 = dirs[0] / cfg['out'], dirs[1] / cfg['out']
    r1, r2 = load(profile_name, p1), load(profile_name, p2)
    if compare(f'repeat-{profile_name}', r1, r2):
        return 1
    if p1.read_bytes() != p2.read_bytes():
        raise SystemExit(f'{profile_name}: the repeats differ bytewise; not publishing')
    target = REF_DIR / cfg['out']
    if target.exists():
        target.unlink()
    target.parent.mkdir(parents=True, exist_ok=True)
    target.write_bytes(p1.read_bytes())
    print(f'published {target}')
    return 0


def check_profile(profile_name, label, cli):
    cfg = PROFILES[profile_name]
    run_label = f'{label}-{profile_name}' if label else f'{profile_name}-{time.time_ns()}'
    out = run_root(ROOT, f'macos-pen-{run_label}')
    if out.exists():
        raise FileExistsError(out)
    project = project_copy(ROOT, out / 'project', package_cache=True)
    set_active_input_handler(project, cfg['handler'])
    env = dict(os.environ, GAMEPAD_PROBE_OUT=str(out), GAMEPAD_RUMBLE_JOYSTICK=cfg['probe'])
    kind = 'engine-gpu' if cfg['windowed'] else 'engine-cpu'
    launcher = [str(LAUNCHER), '--kind', kind] if LAUNCHER.is_file() else []
    mode_args = (
        ['--size', '640x360', '--frames', str(cfg['frames']), '--focus', '0:on']
        if cfg['windowed']
        else ['--headless', str(cfg['frames']), '--fixed-fps', '60']
    )
    command = [*launcher, 'timeout', '120', str(Path(cli).resolve()), 'run', '-p', str(project),
               *mode_args, '--no-watch']
    with (out / 'engine.log').open('w') as log:
        subprocess.run(command, env=env, stdout=log, stderr=subprocess.STDOUT, check=True)
    trace = out / cfg['out']
    print(trace)
    expected = load(profile_name, REF_DIR / cfg['out'])
    actual = read_rows(trace)
    validation_errors = validate(profile_name, trace, actual)
    for err in validation_errors:
        print('VALID', err)
    diffs = compare(f'macos-pen[{profile_name}]', expected, actual)
    return 1 if (diffs or validation_errors) else 0


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('mode', choices=('record', 'publish', 'check'))
    parser.add_argument('--profile', choices=(*PROFILES.keys(), 'all'), default='all')
    parser.add_argument('--label')
    parser.add_argument('--cli', default=os.environ.get('UNBOUND') or os.environ.get('UNBOUND_CLI'))
    parser.add_argument('labels', nargs='*')
    args = parser.parse_intermixed_args()
    selected = list(PROFILES.keys()) if args.profile == 'all' else [args.profile]

    if args.mode == 'check':
        if sys.platform != 'darwin':
            print('macos-pen: macOS pen probe; not applicable on this OS (0 failures)')
            return 0
        os.environ.setdefault('UNBOUND_PROBE_UNITY_VERSION', RELEASE)
        if unity_version() != RELEASE:
            raise ValueError(f'the macOS pen probe requires Unity {RELEASE}')
        cli = args.cli or str(REPO / 'target/release/unbound')
        if args.label and (Path(args.label).name != args.label or args.label in ('', '.', '..')):
            parser.error('the label must be one directory name')
        rc = 0
        for name in selected:
            rc |= check_profile(name, args.label, cli)
        return rc

    if sys.platform != 'darwin':
        raise SystemExit('macos_pen.py record/publish require macOS')
    os.environ.setdefault('UNBOUND_PROBE_UNITY_VERSION', RELEASE)
    if unity_version() != RELEASE:
        raise ValueError(f'the macOS pen probe requires Unity {RELEASE}')
    if args.mode == 'record':
        if not args.label or Path(args.label).name != args.label or args.label in ('', '.', '..'):
            parser.error('the label must be one directory name')
        rc = 0
        for name in selected:
            rc |= record_profile(name, args.label)
        return rc
    rc = 0
    for name in selected:
        rc |= publish_profile(name, args.labels)
    return rc


if __name__ == '__main__':
    sys.exit(main())
