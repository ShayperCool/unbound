#!/usr/bin/env python3
"""Sprite (classID 213) top-level and m_RD serializedVersion: 2 YAML assets; see README.md."""
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
import value_probe  # noqa: E402

if __name__ == '__main__':
    sys.exit(value_probe.main(Path(__file__).resolve().parent, 'ProbeRunner.Record', 'SPRITEV2_OUT',
                              tolerance=1e-5, engine_args=['--frames', '10', '--size', '96x64'], macos_batch=True))
