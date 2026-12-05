#!/usr/bin/env python3
"""Generic playable root motion and AnimationStream velocity/rotation parity probe; see README.md."""
from pathlib import Path
import sys

PROBE = Path(__file__).resolve().parent
sys.path.insert(0, str(PROBE.parents[1]))
import value_probe  # noqa: E402

BASE = (PROBE.parent / 'animatorapi', ('Assets/Scenes', 'Packages', 'ProjectSettings'))

if __name__ == '__main__':
    sys.exit(value_probe.main(PROBE, 'PlayableRootMotionProbe.Record', 'PLAYABLE_ROOT_MOTION_OUT',
                              tolerance=2e-4, engine_args=['--headless', '240'], base=BASE, macos_batch=True))
