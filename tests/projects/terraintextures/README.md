# terraintextures

Unity 6000.0.71f1 Linux GPU (RTX 4060, OpenGL Core) Editor parity probe for `TerrainData.heightmapTexture` and `TerrainData.holesTexture`:

- Default descriptors and identity stability (`TerrainHeightMap` 33x33 `R16_UNorm` `Bilinear` `Clamp` `HideFlags(125)`, `TerrainHolesMap` 32x32 `R8_UNorm` `Point` `Clamp` `HideFlags(125)`).
- Heightmap texel readback scaling (`floor(h * 32766 + 0.5) / 65535`, rounding halfway samples up) on `SetHeights`, `SetHeightsDelayLOD` (immediate texture invalidation before `SyncHeightmap`), partial sub-rect neighbor preservation, and `SyncHeightmap` identity preservation.
- Holes texel readback (`1` solid, `0` hole) on `SetHoles`, partial `SetHoles`, `SetHolesDelayLOD` + `SyncTexture(HolesTextureName)`, and `enableHolesTextureCompression` toggle preservation.
- Lazy creation control (mutating heights and holes before first texture read).
- `heightmapResolution` resize (33 -> 65) destroying old textures and creating resized textures.
- `Object.DestroyImmediate(terrainData)` destroying both textures and subsequent getter reads throwing `MissingReferenceException`.

Numeric texel comparisons use `tolerance = 1e-6` (well below 1 R16 step, `1/65535 ≈ 1.53e-5`); all descriptors, booleans, and exception types compare exactly.
