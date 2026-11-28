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
    args = parser.parse_args()
    if args.mode == 'publish':
        return value_probe.publish(ROOT, args.labels, profile=PROFILE)
    label, = args.labels
    if args.mode == 'record':
        value_probe.record(ROOT, 'ProbeRunner.Record', VARIABLE, label, batch=True, macos_batch=True)
        return 0
    return value_probe.gate(ROOT, VARIABLE, label, 0, ['--frames', '240', '--size', '96x64'],
                            profile=PROFILE)


if __name__ == '__main__':
    sys.exit(main())
