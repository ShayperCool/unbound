using System;
using System.Collections.Generic;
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

        [Fact]
        public void ActiveEditorTrackerAndInspectorTrackerDefaultsMatchUnity()
        {
            using var pin = TestRelease.Pin(TestRelease.Measured);
            var shared = ActiveEditorTracker.sharedTracker;
            shared.ClearDirty();

            var fresh = new ActiveEditorTracker();
            var prePlay = new ActiveEditorTracker();
            PropertyEditor propEditor = null;
            InspectorWindow iw1 = null;
            InspectorWindow iw2 = null;
            InspectorWindow iw3 = null;
            try
            {
                // Fresh tracker defaults and dirty transitions (measured in Unity 6000.0.71f1).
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

                // ClearDirty clears isDirty; RebuildIfNecessary does not re-dirty; ForceRebuild marks dirty.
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

                // Play-mode entry marks all existing trackers (shared + prePlay) dirty, while new trackers created after start clean.
                Assert.False(shared.isDirty);
                Assert.False(prePlay.isDirty);
                ActiveEditorTracker.MarkAllDirtyForPlayMode();
                Assert.True(shared.isDirty);
                Assert.True(prePlay.isDirty);

                // PropertyEditor creates its own clean tracker (distinct from sharedTracker) and caches it.
                propEditor = ScriptableObject.CreateInstance<PropertyEditor>();
                var peTracker = propEditor.tracker;
                Assert.NotNull(peTracker);
                Assert.Same(peTracker, propEditor.tracker);
                Assert.False(peTracker.Equals(shared));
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

                shared.ClearDirty();
                Assert.False(iw3.tracker.isDirty);
            }
            finally
            {
                shared.ClearDirty();
                fresh.Destroy();
                prePlay.Destroy();
                if (propEditor != null) Object.DestroyImmediate(propEditor);
                if (iw1 != null) Object.DestroyImmediate(iw1);
                if (iw2 != null) Object.DestroyImmediate(iw2);
                if (iw3 != null) Object.DestroyImmediate(iw3);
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
                "UnityEditor.InspectorWindow.Awake",
                "UnityEditor.InspectorWindow.OnEnable",
                "UnityEditor.InspectorWindow.OnDisable",
                "UnityEditor.InspectorWindow.OnDestroy",
                "UnityEditor.InspectorWindow.GetInspectors",
                "UnityEditor.InspectorWindow.GetAllInspectorWindows",
                "UnityEditor.InspectorWindow.AddInspectorWindow",
                "UnityEditor.InspectorWindow.RemoveInspectorWindow",
            };
            foreach (var key in expectedNotices)
                Unbound.Runtime.Stubs.Forget(key);

            PropertyEditor propEditor = null;
            InspectorWindow inspector = null;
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
                Assert.False(tracker.Equals(tracker));
                Assert.Equal(0, tracker.GetHashCode());
                tracker.Destroy();

                propEditor = ScriptableObject.CreateInstance<PropertyEditor>();
                Assert.Null(propEditor.tracker);

                inspector = ScriptableObject.CreateInstance<InspectorWindow>();
                Assert.Null(inspector.tracker);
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
