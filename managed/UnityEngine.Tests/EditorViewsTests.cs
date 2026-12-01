using System;
using System.Collections.Generic;
using UnityEditor;
using UnityEngine;
using Xunit;

namespace UnityEngine.Tests
{
    public class EditorViewsTests
    {
        sealed class CapturingLogHandler : ILogHandler
        {
            public readonly List<(LogType Type, string Message)> Logs = new();
            public void LogFormat(LogType logType, Object context, string format, params object[] args) =>
                Logs.Add((logType, string.Format(format, args)));
            public void LogException(Exception exception, Object context) =>
                Logs.Add((LogType.Exception, exception.ToString()));
        }

        sealed class TrackingView : View
        {
            public int MinMaxChangedCalls;
            protected override void ChildrenMinMaxChanged() => MinMaxChangedCalls++;
        }

        [Fact]
        public void ViewCreationDefaultsAndHierarchyOperationsMatchUnity()
        {
            using var pin = TestRelease.Pin(TestRelease.Measured);
            var root = ScriptableObject.CreateInstance<TrackingView>();
            var childA = ScriptableObject.CreateInstance<View>();
            var childB = ScriptableObject.CreateInstance<View>();
            var grandChild = ScriptableObject.CreateInstance<View>();
            try
            {
                Assert.Equal(HideFlags.DontSave, root.hideFlags);
                Assert.Equal(new Rect(0f, 0f, 100f, 100f), root.position);
                Assert.Equal(Vector2.zero, root.minSize);
                Assert.Equal(Vector2.zero, root.maxSize);
                Assert.Empty(root.children);
                Assert.Equal(new View[] { root }, root.allChildren);

                root.AddChild(childA);
                root.AddChild(childB);
                childA.AddChild(grandChild);

                Assert.Same(root, childA.parent);
                Assert.Same(childA, grandChild.parent);
                Assert.Equal(0, root.IndexOfChild(childA));
                Assert.Equal(1, root.IndexOfChild(childB));
                Assert.Equal(-1, root.IndexOfChild(grandChild));
                Assert.Equal(new View[] { grandChild, childA, childB, root }, root.allChildren);

                int beforeCalls = root.MinMaxChangedCalls;
                childA.SetMinMaxSizes(new Vector2(40f, 20f), new Vector2(800f, 600f));
                Assert.Equal(beforeCalls + 1, root.MinMaxChangedCalls);
                Assert.Equal(new Vector2(40f, 20f), childA.minSize);
                Assert.Equal(new Vector2(800f, 600f), childA.maxSize);

                // Reparenting detaches from old parent and updates order.
                root.AddChild(grandChild, 0);
                Assert.Same(root, grandChild.parent);
                Assert.Empty(childA.children);
                Assert.Equal(new View[] { grandChild, childA, childB, root }, root.allChildren);

                // Invalid position is rejected.
                Assert.Throws<ArgumentException>(() => root.position = new Rect(float.NaN, 0f, 10f, 10f));
                Assert.Throws<ArgumentException>(() => root.position = new Rect(0f, 0f, float.PositiveInfinity, 10f));

                root.RemoveChild(childB);
                Assert.Null(childB.parent);
                Assert.Equal(new View[] { grandChild, childA, root }, root.allChildren);
            }
            finally
            {
                Object.DestroyImmediate(childB);
                Object.DestroyImmediate(root); // cascades to remaining children
            }
            Assert.True(childA == null);
            Assert.True(grandChild == null);
        }

        [Fact]
        public void GUIViewMainViewAndToolbarCreationDefaultsMatchUnity()
        {
            using var pin = TestRelease.Pin(TestRelease.Measured);
            MainView.Open();
            var existingToolbar = Toolbar.get;

            var guiView = ScriptableObject.CreateInstance<GUIView>();
            var mainView = ScriptableObject.CreateInstance<MainView>();
            var toolbar = ScriptableObject.CreateInstance<Toolbar>();
            try
            {
                Assert.Equal(HideFlags.DontSave, guiView.hideFlags);
                Assert.Equal(1, guiView.antiAliasing);
#pragma warning disable CS0618
                Assert.Equal(1, guiView.antiAlias);
                Assert.Throws<NotSupportedException>(() => guiView.antiAlias = 4);
#pragma warning restore CS0618
                Assert.True(guiView.resetPanelRenderingOnAssetChange);
                Assert.False(guiView.autoRepaintOnSceneChange);
                Assert.Equal(0, guiView.depthBufferBits);
                Assert.False(guiView.eventInterests.wantsLessLayoutEvents);
                Assert.Equal(new View[] { guiView }, guiView.allChildren);

                guiView.wantsMouseMove = true;
                Assert.True(guiView.eventInterests.wantsMouseMove);
                guiView.wantsMouseEnterLeaveWindow = true;
                Assert.True(guiView.eventInterests.wantsMouseEnterLeaveWindow);

                Assert.Equal(HideFlags.DontSave, mainView.hideFlags);
                Assert.True(mainView.useTopView);
                Assert.True(mainView.useBottomView);
                Assert.Equal(36f, mainView.topViewHeight);
                Assert.Equal(20f, mainView.bottomViewHeight);
                Assert.Equal(new Vector2(875f, 300f), mainView.minSize);
                Assert.Equal(new Vector2(10000f, 10000f), mainView.maxSize);
                Assert.Equal(new View[] { mainView }, mainView.allChildren);

                Assert.Equal(HideFlags.DontSave, toolbar.hideFlags);
                Assert.Equal(1, toolbar.antiAliasing);
                Assert.True(toolbar.resetPanelRenderingOnAssetChange);
                Assert.True(toolbar.eventInterests.wantsLessLayoutEvents);
                Assert.False(toolbar.eventInterests.wantsMouseMove);
                Assert.False(toolbar.eventInterests.wantsMouseEnterLeaveWindow);
                Assert.Equal(36f, toolbar.CalcHeight());
                Assert.Equal(new View[] { toolbar }, toolbar.allChildren);
                Assert.Same(existingToolbar, Toolbar.get);
            }
            finally
            {
                Object.DestroyImmediate(guiView);
                Object.DestroyImmediate(mainView);
                Object.DestroyImmediate(toolbar);
            }
        }

        [Fact]
        public void EventInterestsFiltersMouseAndLayoutEvents()
        {
            var interests = new EventInterests();
            Assert.False(interests.WantsEvent(EventType.MouseMove));
            Assert.False(interests.WantsEvent(EventType.MouseEnterWindow));
            Assert.False(interests.WantsEvent(EventType.MouseLeaveWindow));
            Assert.True(interests.WantsEvent(EventType.Repaint));
            Assert.True(interests.WantsLayoutPass(EventType.MouseDown));

            interests.wantsLessLayoutEvents = true;
            Assert.True(interests.WantsLayoutPass(EventType.Repaint));
            Assert.True(interests.WantsLayoutPass(EventType.ExecuteCommand));
            Assert.False(interests.WantsLayoutPass(EventType.MouseDown));
            Assert.False(interests.WantsLayoutPass(EventType.MouseEnterWindow));

            interests.wantsMouseMove = true;
            interests.wantsMouseEnterLeaveWindow = true;
            Assert.True(interests.WantsEvent(EventType.MouseMove));
            Assert.True(interests.WantsEvent(EventType.MouseEnterWindow));
            Assert.True(interests.WantsLayoutPass(EventType.MouseDown));
            Assert.True(interests.WantsLayoutPass(EventType.MouseLeaveWindow));

            bool prevTextField = GUIUtility.textFieldInput;
            try
            {
                GUIUtility.textFieldInput = false;
                Assert.False(interests.WantsLayoutPass(EventType.KeyDown));
                GUIUtility.textFieldInput = true;
                Assert.True(interests.WantsLayoutPass(EventType.KeyDown));
            }
            finally
            {
                GUIUtility.textFieldInput = prevTextField;
            }
        }

        [Fact]
        public void UnmeasuredReleasePreservesBaseDefaultsAndEmitsStubNotices()
        {
            using var pin = TestRelease.Pin(TestRelease.Unmeasured);
            Unbound.Runtime.Stubs.Forget("UnityEditor.GUIView.OnEnable");
            Unbound.Runtime.Stubs.Forget("UnityEditor.GUIView.antiAliasing");
            Unbound.Runtime.Stubs.Forget("UnityEditor.MainView.OnEnable");
            Unbound.Runtime.Stubs.Forget("UnityEditor.Toolbar.OnEnable");
            var prevHandler = Debug.unityLogger.logHandler;
            var capture = new CapturingLogHandler();
            Debug.unityLogger.logHandler = capture;
            var guiView = ScriptableObject.CreateInstance<GUIView>();
            var mainView = ScriptableObject.CreateInstance<MainView>();
            var toolbar = ScriptableObject.CreateInstance<Toolbar>();
            try
            {
                Assert.Equal(HideFlags.None, guiView.hideFlags);
                Assert.Equal(0, guiView.antiAliasing);
                Assert.False(guiView.resetPanelRenderingOnAssetChange);
                Assert.Equal(HideFlags.None, mainView.hideFlags);
                Assert.False(mainView.useTopView);
                Assert.Equal(0f, mainView.topViewHeight);
                Assert.Equal(Vector2.zero, mainView.minSize);
                Assert.False(toolbar.eventInterests.wantsLessLayoutEvents);

                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.GUIView.OnEnable", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.GUIView.antiAliasing", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.MainView.OnEnable", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.Toolbar.OnEnable", StringComparison.Ordinal));
            }
            finally
            {
                Debug.unityLogger.logHandler = prevHandler;
                Object.DestroyImmediate(toolbar);
                Object.DestroyImmediate(mainView);
                Object.DestroyImmediate(guiView);
            }
        }
    }
}
