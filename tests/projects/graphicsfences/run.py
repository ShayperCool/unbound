#!/usr/bin/env python3
"""Records the GPU GraphicsFence parity probe in the Unity Editor or runs it in Unbound.

    run.py native --label L [--device opengl|vulkan|metal]   two independent GPU Editor captures
    run.py publish L-1 L-2 [--device opengl|vulkan|metal]    two identical captures become the reference
    run.py engine --label L [--device opengl|vulkan|metal]   an Unbound capture
    run.py check [--device opengl|vulkan|metal]              an Unbound capture compared with the reference
"""
import argparse
import os
from pathlib import Path
import platform
import shutil
import subprocess
import sys
import time

ROOT = Path(__file__).resolve().parent
REPO = ROOT.parents[2]
sys.path.insert(0, str(ROOT.parents[1]))
sys.path.insert(0, str(ROOT.parent / 'nativegfx'))
from probe_paths import reference_file, reference_root, run_root, unity_version  # noqa: E402
import compare  # noqa: E402
import editor_runner  # noqa: E402
import macos_editor  # noqa: E402

LAUNCHER = Path.home() / '.cache/compat/with-heavy-job'
OUT = 'capture/values.jsonl'
DEVICE = 'opengl'
MACOS = sys.platform == 'darwin' and platform.machine() == 'arm64'


def reference():
    return reference_file(ROOT, 'jsonl') if DEVICE == 'opengl' else reference_root(ROOT) / f'{DEVICE}.jsonl'


def stage(label):
    work = run_root(ROOT, label)
    if work.exists():
        sys.exit(f'refusing to overwrite run: {work}')
    project = work / 'project'
    for part in ('Assets', 'Packages', 'ProjectSettings'):
        shutil.copytree(ROOT.parent / 'uitk' / part, project / part)
    (project / 'ProjectSettings/ProjectVersion.txt').write_text('m_EditorVersion: ' + unity_version() + '\n')
    shutil.copy2(ROOT / 'Assets/Scripts/GraphicsFencesProbe.cs', project / 'Assets/Scripts/UitkProbe.cs')
    shutil.copytree(ROOT / 'Assets/Shaders', project / 'Assets/Shaders')
    shutil.copytree(ROOT / 'Assets/Resources', project / 'Assets/Resources')
    return work, project


def native(label):
    if DEVICE == 'metal':
        codes = []
        for repeat in (f'{label}-1', f'{label}-2'):
            work, project = stage(repeat)
            codes.append(macos_editor.capture(project, work, ['-executeMethod', 'ProbeRunner.Record'],
                                              {'GRAPHICS_FENCES_OUT': str(work / 'capture')}, timeout=1500))
            print(repeat, 'exit', codes[-1])
        return 0 if not any(codes) and all((run_root(ROOT, f'{label}-{n}') / OUT).is_file() for n in (1, 2)) else 1
    jobs = []
    for repeat in (f'{label}-1', f'{label}-2'):
        work, project = stage(repeat)
        jobs.append(editor_runner.EditorJob(project, work / 'editor.log', work, ['-executeMethod', 'ProbeRunner.Record'],
                                            batch=True, graphics=True, env={'GRAPHICS_FENCES_OUT': str(work / 'capture')},
                                            vulkan=DEVICE == 'vulkan', timeout=1500, label='graphicsfences-' + repeat))
    results = [editor_runner.run(job) for job in jobs]
    for result in results:
        print(editor_runner.summary(result))
    return 0 if all((job.out / OUT).is_file() for job in jobs) else 1


def engine(label):
    work, project = stage(label)
    cli = os.environ.get('UNBOUND_CLI') or os.environ.get('UNBOUND') or str(REPO / 'target/release/unbound')
    env = dict(os.environ, GRAPHICS_FENCES_OUT=str(work / 'capture'))
    launcher = [str(LAUNCHER), '--kind', 'engine-gpu'] if LAUNCHER.is_file() else []
    command = [*launcher, 'timeout', '-s', 'KILL', '1500', cli, 'run', '-p', str(project),
               '--no-watch', '--frames', '120', '--size', '128x128',
               *([] if MACOS else ['--force-' + ('vulkan' if DEVICE == 'vulkan' else 'glcore')])]
    with (work / 'process.log').open('w') as log:
        code = subprocess.run(command, env=env, stdout=log, stderr=subprocess.STDOUT).returncode
    values = work / OUT
    if code or not values.is_file() or '"complete"' not in values.read_text():
        sys.exit(f'{label}: exit {code}, capture incomplete; see {work}')
    print('engine', values)
    return values


def publish(labels):
    target = reference()
    fresh = target.with_name(target.name + '.new')

    def write(path, first):
        path.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(first / OUT, path)
    fresh.unlink(missing_ok=True)
    if DEVICE == 'metal':
        write(fresh, macos_editor.agreeing([run_root(ROOT, label) for label in labels], OUT, lambda d: [OUT]))
    else:
        editor_runner.publish([run_root(ROOT, label) for label in labels], fresh, lambda d: [OUT], write,
                              complete=[editor_runner.jsonl_complete(OUT)], gpu=True)
    fresh.replace(target)
    print('published', target)
    return 0


def check(explicit_device=False):
    ref = reference()
    if not ref.is_file():
        if not explicit_device and not MACOS:
            print(f'0/0 records match (no {DEVICE} reference yet; macOS Metal reference gated on macOS)')
            return 0
        sys.exit(f'missing reference: {ref}')
    values = engine(f'check-{DEVICE}-{time.time_ns()}')
    sys.argv = ['compare.py', str(ref), str(values)]
    return compare.main()


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('mode', choices=['native', 'engine', 'publish', 'check'])
    parser.add_argument('labels', nargs='*')
    parser.add_argument('--label')
    parser.add_argument('--device', choices=('opengl', 'vulkan', 'metal'), default=None)
    args = parser.parse_intermixed_args()
    global DEVICE
    explicit_device = args.device is not None
    DEVICE = args.device or ('metal' if MACOS else 'opengl')
    if MACOS and DEVICE != 'metal' and args.mode in ('native', 'publish'):
        parser.error(f'the {DEVICE} Editor runs on Linux; on macOS record --device metal')
    if MACOS and DEVICE != 'metal' and args.mode in ('engine', 'check'):
        print(f'graphicsfences: macOS draws with Metal; checking the Metal reference, not the {DEVICE} one')
        DEVICE = 'metal'
    if DEVICE == 'metal' and not MACOS:
        parser.error('--device metal runs on macOS arm64 only')
    if args.mode == 'publish':
        if len(args.labels) != 2:
            parser.error('publish takes two native labels')
        return publish(args.labels)
    if args.mode == 'check':
        return check(explicit_device=explicit_device)
    if not args.label or Path(args.label).name != args.label:
        parser.error('--label must be a single directory name')
    if args.mode == 'native':
        return native(args.label)
    engine(args.label)
    return 0


if __name__ == '__main__':
    sys.exit(main())
