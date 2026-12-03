# profilerview

Measures `Unity.Profiling.Editor.ProfilerModule`, `ProfilerModuleViewController`,
`ProfilerModuleTypeValidator`, `StandardDetailsViewController`,
`UnityEditor.ProfilerWindow`, `UnityEditor.Profiling.ProfilerEditorUtility`, and
`Unity.Profiling.Memory.MemoryProfiler` helpers against Unity 6000.0.71f1:

- `ProfilerModule.IsValidDisplayName`, initial field/property defaults (`area = -1`, `orderIndex = int.MaxValue`, null `ChartCounters`, empty `GetAutoEnabledCategoryNames`), `Initialize` / `AssertIsValid` (including null `ProfilerWindow`, blank identifier, and blank display name), preference keys (`activeStatePreferenceKey`, `orderIndexPreferenceKey`, `legacyPreferenceKey`), `SetName`, `InternalSetChartCounters`, `InternalSetAutoEnabledCategoryNames`, `ToggleActive`, `LocalizationResource`, `CreateDetailsViewController`, `CreateDetailsView` / `CloseDetailsView`, and uninitialized chart guards (`GetMinimumChartHeight`, `DeleteAllPreferences`, `ResetToDefaultPreferences`)
- `ProfilerModuleTypeValidator.IsValidModuleTypeDefinition` across valid, missing-attribute, blank-name, abstract, open/closed generic, non-default-ctor, non-`ProfilerModule`, and `null` types
- `ProfilerModuleViewController` null-window ctor, lazy `View` caching, `Dispose()` double-dispose semantics, `Dispose(false)` setting `Disposed`, and `StandardDetailsViewController`
- `ProfilerEditorUtility` `IProfilerWindowController` helpers (`GetActiveVisibleFrameIndex`, `SetActiveVisibleFrameIndex`, `GetProfilerModuleByType<T>`) on `null` and real `ProfilerWindow`, and all three `SetSelection` overloads on `null` and non-internal `IProfilerFrameTimeViewSampleSelectionController`
- `MemoryProfiler.WriteIntToByteArray` (little-endian int32, negative, out-of-bounds), `WriteStringToByteArray` (UTF-16LE chars, empty, non-ASCII, null), `MemorySnapshotMetadata.Data`, and `TakeSnapshot` on null/empty paths
