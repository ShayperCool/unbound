#!/usr/bin/env python3
"""Measure visual Handles drawing, HandleCap Repaint rendering, and HandleUtility GPU picking /
vertex snapping against the Unity 6000.0.71f1 Editor on OpenGL Core and Vulkan."""
from pathlib import Path
import sys

PROBE = Path(__file__).resolve().parent
sys.path.insert(0, str(PROBE.parents[1]))
import value_probe  # noqa: E402

BASE = [
    (PROBE.parent/'uitkbindings', ('Assets/Scenes', 'ProjectSettings')),
    (PROBE.parent/'imguiskin', ('Assets/Editor',)),
]

if __name__ == '__main__':
    sys.exit(value_probe.main(PROBE, 'ImguiSkinRunner.Record', 'HANDLES_VISUAL_OUT', tolerance=1e-4,
                              engine_args=['--frames', '60', '--size', '320x180'], batch=False,
                              devices=('opengl', 'vulkan'), record_timeout=180, base=BASE))
