#!/usr/bin/env python3
"""End-to-end Unity Transport DTLS and TLS (WebSocket) parity probe; see README.md."""
import os
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
import value_probe  # noqa: E402

if __name__ == '__main__':
    os.environ.setdefault('UNITY_BURST_DISABLE_COMPILATION', '1')
    sys.exit(value_probe.main(Path(__file__).resolve().parent, 'ProbeRunner.Record', 'TRANSPORTTLS_OUT', tolerance=0,
                              engine_args=['--frames', '2000', '--size', '96x64'], macos_batch=True))
