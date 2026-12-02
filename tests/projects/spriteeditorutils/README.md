# spriteeditorutils

Measures Unity 6000.0 Editor sprite and preview utility APIs:

- `UnityEditorInternal.InternalSpriteUtility`: constructor, `GenerateGridSpriteRectangles` (4-arg and 5-arg, offset/padding/fractional inputs, `keepEmptyRects`, alpha threshold, non-readable and imported textures), `GenerateAutomaticSpriteRectangles` (empty, full, multiple islands, 8-connected diagonals, `minRectSize` small-island absorption and drop, nested containment, `extrudeSize` clamping, row-band sorting, non-readable and imported textures).
- `UnityEditor.PreviewHelpers`: constructor and `AdjustWidthAndHeightForStaticPreview`.
- `UnityEditor.SpriteUtilityWindow`: `SetApplySpriteEditorWindow`, `ApplySpriteEditorWindow`, `SetShowSpriteEditorWindow`.
- `UnityEditor.TextureUtil`: `GetMipmapCount`, `HasMipMap`, `GetGPUWidth`, `GetGPUHeight`, `IsNonPowerOfTwo`, `IsRGBMUsageMode`, `IsDoubleLDRUsageMode`, `GetDefaultCompressionQuality`, `GetLinearSampled`, `GetTexelSizeVector`, `GetStorageMemorySizeLong`.
- `UnityEditor.SavedRenderTargetState`, `UnityEditor.ShaderUtil.rawViewportRect`/`rawScissorRect`, `UnityEditor.EditorGUIUtility.SetRenderTextureNoViewport`, and `UnityEditor.EditorGUIUtility.GUITextureBlit2SRGBMaterial`.
- `UnityEditor.SpriteUtility`: `previewSpriteDefaultMaterial`, `ExistingAssets`, `RemapObjectToSprite`, `TextureToSprites`, `TextureToSprite`, `DropSpriteToSceneToCreateGO`, `GetSpriteFromPathsOrObjects`, `CreateTemporaryDuplicate`, `RenderStaticPreview` (4-arg and 5-arg).
- `UnityEditor.SpriteInspector`: `BuildPreviewTexture` (5-arg and 7-arg, material property restoration, small-sprite minimum size, polygon mode), `Editor.CreateEditor(sprite)`, `HasPreviewGUI`, `GetInfoString`, `RenderStaticPreview`, and `CreateInspectorGUI`.
