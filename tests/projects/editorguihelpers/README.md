# Non-visual Editor GUI helpers

The Unity 6000.0.71f1 Play mode capture (batch mode, two identical captures) measures:

- `ShaderGUI` (`FindProperty` mandatory/optional/null handling, `AssignNewShaderToMaterial`,
  `OnClosed`) and internal `ShaderGUIUtility.CreateShaderGUI`;
- `L10n` GUIContent helpers (`TextContent`, `TextContentWithIcon`, `IconContent`, `TempContent`)
  and `EditorGUIUtility` (`LoadIcon`, `LoadIconRequired`, `FindTexture(Type)`, `LightenTexture`,
  `TrTextContentWithIcon` with `MessageType`, `TrIconContent` lighten/generic overloads);
- internal `EditorGUIExt.FromToRect`;
- internal `EditorGUIUtility.EditorLockTracker` and `EditorLockTrackerWithActiveEditorTracker`;
- internal `SplitterState` (constructors, factories, normalization, `RelativeToRealSizes`,
  `DoSplitter` constraints, `RealToRelativeSizes`) and `SplitterGUILayout` (horizontal/vertical
  split layout, `MouseDown`/`MouseDrag`/`MouseUp` drag sequence);
- `IMGUIContainer.cullingEnabled` default and setter.

Tolerance: `1e-4`.

```sh
UNBOUND_PROBE_UNITY_VERSION=6000.0.71f1 python3 tests/projects/editorguihelpers/run.py record --label native-a
UNBOUND_PROBE_UNITY_VERSION=6000.0.71f1 python3 tests/projects/editorguihelpers/run.py record --label native-b
UNBOUND_PROBE_UNITY_VERSION=6000.0.71f1 python3 tests/projects/editorguihelpers/run.py publish native-a native-b
python3 tests/projects/editorguihelpers/run.py gate
```
