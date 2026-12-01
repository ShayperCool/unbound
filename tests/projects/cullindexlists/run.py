#!/usr/bin/env python3
"""Compare CullingResults per-object light and reflection probe index lists against Unity 6000.0.71f1."""
from pathlib import Path
import sys

PROBE = Path(__file__).resolve().parent
sys.path.insert(0, str(PROBE.parents[1]))
import value_probe  # noqa: E402

BASE = (PROBE.parent / 'cloth', ('Assets/Scenes', 'Assets/Scenes.meta', 'Packages', 'ProjectSettings'))

if __name__ == '__main__':
    sys.exit(value_probe.main(PROBE, 'ProbeRunner.Record', 'CULL_INDEX_LISTS_OUT',
                              tolerance=0, engine_args=['--frames', '200', '--size', '64x64'],
                              batch=True, base=BASE, macos_batch=True))
