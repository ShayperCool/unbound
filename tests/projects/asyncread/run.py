#!/usr/bin/env python3
"""AsyncReadManager, its file and read handles, and FrameTimingManager in game code, with private project copies.

    run.py editor  --release R --label L       two independent windowed GPU Editor captures
    run.py publish --release R --label L       publishes the identical captures to Reference/unity-R.jsonl
    run.py unbound --release R [--label L]     runs Unbound and compares with Reference/
                                               (modelroot's comparator: numbers within 2e-4)

Run output goes to $XDG_CACHE_HOME/unbound/validation/runs/asyncread/<label>.
"""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import time

PROBE = Path(__file__).resolve().parent
REPO = PROBE.parents[2]
sys.path.insert(0, str(REPO / 'tests'))
from editor_runner import EditorJob, run, run_parallel, summary, result_problem, vulkan_display_env  # noqa: E402
import macos_editor  # noqa: E402
from probe_paths import run_root  # noqa: E402

REPEATS = ('native1', 'native2')
COMPARE = PROBE.parent / 'modelroot/compare.py'
MACOS = sys.platform == 'darwin'


def prepare(project, release):
    if project.exists():
        raise SystemExit(f'project already exists: {project}')
    base = REPO / 'tests/projects/lifecycle'
    for part in ('ProjectSettings', 'Packages'):
        shutil.copytree(base / part, project / part)
    shutil.copytree(PROBE / 'Assets', project / 'Assets')
    shutil.copytree(base / 'Assets/Scenes', project / 'Assets/Scenes')
    (project / 'ProjectSettings/ProjectVersion.txt').write_text('m_EditorVersion: ' + release + '\n')
    dependencies = {}
    (project / 'Packages/manifest.json').write_text(json.dumps({'dependencies': dependencies}))


def capture_problem(directory):
    if MACOS:
        exit_file = directory / macos_editor.EXIT
        code = exit_file.read_text().strip() if exit_file.exists() else 'missing'
        if code != '0':
            return f'Editor exit {code}'
    else:
        problem = result_problem(directory, gpu=True)
        if problem:
            return problem
        result = json.loads((directory / 'editor-run.json').read_text())
        if result.get('exit_code') != 0 or result.get('forced_exit'):
            return 'capture did not exit normally'
    values = directory / 'values.jsonl'
    if not values.exists():
        return 'no record'
    rows = [json.loads(line) for line in values.read_text().splitlines() if line.strip()]
    if not rows or rows[-1] != {'k': 'complete', 'v': True}:
        return 'incomplete record'
    if any(row['k'] == 'error' for row in rows):
        return 'the probe logged an error'
    if len({row['k'] for row in rows}) != len(rows):
        return 'duplicate keys'
    return None


def job(project, out, release):
    return EditorJob(project, out / 'editor.log', out, args=['-force-glcore'], private_display=False,
                     batch=False, graphics=True, timeout=900, label='asyncread-' + out.name,
                     env={**vulkan_display_env(), 'ASYNC_READ_OUT': str(out / 'values.jsonl')},
                     launch_inputs={'release': release, 'paths': {
                         'assets': str(project / 'Assets'), 'settings': str(project / 'ProjectSettings'),
                         'packages': str(project / 'Packages'), 'runner': str(PROBE / 'run.py'),
                         'supervisor': str(REPO / 'tests/editor_runner.py')}})


def compare(reference, actual):
    return subprocess.run([sys.executable, str(COMPARE), str(reference), str(actual), '--name', 'asyncread']).returncode


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument('mode', choices=('editor', 'publish', 'unbound'))
    p.add_argument('--release', required=True)
    p.add_argument('--label', default='run-' + str(time.time_ns()))
    args = p.parse_args()
    os.environ['UNBOUND_PROBE_UNITY_VERSION'] = args.release
    work = run_root(PROBE, args.label)
    work.mkdir(parents=True, exist_ok=True)
    reference = (PROBE / 'Reference' / ('unity-' + args.release) / 'metal.jsonl') if MACOS else (
        PROBE / 'Reference' / ('unity-' + args.release + '.jsonl'))
    if args.mode == 'editor':
        if MACOS:
            for repeat in REPEATS:
                project, out = work / 'projects' / repeat, work / repeat
                prepare(project, args.release)
                code = macos_editor.capture(project, out, ['-executeMethod', 'ProbeRunner.Record'],
                                            {'ASYNC_READ_OUT': str(out / 'values.jsonl')},
                                            windowed=True, timeout=900)
                print(repeat, 'exit', code)
        else:
            jobs = []
            for repeat in REPEATS:
                project, out = work / 'projects' / repeat, work / repeat
                prepare(project, args.release)
                jobs.append(job(project, out, args.release))
            for result in [run(job) for job in jobs]:
                print(summary(result))
        problems = [f'{r}: {capture_problem(work / r)}' for r in REPEATS if capture_problem(work / r)]
        if problems:
            raise SystemExit('; '.join(problems))
        return compare(work / 'native1/values.jsonl', work / 'native2/values.jsonl')
    if args.mode == 'publish':
        for repeat in REPEATS:
            problem = capture_problem(work / repeat)
            if problem:
                raise SystemExit(f'invalid capture: {repeat}: {problem}')
        first, second = (work / r / 'values.jsonl' for r in REPEATS)
        if first.read_bytes() != second.read_bytes():
            raise SystemExit('the two captures differ')
        reference.parent.mkdir(parents=True, exist_ok=True)
        with reference.open('xb') as stream:
            stream.write(first.read_bytes())
        return 0
    project = work / 'projects/unbound'
    prepare(project, args.release)
    out = work / 'unbound'
    out.mkdir()
    cli = os.environ.get('UNBOUND', os.environ.get('UNBOUND_CLI', str(REPO / 'target/release/unbound')))
    launcher = [str(Path.home() / '.cache/compat/with-heavy-job'), '--kind', 'engine-gpu']
    if not Path(launcher[0]).is_file():
        launcher = []
    with (out / 'engine.log').open('w') as log:
        code = subprocess.run([*launcher, cli, 'run', '-p', str(project), '--frames', '120', '--size', '320x240', '--no-watch'],
                              env=dict(os.environ, ASYNC_READ_OUT=str(out / 'values.jsonl')),
                              stdout=log, stderr=subprocess.STDOUT).returncode
    if code:
        print((out / 'engine.log').read_text()[-3000:])
        return code
    return compare(reference, out / 'values.jsonl')


if __name__ == '__main__':
    sys.exit(main())
