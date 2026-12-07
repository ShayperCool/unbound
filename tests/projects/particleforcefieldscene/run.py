#!/usr/bin/env python3
"""Record Unity Editor (native), run Unbound (engine), publish and verify for particleforcefieldscene.

    run.py create --label author1          # Editor authors scene, prefab and Texture3D assets (copied back)
    run.py native --label native1          # a private project copy, GPU Editor through the job pool
    run.py publish native1 native2         # two identical captures become Reference/unity-<version>.jsonl
    run.py engine --label final            # Unbound (UNBOUND_CLI or target/release/unbound)
    run.py verify [--candidate PATH]       # compare against the reference (default: engine run 'final')
    run.py check [--release VERSION]       # engine run into a new directory, then verify (the landing gate)

Run output stays under $XDG_CACHE_HOME/unbound/validation/runs/particleforcefieldscene/.
"""
import argparse
import os
import shutil
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent
REPO = ROOT.parents[2]
sys.path.insert(0, str(ROOT.parents[1]))
from probe_paths import project_copy, reference_file, run_root, unity_version  # noqa: E402
import editor_runner  # noqa: E402

WORK = run_root(ROOT, 'runs')
HEAVY = Path.home()/'.cache/compat/with-heavy-job'
OUT = 'values.jsonl'
AUTHORED_FILES = (
    Path('Assets/Resources/VectorFieldA.asset'),
    Path('Assets/Resources/VectorFieldA.asset.meta'),
    Path('Assets/Resources/VectorFieldB.asset'),
    Path('Assets/Resources/VectorFieldB.asset.meta'),
    Path('Assets/Resources/ForceFieldTemplate.prefab'),
    Path('Assets/Resources/ForceFieldTemplate.prefab.meta'),
    Path('Assets/Scenes/Probe.unity'),
    Path('Assets/Scenes/Probe.unity.meta'),
    Path('ProjectSettings/EditorBuildSettings.asset'),
)


def copy_project(target):
    if target.exists():
        raise SystemExit(f'refusing to overwrite {target}')
    for folder in ('Assets', 'Packages', 'ProjectSettings'):
        shutil.copytree(ROOT/folder, target/folder)


def editor(label, method, env):
    out = WORK/label
    project = out/'project'
    copy_project(project)
    job = editor_runner.EditorJob(project, out/'editor.log', out, ['-executeMethod', 'ProbeRunner.' + method],
                                  batch=True, graphics=True, env=env,
                                  timeout=1200, label='particleforcefieldscene-'+label)
    print(editor_runner.summary(editor_runner.run(job)))
    return out, project


def create(label):
    out, project = editor(label, 'Create', {})
    for rel in AUTHORED_FILES:
        src = project/rel
        if not src.exists():
            print('missing', rel)
            return 1
        dst = ROOT/rel
        dst.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(src, dst)
    # Also copy generated .meta files for scripts and folders so the project is self-contained.
    for meta in sorted((project/'Assets').rglob('*.meta')):
        rel = meta.relative_to(project)
        dst = ROOT/rel
        if not dst.exists():
            dst.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(meta, dst)
    return 0


def native(label):
    out = WORK/label
    editor(label, 'Record', {'PARTICLE_FF_SCENE_OUT': str(out/OUT)})
    return 0 if (out/OUT).exists() else 1


def engine(label):
    out = WORK/label
    if out.exists():
        raise SystemExit(f'refusing to overwrite {out}')
    out.mkdir(parents=True)
    cli = os.environ.get('UNBOUND_CLI') or os.environ.get('UNBOUND') or str(REPO/'target/release/unbound')
    env = dict(os.environ, PARTICLE_FF_SCENE_OUT=str(out/OUT))
    command = [str(HEAVY), '--kind', 'engine-cpu', 'timeout', '600', cli, 'run',
               '-p', str(project_copy(ROOT, out/'project')), '--headless', '3000', '--no-watch']
    with (out/'engine.log').open('w') as log:
        code = subprocess.run(command, env=env, stdout=log, stderr=subprocess.STDOUT).returncode
    print(label, 'exit', code)
    return 0 if code == 0 and (out/OUT).exists() else 1


def publish(labels):
    def write(path, first):
        path.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(first/OUT, path)
    return editor_runner.publish([WORK/label for label in labels],
                                 reference_file(ROOT, 'jsonl'),
                                 lambda d: [OUT], write,
                                 complete=[editor_runner.jsonl_complete(OUT, {'key': 'complete', 'value': [1]})])


def verify(candidate):
    reference = reference_file(ROOT, 'jsonl')
    return subprocess.run([sys.executable, str(ROOT/'compare.py'), str(reference), str(candidate)]).returncode


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('mode', choices=['create', 'native', 'engine', 'publish', 'verify', 'check'])
    parser.add_argument('labels', nargs='*')
    parser.add_argument('--label')
    parser.add_argument('--candidate', type=Path)
    parser.add_argument('--release', default=None)
    args = parser.parse_args()
    if args.release:
        os.environ['UNBOUND_PROBE_UNITY_VERSION'] = args.release
    if args.mode == 'create':
        return create(args.label)
    if args.mode == 'native':
        return native(args.label)
    if args.mode == 'engine':
        return engine(args.label)
    if args.mode == 'publish':
        return publish(args.labels)
    if args.mode == 'check':
        label = time.strftime('check-%Y%m%d-%H%M%S-') + str(os.getpid())
        return engine(label) or verify(WORK/label/OUT)
    return verify(args.candidate or WORK/'final'/OUT)


if __name__ == '__main__':
    sys.exit(main())
