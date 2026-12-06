#!/usr/bin/env python3
"""Compare ParticleSystem GetTrails/SetTrails and ParticleSystemRenderer BakeMesh/BakeTrailsMesh/BakeTexture against Unity 6000.0.71f1."""
from pathlib import Path
import sys

PROBE = Path(__file__).resolve().parent
sys.path.insert(0, str(PROBE.parents[1]))
import value_probe  # noqa: E402

BASE = (PROBE.parent / 'rendersettingssun', ('Assets/Scenes', 'Assets/Scenes.meta', 'ProjectSettings'))

if __name__ == '__main__':
    sys.exit(value_probe.main(PROBE, 'ProbeRunner.Record', 'PARTICLE_TRAILS_BAKE_OUT',
                              tolerance=1e-3, engine_args=['--frames', '12', '--size', '128x64'],
                              batch=True, macos_batch=True, base=BASE))
