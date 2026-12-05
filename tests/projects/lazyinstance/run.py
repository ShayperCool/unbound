#!/usr/bin/env python3
"""LazyLoadReference and instance ID parity probe (async single scene, bundles, saving new objects, YAML save)."""
import argparse
import json
import shutil
import sys
import time
from pathlib import Path

PROBE = Path(__file__).resolve().parent
TESTS = PROBE.parents[1]
sys.path.insert(0, str(TESTS))
import value_probe  # noqa: E402

VARIABLE = 'LAZY_INSTANCE_OUT'
METHOD = 'LazyInstanceProbe.Record'
BASE = [
    (PROBE.parent / 'lifecycle', ('Packages', 'ProjectSettings')),
    (PROBE.parent / 'instanceids', (
        'Assets/Scenes/Probe.unity', 'Assets/Scenes/Probe.unity.meta',
        'Assets/Scenes/Single.unity', 'Assets/Scenes/Single.unity.meta',
        'Assets/Scripts/IdMarker.cs', 'Assets/Scripts/IdMarker.cs.meta',
    )),
    (PROBE.parent / 'assetbundles', (
        'Assets/Scripts/ProbeComponent.cs', 'Assets/Scripts/ProbeComponent.cs.meta',
        'Assets/Scripts/ProbeData.cs', 'Assets/Scripts/ProbeData.cs.meta',
    )),
]

BUILD_SETTINGS = (
    "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1045 &1\nEditorBuildSettings:\n"
    "  m_ObjectHideFlags: 0\n  serializedVersion: 2\n  m_Scenes:\n"
    "  - enabled: 1\n    path: Assets/Scenes/Probe.unity\n    guid: 344727c9ee7f4b6c8b957a997f98bb31\n"
    "  - enabled: 1\n    path: Assets/Scenes/Single.unity\n    guid: 644727c9ee7f4b6c8b957a997f98bb31\n"
    "  m_configObjects: {}\n  m_UseUCBPForAssetBundles: 0\n"
)


def configure(project):
    (project / 'ProjectSettings/EditorBuildSettings.asset').write_text(BUILD_SETTINGS)
    dependencies = {
        'com.unity.modules.physics': '1.0.0',
        'com.unity.modules.jsonserialize': '1.0.0',
        'com.unity.modules.assetbundle': '1.0.0',
    }
    (project / 'Packages/manifest.json').write_text(json.dumps({'dependencies': dependencies}, indent=2) + '\n')
    bundles_src = PROBE.parent / 'assetbundles/Reference/bundles/lz4'
    bundles_dst = project / 'Assets/StreamingAssets/bundles'
    bundles_dst.mkdir(parents=True, exist_ok=True)
    for name in ('things', 'scene'):
        shutil.copyfile(bundles_src / name, bundles_dst / name)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('mode', choices=('record', 'publish', 'gate'))
    parser.add_argument('labels', nargs='*')
    parser.add_argument('--label', default=f'check-{time.time_ns()}')
    args = parser.parse_args()
    if any(Path(label).name != label for label in (args.label, *args.labels)):
        parser.error('labels must be single directory names')
    if args.mode == 'record':
        value_probe.record(PROBE, METHOD, VARIABLE, args.label, batch=True, base=BASE,
                           macos_batch=True, configure=configure)
        return 0
    if args.mode == 'publish':
        return value_probe.publish(PROBE, args.labels)
    return value_probe.gate(PROBE, VARIABLE, args.label, 0, ['--headless', '240'], base=BASE, configure=configure)


if __name__ == '__main__':
    sys.exit(main())
