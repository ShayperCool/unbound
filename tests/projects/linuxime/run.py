#!/usr/bin/env python3
"""Record, publish, or check Linux X11 IME parity against the Unity 6000.0.71f1 Linux Editor.

    run.py record --release 6000.0.71f1 --label L [--batch] [--im-module NAME]
    run.py publish --release 6000.0.71f1 --label L [--batch] [--profile NAME]
    run.py check --release 6000.0.71f1 [--cli PATH]
"""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import time

P = Path(__file__).resolve().parent
REPO = P.parents[2]
sys.path.insert(0, str(REPO / 'tests'))
from editor_runner import (  # noqa: E402
    EditorJob,
    jsonl_complete,
    publish as publish_repeats,
    run_parallel,
    summary,
)
from probe_paths import (  # noqa: E402
    project_copy,
    reference_root,
    refresh_display_env,
    run_root,
)

LAUNCHER = Path.home() / '.cache/compat/with-heavy-job'
OUT = 'values.jsonl'


def reference_path(profile):
    return reference_root(P) / f'{profile}.jsonl'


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


def env_for(out, *, headless=False, engine=False, im_module=None):
    env = refresh_display_env(os.environ)
    env.pop('XMODIFIERS', None)
    env.pop('QT_IM_MODULE', None)
    if im_module is not None:
        env['GTK_IM_MODULE'] = im_module
    else:
        env.pop('GTK_IM_MODULE', None)
    env['LINUX_IME_OUT'] = str(out)
    if headless:
        env['LINUX_IME_HEADLESS'] = '1'
    if engine:
        env['LINUX_IME_ENGINE'] = '1'
    return env


def record(label, *, batch=False, im_module=None):
    prefix = 'batch' if batch else (f'im-{im_module}' if im_module else 'windowed')
    work = run_root(P, f'{prefix}-{label}')
    jobs = []
    for name in ('native1', 'native2'):
        out = work / name
        out.mkdir(parents=True)
        project = project_copy(P, work / 'projects' / name, package_cache=False)
        method = 'ProbeRunner.RecordBatch' if batch else 'ProbeRunner.RecordWindowed'
        args = ['-quit', '-executeMethod', method] if batch else ['-executeMethod', method]
        jobs.append(EditorJob(
            project,
            out / 'editor.log',
            out,
            args=args,
            batch=batch,
            graphics=not batch,
            env=env_for(out, headless=False, im_module=im_module),
            private_display=not batch,
            screen='1280x720x24',
            timeout=900,
            progress_files=[out / OUT],
            progress_timeout=480,
            label=f'linuxime-{prefix}-{name}',
        ))
    results = run_parallel(jobs)
    for result in results:
        print(summary(result), flush=True)
    return int(any(result['exit_code'] != 0 or result.get('forced_exit') for result in results))


def publish(label, *, batch=False, profile=None, im_module=None):
    prefix = 'batch' if batch else (f'im-{im_module}' if im_module else 'windowed')
    work = run_root(P, f'{prefix}-{label}')
    target = reference_path(profile or prefix)

    def write(dest, first):
        dest.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(first / OUT, dest)

    code = publish_repeats(
        [work / 'native1', work / 'native2'],
        target,
        lambda d: [OUT],
        write,
        complete=[jsonl_complete(OUT, {'k': 'complete', 'v': True})],
        gpu=not batch,
    )
    if code == 0:
        print(f'published {target}')
    return code


def run_engine(cli, mode_label, headless):
    out = run_root(P, f'check-{mode_label}-{time.time_ns()}')
    out.mkdir(parents=True, exist_ok=True)
    project = project_copy(P, out / 'project', package_cache=True)
    prefix = [str(LAUNCHER), '--kind', 'engine-cpu' if headless else 'engine-gpu'] if LAUNCHER.is_file() else []
    if headless:
        command = [
            *prefix, 'timeout', '300', str(Path(cli).resolve()), 'run', '-p', str(project),
            '--no-watch', '--headless', '300000', '--fixed-fps', '60',
        ]
    else:
        command = [
            *prefix, 'timeout', '900', sys.executable,
            str(REPO / 'tests/private_display.py'), '--screen', '1280x720x24', '--gpu', '--',
            str(Path(cli).resolve()), 'run', '-p', str(project), '--no-watch',
            '--size', '640x360', '--frames', '1800', '--focus', '1:on',
        ]
    with (out / 'unbound.log').open('w') as log:
        result = subprocess.run(
            command,
            env=env_for(out, headless=headless, engine=True),
            stdout=log,
            stderr=subprocess.STDOUT,
            cwd=REPO,
        )
    if result.returncode:
        print(f'FAIL [{mode_label}]: engine exit {result.returncode}, see {out / "unbound.log"}')
        return None, out
    try:
        return read_jsonl(out / OUT), out
    except (OSError, ValueError, KeyError) as error:
        print(f'FAIL [{mode_label}]: invalid capture: {error} ({out})')
        return None, out


def check(cli):
    if sys.platform != 'linux':
        print('linuxime: 0/0 records match; Linux X11 IME probe not applicable on this OS')
        return 0
    total = 0
    total_failures = 0
    for mode_label, headless, profile in (('windowed', False, 'windowed'), ('headless', True, 'batch')):
        ref_file = reference_path(profile)
        ref = read_jsonl(ref_file)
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
    print(f'linuxime: {total - total_failures}/{total} records match; {total_failures} failures')
    return int(bool(total_failures))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('command', choices=['record', 'publish', 'check'])
    parser.add_argument('--release', default=os.environ.get('UNBOUND_PROBE_UNITY_VERSION') or '6000.0.71f1')
    parser.add_argument('--label')
    parser.add_argument('--batch', action='store_true')
    parser.add_argument('--im-module')
    parser.add_argument('--profile')
    parser.add_argument('--cli', default=os.environ.get('UNBOUND') or os.environ.get('UNBOUND_CLI'))
    a = parser.parse_args()
    os.environ['UNBOUND_PROBE_UNITY_VERSION'] = a.release
    if a.command == 'check':
        cli = a.cli or str(REPO / 'target/release/unbound')
        return check(cli)
    if sys.platform != 'linux':
        raise SystemExit('linuxime record/publish require Linux')
    if not a.label:
        parser.error(f'{a.command} requires --label')
    if a.command == 'record':
        return record(a.label, batch=a.batch, im_module=a.im_module)
    return publish(a.label, batch=a.batch, profile=a.profile, im_module=a.im_module)


if __name__ == '__main__':
    sys.exit(main())
