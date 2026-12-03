using System;
using System.Collections.Generic;
using Unity.Profiling;
using UnityEditor.Profiling;
using UnityEditorInternal;
using UnityEngine;
using Xunit;

namespace UnityEngine.Tests
{
    public sealed class FrameDataViewsTests
    {
        static int StubHits(string member)
        {
            foreach (var entry in Unbound.Runtime.Stubs.HitReport())
                if (entry.Key == member)
                    return entry.Value;
            return 0;
        }

        [Fact]
        public void InvalidRawAndHierarchyViewsMatchMeasured6000_0()
        {
            using var pin = TestRelease.Pin(TestRelease.Measured);

            Assert.Equal(-1, ProfilerDriver.firstFrameIndex);
            Assert.Equal(-1, ProfilerDriver.lastFrameIndex);
            Assert.Equal(-1, FrameDataView.invalidMarkerId);
            Assert.Equal(-1, FrameDataView.invalidThreadIndex);
            Assert.Equal(0UL, FrameDataView.invalidThreadId);
            Assert.Equal(-1, RawFrameDataView.invalidSampleIndex);
            Assert.Equal(-1, HierarchyFrameDataView.invalidSampleId);

            var uoi = default(FrameDataView.UnityObjectInfo);
            Assert.Null(uoi.name);
            Assert.Equal(0, uoi.nativeTypeIndex);
            Assert.Equal(0, uoi.relatedGameObjectInstanceId);
            Assert.Equal(0UL, uoi.allocationRootId);

            var nti = default(FrameDataView.UnityObjectNativeTypeInfo);
            Assert.Null(nti.name);
            Assert.Equal(0, nti.baseNativeTypeIndex);

            var gfx = default(FrameDataView.GfxResourceInfo);
            Assert.Equal(0UL, gfx.relatedAllocationRootId);
            Assert.Equal(0, gfx.relatedInstanceId);

            var cat = default(ProfilerCategoryInfo);
            Assert.Equal((ushort)0, cat.id);
            Assert.Null(cat.name);
            Assert.Equal((ProfilerCategoryFlags)0, cat.flags);
            Assert.Equal(new Color32(0, 0, 0, 0), cat.color);
            Assert.True(System.Runtime.CompilerServices.RuntimeHelpers.IsReferenceOrContainsReferences<ProfilerCategoryInfo>());

            Assert.Equal(new Color32(123, 158, 5, 255), FrameDataView.GetMarkerCategoryColor(0));
            Assert.Equal(new Color32(52, 136, 167, 255), FrameDataView.GetMarkerCategoryColor(1));
            Assert.Equal(new Color32(204, 112, 0, 255), FrameDataView.GetMarkerCategoryColor(5));
            Assert.Equal(new Color32(97, 73, 133, 255), FrameDataView.GetMarkerCategoryColor(38));
            var customCat = new ProfilerCategory("FrameDataViewsTestsCustomCat", ProfilerCategoryColor.Animation);
            Assert.Throws<IndexOutOfRangeException>(() => FrameDataView.GetMarkerCategoryColor(39));
            Assert.Throws<IndexOutOfRangeException>(() => FrameDataView.GetMarkerCategoryColor((ushort)customCat));
            Assert.Throws<IndexOutOfRangeException>(() => FrameDataView.GetMarkerCategoryColor(65535));
            Assert.Equal(-1, ProfilerTimeSampleSelection.GetThreadIndex(-1, "", "Main Thread", 0));

            using var raw = ProfilerDriver.GetRawFrameDataView(-1, 0);
            Assert.NotNull(raw);
            Assert.False(raw.valid);
            Assert.Throws<NullReferenceException>(() => _ = raw.frameIndex);
            Assert.Throws<NullReferenceException>(() => _ = raw.threadIndex);
            Assert.Throws<NullReferenceException>(() => _ = raw.threadName);
            Assert.Throws<NullReferenceException>(() => _ = raw.sampleCount);
            Assert.Throws<NullReferenceException>(() => raw.GetMarkerId("Main Thread"));
            Assert.Throws<NullReferenceException>(() => raw.GetCounterValueAsLong(0));
            Assert.Throws<NullReferenceException>(() => raw.GetSampleName(0));
            Assert.Throws<NullReferenceException>(() => raw.GetSampleMetadataAsLong(0, 0));
            Assert.Throws<NullReferenceException>(() => raw.GetUnityObjectInfo(0, out _));

            using var raw2 = ProfilerDriver.GetRawFrameDataView(-1, 0);
            Assert.True(raw.Equals(raw));
            Assert.True(raw.Equals(raw2));
            Assert.False(raw.Equals(null));
            Assert.Throws<NullReferenceException>(() => raw.GetHashCode());
            Assert.Throws<ArgumentNullException>(() => raw.GetSampleCallstack(0, null));

            raw.Dispose();
            raw.Dispose();
            Assert.False(raw.valid);

            using var hier = ProfilerDriver.GetHierarchyFrameDataView(-1, 0, HierarchyFrameDataView.ViewModes.MergeSamplesWithTheSameName, HierarchyFrameDataView.columnTotalTime, false);
            Assert.NotNull(hier);
            Assert.False(hier.valid);
            Assert.False(raw.Equals(hier));
            Assert.Throws<NullReferenceException>(() => hier.GetHashCode());
            Assert.Throws<ArgumentNullException>(() => hier.GetItemCallstack(0, null));
            Assert.Throws<ArgumentNullException>(() => hier.GetItemMergedSamplesColumnData(0, 0, null));
            Assert.Throws<ArgumentNullException>(() => hier.GetItemMergedSamplesColumnDataAsFloats(0, 0, null));
            Assert.Throws<ArgumentNullException>(() => hier.GetItemMergedSamplesColumnDataAsDoubles(0, 0, null));
            Assert.Throws<ArgumentNullException>(() => hier.GetItemMergedSamplesInstanceID(0, null));
            Assert.Throws<ArgumentNullException>(() => hier.GetItemMergedSampleCallstack(0, 0, null));
            Assert.Throws<ArgumentNullException>(() => hier.GetItemMarkerIDPath(0, null));
            Assert.Throws<NullReferenceException>(() => _ = hier.viewMode);
            Assert.Throws<NullReferenceException>(() => hier.GetRootItemID());
            Assert.Throws<NullReferenceException>(() => hier.GetItemName(0));
            Assert.Throws<NullReferenceException>(() => hier.GetItemColumnDataAsDouble(0, HierarchyFrameDataView.columnTotalTime));
            Assert.Throws<NullReferenceException>(() => hier.GetItemChildren(0, new List<int>()));
            Assert.Throws<NullReferenceException>(() => hier.GetItemMergedSampleCallstack(0, 0, new List<ulong>()));
            Assert.Throws<NullReferenceException>(() => hier.ResolveItemMergedSampleCallstack(0, 0));

            hier.Dispose();
            hier.Dispose();
            Assert.False(hier.valid);
        }

        [Fact]
        public void UnmeasuredFamilyReportsStubNotImplemented()
        {
            using var pin = TestRelease.Pin(TestRelease.Unmeasured);

            string[] members =
            {
                "UnityEditorInternal.ProfilerDriver.firstFrameIndex",
                "UnityEditorInternal.ProfilerDriver.lastFrameIndex",
                "UnityEditorInternal.ProfilerDriver.GetRawFrameDataView",
                "UnityEditorInternal.ProfilerDriver.GetHierarchyFrameDataView",
                "UnityEditor.Profiling.FrameDataView.GetMarkerCategoryColor",
                "UnityEditor.Profiling.ProfilerTimeSampleSelection.GetThreadIndex",
                "UnityEditor.Profiling.ProfilerCategoryInfo.id",
                "UnityEditor.Profiling.ProfilerCategoryInfo.color",
                "UnityEditor.Profiling.ProfilerCategoryInfo.name",
                "UnityEditor.Profiling.ProfilerCategoryInfo.flags",
                "UnityEditor.Profiling.FrameDataView.UnityObjectInfo.name",
                "UnityEditor.Profiling.FrameDataView.UnityObjectInfo.nativeTypeIndex",
                "UnityEditor.Profiling.FrameDataView.UnityObjectInfo.relatedGameObjectInstanceId",
                "UnityEditor.Profiling.FrameDataView.UnityObjectInfo.allocationRootId",
                "UnityEditor.Profiling.FrameDataView.UnityObjectNativeTypeInfo.name",
                "UnityEditor.Profiling.FrameDataView.UnityObjectNativeTypeInfo.baseNativeTypeIndex",
                "UnityEditor.Profiling.FrameDataView.GfxResourceInfo.relatedAllocationRootId",
                "UnityEditor.Profiling.FrameDataView.GfxResourceInfo.relatedInstanceId",
            };
            var before = new int[members.Length];
            for (int i = 0; i < members.Length; i++)
                before[i] = StubHits(members[i]);

            _ = ProfilerDriver.firstFrameIndex;
            _ = ProfilerDriver.lastFrameIndex;
            Assert.Null(ProfilerDriver.GetRawFrameDataView(-1, 0));
            Assert.Null(ProfilerDriver.GetHierarchyFrameDataView(-1, 0, HierarchyFrameDataView.ViewModes.Default, HierarchyFrameDataView.columnTotalTime, false));
            _ = FrameDataView.GetMarkerCategoryColor(0);
            _ = ProfilerTimeSampleSelection.GetThreadIndex(-1, "", "Main Thread", 0);
            var cat = default(ProfilerCategoryInfo);
            _ = cat.id;
            _ = cat.color;
            _ = cat.name;
            _ = cat.flags;
            var uoi = default(FrameDataView.UnityObjectInfo);
            _ = uoi.name;
            _ = uoi.nativeTypeIndex;
            _ = uoi.relatedGameObjectInstanceId;
            _ = uoi.allocationRootId;
            var nti = default(FrameDataView.UnityObjectNativeTypeInfo);
            _ = nti.name;
            _ = nti.baseNativeTypeIndex;
            var gfx = default(FrameDataView.GfxResourceInfo);
            _ = gfx.relatedAllocationRootId;
            _ = gfx.relatedInstanceId;

            int floatColBefore = StubHits("UnityEditor.Profiling.HierarchyFrameDataView.GetItemColumnDataAsFloat");
            using var unmeasuredHier = new HierarchyFrameDataView(-1, 0, HierarchyFrameDataView.ViewModes.Default, HierarchyFrameDataView.columnTotalTime, false);
            _ = unmeasuredHier.GetItemColumnDataAsFloat(0, 0);
            Assert.True(StubHits("UnityEditor.Profiling.HierarchyFrameDataView.GetItemColumnDataAsFloat") > floatColBefore);

            for (int i = 0; i < members.Length; i++)
                Assert.True(StubHits(members[i]) > before[i], $"Expected stub hit for {members[i]}");
        }
    }
}
