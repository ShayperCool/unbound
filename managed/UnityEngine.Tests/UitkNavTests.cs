using System;
using System.Collections.Generic;
using Unity.UI.Builder;
using UnityEditor;
using UnityEditor.AI;
using UnityEditor.UIElements;
using UnityEngine.UIElements;
using Xunit;

namespace UnityEngine.Tests
{
    public sealed class UitkNavTests
    {
        sealed class DummyWindow : EditorWindow { }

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
        public void UitkEntryPointAssetMonitoringAndExtensionsMatchContract()
        {
            var win = ScriptableObject.CreateInstance<DummyWindow>();
            try
            {
                Assert.Throws<NullReferenceException>(() => UIElementsEntryPoint.GetAntiAliasing(null));
                Assert.Throws<NullReferenceException>(() => UIElementsEntryPoint.SetAntiAliasing(null, 4));
                Assert.Equal(1, win.GetAntiAliasing());
                win.SetAntiAliasing(4);
                Assert.Equal(4, win.GetAntiAliasing());

                Assert.Throws<NullReferenceException>(() => AssetMonitoringUtilities.GetResetPanelRenderingOnAssetChange(null));
                Assert.Throws<NullReferenceException>(() => AssetMonitoringUtilities.SetResetPanelRenderingOnAssetChange(null, false));
                Assert.True(AssetMonitoringUtilities.GetResetPanelRenderingOnAssetChange(win));
                AssetMonitoringUtilities.SetResetPanelRenderingOnAssetChange(win, false);
                Assert.False(AssetMonitoringUtilities.GetResetPanelRenderingOnAssetChange(win));
            }
            finally
            {
                Object.DestroyImmediate(win);
            }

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

            Assert.Null(UIElementsUtility.GetCurrentIMGUIContainer());
            var events = new List<string>();
            Action<IMGUIContainer> onBegin = x => events.Add("begin:" + x.name);
            Action<IMGUIContainer> onEnd = x => events.Add("end:" + x.name);
            UIElementsUtility.s_BeginContainerCallback += onBegin;
            UIElementsUtility.s_EndContainerCallback += onEnd;
            try
            {
                var container = new IMGUIContainer { name = "C1" };
                UIElementsUtility.PushContainer(container);
                Assert.Same(container, UIElementsUtility.GetCurrentIMGUIContainer());
                UIElementsUtility.PopContainer(container);
                Assert.Null(UIElementsUtility.GetCurrentIMGUIContainer());
                Assert.Equal(new[] { "begin:C1", "end:C1" }, events);
            }
            finally
            {
                UIElementsUtility.s_BeginContainerCallback -= onBegin;
                UIElementsUtility.s_EndContainerCallback -= onEnd;
            }
        }
    }
}
