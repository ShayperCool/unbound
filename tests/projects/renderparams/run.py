#!/usr/bin/env python3
"""Compare RenderParams (renderingLayerMask, rendererPriority, motionVectorMode) and RenderMesh prevObjectToWorld against Unity 6000.0.71f1."""
from pathlib import Path
import sys

PROBE = Path(__file__).resolve().parent
sys.path.insert(0, str(PROBE.parents[1]))
import value_probe  # noqa: E402

BASE = (PROBE.parent / 'rendersettingssun', ('Assets/Scenes', 'Assets/Scenes.meta', 'Packages', 'ProjectSettings'))

if __name__ == '__main__':
    sys.exit(value_probe.main(PROBE, 'ProbeRunner.Record', 'RENDER_PARAMS_OUT',
                              tolerance=1e-3, engine_args=['--frames', '15', '--size', '64x64'],
                              batch=True, base=BASE))
