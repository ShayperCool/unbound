using System;
using System.Collections.Generic;
using System.Reflection;
using UnityEditor;
using UnityEngine;
using Xunit;
using Object = UnityEngine.Object;

namespace UnityEngine.Tests
{
    public class EditorTrackerDefaultsTests
    {
        sealed class CapturingLogHandler : ILogHandler
        {
            public readonly List<(LogType Type, string Message)> Logs = new();
            public void LogFormat(LogType logType, Object context, string format, params object[] args) =>
                Logs.Add((logType, string.Format(format, args)));
            public void LogException(Exception exception, Object context) =>
                Logs.Add((LogType.Exception, exception.ToString()));
        }

        sealed class CustomPropertyEditorProbe : PropertyEditor
        {
            public void SetInspectorModeField(InspectorMode mode) => m_InspectorMode = mode;
            public void InvokeCreateTracker() => CreateTracker();
        }

        sealed class CustomInspectorWindowProbe : InspectorWindow
        {
            public void SetInspectorModeField(InspectorMode mode) => m_InspectorMode = mode;
            public void InvokeCreateTracker() => CreateTracker();
        }

        [Fact]
        public void ActiveEditorTrackerAndInspectorTrackerDefaultsMatchUnity()
        {
            using var pin = TestRelease.Pin(TestRelease.Measured);
            var prevHandler = Debug.unityLogger.logHandler;
            var capture = new CapturingLogHandler();
            Debug.unityLogger.logHandler = capture;
            var prevSelection = Selection.objects;
            ActiveEditorTracker.ClearDomainState();
            InspectorWindow.ClearDomainState();

            ActiveEditorTracker fresh = null;
            ActiveEditorTracker prePlay = null;
            PropertyEditor propEditor = null;
            InspectorWindow iw1 = null;
            InspectorWindow iw2 = null;
            InspectorWindow iw3 = null;
            CustomInspectorWindowProbe divergedIw = null;
            PreviewWindow preview = null;
            GameObject selTarget = null;
            PropertyEditor focused = null;
            try
            {
                // Lazy s_SharedPendingPlayModeDirty makes first sharedTracker read dirty (identical to materialized path).
                ActiveEditorTracker.MarkAllDirtyForPlayMode();
                var shared = ActiveEditorTracker.sharedTracker;
                Assert.True(shared.isDirty);
                shared.ClearDirty();
                Assert.False(shared.isDirty);

                fresh = new ActiveEditorTracker();
                prePlay = new ActiveEditorTracker();
                var fallback = ActiveEditorTracker.fallbackTracker;
                Assert.NotNull(fallback);
                Assert.False(fallback.Equals(shared));

                // Fresh tracker defaults and dirty transitions (tests/projects/editorwindowgui tracker/*).
                Assert.False(fresh.isDirty);
                Assert.Equal(InspectorMode.Normal, fresh.inspectorMode);
                Assert.Equal(DataMode.Disabled, fresh.dataMode);
                Assert.False(fresh.hasUnsavedChanges);
                Assert.False(fresh.hasComponentsWhichCannotBeMultiEdited);
                Assert.Empty(fresh.activeEditors);
                Assert.False(fresh.Equals(shared));
                Assert.True(shared.Equals(ActiveEditorTracker.sharedTracker));
                Assert.Equal(shared.GetHashCode(), ActiveEditorTracker.sharedTracker.GetHashCode());

                // Setting inspectorMode to same value leaves isDirty false; changing it marks dirty.
                fresh.inspectorMode = InspectorMode.Normal;
                Assert.False(fresh.isDirty);
                fresh.inspectorMode = InspectorMode.Debug;
                Assert.True(fresh.isDirty);
                Assert.Equal(InspectorMode.Debug, fresh.inspectorMode);

                // ClearDirty clears isDirty; RebuildIfNecessary preserves isDirty; ForceRebuild marks dirty.
                fresh.ClearDirty();
                Assert.False(fresh.isDirty);
                fresh.RebuildIfNecessary();
                Assert.False(fresh.isDirty);
                fresh.ForceRebuild();
                Assert.True(fresh.isDirty);
                fresh.RebuildIfNecessary();
                Assert.True(fresh.isDirty);

                // Changing dataMode does not set isDirty.
                fresh.ClearDirty();
                fresh.dataMode = DataMode.Runtime;
                Assert.Equal(DataMode.Runtime, fresh.dataMode);
                Assert.False(fresh.isDirty);

                // Play-mode entry marks existing regular trackers (shared + prePlay) dirty,
                // while fallbackTracker stays clean (measured in Unity 6000.0.71f1).
                Assert.False(shared.isDirty);
                Assert.False(prePlay.isDirty);
                Assert.False(fallback.isDirty);
                ActiveEditorTracker.MarkAllDirtyForPlayMode();
                Assert.True(shared.isDirty);
                Assert.True(prePlay.isDirty);
                Assert.False(fallback.isDirty);

                // Destroy on non-shared tracker resets readable state while keeping the wrapper usable and
                // preserving distinct instance identity (measured in Unity 6000.0.71f1 tracker/transitions);
                // Destroy on sharedTracker and fallbackTracker emits Stubs.Ignored and preserves both singletons.
                fresh.inspectorMode = InspectorMode.Debug;
                fresh.dataMode = DataMode.Runtime;
                fresh.ForceRebuild();
                Assert.True(fresh.isDirty);
                fresh.Destroy();
                Assert.False(fresh.isDirty);
                Assert.Equal(InspectorMode.Normal, fresh.inspectorMode);
                Assert.Equal(DataMode.Disabled, fresh.dataMode);
                Assert.True(fresh.Equals(fresh));
                var otherDestroyed = new ActiveEditorTracker();
                otherDestroyed.Destroy();
                Assert.False(fresh.Equals(otherDestroyed));
                Assert.NotEqual(fresh.GetHashCode(), otherDestroyed.GetHashCode());
                fresh.ForceRebuild();
                fresh.inspectorMode = InspectorMode.Debug;
                fresh.dataMode = DataMode.Runtime;
                Assert.True(fresh.isDirty);
                Assert.Equal(InspectorMode.Debug, fresh.inspectorMode);
                Assert.Equal(DataMode.Runtime, fresh.dataMode);

                Unbound.Runtime.Stubs.Forget("UnityEditor.ActiveEditorTracker.Destroy");
                shared.Destroy();
                Assert.True(shared.isDirty);
                Assert.True(shared.Equals(ActiveEditorTracker.sharedTracker));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.ActiveEditorTracker.Destroy", StringComparison.Ordinal));

                Unbound.Runtime.Stubs.Forget("UnityEditor.ActiveEditorTracker.Destroy");
                fallback.inspectorMode = InspectorMode.Debug;
                fallback.Destroy();
                Assert.Equal(InspectorMode.Debug, fallback.inspectorMode);
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.ActiveEditorTracker.Destroy", StringComparison.Ordinal));
                fallback.inspectorMode = InspectorMode.Normal;
                fallback.ClearDirty();

                // PropertyEditor creates its own clean tracker (distinct from sharedTracker), caches it,
                // and destroys it in OnDestroy; GetInspectedObject still emits Stubs.NotImplemented.
                propEditor = ScriptableObject.CreateInstance<PropertyEditor>();
                var peTracker = propEditor.tracker;
                Assert.NotNull(peTracker);
                Assert.Same(peTracker, propEditor.tracker);
                Assert.False(peTracker.Equals(shared));
                Assert.False(peTracker.isDirty);
                Assert.Equal(InspectorMode.Normal, peTracker.inspectorMode);
                Unbound.Runtime.Stubs.Forget("UnityEditor.PropertyEditor.GetInspectedObject");
                Assert.Null(propEditor.GetInspectedObject());
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.PropertyEditor.GetInspectedObject", StringComparison.Ordinal));
                peTracker.inspectorMode = InspectorMode.Debug;
                Assert.True(peTracker.isDirty);
                Object.DestroyImmediate(propEditor);
                propEditor = null;
                Assert.False(peTracker.isDirty);
                Assert.Equal(InspectorMode.Normal, peTracker.inspectorMode);

                // First InspectorWindow claims sharedTracker in OnEnable (retaining Play-mode isDirty == true).
                iw1 = ScriptableObject.CreateInstance<InspectorWindow>();
                Assert.Contains(iw1, InspectorWindow.GetInspectors());
                Assert.Contains(iw1, InspectorWindow.GetAllInspectorWindows());
                Assert.True(iw1.tracker.Equals(shared));
                Assert.True(iw1.tracker.isDirty);

                // Second concurrent InspectorWindow gets a distinct clean tracker because sharedTracker is in use.
                iw2 = ScriptableObject.CreateInstance<InspectorWindow>();
                Assert.False(iw2.tracker.Equals(shared));
                Assert.False(iw2.tracker.isDirty);

                // Destroying both releases sharedTracker (without destroying it) and removes them from m_AllInspectors.
                Object.DestroyImmediate(iw1);
                iw1 = null;
                Object.DestroyImmediate(iw2);
                iw2 = null;
                Assert.Empty(InspectorWindow.GetInspectors());

                // A subsequent InspectorWindow reclaims sharedTracker and sees its live dirty state.
                iw3 = ScriptableObject.CreateInstance<InspectorWindow>();
                Assert.True(iw3.tracker.Equals(shared));
                Assert.True(iw3.tracker.isDirty);

                // Diverged m_InspectorMode & DataMode controls on InspectorWindow.CreateTracker / OnEnable.
                divergedIw = ScriptableObject.CreateInstance<CustomInspectorWindowProbe>();
                divergedIw.SetInspectorModeField(InspectorMode.Debug);
                divergedIw.InvokeCreateTracker();
                Assert.Equal(InspectorMode.Debug, divergedIw.tracker.inspectorMode);
                var dmc = divergedIw.GetDataModeController_Internal();
                dmc.UpdateSupportedDataModes(new[] { DataMode.Authoring, DataMode.Runtime }, DataMode.Authoring);
                Assert.True(dmc.TryChangeDataMode(DataMode.Runtime));
                typeof(InspectorWindow).GetMethod("OnEnable", BindingFlags.Instance | BindingFlags.NonPublic)!.Invoke(divergedIw, null);
                Assert.Equal(DataMode.Runtime, divergedIw.tracker.dataMode);

                // Destroying PreviewWindow (subclass with stub OnDisable) does not leave destroyed refs in GetInspectors().
                preview = ScriptableObject.CreateInstance<PreviewWindow>();
                Object.DestroyImmediate(preview);
                preview = null;
                Assert.DoesNotContain(InspectorWindow.GetInspectors(), w => w == null);

                // RebuildIfNecessary emits loud Ignored notice on focused tracker and on dirty tracker with active Selection.
                selTarget = new GameObject("TrackerRebuildSelectionTarget");
                Selection.activeObject = selTarget;
                Unbound.Runtime.Stubs.Forget("UnityEditor.ActiveEditorTracker.RebuildIfNecessary");
                shared.ForceRebuild();
                shared.RebuildIfNecessary();
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.ActiveEditorTracker.RebuildIfNecessary", StringComparison.Ordinal)
                    && e.Message.Contains("selected objects", StringComparison.Ordinal));

                Selection.objects = Array.Empty<Object>();
                Unbound.Runtime.Stubs.Forget("UnityEditor.ActiveEditorTracker.RebuildIfNecessary");
                focused = PropertyEditor.OpenPropertyEditor(selTarget, showWindow: false);
                Assert.NotNull(focused);
                var focusedTracker = focused.tracker;
                focusedTracker.RebuildIfNecessary();
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.ActiveEditorTracker.RebuildIfNecessary", StringComparison.Ordinal)
                    && e.Message.Contains("focused inspector", StringComparison.Ordinal));

                // Destroying a focused tracker clears lock/targets so ForceRebuild no longer emits focused Ignored notice.
                Assert.True(focusedTracker.isLocked);
                Assert.True(focusedTracker.IsLockedNoStub);
                focusedTracker.Destroy();
                Assert.False(focusedTracker.IsLockedNoStub);
                int logsBefore = capture.Logs.Count;
                Unbound.Runtime.Stubs.Forget("UnityEditor.ActiveEditorTracker.ForceRebuild");
                focusedTracker.ForceRebuild();
                Assert.True(focusedTracker.isDirty);
                Assert.Equal(logsBefore, capture.Logs.Count);

                // ClearDomainState resets both InspectorWindow.m_AllInspectors and ActiveEditorTracker statics.
                InspectorWindow.ClearDomainState();
                ActiveEditorTracker.ClearDomainState();
                Assert.Empty(InspectorWindow.GetInspectors());
                Assert.NotSame(shared, ActiveEditorTracker.sharedTracker);
                Assert.False(ActiveEditorTracker.sharedTracker.isDirty);
            }
            finally
            {
                Selection.objects = prevSelection;
                if (focused != null) Object.DestroyImmediate(focused);
                if (selTarget != null) Object.DestroyImmediate(selTarget);
                if (preview != null) Object.DestroyImmediate(preview);
                if (divergedIw != null) Object.DestroyImmediate(divergedIw);
                if (propEditor != null) Object.DestroyImmediate(propEditor);
                if (iw1 != null) Object.DestroyImmediate(iw1);
                if (iw2 != null) Object.DestroyImmediate(iw2);
                if (iw3 != null) Object.DestroyImmediate(iw3);
                prePlay?.Destroy();
                fresh?.Destroy();
                ActiveEditorTracker.ClearDomainState();
                InspectorWindow.ClearDomainState();
                Debug.unityLogger.logHandler = prevHandler;
            }
        }

        [Fact]
        public void UnmeasuredReleaseEmitsStubNoticesForTrackerMembers()
        {
            using var pin = TestRelease.Pin(TestRelease.Unmeasured);
            var prevHandler = Debug.unityLogger.logHandler;
            var capture = new CapturingLogHandler();
            Debug.unityLogger.logHandler = capture;
            string[] expectedNotices =
            {
                "UnityEditor.ActiveEditorTracker.isDirty",
                "UnityEditor.ActiveEditorTracker.hasUnsavedChanges",
                "UnityEditor.ActiveEditorTracker.hasComponentsWhichCannotBeMultiEdited",
                "UnityEditor.ActiveEditorTracker.inspectorMode",
                "UnityEditor.ActiveEditorTracker.dataMode",
                "UnityEditor.ActiveEditorTracker.ClearDirty",
                "UnityEditor.ActiveEditorTracker.RebuildIfNecessary",
                "UnityEditor.ActiveEditorTracker.Destroy",
                "UnityEditor.ActiveEditorTracker.Equals",
                "UnityEditor.ActiveEditorTracker.GetHashCode",
                "UnityEditor.PropertyEditor.tracker",
                "UnityEditor.PropertyEditor.CreateTracker",
                "UnityEditor.PropertyEditor.OnDestroy",
                "UnityEditor.InspectorWindow.Awake",
                "UnityEditor.InspectorWindow.OnEnable",
                "UnityEditor.InspectorWindow.OnDisable",
                "UnityEditor.InspectorWindow.OnDestroy",
                "UnityEditor.InspectorWindow.CreateTracker",
                "UnityEditor.InspectorWindow.GetInspectors",
                "UnityEditor.InspectorWindow.GetAllInspectorWindows",
                "UnityEditor.InspectorWindow.AddInspectorWindow",
                "UnityEditor.InspectorWindow.RemoveInspectorWindow",
            };
            foreach (var key in expectedNotices)
                Unbound.Runtime.Stubs.Forget(key);

            CustomPropertyEditorProbe propEditor = null;
            CustomInspectorWindowProbe inspector = null;
            try
            {
                var tracker = new ActiveEditorTracker();
                Assert.False(tracker.isDirty);
                Assert.False(tracker.hasUnsavedChanges);
                Assert.False(tracker.hasComponentsWhichCannotBeMultiEdited);
                Assert.Equal(InspectorMode.Normal, tracker.inspectorMode);
                tracker.inspectorMode = InspectorMode.Debug;
                Assert.Equal(DataMode.Disabled, tracker.dataMode);
                tracker.dataMode = DataMode.Runtime;
                tracker.ClearDirty();
                tracker.RebuildIfNecessary();
                tracker.ForceRebuild();
                Assert.False(tracker.isDirty);
                Assert.False(tracker.Equals(tracker));
                Assert.Equal(0, tracker.GetHashCode());
                tracker.Destroy();

                propEditor = ScriptableObject.CreateInstance<CustomPropertyEditorProbe>();
                Assert.Null(propEditor.tracker);
                propEditor.InvokeCreateTracker();
                Object.DestroyImmediate(propEditor);
                propEditor = null;

                inspector = ScriptableObject.CreateInstance<CustomInspectorWindowProbe>();
                Assert.Null(inspector.tracker);
                inspector.InvokeCreateTracker();
                Assert.Empty(InspectorWindow.GetInspectors());
                Assert.Empty(InspectorWindow.GetAllInspectorWindows());
                Assert.False(InspectorWindow.AddInspectorWindow(inspector));
                InspectorWindow.RemoveInspectorWindow(inspector);
                Object.DestroyImmediate(inspector);
                inspector = null;

                foreach (var key in expectedNotices)
                    Assert.Contains(capture.Logs, e => e.Message.Contains(key, StringComparison.Ordinal));
            }
            finally
            {
                if (propEditor != null) Object.DestroyImmediate(propEditor);
                if (inspector != null) Object.DestroyImmediate(inspector);
                Debug.unityLogger.logHandler = prevHandler;
            }
        }
    }
}
