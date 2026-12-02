#!/usr/bin/env python3
"""Measure RenderTexture.ConvertToEquirect, UnwrapParam, Unwrapping, and MeshUtility.SetPerTriangleUV2 in Unity 6000.0."""
from pathlib import Path
import sys

PROBE = Path(__file__).resolve().parent
sys.path.insert(0, str(PROBE.parents[1]))
import value_probe  # noqa: E402

BASE = ('Assets/Scenes', 'Assets/Editor', 'Packages', 'ProjectSettings')

if __name__ == '__main__':
    sys.exit(value_probe.main(PROBE, 'ProbeRunner.Record', 'GRAPHICS_CORE2_OUT',
                              tolerance=1e-4, engine_args=['--frames', '10', '--size', '64x64'],
                              base=(PROBE.parent/'terrainnormalmap', BASE)))
