#!/usr/bin/env python3
"""Measure GPU visibility of unapplied SetPixels32, SetPixelData, LoadRawTextureData, and ReadPixels writes on Texture2D sources and clones."""
from pathlib import Path
import sys

PROBE = Path(__file__).resolve().parent
sys.path.insert(0, str(PROBE.parents[1]))
import value_probe  # noqa: E402

BASE = ('Assets/Editor', 'Assets/Scenes', 'Packages', 'ProjectSettings')

if __name__ == '__main__':
    sys.exit(value_probe.main(PROBE, 'ProbeRunner.Record', 'ASSET_CLONE_WRITERS_OUT', tolerance=0,
                              engine_args=['--frames', '10', '--size', '64x64'], batch=True, record_timeout=180,
                              base=(PROBE.parent / 'video', BASE)))
