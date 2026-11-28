using System;
using System.Collections.Generic;
using System.Reflection;
using System.Threading;
using UnityEditor;
using UnityEngine.Rendering;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("Frames")]
    public sealed class HandlesMathTests : IDisposable
    {
        static readonly FieldInfo MainThread = typeof(Unbound.Runtime.PlayerLoopDriver).GetField("s_MainThreadId", BindingFlags.Static | BindingFlags.NonPublic);
        readonly object m_PreviousMainThread = MainThread.GetValue(null);

        public HandlesMathTests() => MainThread.SetValue(null, Environment.CurrentManagedThreadId);

        public void Dispose() => MainThread.SetValue(null, m_PreviousMainThread);

        static void AssertMatrixNear(Matrix4x4 expected, Matrix4x4 actual, float tolerance = 1e-5f)
        {
            for (int i = 0; i < 16; i++)
                Assert.True(Mathf.Abs(expected[i] - actual[i]) <= tolerance,
                    $"Entry [{i}] expected {expected[i]} but got {actual[i]}");
        }

        sealed class Capture : ILogHandler
        {
            public readonly List<string> Lines = new();
            public void LogFormat(LogType logType, Object context, string format, params object[] args) =>
                Lines.Add(string.Format(format, args));
            public void LogException(Exception exception, Object context) => Lines.Add(exception.ToString());
        }

        [Fact]
        public void MakeBezierPointsEndAndValidation()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            using var engine = Unbound.Runtime.MainThreadCheck.Engine();
            var b0 = new Vector3(0, 0, 0);
            var b1 = new Vector3(4, 0, 0);
            var t0 = new Vector3(1, 3, 0);
            var t1 = new Vector3(3, -2, 1);

            Assert.Throws<ArgumentOutOfRangeException>(() => Handles.MakeBezierPoints(b0, b1, t0, t1, 0));
            Assert.Throws<ArgumentOutOfRangeException>(() => Handles.MakeBezierPoints(b0, b1, t0, t1, -3));

            var single = Handles.MakeBezierPoints(b0, b1, t0, t1, 1);
            Assert.Single(single);
            Assert.Equal(b1, single[0]);

            var two = Handles.MakeBezierPoints(b0, b1, t0, t1, 2);
            Assert.Equal(new[] { b0, b1 }, two);

            var five = Handles.MakeBezierPoints(b0, b1, t0, t1, 5);
            Assert.Equal(5, five.Length);
            Assert.Equal(b0, five[0]);
            Assert.Equal(b1, five[4]);
            Assert.Equal(new Vector3(2f, 0.375f, 0.375f), five[2]);
        }

        [Fact]
        public void DistancePointBezierMatchesPolylineSamplingAndChecksMainThread()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            using var engine = Unbound.Runtime.MainThreadCheck.Engine();
            var b0 = Vector3.zero;
            var b1 = new Vector3(4, 0, 0);
            var t0 = new Vector3(1, 3, 0);
            var t1 = new Vector3(3, -2, 1);

            Assert.Equal(0f, HandleUtility.DistancePointBezier(b0, b0, b1, t0, t1), 5);
            Assert.Equal(0f, HandleUtility.DistancePointBezier(b1, b0, b1, t0, t1), 5);
            Assert.Equal(Mathf.Sqrt(5f), HandleUtility.DistancePointBezier(new Vector3(2, 1, 0), b0, b0, b0, b0), 5);
            // Measured short-curve threshold (tests/projects/handlesmath bezierDistance):
            // 39 segments of length ~7.25e-6 (< 1e-5f) do not normalize, stopping at samples[38] (0.9998047 vs 0.9998000).
            float shortDist = HandleUtility.DistancePointBezier(new Vector3(1e-4f, 1f, 0f),
                Vector3.zero, new Vector3(2e-4f, 2e-4f, 0f), new Vector3(6e-5f, 6e-5f, 0f), new Vector3(1.4e-4f, 1.4e-4f, 0f));
            Assert.True(Mathf.Abs(shortDist - 0.9998047f) < 2e-6f, $"Expected 0.9998047, got {shortDist}");

            // Worker thread checks on native-backed members.
            bool invThrew = false, bezThrew = false, distThrew = false, discThrew = false;
            var worker = new Thread(() =>
            {
                try { _ = Handles.inverseMatrix; } catch (UnityException e) { invThrew = e.Message.StartsWith("get_inverseMatrix can only be called from the main thread."); }
                try { Handles.MakeBezierPoints(b0, b1, t0, t1, 2); } catch (UnityException e) { bezThrew = e.Message.StartsWith("Internal_MakeBezierPoints can only be called from the main thread."); }
                try { HandleUtility.DistancePointBezier(Vector3.zero, b0, b1, t0, t1); } catch (UnityException e) { distThrew = e.Message.StartsWith("DistancePointBezier can only be called from the main thread."); }
                try { Handles.SetDiscSectionPoints(new Vector3[2], Vector3.zero, Vector3.up, Vector3.right, 90f, 1f); } catch (UnityException e) { discThrew = e.Message.StartsWith("SetDiscSectionPoints can only be called from the main thread."); }
            });
            worker.Start();
            worker.Join();
            Assert.True(invThrew);
            Assert.True(bezThrew);
            Assert.True(distThrew);
            Assert.True(discThrew);
        }

        [Fact]
        public void SetDiscSectionPointsHandlesEdges()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            using var engine = Unbound.Runtime.MainThreadCheck.Engine();

            // Null and empty arrays do not throw.
            Handles.SetDiscSectionPoints(null, Vector3.zero, Vector3.up, Vector3.right, 90f, 2f);
            Handles.SetDiscSectionPoints(Array.Empty<Vector3>(), Vector3.zero, Vector3.up, Vector3.right, 90f, 2f);

            var one = new Vector3[1];
            Handles.SetDiscSectionPoints(one, new Vector3(1, 2, 3), Vector3.up, new Vector3(5, 0, 0), 90f, 2f);
            Assert.Equal(new Vector3(3, 2, 3), one[0]);

            var zeroNorm = new Vector3[3];
            Handles.SetDiscSectionPoints(zeroNorm, Vector3.one, Vector3.zero, Vector3.right, 90f, 2f);
            for (int i = 0; i < 3; i++) Assert.Equal(new Vector3(3, 1, 1), zeroNorm[i]);

            var zeroFrom = new Vector3[3];
            Handles.SetDiscSectionPoints(zeroFrom, Vector3.one, Vector3.up, Vector3.zero, 90f, 2f);
            for (int i = 0; i < 3; i++) Assert.Equal(Vector3.one, zeroFrom[i]);

            // Measured cutoffs (tests/projects/handlesmath discPoints): from uses 1e-5f, normal uses 1e-6f.
            var smallFrom = new Vector3[3];
            Handles.SetDiscSectionPoints(smallFrom, Vector3.zero, Vector3.up, new Vector3(5e-6f, 0, 0), 90f, 10f);
            for (int i = 0; i < 3; i++) Assert.Equal(Vector3.zero, smallFrom[i]);

            var smallNormRot = new Vector3[3];
            Handles.SetDiscSectionPoints(smallNormRot, Vector3.zero, new Vector3(0, 5e-6f, 0), Vector3.right, 90f, 10f);
            Assert.True(Vector3.Distance(new Vector3(0, 0, -10f), smallNormRot[2]) < 1e-4f);

            var tinyNormStatic = new Vector3[3];
            Handles.SetDiscSectionPoints(tinyNormStatic, Vector3.zero, new Vector3(0, 5e-7f, 0), Vector3.right, 90f, 10f);
            for (int i = 0; i < 3; i++) Assert.Equal(new Vector3(10f, 0, 0), tinyNormStatic[i]);
        }

        [Fact]
        public void InverseMatrixTracksMatrixAndDrawingScope()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            using var engine = Unbound.Runtime.MainThreadCheck.Engine();
            var prev = Handles.matrix;
            try
            {
                Handles.matrix = Matrix4x4.identity;
                Assert.Equal(Matrix4x4.identity, Handles.inverseMatrix);

                var trs = Matrix4x4.TRS(new Vector3(1, 2, 3), Quaternion.Euler(0, 90, 0), new Vector3(2, 0.5f, 4));
                Handles.matrix = trs;
                AssertMatrixNear(trs.inverse, Handles.inverseMatrix);

                var scoped = Matrix4x4.Scale(new Vector3(4, 2, 0.5f));
                using (new Handles.DrawingScope(scoped))
                    AssertMatrixNear(scoped.inverse, Handles.inverseMatrix);

                AssertMatrixNear(trs.inverse, Handles.inverseMatrix);

                Handles.matrix = Matrix4x4.Scale(new Vector3(2, 0, 4));
                var singInv = Handles.inverseMatrix;
                Assert.Equal(0.5f, singInv.m00, 5);
                Assert.Equal(0f, singInv.m11, 5);
                Assert.Equal(0.25f, singInv.m22, 5);
                Assert.Equal(1f, singInv.m33, 5);

                Handles.matrix = Matrix4x4.zero;
                var zeroInv = Handles.inverseMatrix;
                Assert.Equal(0f, zeroInv.m00);
                Assert.Equal(0f, zeroInv.m11);
                Assert.Equal(0f, zeroInv.m22);
                Assert.Equal(1f, zeroInv.m33);
            }
            finally { Handles.matrix = prev; }
        }

        [Fact]
        public void SetCameraHandlesNullRepaintAndOutsideGui()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            using var engine = Unbound.Runtime.MainThreadCheck.Engine();
            var prevEvt = Event.current;
            var prevCam = Camera.current;
            var go = new GameObject("cam");
            var cam = go.AddComponent<Camera>();
            try
            {
                Camera.Internal_SetCurrent(null);
                Event.current = null;
                Handles.SetCamera(cam);
                Assert.Null(Camera.current);

                Event.current = new Event { type = EventType.Layout };
                Handles.SetCamera(cam);
                Assert.Same(cam, Camera.current);
                Handles.SetCamera(null);
                Assert.Null(Camera.current);

                Event.current = new Event { type = EventType.Repaint };
                Handles.SetCamera(cam);
                Assert.Same(cam, Camera.current);
                Assert.Throws<ArgumentNullException>(() => Handles.SetCamera(null));
            }
            finally
            {
                Event.current = prevEvt;
                Camera.Internal_SetCurrent(prevCam);
                Object.DestroyImmediate(go);
            }
        }

        [Fact]
        public void HandleCapsReportRepaintAndIgnoreNonPickingEvents()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            using var engine = Unbound.Runtime.MainThreadCheck.Engine();
            var prevEvt = Event.current;
            var prevCam = Camera.current;
            var prevColor = Handles.color;
            var prevZTest = Handles.zTest;
            var prevLighting = Handles.lighting;
            var prevHandler = Debug.unityLogger.logHandler;
            var capture = new Capture();
            Debug.unityLogger.logHandler = capture;
            string[] names =
            {
                "Handles.CubeHandleCap", "Handles.SphereHandleCap", "Handles.ConeHandleCap",
                "Handles.CylinderHandleCap", "Handles.RectangleHandleCap", "Handles.DotHandleCap",
                "Handles.CircleHandleCap", "Handles.ArrowHandleCap"
            };
            foreach (var n in names) Unbound.Runtime.Stubs.Forget(n);
            try
            {
                Camera.Internal_SetCurrent(null);
                Event.current = new Event { type = EventType.Layout, mousePosition = Vector2.zero };
                HandleUtility.BeginHandles();
                // MouseDown does not pick and does not log.
                Event.current = new Event { type = EventType.MouseDown, mousePosition = Vector2.zero };
                Handles.DotHandleCap(42, Vector3.zero, Quaternion.identity, 1f, EventType.MouseDown);
                Assert.Equal(0, HandleUtility.nearestControl);
                Assert.Empty(capture.Lines);

                // Repaint logs once per cap.
                Handles.CubeHandleCap(1, Vector3.zero, Quaternion.identity, 1f, EventType.Repaint);
                Handles.SphereHandleCap(2, Vector3.zero, Quaternion.identity, 1f, EventType.Repaint);
                Handles.ConeHandleCap(3, Vector3.zero, Quaternion.identity, 1f, EventType.Repaint);
                Handles.CylinderHandleCap(4, Vector3.zero, Quaternion.identity, 1f, EventType.Repaint);
                Handles.RectangleHandleCap(5, Vector3.zero, Quaternion.identity, 1f, EventType.Repaint);
                Handles.DotHandleCap(6, Vector3.zero, Quaternion.identity, 1f, EventType.Repaint);
                Handles.CircleHandleCap(7, Vector3.zero, Quaternion.identity, 1f, EventType.Repaint);
                Handles.ArrowHandleCap(8, Vector3.zero, Quaternion.identity, 1f, EventType.Repaint);
                Assert.Equal(8, capture.Lines.Count);
                Assert.Contains("Unbound: Handles.DotHandleCap draws nothing (Unbound draws no handles)", capture.Lines);
                HandleUtility.EndHandles();
            }
            finally
            {
                foreach (var n in names) Unbound.Runtime.Stubs.Forget(n);
                Debug.unityLogger.logHandler = prevHandler;
                Handles.color = prevColor;
                Handles.zTest = prevZTest;
                Handles.lighting = prevLighting;
                Event.current = prevEvt;
                Camera.Internal_SetCurrent(prevCam);
            }
        }

        [Fact]
        public void GuiPointToWorldRayLogsErrorWithoutCamera()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            var prevCam = Camera.current;
            var prevHandler = Debug.unityLogger.logHandler;
            var capture = new Capture();
            Debug.unityLogger.logHandler = capture;
            try
            {
                Camera.Internal_SetCurrent(null);
                var ray = HandleUtility.GUIPointToWorldRay(new Vector2(10, 20));
                Assert.Equal(Vector3.zero, ray.origin);
                Assert.Equal(Vector3.forward, ray.direction);
                Assert.Equal("Unable to convert GUI point to world ray if a camera has not been set up!", Assert.Single(capture.Lines));
            }
            finally
            {
                Debug.unityLogger.logHandler = prevHandler;
                Camera.Internal_SetCurrent(prevCam);
            }
        }

        [Fact]
        public void NiceMouseDeltaZoomPreservesDominantAxisHysteresis()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            var prevEvt = Event.current;
            try
            {
                // X-dominant (+6, -1) -> d = (-6, 1), sign from d.x (-1).
                Event.current = new Event { type = EventType.MouseDrag, delta = new Vector2(6, -1) };
                Assert.True(HandleUtility.niceMouseDeltaZoom < 0f);

                // Near-diagonal (+4, -4.1) -> |4 - 4.1| / 4.1 < 0.1 -> keeps X sign (d.x = -4 -> negative).
                Event.current = new Event { type = EventType.MouseDrag, delta = new Vector2(4, -4.1f) };
                Assert.True(HandleUtility.niceMouseDeltaZoom < 0f);

                // Y-dominant (+1, -6) -> d = (-1, 6), sign from d.y (+1).
                Event.current = new Event { type = EventType.MouseDrag, delta = new Vector2(1, -6) };
                Assert.True(HandleUtility.niceMouseDeltaZoom > 0f);

                // Near-diagonal (+4.1, -4) -> keeps Y sign (d.y = +4 -> positive).
                Event.current = new Event { type = EventType.MouseDrag, delta = new Vector2(4.1f, -4) };
                Assert.True(HandleUtility.niceMouseDeltaZoom > 0f);

                // Zero delta -> 0.
                Event.current = new Event { type = EventType.MouseDrag, delta = Vector2.zero };
                Assert.Equal(0f, HandleUtility.niceMouseDeltaZoom);
            }
            finally { Event.current = prevEvt; }
        }

        [Fact]
        public void UnmeasuredFamilyRetainsStubsAndPriorFallbacks()
        {
            using var release = TestRelease.Pin(TestRelease.Unmeasured);
            var prevHandler = Debug.unityLogger.logHandler;
            var capture = new Capture();
            Debug.unityLogger.logHandler = capture;
            Unbound.Runtime.Stubs.Forget("UnityEditor.Handles.MakeBezierPoints");
            Unbound.Runtime.Stubs.Forget("UnityEditor.HandleUtility.DistancePointBezier");
            Unbound.Runtime.Stubs.Forget("Handles.CubeHandleCap");
            try
            {
                Assert.Empty(Handles.MakeBezierPoints(Vector3.zero, Vector3.one, Vector3.zero, Vector3.one, 3));
                Assert.Equal(0f, HandleUtility.DistancePointBezier(Vector3.one, Vector3.zero, Vector3.zero, Vector3.zero, Vector3.zero));
                Assert.Equal(20f, HandleUtility.GetHandleSize(Vector3.one));
                Assert.Equal(Vector2.zero, HandleUtility.WorldToGUIPoint(new Vector3(5, 6, 7)));
                Handles.CubeHandleCap(1, Vector3.zero, Quaternion.identity, 1f, EventType.Layout);
                Assert.Contains(capture.Lines, l => l.Contains("UnityEditor.Handles.MakeBezierPoints is not implemented yet"));
                Assert.Contains(capture.Lines, l => l.Contains("UnityEditor.HandleUtility.DistancePointBezier is not implemented yet"));
                Assert.Contains(capture.Lines, l => l.Contains("Handles.CubeHandleCap is not drawn"));
            }
            finally
            {
                Unbound.Runtime.Stubs.Forget("UnityEditor.Handles.MakeBezierPoints");
                Unbound.Runtime.Stubs.Forget("UnityEditor.HandleUtility.DistancePointBezier");
                Unbound.Runtime.Stubs.Forget("Handles.CubeHandleCap");
                Debug.unityLogger.logHandler = prevHandler;
            }
        }

        [Fact]
        public void EveryHandleCapIndividuallyPicksOnLayoutAndMouseMove()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            using var engine = Unbound.Runtime.MainThreadCheck.Engine();
            var prevEvt = Event.current;
            var prevCam = Camera.current;
            var prevMatrix = Handles.matrix;
            var rt = new RenderTexture(320, 180, 16, RenderTextureFormat.ARGB32);
            var go = new GameObject("capCam");
            var cam = go.AddComponent<Camera>();
            cam.transform.SetPositionAndRotation(new Vector3(0, 0, -10), Quaternion.identity);
            cam.fieldOfView = 60f;
            cam.nearClipPlane = 0.3f;
            cam.farClipPlane = 100f;
            cam.targetTexture = rt;
            try
            {
                Handles.matrix = Matrix4x4.identity;
                var pos = Vector3.zero;
                var rot = Quaternion.identity;
                // Push a 320x180 GUIClip so ProjectionCache matches the RenderTexture camera.
                GUIClip.Push(new Rect(0, 0, 320, 180), Vector2.zero, Vector2.zero, false);
                try
                {
                    var centerGui = HandleUtility.WorldToGUIPointWithDepth(cam, pos);
                    var hitPos = new Vector2(centerGui.x, centerGui.y);
                    var missPos = new Vector2(5f, 5f);

                    void AssertCapPicks(int id, Action<EventType> invokeCap, Vector2 at, Vector2 far)
                    {
                        foreach (var evtType in new[] { EventType.Layout, EventType.MouseMove })
                        {
                            // Reset picking state via a Layout BeginHandles, then run the tested event type.
                            Event.current = new Event { type = EventType.Layout, mousePosition = at };
                            Handles.SetCamera(cam);
                            HandleUtility.BeginHandles();
                            Handles.SetCamera(cam);
                            Event.current = new Event { type = evtType, mousePosition = at };
                            invokeCap(evtType);
                            Assert.Equal(id, HandleUtility.nearestControl);
                            HandleUtility.EndHandles();
                        }

                        // Far mouse position must not pick the cap.
                        Event.current = new Event { type = EventType.Layout, mousePosition = far };
                        Handles.SetCamera(cam);
                        HandleUtility.BeginHandles();
                        Handles.SetCamera(cam);
                        invokeCap(EventType.Layout);
                        Assert.Equal(0, HandleUtility.nearestControl);
                        HandleUtility.EndHandles();
                    }

                    AssertCapPicks(101, t => Handles.CubeHandleCap(101, pos, rot, 0.8f, t), hitPos, missPos);
                    AssertCapPicks(102, t => Handles.SphereHandleCap(102, pos, rot, 0.8f, t), hitPos, missPos);
                    AssertCapPicks(103, t => Handles.ConeHandleCap(103, pos, rot, 0.8f, t), hitPos, missPos);
                    AssertCapPicks(104, t => Handles.CylinderHandleCap(104, pos, rot, 0.8f, t), hitPos, missPos);
                    AssertCapPicks(105, t => Handles.RectangleHandleCap(105, pos, rot, 0.8f, t), hitPos, missPos);
                    AssertCapPicks(106, t => Handles.DotHandleCap(106, pos, rot, 0.8f, t), hitPos, missPos);
                    AssertCapPicks(107, t => Handles.CircleHandleCap(107, pos, rot, 0.8f, t), hitPos, missPos);
                    AssertCapPicks(108, t => Handles.ArrowHandleCap(108, pos, rot, 1.5f, t), hitPos, missPos);

                    // Internal RectangleHandleCap(Vector2): wide horizontal rectangle picks horizontal offset, misses vertical offset.
                    var wideHit = HandleUtility.WorldToGUIPointWithDepth(cam, new Vector3(1.2f, 0f, 0f));
                    var wideMiss = HandleUtility.WorldToGUIPointWithDepth(cam, new Vector3(0f, 1.2f, 0f));
                    AssertCapPicks(109, t => Handles.RectangleHandleCap(109, pos, rot, new Vector2(1.5f, 0.1f), t),
                        new Vector2(wideHit.x, wideHit.y), new Vector2(wideMiss.x, wideMiss.y));

                    // Internal ArrowHandleCap(..., coneOffset): coneOffset shifts the tip off-axis so the offset point hits only with coneOffset.
                    var offsetTip = new Vector3(2.5f, 0f, 1f);
                    var offsetTipGui = HandleUtility.WorldToGUIPointWithDepth(cam, offsetTip);
                    var offsetPoint = new Vector2(offsetTipGui.x, offsetTipGui.y);
                    AssertCapPicks(110, t => Handles.ArrowHandleCap(110, pos, rot, 1f, t, new Vector3(2.5f, 0f, 0f)), offsetPoint, missPos);

                    // Without coneOffset, the same offset point must not pick the arrow.
                    Event.current = new Event { type = EventType.Layout, mousePosition = offsetPoint };
                    Handles.SetCamera(cam);
                    HandleUtility.BeginHandles();
                    Handles.SetCamera(cam);
                    Handles.ArrowHandleCap(111, pos, rot, 1f, EventType.Layout, Vector3.zero);
                    Assert.Equal(0, HandleUtility.nearestControl);
                    HandleUtility.EndHandles();
                }
                finally { GUIClip.Pop(); }
            }
            finally
            {
                Handles.matrix = prevMatrix;
                Event.current = prevEvt;
                Camera.Internal_SetCurrent(prevCam);
                Object.DestroyImmediate(go);
                Object.DestroyImmediate(rt);
            }
        }

        [Fact]
        public void DistanceToPolyLineLoopAndCustomPickDistanceAndEmptyClosestPoint()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            using var engine = Unbound.Runtime.MainThreadCheck.Engine();
            var prevEvt = Event.current;
            var prevCam = Camera.current;
            var prevMatrix = Handles.matrix;
            var rt = new RenderTexture(320, 180, 16, RenderTextureFormat.ARGB32);
            var go = new GameObject("polyCam");
            var cam = go.AddComponent<Camera>();
            cam.transform.SetPositionAndRotation(new Vector3(0, 0, -10), Quaternion.identity);
            cam.fieldOfView = 60f;
            cam.nearClipPlane = 0.3f;
            cam.farClipPlane = 100f;
            cam.targetTexture = rt;
            try
            {
                Handles.matrix = Matrix4x4.identity;
                // ClosestPointToPolyLine indexes vertices before reading Event.current.
                Event.current = null;
                Assert.Throws<IndexOutOfRangeException>(() => HandleUtility.ClosestPointToPolyLine(Array.Empty<Vector3>()));

                // DistanceToPolyLine(points, loop, out index): midpoint of closing edge (tri[2] -> tri[0]).
                var tri = new[] { new Vector3(-2, -2, 0), new Vector3(2, -2, 0), new Vector3(0, 2, 0) };
                GUIClip.Push(new Rect(0, 0, 320, 180), Vector2.zero, Vector2.zero, false);
                try
                {
                    var closingMid = HandleUtility.WorldToGUIPointWithDepth(cam, new Vector3(-1, 0, 0));
                    Event.current = new Event { type = EventType.Layout, mousePosition = new Vector2(closingMid.x, closingMid.y) };
                    Handles.SetCamera(cam);

                    float closedDist = HandleUtility.DistanceToPolyLine(tri, loop: true, out int closedIdx);
                    Assert.Equal(2, closedIdx);
                    Assert.True(closedDist < 1e-3f, $"Expected near-zero distance on closing edge, got {closedDist}");

                    float openDist = HandleUtility.DistanceToPolyLine(tri, loop: false, out int openIdx);
                    Assert.NotEqual(2, openIdx);
                    Assert.True(openDist > 5f, $"Expected > 5px distance without loop, got {openDist}");

                    // s_CustomPickDistance clamps distances in (kPickDistance, s_CustomPickDistance) to kPickDistance and resets on BeginHandles.
                    HandleUtility.BeginHandles();
                    HandleUtility.s_CustomPickDistance = 12f;
                    HandleUtility.AddControl(99, 8f);
                    Assert.Equal(99, HandleUtility.nearestControl);
                    HandleUtility.EndHandles();

                    HandleUtility.BeginHandles();
                    Assert.Equal(HandleUtility.kPickDistance, HandleUtility.s_CustomPickDistance);
                    HandleUtility.AddControl(99, 8f);
                    Assert.Equal(0, HandleUtility.nearestControl);
                    HandleUtility.EndHandles();
                }
                finally { GUIClip.Pop(); }
            }
            finally
            {
                Handles.matrix = prevMatrix;
                Event.current = prevEvt;
                Camera.Internal_SetCurrent(prevCam);
                Object.DestroyImmediate(go);
                Object.DestroyImmediate(rt);
            }
        }
    }
}
