#!/usr/bin/env python3
"""Record, publish, or check macOS IME parity against the Unity 6000.0.71f1 macOS Editor.

    run.py record --release 6000.0.71f1 --label L [--batch]
    run.py publish --release 6000.0.71f1 L-1 L-2 [--batch]
    run.py check --release 6000.0.71f1 [--cli PATH]
"""
import argparse
import json
import os
from pathlib import Path
import subprocess
import sys
import time

P = Path(__file__).resolve().parent
REPO = P.parents[2]
sys.path.insert(0, str(REPO / 'tests'))
import macos_editor  # noqa: E402
from probe_paths import project_copy, reference_root, run_root  # noqa: E402
import ime_control  # noqa: E402

LAUNCHER = Path.home() / '.cache/compat/with-heavy-job'
OUT = 'values.jsonl'


def reference_path(batch=False):
    return reference_root(P) / ('batch.jsonl' if batch else 'windowed.jsonl')


def read_jsonl(path):
    records = {}
    for line in Path(path).read_text(encoding='utf-8').splitlines():
        line = line.strip()
        if not line:
            continue
        row = json.loads(line)
        records[row['k']] = row['v']
    return records


def compare_records(ref, actual):
    failures = []
    for key, expected in ref.items():
        if key not in actual:
            failures.append(f'missing {key}: expected {expected!r}')
        elif actual[key] != expected:
            failures.append(f'mismatch {key}: expected {expected!r}, got {actual[key]!r}')
    for key in actual:
        if key not in ref:
            failures.append(f'extra {key}: {actual[key]!r}')
    return failures


def env_for(out, headless=False):
    env = {
        **os.environ,
        'MAC_IME_OUT': str(out),
        'MAC_IME_CONTROL': str(P / 'ime_control.py'),
    }
    if headless:
        env['MAC_IME_HEADLESS'] = '1'
    return env


def record(label, batch=False):
    ok = True
    for idx in (1, 2):
        run_label = f'{"batch-" if batch else "windowed-"}{label}-{idx}'
        out = run_root(P, run_label)
        if out.exists():
            raise FileExistsError(out)
        saved = ime_control.snapshot_state()
        try:
            project = project_copy(P, out / 'project', package_cache=False)
            method = 'ProbeRunner.RecordBatch' if batch else 'ProbeRunner.RecordWindowed'
            code = macos_editor.capture(
                project, out, ['-executeMethod', method], env_for(out, headless=False),
                windowed=not batch, nographics=batch, timeout=300,
            )
            print(f'{run_label}: exit {code} ({out / OUT})', flush=True)
            ok = ok and code == 0 and (out / OUT).is_file()
        finally:
            ime_control.restore_state(saved)
    return 0 if ok else 1


def publish(labels, batch=False):
    if len(labels) != 2 or labels[0] == labels[1]:
        raise SystemExit('publish requires two distinct capture labels')
    prefix = 'batch-' if batch else 'windowed-'
    dirs = [run_root(P, f'{prefix}{label}') for label in labels]
    target = reference_path(batch)
    code = macos_editor.publish(dirs, target, OUT)
    if code == 0:
        print(f'published {target}')
    return code


def run_engine(cli, mode_label, headless):
    out = run_root(P, f'check-{mode_label}-{time.time_ns()}')
    out.mkdir(parents=True, exist_ok=True)
    project = project_copy(P, out / 'project', package_cache=True)
    launcher = [str(LAUNCHER), '--kind', 'engine-cpu' if headless else 'engine-gpu'] if LAUNCHER.is_file() else []
    run_args = ['--headless', '300000', '--fixed-fps', '60'] if headless else ['--size', '640x360', '--frames', '1800', '--focus', '1:on']
    command = [*launcher, 'timeout', '300', str(Path(cli).resolve()), 'run', '-p', str(project), '--no-watch', *run_args]
    with (out / 'unbound.log').open('w') as log:
        result = subprocess.run(command, env=env_for(out, headless=headless), stdout=log, stderr=subprocess.STDOUT, cwd=REPO)
    if result.returncode:
        print(f'FAIL [{mode_label}]: engine exit {result.returncode}, see {out / "unbound.log"}')
        return None, out
    try:
        return read_jsonl(out / OUT), out
    except (OSError, ValueError, KeyError) as error:
        print(f'FAIL [{mode_label}]: invalid capture: {error} ({out})')
        return None, out


def check(cli):
    if sys.platform != 'darwin':
        print('macime: 0/0 records match; macOS IME probe not applicable on this OS')
        return 0
    total = 0
    total_failures = 0
    for mode_label, headless, ref_batch in (('windowed', False, False), ('headless', True, True)):
        ref_file = reference_path(ref_batch)
        ref = read_jsonl(ref_file)
        saved = ime_control.snapshot_state()
        try:
            actual, out = run_engine(cli, mode_label, headless)
            if actual is None:
                total += len(ref)
                total_failures += len(ref)
                continue
            failures = compare_records(ref, actual)
            for failure in failures:
                print(f'FAIL [{mode_label}] {failure}')
            total += len(ref)
            total_failures += len(failures)
            print(f'[{mode_label}] {len(ref) - len(failures)}/{len(ref)} records match; {len(failures)} failures; {out}')
        finally:
            ime_control.restore_state(saved)
    print(f'macime: {total - total_failures}/{total} records match; {total_failures} failures')
    return int(bool(total_failures))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('command', choices=['record', 'publish', 'check'])
    parser.add_argument('--release', default=os.environ.get('UNBOUND_PROBE_UNITY_VERSION') or '6000.0.71f1')
    parser.add_argument('--label')
    parser.add_argument('--batch', action='store_true')
    parser.add_argument('--cli', default=os.environ.get('UNBOUND') or os.environ.get('UNBOUND_CLI'))
    parser.add_argument('labels', nargs='*')
    a = parser.parse_intermixed_args()
    os.environ['UNBOUND_PROBE_UNITY_VERSION'] = a.release
    if a.command == 'check':
        cli = a.cli or str(REPO / 'target/release/unbound')
        return check(cli)
    if sys.platform != 'darwin':
        raise SystemExit('macime record/publish require macOS')
    if a.command == 'record':
        if not a.label:
            parser.error('record requires --label')
        return record(a.label, a.batch)
    return publish(a.labels, a.batch)


if __name__ == '__main__':
    sys.exit(main())
