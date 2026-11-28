#!/usr/bin/env python3
"""Record and compare stack traces for the standard Debug log levels."""
import argparse
from pathlib import Path
import sys

ROOT = Path(__file__).resolve().parent
sys.path.insert(0, str(ROOT.parents[1]))
import value_probe

VARIABLE = 'LOG_POLICY_PROBE_OUT'
PROFILE = 'log-policy'


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('mode', choices=('record', 'publish', 'gate'))
    parser.add_argument('labels', nargs='+')
    parser.add_argument('--controls', action='store_true')
    args = parser.parse_args()
    variable = 'LOG_POLICY_CONTROLS_OUT' if args.controls else VARIABLE
    profile = 'log-controls' if args.controls else PROFILE
    if args.mode == 'publish':
        return value_probe.publish(ROOT, args.labels, profile=profile)
    label, = args.labels
    if args.mode == 'record':
        value_probe.record(ROOT, 'ProbeRunner.Record', variable, label, batch=True, macos_batch=True)
        return 0
    return value_probe.gate(ROOT, variable, label, 0, ['--frames', '240', '--size', '96x64'],
                            profile=profile)


if __name__ == '__main__':
    sys.exit(main())
