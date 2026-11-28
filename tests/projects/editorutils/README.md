# Editor utility helpers (`ArrayUtility`, `GameObjectUtility`, `ObjectNames`)

Measures `UnityEditor.ArrayUtility`, `UnityEditor.GameObjectUtility` (static editor flags,
`SetParentAndAlign`, NavMesh area/layer helpers, internal query helpers) and `UnityEditor.ObjectNames`
(`GetUniqueName`, `SetNameSmart`, `SetNameSmartWithInstanceID`, `GetDragAndDropTitle`) against
the Unity 6000.0.71f1 Editor.

```sh
python3 tests/projects/editorutils/run.py record --label A
python3 tests/projects/editorutils/run.py record --label B
python3 tests/projects/editorutils/run.py publish A B
python3 tests/projects/editorutils/run.py gate
```
