#!/usr/bin/env python3
"""Measure how Unity 6000.0 resolves duplicate [DisallowMultipleComponent] and unique native
components added by PrefabInstance m_AddedComponents or serialized directly on a scene object,
in both Play mode and Edit mode (including PrefabUtility queries and SaveScene)."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import sys

PROBE = Path(__file__).resolve().parent
sys.path.insert(0, str(PROBE.parents[1]))
import value_probe  # noqa: E402
from probe_paths import private_label  # noqa: E402

BASE = (PROBE.parent / 'analyticssession', ('ProjectSettings',))
VARIABLE = 'PREFAB_DUP_COMP_OUT'
ENTRIES = {'play': 'DupCompRunner.Record', 'edit': 'DupCompRunner.RecordEdit'}


def gate(profile, label):
    out = value_probe.run_root(PROBE, label)
    project = value_probe.assemble(PROBE, out, BASE)
    capture = out / 'engine'
    capture.mkdir(parents=True)
    cli = value_probe.engine_cli()
    if profile == 'edit':
        command = [cli, 'test', '-p', str(project), '--platform', 'EditMode', '--results', str(out / 'results.xml')]
    else:
        command = [cli, 'run', '-p', str(project), '--no-watch', '--headless', '120']
    env = {**os.environ, VARIABLE: str(capture)}
    with (out / 'engine.log').open('w') as log:
        code = subprocess.run([str(value_probe.LAUNCHER), '--kind', 'engine-cpu', 'timeout', '240', *command],
                              stdout=log, stderr=subprocess.STDOUT, env=env).returncode
    expected = value_probe.read_values(value_probe.reference_dir(PROBE, profile=profile) / value_probe.VALUES)
    try:
        actual = value_probe.read_values(capture / value_probe.VALUES)
    except (OSError, ValueError) as error:
        print(f'prefabdupcomp {profile}: no complete engine capture ({error}); engine exit {code}; log {out}/engine.log')
        return 1
    matched, failures = value_probe.compare(expected, actual, 0)
    for failure in failures:
        print(json.dumps(failure))
    print(f'prefabdupcomp {profile}: {matched}/{len(expected)} values match, {len(failures)} failures, 0 known residuals; engine exit {code}; logs {out}')
    return int(len(failures) != 0 or code != 0)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('mode', choices=('record', 'publish', 'gate'))
    parser.add_argument('labels', nargs='*')
    parser.add_argument('--label', default=private_label())
    parser.add_argument('--profile', choices=ENTRIES)
    args = parser.parse_intermixed_args()
    if any(Path(label).name != label or label in ('.', '..') for label in (args.label, *args.labels)):
        parser.error('labels must be single directory names')
    if args.mode in ('record', 'publish') and args.profile is None:
        parser.error('select the recorded profile (--profile play or --profile edit)')
    if args.mode == 'record':
        value_probe.record(PROBE, ENTRIES[args.profile], VARIABLE, args.label, batch=True, base=BASE)
        value_probe.seal_value_capture(value_probe.run_root(PROBE, args.label).resolve())
        return 0
    if args.mode == 'publish':
        roots = [value_probe.run_root(PROBE, label).resolve() for label in args.labels]
        value_probe.verify_sealed_value_repeats(roots)
        for root in roots:
            values = value_probe.read_values(root / 'capture' / value_probe.VALUES)
            if values.get('editor.isPlaying') != str(args.profile == 'play'):
                parser.error(f'{root.name} records a different play mode')
        return value_probe.publish(PROBE, args.labels, profile=args.profile)
    profiles = [args.profile] if args.profile else list(ENTRIES)
    return int(any([gate(profile, f'{args.label}-{profile}') for profile in profiles]))


if __name__ == '__main__':
    sys.exit(main())
