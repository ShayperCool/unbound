# PlayerSettings rest probe

Records Unity 6000.0.71f1 `PlayerSettings` and `PlayerSettings.Android` members in Play mode
(batch mode Editor, macOS; OS-independent values):

- `map.*`: per-platform maps (`GetDefaultScriptingBackend`, `Get/SetScriptingBackend`,
  `Get/SetApiCompatibilityLevel`, `Get/SetIl2CppCompilerConfiguration` including `iOS`,
  `Get/SetIl2CppCodeGeneration`, `Get/SetIl2CppStacktraceInformation` including WebGL fallback,
  `Get/SetManagedStrippingLevel` including backend-switch fallback, `Get/SetArchitecture`,
  `Get/SetMobileMTRendering`), `NamedBuildTarget.Unknown` error handling, and obsolete
  `BuildTargetGroup` overloads.
- `scalar.*`, `stacktrace.*`: `MTRendering`, `gpuSkinning`, `stereoRenderingPath`,
  `displayResolutionDialog`, `useHDRDisplay`, `allowHDRDisplaySupport`, `suppressCommonWarnings`,
  `stripUnusedMeshComponents`, `bakeCollisionMeshes`, `insecureHttpOption`, `mipStripping`,
  `cloudProjectId`/`SetCloudProjectId` (and `Application.cloudProjectId` sync),
  `defaultInterfaceOrientation`, `enableCrashReportAPI`, and `Get/SetStackTraceLogType` (and
  `Application.GetStackTraceLogType` sync).
- `batching.*`, `gfxJobs.*`, `gfxApi.*`: per-`BuildTarget` batching, graphics jobs (including
  `PlayerSettings.graphicsJobs` active-target equivalence), and `Get/SetUseDefaultGraphicsAPIs` /
  `Get/SetGraphicsAPIs` (including fresh vs existing automatic entry behavior).
- `android.*`: `PlayerSettings.Android` (`targetArchitectures`, `splitApplicationBinary`,
  `GetMinTargetAPILevel`, `applicationEntry`, `enableArmv9SecurityFeatures`, `useCustomKeystore`,
  `keystoreName` including project-relative path normalization, `keystorePass`, `keyaliasName`,
  `keyaliasPass`, `renderOutsideSafeArea`, `startInFullscreen`, `forceSDCardPermission`,
  `androidTVCompatibility`, `minifyDebug`, `minifyRelease`, null string handling).
- `playNoSave`: `AssetDatabase.SaveAssets()` in Play mode leaves `ProjectSettings.asset` unchanged.

## Usage

```bash
python3 tests/projects/playersettingsrest/run.py record --label run-a
python3 tests/projects/playersettingsrest/run.py record --label run-b
python3 tests/projects/playersettingsrest/run.py publish run-a run-b
python3 tests/projects/playersettingsrest/run.py gate
```

## Reference

`Reference/unity-6000.0.71f1/values.jsonl`: two independent, byte-identical macOS batch captures.
