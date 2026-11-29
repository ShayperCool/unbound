using System;
using System.Collections.Generic;
using System.Reflection;
using Unbound.Runtime;
using Unity.UI.Builder;
using UnityEditor;
using UnityEditor.AI;
using UnityEditor.UIElements;
using UnityEngine.AI;
using UnityEngine.SceneManagement;
using UnityEngine.UIElements;
using Xunit;

namespace UnityEngine.Tests
{
    public sealed class UitkNavTests
    {
        sealed class DummyWindow : EditorWindow { }

        sealed class CaptureLogHandler : ILogHandler
        {
            public readonly List<(LogType Type, string Message)> Logs = new List<(LogType, string)>();
            public void LogFormat(LogType logType, Object context, string format, params object[] args)
                => Logs.Add((logType, args != null && args.Length > 0 ? string.Format(format, args) : format));
            public void LogException(Exception exception, Object context)
                => Logs.Add((LogType.Exception, exception.ToString()));
        }

        [Fact]
        public void NavMeshVisualizationSettingsAndHelpersMatchContract()
        {
            var prevColor = NavMeshVisualizationSettings.heightMeshColor;
            var prevSel = NavMeshVisualizationSettings.selectedSurfacesOpacity;
            var prevUnsel = NavMeshVisualizationSettings.unselectedSurfacesOpacity;
            var prevShow = NavMeshVisualizationSettings.showNavMesh;
            #pragma warning disable 618
            var prevObs = NavMeshVisualizationSettings.showNavigation;
            #pragma warning restore 618
            try
            {
                NavMeshVisualizationSettings.heightMeshColor = new Color32(1, 2, 3, 4);
                Assert.Equal(new Color32(1, 2, 3, 4), NavMeshVisualizationSettings.heightMeshColor);
                NavMeshVisualizationSettings.ResetHeightMeshColor();
                Assert.Equal(new Color32(255, 122, 202, 255), NavMeshVisualizationSettings.heightMeshColor);

                NavMeshVisualizationSettings.selectedSurfacesOpacity = 2.5f;
                Assert.Equal(2.5f, NavMeshVisualizationSettings.selectedSurfacesOpacity);
                NavMeshVisualizationSettings.ResetSelectedSurfacesOpacity();
                Assert.Equal(0.5f, NavMeshVisualizationSettings.selectedSurfacesOpacity);

                NavMeshVisualizationSettings.unselectedSurfacesOpacity = -0.25f;
                Assert.Equal(-0.25f, NavMeshVisualizationSettings.unselectedSurfacesOpacity);
                NavMeshVisualizationSettings.ResetUnselectedSurfacesOpacity();
                Assert.Equal(0.35f, NavMeshVisualizationSettings.unselectedSurfacesOpacity);

                NavMeshVisualizationSettings.showNavMesh = true;
                Assert.True(NavMeshVisualizationSettings.showNavMesh);
                NavMeshVisualizationSettings.showNavMesh = false;
                Assert.False(NavMeshVisualizationSettings.showNavMesh);

                #pragma warning disable 618
                NavMeshVisualizationSettings.showNavigation = 3;
                Assert.Equal(3, NavMeshVisualizationSettings.showNavigation);

                Assert.False(UnityEditor.AI.NavMeshBuilder.isRunning);
                UnityEditor.AI.NavMeshBuilder.Cancel();
                UnityEditor.AI.NavMeshBuilder.ClearAllNavMeshes();
                #pragma warning restore 618

                Assert.False(NavMeshEditorHelpers.HasPendingAgentDebugInfoRequests());
                NavMeshEditorHelpers.GetAgentsDebugInfoRejectedRequestsCount(out int rejected, out int allowed);
                Assert.Equal(0, rejected);
                Assert.Equal(10, allowed);
            }
            finally
            {
                NavMeshVisualizationSettings.heightMeshColor = prevColor;
                NavMeshVisualizationSettings.selectedSurfacesOpacity = prevSel;
                NavMeshVisualizationSettings.unselectedSurfacesOpacity = prevUnsel;
                NavMeshVisualizationSettings.showNavMesh = prevShow;
                #pragma warning disable 618
                NavMeshVisualizationSettings.showNavigation = prevObs;
                #pragma warning restore 618
            }
        }

        [Fact]
        public void NavMeshBuilderSceneDataSharesSceneNavMeshAndClearsAllScenes()
        {
            var prevLoaded = new List<SceneData>(SceneRegistry.Loaded);
            var prevActive = SceneRegistry.Active;
            var sA = SceneManagerInternal.NewEmpty(additive: true).Data;
            sA.Path = "Assets/NavA.unity";
            sA.Name = "NavA";
            var sB = SceneManagerInternal.NewEmpty(additive: true).Data;
            sB.Path = "Assets/NavB.unity";
            sB.Name = "NavB";
            var dataA = new NavMeshData();
            var dataB = new NavMeshData();
            try
            {
                SceneRegistry.Loaded.Clear();
                SceneRegistry.Loaded.AddRange(new[] { sA, sB });
                SceneRegistry.Active = sA;

                #pragma warning disable 618
                Assert.Null(UnityEditor.AI.NavMeshBuilder.sceneNavMeshData);
                UnityEditor.AI.NavMeshBuilder.sceneNavMeshData = dataA;
                Assert.Same(dataA, UnityEditor.AI.NavMeshBuilder.sceneNavMeshData);
                Assert.Same(dataA, SceneNavMesh.GetSceneData(sA));

                SceneRegistry.Active = sB;
                Assert.Null(UnityEditor.AI.NavMeshBuilder.sceneNavMeshData);
                UnityEditor.AI.NavMeshBuilder.sceneNavMeshData = dataB;
                Assert.Same(dataB, UnityEditor.AI.NavMeshBuilder.sceneNavMeshData);

                // ClearAllNavMeshes clears BOTH sA and sB without removing independent runtime NavMesh.AddNavMeshData instances
                var runtimeData = new NavMeshData();
                var runtimeInstance = NavMesh.AddNavMeshData(runtimeData);
                try
                {
                    Assert.True(runtimeInstance.valid);
                    UnityEditor.AI.NavMeshBuilder.ClearAllNavMeshes();
                    Assert.True(runtimeInstance.valid);
                    Assert.Null(UnityEditor.AI.NavMeshBuilder.sceneNavMeshData);
                    SceneRegistry.Active = sA;
                    Assert.Null(UnityEditor.AI.NavMeshBuilder.sceneNavMeshData);
                    Assert.Null(SceneNavMesh.GetSceneData(sA));
                    Assert.Null(SceneNavMesh.GetSceneData(sB));
                }
                finally
                {
                    runtimeInstance.Remove();
                    Object.DestroyImmediate(runtimeData);
                }

                // navMeshSettingsObject returns a non-null Object and reports via Stubs.Ignored
                var capture = new CaptureLogHandler();
                var prevHandler = Debug.unityLogger.logHandler;
                Debug.unityLogger.logHandler = capture;
                Stubs.Forget("UnityEditor.AI.NavMeshBuilder.navMeshSettingsObject");
                try
                {
                    var settings = UnityEditor.AI.NavMeshBuilder.navMeshSettingsObject;
                    Assert.NotNull(settings);
                    Assert.Contains(capture.Logs, l => l.Message.Contains("NavMeshBuilder.navMeshSettingsObject", StringComparison.Ordinal));
                }
                finally
                {
                    Debug.unityLogger.logHandler = prevHandler;
                }
                #pragma warning restore 618
            }
            finally
            {
                SceneNavMesh.SceneUnloaded(sA.Handle.Value);
                SceneNavMesh.SceneUnloaded(sB.Handle.Value);
                SceneRegistry.Loaded.Clear();
                SceneRegistry.Loaded.AddRange(prevLoaded);
                SceneRegistry.Active = prevActive;
                SceneRegistry.Forget(sA);
                SceneRegistry.Forget(sB);
                Object.DestroyImmediate(dataA);
                Object.DestroyImmediate(dataB);
            }
        }

        [Fact]
        public void UitkEntryPointAssetMonitoringAndExtensionsMatchContract()
        {
            var win = ScriptableObject.CreateInstance<DummyWindow>();
            try
            {
                Assert.Throws<NullReferenceException>(() => UIElementsEntryPoint.GetAntiAliasing(null));
                Assert.Throws<NullReferenceException>(() => UIElementsEntryPoint.SetAntiAliasing(null, 4));
                Assert.Equal(1, win.GetAntiAliasing());
                Assert.Equal(1, win.antiAliasing);
                win.SetAntiAliasing(4);
                Assert.Equal(4, win.GetAntiAliasing());
                Assert.Equal(4, win.antiAliasing);
                win.antiAliasing = 8;
                Assert.Equal(8, win.GetAntiAliasing());

                Assert.Throws<NullReferenceException>(() => AssetMonitoringUtilities.GetResetPanelRenderingOnAssetChange(null));
                Assert.Throws<NullReferenceException>(() => AssetMonitoringUtilities.SetResetPanelRenderingOnAssetChange(null, false));
                Assert.True(AssetMonitoringUtilities.GetResetPanelRenderingOnAssetChange(win));
                Assert.True(win.resetPanelRenderingOnAssetChange);
                AssetMonitoringUtilities.SetResetPanelRenderingOnAssetChange(win, false);
                Assert.False(AssetMonitoringUtilities.GetResetPanelRenderingOnAssetChange(win));
                Assert.False(win.resetPanelRenderingOnAssetChange);
            }
            finally
            {
                Object.DestroyImmediate(win);
            }

            // Destroyed EditorWindow managed wrapper still reads/writes without throwing NRE (matches Unity C#)
            Assert.Equal(8, win.GetAntiAliasing());
            win.SetAntiAliasing(2);
            Assert.Equal(2, win.GetAntiAliasing());
            Assert.False(AssetMonitoringUtilities.GetResetPanelRenderingOnAssetChange(win));
            AssetMonitoringUtilities.SetResetPanelRenderingOnAssetChange(win, true);
            Assert.True(AssetMonitoringUtilities.GetResetPanelRenderingOnAssetChange(win));

            var gp = new VisualElement { name = "GP" };
            gp.AddToClassList("target");
            var p = new VisualElement { name = "P" };
            var c = new VisualElement { name = "C" };
            c.AddToClassList("self-cls");
            gp.Add(p);
            p.Add(c);

            Assert.Null(((VisualElement)null).GetFirstAncestorWithClass("target"));
            Assert.Null(c.GetFirstAncestorWithClass(null));
            Assert.Null(c.GetFirstAncestorWithClass(""));
            Assert.Same(c, c.GetFirstAncestorWithClass("self-cls"));
            Assert.Same(gp, c.GetFirstAncestorWithClass("target"));
            Assert.Null(c.GetFirstAncestorWithClass("missing"));
        }

        [Fact]
        public void ImguiContainerDoOnGuiTracksContainerStackNestedCallsAndExceptions()
        {
            Assert.Null(UIElementsUtility.GetCurrentIMGUIContainer());
            var doOnGui = typeof(IMGUIContainer).GetMethod("DoOnGUI", BindingFlags.Instance | BindingFlags.NonPublic);
            Assert.NotNull(doOnGui);

            var events = new List<string>();
            Action<IMGUIContainer> onBegin = x => events.Add($"begin:{x.name}:cur={UIElementsUtility.GetCurrentIMGUIContainer()?.name ?? "null"}");
            Action<IMGUIContainer> onEnd = x => events.Add($"end:{x.name}:cur={UIElementsUtility.GetCurrentIMGUIContainer()?.name ?? "null"}");
            UIElementsUtility.s_BeginContainerCallback += onBegin;
            UIElementsUtility.s_EndContainerCallback += onEnd;

            var owner = ScriptableObject.CreateInstance<DummyWindow>();
            using var panel = new Panel(owner, ContextType.Editor, EventDispatcher.CreateDefault());
            try
            {
                var outer = new IMGUIContainer { name = "Outer" };
                var inner = new IMGUIContainer { name = "Inner" };
                panel.visualTree.Add(outer);
                panel.visualTree.Add(inner);

                // Single + nested DoOnGUI: s_EndContainerCallback sees the ending container still on stack
                Action innerHandler = () =>
                    events.Add($"in:Inner:cur={UIElementsUtility.GetCurrentIMGUIContainer()?.name ?? "null"}");
                Action outerHandler = () =>
                {
                    events.Add($"in:Outer1:cur={UIElementsUtility.GetCurrentIMGUIContainer()?.name ?? "null"}");
                    doOnGui.Invoke(inner, new object[] { new Event { type = EventType.Repaint }, Vector2.zero, new Rect(0, 0, 50, 50), false, new Rect(0, 0, 50, 50), innerHandler, false });
                    events.Add($"in:Outer2:cur={UIElementsUtility.GetCurrentIMGUIContainer()?.name ?? "null"}");
                };
                doOnGui.Invoke(outer, new object[] { new Event { type = EventType.Repaint }, Vector2.zero, new Rect(0, 0, 100, 100), false, new Rect(0, 0, 100, 100), outerHandler, false });

                Assert.Null(UIElementsUtility.GetCurrentIMGUIContainer());
                Assert.Equal(new[]
                {
                    "begin:Outer:cur=Outer",
                    "in:Outer1:cur=Outer",
                    "begin:Inner:cur=Inner",
                    "in:Inner:cur=Inner",
                    "end:Inner:cur=Inner",
                    "in:Outer2:cur=Outer",
                    "end:Outer:cur=Outer",
                }, events);

                // Exception inside s_BeginContainerCallback must NOT leak the container, must NOT fire s_EndContainerCallback,
                // must propagate even on EventType.Layout, and must still run RestoreGlobals (tested with non-default Color.red).
                var savedColor = GUI.color;
                Action<IMGUIContainer> throwBegin = _ => throw new InvalidOperationException("boom-begin");
                UIElementsUtility.s_BeginContainerCallback += throwBegin;
                try
                {
                    foreach (var evtType in new[] { EventType.Repaint, EventType.Layout })
                    {
                        events.Clear();
                        GUI.color = Color.red;
                        var tie = Assert.Throws<TargetInvocationException>(() =>
                            doOnGui.Invoke(outer, new object[] { new Event { type = evtType }, Vector2.zero, new Rect(0, 0, 100, 100), false, new Rect(0, 0, 100, 100), (Action)(() => { }), false }));
                        Assert.IsType<InvalidOperationException>(tie.InnerException);
                        Assert.Null(UIElementsUtility.GetCurrentIMGUIContainer());
                        Assert.Equal(Color.red, GUI.color);
                        Assert.DoesNotContain(events, e => e.StartsWith("end:", StringComparison.Ordinal));
                    }
                }
                finally
                {
                    GUI.color = savedColor;
                    UIElementsUtility.s_BeginContainerCallback -= throwBegin;
                }

                // Exception inside s_EndContainerCallback must STILL pop stack and restore Event.current and GUI.color
                var savedEvent = Event.current;
                Action<IMGUIContainer> throwEnd = _ => throw new InvalidOperationException("boom-end");
                UIElementsUtility.s_EndContainerCallback += throwEnd;
                try
                {
                    GUI.color = Color.red;
                    var tie = Assert.Throws<TargetInvocationException>(() =>
                        doOnGui.Invoke(outer, new object[] { new Event { type = EventType.Repaint }, Vector2.zero, new Rect(0, 0, 100, 100), false, new Rect(0, 0, 100, 100), (Action)(() => { }), false }));
                    Assert.IsType<InvalidOperationException>(tie.InnerException);
                    Assert.Null(UIElementsUtility.GetCurrentIMGUIContainer());
                    Assert.Same(savedEvent, Event.current);
                    Assert.Equal(Color.red, GUI.color);
                }
                finally
                {
                    GUI.color = savedColor;
                    UIElementsUtility.s_EndContainerCallback -= throwEnd;
                }

                // Exception inside FocusEvent callback during SyncPanelFocus must STILL pop container stack and restore Event.current/GUI.color
                panel.focusController ??= new FocusController(new VisualElementFocusRing(panel.visualTree));
                var focusThrower = new IMGUIContainer { name = "FocusThrower", focusable = true, focusOnlyIfHasFocusableControls = false };
                panel.visualTree.Add(focusThrower);
                Assert.NotNull(focusThrower.focusController);
                EventCallback<FocusEvent> throwFocus = _ => throw new InvalidOperationException("boom-focus");
                focusThrower.RegisterCallback(throwFocus);
                int savedKeyboard = GUIUtility.keyboardControl;
                try
                {
                    events.Clear();
                    GUI.color = Color.red;
                    Action takeKeyboard = () =>
                    {
                        int id = GUIUtility.GetControlID(FocusType.Keyboard);
                        GUIUtility.keyboardControl = id;
                    };
                    var tie = Assert.Throws<TargetInvocationException>(() =>
                        doOnGui.Invoke(focusThrower, new object[] { new Event { type = EventType.MouseDown }, Vector2.zero, new Rect(0, 0, 100, 100), false, new Rect(0, 0, 100, 100), takeKeyboard, true }));
                    Assert.IsType<InvalidOperationException>(tie.InnerException);
                    Assert.Equal("boom-focus", tie.InnerException.Message);
                    Assert.Null(UIElementsUtility.GetCurrentIMGUIContainer());
                    Assert.Contains("end:FocusThrower:cur=FocusThrower", events);
                    Assert.Same(savedEvent, Event.current);
                    Assert.Equal(Color.red, GUI.color);
                }
                finally
                {
                    GUIUtility.keyboardControl = savedKeyboard;
                    GUI.color = savedColor;
                    focusThrower.UnregisterCallback(throwFocus);
                }

                // LayoutFromContainer runs before s_EndContainerCallback AND the GUI pass is still active during s_EndContainerCallback
                // (guiDepth > 0 and GUI.skin accessible without throwing; GUIUtility.EndContainer teardown runs after PopContainer).
                var widthProp = typeof(IMGUIContainer).GetProperty("layoutMeasuredWidth", BindingFlags.Instance | BindingFlags.NonPublic);
                var heightProp = typeof(IMGUIContainer).GetProperty("layoutMeasuredHeight", BindingFlags.Instance | BindingFlags.NonPublic);
                Assert.NotNull(widthProp);
                Assert.NotNull(heightProp);
                float measuredInEndW = -1f, measuredInEndH = -1f;
                int guiDepthInEnd = -1;
                GUISkin skinInEnd = null;
                Action<IMGUIContainer> readLayout = c =>
                {
                    measuredInEndW = (float)widthProp.GetValue(c);
                    measuredInEndH = (float)heightProp.GetValue(c);
                    guiDepthInEnd = GUIUtility.guiDepth;
                    skinInEnd = GUI.skin;
                };
                UIElementsUtility.s_EndContainerCallback += readLayout;
                try
                {
                    doOnGui.Invoke(outer, new object[]
                    {
                        new Event { type = EventType.Layout }, Vector2.zero, new Rect(0, 0, 200, 200), true, new Rect(0, 0, 200, 200),
                        (Action)(() => GUILayout.Box("x", GUILayout.Width(100), GUILayout.Height(40))), false
                    });
                    Assert.True(measuredInEndW >= 100f, $"expected layoutMeasuredWidth >= 100 in s_EndContainerCallback, got {measuredInEndW}");
                    Assert.True(measuredInEndH >= 40f, $"expected layoutMeasuredHeight >= 40 in s_EndContainerCallback, got {measuredInEndH}");
                    Assert.True(guiDepthInEnd > 0, $"expected GUIUtility.guiDepth > 0 in s_EndContainerCallback, got {guiDepthInEnd}");
                    Assert.NotNull(skinInEnd);
                    Assert.Equal(0, GUIUtility.guiDepth);
                }
                finally
                {
                    UIElementsUtility.s_EndContainerCallback -= readLayout;
                }
            }
            finally
            {
                UIElementsUtility.s_BeginContainerCallback -= onBegin;
                UIElementsUtility.s_EndContainerCallback -= onEnd;
                Object.DestroyImmediate(owner);
            }
        }
    }
}
