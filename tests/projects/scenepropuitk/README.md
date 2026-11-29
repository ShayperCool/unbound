# Scene ordering, exposed references, VisualElement helpers, and DropdownOptionListItem (`scenepropuitk`)

Measures four Editor/UI Toolkit API areas against the Unity 6000.0.71f1 Linux Editor
(`Reference/unity-6000.0.71f1/values.jsonl`, published from two agreeing GPU Editor captures):

- `UnityEditor.SceneManagement.EditorSceneManager`: `loadedSceneCount`, `MoveSceneBefore`, `MoveSceneAfter`
  (loaded and unloaded scenes, active-scene preservation, same-scene and invalid-scene no-ops).
- `UnityEditor.SerializedProperty.exposedReferenceValue`: `SerializedPropertyType.ExposedReference`,
  `IExposedPropertyTable` context resolution, `PropertyName` generation/reuse, null assignment,
  `defaultValue` fallback, contextless reads/writes, and non-`ExposedReference` error behavior.
- `UnityEngine.UIElements.VisualElement`: internal `GetRoot()`, `SetSize(Vector2)`,
  `AddStyleSheetPath`, `HasStyleSheetPath`, and `RemoveStyleSheetPath`.
- `UnityEditor.UIElements.DropdownOptionListItem`: default and parameterized constructors, child
  controls/binding paths, and `UxmlSerializedData.CreateInstance()`.

Run:
- `python3 tests/projects/scenepropuitk/run.py gate`
- `python3 tests/projects/scenepropuitk/run.py record --label r1` / `record --label r2` / `publish r1 r2`
