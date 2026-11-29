#!/usr/bin/env python3
"""Realtime ReflectionProbe (OnAwake LDR, ViaScripting HDR, EveryFrame, QualitySettings toggle)
and Camera.RenderToCubemap under URP (Linear color space); see README.md."""
from pathlib import Path
import sys

PROBE = Path(__file__).resolve().parent
sys.path.insert(0, str(PROBE.parents[1]))
import value_probe  # noqa: E402

BASE = [
    (PROBE.parent / 'urpoverlayui', (
        'Packages',
        'Assets/Settings',
        'Assets/DefaultVolumeProfile.asset',
        'Assets/DefaultVolumeProfile.asset.meta',
        'Assets/UniversalRenderPipelineGlobalSettings.asset',
        'Assets/UniversalRenderPipelineGlobalSettings.asset.meta',
        'ProjectSettings',
    )),
]

if __name__ == '__main__':
    sys.exit(value_probe.main(PROBE, 'UrpRealtimeProbeRunner.Record', 'URP_REALTIME_PROBE_OUT',
                              tolerance=0.02, engine_args=['--frames', '60', '--size', '320x180'],
                              base=BASE, batch=True))
