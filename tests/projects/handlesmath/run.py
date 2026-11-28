#!/usr/bin/env python3
"""Measure Handles and HandleUtility without a scene view (colours, lineThickness, inverseMatrix,
Bezier/disc/2D math, projection through RenderTexture cameras via Handles.SetCamera, control
picking, caps' Layout/MouseMove pass, and drag/zoom deltas) in Editor Play mode."""
from pathlib import Path
import sys

PROBE = Path(__file__).resolve().parent
sys.path.insert(0, str(PROBE.parents[1]))
import value_probe  # noqa: E402

BASE = [
    (PROBE.parent/'uitkbindings', ('Assets/Scenes', 'Packages', 'ProjectSettings')),
    (PROBE.parent/'imguiskin', ('Assets/Editor',)),
]

if __name__ == '__main__':
    sys.exit(value_probe.main(PROBE, 'ImguiSkinRunner.Record', 'HANDLES_MATH_OUT', tolerance=1e-4,
                              engine_args=['--frames', '60', '--size', '320x180'], batch=True,
                              macos_batch=True, record_timeout=180, base=BASE))
