#!/usr/bin/env python3
"""Record and compare Shader SubShader selection, tag queries, negative LOD, and FindPass in Unity 6000.0."""
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
import value_probe  # noqa: E402

PROBE = Path(__file__).resolve().parent

if __name__ == '__main__':
    sys.exit(value_probe.main(
        PROBE,
        'ProbeRunner.Record',
        'SHADER_SUBSEL_OUT',
        tolerance=0,
        engine_args=['--frames', '10', '--size', '192x108'],
        batch=False,
    ))
