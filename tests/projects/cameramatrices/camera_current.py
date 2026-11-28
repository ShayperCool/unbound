#!/usr/bin/env python3
"""Record and check the camera selected by Camera.SetupCurrent."""
import argparse
from pathlib import Path
import sys

ROOT = Path(__file__).resolve().parent
sys.path.insert(0, str(ROOT.parents[1]))
import value_probe


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('mode', choices=('record', 'publish', 'gate'))
    parser.add_argument('labels', nargs='+')
    args = parser.parse_args()
    if args.mode == 'publish':
        sys.exit(value_probe.publish(ROOT, args.labels, profile='setup-current'))
    label, = args.labels
    if args.mode == 'record':
        value_probe.record(ROOT, 'ProbeRunner.Record', 'CAMERA_SETUP_CURRENT_OUT', label, batch=True)
    else:
        sys.exit(value_probe.gate(ROOT, 'CAMERA_SETUP_CURRENT_OUT', label, 0, ['--frames', '10', '--size', '96x64'],
                                  profile='setup-current'))
