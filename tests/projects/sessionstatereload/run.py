#!/usr/bin/env python3
"""UnityEditor.SessionState persistence across domain reloads; see README.md."""
from pathlib import Path
import sys

PROBE = Path(__file__).resolve().parent
sys.path.insert(0, str(PROBE.parents[1]))
import value_probe  # noqa: E402

BASE = (PROBE.parent/'scriptreload', ('Assets/Scenes', 'Packages', 'ProjectSettings'))

if __name__ == '__main__':
    sys.exit(value_probe.main(PROBE, 'SessionStateReloadProbe.Record', 'SESSION_STATE_RELOAD_OUT',
                              base=BASE, tolerance=0, engine_args=['--headless', '200000'],
                              macos_batch=True))
