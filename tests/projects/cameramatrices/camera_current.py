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
    parser.add_argument('--profile', choices=('setup-current', 'setup-lifecycle'), default='setup-current')
    args = parser.parse_args()
    if args.mode == 'publish':
        sys.exit(value_probe.publish(ROOT, args.labels, profile=args.profile))
    label, = args.labels
    lifecycle = args.profile == 'setup-lifecycle'
    base = (ROOT.parent / 'uitkimmediate', ('Assets/Resources',)) if lifecycle else None
    output = 'CAMERA_SETUP_LIFECYCLE_OUT' if lifecycle else 'CAMERA_SETUP_CURRENT_OUT'
    if args.mode == 'record':
        value_probe.record(ROOT, 'ProbeRunner.Record', output, label, batch=not lifecycle, base=base)
    else:
        frames = '240' if lifecycle else '10'
        sys.exit(value_probe.gate(ROOT, output, label, 0, ['--frames', frames, '--size', '96x64'],
                                  base=base, profile=args.profile))
