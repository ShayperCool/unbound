#!/usr/bin/env python3
"""Record and compare UnityEngine.WebCamTexture defaults, deviceName, graphicsFormat (Gamma & Linear), readability, isDataSRGB, lifecycle, destroyed-instance checks, and pixel readbacks in Unity 6000.0."""
from pathlib import Path
import sys

PROBE = Path(__file__).resolve().parent
sys.path.insert(0, str(PROBE.parents[1]))
import value_probe  # noqa: E402

if __name__ == '__main__':
    sys.exit(value_probe.main(PROBE, 'WebCamDefaultsRunner.Record', 'WEBCAM_DEFAULTS_OUT',
                              tolerance=0, engine_args=['--headless', '120'], batch=False,
                              color_spaces=('Gamma', 'Linear')))
