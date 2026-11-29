# urpbake

Measures `Lightmapping.Bake()` under URP 17 (`com.unity.render-pipelines.universal`) on Unity `6000.0.71f1` across nine scenes covering URP's `RequestLightsDelegate` light extraction, falloff models, and lighting mode combinations:

- `UrpPoint`: Baked point light with URP `FalloffType.InverseSquared` and a `LightProbeGroup` (including a near-light probe at `d = 0.005 m` measuring the `k = 0` LUT clamp).
- `UrpSpot`: Baked spot light with `FalloffType.InverseSquared` and `AngularFalloffType.AnalyticAndInnerAngle` (`innerSpotAngle` + `spotAngle`) and a `LightProbeGroup`.
- `UrpArea`: Baked `Rectangle` and `Disc` area lights extracted through URP's `RequestLightsDelegate` and a `LightProbeGroup`.
- `UrpDirectional`: `CombinedDirectional` lightmaps (`Lightmap-0_comp_dir.png`) with baked directional, point, and spot lights and a `LightProbeGroup`.
- `UrpShadowmask`: `CombinedDirectional` + `MixedLightingMode.Shadowmask` (`Lightmap-0_comp_shadowmask.png`) with four mixed lights (directional, two points, spot), one baked point light, and a `LightProbeGroup` (verifying per-probe multi-mixed-light occlusion ranking and out-of-range omission).
- `UrpSubtractive`: `NonDirectional` + `MixedLightingMode.Subtractive` with two mixed lights (directional, point), one baked spot light, and a `LightProbeGroup`.
- `UrpCompressed`: `LightmapCompression.NormalQuality` under URP (verifying `.exr.meta` compression settings).
- `UrpEnvOnly`: `bakedGI = false`, `realtimeGI = false` environment-only bake (`ReflectionProbe-0.exr` header and imported cubemap texels, plus ambient probe) under URP.
- `UrpSoft`: Soft baked shadows (`shadowAngle` / `shadowRadius`) and linear-intensity color temperature (`lightsUseLinearIntensity = true`, `useColorTemperature = true`) with a `LightProbeGroup`.

## Usage

```bash
python3 tests/projects/urpbake/urp_bake.py check
```

Authoring and publishing a new canonical reference (two agreeing Linux GPU Editor captures):

```bash
python3 tests/projects/urpbake/urp_bake.py native --label run1
python3 tests/projects/urpbake/urp_bake.py native --label run2
python3 tests/projects/urpbake/urp_bake.py publish run1 run2 --release 6000.0.71f1
```
