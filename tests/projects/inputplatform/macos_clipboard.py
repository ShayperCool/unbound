#!/usr/bin/env python3
"""Record, publish, or check macOS NSPasteboard systemCopyBuffer behavior (windowed and batch/headless)."""
import argparse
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
from compare import compare_fields, read  # noqa: E402
from clipboard_control import (  # noqa: E402
    get_macos_clipboard_change_count,
    restore_macos_clipboard_if_unchanged,
    save_macos_clipboard,
)

LAUNCHER = Path.home() / '.cache/compat/with-heavy-job'
OUT = 'values.jsonl'
CHANGE_COUNT_FILE = 'last-change-count.txt'


def reference_path(batch=False):
    return reference_root(P) / ('macos-clipboard-batch' if batch else 'macos-clipboard') / OUT


def env_for(out, change_count_file=None):
    env = {
        **os.environ,
        'INPUTPLATFORM_OUT': str(out),
        'INPUTPLATFORM_CONTROL': str(P / 'clipboard_control.py'),
        'INPUTPLATFORM_CLIPBOARD_ONLY': '1',
    }
    if change_count_file is not None:
        env['INPUTPLATFORM_CHANGE_COUNT_FILE'] = str(change_count_file)
    return env


def read_recorded_change_count(path, fallback):
    try:
        if path and Path(path).is_file():
            return int(Path(path).read_text(encoding='utf-8').strip())
    except (OSError, ValueError):
        pass
    return fallback


def restore_if_unchanged(
    saved,
    expected_change_count,
    get_change_count=get_macos_clipboard_change_count,
    restore=None,
):
    """Restore the pre-run clipboard snapshot only if no external write occurred since the probe's last write."""
    if restore is not None:
        current = get_change_count()
        if current != expected_change_count:
            print(
                f'note: macOS clipboard changed externally during/after run '
                f'(changeCount {expected_change_count} -> {current}); preserving newer clipboard contents',
                flush=True,
            )
            return False
        restore(saved)
        return True
    if restore_macos_clipboard_if_unchanged(saved, expected_change_count):
        return True
    current = get_change_count()
    print(
        f'note: macOS clipboard changed externally during/after run '
        f'(changeCount {expected_change_count} -> {current}); preserving newer clipboard contents',
        flush=True,
    )
    return False


def record(label, batch=False):
    ok = True
    for idx in (1, 2):
        run_label = f'macos-clipboard-{"batch-" if batch else ""}{label}-{idx}'
        out = run_root(P, run_label)
        if out.exists():
            raise FileExistsError(out)
        change_file = out / CHANGE_COUNT_FILE
        saved = save_macos_clipboard()
        initial_change = get_macos_clipboard_change_count()
        try:
            project = project_copy(P, out / 'project', package_cache=False)
            args = ['-executeMethod', 'ProbeRunner.RecordMacClipboardBatch' if batch else 'ProbeRunner.RecordMacClipboardWindowed']
            code = macos_editor.capture(
                project, out, args, env_for(out, change_file),
                windowed=not batch, nographics=batch, timeout=600,
            )
            print(f'{run_label}: exit {code} ({out / OUT})', flush=True)
            ok = ok and code == 0 and (out / OUT).is_file()
        finally:
            expected = read_recorded_change_count(change_file, initial_change)
            restore_if_unchanged(saved, expected)
    return 0 if ok else 1


def publish(labels, batch=False):
    if len(labels) != 2 or labels[0] == labels[1]:
        raise SystemExit('publish requires two distinct capture labels')
    prefix = 'macos-clipboard-batch-' if batch else 'macos-clipboard-'
    dirs = [run_root(P, f'{prefix}{label}') for label in labels]
    target = reference_path(batch)
    code = macos_editor.publish(dirs, target, OUT)
    if code == 0:
        print(f'published {target}')
    return code


def run_engine(cli, mode_label, headless):
    out = run_root(P, f'macos-clipboard-check-{mode_label}-{time.time_ns()}')
    out.mkdir(parents=True, exist_ok=True)
    change_file = out / CHANGE_COUNT_FILE
    project = project_copy(P, out / 'project', package_cache=True)
    launcher = [str(LAUNCHER), '--kind', 'engine-cpu' if headless else 'engine-gpu'] if LAUNCHER.is_file() else []
    run_args = ['--headless', '300000', '--fixed-fps', '60'] if headless else ['--size', '640x360', '--frames', '1800']
    command = [*launcher, 'timeout', '300', str(Path(cli).resolve()), 'run', '-p', str(project), '--no-watch', *run_args]
    with (out / 'unbound.log').open('w') as log:
        result = subprocess.run(command, env=env_for(out, change_file), stdout=log, stderr=subprocess.STDOUT, cwd=REPO)
    if result.returncode:
        print(f'FAIL {mode_label}: engine exit {result.returncode}, see {out / "unbound.log"}')
        return None, out, change_file
    try:
        return read(out / OUT), out, change_file
    except (OSError, ValueError, KeyError) as error:
        print(f'FAIL {mode_label}: invalid capture: {error} ({out})')
        return None, out, change_file


def check(cli):
    if sys.platform != 'darwin':
        print('0/0 records match; macOS clipboard probe not applicable on this OS')
        return 0
    total = 0
    total_failures = 0
    for mode_label, headless, ref_batch in (('windowed', False, False), ('headless', True, True)):
        ref_file = reference_path(ref_batch)
        ref = read(ref_file)
        saved = save_macos_clipboard()
        initial_change = get_macos_clipboard_change_count()
        change_file = None
        try:
            actual, out, change_file = run_engine(cli, mode_label, headless)
            if actual is None:
                total += len(ref)
                total_failures += len(ref)
                continue
            failures = compare_fields(ref, actual)
            for failure in failures:
                print(f'FAIL [{mode_label}] {failure}')
            total += len(ref)
            total_failures += len(failures)
            print(f'[{mode_label}] {len(ref) - len(failures)}/{len(ref)} records match; {len(failures)} failures; {out}')
        finally:
            expected = read_recorded_change_count(change_file, initial_change)
            restore_if_unchanged(saved, expected)
    print(f'{total - total_failures}/{total} records match; {total_failures} failures')
    return int(bool(total_failures))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('command', choices=['record', 'publish', 'check'])
    parser.add_argument('--release', default='6000.0.71f1')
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
        raise SystemExit('macos_clipboard.py record/publish require macOS')
    if a.command == 'record':
        if not a.label:
            parser.error('record requires --label')
        return record(a.label, a.batch)
    return publish(a.labels, a.batch)


if __name__ == '__main__':
    sys.exit(main())
