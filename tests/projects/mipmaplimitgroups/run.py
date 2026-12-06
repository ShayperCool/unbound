#!/usr/bin/env python3
"""Measure TextureMipmapLimitGroups, QualitySettings.Get/SetTextureMipmapLimitSettings,
and per-texture MipmapLimitDescriptor GPU mip sampling in Editor Play mode."""
from pathlib import Path
import sys

PROBE = Path(__file__).resolve().parent
sys.path.insert(0, str(PROBE.parents[1]))
import value_probe  # noqa: E402

BASE = ('Assets/Editor', 'Assets/Scenes', 'Packages', 'ProjectSettings')

if __name__ == '__main__':
    sys.exit(value_probe.main(PROBE, 'ProbeRunner.Record', 'MIPMAP_LIMIT_GROUPS_OUT', tolerance=0,
                              engine_args=['--frames', '10', '--size', '96x64'], batch=True, record_timeout=180,
                              base=(PROBE.parent/'video', BASE), metal=True))
