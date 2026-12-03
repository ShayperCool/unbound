using System;
using System.Collections.Generic;
using Unity.Profiling;
using Unity.Profiling.Editor;
using Unity.Profiling.Memory;
using UnityEditor;
using UnityEditor.Profiling;
using UnityEditorInternal;
using UnityEngine;
using UnityEngine.UIElements;
using Xunit;
using Object = UnityEngine.Object;

namespace UnityEngine.Tests
{
    public sealed class ProfilerViewTests
    {
        [ProfilerModuleMetadata("UnitTest Valid Module", IconPath = "Icons/Test.png")]
        sealed class TestProfilerModule : ProfilerModule
        {
            static readonly ProfilerCounterDescriptor[] k_Counters =
            {
                new ProfilerCounterDescriptor("CounterA", ProfilerCategory.Scripts),
                new ProfilerCounterDescriptor("CounterB", "CustomCat"),
            };

            public TestProfilerModule()
                : base(k_Counters, ProfilerModuleChartType.StackedArea, new[] { "Scripts", "CustomCat" })
            {
            }

            public TestProfilerModule(ProfilerCounterDescriptor[] counters, ProfilerModuleChartType chartType, string[] autoCats)
                : base(counters, chartType, autoCats)
            {
            }

            public ProfilerWindow ExposedWindow => ProfilerWindow;
            public string ExposedIconPath => IconPath;
            public string ExposedActiveKey => activeStatePreferenceKey;
            public string ExposedOrderKey => orderIndexPreferenceKey;
            public string ExposedLegacyKey => legacyPreferenceKey;
            public string[] ExposedAutoCats => GetAutoEnabledCategoryNames;
            public void CallSetName(string name) => SetName(name);
        }

        sealed class NoAttrProfilerModule : ProfilerModule
        {
            public NoAttrProfilerModule() : base(null) { }
        }

        [ProfilerModuleMetadata("   ")]
        sealed class BlankNameProfilerModule : ProfilerModule
        {
            public BlankNameProfilerModule() : base(null) { }
        }

        abstract class AbstractProfilerModule : ProfilerModule
        {
            protected AbstractProfilerModule() : base(null) { }
        }

        sealed class TestViewController : ProfilerModuleViewController
        {
            public int CreateViewCalls;
            public int DisposeCalls;
            public bool LastDisposing;

            public TestViewController(ProfilerWindow window) : base(window) { }
            public ProfilerWindow ExposedWindow => ProfilerWindow;
            public void CallBaseDispose(bool disposing) => base.Dispose(disposing);

            protected override VisualElement CreateView()
            {
                CreateViewCalls++;
                return new Label("UnitTestView");
            }

            protected override void Dispose(bool disposing)
            {
                DisposeCalls++;
                LastDisposing = disposing;
                base.Dispose(disposing);
            }
        }

        sealed class ExternalSelectionController : IProfilerFrameTimeViewSampleSelectionController
        {
            public ProfilerTimeSampleSelection selection => null;
            public string sampleNameSearchFilter { get; set; }
            public int focusedThreadIndex { get; set; }
            public event Action<IProfilerFrameTimeViewSampleSelectionController, ProfilerTimeSampleSelection> selectionChanged;
            public bool SetSelection(ProfilerTimeSampleSelection sel) { selectionChanged?.Invoke(this, sel); return true; }
            public void ClearSelection() { }
        }

        sealed class InternalSelectionController : IProfilerFrameTimeViewSampleSelectionController, IProfilerFrameTimeViewSampleSelectionControllerInternal
        {
            public int ActiveFrame = 12;
            public int NextRawSampleIndex = 7;
            public string LastSampleName;
            public string LastMarkerNamePath;
            public int LastMarkerId;
            public ProfilerTimeSampleSelection LastSelection;
            public List<int> LastMarkerIdPath;

            public ProfilerTimeSampleSelection selection => LastSelection;
            public string sampleNameSearchFilter { get; set; }
            public int focusedThreadIndex { get; set; }
            public event Action<IProfilerFrameTimeViewSampleSelectionController, ProfilerTimeSampleSelection> selectionChanged;
            public IProfilerWindowController profilerWindow => null;

            public bool SetSelection(ProfilerTimeSampleSelection sel) { LastSelection = sel; selectionChanged?.Invoke(this, sel); return true; }
            public void ClearSelection() { LastSelection = null; }

            public int FindMarkerPathAndRawSampleIndexToFirstMatchingSampleInCurrentView(int frameIndex, int threadIndex, string sampleName, out List<int> markerIdPath, string markerNamePath = null)
            {
                LastSampleName = sampleName;
                LastMarkerNamePath = markerNamePath;
                markerIdPath = new List<int> { 1, 2 };
                return NextRawSampleIndex;
            }

            public int FindMarkerPathAndRawSampleIndexToFirstMatchingSampleInCurrentView(int frameIndex, int threadIndex, ref string sampleName, ref List<int> markerIdPath, int sampleMarkerId)
            {
                LastMarkerId = sampleMarkerId;
                sampleName = $"Marker_{sampleMarkerId}";
                markerIdPath ??= new List<int> { sampleMarkerId };
                return NextRawSampleIndex;
            }

            public void SetSelectionWithoutIntegrityChecks(ProfilerTimeSampleSelection selectionToSet, List<int> markerIdPath)
            {
                LastSelection = selectionToSet;
                LastMarkerIdPath = markerIdPath;
            }

            public int GetActiveVisibleFrameIndexOrLatestFrameForSettingTheSelection() => ActiveFrame;
        }

        static int StubHits(string member)
        {
            foreach (var entry in Unbound.Runtime.Stubs.HitReport())
                if (entry.Key == member)
                    return entry.Value;
            return 0;
        }

        [Fact]
        public void ProfilerModuleLifecycleAndValidatorMatchMeasured6000_0()
        {
            using var pin = TestRelease.Pin(TestRelease.Measured);

            Assert.False(ProfilerModule.IsValidDisplayName(null));
            Assert.False(ProfilerModule.IsValidDisplayName(""));
            Assert.False(ProfilerModule.IsValidDisplayName("   "));
            Assert.True(ProfilerModule.IsValidDisplayName("Valid"));

            Assert.True(ProfilerModuleTypeValidator.IsValidModuleTypeDefinition(typeof(TestProfilerModule), out var validAttr, out var validErr));
            Assert.Equal("UnitTest Valid Module", validAttr.DisplayName);
            Assert.Null(validErr);

            Assert.False(ProfilerModuleTypeValidator.IsValidModuleTypeDefinition(typeof(NoAttrProfilerModule), out var noAttr, out var noAttrErr));
            Assert.Null(noAttr);
            Assert.False(string.IsNullOrEmpty(noAttrErr));

            Assert.False(ProfilerModuleTypeValidator.IsValidModuleTypeDefinition(typeof(BlankNameProfilerModule), out var blankAttr, out var blankErr));
            Assert.NotNull(blankAttr);
            Assert.False(string.IsNullOrEmpty(blankErr));

            Assert.False(ProfilerModuleTypeValidator.IsValidModuleTypeDefinition(typeof(AbstractProfilerModule), out var absAttr, out var absErr));
            Assert.Null(absAttr);
            Assert.Null(absErr);

            Assert.False(ProfilerModuleTypeValidator.IsValidModuleTypeDefinition(typeof(object), out _, out var objErr));
            Assert.False(string.IsNullOrEmpty(objErr));

            Assert.False(ProfilerModuleTypeValidator.IsValidModuleTypeDefinition(null, out _, out var nullErr));
            Assert.Null(nullErr);

            var modNull = new TestProfilerModule(null, ProfilerModuleChartType.Line, null);
            Assert.Null(modNull.ChartCounters);
            Assert.Empty(modNull.ExposedAutoCats);
            Assert.Equal((UnityEngine.Profiling.ProfilerArea)(-1), modNull.area);
            Assert.Equal(ProfilerModule.k_UndefinedOrderIndex, modNull.orderIndex);
            Assert.Throws<InvalidOperationException>(() => modNull.AssertIsValid());
            Assert.Throws<NullReferenceException>(() => modNull.GetMinimumChartHeight());

            var win = ScriptableObject.CreateInstance<ProfilerWindow>();
            try
            {
                var mod = new TestProfilerModule();
                Assert.Throws<InvalidOperationException>(() =>
                    mod.Initialize(new ProfilerModule.InitializationArgs("id.1", "Display", "Icons/A.png", null)));
                Assert.Equal("id.1", mod.Identifier);
                Assert.Equal("Display", mod.DisplayName);
                Assert.Equal("Icons/A.png", mod.ExposedIconPath);

                mod.Initialize(new ProfilerModule.InitializationArgs("id.2", "Display 2", "Icons/B.png", win));
                mod.AssertIsValid();
                Assert.Same(win, mod.ExposedWindow);
                Assert.Equal("ProfilerModule.id.2.Active", mod.ExposedActiveKey);
                Assert.Equal("ProfilerModule.id.2.OrderIndex", mod.ExposedOrderKey);
                Assert.Null(mod.ExposedLegacyKey);

                mod.CallSetName("Renamed");
                Assert.Equal("Renamed", mod.DisplayName);
                Assert.Equal("id.2", mod.Identifier);

                mod.active = true;
                mod.ToggleActive();
                Assert.False(mod.active);

                var ve = mod.CreateDetailsView();
                Assert.NotNull(ve);
                mod.CloseDetailsView();
                mod.CloseDetailsView();

                var vc = new TestViewController(win);
                Assert.False(vc.Disposed);
                var v1 = vc.View;
                var v2 = vc.View;
                Assert.Same(v1, v2);
                Assert.Equal(1, vc.CreateViewCalls);
                vc.Dispose();
                Assert.True(vc.Disposed);
                Assert.Equal(1, vc.DisposeCalls);
                Assert.True(vc.LastDisposing);
                Assert.Same(v1, vc.View);
                vc.Dispose();
                Assert.Equal(2, vc.DisposeCalls);

                var vcFalse = new TestViewController(null);
                vcFalse.CallBaseDispose(false);
                Assert.True(vcFalse.Disposed);
            }
            finally
            {
                Object.DestroyImmediate(win);
            }
        }

        [Fact]
        public void ProfilerEditorUtilityAndMemoryProfilerMatchMeasured6000_0()
        {
            using var pin = TestRelease.Pin(TestRelease.Measured);

            var win = ScriptableObject.CreateInstance<ProfilerWindow>();
            try
            {
                IProfilerWindowController wc = win;
                Assert.Equal(-1, wc.GetActiveVisibleFrameIndex());
                wc.SetActiveVisibleFrameIndex(15);
                Assert.Equal(15, wc.GetActiveVisibleFrameIndex());
                Assert.Null(wc.GetProfilerModuleByType<TestProfilerModule>());

                IProfilerWindowController nullWc = null;
                Assert.Throws<NullReferenceException>(() => nullWc.GetActiveVisibleFrameIndex());
                Assert.Throws<NullReferenceException>(() => nullWc.SetActiveVisibleFrameIndex(1));
                Assert.Throws<NullReferenceException>(() => nullWc.GetProfilerModuleByType<TestProfilerModule>());
            }
            finally
            {
                Object.DestroyImmediate(win);
            }

            var ext = new ExternalSelectionController();
            Assert.Throws<ArgumentNullException>(() => ProfilerEditorUtility.SetSelection(null, 0, "", "Main Thread", "Sample"));
            Assert.Throws<ArgumentNullException>(() => ProfilerEditorUtility.SetSelection(ext, 0, "", "Main Thread", "Sample"));
            Assert.Throws<ArgumentNullException>(() => ProfilerEditorUtility.SetSelection(ext, 0, "", "Main Thread", 1));
            Assert.Throws<ArgumentNullException>(() => ProfilerEditorUtility.SetSelection(ext, "Sample"));

            var internalCtrl = new InternalSelectionController();
            Assert.True(internalCtrl.SetSelection("Root/Child/Leaf"));
            Assert.Equal("Leaf", internalCtrl.LastSampleName);
            Assert.Equal("Root/Child/Leaf", internalCtrl.LastMarkerNamePath);
            Assert.Equal(12, internalCtrl.LastSelection.frameIndex);
            Assert.Equal(7, internalCtrl.LastSelection.rawSampleIndex);

            Assert.True(internalCtrl.SetSelection(5, "", "Main Thread", 99));
            Assert.Equal(99, internalCtrl.LastMarkerId);
            Assert.Equal("Marker_99", internalCtrl.LastSelection.sampleDisplayName);

            var buf = new byte[16];
            int o1 = MemoryProfiler.WriteIntToByteArray(buf, 0, 305419896);
            int o2 = MemoryProfiler.WriteStringToByteArray(buf, o1, "AB");
            int o3 = MemoryProfiler.WriteStringToByteArray(buf, o2, "\u00e9");
            Assert.Equal(4, o1);
            Assert.Equal(8, o2);
            Assert.Equal(10, o3);
            Assert.Equal(new byte[] { 0x78, 0x56, 0x34, 0x12, 0x41, 0x00, 0x42, 0x00, 0xE9, 0x00 }, buf[..o3]);
            Assert.Throws<NullReferenceException>(() => MemoryProfiler.WriteStringToByteArray(buf, 0, null));
            Assert.Throws<IndexOutOfRangeException>(() => MemoryProfiler.WriteIntToByteArray(new byte[2], 0, 1));

            string cbPath = null;
            bool cbOk = true;
            MemoryProfiler.TakeSnapshot(null, (p, ok) => { cbPath = p; cbOk = ok; });
            Assert.Equal(string.Empty, cbPath);
            Assert.False(cbOk);

            // EditStartupDomainReload clears CreatingMetadata subscribers.
            var metaField = typeof(MemoryProfiler).GetField(
                nameof(MemoryProfiler.CreatingMetadata),
                System.Reflection.BindingFlags.Static | System.Reflection.BindingFlags.NonPublic);
            Assert.NotNull(metaField);
            Action<MemorySnapshotMetadata> handler = _ => { };
            MemoryProfiler.CreatingMetadata += handler;
            Assert.NotNull(metaField.GetValue(null));
            EditStartupDomainReload.ClearDomainState(null);
            Assert.Null(metaField.GetValue(null));
        }

        [Fact]
        public void UnmeasuredFamilyReportsStubNotImplemented()
        {
            using var pin = TestRelease.Pin(TestRelease.Unmeasured);

            string[] members =
            {
                "Unity.Profiling.Editor.ProfilerModule.ctor",
                "Unity.Profiling.Editor.ProfilerModule.IsValidDisplayName",
                "Unity.Profiling.Editor.ProfilerModuleTypeValidator.IsValidModuleTypeDefinition",
                "Unity.Profiling.Editor.ProfilerModuleViewController.ctor",
                "Unity.Profiling.Editor.ProfilerModuleViewController.Dispose",
                "UnityEditor.Profiling.ProfilerEditorUtility.SetSelection",
                "Unity.Profiling.Memory.MemoryProfiler.WriteIntToByteArray",
                "Unity.Profiling.Memory.MemoryProfiler.WriteStringToByteArray",
                "Unity.Profiling.Memory.MemoryProfiler.TakeSnapshot",
            };
            var before = new int[members.Length];
            for (int i = 0; i < members.Length; i++)
                before[i] = StubHits(members[i]);

            _ = new TestProfilerModule();
            Assert.False(ProfilerModule.IsValidDisplayName("Valid"));
            Assert.False(ProfilerModuleTypeValidator.IsValidModuleTypeDefinition(typeof(TestProfilerModule), out _, out _));
            var vc = new TestViewController(null);
            vc.Dispose();
            Assert.False(ProfilerEditorUtility.SetSelection(null, "Sample"));
            Assert.Equal(0, MemoryProfiler.WriteIntToByteArray(new byte[4], 0, 1));
            Assert.Equal(0, MemoryProfiler.WriteStringToByteArray(new byte[4], 0, "A"));
            MemoryProfiler.TakeSnapshot("", null);

            for (int i = 0; i < members.Length; i++)
                Assert.True(StubHits(members[i]) > before[i], $"Expected stub hit for {members[i]}");
        }
    }
}
