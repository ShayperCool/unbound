#!/usr/bin/env python3
"""Record and compare startup import load-time dirtying, unsaved dirty persistence, and jobs across Play domain reload."""
import argparse
from pathlib import Path
import sys
import time

PROBE = Path(__file__).resolve().parent
sys.path.insert(0, str(PROBE.parents[1]))
import value_probe  # noqa: E402

BASE = [(PROBE.parent / 'compileevents', ('Assets/Scenes', 'Packages', 'ProjectSettings/EditorBuildSettings.asset')),
        (PROBE.parent / 'scenereloadoff', ('ProjectSettings/EditorSettings.asset',))]
VARIABLE = 'STARTUP_IMPORT_DIRTY_OUT'


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('mode', choices=('record', 'publish', 'gate'))
    parser.add_argument('labels', nargs='*')
    parser.add_argument('--label', default=f'check-{time.time_ns()}')
    args = parser.parse_args()
    if any(label in ('.', '..') or Path(label).name != label for label in (args.label, *args.labels)):
        parser.error('labels must be single directory names')
    if args.mode == 'publish':
        value_probe.verify_sealed_value_repeats([value_probe.run_root(PROBE, label).resolve() for label in args.labels])
        return value_probe.publish(PROBE, args.labels)
    if args.mode == 'record':
        value_probe.record(PROBE, 'StartupImportDirtyProbe.Record', VARIABLE, args.label, batch=True,
                           timeout=300, base=BASE)
        value_probe.seal_value_capture(value_probe.run_root(PROBE, args.label).resolve())
        return 0
    return value_probe.gate(PROBE, VARIABLE, args.label, 0, ['--headless', '60'], base=BASE)


if __name__ == '__main__':
    sys.exit(main())
