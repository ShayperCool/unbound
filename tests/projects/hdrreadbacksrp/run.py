#!/usr/bin/env python3
"""Measure ColorPickerHDRConfig, obsolete HDR ColorField / MaterialEditor.TexturePropertyWithHDRColor overloads, AsyncGPUReadback.RequestIntoNativeArrayAsync/SliceAsync, ShaderSnippetData, ShaderCompilerData, and GraphicsTool*Analytic in Editor Play mode."""
from pathlib import Path
import sys

PROBE = Path(__file__).resolve().parent
sys.path.insert(0, str(PROBE.parents[1]))
import value_probe  # noqa: E402

BASE = ('Assets/Scenes', 'Assets/Editor', 'Packages', 'ProjectSettings')

if __name__ == '__main__':
    sys.exit(value_probe.main(PROBE, 'ImguiSkinRunner.Record', 'HDR_READBACK_SRP_OUT', tolerance=1e-4,
                              engine_args=['--frames', '90', '--size', '480x800'], batch=False,
                              record_timeout=180, base=(PROBE.parent/'imguiskin', BASE)))
