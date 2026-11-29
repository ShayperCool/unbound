#!/usr/bin/env python3
"""Record and compare UnityEditor EditorUserBuildSettings, EditorUserSettings, and BuildPipeline target mappings in Unity 6000.0."""
import argparse
from pathlib import Path
import sys
import time

PROBE = Path(__file__).resolve().parent
sys.path.insert(0, str(PROBE.parents[1]))
import value_probe  # noqa: E402

BASE = [(PROBE.parent / 'imguiskin', ('Assets/Scenes', 'Assets/Editor')),
        (PROBE.parent / 'analyticssession', ('ProjectSettings',))]
VARIABLE = 'EDITORUSERBUILDSETTINGS_PROBE_OUT'

# Non-default UserSettings/EditorUserSettings.asset matching Unity 6000.0.71f1's serialized format
# (including a private config entry with flags: 1, a public entry with flags: 0, non-default VCS
# and import settings, and non-default import worker counts) so both initial loading and SoftReset()
# are measured against non-default on-disk values.
SEED_USER_SETTINGS = """%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!162 &1
EditorUserSettings:
  m_ObjectHideFlags: 0
  serializedVersion: 4
  m_ConfigSettings:
    SeededPrivate:
      value: 3054571400413f5a01
      flags: 1
    SeededPublic:
      value: 3344560a0c563f5a01
      flags: 0
  m_VCAutomaticAdd: 0
  m_VCDebugCom: 1
  m_VCDebugCmd: 1
  m_VCDebugOut: 1
  m_SemanticMergeMode: 1
  m_DesiredImportWorkerCount: 6
  m_StandbyImportWorkerCount: 5
  m_IdleImportWorkerShutdownDelay: 12345
  m_VCShowFailedCheckout: 0
  m_VCOverwriteFailedCheckoutAssets: 0
  m_VCProjectOverlayIcons: 0
  m_VCHierarchyOverlayIcons: 0
  m_VCOtherOverlayIcons: 0
  m_VCAllowAsyncUpdate: 0
  m_VCScanLocalPackagesOnConnect: 0
  m_ArtifactGarbageCollection: 0
  m_CompressAssetsOnImport: 0
"""


def seed_user_settings(project):
    target = Path(project) / 'UserSettings' / 'EditorUserSettings.asset'
    target.parent.mkdir(parents=True, exist_ok=True)
    target.write_text(SEED_USER_SETTINGS)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('mode', choices=('record', 'publish', 'gate'))
    parser.add_argument('labels', nargs='*')
    parser.add_argument('--label', default=f'check-{time.time_ns()}')
    args = parser.parse_args()
    if any(Path(label).name != label for label in (args.label, *args.labels)):
        parser.error('labels must be single directory names')
    if args.mode == 'record':
        value_probe.record(PROBE, 'ImguiSkinRunner.Record', VARIABLE, args.label, batch=True, base=BASE, macos_batch=True, configure=seed_user_settings)
        return 0
    if args.mode == 'publish':
        return value_probe.publish(PROBE, args.labels)
    return value_probe.gate(PROBE, VARIABLE, args.label, 0, ['--headless', '120'], base=BASE, configure=seed_user_settings)


if __name__ == '__main__':
    sys.exit(main())
