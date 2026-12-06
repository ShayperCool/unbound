#!/usr/bin/env python3
"""Non-Box 2D collider skin, contact features, boundary queries and dynamics; see README.md."""
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
import value_probe  # noqa: E402

if __name__ == '__main__':
    sys.exit(value_probe.main(Path(__file__).resolve().parent, 'ProbeRunner.Record', 'NONBOXSKIN2D_OUT',
                              tolerance=1e-4, engine_args=['--frames', '60', '--size', '96x64'], macos_batch=True))
