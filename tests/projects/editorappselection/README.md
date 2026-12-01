# editorappselection

Measures `UnityEditor.Selection` (`SetSelectionWithActiveObject`, `SetSelectionWithActiveInstanceID`,
`SetFullSelection`, `SetFullSelectionByID`, `SetSelection`, `UpdateSelectionMetaData`,
`dataModeHint`, `activeContextInstanceID`, `postProcessSelectionMetadata`,
`selectedObjectWasDestroyed`, `nonSelectedObjectWasDestroyed`, `GetObjectsMode`,
`assetGUIDsDeepSelection`) and `UnityEditor.EditorApplication` (callback/event fields,
obsolete callback and scene wrappers, `SetSceneRepaintDirty`, `Internal_CallDelayFunctions`,
`Internal_CallUpdateFunctions`, `Internal_InvokeTickEvents`, `Internal_SwitchSkin`,
`scriptingRuntimeVersion`, `IsInitialized`, `CanReloadAssemblies`, `ValidateMenuItem`,
`kLastOpenedScene`, `isBuildingAnyResources`, `isPackageManagerDisabled`, `tagManager`,
`renderSettings`, `buildSessionGUID`, `GetDefaultProjectName`, `RequestRepaintAllViews`)
against Unity 6000.0.71f1.

```sh
python3 tests/projects/editorappselection/run.py record --label r1
python3 tests/projects/editorappselection/run.py record --label r2
python3 tests/projects/editorappselection/run.py publish r1 r2
python3 tests/projects/editorappselection/run.py gate
```
