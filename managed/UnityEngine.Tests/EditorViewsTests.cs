using System;
using System.Collections.Generic;
using System.Reflection;
using UnityEditor;
using UnityEngine;
using UnityEngine.UIElements;
using Xunit;
using Object = UnityEngine.Object;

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
            public bool InvokeOnFocus() => OnFocus();
            protected override void ChildrenMinMaxChanged() => MinMaxChangedCalls++;
        }

        [Fact]
        public void ViewCreationDefaultsHierarchySerializationAndErrorsMatchUnity()
        {
            using var pin = TestRelease.Pin(TestRelease.Measured);
            var prevHandler = Debug.unityLogger.logHandler;
            var capture = new CapturingLogHandler();
            Debug.unityLogger.logHandler = capture;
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
                Assert.True(root.InvokeOnFocus());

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
                childA.position = new Rect(12f, 34f, 200f, 150f);
                Assert.Equal(beforeCalls + 1, root.MinMaxChangedCalls);
                Assert.Equal(new Vector2(40f, 20f), childA.minSize);
                Assert.Equal(new Vector2(800f, 600f), childA.maxSize);

                // Serialization and cloning omit [NonSerialized] m_Parent and preserve [SerializeField] m_Position/min/max/children.
                var json = EditorJsonUtility.ToJson(childA);
                Assert.DoesNotContain("m_Parent", json, StringComparison.Ordinal);
                Assert.Contains("m_Position", json, StringComparison.Ordinal);
                Assert.Contains("m_MinSize", json, StringComparison.Ordinal);
                var clonedChild = Object.Instantiate(childA);
                try
                {
                    Assert.Null(clonedChild.parent);
                    Assert.Equal(new Rect(12f, 34f, 200f, 150f), clonedChild.position);
                    Assert.Equal(new Vector2(40f, 20f), clonedChild.minSize);
                    Assert.Equal(new Vector2(800f, 600f), clonedChild.maxSize);
                    Assert.Single(clonedChild.children);
                }
                finally
                {
                    // Clear clonedChild's m_Children before destroying so shared grandChild stays attached to childA.
                    typeof(View).GetField("m_Children", BindingFlags.Instance | BindingFlags.NonPublic).SetValue(clonedChild, Array.Empty<View>());
                    Object.DestroyImmediate(clonedChild);
                }

                // Removing a view that is not a direct child logs Unity's error.
                root.RemoveChild(grandChild);
                Assert.Contains(capture.Logs, e => e.Type == LogType.Error && e.Message.Contains("Unable to remove child - it's not IN the view", StringComparison.Ordinal));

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
                Debug.unityLogger.logHandler = prevHandler;
                Object.DestroyImmediate(childB);
                Object.DestroyImmediate(root); // cascades to remaining children
            }
            Assert.True(childA == null);
            Assert.True(grandChild == null);
        }

        [Fact]
        public void GUIViewMainViewAndToolbarDefaultsLayoutAndLifecycleMatchUnity()
        {
            using var pin = TestRelease.Pin(TestRelease.Measured);
            var prevHandler = Debug.unityLogger.logHandler;
            var capture = new CapturingLogHandler();
            Debug.unityLogger.logHandler = capture;
            Unbound.Runtime.Stubs.Forget("UnityEditor.GUIView.SetPosition.backend");
            Unbound.Runtime.Stubs.Forget("UnityEditor.GUIView.OnDestroy.close");
            Unbound.Runtime.Stubs.Forget("UnityEditor.MainView.OnDestroy.wantsToQuit");

            var mainField = typeof(MainView).GetField("s_Main", BindingFlags.Static | BindingFlags.NonPublic);
            var prevMain = (MainView)mainField.GetValue(null);
            var existingToolbar = Toolbar.get;
            mainField.SetValue(null, null);
            MainView.Open();
            var openedMain = (MainView)mainField.GetValue(null);
            var openedToolbar = Toolbar.get;
            Assert.NotNull(openedToolbar);
            Assert.Equal(new Vector2(875f, 300f), openedToolbar.parent.minSize);
            Assert.Equal(new Vector2(10000f, 10000f), openedToolbar.parent.maxSize);
            Assert.True(openedToolbar.eventInterests.wantsLessLayoutEvents);

            var guiView = ScriptableObject.CreateInstance<GUIView>();
            var mainView = ScriptableObject.CreateInstance<MainView>();
            var toolbar = ScriptableObject.CreateInstance<Toolbar>();
            var dockView = ScriptableObject.CreateInstance<View>();
            var statusView = ScriptableObject.CreateInstance<View>();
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

                // GUIView.SetPosition updates position and emits loud backend/positionChanged notice when windowPosition changes.
                guiView.position = new Rect(0f, 0f, 300f, 200f);
                Assert.Equal(new Rect(0f, 0f, 300f, 200f), guiView.position);
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.GUIView.SetPosition.backend", StringComparison.Ordinal));

                Assert.Equal(HideFlags.DontSave, mainView.hideFlags);
                Assert.True(mainView.useTopView);
                Assert.True(mainView.useBottomView);
                Assert.Equal(36f, mainView.topViewHeight);
                Assert.Equal(20f, mainView.bottomViewHeight);
                Assert.Equal(new Vector2(875f, 300f), mainView.minSize);
                Assert.Equal(new Vector2(10000f, 10000f), mainView.maxSize);
                Assert.Equal(new View[] { mainView }, mainView.allChildren);

                // Toolbar.OnEnable sets Toolbar.get, wantsLessLayoutEvents, and builds m_Root; OnFocus returns false.
                Assert.Equal(HideFlags.DontSave, toolbar.hideFlags);
                Assert.Equal(1, toolbar.antiAliasing);
                Assert.True(toolbar.resetPanelRenderingOnAssetChange);
                Assert.True(toolbar.eventInterests.wantsLessLayoutEvents);
                Assert.False(toolbar.eventInterests.wantsMouseMove);
                Assert.False(toolbar.eventInterests.wantsMouseEnterLeaveWindow);
                Assert.Equal(36f, toolbar.CalcHeight());
                Assert.Equal(new View[] { toolbar }, toolbar.allChildren);
                Assert.Same(toolbar, Toolbar.get);
                var onFocus = typeof(Toolbar).GetMethod("OnFocus", BindingFlags.Instance | BindingFlags.NonPublic);
                Assert.Equal(false, onFocus.Invoke(toolbar, null));

                var rootField = typeof(Toolbar).GetField("m_Root", BindingFlags.Instance | BindingFlags.NonPublic);
                var toolbarRoot = Assert.IsType<VisualElement>(rootField.GetValue(toolbar));
                var hostTree = new VisualElement();
                hostTree.Add(toolbarRoot);
                Assert.Same(hostTree, toolbarRoot.parent);
                typeof(Toolbar).GetMethod("OnDisable", BindingFlags.Instance | BindingFlags.NonPublic).Invoke(toolbar, null);
                Assert.Null(toolbarRoot.parent);

                // MainView 3-child layout and ChildrenMinMaxChanged match Unity 6000.0 MainView.cs.
                statusView.position = new Rect(0f, 0f, 100f, 20f);
                mainView.AddChild(toolbar);
                mainView.AddChild(dockView);
                mainView.AddChild(statusView);
                dockView.SetMinMaxSizes(new Vector2(100f, 400f), new Vector2(1000f, 1000f));
                Assert.Equal(new Vector2(875f, 456f), mainView.minSize);

                mainView.position = new Rect(0f, 0f, 1280f, 720f);
                Assert.Equal(new Rect(0f, 0f, 1280f, 36f), toolbar.position);
                Assert.Equal(new Rect(0f, 0f, 1280f, 36f), toolbar.GetToolbarPosition());
                Assert.Equal(new Rect(0f, 36f, 1280f, 664f), dockView.position);
                Assert.Equal(new Rect(0f, 700f, 1280f, 20f), statusView.position);
            }
            finally
            {
                mainField.SetValue(null, prevMain);
                Toolbar.get = existingToolbar;
                if (openedMain != null) Object.DestroyImmediate(openedMain);
                Object.DestroyImmediate(guiView);
                Object.DestroyImmediate(mainView); // cascades to toolbar, dockView, statusView
                Debug.unityLogger.logHandler = prevHandler;
            }
            Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.GUIView.OnDestroy.close", StringComparison.Ordinal));
            Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.MainView.OnDestroy.wantsToQuit", StringComparison.Ordinal));
        }

        [Fact]
        public void EventInterestsFiltersMouseAndLayoutEvents()
        {
            using var pin = TestRelease.Pin(TestRelease.Measured);
            var prevHandler = Debug.unityLogger.logHandler;
            var capture = new CapturingLogHandler();
            Debug.unityLogger.logHandler = capture;
            Unbound.Runtime.Stubs.Forget("UnityEngine.GUIUtility.textFieldInput");
            try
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

                // KeyDown/KeyUp reads the still-stubbed GUIUtility.textFieldInput loudly and returns false.
                Assert.False(interests.WantsLayoutPass(EventType.KeyDown));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEngine.GUIUtility.textFieldInput", StringComparison.Ordinal));
            }
            finally
            {
                Debug.unityLogger.logHandler = prevHandler;
            }
        }

        [Fact]
        public void UnmeasuredReleasePreservesBaseDefaultsAndEmitsStubNotices()
        {
            using var pin = TestRelease.Pin(TestRelease.Unmeasured);
            Unbound.Runtime.Stubs.Forget("UnityEditor.View.allChildren");
            Unbound.Runtime.Stubs.Forget("UnityEditor.View.minSize");
            Unbound.Runtime.Stubs.Forget("UnityEditor.GUIView.OnEnable");
            Unbound.Runtime.Stubs.Forget("UnityEditor.GUIView.antiAliasing");
            Unbound.Runtime.Stubs.Forget("UnityEditor.MainView.useTopView");
            Unbound.Runtime.Stubs.Forget("UnityEditor.MainView.OnEnable");
            Unbound.Runtime.Stubs.Forget("UnityEditor.Toolbar.OnEnable");
            Unbound.Runtime.Stubs.Forget("UnityEditor.Toolbar.CalcHeight");
            Unbound.Runtime.Stubs.Forget("UnityEngine.EventInterests.WantsEvent");
            var prevHandler = Debug.unityLogger.logHandler;
            var capture = new CapturingLogHandler();
            Debug.unityLogger.logHandler = capture;
            var view = ScriptableObject.CreateInstance<View>();
            var guiView = ScriptableObject.CreateInstance<GUIView>();
            var mainView = ScriptableObject.CreateInstance<MainView>();
            var toolbar = ScriptableObject.CreateInstance<Toolbar>();
            try
            {
                Assert.Empty(view.allChildren);
                Assert.Equal(HideFlags.None, guiView.hideFlags);
                Assert.Equal(0, guiView.antiAliasing);
                Assert.False(guiView.resetPanelRenderingOnAssetChange);
                Assert.Equal(HideFlags.None, mainView.hideFlags);
                Assert.False(mainView.useTopView);
                Assert.Equal(0f, mainView.topViewHeight);
                Assert.Equal(Vector2.zero, mainView.minSize);
                Assert.Equal(0f, toolbar.CalcHeight());
                Assert.False(toolbar.eventInterests.wantsLessLayoutEvents);
                var interests = new EventInterests();
                Assert.False(interests.WantsEvent(EventType.Repaint));

                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.View.allChildren", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.View.minSize", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.GUIView.OnEnable", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.GUIView.antiAliasing", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.MainView.useTopView", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.MainView.OnEnable", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.Toolbar.OnEnable", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.Toolbar.CalcHeight", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEngine.EventInterests.WantsEvent", StringComparison.Ordinal));
            }
            finally
            {
                Debug.unityLogger.logHandler = prevHandler;
                Object.DestroyImmediate(toolbar);
                Object.DestroyImmediate(mainView);
                Object.DestroyImmediate(guiView);
                Object.DestroyImmediate(view);
            }
        }
    }
}
