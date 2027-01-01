#!/usr/bin/env python3
"""Release-explicit runner for the closefitshadows probe (gate, record, publish)."""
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
from probe_paths import (  # noqa: E402
    MACOS_ARM64,
    cache_artifact_path,
    private_label,
    project_copy,
    reference_root,
    refresh_display_env,
    run_root,
)
from editor_runner import EditorJob, publish as publish_repeats, result_problem, run as run_editor  # noqa: E402

EXPECTED_PNGS = (
    'narrow_close_hard.png',
    'narrow_close_soft.png',
    'control_narrow_stable_hard.png',
    'wide_close_cascades2.png',
    'wide_close_cascades4.png',
    'control_receiver_bounds.png',
    'control_no_receivers.png',
    'fade_close_band.png',
    'control_fade_stable_band.png',
)
EXPECTED_FILES = ('events.txt', *EXPECTED_PNGS)
LAUNCHER = Path.home()/'.cache/compat/with-heavy-job'
COMPARE_IMAGES = PROBE.parent/'particles/compare_images.py'


def backends_for(choice):
    if choice != 'all':
        return [choice]
    if MACOS_ARM64:
        return ['metal']
    return ['glcore', 'vulkan']


def stage_project(destination, release, *, package_cache=True):
    project = project_copy(PROBE, destination, fresh=True, package_cache=package_cache)
    (project/'ProjectSettings/ProjectVersion.txt').write_text(f'm_EditorVersion: {release}\n')
    return project


def complete(directory):
    capture = Path(directory)/'capture'
    missing = [name for name in EXPECTED_FILES if not (capture/name).is_file() or (capture/name).stat().st_size == 0]
    if missing:
        return 'missing/empty outputs: ' + ', '.join(missing)
    events = (capture/'events.txt').read_text(errors='replace')
    if 'error_count=' not in events:
        return 'incomplete events.txt (no error_count)'
    return None


def compare_events(ref_file, cand_file):
    if not ref_file.is_file():
        return [f'missing reference events.txt: {ref_file}']
    if not cand_file.is_file():
        return [f'missing candidate events.txt: {cand_file}']
    ref_lines = ref_file.read_text().splitlines()
    cand_lines = cand_file.read_text().splitlines()
    if ref_lines == cand_lines:
        return []
    ref_map = dict(line.split('=', 1) for line in ref_lines if '=' in line)
    cand_map = dict(line.split('=', 1) for line in cand_lines if '=' in line)
    diffs = []
    for key in sorted(set(ref_map) | set(cand_map)):
        rv, cv = ref_map.get(key), cand_map.get(key)
        if rv != cv:
            diffs.append(f'  {key}: expected {rv!r}, got {cv!r}')
    if not diffs:
        diffs.append(f'  line order/format differs: expected {ref_lines!r}, got {cand_lines!r}')
    return diffs


def resolve_cli():
    cli = os.environ.get('UNBOUND') or os.environ.get('UNBOUND_CLI')
    if cli:
        return cli
    probe_env = subprocess.run([sys.executable, str(REPO/'tools/build.py'), '--print-env'],
                               cwd=REPO, capture_output=True, text=True, check=False)
    if probe_env.returncode == 0:
        try:
            target_dir = json.loads(probe_env.stdout).get('CARGO_TARGET_DIR')
        except json.JSONDecodeError:
            target_dir = None
        if target_dir:
            candidate = Path(target_dir)/'release/unbound'
            if candidate.is_file():
                return str(candidate)
    raise SystemExit('set UNBOUND or UNBOUND_CLI (or build release unbound first)')


def run_record(args, work):
    for backend in backends_for(args.backend):
        for index in (1, 2):
            out = work/backend/f'editor{index}'
            if out.exists():
                shutil.rmtree(out)
            out.mkdir(parents=True, exist_ok=True)
            project = stage_project(out/'project', args.release, package_cache=False)
            capture = out/'capture'
            capture.mkdir(parents=True, exist_ok=True)
            editor_args = ['-executeMethod', 'ProbeRunner.Record']
            if backend == 'glcore':
                editor_args = ['-force-glcore', *editor_args]
            job = EditorJob(
                project,
                out/'editor.log',
                out,
                args=editor_args,
                batch=True,
                vulkan=(backend == 'vulkan'),
                env={'CLOSEFITSHADOWS_PROBE_OUT': str(capture)},
                timeout=360,
            )
            result = run_editor(job)
            reason = result_problem(out, gpu=True) or complete(out)
            if reason or result.get('exit_code') != 0:
                print(f'Editor capture {backend} #{index} failed: {reason or result}', file=sys.stderr)
                return 1
    return 0


def run_publish(args, work):
    ref_base = reference_root(PROBE)
    for backend in backends_for(args.backend):
        target = ref_base/backend
        if args.overwrite and target.exists():
            shutil.rmtree(target)

        def write(dest, first):
            dest.mkdir(parents=True, exist_ok=True)
            for name in EXPECTED_FILES:
                shutil.copyfile(first/'capture'/name, dest/name)

        code = publish_repeats(
            [work/backend/'editor1', work/backend/'editor2'],
            target,
            lambda directory: [f'capture/{name}' for name in EXPECTED_FILES],
            write,
            complete=[complete],
            gpu=True,
        )
        if code != 0:
            return code
    return 0


def run_gate(args, work):
    cli = resolve_cli()
    ref_base = reference_root(PROBE)
    project = stage_project(work/'project', args.release, package_cache=True)
    managed = os.environ.get('UNBOUND_MANAGED_DIR')
    failed = 0
    checked = []

    for backend in backends_for(args.backend):
        ref_dir = ref_base/backend
        if not ref_dir.is_dir():
            print(f'FAIL {backend}: missing reference directory {ref_dir}', file=sys.stderr)
            failed += 1
            continue
        out_dir = work/f'out-{backend}'
        if out_dir.exists():
            shutil.rmtree(out_dir)
        out_dir.mkdir(parents=True, exist_ok=True)

        env = refresh_display_env(default_display=':0')
        env['CLOSEFITSHADOWS_PROBE_OUT'] = str(out_dir)
        if managed:
            env['UNBOUND_MANAGED_DIR'] = managed

        cmd = []
        if LAUNCHER.is_file() and os.access(LAUNCHER, os.X_OK):
            cmd.append(str(LAUNCHER))
        cmd.extend([cli, 'run', '-p', str(project), '--frames', '10', '--size', '320x240', '--no-watch'])
        if backend == 'glcore':
            cmd.append('--force-glcore')
        elif backend == 'vulkan':
            cmd.append('--force-vulkan')

        log_path = work/f'engine-{backend}.log'
        with log_path.open('w') as log:
            try:
                proc = subprocess.run(cmd, env=env, stdout=log, stderr=subprocess.STDOUT, timeout=360)
            except (OSError, subprocess.TimeoutExpired) as error:
                print(f'FAIL {backend}: engine run error: {error}', file=sys.stderr)
                failed += 1
                continue
        if proc.returncode != 0:
            print(f'FAIL {backend}: engine exited {proc.returncode} (see {log_path})', file=sys.stderr)
            failed += 1
            continue

        print(f'=== closefitshadows ({backend}, unity-{args.release}) ===')
        ev_diffs = compare_events(ref_dir/'events.txt', out_dir/'events.txt')
        if ev_diffs:
            print(f'FAIL {backend} events.txt:')
            for line in ev_diffs:
                print(line)
            failed += 1
        else:
            print('events.txt: exact match')

        compare_cmd = [sys.executable, str(COMPARE_IMAGES), str(ref_dir), str(out_dir), '--gate']
        residuals = PROBE/f'image-residuals-{backend}.json'
        if residuals.is_file():
            compare_cmd.append(str(residuals))
        cmp_proc = subprocess.run(compare_cmd)
        if cmp_proc.returncode != 0:
            failed += 1
        checked.append(backend)

    print(f'closefitshadows gate: {failed} failed ({", ".join(checked) or "none"})')
    return 1 if failed else 0


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('command', choices=['gate', 'record', 'publish'])
    parser.add_argument('--release', required=True)
    parser.add_argument('--label', default=None)
    parser.add_argument('--work', type=Path)
    parser.add_argument('--backend', choices=['all', 'glcore', 'vulkan', 'metal'], default='all')
    parser.add_argument('--overwrite', action='store_true', help='Replace existing Reference/<backend> on publish')
    args = parser.parse_args()
    os.environ['UNBOUND_PROBE_UNITY_VERSION'] = args.release
    label = args.label or private_label(args.command)
    work = cache_artifact_path(args.work or run_root(PROBE, label)).resolve()
    work.mkdir(parents=True, exist_ok=True)
    if args.command == 'record':
        return run_record(args, work)
    if args.command == 'publish':
        return run_publish(args, work)
    return run_gate(args, work)


if __name__ == '__main__':
    sys.exit(main())
