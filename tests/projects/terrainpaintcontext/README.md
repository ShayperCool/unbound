# terrainpaintcontext

Unity 6000.0.71f1 Editor parity probe for Q814 Slice B2:

- `UnityEngine.TerrainTools.BrushTransform` (ctor, singular/non-orthogonal inverse, `FromRect`, `GetBrushXYBounds`, `ToBrushUV`, `FromBrushUV`, properties)
- `UnityEngine.TerrainTools.PaintContext` (ctor, `CreateFromBounds`, `ClampContextResolution`, multi-tile connected neighbors, `heightWorldSpaceMin`/`Size`, `CreateRenderTargets`/`Cleanup`, `Gather`/`Scatter` pixel readback + `ITerrainInfo` + callbacks + mismatch warnings, `GatherNormals`, `GatherAlphamap` + `onTerrainTileBeforePaint`, `ApplyDelayedActions`)
- `UnityEngine.TerrainTools.TerrainPaintUtility` (cached built-in materials, `GetBrushWorldSizeLimits`, `CalculateBrushTransform`, `BuildTransformPaintContextUVToPaintContextUV`, `SetupTerrainToolMaterialProperties`, `CalcPixelRectFromBounds`, `InitializePaintContext`, `ReleaseContextResources`, `CollectNormals`, `BeginPaintTexture`, `GetTerrainAlphaMapChecked`, `FindTerrainLayerIndex`, `AddTerrainLayer`, `paintTextureUsesCopyTexture`)
- `UnityEditor.TerrainTools.TerrainPaintUtilityEditor` (`GetDefaultBrushPreviewMaterial`, `UpdateTerrainDataUndo`, `DrawBrushPreview` material uniforms & filter restoration, `onTerrainTileBeforePaint` undo hook)
- `UnityEditor.TerrainTools.PaintTreesDetailsContext` (4 quadrants + tie-break + diagonal fallback + getters/setters)
- `UnityEditor.TerrainTools.DetailBrushBounds` (even/odd, interior, edge-clamped, out-of-bounds, `GetBrushOffset`)
- `UnityEditor.TerrainTools.DetailBrushRepresentation` (null texture, `size <= 3`, `size > 3` readable & non-readable, `forceUpdate` cache, `GetStrength` clamping)
- `UnityEditor.TerrainTools.OnInspectorGUIContext`, `OnPaintContext`, `OnSceneGUIContext`
- `UnityEditor.TerrainTools.TerrainPaintToolWithOverlaysBase.OnWillBeDeactivated()` calling `PaintContext.ApplyDelayedActions()`
- `UnityEditor.SpriteMetaData` fields and defaults

Exact value comparison (`tolerance = 0`, floats formatted with `R` or fixed 4dp where specified).
