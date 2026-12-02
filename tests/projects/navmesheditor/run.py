#!/usr/bin/env python3
"""Measure UnityEditor.AI.NavMeshBuilder.{BuildNavMesh,BuildNavMeshAsync,BuildNavMeshForMultipleScenes} and NavMeshEditorHelpers.{OpenAgentSettings,OpenAreaSettings,DrawAgentDiagram,DrawBuildDebug,isPackageInstalled,DisplayInstallPackageButtonIfNeeded,SetupLegacyNavigationWindow} in Edit mode."""
from pathlib import Path
import sys

PROBE = Path(__file__).resolve().parent
sys.path.insert(0, str(PROBE.parents[1]))
import value_probe  # noqa: E402

BASE = ('Assets/Scenes', 'Packages', 'ProjectSettings')

if __name__ == '__main__':
    sys.exit(value_probe.main(PROBE, 'NavMeshEditorRunner.Record', 'NAVMESH_EDITOR_OUT',
                              0, ['--headless', '120'], batch=True,
                              base=(PROBE.parent/'navbaked', BASE)))
