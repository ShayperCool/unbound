# lightingdatasetter

Measures `Lightmapping.lightingDataAsset` setter and `Lightmapping.SetLightingDataAssetForScene`
live baked-lighting reload semantics on Unity 6000.0.71f1:

- Clearing (`null`) and restoring a scene's `LightingDataAsset` updates `LightmapSettings.lightmaps`,
  `LightmapSettings.lightmapsMode`, `LightmapSettings.lightProbes`, `LightProbes.GetSharedLightProbesForScene`,
  renderer `lightmapIndex`/`lightmapScaleOffset`, `Light.bakingOutput`, `ReflectionProbe.bakedTexture`,
  `RenderSettings.ambientProbe`, and scene dirty state.
- Swapping in another scene's `LightingDataAsset` replaces the lightmaps, mode, probes, and ambient probe
  while leaving unmatched renderers reset.
- Multi-scene additive reload remaps lightmap indices and handles forward and reverse scene load order.
- Built-in default `LightingDataAsset` assignment and invalid/unloaded scene `ArgumentException` checks.
