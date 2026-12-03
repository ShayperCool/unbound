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

        [ProfilerModuleMetadata("Not A Module")]
        sealed class AttributedNonModule
        {
        }

        [ProfilerModuleMetadata("Lifecycle Unit Module", IconPath = "Icons/Lc.png")]
        sealed class LifecycleTestModule : ProfilerModule
        {
            public readonly List<string> Events = new List<string>();
            public bool ReturnNullController;

            public LifecycleTestModule()
                : base(new[] { new ProfilerCounterDescriptor("A", ProfilerCategory.Scripts) })
            {
            }

            internal override void LegacyModuleInitialize() => Events.Add("LegacyInit");
            private protected override void OnSelected() => Events.Add("OnSelected");
            private protected override void OnDeselected() => Events.Add("OnDeselected");

            public override ProfilerModuleViewController CreateDetailsViewController()
            {
                Events.Add("CreateController");
                return ReturnNullController ? null : new TestViewController(ProfilerWindow);
            }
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

            Assert.True(ProfilerModuleTypeValidator.IsValidModuleTypeDefinition(typeof(AttributedNonModule), out var nonModAttr, out var nonModErr));
            Assert.Equal("Not A Module", nonModAttr.DisplayName);
            Assert.Null(nonModErr);

            Assert.False(ProfilerModuleTypeValidator.IsValidModuleTypeDefinition(typeof(DynamicProfilerModule), out var dynAttr, out var dynErr));
            Assert.Null(dynAttr);
            Assert.Null(dynErr);

            Assert.False(ProfilerModuleTypeValidator.IsValidModuleTypeDefinition(null, out _, out var nullErr));
            Assert.Null(nullErr);

            var modNull = new TestProfilerModule(null, ProfilerModuleChartType.Line, null);
            Assert.Null(modNull.ChartCounters);
            Assert.Empty(modNull.ExposedAutoCats);
            Assert.Equal((UnityEngine.Profiling.ProfilerArea)(-1), modNull.area);
            Assert.Equal(ProfilerModule.k_UndefinedOrderIndex, modNull.orderIndex);
            Assert.Throws<InvalidOperationException>(() => modNull.AssertIsValid());
            Assert.Throws<NullReferenceException>(() => modNull.GetMinimumChartHeight());

            // Finding 1: unique category names derived from chartCounters when autoEnabledCategoryNames is null or empty
            var dupCounters = new[]
            {
                new ProfilerCounterDescriptor("A", ProfilerCategory.Scripts),
                new ProfilerCounterDescriptor("B", "CustomCat"),
                new ProfilerCounterDescriptor("C", ProfilerCategory.Scripts),
            };
            var modDerivedNull = new TestProfilerModule(dupCounters, ProfilerModuleChartType.Line, null);
            Assert.Equal(new[] { "Scripts", "CustomCat" }, modDerivedNull.ExposedAutoCats);
            var modDerivedEmpty = new TestProfilerModule(dupCounters, ProfilerModuleChartType.Line, Array.Empty<string>());
            Assert.Equal(new[] { "Scripts", "CustomCat" }, modDerivedEmpty.ExposedAutoCats);

            // Finding 3: active=true with null ProfilerWindow throws NullReferenceException
            Assert.Throws<NullReferenceException>(() => modDerivedNull.active = true);

            var win = ScriptableObject.CreateInstance<ProfilerWindow>();
            try
            {
                var mod = new TestProfilerModule();
                Assert.Throws<InvalidOperationException>(() =>
                    mod.Initialize(new ProfilerModule.InitializationArgs("id.1", "Display", "Icons/A.png", null)));
                Assert.Equal("id.1", mod.Identifier);
                Assert.Equal("Display", mod.DisplayName);
                Assert.Equal("Icons/A.png", mod.ExposedIconPath);

                // Finding 2: empty icon, null/empty/>10 counters fail AssertIsValid
                Assert.Throws<InvalidOperationException>(() =>
                    mod.Initialize(new ProfilerModule.InitializationArgs("id.1", "Display", "", win)));
                Assert.Throws<InvalidOperationException>(() =>
                    modNull.Initialize(new ProfilerModule.InitializationArgs("id.n", "Display", "Icons/A.png", win)));
                var eleven = new ProfilerCounterDescriptor[11];
                for (int i = 0; i < 11; i++) eleven[i] = new ProfilerCounterDescriptor("C" + i, "Scripts");
                var mod11 = new TestProfilerModule(eleven, ProfilerModuleChartType.Line, null);
                Assert.Throws<InvalidOperationException>(() =>
                    mod11.Initialize(new ProfilerModule.InitializationArgs("id.11", "Display", "Icons/A.png", win)));

                EditorPrefs.DeleteKey("ProfilerModule.id.2.Active");
                EditorPrefs.DeleteKey("ProfilerModule.id.2.OrderIndex");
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
                Assert.True(EditorPrefs.GetBool("ProfilerModule.id.2.Active", false));
                mod.orderIndex = 7;
                Assert.Equal(7, EditorPrefs.GetInt("ProfilerModule.id.2.OrderIndex", -1));
                mod.ToggleActive();
                Assert.False(mod.active);
                Assert.False(EditorPrefs.GetBool("ProfilerModule.id.2.Active", true));
                Assert.Throws<NullReferenceException>(() => mod.DeleteAllPreferences());
                Assert.False(EditorPrefs.HasKey("ProfilerModule.id.2.Active"));
                Assert.False(EditorPrefs.HasKey("ProfilerModule.id.2.OrderIndex"));

                // Finding 2 (R2): toggling active after InternalSetAutoEnabledCategoryNames(null) throws NRE and does not save EditorPrefs
                var modNullCats = new TestProfilerModule();
                EditorPrefs.DeleteKey("ProfilerModule.id.nullcats.Active");
                modNullCats.Initialize(new ProfilerModule.InitializationArgs("id.nullcats", "NullCats", "Icons/B.png", win));
                modNullCats.InternalSetAutoEnabledCategoryNames(null);
                Assert.Throws<NullReferenceException>(() => modNullCats.active = true);
                Assert.False(EditorPrefs.HasKey("ProfilerModule.id.nullcats.Active"));

                // Finding 2 (R1) + Finding 1 (R2): Lifecycle module CreateDetailsView / CloseDetailsView / OnSelected / OnDeselected order
                var lc = new LifecycleTestModule();
                lc.Initialize(new ProfilerModule.InitializationArgs("id.lc", "LC", "Icons/Lc.png", win));
                var ve = lc.CreateDetailsView();
                Assert.NotNull(ve);
                Assert.Throws<InvalidOperationException>(() => lc.CreateDetailsView());
                lc.CloseDetailsView();
                lc.CloseDetailsView();
                lc.ReturnNullController = true;
                Assert.Throws<InvalidOperationException>(() => lc.CreateDetailsView());
                Assert.Equal(new[] { "LegacyInit", "OnSelected", "CreateController", "OnSelected", "OnDeselected", "OnDeselected", "OnSelected", "CreateController" }, lc.Events);

                // Finding 4: Dispose(true) detaches view from hierarchy; Dispose(false) short-circuits subsequent Dispose(true)
                var vc = new TestViewController(win);
                Assert.False(vc.Disposed);
                var v1 = vc.View;
                var v2 = vc.View;
                Assert.Same(v1, v2);
                Assert.Equal(1, vc.CreateViewCalls);
                var host = new VisualElement();
                host.Add(v1);
                Assert.Equal(1, host.childCount);
                vc.Dispose();
                Assert.True(vc.Disposed);
                Assert.Equal(0, host.childCount);
                Assert.Null(v1.parent);
                Assert.Equal(1, vc.DisposeCalls);
                Assert.True(vc.LastDisposing);
                Assert.Same(v1, vc.View);
                vc.Dispose();
                Assert.Equal(2, vc.DisposeCalls);

                var vcFalse = new TestViewController(null);
                var vf = vcFalse.View;
                var hostFalse = new VisualElement();
                hostFalse.Add(vf);
                vcFalse.CallBaseDispose(false);
                Assert.True(vcFalse.Disposed);
                Assert.Equal(1, hostFalse.childCount);
                vcFalse.Dispose();
                Assert.Equal(1, hostFalse.childCount);

                // Finding 8: StandardDetailsViewController Dispose(false) does not dispose; null window throws NRE on View & Dispose(true)
                var stdNull = new StandardDetailsViewController(null, dupCounters);
                Assert.Throws<NullReferenceException>(() => _ = stdNull.View);
                Assert.Throws<NullReferenceException>(() => stdNull.Dispose());
                Assert.False(stdNull.Disposed);
                var stdVc = new StandardDetailsViewController(win, dupCounters);
                typeof(ProfilerModuleViewController).GetMethod("Dispose", System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.NonPublic, null, new[] { typeof(bool) }, null)
                    .Invoke(stdVc, new object[] { false });
                Assert.False(stdVc.Disposed);
                stdVc.Dispose();
                Assert.True(stdVc.Disposed);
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
                Assert.Throws<ArgumentOutOfRangeException>(() => win.selectedFrameIndex = -1);
                Assert.Throws<ArgumentOutOfRangeException>(() => win.selectedFrameIndex = 15);
                Assert.Throws<ArgumentOutOfRangeException>(() => wc.SetActiveVisibleFrameIndex(15));
                Assert.Throws<ArgumentOutOfRangeException>(() => win.SetActiveVisibleFrameIndex(-2));
                win.SetActiveVisibleFrameIndex(-1);
                Assert.Equal(-1, win.GetActiveVisibleFrameIndex());
                Assert.Throws<NullReferenceException>(() => win.GetProfilerModuleByType(null));
                Assert.Throws<ArgumentException>(() => win.GetProfilerModuleByType(typeof(ProfilerModule)));
                Assert.Throws<ArgumentException>(() => wc.GetProfilerModuleByType<TestProfilerModule>());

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

            // Validation order: sampleName/sampleMarkerId, then threadName, then no-frame-data Exception (even for trailing '/')
            var internalCtrl = new InternalSelectionController();
            Assert.Throws<ArgumentException>(() => internalCtrl.SetSelection(-1, "", "Main Thread", ""));
            Assert.Throws<ArgumentException>(() => internalCtrl.SetSelection(-1, "", "", "Sample"));
            Assert.Throws<ArgumentException>(() => internalCtrl.SetSelection(0, "", "Main Thread", FrameDataView.invalidMarkerId));
            Assert.Throws<ArgumentException>(() => internalCtrl.SetSelection(""));
            var ex1 = Assert.Throws<Exception>(() => internalCtrl.SetSelection("Root/Child/Leaf"));
            Assert.Contains("No frame data", ex1.Message);
            var ex2 = Assert.Throws<Exception>(() => internalCtrl.SetSelection("Root/Leaf", frameIndex: -2));
            Assert.Contains("No frame data", ex2.Message);
            var ex3 = Assert.Throws<Exception>(() => internalCtrl.SetSelection("Root/", frameIndex: 0));
            Assert.Contains("No frame data", ex3.Message);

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
                "Unity.Profiling.Editor.ProfilerModule.active",
                "Unity.Profiling.Editor.ProfilerModule.IsValidDisplayName",
                "Unity.Profiling.Editor.ProfilerModuleTypeValidator.IsValidModuleTypeDefinition",
                "Unity.Profiling.Editor.ProfilerModuleViewController.ctor",
                "Unity.Profiling.Editor.ProfilerModuleViewController.Dispose",
                "UnityEditor.ProfilerWindow.ctor",
                "UnityEditor.ProfilerWindow.selectedFrameIndex",
                "UnityEditor.ProfilerWindow.GetActiveVisibleFrameIndex",
                "UnityEditor.ProfilerWindow.SetActiveVisibleFrameIndex",
                "UnityEditor.Profiling.ProfilerEditorUtility.SetSelection",
                "Unity.Profiling.Memory.MemorySnapshotMetadata.Description",
                "Unity.Profiling.Memory.MemorySnapshotMetadata.Data",
                "Unity.Profiling.Memory.MemoryProfiler.WriteIntToByteArray",
                "Unity.Profiling.Memory.MemoryProfiler.WriteStringToByteArray",
                "Unity.Profiling.Memory.MemoryProfiler.TakeSnapshot",
            };
            var before = new int[members.Length];
            for (int i = 0; i < members.Length; i++)
                before[i] = StubHits(members[i]);

            var m = new TestProfilerModule();
            _ = m.active;
            Assert.False(ProfilerModule.IsValidDisplayName("Valid"));
            Assert.False(ProfilerModuleTypeValidator.IsValidModuleTypeDefinition(typeof(TestProfilerModule), out _, out _));
            var vc = new TestViewController(null);
            vc.Dispose();
            var win = new ProfilerWindow();
            _ = win.selectedFrameIndex;
            _ = win.GetActiveVisibleFrameIndex();
            win.SetActiveVisibleFrameIndex(0);
            Assert.False(ProfilerEditorUtility.SetSelection(null, "Sample"));
            var meta = new MemorySnapshotMetadata();
            _ = meta.Description;
            _ = meta.Data;
            Assert.Equal(0, MemoryProfiler.WriteIntToByteArray(new byte[4], 0, 1));
            Assert.Equal(0, MemoryProfiler.WriteStringToByteArray(new byte[4], 0, "A"));
            MemoryProfiler.TakeSnapshot("", null);

            for (int i = 0; i < members.Length; i++)
                Assert.True(StubHits(members[i]) > before[i], $"Expected stub hit for {members[i]}");
        }
    }
}
