# Non-visual Editor GUI helpers

The Unity 6000.0.71f1 Play mode capture (batch mode, two identical captures) measures:

- `ShaderGUI` (`FindProperty` mandatory/optional/null handling, `AssignNewShaderToMaterial`,
  `OnClosed`) and internal `ShaderGUIUtility.CreateShaderGUI` (concrete, abstract, null/empty/missing);
- `L10n` GUIContent helpers (`TextContent`, `TextContentWithIcon` including `Label|Tip` splitting,
  `IconContent`, `TempContent` with `LocalizationDatabase.enableEditorLocalization` off and on, plus
  an `[assembly: Localization("ProbeGroup")]` asmdef covering grouped uncached/non-splitting behavior
  and default null tooltips)
  and `EditorGUIUtility` (`LoadIcon` on readable/unreadable built-in icons, `Assets/Editor Default Resources/Icons/`,
  project paths and subfolder `d_` dark-skin variants, `LoadIconRequired` on missing/empty/null,
  `IconContent` caching, project path + tooltip, missing-icon single-log dedup, null key and generic `<T>`,
  `FindTexture(Type)` on null, built-in and script types, `LightenTexture`, `TrTextContentWithIcon` with
  `MessageType`, `TrIconContent` lighten/generic overloads);
- internal `EditorGUIExt.FromToRect`;
- internal `EditorGUIUtility.EditorLockTracker` and `EditorLockTrackerWithActiveEditorTracker`;
- internal `SplitterState` (constructors, factories, normalization, `RelativeToRealSizes`,
  `DoSplitter` constraints, `RealToRelativeSizes`) and `SplitterGUILayout` (horizontal/vertical
  split layout, `MouseDown`/`MouseDrag`/`MouseUp` drag sequence);
- `IMGUIContainer.cullingEnabled` default, setter, and `DataBinding` `ToSource` propagation.

Tolerance: `1e-4`.

```sh
UNBOUND_PROBE_UNITY_VERSION=6000.0.71f1 python3 tests/projects/editorguihelpers/run.py record --label native-a
UNBOUND_PROBE_UNITY_VERSION=6000.0.71f1 python3 tests/projects/editorguihelpers/run.py record --label native-b
UNBOUND_PROBE_UNITY_VERSION=6000.0.71f1 python3 tests/projects/editorguihelpers/run.py publish native-a native-b
python3 tests/projects/editorguihelpers/run.py gate
```
