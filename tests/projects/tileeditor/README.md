# TileEditor / TileBaseEditor probe

Measures `UnityEditor.TileBaseEditor` and `UnityEditor.TileEditor` in Unity 6000.0.71f1:

- CustomEditor resolution for `Tile` (`TileEditor`), `TileBase` subclasses (`TileBaseEditor`), and multi-object selection (`CanEditMultipleObjects`).
- Targetless instantiation (`ScriptableObject.CreateInstance<TileBaseEditor>()` / `<TileEditor>()`) and `RenderStaticPreview` null-target error handling without leaking temporary `Preview` GameObjects.
- `TileBaseEditor.RenderStaticPreview`: temporary `"Preview"` GameObject with `Grid`, `Tilemap`, `TilemapRenderer`, `GetTileData(Vector3Int.zero, tilemap, ref tileData)` with `default(TileData)`, `SpriteUtility.RenderStaticPreview` output dimensions/format/pixels, null-sprite return, and `finally` cleanup when `GetTileData` throws.
- `TileEditor.OnEnable` cached `SerializedProperty` fields (`m_Color`, `m_ColliderType`, `m_Sprite`, `m_InstancedGameObject`, `m_Flags`, `m_Transform`) and `TileEditor.RenderStaticPreview`.
- `TileEditor.DoTilePreview`, `TileEditor.TransformMatrixOnGUI` (valid TRS, zero matrix, perspective matrix), and `TileEditor.OnInspectorGUI` (with sprite, without sprite, with `TileFlags.LockTransform`, and multi-object editing) in IMGUI `Layout` and `MouseDown` passes.

## Commands

```sh
python3 tests/projects/tileeditor/run.py record --label r1
python3 tests/projects/tileeditor/run.py record --label r2
python3 tests/projects/tileeditor/run.py publish r1 r2
python3 tests/projects/tileeditor/run.py gate
```
