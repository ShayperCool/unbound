# graphicscore

Measures Unity 6000.0.71f1 Linux GPU Editor behaviour for:
- `UnityEditor.ShaderUtil.allowAsyncCompilation` and `hardwareSupportsFullNPOT`
- `UnityEngine.SystemInfo.supportsGpuRecorder` and `UnityEngine.Device.SystemInfo.supportsGpuRecorder`
- `UnityEngine.QualitySettings.GetActiveQualityLevelsForPlatform`, `GetActiveQualityLevelsForPlatformCount`, `InternalGetRenderPipelineAssetsForPlatform`, and `GetRenderPipelineAssetsForPlatform<T>` across excluded platforms, missing/empty/null platform names, all-overridden platforms, and typed `RenderPipelineAsset` filtering
- `UnityEditor.Lightmapping.SetLightingDataAssetForScene`, `ClearLightingDataAsset`, `Clear`, and `ClearDiskCache`
