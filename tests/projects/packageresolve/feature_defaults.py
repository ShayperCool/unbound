#!/usr/bin/env python3
"""Compare registry resolution and the lock written for a built-in feature set."""
import argparse
import difflib
import json
from pathlib import Path
import shutil
import sys

ROOT = Path(__file__).resolve().parent
sys.path.insert(0, str(ROOT.parents[1]))
import value_probe
from probe_paths import run_root

FEATURE = 'com.unity.feature.2d'
PINS = {'com.unity.2d.animation': '10.1.4', 'com.unity.2d.psdimporter': '9.0.3'}
SCENARIOS = ('lower-pins', 'pins-only', 'matching-pins')


def lock_path(run):
    return run / 'project/Packages/packages-lock.json'


def configure(project, scenario):
    manifest_path = project / 'Packages/manifest.json'
    manifest = json.loads(manifest_path.read_text())
    dependencies = {name: version for name, version in manifest['dependencies'].items()
                    if name.startswith('com.unity.modules.')}
    dependencies.update(PINS)
    if scenario != 'pins-only':
        dependencies[FEATURE] = '2.0.1'
    if scenario == 'matching-pins':
        lower = value_probe.reference_dir(ROOT, profile='feature-lower-pins')
        result = json.loads((lower / 'packages-lock.json').read_text())['dependencies']
        dependencies.update({name: result[name]['version'] for name in PINS})
    manifest['dependencies'] = dependencies
    text = (json.dumps(manifest, indent=2) + '\n').encode()
    manifest_path.write_bytes(text)
    lock_path(project.parent).unlink(missing_ok=True)
    return text


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('mode', choices=('record', 'publish', 'gate'))
    parser.add_argument('scenario', choices=SCENARIOS)
    parser.add_argument('labels', nargs='+')
    args = parser.parse_args()
    profile = 'feature-' + args.scenario
    reference = value_probe.reference_dir(ROOT, profile=profile)
    if args.mode == 'publish':
        locks = [lock_path(run_root(ROOT, label)) for label in args.labels]
        first = locks[0].read_bytes()
        if len(set(args.labels)) < 2 or any(path.read_bytes() != first for path in locks[1:]):
            raise SystemExit('publish requires two agreeing Editor locks')
        code = value_probe.publish(ROOT, args.labels, profile=profile)
        if code:
            return code
        shutil.copyfile(locks[0], reference / 'packages-lock.json')
        return 0
    label, = args.labels
    expected_manifest = None
    run = run_root(ROOT, label)

    def scenario(project):
        nonlocal expected_manifest
        expected_manifest = configure(project, args.scenario)

    if args.mode == 'record':
        value_probe.record(ROOT, 'PackageResolveProbe.Record', 'PACKAGE_RESOLVE_OUT', label,
                           batch=True, configure=scenario, timeout=300)
        if (run / 'project/Packages/manifest.json').read_bytes() != expected_manifest:
            raise SystemExit('Editor changed the configured manifest')
        return 0
    code = value_probe.gate(ROOT, 'PACKAGE_RESOLVE_OUT', label, 0, ['--headless', '30'],
                            configure=scenario, profile=profile)
    if (run / 'project/Packages/manifest.json').read_bytes() != expected_manifest:
        print(f'{profile}: engine changed the configured manifest')
        code = 1
    actual, expected = lock_path(run), reference / 'packages-lock.json'
    if not actual.is_file():
        print(f'{profile}: engine wrote no lock at {actual}')
        return 1
    if actual.read_bytes() == expected.read_bytes():
        print(f'{profile}: engine lock matches Editor bytes')
        return code

    expected_text, actual_text = expected.read_text(), actual.read_text()
    difference = actual.parents[2] / 'lock.diff'
    difference.write_text(''.join(difflib.unified_diff(expected_text.splitlines(keepends=True),
                                                     actual_text.splitlines(keepends=True),
                                                     str(expected), str(actual))))
    if json.loads(actual_text) != json.loads(expected_text):
        print(f'{profile}: engine lock contents differ; see {difference}')
        return 1
    print(f'{profile}: engine lock contents match; authored key-order differences in {difference}')
    return code


if __name__ == '__main__':
    sys.exit(main())
