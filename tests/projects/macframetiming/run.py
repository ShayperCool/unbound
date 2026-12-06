#!/usr/bin/env python3
"""macOS Metal FrameTimingManager probe against the Unity macOS Editor; see README.md.

    run.py editor  --release R --label L       two independent windowed macOS Metal Editor captures
    run.py publish --release R --label L       publishes identical captures to Reference/unity-R/metal.jsonl
    run.py unbound --release R [--label L]     runs Unbound on macOS Metal and compares with Reference/

On non-macOS hosts, `unbound` reports not applicable and exits 0.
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
import macos_editor  # noqa: E402
from probe_paths import run_root, unity_version  # noqa: E402

REPEATS = ('native1', 'native2')
COMPARE = PROBE.parent / 'modelroot/compare.py'


def prepare(project, release):
    if project.exists():
        raise SystemExit(f'project already exists: {project}')
    base = REPO / 'tests/projects/lifecycle'
    for part in ('ProjectSettings', 'Packages'):
        shutil.copytree(base / part, project / part)
    shutil.copytree(PROBE / 'Assets', project / 'Assets')
    shutil.copytree(base / 'Assets/Scenes', project / 'Assets/Scenes')
    (project / 'ProjectSettings/ProjectVersion.txt').write_text('m_EditorVersion: ' + release + '\n')
    (project / 'Packages/manifest.json').write_text(json.dumps({'dependencies': {}}))


def capture_problem(directory):
    exit_file = directory / macos_editor.EXIT
    code = exit_file.read_text().strip() if exit_file.exists() else 'missing'
    if code != '0':
        return f'Editor exit {code}'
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


def compare(reference, actual):
    return subprocess.run(
        [sys.executable, str(COMPARE), str(reference), str(actual), '--name', 'macframetiming']
    ).returncode


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument('mode', choices=('editor', 'publish', 'unbound'))
    p.add_argument('--release', default=unity_version())
    p.add_argument('--label', default='run-' + str(time.time_ns()))
    args = p.parse_args()

    if args.mode == 'unbound' and sys.platform != 'darwin':
        print('macframetiming: macOS Metal FrameTimingManager probe; not applicable on this OS (0 failures)')
        return 0
    if sys.platform != 'darwin':
        raise SystemExit('macframetiming: captures require the macOS Metal Editor')

    os.environ['UNBOUND_PROBE_UNITY_VERSION'] = args.release
    work = run_root(PROBE, args.label)
    work.mkdir(parents=True, exist_ok=True)
    reference = PROBE / 'Reference' / ('unity-' + args.release) / 'metal.jsonl'

    if args.mode == 'editor':
        for repeat in REPEATS:
            project, out = work / 'projects' / repeat, work / repeat
            prepare(project, args.release)
            code = macos_editor.capture(
                project, out, ['-executeMethod', 'ProbeRunner.Record'],
                {'MAC_FRAME_TIMING_OUT': str(out / 'values.jsonl')},
                windowed=True, timeout=900,
            )
            print(repeat, 'exit', code)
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
        code = subprocess.run(
            [*launcher, cli, 'run', '-p', str(project), '--frames', '140', '--size', '320x240', '--no-watch'],
            env=dict(os.environ, MAC_FRAME_TIMING_OUT=str(out / 'values.jsonl')),
            stdout=log, stderr=subprocess.STDOUT,
        ).returncode
    if code:
        print((out / 'engine.log').read_text()[-3000:])
        return code
    return compare(reference, out / 'values.jsonl')


if __name__ == '__main__':
    sys.exit(main())
