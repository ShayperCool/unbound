#!/usr/bin/env python3
"""Record and compare UnityEditor.TileBaseEditor and UnityEditor.TileEditor in Unity 6000.0."""
from pathlib import Path
import sys

PROBE = Path(__file__).resolve().parent
sys.path.insert(0, str(PROBE.parents[1]))
import value_probe  # noqa: E402

BASE = [(PROBE.parent / 'imguiskin', ('Assets/Scenes', 'Assets/Editor')),
        (PROBE.parent / 'analyticssession', ('ProjectSettings',))]
VARIABLE = 'TILE_EDITOR_OUT'

if __name__ == '__main__':
    sys.exit(value_probe.main(
        PROBE,
        'ImguiSkinRunner.Record',
        VARIABLE,
        tolerance=0,
        engine_args=['--frames', '120', '--size', '320x180'],
        batch=True,
        base=BASE,
        macos_batch=True,
        metal=True,
        engine_env=lambda out: value_probe.private_editor_prefs(out, {}),
    ))
