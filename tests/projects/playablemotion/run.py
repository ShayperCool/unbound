#!/usr/bin/env python3
"""Playable root motion probe for offset/motion-to-delta/remove-scale/pose playables and humanoid graph shapes."""
from pathlib import Path
import sys

PROBE = Path(__file__).resolve().parent
sys.path.insert(0, str(PROBE.parents[1]))
import value_probe  # noqa: E402

BASE = (PROBE.parent / 'humanoid', ('Assets/Resources', 'Assets/Scenes', 'Packages', 'ProjectSettings'))

if __name__ == '__main__':
    sys.exit(value_probe.main(PROBE, 'PlayableMotionProbe.Record', 'PLAYABLE_MOTION_OUT',
                              tolerance=1e-3, engine_args=['--headless', '240'], base=BASE, macos_batch=True))
