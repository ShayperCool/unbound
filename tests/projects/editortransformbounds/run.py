#!/usr/bin/env python3
"""Record and check world-space editor bounds transformation."""
import argparse
from pathlib import Path
import sys

PROBE = Path(__file__).resolve().parent
sys.path.insert(0, str(PROBE.parents[1]))
from probe_paths import private_label  # noqa: E402
import value_probe  # noqa: E402

BASE = [(PROBE.parent/'imguiskin', ('Assets/Scenes',)),
        (PROBE.parent/'analyticssession', ('ProjectSettings',))]
METHOD = 'EditorTransformBoundsProbe.Record'
VARIABLE = 'EDITOR_TRANSFORM_BOUNDS_OUT'


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('mode', choices=('record', 'publish', 'gate'))
    parser.add_argument('labels', nargs='*')
    parser.add_argument('--label', default=private_label())
    args = parser.parse_args()
    if any(not label or label in ('.', '..') or Path(label).name != label
           for label in (args.label, *args.labels)):
        parser.error('labels must be single directory names')
    if args.mode == 'record':
        value_probe.record(PROBE, METHOD, VARIABLE, args.label, batch=True, base=BASE, macos_batch=True)
        value_probe.seal_value_capture(value_probe.run_root(PROBE, args.label).resolve())
        return 0
    if args.mode == 'publish':
        roots = [value_probe.run_root(PROBE, label).resolve() for label in args.labels]
        value_probe.verify_sealed_value_repeats(roots)
        return value_probe.publish(PROBE, args.labels)
    return value_probe.gate(PROBE, VARIABLE, args.label, 0.00002, ['--headless', '120'], base=BASE,
                            engine_env=lambda _: {'EDITOR_TRANSFORM_BOUNDS_ENGINE': '1'})


if __name__ == '__main__':
    sys.exit(main())
