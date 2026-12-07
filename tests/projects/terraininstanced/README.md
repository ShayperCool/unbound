# Instanced Terrain Rendering under the Universal Render Pipeline

Unity 6000.0.71f1, Linux Editor (OpenGL Core, NVIDIA driver), windowed; two identical captures
(`Reference/unity-6000.0.71f1/`, limits in `image_limits.json`). On macOS arm64 Metal, two
byte-identical windowed captures of the Unity 6000.0.71f1 macOS Editor live under
`Reference/unity-6000.0.71f1/metal/` with `image_limits-metal.json` (the macOS Metal Editor
itself differs from Linux OpenGL Core by mean 0.18–0.59 across the 8 PNGs; Unbound Metal matches
all 16 values and all 8 Metal PNGs within mean 0.0004–0.012 after preserving native Metal
anisotropic nearest-mip filtering).
`TerrainInstancedProbe` builds a 65×65 heightmap (`size = (32, 16, 32)`) featuring a steep
`-Z`-facing cliff with diagonal ridges and tangent-space normal maps (`Universal Render Pipeline/Terrain/Lit`)
and renders each scenario into a 320×180 `ARGB32` render texture:

| Scenario | Settings | Purpose |
| --- | --- | --- |
| `instanced_perpixel` | `drawInstanced = true`, `_TERRAIN_INSTANCED_PERPIXEL_NORMAL` ON, `_NORMALMAP` ON | Primary instanced per-pixel normal + tangent reconstruction on a steep cliff |
| `instanced_vertex` | `drawInstanced = true`, `_TERRAIN_INSTANCED_PERPIXEL_NORMAL` OFF, `_NORMALMAP` ON | Instanced vertex normal loaded from `_TerrainNormalmapTexture` (control vs per-pixel) |
| `noninstanced` | `drawInstanced = false`, `_TERRAIN_INSTANCED_PERPIXEL_NORMAL` ON, `_NORMALMAP` ON | Non-instanced mesh patch control (differs by mean ~8.0 / worst 183 from `instanced_perpixel` in the Editor) |
| `instanced_toggle_back` | `drawInstanced` toggled `false -> true` | Runtime re-enabling restores instanced rendering bit-identically |
| `instanced_basemap` | `drawInstanced = true`, `basemapDistance = 0` | Instanced `BaseMapShader` path |
| `instanced_setheights` | `drawInstanced = true`, dynamic `TerrainData.SetHeights` bump | Refreshes `_TerrainHeightmapTexture` and `_TerrainNormalmapTexture` |
| `instanced_holes` | `drawInstanced = true`, `TerrainData.SetHoles` cutout | `_ALPHATEST_ON` hole clipping with instanced patches |
| `instanced_addpass` | `drawInstanced = true`, 5 layers with layer 4 painted across the cliff | Multi-pass instanced `AddPassShader` path |

| Unity 6000.0 documentation | Control |
| --- | --- |
| [Terrain.drawInstanced](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/Terrain-drawInstanced.html) enables GPU-instanced terrain patch rendering reading `_TerrainHeightmapTexture`, `_TerrainNormalmapTexture`, and `_TerrainPatchInstanceData`; [URP Terrain Lit Shader](https://docs.unity3d.com/Packages/com.unity.render-pipelines.universal@17.0/manual/shader-terrain-lit.html) enables per-pixel normal/tangent reconstruction under `_TERRAIN_INSTANCED_PERPIXEL_NORMAL` when instanced. | `noninstanced` (`drawInstanced = false`) and `instanced_vertex` (`_TERRAIN_INSTANCED_PERPIXEL_NORMAL` OFF) against `instanced_perpixel`. |

Unmeasured: built-in pipeline instanced terrains (`Nature/Terrain/Standard` uses the same uniforms),
deferred/GBuffer path, height-based blending (`_TERRAIN_BLEND_HEIGHT`), custom shaders without
`INSTANCING_ON` (Unbound falls back to non-instanced mesh patches), non-terrain instanced shaders
without `nomatrices` (the Editor logs unhandled `unity_ObjectToWorldArray` with undefined output),
other GPUs/drivers, and non-6000.0 release families (`Compat.TerrainInstancedRenderingMeasured` keeps
the non-instanced mesh-patch path).

    python3 tests/projects/terraininstanced/run.py record --label A2   # and B2; then publish A2 B2
    python3 tests/projects/terraininstanced/run.py gate
