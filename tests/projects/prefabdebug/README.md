# prefabdebug

Measures Unity 6000.0.71f1 Linux GPU Editor behaviour for:
- `UnityEngine.Debug.LogWarning(string, string, int, int)` and `Debug.LogPlayerBuildError(string, string, int, int)`
- `UnityEditor.Undo.SetSiblingIndex(Transform, int, string)` (undo/redo, group naming, record listing, clamping, root vs child)
- `UnityEditor.PrefabUtility.GameObjectStyles` (`gameObjectIcon`, `prefabIcon`) and `GetIconForGameObject`
- `UnityEditor.PrefabUtility.HasPrefabInstanceAnyOverrides(GameObject, bool)` (default overrides, property/component/GameObject overrides, nested/variant, errors)
- `UnityEditor.PrefabUtility.CheckIfAddingPrefabWouldResultInCyclicNesting(Object, Object)` (self, direct/transitive nested, variant chains, non-prefab/null)
- `UnityEditor.PrefabUtility.UnpackPrefabInstance`, `UnpackPrefabInstanceAndReturnNewOutermostRoots`, `UnpackAllInstancesOfPrefab`, `prefabInstanceUnpacking`, and `prefabInstanceUnpacked`
