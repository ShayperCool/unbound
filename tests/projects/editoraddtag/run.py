#!/usr/bin/env python3
"""Record and verify Editor tag addition and the return from Play mode."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import sys

PROBE = Path(__file__).resolve().parent
sys.path.insert(0, str(PROBE.parents[1]))
from probe_paths import private_label  # noqa: E402
import value_probe  # noqa: E402

BASE = [(PROBE.parent/'imguiskin', ('Assets/Scenes', 'Assets/Editor')),
        (PROBE.parent/'analyticssession', ('ProjectSettings', 'Packages'))]
VARIABLE = 'EDITOR_ADD_TAG_OUT'
CYCLE_VARIABLE = 'EDITOR_ADD_TAG_CYCLE_OUT'
PROFILES = {'edit': 'EditorAddTagProbe.Record', 'play': 'ImguiSkinRunner.Record',
            'cycle': 'EditorAddTagCycleProbe.Record'}


def verify_profile(root, profile):
    launch = json.loads((root/value_probe.editor_runner.RESULT).read_text())
    command = launch['command']
    method = command[command.index('-executeMethod') + 1] if '-executeMethod' in command else None
    if method != PROFILES[profile]:
        raise SystemExit(f'{root.name} did not launch the {profile} recording method')
    values = value_probe.read_values(root/'capture'/value_probe.VALUES)
    if profile == 'cycle':
        states = ('edit.initial', 'play.initial', 'edit.afterPlay')
        if [str(values.get(key, '')).split('|', 1)[0] for key in states] != ['False', 'True', 'False']:
            raise SystemExit(f'{root.name} did not complete an Edit to Play to Edit cycle')
    elif values.get('initial.playing') != str(profile == 'play'):
        raise SystemExit(f'{root.name} did not record in {profile} mode')


def gate_editor_session(profile, label):
    out = value_probe.run_root(PROBE, label)
    project = value_probe.assemble(PROBE, out, BASE)
    capture = out/'engine'
    capture.mkdir(parents=True)
    command = [value_probe.engine_cli(), 'test', '-p', str(project), '--platform', 'EditMode',
               '--results', str(out/'results.xml')]
    variable, trigger = ((CYCLE_VARIABLE, 'EDITOR_ADD_TAG_CYCLE_ENGINE') if profile == 'cycle'
                         else (VARIABLE, 'EDITOR_ADD_TAG_ENGINE_EDIT'))
    env = {**os.environ, variable: str(capture), trigger: '1'}
    with (out/'engine.log').open('w') as log:
        code = subprocess.run([str(value_probe.LAUNCHER), '--kind', 'engine-cpu', 'timeout', '120', *command],
                              env=env, stdout=log, stderr=subprocess.STDOUT).returncode
    reference = value_probe.reference_dir(PROBE, profile=profile)/value_probe.VALUES
    expected = value_probe.read_values(reference)
    try:
        actual = value_probe.read_values(capture/value_probe.VALUES)
    except (OSError, ValueError) as error:
        print(f'{PROBE.name} {profile}: no complete engine capture ({error}); engine exit {code}; log {out}/engine.log')
        return 1
    matched, failures = value_probe.compare(expected, actual, 0)
    for failure in failures:
        print(json.dumps(failure))
    print(f'{PROBE.name} {profile}: {matched}/{len(expected)} values match, {len(failures)} failures; engine exit {code}; logs {out}')
    return int(bool(failures or code))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('mode', choices=('record', 'publish', 'gate'))
    parser.add_argument('labels', nargs='*')
    parser.add_argument('--label', default=private_label())
    parser.add_argument('--profile', choices=PROFILES)
    args = parser.parse_intermixed_args()
    if any(not label or label in ('.', '..') or Path(label).name != label for label in (args.label, *args.labels)):
        parser.error('labels must be single directory names')
    if args.mode in ('record', 'publish') and args.profile is None:
        parser.error('record and publish require a profile')
    if args.mode == 'record':
        variable = CYCLE_VARIABLE if args.profile == 'cycle' else VARIABLE
        value_probe.record(PROBE, PROFILES[args.profile], variable, args.label, batch=True, base=BASE, macos_batch=True)
        root = value_probe.run_root(PROBE, args.label).resolve()
        verify_profile(root, args.profile)
        value_probe.seal_value_capture(root)
        return 0
    if args.mode == 'publish':
        roots = [value_probe.run_root(PROBE, label).resolve() for label in args.labels]
        value_probe.verify_sealed_value_repeats(roots)
        for root in roots:
            verify_profile(root, args.profile)
        return value_probe.publish(PROBE, args.labels, profile=args.profile)
    results = []
    for profile in ('edit', 'cycle'):
        if args.profile in (profile, None):
            results.append(gate_editor_session(profile, f'{args.label}-{profile}'))
    if args.profile in ('play', None):
        results.append(value_probe.gate(PROBE, VARIABLE, f'{args.label}-play', 0, ['--headless','120'],
                                        base=BASE, profile='play'))
    return int(any(results))


if __name__ == '__main__':
    sys.exit(main())
