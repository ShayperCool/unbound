#!/usr/bin/env python3
"""Compare ParticleSystem LightsModule rendering against Unity 6000.0.71f1."""
from pathlib import Path
import sys

PROBE = Path(__file__).resolve().parent
sys.path.insert(0, str(PROBE.parents[1]))
import value_probe  # noqa: E402

BASE = (PROBE.parent / 'rendersettingssun', ('Assets/Scenes', 'Assets/Scenes.meta', 'ProjectSettings'))

if __name__ == '__main__':
    sys.exit(value_probe.main(PROBE, 'ProbeRunner.Record', 'PARTICLE_LIGHTS_OUT',
                              tolerance=2e-2, engine_args=['--frames', '60', '--size', '128x64'],
                              batch=True, base=BASE))
