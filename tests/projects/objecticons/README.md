# Object Icons (`EditorGUIUtility.SetIconForObject` / `GetIconForObject`)

Measures Unity 6000.0.71f1 EditMode behaviour for `EditorGUIUtility.SetIconForObject`,
`EditorGUIUtility.GetIconForObject`, `MonoImporter.SetIcon` persistence, and
`AssetPreview.GetMiniThumbnail` / `EditorGUIUtility.ObjectContent` icon consumers across:

- Pre-existing `MonoImporter` `.cs.meta` `icon:` entries, transient overrides, and reimport reset.
- `null` and destroyed objects/textures (`ArgumentNullException` / `MissingReferenceException`).
- `GameObject` per-instance icons (`m_Icon` via `SerializedObject`, `Object.Instantiate` copy,
  runtime textures, and clearing).
- `MonoBehaviour` and `ScriptableObject` script-backed icons shared through their `MonoScript`,
  derived-class independence, plain non-behaviour `MonoScript` assets, and built-in
  `ScriptableObject` types without a user script.
- `MonoImporter.SetIcon` + `SaveAndReimport()` round-trip and `AssetDatabase.SaveAssets()`
  non-persistence of transient `SetIconForObject` changes.
- Non-iconable `Component` and `Object` asset kinds (`Transform`, `Camera`, `MeshRenderer`,
  `BoxCollider`, `Material`, `Texture2D`, `TextAsset`, `AnimationClip`, `Mesh`, `Shader`, folder).

## Recording and checking

```bash
python3 tests/projects/objecticons/run.py record --label r1-a
python3 tests/projects/objecticons/run.py record --label r1-b
python3 tests/projects/objecticons/run.py publish r1-a r1-b
python3 tests/projects/objecticons/run.py gate
```
