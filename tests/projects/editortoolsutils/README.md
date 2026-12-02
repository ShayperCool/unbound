# EditorToolsUtils

Measures Unity 6000.0.71f1 (macOS Editor in batch mode, two identical captures) for:
- `UnityEditor.AssetsMenuUtility` (`ScriptTemplate` 0..17 template paths under `<applicationContentsPath>/Resources/ScriptTemplates/`, `SelectionHasImmutable`)
- `UnityEditor.TransformUtils` (`GetInspectorRotation`, `SetInspectorRotation`, `GetConstrainProportions`, `SetConstrainProportions`), `Selection.DoAllGOsHaveConstrainProportionsEnabled`, `ConstrainProportionsTransformScale`
- Remaining `UnityEditor.Tools` (`lockedLayers`, `onToolChanged`, `SyncToolEnum`, `RepaintAllToolViews`, `handleRect`, `handleRectRotation`, `LockHandleRectRotation`, `UnlockHandleRectRotation`, `vertexDraggingShortcutEvent`)
- Pure `UnityEditor.Editor` helpers (`kLineHeight`, `canEditMultipleObjects`, `IsEnabled`, `IsOpenForEdit`, `IsAppropriateFileOpenForEdit`, `HasLargeHeader`, `ShouldHideOpenButton`, `CanOpenMultipleObjects`, `ShouldTryToMakeEditableOnOpen`, `InternalSetHidden`, `InternalSetContextObject`, `GetWorldBoundsOfTarget`, `IToolModeOwner` members, `OnForceReloadInspector`, `isInspectorDirty`, `propertyViewer`, `GetOptimizedGUIBlock`, `OnOptimizedInspectorGUI`, `CleanupPropertyEditor`, `OnPostIconGUI`, `SerializedObjectNotCreatableException`)
- `UnityEditor.EditorGUIUtility` (`SetVisibleLayers`, `SetLockedLayers`, `SetCurrentViewCursor`, `ClearCurrentViewCursor`, `LoadIconForSkin`, obsolete `RenderGameViewCameras` overloads)
- `UnityEditorInternal.InternalEditorUtility` (`CountToString`, `PassAndReturnVector2`, `PassAndReturnColor32`, `GetApplicationExtensionForRuntimePlatform`, `IsScriptOrAssembly`, `GetAllScriptGUIDs`, `IsUnityAssembly`, sorting-layer query helpers, `expandedProjectWindowItems`, default/web/remote screen dimensions, `DetermineDepthOrder`, `DetectDotNetDll`/`IsDotNetDll`/`IsDotNet4Dll`)
- `UnityEditor.EditorUtility` (`IsValidUnityYAML`, `CollectDeepHierarchy`, `SetCameraAnimateMaterials`, `SetCameraAnimateMaterialsTime`, `SetSelectedRenderState`, `SetSelectedWireframeHidden`, `WarnPrefab`)

```sh
UNBOUND_PROBE_UNITY_VERSION=6000.0.71f1 python3 tests/projects/editortoolsutils/run.py record --label native-a
UNBOUND_PROBE_UNITY_VERSION=6000.0.71f1 python3 tests/projects/editortoolsutils/run.py record --label native-b
UNBOUND_PROBE_UNITY_VERSION=6000.0.71f1 python3 tests/projects/editortoolsutils/run.py publish native-a native-b
UNBOUND_PROBE_UNITY_VERSION=6000.0.71f1 python3 tests/projects/editortoolsutils/run.py gate
```
