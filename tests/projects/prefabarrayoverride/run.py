#!/usr/bin/env python3
"""PrefabInstance array size and element override semantics; see README.md."""
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
import value_probe  # noqa: E402

PROBE = Path(__file__).resolve().parent
BASE = (PROBE.parent / 'analyticssession', ('ProjectSettings',))

if __name__ == '__main__':
    sys.exit(value_probe.main(
        PROBE,
        'ArrayOverrideRunner.Record',
        'PREFAB_ARRAY_OVERRIDE_OUT',
        tolerance=0,
        engine_args=['--headless', '120'],
        batch=True,
        base=BASE,
        macos_batch=True,
    ))
