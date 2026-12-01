#!/usr/bin/env python3
"""Compare Mesh.GetBlendShapeBuffer, GetBlendShapeBufferRange, and legacyClampBlendShapeWeights."""
from pathlib import Path
import sys

PROBE = Path(__file__).resolve().parent
sys.path.insert(0, str(PROBE.parents[1]))
import value_probe  # noqa: E402

BASE = (PROBE.parent / 'formatmapping', ('Assets/Scenes', 'Assets/Scenes.meta', 'Packages', 'ProjectSettings'))

if __name__ == '__main__':
    sys.exit(value_probe.main(PROBE, 'RecordBlendShapeBuffers.Record', 'BLENDSHAPE_BUFFERS_OUT',
                              tolerance=0.000002, engine_args=['--frames', '10', '--size', '64x64'],
                              batch=True, base=BASE, macos_batch=True))
