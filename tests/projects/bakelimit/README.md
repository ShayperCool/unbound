# bakelimit

Measures baked lightmap atlas packing under `LightmapParameters` with `Limit Lightmap Count`
(`limitLightmapCount = true`, `maxLightmapCount > 0`) on Unity 6000.0.71f1:

- `LimitOne`: 16 cubes scaled down to fit into 1 lightmap (`maxLightmapCount = 1`).
- `LimitTwo`: the same 16 cubes scaled down to fit into 2 lightmaps (`maxLightmapCount = 2`).
- `LimitExact`: control with `maxLightmapCount = 10` above the natural atlas count (no downscaling).
- `LimitFixed`: `maxLightmapCount = 2` combined with Fixed Lightmap Size (`m_LightmapSizeFixed = true`).
- `LimitMixed`: unlimited, `maxLightmapCount = 1`, and `maxLightmapCount = 2` parameter groups in one scene.
- `LimitOverflow`: 40 cubes in 32x32 with padding 6 and `maxLightmapCount = 1`, confirming fallback to unscaled packing when no tested scale fits.
- `LimitProbeLit`: lightmapped and probe-lit renderers sharing a `maxLightmapCount = 1` parameter asset.

## Commands

```bash
python3 tests/projects/bakelimit/bake_limit.py create
python3 tests/projects/bakelimit/bake_limit.py native --label ref-1
python3 tests/projects/bakelimit/bake_limit.py native --label ref-2
python3 tests/projects/bakelimit/bake_limit.py publish ref-1 ref-2
python3 tests/projects/bakelimit/bake_limit.py check
```
