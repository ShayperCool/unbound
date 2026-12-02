#!/usr/bin/env python3
"""Measure Editor header/inspector/foldout helpers, EditorWindow/PopupWindow dropdowns, GenericMenu internals, EditorGUI dropdown/delimiter/help helpers, and GUI.scrollViewStates in Editor Play mode."""
from pathlib import Path
import sys

PROBE = Path(__file__).resolve().parent
sys.path.insert(0, str(PROBE.parents[1]))
import value_probe  # noqa: E402

BASE = [
    (PROBE.parent / 'uitkbindings', ('Assets/Scenes', 'Packages', 'ProjectSettings')),
    (PROBE.parent / 'imguiskin', ('Assets/Editor',)),
]

if __name__ == '__main__':
    sys.exit(value_probe.main(
        PROBE,
        'ImguiSkinRunner.Record',
        'EDITOR_HEADER_DROPDOWNS_OUT',
        tolerance=1e-4,
        engine_args=['--frames', '60', '--size', '320x180'],
        batch=True,
        macos_batch=True,
        record_timeout=180,
        base=BASE,
    ))
