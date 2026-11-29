#!/usr/bin/env python3
"""Measure MaterialEditor field GUI methods, obsolete helpers, ShaderUtil.HasInstancing,
EditorGUI.PowerSlider/GetRectsForMiniThumbnailField, and InternalEditorUtility normal-map helpers
in Editor Play mode."""
from pathlib import Path
import sys

PROBE = Path(__file__).resolve().parent
sys.path.insert(0, str(PROBE.parents[1]))
import value_probe  # noqa: E402

BASE = ('Assets/Scenes', 'Assets/Editor', 'Packages', 'ProjectSettings')

if __name__ == '__main__':
    sys.exit(value_probe.main(PROBE, 'ImguiSkinRunner.Record', 'MATERIAL_EDITOR_FIELDS_OUT', tolerance=1e-4,
                              engine_args=['--frames', '60', '--size', '480x1200'], batch=False,
                              record_timeout=180, base=(PROBE.parent/'imguiskin', BASE)))
