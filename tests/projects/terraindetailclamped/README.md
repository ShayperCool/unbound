# terraindetailclamped

Records and compares `UnityEngine.TerrainData.GetClampedDetailPatches`,
`UnityEditor.AnnotationWindow.ShowTerrainDebugWarnings`, and
`UnityEditor.TerrainTools.PaintDetailsToolUtility.ClampedDetailPatchesGUI` /
`DrawClampedDetailPatchGUI` / `ResetDetailsUtilityData` against the Unity 6000.0.71f1 Editor.

Covered cases:
1. `TerrainData` dirty-count increments on `SetDetailResolution`, `SetDetailScatterMode`,
   `detailPrototypes`, `SetDetailLayer`, `SetHoles`, `RemoveDetailPrototype`, `size`, and
   `heightmapResolution`.
2. `TerrainData.GetClampedDetailPatches(float density)` across empty terrains, `InstanceCountMode`
   exact 65,536-vertex threshold (`16384` vs `16385` grass quads), density scaling (`0`, `-1`,
   `0.5`, `2`, `useDensityScaling = false`, multi-layer negative density ordering and 32-bit
   accumulation), multi-layer accumulation within the same `DetailRenderMode` vs isolation across
   render modes, non-instanced vs instanced meshes, invalid prototypes, 2x2 patch ordering,
   `CoverageMode` (`value = 255` and `value = 1` across the density threshold, 2-layer RNG carry,
   adjacent-patch, distant-patch `holeEdgePadding <= 0` vs `> 0`, and half-patch holes), and terrain
   holes + `holeEdgePadding` (tight grass boundary, `holeEdgePadding = 0` cell-boundary `1e-6` UV
   minimum half-extent bracket on `hm1025`/`hm129`, non-instanced cylinder mesh vertex XZ radius vs
   AABB diagonal, single diagonal hole cell Chebyshev box vs Euclidean circle, R2 sequence indexing,
   multi-layer `r2LayerOffset`, `GrassBillboard` vs `Grass`/`VertexLit` RNG draws, `positionJitter`,
   `QualitySettings.useLegacyDetailDistribution`, `minWidth != maxWidth` world-space `PerlinNoise`
   width scaling at `noiseSpread = 0` and `0.1`, 2x2 adjacent-patch inverted-width and `PerlinNoise`
   overshoot controls, and negative density with holes).
3. `AnnotationWindow.ShowTerrainDebugWarnings` default value (`true`), setter toggle, and
   `EditorPrefs` key `"Terrain.ShowDebugWarnings"`.
4. `PaintDetailsToolUtility.ClampedDetailPatchesGUI`, `DrawClampedDetailPatchGUI`, and
   `ResetDetailsUtilityData`: guard returns (`ShowTerrainDebugWarnings = false`,
   `currentDrawingSceneView == null`, `drawGizmos = false`, null terrain/data, empty prototypes),
   `detailMinMaxHeight` computation (mesh bounds vs `GrassBillboard`), projected icon positions
   sorted back-to-front by depth, hover (`MouseMove`), click (`MouseDown` / `MouseUp` consuming
   events and toggling tooltip state), `Repaint` drawing (including `hotControl != 0` with
   `hitValidTerrain`), dirty-count and density cache invalidation, and `ResetDetailsUtilityData`.
