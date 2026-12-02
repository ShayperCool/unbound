using System;
using System.Linq;
using Unbound.Runtime;
using UnityEditor;
using UnityEngine;
using Xunit;
using Object = UnityEngine.Object;

namespace UnityEngine.Tests
{
    public sealed class EditorSceneViewGridTests
    {
        static int StubHits(string key) =>
            Stubs.HitReport().FirstOrDefault(h => h.Key == key).Value;

        [Fact]
        public void StandaloneGridDefaultsClampingEventsPivotsAndResetMatchUnity6000_0()
        {
            using var release = TestRelease.Pin("6000.0.71f1");

            Assert.Equal(0.5f, SceneViewGrid.defaultGridOpacity);
            Assert.Equal(SceneViewGrid.GridRenderAxis.Y, SceneViewGrid.defaultRenderAxis);
            Assert.True(SceneViewGrid.defaultShowGrid);
            Assert.Equal("Scene/Grid", SceneViewGrid.kViewGridColor.Name);
            Assert.Equal(new Color(0.5f, 0.5f, 0.5f, 0.4f), (Color)SceneViewGrid.kViewGridColor);

            var g = new SceneViewGrid();
            Assert.True(g.showGrid);
            Assert.Equal(0.5f, g.gridOpacity);
            Assert.Equal(SceneViewGrid.GridRenderAxis.Y, g.gridAxis);
            Assert.NotNull(g.activeGrid);
            Assert.False(g.activeGrid.fade.value);
            Assert.False(g.activeGrid.fade.target);
            Assert.Equal(default(Color), g.activeGrid.color);
            Assert.Equal(Vector2.zero, g.activeGrid.size);

            g.gridOpacity = -1f;
            Assert.Equal(0f, g.gridOpacity);
            g.gridOpacity = 2.5f;
            Assert.Equal(1f, g.gridOpacity);
            g.gridOpacity = 0.25f;
            Assert.Equal(0.25f, g.gridOpacity);

            int visCount = 0;
            bool lastVis = true;
            void OnVis(bool v) { visCount++; lastVis = v; }
            g.gridVisibilityChanged += OnVis;
            g.showGrid = true; // idempotent
            Assert.Equal(0, visCount);
            g.showGrid = false;
            Assert.Equal(1, visCount);
            Assert.False(lastVis);

            int axisCount = 0;
            SceneViewGrid.GridRenderAxis lastAxis = SceneViewGrid.GridRenderAxis.Y;
            void OnAxis(SceneViewGrid.GridRenderAxis a) { axisCount++; lastAxis = a; }
            g.gridRenderAxisChanged += OnAxis;
            g.gridAxis = SceneViewGrid.GridRenderAxis.Y; // idempotent
            Assert.Equal(0, axisCount);

            var yGrid = g.activeGrid;
            g.gridAxis = SceneViewGrid.GridRenderAxis.X;
            Assert.Equal(1, axisCount);
            Assert.Equal(SceneViewGrid.GridRenderAxis.X, lastAxis);
            var xGrid = g.activeGrid;
            Assert.NotSame(yGrid, xGrid);

            g.gridAxis = SceneViewGrid.GridRenderAxis.Z;
            var zGrid = g.activeGrid;
            Assert.NotSame(xGrid, zGrid);
            Assert.NotSame(yGrid, zGrid);

            g.gridAxis = SceneViewGrid.GridRenderAxis.All;
            Assert.Same(yGrid, g.activeGrid);

            // Pivot set/get/reset (SetPivot ignores All; GetPivot(All) returns zero; ResetPivot(All) clears all 3)
            g.SetPivot(SceneViewGrid.GridRenderAxis.X, new Vector3(1, 2, 3));
            g.SetPivot(SceneViewGrid.GridRenderAxis.Y, new Vector3(4, 5, 6));
            g.SetPivot(SceneViewGrid.GridRenderAxis.Z, new Vector3(7, 8, 9));
            g.SetPivot(SceneViewGrid.GridRenderAxis.All, new Vector3(99, 99, 99));
            Assert.Equal(new Vector3(1, 2, 3), g.GetPivot(SceneViewGrid.GridRenderAxis.X));
            Assert.Equal(new Vector3(4, 5, 6), g.GetPivot(SceneViewGrid.GridRenderAxis.Y));
            Assert.Equal(new Vector3(7, 8, 9), g.GetPivot(SceneViewGrid.GridRenderAxis.Z));
            Assert.Equal(Vector3.zero, g.GetPivot(SceneViewGrid.GridRenderAxis.All));

            g.ResetPivot(SceneViewGrid.GridRenderAxis.Y);
            Assert.Equal(Vector3.zero, g.GetPivot(SceneViewGrid.GridRenderAxis.Y));
            Assert.Equal(new Vector3(1, 2, 3), g.GetPivot(SceneViewGrid.GridRenderAxis.X));

            g.SetAllGridsPivot(new Vector3(1.5f, 2.5f, -3.5f));
            Assert.Equal(new Vector3(1.5f, 2.5f, -3.5f), g.GetPivot(SceneViewGrid.GridRenderAxis.X));
            Assert.Equal(new Vector3(1.5f, 2.5f, -3.5f), g.GetPivot(SceneViewGrid.GridRenderAxis.Y));
            Assert.Equal(new Vector3(1.5f, 2.5f, -3.5f), g.GetPivot(SceneViewGrid.GridRenderAxis.Z));

            g.ResetPivot(SceneViewGrid.GridRenderAxis.All);
            Assert.Equal(Vector3.zero, g.GetPivot(SceneViewGrid.GridRenderAxis.X));
            Assert.Equal(Vector3.zero, g.GetPivot(SceneViewGrid.GridRenderAxis.Y));
            Assert.Equal(Vector3.zero, g.GetPivot(SceneViewGrid.GridRenderAxis.Z));

            g.Reset();
            Assert.True(g.showGrid);
            Assert.Equal(0.5f, g.gridOpacity);
            Assert.Equal(SceneViewGrid.GridRenderAxis.Y, g.gridAxis);
            Assert.Equal(2, visCount);
            Assert.Equal(4, axisCount);

            g.gridVisibilityChanged -= OnVis;
            g.gridRenderAxisChanged -= OnAxis;
        }

        [Fact]
        public void PrepareGridRenderMatchesPerspectiveOrthographicAndShallowAngleRules()
        {
            using var release = TestRelease.Pin("6000.0.71f1");

            var prevSize = GridSettings.size;
            var camGo = new GameObject("GridTestCam");
            var cam = camGo.AddComponent<Camera>();
            try
            {
                GridSettings.size = new Vector3(2f, 4f, 8f);
                var g = new SceneViewGrid();
                g.UpdateGridColor();
                g.SetPivot(SceneViewGrid.GridRenderAxis.X, new Vector3(1, 0, 0));
                g.SetPivot(SceneViewGrid.GridRenderAxis.Y, new Vector3(0, 2, 0));
                g.SetPivot(SceneViewGrid.GridRenderAxis.Z, new Vector3(0, 0, 3));

                // Perspective X/Y/Z/All
                g.gridAxis = SceneViewGrid.GridRenderAxis.X;
                g.UpdateGridsVisibility(Quaternion.identity, false);
                g.SkipFading();
                var px = g.PrepareGridRender(cam, Vector3.zero, Quaternion.identity, 10f, false);
                Assert.Equal(0, px.gridID);
                Assert.Equal(new Vector3(1, 0, 0), px.pivot);
                Assert.Equal(new Color(0.5f, 0.5f, 0.5f, 0.5f), px.color);
                Assert.Equal(new Vector2(4f, 8f), px.size);

                g.gridAxis = SceneViewGrid.GridRenderAxis.Y;
                g.UpdateGridsVisibility(Quaternion.identity, false);
                g.SkipFading();
                var py = g.PrepareGridRender(cam, Vector3.zero, Quaternion.identity, 10f, false);
                Assert.Equal(1, py.gridID);
                Assert.Equal(new Vector3(0, 2, 0), py.pivot);
                Assert.Equal(new Vector2(8f, 2f), py.size);

                g.gridAxis = SceneViewGrid.GridRenderAxis.Z;
                g.UpdateGridsVisibility(Quaternion.identity, false);
                g.SkipFading();
                var pz = g.PrepareGridRender(cam, Vector3.zero, Quaternion.identity, 10f, false);
                Assert.Equal(2, pz.gridID);
                Assert.Equal(new Vector3(0, 0, 3), pz.pivot);
                Assert.Equal(new Vector2(2f, 4f), pz.size);

                g.gridAxis = SceneViewGrid.GridRenderAxis.All;
                g.UpdateGridsVisibility(Quaternion.identity, false);
                g.SkipFading();
                var pAll = g.PrepareGridRender(cam, Vector3.zero, Quaternion.identity, 10f, false);
                Assert.Equal(default(DrawGridParameters), pAll);

                // Ortho cardinal alignment overrides gridAxis; shallow angle (< 0.15) hides grid
                g.gridAxis = SceneViewGrid.GridRenderAxis.Y;
                cam.transform.rotation = Quaternion.LookRotation(Vector3.left, Vector3.up);
                g.UpdateGridsVisibility(cam.transform.rotation, true);
                g.SkipFading();
                var ox = g.PrepareGridRender(cam, Vector3.zero, cam.transform.rotation, 10f, true);
                Assert.Equal(0, ox.gridID);
                Assert.Equal(new Vector2(4f, 8f), ox.size);

                cam.transform.rotation = Quaternion.Euler(5f, 0f, 0f);
                g.UpdateGridsVisibility(cam.transform.rotation, true);
                g.SkipFading();
                Assert.Equal(default(DrawGridParameters), g.PrepareGridRender(cam, Vector3.zero, cam.transform.rotation, 10f, true));

                cam.transform.rotation = Quaternion.Euler(30f, 0f, 0f);
                g.UpdateGridsVisibility(cam.transform.rotation, true);
                g.SkipFading();
                var osteep = g.PrepareGridRender(cam, Vector3.zero, cam.transform.rotation, 10f, true);
                Assert.Equal(1, osteep.gridID);
                Assert.Equal(new Vector2(8f, 2f), osteep.size);
            }
            finally
            {
                GridSettings.size = prevSize;
                Object.DestroyImmediate(camGo);
            }
        }

        [Fact]
        public void SceneViewWiringSyncsShowGridEventsPivotSnappingAndCloneLifecycle()
        {
            using var release = TestRelease.Pin("6000.0.71f1");

            var prevSize = GridSettings.size;
            var sv = ScriptableObject.CreateInstance<SceneView>();
            try
            {
                Assert.NotNull(sv.sceneViewGrids);
                Assert.True(sv.showGrid);
                Assert.True(sv.sceneViewGrids.showGrid);

                int svEvts = 0;
                bool svLast = true;
                void OnSvVis(bool v) { svEvts++; svLast = v; }
                sv.gridVisibilityChanged += OnSvVis;

                sv.showGrid = false;
                Assert.False(sv.sceneViewGrids.showGrid);
                Assert.Equal(1, svEvts);
                Assert.False(svLast);

                // Direct mutation on sceneViewGrids propagates to SceneView.showGrid & event.
                sv.sceneViewGrids.showGrid = true;
                Assert.True(sv.showGrid);
                Assert.Equal(2, svEvts);
                Assert.True(svLast);

                // Re-calling OnEnable does not double-subscribe gridVisibilityChanged.
                sv.OnEnable();
                sv.showGrid = false;
                Assert.Equal(3, svEvts);

                // GridSettings.sizeChanged snaps pivots; ResetGridPivot zeroes them.
                sv.sceneViewGrids.SetAllGridsPivot(new Vector3(1.4f, 2.6f, -3.2f));
                GridSettings.size = new Vector3(1f, 2f, 4f);
                Assert.Equal(new Vector3(1f, 2f, -4f), sv.sceneViewGrids.GetPivot(SceneViewGrid.GridRenderAxis.X));
                sv.ResetGridPivot();
                Assert.Equal(Vector3.zero, sv.sceneViewGrids.GetPivot(SceneViewGrid.GridRenderAxis.X));

                // Cloning preserves serialized m_Grid settings and resets pivot in OnEnable.
                sv.sceneViewGrids.gridAxis = SceneViewGrid.GridRenderAxis.Z;
                sv.sceneViewGrids.gridOpacity = 0.75f;
                sv.sceneViewGrids.SetAllGridsPivot(new Vector3(5, 6, 7));
                var clone = Object.Instantiate(sv);
                try
                {
                    Assert.NotSame(sv.sceneViewGrids, clone.sceneViewGrids);
                    Assert.False(clone.showGrid);
                    Assert.Equal(SceneViewGrid.GridRenderAxis.Z, clone.sceneViewGrids.gridAxis);
                    Assert.Equal(0.75f, clone.sceneViewGrids.gridOpacity);
                    Assert.Equal(Vector3.zero, clone.sceneViewGrids.GetPivot(SceneViewGrid.GridRenderAxis.X));
                }
                finally
                {
                    Object.DestroyImmediate(clone);
                }

                // After OnDisable, GridSettings.sizeChanged no longer snaps pivots.
                sv.sceneViewGrids.SetAllGridsPivot(new Vector3(1.4f, 2.6f, -3.2f));
                sv.OnDisable();
                GridSettings.size = new Vector3(3f, 3f, 3f);
                Assert.Equal(new Vector3(1.4f, 2.6f, -3.2f), sv.sceneViewGrids.GetPivot(SceneViewGrid.GridRenderAxis.X));
                sv.OnEnable();
                sv.gridVisibilityChanged -= OnSvVis;
            }
            finally
            {
                GridSettings.size = prevSize;
                Object.DestroyImmediate(sv);
            }
        }

        [Fact]
        public void UnmeasuredReleaseReportsStubsNotImplementedForSceneViewGrid()
        {
            using var release = TestRelease.Pin(TestRelease.Unmeasured);

            int ctorBefore = StubHits("UnityEditor.SceneViewGrid.ctor");
            int gridCtorBefore = StubHits("UnityEditor.SceneViewGrid.Grid.ctor");
            int showBefore = StubHits("UnityEditor.SceneViewGrid.showGrid");
            int opacityBefore = StubHits("UnityEditor.SceneViewGrid.gridOpacity");
            int axisBefore = StubHits("UnityEditor.SceneViewGrid.gridAxis");
            int activeBefore = StubHits("UnityEditor.SceneViewGrid.activeGrid");
            int getPivotBefore = StubHits("UnityEditor.SceneViewGrid.GetPivot");
            int setPivotBefore = StubHits("UnityEditor.SceneViewGrid.SetPivot");
            int setAllBefore = StubHits("UnityEditor.SceneViewGrid.SetAllGridsPivot");
            int resetPivotBefore = StubHits("UnityEditor.SceneViewGrid.ResetPivot");
            int updateVisBefore = StubHits("UnityEditor.SceneViewGrid.UpdateGridsVisibility");
            int skipBefore = StubHits("UnityEditor.SceneViewGrid.SkipFading");
            int prepareBefore = StubHits("UnityEditor.SceneViewGrid.PrepareGridRender");
            int resetBefore = StubHits("UnityEditor.SceneViewGrid.Reset");
            int updateColorBefore = StubHits("UnityEditor.SceneViewGrid.UpdateGridColor");
            int onEnableBefore = StubHits("UnityEditor.SceneViewGrid.OnEnable");
            int onDisableBefore = StubHits("UnityEditor.SceneViewGrid.OnDisable");
            int visEvtBefore = StubHits("UnityEditor.SceneViewGrid.gridVisibilityChanged");
            int axisEvtBefore = StubHits("UnityEditor.SceneViewGrid.gridRenderAxisChanged");
            int svGridsBefore = StubHits("UnityEditor.SceneView.sceneViewGrids");
            int svResetPivotBefore = StubHits("UnityEditor.SceneView.ResetGridPivot");

            var g = new SceneViewGrid();
            _ = g.showGrid;
            _ = g.gridOpacity;
            _ = g.gridAxis;
            _ = g.activeGrid;
            _ = g.GetPivot(SceneViewGrid.GridRenderAxis.X);
            g.SetPivot(SceneViewGrid.GridRenderAxis.X, Vector3.one);
            g.SetAllGridsPivot(Vector3.one);
            g.ResetPivot(SceneViewGrid.GridRenderAxis.All);
            g.UpdateGridsVisibility(Quaternion.identity, false);
            g.SkipFading();
            _ = g.PrepareGridRender(null, Vector3.zero, Quaternion.identity, 10f, false);
            g.Reset();
            g.UpdateGridColor();
            g.OnEnable(null);
            g.OnDisable(null);
            Action<bool> vh = _ => { };
            Action<SceneViewGrid.GridRenderAxis> ah = _ => { };
            g.gridVisibilityChanged += vh;
            g.gridVisibilityChanged -= vh;
            g.gridRenderAxisChanged += ah;
            g.gridRenderAxisChanged -= ah;

            var grid = new SceneViewGrid.Grid();
            int gFadeBefore = StubHits("UnityEditor.SceneViewGrid.Grid.fade");
            int gColBefore = StubHits("UnityEditor.SceneViewGrid.Grid.color");
            int gPivBefore = StubHits("UnityEditor.SceneViewGrid.Grid.pivot");
            int gSizeBefore = StubHits("UnityEditor.SceneViewGrid.Grid.size");
            int gPrepBefore = StubHits("UnityEditor.SceneViewGrid.Grid.PrepareGridRender");
            _ = grid.fade;
            _ = grid.color;
            _ = grid.pivot;
            _ = grid.size;
            _ = grid.PrepareGridRender(0, 0.5f);

            var sv = ScriptableObject.CreateInstance<SceneView>();
            try
            {
                Assert.Null(sv.sceneViewGrids);
                sv.ResetGridPivot();
            }
            finally
            {
                Object.DestroyImmediate(sv);
            }

            Assert.True(StubHits("UnityEditor.SceneViewGrid.ctor") > ctorBefore);
            Assert.True(StubHits("UnityEditor.SceneViewGrid.Grid.ctor") > gridCtorBefore);
            Assert.True(StubHits("UnityEditor.SceneViewGrid.showGrid") > showBefore);
            Assert.True(StubHits("UnityEditor.SceneViewGrid.gridOpacity") > opacityBefore);
            Assert.True(StubHits("UnityEditor.SceneViewGrid.gridAxis") > axisBefore);
            Assert.True(StubHits("UnityEditor.SceneViewGrid.activeGrid") > activeBefore);
            Assert.True(StubHits("UnityEditor.SceneViewGrid.GetPivot") > getPivotBefore);
            Assert.True(StubHits("UnityEditor.SceneViewGrid.SetPivot") > setPivotBefore);
            Assert.True(StubHits("UnityEditor.SceneViewGrid.SetAllGridsPivot") > setAllBefore);
            Assert.True(StubHits("UnityEditor.SceneViewGrid.ResetPivot") > resetPivotBefore);
            Assert.True(StubHits("UnityEditor.SceneViewGrid.UpdateGridsVisibility") > updateVisBefore);
            Assert.True(StubHits("UnityEditor.SceneViewGrid.SkipFading") > skipBefore);
            Assert.True(StubHits("UnityEditor.SceneViewGrid.PrepareGridRender") > prepareBefore);
            Assert.True(StubHits("UnityEditor.SceneViewGrid.Reset") > resetBefore);
            Assert.True(StubHits("UnityEditor.SceneViewGrid.UpdateGridColor") > updateColorBefore);
            Assert.True(StubHits("UnityEditor.SceneViewGrid.OnEnable") > onEnableBefore);
            Assert.True(StubHits("UnityEditor.SceneViewGrid.OnDisable") > onDisableBefore);
            Assert.True(StubHits("UnityEditor.SceneViewGrid.gridVisibilityChanged") > visEvtBefore);
            Assert.True(StubHits("UnityEditor.SceneViewGrid.gridRenderAxisChanged") > axisEvtBefore);
            Assert.True(StubHits("UnityEditor.SceneViewGrid.Grid.fade") > gFadeBefore);
            Assert.True(StubHits("UnityEditor.SceneViewGrid.Grid.color") > gColBefore);
            Assert.True(StubHits("UnityEditor.SceneViewGrid.Grid.pivot") > gPivBefore);
            Assert.True(StubHits("UnityEditor.SceneViewGrid.Grid.size") > gSizeBefore);
            Assert.True(StubHits("UnityEditor.SceneViewGrid.Grid.PrepareGridRender") > gPrepBefore);
            Assert.True(StubHits("UnityEditor.SceneView.sceneViewGrids") > svGridsBefore);
            Assert.True(StubHits("UnityEditor.SceneView.ResetGridPivot") > svResetPivotBefore);
        }
    }
}
