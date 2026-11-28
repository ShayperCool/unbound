#!/usr/bin/env python3
"""Measure built-in pipeline OnGUI immediate draws (GL, Graphics.DrawTexture, DrawMeshNow)
interleaved with GUI draws across no-camera, overlay, sub-rect and offscreen-camera setups."""
from pathlib import Path
import sys

PROBE = Path(__file__).resolve().parent
sys.path.insert(0, str(PROBE.parents[1]))
import value_probe  # noqa: E402

BASE = ('Assets/Scenes', 'ProjectSettings')

if __name__ == '__main__':
    sys.exit(value_probe.main(
        PROBE,
        'OnGuiImmediateRunner.Record',
        'ONGUI_IMMEDIATE_OUT',
        tolerance=1,
        engine_args=['--frames', '120', '--size', '320x180'],
        batch=False,
        record_timeout=180,
        base=(PROBE.parent / 'imguiskin', BASE),
    ))
