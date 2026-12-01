# assetdbhelpers

Records Unity 6000.0.71f1 Editor behaviour (batch mode) for `AssetDatabase` helpers:

- `folderGuid.*`: `AssetDatabase.assetFolderGUID`
- `fromMeta.*`: `AssetDatabase.GetAssetPathFromTextMetaFilePath`
- `mainId.*`: `AssetDatabase.GetMainAssetInstanceID` (loaded, unloaded without loading, folders,
  settings, missing/empty/null/odd path spellings)
- `idFlags.*`: `AssetDatabase.IsMainAsset(int)`, `IsSubAsset(int)`, `IsNativeAsset(int)`,
  `IsForeignAsset(int)` across native/foreign main assets, visible/hidden/unsaved sub-assets,
  prefabs, folders, settings, unloaded assets, runtime/destroyed objects, and invalid IDs
- `loadGuid.*`, `loadMainGuid.*`, `guidToPathInt.*`: `LoadAssetByGUID(GUID, Type)`,
  `LoadAssetByGUID<T>(GUID)`, `LoadMainAssetAtGUID(GUID)`, `GUIDToAssetPath_Internal(GUID)`
- `labels.*`: `AssetDatabase.GetLabels(GUID)`
- `lazy.*`: `AssetDatabase.TryGetGUIDAndLocalFileIdentifier<T>(LazyLoadReference<T>, out string, out long)`
- `idsToGuids.*`: `AssetDatabase.InstanceIDsToGUIDs(NativeArray<int>, NativeArray<GUID>)`
- `customDep.*`: `AssetDatabase.RegisterCustomDependency` and `UnregisterCustomDependencyPrefixFilter`

## Usage

```bash
python3 tests/projects/assetdbhelpers/run.py record --label a
python3 tests/projects/assetdbhelpers/run.py record --label b
python3 tests/projects/assetdbhelpers/run.py publish a b
python3 tests/projects/assetdbhelpers/run.py gate
```

## Reference

`Reference/unity-6000.0.71f1/values.jsonl`: two independent, byte-identical macOS batch captures.
Values compare exactly (tolerance 0).
