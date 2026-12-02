#!/usr/bin/env python3
"""Record and compare TextEventManager/FastAction, TextResourceManager, FontEngineEditorUtilities.SetAtlasTextureIsReadable, and AnimationMode playback/events in Unity 6000.0."""
import argparse
from pathlib import Path
import sys
import time

PROBE = Path(__file__).resolve().parent
sys.path.insert(0, str(PROBE.parents[1]))
import value_probe  # noqa: E402

VARIABLE = 'TEXTCORE_EVENTS_OUT'


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('mode', choices=('record', 'publish', 'gate'))
    parser.add_argument('labels', nargs='*')
    parser.add_argument('--label', default=f'check-{time.time_ns()}')
    args = parser.parse_args()
    if any(Path(label).name != label for label in (args.label, *args.labels)):
        parser.error('labels must be single directory names')
    if args.mode == 'record':
        value_probe.record(PROBE, 'TextCoreEventsRunner.Record', VARIABLE, args.label, batch=False)
        return 0
    if args.mode == 'publish':
        return value_probe.publish(PROBE, args.labels)
    return value_probe.gate(PROBE, VARIABLE, args.label, 0, ['--headless', '120'])


if __name__ == '__main__':
    sys.exit(main())
