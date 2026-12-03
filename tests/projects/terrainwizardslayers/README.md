# terrainwizardslayers

Records and compares `UnityEditor.ScriptableWizard`, `UnityEditor.TerrainWizard`,
`UnityEditor.TerrainDetailMeshWizard`, `UnityEditor.TerrainDetailTextureWizard`,
`UnityEditor.TerrainLayerInspector`, `UnityEditor.TerrainLayerUtility.ShowTerrainLayerGUI`,
`PreviewGUI`, and `UnityEditor.TerrainTools.TerrainToolShortcutContext` against the Unity
6000.0.71f1 Editor.

Covered cases:
1. `ScriptableWizard`: default constructor state, all 6 `DisplayWizard` overloads (generic +
   `Type`), non-wizard type returning `null`, `null` button-name handling in `DisplayWizard` vs
   property setters, `OnEnable` -> `OnWizardUpdate` call order, IMGUI `OnGUI` (`Layout` +
   `MouseDown` + `DrawWizardGUI` creating `GenericInspector` with `HideFlags.HideAndDontSave` +
   `InvokeWizardUpdate` on modification + `OnDestroy` cleanup of `m_Inspector` on `Close()`).
2. `TerrainWizard`: `DisplayTerrainWizard<T>` creation vs singleton reuse (`Resources.FindObjectsOfTypeAll`),
   title/button reset on reuse, `ResetDefaults(Terrain)` with null/valid `TerrainData`,
   `terrainData` / `TerrainDataIsPersistent` (runtime vs asset-backed `TerrainData`), and
   `FlushHeightmapModification`.
3. `TerrainDetailMeshWizard`: `OnEnable` `minSize`, `ResetDefaults(terrain, -1)` defaults &
   validation failure, `ResetDefaults(terrain, index)` with `GrassBillboard` (error log + fallback
   to `Grass`) and `[0, 1] -> [0, 100]` clamping, `OnWizardUpdate` auto-apply when editing
   (`index != -1`) vs no auto-apply when adding (`index == -1`), `OnWizardCreate` appending to
   `detailPrototypes`, `ComputeRenderMode` (instanced vs non-instanced), and IMGUI `DrawWizardGUI`.
4. `TerrainDetailTextureWizard`: `OnEnable` `minSize`, `ResetDefaults(terrain, -1)` and
   `ResetDefaults(terrain, index)`, `OnWizardUpdate` clamping negative/inverted widths & heights
   before `base.OnWizardUpdate`, `OnWizardCreate`/`OnWizardOtherButton`, and IMGUI `DrawWizardGUI`.
5. `TerrainLayerInspector`, `TerrainLayerUtility.ShowTerrainLayerGUI`, and `PreviewGUI`:
   `SerializedObject(TerrainLayer)` property types/names for all 14 `TerrainLayer` fields,
   `Editor.CreateEditor(TerrainLayer)` custom-editor resolution, `HasPreviewGUI`,
   `ShowTerrainLayerGUI` multi-frame `ApplyCustomUI` short-circuit (`true` vs `false` vs `null`),
   `OnInspectorGUI` across diffuse/normal/mask/alpha/smoothness-source configurations,
   `OnPreviewGUI`, `PreviewGUI.BeginScrollView` / `EndScrollView` (fit & overflow cases),
   `PreviewGUI.CycleButton` & `PreviewGUI.Drag2D` (narrow vs wide rect `MouseDown`, `MouseDrag`,
   `MouseDrag` + `Shift` 3x multiplier, `MouseUp`), and `RenderStaticPreview` (missing/null diffuse
   vs solid-color `.terrainlayer` asset).
6. `TerrainToolShortcutContext`: constructor, `terrainEditor`, `IShortcutContext.active` across
   `TerrainInspector.s_activeTerrainInspector` states, and `SelectPaintTool<T>` /
   `SelectPaintToolWithOverlays<T>` null-editor exception behavior.
