#!/usr/bin/env python3
"""Record and compare TerrainData.GetClampedDetailPatches and PaintDetailsToolUtility GUI in Unity 6000.0."""
from pathlib import Path
import sys

PROBE = Path(__file__).resolve().parent
sys.path.insert(0, str(PROBE.parents[1]))
import value_probe  # noqa: E402

BASE = [(PROBE.parent / 'imguiskin', ('Assets/Scenes', 'Assets/Editor')),
        (PROBE.parent / 'analyticssession', ('ProjectSettings',))]
VARIABLE = 'TERRAIN_DETAIL_CLAMPED_OUT'

if __name__ == '__main__':
    sys.exit(value_probe.main(
        PROBE,
        'ImguiSkinRunner.Record',
        VARIABLE,
        tolerance=0,
        engine_args=['--frames', '120', '--size', '800x600'],
        batch=True,
        base=BASE,
        macos_batch=True,
        engine_env=lambda out: value_probe.private_editor_prefs(out, {}),
    ))
