#!/usr/bin/env python3
"""Cloning VisualEffect and VFXRenderer state (sorting layers, order, priority, enabled, probeAnchor) in 2D URP; see README.md."""
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
import value_probe  # noqa: E402

if __name__ == '__main__':
    sys.exit(value_probe.main(Path(__file__).resolve().parent, 'ProbeRunner.Record', 'VFX_PROBE_OUT',
                              tolerance=0, engine_args=['--frames', '30', '--size', '64x64'], batch=False, authored='default',
                              record_timeout=1800))
