#!/usr/bin/env python3
"""Record and check texture importer platform names and legacy alpha selection."""
import argparse
from pathlib import Path
import sys

PROBE = Path(__file__).resolve().parent
sys.path.insert(0, str(PROBE.parents[1]))
from probe_paths import private_label  # noqa: E402
import value_probe  # noqa: E402

BASE = [(PROBE.parent/'imguiskin', ('Assets/Scenes',)),
        (PROBE.parent/'analyticssession', ('ProjectSettings',)),
        (PROBE.parent/'textureplatforms', ('Assets/Textures/Set.png', 'Assets/Textures/Set.png.meta'))]
METHOD = 'TexturePlatformNamesProbe.Record'
VARIABLE = 'TEXTURE_PLATFORM_NAMES_OUT'


def configure(project):
    path = project/'Assets/Textures/Set.png.meta'
    before, start, rest = path.read_bytes().partition(b'    buildTarget: Standalone\n')
    entry, end, after = rest.partition(b'  - serializedVersion:')
    size = b'    maxTextureSize: 2048\n'
    overridden = b'    overridden: 0\n'
    if not start or not end or entry.count(size) != 1 or entry.count(overridden) != 1:
        raise ValueError('expected the original Standalone texture settings')
    entry = entry.replace(size, b'    maxTextureSize: 1024\n').replace(overridden, b'    overridden: 1\n')
    path.write_bytes(before + start + entry + end + after)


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
        value_probe.record(PROBE, METHOD, VARIABLE, args.label, batch=True, base=BASE, macos_batch=True,
                           configure=configure)
        value_probe.seal_value_capture(value_probe.run_root(PROBE, args.label).resolve())
        return 0
    if args.mode == 'publish':
        roots = [value_probe.run_root(PROBE, label).resolve() for label in args.labels]
        value_probe.verify_sealed_value_repeats(roots)
        return value_probe.publish(PROBE, args.labels)
    return value_probe.gate(PROBE, VARIABLE, args.label, 0, ['--headless', '120'], base=BASE, configure=configure,
                            engine_env=lambda _: {'TEXTURE_PLATFORM_NAMES_ENGINE': '1'})


if __name__ == '__main__':
    sys.exit(main())
