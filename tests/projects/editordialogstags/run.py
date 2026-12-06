#!/usr/bin/env python3
"""Record and verify EditorUtility dialog opt-out, InternalEditorUtility.IsMobilePlatform and RemoveTag."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import sys
import time

PROBE = Path(__file__).resolve().parent
sys.path.insert(0, str(PROBE.parents[1]))
sys.dont_write_bytecode = True
import editor_runner  # noqa: E402
import value_probe  # noqa: E402
from probe_paths import run_root  # noqa: E402

BASE = [(PROBE.parent / 'imguiskin', ('Assets/Scenes', 'Assets/Editor')),
        (PROBE.parent / 'analyticssession', ('ProjectSettings', 'Packages'))]
EDIT_VAR = 'EDITOR_DIALOGS_TAGS_OUT'
CYCLE_VAR = 'EDITOR_REMOVE_TAG_CYCLE_OUT'
REST_VAR = 'EDITOR_DIALOGS_TAGS_REST_OUT'
PROFILES = ('edit', 'cycle', 'rest')
EDIT_ENTRY = (
    'using UnityEditor;\n'
    'public static class EditorDialogsTagsEntry {\n'
    '    [InitializeOnLoadMethod]\n'
    '    static void Boot() => EditorApplication.delayCall += () => { try { EditorDialogsTagsProbe.Record(); } finally { EditorApplication.Exit(0); } };\n'
    '}\n'
)
REST_ENTRY = (
    'using UnityEditor;\n'
    'public static class EditorDialogsTagsRestEntry {\n'
    '    [InitializeOnLoadMethod]\n'
    '    static void Boot() => EditorApplication.delayCall += () => { try { EditorDialogsTagsRestProbe.Record(); } finally { EditorApplication.Exit(0); } };\n'
    '}\n'
)


def reference_profile(profile):
    return 'edit-macos' if profile == 'edit' and sys.platform == 'darwin' else profile


def record(profile, label):
    if profile in ('edit', 'rest'):
        out = run_root(PROBE, label)
        project = value_probe.assemble(PROBE, out, BASE)
        capture = out / 'capture'
        capture.mkdir(parents=True)
        method = 'EditorDialogsTagsProbe.RecordAndExit' if profile == 'edit' else 'EditorDialogsTagsRestProbe.RecordAndExit'
        env_var = EDIT_VAR if profile == 'edit' else REST_VAR
        job = editor_runner.EditorJob(project, out / 'editor.log', out,
                                      ['-executeMethod', method],
                                      batch=True, graphics=False, env={env_var: str(capture)},
                                      timeout=600, label=f'editordialogstags-{profile}-{label}')
        print(editor_runner.summary(editor_runner.run(job)))
        problem = editor_runner.result_problem(out, gpu=False) or editor_runner.jsonl_complete()(capture)
        if problem:
            raise SystemExit(f'{out}: {problem}')
        print('captured', capture)
        return 0
    out = run_root(PROBE, label)
    value_probe.record(PROBE, 'EditorRemoveTagCycleProbe.Record', CYCLE_VAR, label,
                       batch=True, base=BASE, macos_batch=True)
    capture = out / 'capture'
    values = value_probe.read_values(capture / value_probe.VALUES)
    states = ('edit.seeded', 'play.initial', 'edit.afterPlay')
    if [str(values.get(k, '')).split('|', 1)[0] for k in states] != ['False', 'True', 'False']:
        raise SystemExit(f'{out}: did not complete Edit -> Play -> Edit cycle')
    print('captured', capture)
    return 0


def publish(profile, labels):
    roots = [run_root(PROBE, label) for label in labels]
    captures = [r / 'capture' for r in roots]
    names = lambda _: [value_probe.VALUES]
    def write(target, first):
        target.mkdir(parents=True)
        (target / value_probe.VALUES).write_bytes((first / value_probe.VALUES).read_bytes())
        print('published', target)
    for capture, root in zip(captures, roots):
        (capture / editor_runner.RESULT).write_bytes((root / editor_runner.RESULT).read_bytes())
    return editor_runner.publish(captures, value_probe.reference_dir(PROBE, profile=reference_profile(profile)),
                                 names, write, complete=[editor_runner.jsonl_complete()], gpu=False)


def gate_profile(profile, label):
    out = run_root(PROBE, label)
    project = value_probe.assemble(PROBE, out, BASE)
    capture = out / 'engine'
    capture.mkdir(parents=True)
    prefs_dir = out / 'prefs'
    prefs_dir.mkdir(parents=True)
    env = {**os.environ, 'UNBOUND_EDITOR_PREFS': str(prefs_dir)}
    if profile == 'edit':
        (project / 'Assets/Editor/EditorDialogsTagsEntry.cs').write_text(EDIT_ENTRY)
        cmd = [value_probe.engine_cli(), 'test', '-p', str(project), '--platform', 'EditMode',
               '--results', str(out / 'results.xml')]
        env[EDIT_VAR] = str(capture)
    elif profile == 'rest':
        (project / 'Assets/Editor/EditorDialogsTagsRestEntry.cs').write_text(REST_ENTRY)
        cmd = [value_probe.engine_cli(), 'test', '-p', str(project), '--platform', 'EditMode',
               '--results', str(out / 'results.xml')]
        env[REST_VAR] = str(capture)
    else:
        cmd = [value_probe.engine_cli(), 'test', '-p', str(project), '--platform', 'EditMode',
               '--results', str(out / 'results.xml')]
        env[CYCLE_VAR] = str(capture)
        env['EDITOR_REMOVE_TAG_CYCLE_ENGINE'] = '1'
    if value_probe.LAUNCHER.exists():
        cmd = [str(value_probe.LAUNCHER), '--kind', 'engine-cpu', 'timeout', '300', *cmd]
    with (out / 'engine.log').open('w') as log:
        code = subprocess.run(cmd, env=env, stdout=log, stderr=subprocess.STDOUT).returncode
    expected = value_probe.read_values(value_probe.reference_dir(PROBE, profile=reference_profile(profile)) / value_probe.VALUES)
    try:
        actual = value_probe.read_values(capture / value_probe.VALUES)
    except (OSError, ValueError) as error:
        print(f'editordialogstags {profile}: no complete engine capture ({error}); engine exit {code}; log {out}/engine.log')
        return 1
    failures = 0
    for key in sorted(expected.keys() | actual.keys()):
        if expected.get(key) == actual.get(key):
            continue
        print(f'DIFF [{profile}] {key}\n  expected: {expected.get(key)!r}\n  actual:   {actual.get(key)!r}')
        failures += 1
    matched = sum(1 for k in expected if expected[k] == actual.get(k))
    print(f'editordialogstags {profile}: {matched}/{len(expected)} values match, {failures} failures; engine exit {code}; logs {out}')
    return 1 if failures or code else 0


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('mode', choices=('record', 'publish', 'gate'))
    parser.add_argument('labels', nargs='*')
    parser.add_argument('--label', default=f'check-{time.time_ns()}')
    parser.add_argument('--profile', choices=PROFILES)
    args = parser.parse_intermixed_args()
    if any(not l or Path(l).name != l or l in ('.', '..') for l in (args.label, *args.labels)):
        parser.error('labels must be single directory names')
    if args.mode in ('record', 'publish') and args.profile is None:
        parser.error('record and publish require --profile')
    if args.mode == 'record':
        return record(args.profile, args.label)
    if args.mode == 'publish':
        return publish(args.profile, args.labels)
    results = []
    for p in PROFILES:
        if args.profile in (p, None):
            results.append(gate_profile(p, f'{args.label}-{p}'))
    return 1 if any(results) else 0


if __name__ == '__main__':
    sys.exit(main())
