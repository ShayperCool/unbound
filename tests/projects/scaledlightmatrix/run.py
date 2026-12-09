#!/usr/bin/env python3
"""Scaled Light transform matrix parity probe (VisibleLight, BatchCullingContext, URP Forward/Deferred); see README.md."""
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
import value_probe  # noqa: E402

PROBE = Path(__file__).resolve().parent
BASE = (PROBE.parent / 'urp', (
    'Packages',
    'ProjectSettings',
    'Assets/Settings',
    'Assets/Settings.meta',
    'Assets/UniversalRenderPipelineGlobalSettings.asset',
    'Assets/UniversalRenderPipelineGlobalSettings.asset.meta',
    'Assets/DefaultVolumeProfile.asset',
    'Assets/DefaultVolumeProfile.asset.meta',
))

if __name__ == '__main__':
    sys.exit(value_probe.main(
        PROBE,
        'ScaledLightMatrixProbe.Record',
        'SCALED_LIGHT_MATRIX_OUT',
        tolerance=2,
        engine_args=['--frames', '150', '--size', '128x128'],
        batch=False,
        base=BASE,
        devices=('opengl', 'vulkan'),
    ))
