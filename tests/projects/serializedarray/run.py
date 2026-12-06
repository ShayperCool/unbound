#!/usr/bin/env python3
"""Record and compare SerializedProperty .Array traversal, depth, type, arrayElementType,
isArray, isFixedBuffer, FindPropertyRelative, and array mutations in Unity 6000.0."""
from pathlib import Path
import sys

PROBE = Path(__file__).resolve().parent
sys.path.insert(0, str(PROBE.parents[1]))
import value_probe  # noqa: E402

BASE = [(PROBE.parent/'uitkbindings', ('Assets/Scenes', 'Packages', 'ProjectSettings'))]

if __name__ == '__main__':
    sys.exit(value_probe.main(PROBE, 'SerializedArrayRunner.Record', 'SERIALIZED_ARRAY_OUT',
                              tolerance=0, engine_args=['--headless', '60'], base=BASE, macos_batch=True))
