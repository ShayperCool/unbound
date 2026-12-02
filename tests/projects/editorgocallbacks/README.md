# Editor GameObjectUtility, Callbacks, Scopes, Title, AssetPreview & BuildPipeline Probe

Records and compares Unity 6000.0.71f1 Editor behaviour for:
- `UnityEditor.GameObjectUtility` (`DuplicateGameObject`, `DuplicateGameObjects`,
  `GetFirstItemPathAfterGameObjectCreationMenuItems`, `GetMonoBehavioursWithMissingScriptCount`,
  `RemoveMonoBehavioursWithMissingScript`)
- `UnityEditor.Callbacks` (`RunAfterClassAttribute`, `RunBeforeClassAttribute`,
  `RunAfterAssemblyAttribute`, `RunBeforeAssemblyAttribute`, `RunAfterPackageAttribute`,
  `RunBeforePackageAttribute`, `RegisterPluginsAttribute`) and `UnityEditor.PostProcessAttribute`
- `UnityEditor.EditorGUIUtility` (`IconSizeScope`, `PropertyCallbackScope`,
  `LoadGeneratedIconOrNormalIcon`, `RegisterResourceForCleanupOnDomainReload`)
- `UnityEditor.ApplicationTitleDescriptor` & `UnityEditor.EditorApplication`
  (`GetDefaultMainWindowTitle`, `GetApplicationTitleDescriptor`, `BuildMainWindowTitle`,
  `updateMainWindowTitle`)
- `UnityEditor.AssetPreview` (`GetMiniTypeThumbnail(Object)`, `GetMiniTypeThumbnailFromClassID`,
  `IsLoadingAssetPreview*`, `IsLoadingAssetPreviews*`, `HasAnyNewPreviewTexturesAvailable*`,
  `HasAssetPreview`, `GetAssetPreview*`, `GetAssetPreviewFromGUID*`, `SetPreviewTextureCacheSize*`,
  `ClearTemporaryAssetPreviews`, `DeletePreviewTextureManagerByID`) and `AssetPreviewUpdater`
- `UnityEditor.BuildPipeline` (`ValidateScenePaths`, `ValidateLocationPathNameForBuildTarget`,
  `GetPlayerConnectionInitiateMode`, `CompatibilityProfileToClassLibFolder`,
  `IsBuildPlatformSupported`, `GetCRCForAssetBundle`, `GetHashForAssetBundle`) and
  `UnityEditor.PostprocessBuildPlayer` (`GetExtensionForBuildTarget`,
  `SupportsInstallInBuildFolder`, `SupportsLz4Compression`)
- `UnityEditor.EditorUtility.ParseMenuName`

Reference captured on macOS Unity 6000.0.71f1 Editor in batch mode (two independent byte-identical repeats).
