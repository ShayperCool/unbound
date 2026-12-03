# profilerframedata

Measures `UnityEditor.Profiling.FrameDataView`, `RawFrameDataView`,
`HierarchyFrameDataView`, `ProfilerCategoryInfo`, and
`UnityEditorInternal.ProfilerDriver` frame-view queries against Unity 6000.0.71f1:

- Constants and default struct layouts (`MarkerMetadataInfo`, `MarkerInfo`, `MethodInfo`, `UnityObjectInfo`, `UnityObjectNativeTypeInfo`, `GfxResourceInfo`, `ProfilerCategoryInfo`, `RawFrameDataView.FlowEvent`)
- Invalid / unrecorded frame views returned by `ProfilerDriver.GetRawFrameDataView` and `ProfilerDriver.GetHierarchyFrameDataView` (`valid`, properties, query methods, list out-parameters, `Equals`/`GetHashCode`, and double-`Dispose`)
- `FrameDataView.GetMarkerCategoryColor`
- `ProfilerTimeSampleSelection.GetThreadIndex` on invalid frames
