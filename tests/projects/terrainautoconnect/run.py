#!/usr/bin/env python3
"""Compare Terrain auto-connect timing, lifecycle, and SetNeighbors interplay against Unity 6000.0.71f1."""
from pathlib import Path
import sys

PROBE = Path(__file__).resolve().parent
sys.path.insert(0, str(PROBE.parents[1]))
import value_probe  # noqa: E402

BASE = (PROBE.parent / 'cloth', ('Assets/Scenes', 'Assets/Scenes.meta', 'ProjectSettings'))

if __name__ == '__main__':
    sys.exit(value_probe.main(PROBE, 'ProbeRunner.Record', 'TERRAIN_AUTOCONNECT_OUT',
                              tolerance=0, engine_args=['--frames', '200', '--size', '64x64'],
                              batch=True, base=BASE, macos_batch=True))
