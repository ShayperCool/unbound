#!/usr/bin/env python3
"""Measure and gate default presets applied to new objects and imports."""
import argparse
import base64
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys

PROBE = Path(__file__).resolve().parent
sys.path.insert(0, str(PROBE.parents[1]))
import editor_runner  # noqa: E402
from probe_paths import project_copy, run_root, unity_version  # noqa: E402
import value_probe  # noqa: E402

VARIABLE = 'DEFAULT_PRESETS_OUT'
COMPLETE = {'k': 'complete', 'v': True}
PNG = base64.b64decode(
    'iVBORw0KGgoAAAANSUhEUgAAAAQAAAAECAYAAACp8Z5+AAAAL0lEQVR42hXKMQEAMBACMYQhjBFR+PtepyyR1Fq94FByz26DQymMMHD5Y4wxcPgAuL0fObgpuyQAAAAASUVORK5CYII='
)
STARTUP = {
    'Assets/Textures/StartupFresh.png': PNG,
    'Assets/Textures/Sub/StartupSub.png': PNG,
    'Assets/Tunes/StartupFresh.dp': b'startup\n',
}


def stage(dest, with_startup=True):
    project = project_copy(PROBE, dest)
    if with_startup:
        for rel, data in STARTUP.items():
            target = project / rel
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(data)
    return project


def read_rows(path):
    rows = [json.loads(line) for line in path.read_text().splitlines() if line.strip()] if path.exists() else []
    if not rows or rows[-1] != COMPLETE:
        raise ValueError(f'{path}: probe did not complete')
    return rows[:-1]


def write_rows(path, rows):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(''.join(json.dumps(r, ensure_ascii=False) + '\n' for r in rows + [COMPLETE]))


def create_assets():
    out = run_root(PROBE, 'author')
    if out.exists():
        shutil.rmtree(out)
    project = stage(out / 'project', with_startup=False)
    job = editor_runner.EditorJob(
        project, out / 'editor.log', out, ['-executeMethod', 'DefaultPresetAuthor.Author'],
        batch=True, graphics=True, timeout=300, label='defaultpresets-author',
    )
    print(editor_runner.summary(editor_runner.run(job)))
    if problem := editor_runner.result_problem(out, gpu=True):
        raise RuntimeError(problem)
    # Copy generated presets, assets, metas and PresetManager.asset back into the probe source.
    for rel in ('Assets/Presets', 'Assets/Textures', 'Assets/Other', 'Assets/Tunes', 'Assets/Data', 'Assets/Filters'):
        src = project / rel
        dst = PROBE / rel
        if dst.exists():
            shutil.rmtree(dst)
        shutil.copytree(src, dst)
        src_meta = project / (rel + '.meta')
        if src_meta.is_file():
            shutil.copy2(src_meta, PROBE / (rel + '.meta'))
    for meta in ('Assets/Editor.meta', 'Assets/Scripts.meta', 'Assets/Editor/DefaultPresetAuthor.cs.meta',
                 'Assets/Editor/DefaultPresetImporter.cs.meta', 'Assets/Editor/DefaultPresetPostprocessors.cs.meta',
                 'Assets/Editor/DefaultPresetsProbe.cs.meta', 'Assets/Editor/FilterProbeImporter.cs.meta',
                 'Assets/Scripts/DefaultPresetTypes.cs.meta', 'Assets/Scripts/PresetScriptable.cs.meta'):
        if (project / meta).is_file():
            shutil.copy2(project / meta, PROBE / meta)
    shutil.copy2(project / 'ProjectSettings/PresetManager.asset', PROBE / 'ProjectSettings/PresetManager.asset')
    if (project / 'Packages/packages-lock.json').is_file():
        shutil.copy2(project / 'Packages/packages-lock.json', PROBE / 'Packages/packages-lock.json')
    print('authored assets copied back to', PROBE)


def record(label):
    out = run_root(PROBE, 'record-' + label)
    if out.exists():
        raise FileExistsError(out)
    combined = []
    for mode in ('edit', 'play'):
        sub = out / mode
        project = stage(sub / 'project', with_startup=True)
        capture = sub / 'out'
        args = (['-runTests', '-testPlatform', 'EditMode', '-testResults', str(sub / 'results.xml')]
                if mode == 'edit' else ['-executeMethod', 'DefaultPresetsProbe.RecordPlay'])
        job = editor_runner.EditorJob(
            project, sub / 'editor.log', sub, args, batch=True, graphics=True,
            env={VARIABLE: str(capture)}, timeout=300, label=f'defaultpresets-{label}-{mode}',
        )
        print(editor_runner.summary(editor_runner.run(job)))
        if problem := editor_runner.result_problem(sub, gpu=True):
            raise RuntimeError(problem)
        combined.extend(read_rows(capture / 'values.jsonl'))
    write_rows(out / 'values.jsonl', combined)
    print(out / 'values.jsonl')


def publish(label_a, label_b):
    a = run_root(PROBE, 'record-' + label_a) / 'values.jsonl'
    b = run_root(PROBE, 'record-' + label_b) / 'values.jsonl'
    if a.read_text() != b.read_text():
        raise RuntimeError(f'captures differ: {a} vs {b}')
    ref = PROBE / 'Reference' / f'unity-{unity_version()}' / 'values.jsonl'
    ref.parent.mkdir(parents=True, exist_ok=True)
    shutil.copy2(a, ref)
    print('published', ref)


def gate(label):
    out = run_root(PROBE, 'gate-' + label)
    if out.exists():
        shutil.rmtree(out)
    combined = []
    cli = value_probe.engine_cli()
    prefix = [str(value_probe.LAUNCHER), '--kind', 'engine-cpu'] if Path(value_probe.LAUNCHER).exists() else []
    for mode in ('edit', 'play'):
        sub = out / mode
        project = stage(sub / 'project', with_startup=True)
        capture = sub / 'out'
        cmd = prefix + ['timeout', '180', cli, '--project-data', str(sub / 'data')]
        if mode == 'edit':
            cmd += ['test', '-p', str(project), '--platform', 'EditMode']
        else:
            cmd += ['run', '-p', str(project), '--headless', '10', '--size', '96x64', '--no-watch']
        with (sub / 'engine.log').open('w') as log:
            subprocess.run(cmd, env=dict(os.environ, **{VARIABLE: str(capture)}),
                           stdout=log, stderr=subprocess.STDOUT, check=True)
        combined.extend(read_rows(capture / 'values.jsonl'))
    cand = out / 'values.jsonl'
    write_rows(cand, combined)
    ref = PROBE / 'Reference' / f'unity-{unity_version()}' / 'values.jsonl'
    expected = value_probe.read_values(ref)
    actual = value_probe.read_values(cand)
    matched, failures = value_probe.compare(expected, actual, tolerance=0)
    for failure in failures:
        print(json.dumps(failure))
    print(f'defaultpresets: {matched}/{len(expected)} values matched ({len(failures)} failures)')
    return 1 if failures else 0


def main():
    p = argparse.ArgumentParser()
    sub = p.add_subparsers(dest='cmd', required=True)
    sub.add_parser('create')
    r = sub.add_parser('record')
    r.add_argument('--label', required=True)
    pub = sub.add_parser('publish')
    pub.add_argument('a')
    pub.add_argument('b')
    g = sub.add_parser('gate')
    g.add_argument('--label', default='check')
    args = p.parse_args()
    if args.cmd == 'create':
        create_assets()
    elif args.cmd == 'record':
        record(args.label)
    elif args.cmd == 'publish':
        publish(args.a, args.b)
    elif args.cmd == 'gate':
        return gate(args.label)
    return 0


if __name__ == '__main__':
    sys.exit(main())
