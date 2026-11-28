#!/usr/bin/env python3
"""Measure how Unity 6000.0 resolves duplicate [DisallowMultipleComponent] and unique native
components added by PrefabInstance m_AddedComponents or serialized directly on a scene object."""
from pathlib import Path
import sys

PROBE = Path(__file__).resolve().parent
sys.path.insert(0, str(PROBE.parents[1]))
import value_probe  # noqa: E402

BASE = (PROBE.parent / 'analyticssession', ('ProjectSettings',))

if __name__ == '__main__':
    sys.exit(value_probe.main(
        PROBE,
        'DupCompRunner.Record',
        'PREFAB_DUP_COMP_OUT',
        tolerance=0,
        engine_args=['--headless', '120'],
        batch=True,
        record_timeout=180,
        base=BASE,
    ))
