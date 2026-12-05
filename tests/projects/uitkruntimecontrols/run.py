#!/usr/bin/env python3
"""UI Toolkit EnumField, MinMaxSlider, ContextualMenuManipulator and DropdownMenu parity probe; see README.md."""
from pathlib import Path
import sys

PROBE = Path(__file__).resolve().parent
sys.path.insert(0, str(PROBE.parents[1]))
import value_probe  # noqa: E402

BASE = (PROBE.parent / 'sliderdrag', ('Assets/Scenes', 'Packages', 'ProjectSettings'))

if __name__ == '__main__':
    sys.exit(value_probe.main(PROBE, 'ProbeRunner.Record', 'UITK_RUNTIME_CONTROLS_OUT',
                              tolerance=1e-4, engine_args=['--frames', '120', '--size', '640x480'],
                              base=BASE, macos_batch=True))
