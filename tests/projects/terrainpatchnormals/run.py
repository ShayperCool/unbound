#!/usr/bin/env python3
"""Measure non-instanced terrain patch vertex normals across borders, connected neighbours,
diagonal corners, and vertical offsets in Unity 6000.0."""
from pathlib import Path
import sys

PROBE = Path(__file__).resolve().parent
sys.path.insert(0, str(PROBE.parents[1]))
import value_probe  # noqa: E402

BASE = ('Assets/Scenes', 'Assets/Editor', 'Packages', 'ProjectSettings')

if __name__ == '__main__':
    sys.exit(value_probe.main(PROBE, 'ProbeRunner.Record', 'TERRAIN_PATCH_NORMALS_OUT',
                              tolerance=1e-4, engine_args=['--frames', '12', '--size', '65x65'],
                              base=(PROBE.parent/'terrainnormalmap', BASE)))
