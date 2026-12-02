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
PROFILE_VAR = 'DEFAULT_PRESETS_PROFILE'
COMPLETE = {'k': 'complete', 'v': True}
PNG = base64.b64decode(
    'iVBORw0KGgoAAAANSUhEUgAAAAQAAAAECAYAAACp8Z5+AAAAL0lEQVR42hXKMQEAMBACMYQhjBFR+PtepyyR1Fq94FByz26DQymMMHD5Y4wxcPgAuL0fObgpuyQAAAAASUVORK5CYII='
)
STARTUP = {
    'Assets/Textures/StartupFresh.png': PNG,
    'Assets/Textures/Sub/StartupSub.png': PNG,
    'Assets/Tunes/StartupFresh.dp': b'startup\n',
}
# Legacy Unity v1 PresetManager.asset schema (m_DefaultList with type + defaultPresets)
# reusing the probe's existing authored .preset assets.
LEGACY_V1_PRESET_MANAGER = """%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!1386491679 &1
PresetManager:
  m_ObjectHideFlags: 0
  m_DefaultList:
  - type:
      m_NativeTypeID: 65
      m_ManagedTypePPtr: {fileID: 0}
      m_ManagedTypeFallback: 
    defaultPresets:
    - m_Preset: {fileID: 2655988077585873504, guid: af99ee132c521b6489126a87f7aa3ffb,
        type: 2}
    - m_Preset: {fileID: 2655988077585873504, guid: 794322ea73b9ed84ba9a5488a9263915,
        type: 2}
  - type:
      m_NativeTypeID: 114
      m_ManagedTypePPtr: {fileID: 11500000, guid: 908bcfcd2cc31db5fa9f8bd9a38a4549,
        type: 3}
      m_ManagedTypeFallback: 
    defaultPresets:
    - m_Preset: {fileID: 2655988077585873504, guid: 9eb80b75210059b44ac5256510c00f8e,
        type: 2}
    - m_Preset: {fileID: 2655988077585873504, guid: 7cdb523fd212af6f2801559bfec68610,
        type: 2}
      m_Filter: glob:"Hero*"
      m_Disabled: 0
    - m_Preset: {fileID: 2655988077585873504, guid: d3f0a9f3942e6bf5e94b69a0efe5c48c,
        type: 2}
      m_Filter: 
      m_Disabled: 1
  - type:
      m_NativeTypeID: 114
      m_ManagedTypePPtr: {fileID: 11500000, guid: cabec3398ae6857df93c4c1dd6ad8800,
        type: 3}
      m_ManagedTypeFallback: 
    defaultPresets:
    - m_Preset: {fileID: 2655988077585873504, guid: de3d3d9eadf10e778842925c1d46cbeb,
        type: 2}
  - type:
      m_NativeTypeID: 1006
      m_ManagedTypePPtr: {fileID: 0}
      m_ManagedTypeFallback: 
    defaultPresets:
    - m_Preset: {fileID: 2655988077585873504, guid: d4ac243a003f28f13a378ffc31b3dc60,
        type: 2}
  - type:
      m_NativeTypeID: 2089858483
      m_ManagedTypePPtr: {fileID: 11500000, guid: c0ee10fa0be33ac81bce10b0136fbd18,
        type: 3}
      m_ManagedTypeFallback: 
    defaultPresets:
    - m_Preset: {fileID: 2655988077585873504, guid: 2dc18ec89031973018b49b9debfa0f7c,
        type: 2}
  - type:
      m_NativeTypeID: 4
      m_ManagedTypePPtr: {fileID: 0}
      m_ManagedTypeFallback: 
    defaultPresets:
    - m_Preset: {fileID: 2655988077585873504, guid: ee810d70d73009e96a54dca784ec0aba,
        type: 2}
      m_Filter: glob:"Hero*"
"""


def stage(dest, with_startup=True, profile='default'):
    project = project_copy(PROBE, dest)
    if with_startup:
        for rel, data in STARTUP.items():
            target = project / rel
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(data)
    if profile == 'legacy-v1':
        (project / 'ProjectSettings/PresetManager.asset').write_text(LEGACY_V1_PRESET_MANAGER)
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


def ref_path(profile):
    name = 'values.jsonl' if profile == 'default' else f'{profile}.jsonl'
    return PROBE / 'Reference' / f'unity-{unity_version()}' / name


def record(label, profile='default'):
    out = run_root(PROBE, f'record-{profile}-{label}')
    if out.exists():
        raise FileExistsError(out)
    combined = []
    for mode in ('edit', 'play'):
        sub = out / mode
        project = stage(sub / 'project', with_startup=True, profile=profile)
        capture = sub / 'out'
        args = (['-runTests', '-testPlatform', 'EditMode', '-testResults', str(sub / 'results.xml')]
                if mode == 'edit' else ['-executeMethod', 'DefaultPresetsProbe.RecordPlay'])
        env = {VARIABLE: str(capture)}
        if profile != 'default':
            env[PROFILE_VAR] = profile
        job = editor_runner.EditorJob(
            project, sub / 'editor.log', sub, args, batch=True, graphics=True,
            env=env, timeout=300, label=f'defaultpresets-{profile}-{label}-{mode}',
        )
        print(editor_runner.summary(editor_runner.run(job)))
        if problem := editor_runner.result_problem(sub, gpu=True):
            raise RuntimeError(problem)
        combined.extend(read_rows(capture / 'values.jsonl'))
    write_rows(out / 'values.jsonl', combined)
    print(out / 'values.jsonl')


def publish(label_a, label_b, profile='default'):
    a = run_root(PROBE, f'record-{profile}-{label_a}') / 'values.jsonl'
    b = run_root(PROBE, f'record-{profile}-{label_b}') / 'values.jsonl'
    if a.read_text() != b.read_text():
        raise RuntimeError(f'captures differ: {a} vs {b}')
    ref = ref_path(profile)
    ref.parent.mkdir(parents=True, exist_ok=True)
    shutil.copy2(a, ref)
    print('published', ref)


def gate_profile(label, profile):
    out = run_root(PROBE, f'gate-{profile}-{label}')
    if out.exists():
        shutil.rmtree(out)
    combined = []
    cli = value_probe.engine_cli()
    prefix = [str(value_probe.LAUNCHER), '--kind', 'engine-cpu'] if Path(value_probe.LAUNCHER).exists() else []
    for mode in ('edit', 'play'):
        sub = out / mode
        project = stage(sub / 'project', with_startup=True, profile=profile)
        capture = sub / 'out'
        cmd = prefix + ['timeout', '180', cli, '--project-data', str(sub / 'data')]
        if mode == 'edit':
            cmd += ['test', '-p', str(project), '--platform', 'EditMode']
        else:
            cmd += ['run', '-p', str(project), '--headless', '10', '--size', '96x64', '--no-watch']
        env = dict(os.environ, **{VARIABLE: str(capture)})
        if profile != 'default':
            env[PROFILE_VAR] = profile
        else:
            env.pop(PROFILE_VAR, None)
        with (sub / 'engine.log').open('w') as log:
            subprocess.run(cmd, env=env, stdout=log, stderr=subprocess.STDOUT, check=True)
        combined.extend(read_rows(capture / 'values.jsonl'))
    cand = out / 'values.jsonl'
    write_rows(cand, combined)
    ref = ref_path(profile)
    expected = value_probe.read_values(ref)
    actual = value_probe.read_values(cand)
    matched, failures = value_probe.compare(expected, actual, tolerance=0)
    for failure in failures:
        print(json.dumps(failure))
    tag = 'defaultpresets' if profile == 'default' else f'defaultpresets ({profile})'
    print(f'{tag}: {matched}/{len(expected)} values matched ({len(failures)} failures)')
    return 1 if failures else 0


def gate(label, profile='all'):
    profiles = ('default', 'legacy-v1') if profile == 'all' else (profile,)
    rc = 0
    for prof in profiles:
        rc |= gate_profile(label, prof)
    return rc


def main():
    p = argparse.ArgumentParser()
    sub = p.add_subparsers(dest='cmd', required=True)
    sub.add_parser('create')
    r = sub.add_parser('record')
    r.add_argument('--label', required=True)
    r.add_argument('--profile', default='default', choices=('default', 'legacy-v1'))
    pub = sub.add_parser('publish')
    pub.add_argument('a')
    pub.add_argument('b')
    pub.add_argument('--profile', default='default', choices=('default', 'legacy-v1'))
    g = sub.add_parser('gate')
    g.add_argument('--label', default='check')
    g.add_argument('--profile', default='all', choices=('all', 'default', 'legacy-v1'))
    args = p.parse_args()
    if args.cmd == 'create':
        create_assets()
    elif args.cmd == 'record':
        record(args.label, args.profile)
    elif args.cmd == 'publish':
        publish(args.a, args.b, args.profile)
    elif args.cmd == 'gate':
        return gate(args.label, args.profile)
    return 0


if __name__ == '__main__':
    sys.exit(main())
