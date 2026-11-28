#!/usr/bin/env python3
"""Record and compare startup import update callbacks with and without a Play domain reload."""
import argparse
from pathlib import Path
import re
import sys
import time

PROBE = Path(__file__).resolve().parent
sys.path.insert(0, str(PROBE.parents[1]))
import value_probe  # noqa: E402

BASE = [(PROBE.parent/'compileevents', ('Assets/Scenes', 'Packages', 'ProjectSettings/EditorBuildSettings.asset')),
        (PROBE.parent/'scenereloadoff', ('ProjectSettings/EditorSettings.asset',))]
VARIABLE = 'STARTUP_EDITOR_UPDATES_OUT'
PROFILES = {'reload': 0, 'keep': 1}


def settings(project, options):
    path = project/'ProjectSettings/EditorSettings.asset'
    text, count = re.subn(r'(?m)^  m_EnterPlayModeOptions: 0$',
                          f'  m_EnterPlayModeOptions: {options}', path.read_text())
    if count != 1:
        raise ValueError('expected one Enter Play Mode Options setting')
    path.write_text(text)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('mode', choices=('record', 'publish', 'gate'))
    parser.add_argument('labels', nargs='*')
    parser.add_argument('--label', default=f'check-{time.time_ns()}')
    parser.add_argument('--profile', choices=PROFILES, help='record one profile')
    args = parser.parse_args()
    if args.profile and args.mode != 'record':
        parser.error('--profile is for record only')
    if any(label in ('.', '..') or Path(label).name != label for label in (args.label, *args.labels)):
        parser.error('labels must be single directory names')
    if args.mode == 'publish':
        for profile in PROFILES:
            labels = [f'{label}-{profile}' for label in args.labels]
            value_probe.verify_sealed_value_repeats([value_probe.run_root(PROBE, label).resolve() for label in labels])
            if result := value_probe.publish(PROBE, labels, profile=profile):
                return result
        return 0
    results = []
    profiles = (args.profile,) if args.profile else PROFILES
    for profile in profiles:
        label = f'{args.label}-{profile}'

        def configure(project):
            settings(project, PROFILES[profile])

        if args.mode == 'record':
            value_probe.record(PROBE, 'StartupEditorUpdatesProbe.Record', VARIABLE, label, batch=True,
                               timeout=300, base=BASE, configure=configure)
            value_probe.seal_value_capture(value_probe.run_root(PROBE, label).resolve())
        else:
            results.append(value_probe.gate(PROBE, VARIABLE, label, 0, ['--headless', '60'],
                                            base=BASE, configure=configure, profile=profile))
    return max(results, default=0)


if __name__ == '__main__':
    sys.exit(main())
