using System;
using System.Collections.Generic;
using Unbound.Runtime;
using UnityEditor;
using UnityEditor.AnimatedValues;
using UnityEngine;
using Xunit;
using Object = UnityEngine.Object;

namespace UnityEngine.Tests
{
    public sealed class EditorSceneViewGridTests
    {
        sealed class CapturingLogHandler : ILogHandler
        {
            public readonly List<string> Lines = new();
            public void LogFormat(LogType logType, Object context, string format, params object[] args) =>
                Lines.Add(string.Format(format, args));
            public void LogException(Exception exception, Object context) =>
                Lines.Add(exception.ToString());
        }

        static void ClearGridPrefs()
        {
            EditorPrefs.DeleteKey("GridSizeX");
            EditorPrefs.DeleteKey("GridSizeY");
            EditorPrefs.DeleteKey("GridSizeZ");
            EditorPrefs.DeleteKey("GridMultiplier");
            GridSettings.ResetPrefCachesForTests();
        }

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

            ClearGridPrefs();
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
                ClearGridPrefs();
                Object.DestroyImmediate(camGo);
            }
        }

        [Fact]
        public void SceneViewWiringSyncsShowGridEventsPivotSnappingCloneAndDomainReload()
        {
            using var release = TestRelease.Pin("6000.0.71f1");

            ClearGridPrefs();
            var sv = ScriptableObject.CreateInstance<SceneView>();
            try
            {
                Assert.NotNull(sv.sceneViewGrids);
                Assert.True(sv.showGrid);
                Assert.True(sv.sceneViewGrids.showGrid);

                // SceneView has no top-level legacy m_ShowGrid serialized property; state lives in m_Grid.
                using (var so = new SerializedObject(sv))
                {
                    Assert.Null(so.FindProperty("m_ShowGrid"));
                    Assert.NotNull(so.FindProperty("m_Grid"));
                }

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

                // GridSettings.sizeChanged snaps pivots; ResetGridPivot zeroes them.
                sv.sceneViewGrids.SetAllGridsPivot(new Vector3(1.4f, 2.6f, -3.2f));
                GridSettings.size = new Vector3(1f, 2f, 4f);
                Assert.Equal(new Vector3(1f, 2f, -4f), sv.sceneViewGrids.GetPivot(SceneViewGrid.GridRenderAxis.X));
                sv.ResetGridPivot();
                Assert.Equal(Vector3.zero, sv.sceneViewGrids.GetPivot(SceneViewGrid.GridRenderAxis.X));

                // Cloning preserves serialized m_Grid settings and resets pivot in OnEnable.
                sv.showGrid = false;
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

                // After OnDisable, GridSettings.sizeChanged no longer snaps pivots and showGrid stays in sync with m_Grid.
                sv.sceneViewGrids.SetAllGridsPivot(new Vector3(1.4f, 2.6f, -3.2f));
                sv.OnDisable();
                GridSettings.size = new Vector3(3f, 3f, 3f);
                Assert.Equal(new Vector3(1.4f, 2.6f, -3.2f), sv.sceneViewGrids.GetPivot(SceneViewGrid.GridRenderAxis.X));
                sv.showGrid = true;
                Assert.True(sv.sceneViewGrids.showGrid);
                Assert.True(sv.showGrid);
                sv.OnEnable();
                sv.gridVisibilityChanged -= OnSvVis;

                // Domain reload clears mutated SceneViewGrid.kViewGridColor back to default.
                SceneViewGrid.kViewGridColor.Color = Color.red;
                Assert.Equal(Color.red, (Color)SceneViewGrid.kViewGridColor);
                EditStartupDomainReload.ClearDomainState(null);
                Assert.Equal(new Color(0.5f, 0.5f, 0.5f, 0.4f), (Color)SceneViewGrid.kViewGridColor);
            }
            finally
            {
                ClearGridPrefs();
                SceneViewGrid.ResetDomainState();
                Object.DestroyImmediate(sv);
            }
        }

        [Fact]
        public void UnmeasuredReleaseReportsStubsNotImplementedForSceneViewGrid()
        {
            using var release = TestRelease.Pin(TestRelease.Unmeasured);

            var expectedKeys = new[]
            {
                "UnityEditor.SceneViewGrid.ctor",
                "UnityEditor.SceneViewGrid.showGrid",
                "UnityEditor.SceneViewGrid.gridOpacity",
                "UnityEditor.SceneViewGrid.gridAxis",
                "UnityEditor.SceneViewGrid.activeGrid",
                "UnityEditor.SceneViewGrid.GetPivot",
                "UnityEditor.SceneViewGrid.SetPivot",
                "UnityEditor.SceneViewGrid.SetAllGridsPivot",
                "UnityEditor.SceneViewGrid.ResetPivot",
                "UnityEditor.SceneViewGrid.UpdateGridsVisibility",
                "UnityEditor.SceneViewGrid.SkipFading",
                "UnityEditor.SceneViewGrid.PrepareGridRender",
                "UnityEditor.SceneViewGrid.Reset",
                "UnityEditor.SceneViewGrid.UpdateGridColor",
                "UnityEditor.SceneViewGrid.OnEnable",
                "UnityEditor.SceneViewGrid.OnDisable",
                "UnityEditor.SceneViewGrid.gridVisibilityChanged",
                "UnityEditor.SceneViewGrid.gridRenderAxisChanged",
                "UnityEditor.SceneViewGrid.Grid.ctor",
                "UnityEditor.SceneViewGrid.Grid.fade",
                "UnityEditor.SceneViewGrid.Grid.color",
                "UnityEditor.SceneViewGrid.Grid.pivot",
                "UnityEditor.SceneViewGrid.Grid.size",
                "UnityEditor.SceneViewGrid.Grid.PrepareGridRender",
                "UnityEditor.SceneView.sceneViewGrids",
                "UnityEditor.SceneView.ResetGridPivot",
                "UnityEditor.SceneView.showGrid",
            };

            var capture = new CapturingLogHandler();
            var prevHandler = Debug.unityLogger.logHandler;
            Debug.unityLogger.logHandler = capture;
            try
            {
                foreach (var k in expectedKeys) Stubs.Forget(k);

                var g = new SceneViewGrid();
                _ = g.showGrid;
                g.showGrid = false;
                _ = g.gridOpacity;
                g.gridOpacity = 0.25f;
                _ = g.gridAxis;
                g.gridAxis = SceneViewGrid.GridRenderAxis.X;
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

                // Forget Grid.ctor after SceneViewGrid's 3 field initializers so direct Grid construction is independently verified.
                Stubs.Forget("UnityEditor.SceneViewGrid.Grid.ctor");
                capture.Lines.RemoveAll(l => l.Contains("UnityEditor.SceneViewGrid.Grid.ctor", StringComparison.Ordinal));
                var grid = new SceneViewGrid.Grid();
                _ = grid.fade;
                grid.fade = new AnimBool();
                _ = grid.color;
                grid.color = Color.white;
                _ = grid.pivot;
                grid.pivot = Vector3.one;
                _ = grid.size;
                grid.size = Vector2.one;
                _ = grid.PrepareGridRender(0, 0.5f);

                var sv = ScriptableObject.CreateInstance<SceneView>();
                try
                {
                    Assert.Null(sv.sceneViewGrids);
                    sv.ResetGridPivot();
                    Assert.False(sv.showGrid);
                    sv.showGrid = true;
                }
                finally
                {
                    Object.DestroyImmediate(sv);
                }

                foreach (var k in expectedKeys)
                    Assert.Contains(capture.Lines, l => l.Contains(k + " is not implemented yet", StringComparison.Ordinal));
            }
            finally
            {
                Debug.unityLogger.logHandler = prevHandler;
                foreach (var k in expectedKeys) Stubs.Forget(k);
            }
        }
    }
}
