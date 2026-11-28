#!/usr/bin/env python3
"""Compare registry resolution and the lock written for a built-in feature set."""
import argparse
import difflib
import hashlib
import json
from pathlib import Path
import shutil
import sys
import tarfile
from tempfile import TemporaryDirectory

ROOT = Path(__file__).resolve().parent
sys.path.insert(0, str(ROOT.parents[1]))
import value_probe
from probe_paths import editor_path, run_root

FEATURE = 'com.unity.feature.2d'
PINS = {'com.unity.2d.animation': '10.1.4', 'com.unity.2d.psdimporter': '9.0.3'}
SCENARIOS = ('lower-pins', 'pins-only', 'matching-pins', 'higher-pins', 'nonregistry', 'transitive-local')
LOCAL_PACKAGES = {'Packages/com.unity.2d.pixel-perfect': ('com.unity.2d.pixel-perfect', '5.0.0'),
                  'ShapeStub': ('com.unity.2d.spriteshape', '10.0.0')}
COMMON_NAME = 'com.unity.2d.common'
COMMON_VERSION = '9.1.1'
COMMON_DIR = 'FeatureCommon'


def lock_path(run):
    return run / 'project/Packages/packages-lock.json'


def manifest_for(scenario):
    manifest = json.loads((ROOT / 'Packages/manifest.json').read_text())
    dependencies = {name: version for name, version in manifest['dependencies'].items()
                    if name.startswith('com.unity.modules.')}
    dependencies.update(PINS)
    if scenario != 'pins-only':
        dependencies[FEATURE] = '2.0.1'
    if scenario == 'matching-pins':
        lower = value_probe.reference_dir(ROOT, profile='feature-lower-pins')
        result = json.loads((lower / 'packages-lock.json').read_text())['dependencies']
        dependencies.update({name: result[name]['version'] for name in PINS})
    if scenario == 'higher-pins':
        dependencies.update({'com.unity.2d.spriteshape': '10.1.1', 'com.unity.2d.pixel-perfect': '5.1.1'})
    if scenario == 'nonregistry':
        dependencies.update({'com.unity.2d.pixel-perfect': '5.0.3', 'com.unity.2d.spriteshape': 'file:../ShapeStub'})
    if scenario == 'transitive-local':
        dependencies[COMMON_NAME] = f'file:../{COMMON_DIR}'
    manifest['dependencies'] = dependencies
    return (json.dumps(manifest, indent=2) + '\n').encode()


def stamp(run, scenario):
    expected_manifest = manifest_for(scenario)
    manifest = run / 'project/Packages/manifest.json'
    settings = run / 'project/ProjectSettings/ProjectVersion.txt'
    release = value_probe.unity_version()
    if manifest.read_bytes() != expected_manifest or f'm_EditorVersion: {release}' not in settings.read_text().splitlines():
        raise SystemExit(f'{run.name}: manifest or release does not match {scenario}')
    result_path = run / value_probe.editor_runner.RESULT
    result = json.loads(result_path.read_text())
    if Path(result['project']).resolve() != (run / 'project').resolve():
        raise SystemExit(f'{run.name}: Editor launch belongs to a different project copy')
    inputs = [manifest, settings, lock_path(run), run / 'capture/values.jsonl', result_path]
    if scenario == 'nonregistry':
        for directory, (name, version) in LOCAL_PACKAGES.items():
            path = run / 'project' / directory / 'package.json'
            if json.loads(path.read_text()) != {'name': name, 'version': version}:
                raise SystemExit(f'{run.name}: {directory} does not match the package fixture')
            inputs.append(path)
    if scenario == 'transitive-local':
        path = run / 'project' / COMMON_DIR / 'package.json'
        package = json.loads(path.read_text())
        if (package['name'], package['version']) != (COMMON_NAME, COMMON_VERSION):
            raise SystemExit(f'{run.name}: {COMMON_DIR} does not match the package fixture')
        inputs.append(path)
    return {'scenario': scenario, 'release': release,
            'files': {str(path.relative_to(run)): hashlib.sha256(path.read_bytes()).hexdigest()
                      for path in inputs}}


def allowed_lock_bytes(expected, orders, actual):
    if actual == expected:
        return True
    if not orders.is_file():
        return False
    adjusted = json.loads(expected)
    if expected != formatted_lock(adjusted):
        return False
    for name, order in json.loads(orders.read_text()).items():
        original = adjusted['dependencies'][name]['dependencies']
        if set(order) != set(original) or len(order) != len(original):
            raise ValueError(f'{orders}: invalid recorded key order for {name}')
        adjusted['dependencies'][name]['dependencies'] = {key: original[key] for key in order}
    return actual == formatted_lock(adjusted)


def formatted_lock(lock):
    return (json.dumps(lock, indent=2, ensure_ascii=False) + '\n').encode()


def install_local_common(project):
    editor = editor_path()
    data = editor.parents[1] if sys.platform == 'darwin' else editor.parent / 'Data'
    tarball = data / 'Resources/PackageManager/Editor' / f'{COMMON_NAME}-{COMMON_VERSION}.tgz'
    with TemporaryDirectory(dir=project.parent) as temporary:
        with tarfile.open(tarball, 'r:gz') as archive:
            archive.extractall(temporary, filter='data')
        shutil.move(Path(temporary) / 'package', project / COMMON_DIR)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('mode', choices=('record', 'publish', 'gate'))
    parser.add_argument('scenario', choices=SCENARIOS)
    parser.add_argument('labels', nargs='+')
    args = parser.parse_args()
    profile = 'feature-' + args.scenario
    reference = value_probe.reference_dir(ROOT, profile=profile)
    if args.mode == 'publish':
        runs = [run_root(ROOT, label) for label in args.labels]
        if len(runs) < 2 or len(set(runs)) != len(runs):
            raise SystemExit('publish requires two independent Editor runs')
        launches = set()
        for run in runs:
            recorded = json.loads((run / 'feature-capture.json').read_text())
            if stamp(run, args.scenario) != recorded:
                raise SystemExit(f'{run.name}: capture does not match its recorded scenario')
            launch = recorded['files'][value_probe.editor_runner.RESULT]
            if launch in launches:
                raise SystemExit(f'{run.name}: Editor launch was already counted')
            launches.add(launch)
        locks = [lock_path(run) for run in runs]
        first = locks[0].read_bytes()
        if any(path.read_bytes() != first for path in locks[1:]):
            raise SystemExit('publish requires two agreeing Editor locks')
        code = value_probe.publish(ROOT, args.labels, profile=profile)
        if code:
            return code
        shutil.copyfile(locks[0], reference / 'packages-lock.json')
        return 0
    label, = args.labels
    expected_manifest = manifest_for(args.scenario)
    run = run_root(ROOT, label)

    def scenario(project):
        (project / 'Packages/manifest.json').write_bytes(expected_manifest)
        lock_path(project.parent).unlink(missing_ok=True)
        if args.scenario == 'nonregistry':
            for directory, (name, version) in LOCAL_PACKAGES.items():
                target = project / directory
                target.mkdir(parents=True)
                (target / 'package.json').write_text(json.dumps({'name': name, 'version': version}) + '\n')
        if args.scenario == 'transitive-local':
            install_local_common(project)

    if args.mode == 'record':
        value_probe.record(ROOT, 'PackageResolveProbe.Record', 'PACKAGE_RESOLVE_OUT', label,
                           batch=True, configure=scenario, timeout=300)
        (run / 'feature-capture.json').write_text(json.dumps(stamp(run, args.scenario), indent=2) + '\n')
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

    expected_bytes, actual_bytes = expected.read_bytes(), actual.read_bytes()
    expected_text, actual_text = expected_bytes.decode(), actual_bytes.decode()
    difference = actual.parents[2] / 'lock.diff'
    difference.write_text(''.join(difflib.unified_diff(expected_text.splitlines(keepends=True),
                                                     actual_text.splitlines(keepends=True),
                                                     str(expected), str(actual))))
    if not allowed_lock_bytes(expected_bytes, reference / 'dependency-order.json', actual_bytes):
        print(f'{profile}: unexpected lock bytes; see {difference}')
        return 1
    print(f'{profile}: engine lock matches the recorded dependency ordering difference at {difference}')
    return code


if __name__ == '__main__':
    sys.exit(main())
