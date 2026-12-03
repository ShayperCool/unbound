#!/usr/bin/env python3
"""Compare Light.layerShadowCullDistances API and directional/local shadow culling against Unity 6000.0.71f1."""
from pathlib import Path
import sys

PROBE = Path(__file__).resolve().parent
sys.path.insert(0, str(PROBE.parents[1]))
import value_probe  # noqa: E402

BASE = (PROBE.parent / 'rendersettingssun', ('Assets/Scenes', 'Assets/Scenes.meta', 'Packages', 'ProjectSettings'))

if __name__ == '__main__':
    sys.exit(value_probe.main(PROBE, 'ProbeRunner.Record', 'LIGHT_LAYER_SHADOW_CULL_OUT',
                              tolerance=1e-4, engine_args=['--frames', '15', '--size', '64x64'],
                              batch=True, base=BASE))
