# editorguiprefs

Measures `UnityEditor.EditorGUIUtility` helpers (`TextContent`, `TempContent` overloads,
`GetFlowLayoutedRects`, `GetIconPathFromAttribute`, `GetBasicTextureStyle`, `LookLikeControls`,
`LookLikeInspector`, `DragZoneRect`, `RGBToHSV`/`HSVToRGB`, `GetCenteredWindowPosition`,
`GetHyperlinkColorForSkin`, `skinIndex`/`Internal_SwitchSkin`, `comparisonViewMode`,
`leftMarginCoord`, gesture event types, `BeginPropertyCallback`, `contextualPropertyMenu`,
`GetObjectNameWithInfo`, `IsGizmosAllowedForObject`, `native`) and `UnityEditor.EditorPrefs`
(`Sync`, `onValueWasUpdated`) against Unity 6000.0.71f1.

```sh
python3 tests/projects/editorguiprefs/run.py record --label r1
python3 tests/projects/editorguiprefs/run.py record --label r2
python3 tests/projects/editorguiprefs/run.py publish r1 r2
python3 tests/projects/editorguiprefs/run.py gate
```
