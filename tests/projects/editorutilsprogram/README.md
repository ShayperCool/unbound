# editorutilsprogram

Measures `UnityEditor.Utils.Program`, `UnityEditor.Utils.ProcessOutputStreamReader`, the remaining
`UnityEditor.Utils.Paths` helpers (plus `AreEqual(null, null, ...)`), pure `UnityEditor.EditorUtility`
helpers (dialog opt-out decisions and overloads, `DisplayDialogComplex` argument validation,
`GetAssetPath`, `BuildResourceFile`, `CompileCSharp`, `UnloadUnusedAssets*`, obsolete prefab wrappers,
`IsHiddenInInspector`, `Internal_CreateGameObjectWithHideFlags`, `NaturalCompareObjectNames`,
`IsAutoRefreshEnabled`, `activePlayModeTint`, `PlayModeTintResolver.activePlayModeTint`,
internal `DisplayCustomMenu*`), `SceneView.GetDefaultParentObjectIfSet`,
and `UnityEditor.GameObjectUtility` (`DisplayUpdateChildrenDialogIfNeeded`, `SetDefaultParentForNewObject`)
against the Unity 6000.0.71f1 Editor in batch mode.

## Commands

```bash
python3 tests/projects/editorutilsprogram/run.py record r1
python3 tests/projects/editorutilsprogram/run.py record r2
python3 tests/projects/editorutilsprogram/run.py publish r1 r2
python3 tests/projects/editorutilsprogram/run.py gate
```
