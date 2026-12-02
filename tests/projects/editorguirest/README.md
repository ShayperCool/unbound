# editorguirest

Records Unity 6000.0.71f1 Editor behaviour (batch mode via a RenderTexture-backed
`UIDocument`/`IMGUIContainer`) for non-visual Editor GUI, Handles, HandleUtility, EditorStyles,
and drawer helpers:

- `gizmosAllowed.*`: `EditorGUIUtility.IsGizmosAllowedForObject(Object)` across null, destroyed
  objects/components, scene `GameObject`s (active, inactive, hideFlags), components,
  `MonoBehaviour`s (enabled, disabled, active/inactive host), `ScriptableObject`s, non-hierarchy
  assets, camera layer/scene/preview-scene culling masks, `AnnotationUtility` toggles, and
  `SceneVisibilityManager` hidden/enabled state
- `gameViewSize.*`: `Handles.GetMainGameViewSize()` and `PlayModeView.GetMainPlayModeViewTargetSize()`
- `snapValue.*`: `Handles.SnapValue` (`float`, `Vector2`, `Vector3`) with incremental snapping off,
  active, and masked by active grid snapping (`Global` + `Tool.Move`)
- `distanceToDiamond.*`: `HandleUtility.DistanceToDiamond` and `DistanceToDiamondInternal` across
  orthographic and perspective cameras, identity and translated `Handles.matrix`, rotation, and
  degenerate sizes
- `styles.*`: `EditorStyles.boldFont`, `miniFont`, `miniBoldFont` (including font metrics),
  `knobSize`, `miniKnobSize`, `structHeadingLabel`, `miniTextField`, `toggleGroup`, `frameBox`,
  `foldoutSelected`, and `helpBoxLabel` (including mutation reset on re-read)
- `canCache.*`: `PropertyDrawer.CanCacheInspectorGUI`, `DecoratorDrawer.CanCacheInspectorGUI`, and
  `EditorGUI.CanCacheInspectorGUI`
- `delayedText.*`: `EditorGUILayout.DelayedTextField(SerializedProperty, ...)` (all 3 overloads)
- `cycleButton.*`: `EditorGUI.CycleButton` and `EditorGUILayout.CycleButton` (in-range, out-of-range,
  and click cycling)

## Usage

```bash
python3 tests/projects/editorguirest/run.py record --label a
python3 tests/projects/editorguirest/run.py record --label b
python3 tests/projects/editorguirest/run.py publish a b
python3 tests/projects/editorguirest/run.py gate
```
