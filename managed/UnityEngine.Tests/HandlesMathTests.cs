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

        [SelectionBase]
        sealed class TestSelectionBase : MonoBehaviour { }

        [Fact]
        public void VisualHandlesAndPickingGateOnUnmeasuredRelease()
        {
            using var release = TestRelease.Pin(TestRelease.Unmeasured);
            using var engine = Unbound.Runtime.MainThreadCheck.Engine();
            var prevEvt = Event.current;
            try
            {
                Event.current = new Event { type = EventType.Repaint };
                Assert.Null(HandleUtility.handleMaterial);
                HandleUtility.ApplyWireMaterial();
                HandleUtility.ApplyDottedWireMaterial();
                Assert.Null(HandleUtility.PickGameObject(Vector2.zero, out int matIdx));
                Assert.Equal(0, matIdx);
                Assert.Empty(HandleUtility.PickRectObjects(new Rect(0, 0, 10, 10)));
                Assert.False(HandleUtility.FindNearestVertex(Vector2.zero, out Vector3 v, out GameObject go));
                Assert.Equal(Vector3.zero, v);
                Assert.Null(go);
                var obj = new GameObject("UnmeasuredPickTarget");
                try
                {
                    Assert.Null(HandleUtility.FindSelectionBaseForPicking(obj));
                    Assert.Null(HandleUtility.FindSelectionBaseForPicking(obj.transform));
                }
                finally { Object.DestroyImmediate(obj); }
                // Draw calls report ignored without throwing on unmeasured release.
                Handles.DrawLine(Vector3.zero, Vector3.one, 3f);
                Handles.CubeHandleCap(1, Vector3.zero, Quaternion.identity, 1f, EventType.Repaint);
            }
            finally { Event.current = prevEvt; }
        }

        [Fact]
        public void FindSelectionBaseAndNearestVertexRespectHierarchyAndVisibility()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            using var engine = Unbound.Runtime.MainThreadCheck.Engine();
            var prevEvt = Event.current;
            var prevCam = Camera.current;
            var prevMatrix = Handles.matrix;
            var prevClip = GUIClip.Save();
            var rt = new RenderTexture(128, 128, 16, RenderTextureFormat.ARGB32);
            var camGo = new GameObject("VertexCam");
            var cam = camGo.AddComponent<Camera>();
            cam.transform.SetPositionAndRotation(new Vector3(0, 0, -5), Quaternion.identity);
            cam.fieldOfView = 60f;
            cam.nearClipPlane = 0.1f;
            cam.farClipPlane = 100f;
            cam.targetTexture = rt;

            var parent = new GameObject("BaseParent");
            parent.AddComponent<TestSelectionBase>();
            var child = new GameObject("BaseChild");
            child.transform.SetParent(parent.transform, false);
            var mf = child.AddComponent<MeshFilter>();
            var mr = child.AddComponent<MeshRenderer>();
            var mesh = new Mesh { vertices = new[] { new Vector3(-1f, 0f, 0f), new Vector3(1f, 0f, 0f) }, triangles = new[] { 0, 1, 0 } };
            mesh.RecalculateBounds();
            mf.sharedMesh = mesh;

            var other = new GameObject("OtherVertex");
            other.transform.position = new Vector3(0f, 1.5f, 0f);
            var mf2 = other.AddComponent<MeshFilter>();
            var mr2 = other.AddComponent<MeshRenderer>();
            var mesh2 = new Mesh { vertices = new[] { Vector3.zero }, triangles = new[] { 0, 0, 0 } };
            mesh2.RecalculateBounds();
            mf2.sharedMesh = mesh2;

            try
            {
                Assert.Same(parent, HandleUtility.FindSelectionBaseForPicking(child));
                Assert.Same(parent, HandleUtility.FindSelectionBaseForPicking(child.transform));
                Assert.Null(HandleUtility.FindSelectionBaseForPicking(other));
                Assert.Null(HandleUtility.FindSelectionBaseForPicking((GameObject)null));

                // Picking-disabled [SelectionBase] ancestor is skipped.
                SceneVisibilityManager.instance.DisablePicking(parent, false);
                try
                {
                    Assert.Null(HandleUtility.FindSelectionBaseForPicking(child));
                }
                finally { SceneVisibilityManager.instance.EnablePicking(parent, false); }

                Handles.matrix = Matrix4x4.identity;
                GUIClip.BeginContainer(Vector2.zero, new Rect(0, 0, 128, 128));
                try
                {
                    Event.current = new Event { type = EventType.Repaint };
                    Handles.SetCamera(new Rect(0, 0, 128, 128), cam);
                    Vector2 targetGui = HandleUtility.WorldToGUIPoint(new Vector3(1f, 0f, 0f));

                    Assert.True(HandleUtility.FindNearestVertex(targetGui, new[] { child.transform, other.transform }, null, out Vector3 v1, out GameObject go1));
                    Assert.Same(child, go1);
                    Assert.True(Vector3.Distance(new Vector3(1f, 0f, 0f), v1) < 1e-4f);

                    Assert.True(HandleUtility.FindNearestVertex(targetGui, new[] { child.transform, other.transform }, new[] { child.transform }, out Vector3 v2, out GameObject go2));
                    Assert.Same(other, go2);
                    Assert.True(Vector3.Distance(new Vector3(0f, 1.5f, 0f), v2) < 1e-4f);

                    var prevIgnore = HandleUtility.ignoreRaySnapObjects;
                    HandleUtility.ignoreRaySnapObjects = new[] { child.transform };
                    try
                    {
                        Assert.True(HandleUtility.FindNearestVertex(targetGui, new[] { child.transform, other.transform }, out Vector3 vIgnore, out GameObject goIgnore));
                        Assert.Same(other, goIgnore);
                        Assert.True(Vector3.Distance(new Vector3(0f, 1.5f, 0f), vIgnore) < 1e-4f);
                    }
                    finally { HandleUtility.ignoreRaySnapObjects = prevIgnore; }

                    SceneVisibilityManager.instance.DisablePicking(child, false);
                    try
                    {
                        Assert.True(HandleUtility.FindNearestVertex(targetGui, new[] { child.transform, other.transform }, null, out Vector3 v3, out GameObject go3));
                        Assert.Same(other, go3);
                    }
                    finally { SceneVisibilityManager.instance.EnablePicking(child, false); }

                    Assert.False(HandleUtility.FindNearestVertex(targetGui, Array.Empty<Transform>(), null, out _, out _));

                    // Non-readable mesh (isReadable == false) still snaps and rect-picks without error logs.
                    var prevLog = Debug.unityLogger.logHandler;
                    var readCapture = new Capture();
                    Debug.unityLogger.logHandler = readCapture;
                    mesh.UploadMeshData(markNoLongerReadable: true);
                    try
                    {
                        Assert.False(mesh.isReadable);
                        Assert.True(HandleUtility.FindNearestVertex(targetGui, new[] { child.transform }, null, out Vector3 nrV, out GameObject nrGo));
                        Assert.Same(child, nrGo);
                        Assert.True(Vector3.Distance(new Vector3(1f, 0f, 0f), nrV) < 1e-4f);
                        var nrRect = HandleUtility.PickRectObjects(new Rect(0, 0, 128, 128), true);
                        Assert.Contains(child, nrRect);
                        Assert.Empty(readCapture.Lines);
                    }
                    finally { Debug.unityLogger.logHandler = prevLog; }

                    // Non-zero cam.pixelRect.y and active GUI group: FindNearestVertex uses cam.pixelRect.yMax - PointsToPixels(guiPoint).y without GUIClip.Unclip.
                    // Querying `other`'s (0, 1.5, 0) vertex discriminates the formula: fixed code picks `other` (d^2 = 0 vs 1597),
                    // whereas GUIPointToScreenPixels would unclip +50/+30 and pick `child` instead.
                    var prevPixelRect = cam.pixelRect;
                    cam.pixelRect = new Rect(0f, 50f, 128f, 128f);
                    GUIClip.Push(new Rect(50f, 30f, 128f, 128f), Vector2.zero, Vector2.zero, false);
                    try
                    {
                        Vector3 spOther = cam.WorldToScreenPoint(new Vector3(0f, 1.5f, 0f));
                        Vector2 rawGui = new Vector2(spOther.x, cam.pixelRect.yMax - spOther.y);
                        Assert.True(HandleUtility.FindNearestVertex(rawGui, new[] { child.transform, other.transform }, null, out Vector3 pv, out GameObject pgo));
                        Assert.Same(other, pgo);
                        Assert.True(Vector3.Distance(new Vector3(0f, 1.5f, 0f), pv) < 1e-4f);
                    }
                    finally
                    {
                        GUIClip.Pop();
                        cam.pixelRect = prevPixelRect;
                    }

                    // PickRectObjects includes renderers without depth occlusion and camera gizmos,
                    // does not resolve [SelectionBase] for non-prefabs, and respects visibility.
                    var pickedAll = HandleUtility.PickRectObjects(new Rect(0, 0, 128, 128), true);
                    Assert.Contains(child, pickedAll);
                    Assert.Contains(other, pickedAll);
                    Assert.Contains(camGo, pickedAll);
                    Assert.DoesNotContain(parent, pickedAll);
                    Assert.Empty(HandleUtility.PickRectObjects(new Rect(10, 10, 0, 10), true));

                    SceneVisibilityManager.instance.DisablePicking(other, false);
                    try
                    {
                        var pickedFiltered = HandleUtility.PickRectObjects(new Rect(0, 0, 128, 128), true);
                        Assert.DoesNotContain(other, pickedFiltered);
                    }
                    finally { SceneVisibilityManager.instance.EnablePicking(other, false); }

                    // PickRectObjects frustum-culls objects beyond farClipPlane and rejects diagonal meshes outside the rect.
                    var farGo = new GameObject("FarClipped");
                    farGo.transform.position = new Vector3(0f, 0f, 200f);
                    var farMf = farGo.AddComponent<MeshFilter>();
                    var farMr = farGo.AddComponent<MeshRenderer>();
                    farMf.sharedMesh = mesh2;
                    var diagGo = new GameObject("Diag");
                    var diagMf = diagGo.AddComponent<MeshFilter>();
                    var diagMr = diagGo.AddComponent<MeshRenderer>();
                    var diagMesh = new Mesh
                    {
                        vertices = new[] { new Vector3(-2.5f, -2.5f, 0f), new Vector3(2.5f, 2.5f, 0f), new Vector3(2.4f, 2.5f, 0f) },
                        triangles = new[] { 0, 1, 2 },
                    };
                    diagMesh.RecalculateBounds();
                    diagMf.sharedMesh = diagMesh;
                    try
                    {
                        var pickedWithFar = HandleUtility.PickRectObjects(new Rect(0, 0, 128, 128), true);
                        Assert.DoesNotContain(farGo, pickedWithFar);
                        var pickedCorner = HandleUtility.PickRectObjects(new Rect(0, 0, 16, 16), true);
                        Assert.DoesNotContain(diagGo, pickedCorner);
                    }
                    finally
                    {
                        Object.DestroyImmediate(farGo);
                        Object.DestroyImmediate(diagGo);
                        Object.DestroyImmediate(diagMesh);
                    }

                    // FindNearestVertex has no 50px radius cutoff in Unity 6000.0.71f1 (matches handlesvisual vertex.farMiss).
                    Assert.True(HandleUtility.FindNearestVertex(new Vector2(2f, 2f), new[] { child.transform }, null, out _, out GameObject farSnapGo));
                    Assert.Same(child, farSnapGo);
                }
                finally { GUIClip.Restore(prevClip); }
            }
            finally
            {
                Handles.matrix = prevMatrix;
                Event.current = prevEvt;
                Camera.Internal_SetCurrent(prevCam);
                Object.DestroyImmediate(mesh);
                Object.DestroyImmediate(mesh2);
                Object.DestroyImmediate(parent);
                Object.DestroyImmediate(other);
                Object.DestroyImmediate(camGo);
                Object.DestroyImmediate(rt);
            }
        }

        [Fact]
        public void VisualHandlesUnmeasuredFamilyAndEdgeInputs()
        {
            var prevEvt = Event.current;
            var prevHandler = Debug.unityLogger.logHandler;
            var capture = new Capture();
            Debug.unityLogger.logHandler = capture;
            string[] keys =
            {
                "UnityEditor.HandleUtility.handleMaterial",
                "UnityEditor.HandleUtility.PickGameObject",
                "UnityEditor.HandleUtility.PickRectObjects",
                "UnityEditor.HandleUtility.FindNearestVertex",
                "UnityEditor.HandleUtility.FindSelectionBaseForPicking",
            };
            foreach (var k in keys) Unbound.Runtime.Stubs.Forget(k);
            try
            {
                using (TestRelease.Pin(TestRelease.Unmeasured))
                {
                    Assert.Null(HandleUtility.handleMaterial);
                    Assert.Null(HandleUtility.PickGameObject(Vector2.zero, false));
                    Assert.Empty(HandleUtility.PickRectObjects(new Rect(0, 0, 10, 10)));
                    Assert.False(HandleUtility.FindNearestVertex(Vector2.zero, out _));
                    Assert.Null(HandleUtility.FindSelectionBaseForPicking((GameObject)null));
                    foreach (var k in keys)
                        Assert.Contains(capture.Lines, l => l.Contains(k));
                }

                using (TestRelease.Pin(TestRelease.Measured))
                {
                    // Direct validation helper coverage for degenerate, -1 sentinel, & short-colors AA polyline inputs.
                    capture.Lines.Clear();
                    Assert.False(Handles.ValidateAAPolyLineInputs(null, null, 2, out _));
                    Assert.True(Handles.ValidateAAPolyLineInputs(new[] { Vector3.zero, Vector3.right }, null, -1, out int allN));
                    Assert.Equal(2, allN);
                    Assert.False(Handles.ValidateAAPolyLineInputs(new[] { Vector3.zero, Vector3.right }, null, -2, out _));
                    Assert.False(Handles.ValidateAAPolyLineInputs(new[] { Vector3.zero, Vector3.right }, null, 1, out _));
                    Assert.False(Handles.ValidateAAPolyLineInputs(new[] { Vector3.zero, Vector3.right }, new[] { Color.red }, 2, out _));
                    Assert.Contains(capture.Lines, l => l.Contains("Colors array must be of equal of greater length to points array."));
                    Assert.True(Handles.ValidateAAPolyLineInputs(new[] { Vector3.zero, Vector3.right }, new[] { Color.red, Color.blue }, 2, out int validN));
                    Assert.Equal(2, validN);

                    // Null Camera.current throws NullReferenceException in PickGameObject, PickRectObjects, and FindNearestVertex.
                    var prevCam = Camera.current;
                    Camera.Internal_SetCurrent(null);
                    try
                    {
                        Assert.Throws<NullReferenceException>(() => HandleUtility.PickGameObject(Vector2.zero, false));
                        Assert.Throws<NullReferenceException>(() => HandleUtility.PickRectObjects(new Rect(0f, 0f, 10f, 10f)));
                        Assert.Throws<NullReferenceException>(() => HandleUtility.FindNearestVertex(Vector2.zero, out _));
                    }
                    finally { Camera.Internal_SetCurrent(prevCam); }

                    // Coincident consecutive vertices must NOT produce a 2x miter spike.
                    Vector2 pRight = new Vector2(0f, -1f);
                    Vector2 offLeadingZero = Handles.ComputeMiterOffset(Vector2.zero, false, pRight, true, 3f, out bool b0);
                    Assert.False(b0);
                    Assert.True(Vector2.Distance(new Vector2(0f, -3f), offLeadingZero) < 1e-5f);
                    Vector2 offTrailingZero = Handles.ComputeMiterOffset(pRight, true, Vector2.zero, false, 3f, out bool b1);
                    Assert.False(b1);
                    Assert.True(Vector2.Distance(new Vector2(0f, -3f), offTrailingZero) < 1e-5f);
                    Vector2 offBothZero = Handles.ComputeMiterOffset(Vector2.zero, false, Vector2.zero, false, 3f, out bool b2);
                    Assert.False(b2);
                    Assert.Equal(Vector2.zero, offBothZero);

                    // Non-Repaint and degenerate inputs must not throw.
                    Event.current = new Event { type = EventType.Layout };
                    Handles.DrawAAPolyLine((Vector3[])null);
                    Handles.DrawAAPolyLine(2f, -1, new[] { Vector3.zero, Vector3.right });
                    Handles.DrawAAPolyLine(2f, new[] { Color.red }, new[] { Vector3.zero, Vector3.right });
                    Handles.DrawAAConvexPolygon(null);
                    Handles.DrawAAConvexPolygon(Vector3.zero, Vector3.right);
                }
            }
            finally
            {
                foreach (var k in keys) Unbound.Runtime.Stubs.Forget(k);
                Debug.unityLogger.logHandler = prevHandler;
                Event.current = prevEvt;
            }
        }

        [Fact]
        public void PickRectObjectsOrthoGizmoDepthEmptyAndNonMeshRenderersAndPartialOverlap()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            using var engine = Unbound.Runtime.MainThreadCheck.Engine();
            var prevCam = Camera.current;
            var prevHandler = Debug.unityLogger.logHandler;
            var prevPpp = GUIUtility.pixelsPerPoint;
            var capture = new Capture();
            Debug.unityLogger.logHandler = capture;
            string[] ignoredKeys =
            {
                "HandleUtility.PickRectObjects.LineRenderer",
                "HandleUtility.PickRectObjects.Orthographic",
                "HandleUtility.PickGameObject.PixelsPerPoint",
                "HandleUtility.PickRectObjects.PixelsPerPoint",
                "HandleUtility.FindNearestVertex.PixelsPerPoint",
                "HandleUtility.PickGameObject.MeshRenderer",
                "HandleUtility.PickGameObject.LineRenderer",
            };
            foreach (var k in ignoredKeys) Unbound.Runtime.Stubs.Forget(k);

            var rt = new RenderTexture(128, 128, 16, RenderTextureFormat.ARGB32);
            var camGo = new GameObject("OrthoPickCam");
            var cam = camGo.AddComponent<Camera>();
            cam.orthographic = true;
            cam.orthographicSize = 5f;
            cam.nearClipPlane = 0.1f;
            cam.farClipPlane = 100f;
            cam.transform.SetPositionAndRotation(new Vector3(0f, 0f, -5f), Quaternion.identity);
            cam.targetTexture = rt;

            var inRangeLight = new GameObject("InRangeLight");
            inRangeLight.AddComponent<Light>();
            inRangeLight.transform.position = new Vector3(0f, 0f, 0f);

            var behindLight = new GameObject("BehindLight");
            behindLight.AddComponent<Light>();
            behindLight.transform.position = new Vector3(0f, 0f, -50f);

            var farLight = new GameObject("FarLight");
            farLight.AddComponent<Light>();
            farLight.transform.position = new Vector3(0f, 0f, 200f);

            var emptyMr = new GameObject("EmptyMR");
            var emptyMrComp = emptyMr.AddComponent<MeshRenderer>();
            emptyMr.transform.position = Vector3.zero;

            var nullMeshGo = new GameObject("NullMeshMR");
            nullMeshGo.AddComponent<MeshFilter>();
            var nullMeshMr = nullMeshGo.AddComponent<MeshRenderer>();

            var lineGo = new GameObject("LineOnly");
            var lr = lineGo.AddComponent<LineRenderer>();
            lr.positionCount = 2;
            lr.SetPosition(0, Vector3.zero);
            lr.SetPosition(1, Vector3.right);

            var wideGo = new GameObject("WideQuad");
            var mf = wideGo.AddComponent<MeshFilter>();
            var mr = wideGo.AddComponent<MeshRenderer>();
            var quad = new Mesh();
            quad.vertices = new[] { new Vector3(-2f, -1f, 0f), new Vector3(2f, -1f, 0f), new Vector3(2f, 1f, 0f), new Vector3(-2f, 1f, 0f) };
            quad.triangles = new[] { 0, 1, 2, 0, 2, 3 };
            quad.RecalculateBounds();
            mf.sharedMesh = quad;

            var behindQuadGo = new GameObject("BehindQuad");
            behindQuadGo.AddComponent<MeshFilter>().sharedMesh = quad;
            behindQuadGo.AddComponent<MeshRenderer>();
            behindQuadGo.transform.position = new Vector3(0f, 0f, -15f); // vp.z = -10 (< 0.1, >= -50)
            try
            {
                Camera.Internal_SetCurrent(cam);
                var all = HandleUtility.PickRectObjects(new Rect(0f, 0f, 128f, 128f));
                Assert.Contains(inRangeLight, all);
                Assert.DoesNotContain(behindLight, all);
                Assert.DoesNotContain(behindQuadGo, all);
                Assert.DoesNotContain(farLight, all);
                Assert.DoesNotContain(emptyMr, all);
                Assert.DoesNotContain(lineGo, all);
                Assert.Contains(wideGo, all);
                Assert.Contains(capture.Lines, l => l.Contains("HandleUtility.PickRectObjects.LineRenderer"));
                Assert.Contains(capture.Lines, l => l.Contains("HandleUtility.PickRectObjects.Orthographic"));

                // Orthographic negative nearClipPlane includes both gizmos and meshes at vp.z in [nearClipPlane, 0).
                cam.nearClipPlane = -50f;
                behindLight.transform.position = new Vector3(0f, 0f, -15f); // vp.z = -10 >= -50
                var negNear = HandleUtility.PickRectObjects(new Rect(0f, 0f, 128f, 128f));
                Assert.Contains(behindLight, negNear);
                Assert.Contains(behindQuadGo, negNear);
                cam.nearClipPlane = 0.1f;

                // Partial overlap: left half rect covers x in [-5, 0), splitting wideGo [-2, 2].
                var half = HandleUtility.PickRectObjects(new Rect(0f, 0f, 64f, 128f));
                Assert.DoesNotContain(wideGo, half);

                // PickGameObject mesh dispatch: empty/null-mesh MeshRenderer skips silently, LineRenderer logs Stubs.Ignored.
                capture.Lines.Clear();
                Assert.Null(HandleUtility.ResolvePickGameObjectMesh(emptyMrComp));
                Assert.Null(HandleUtility.ResolvePickGameObjectMesh(nullMeshMr));
                Assert.Same(quad, HandleUtility.ResolvePickGameObjectMesh(mr));
                Assert.DoesNotContain(capture.Lines, l => l.Contains("HandleUtility.PickGameObject.MeshRenderer"));
                Assert.Null(HandleUtility.ResolvePickGameObjectMesh(lr));
                Assert.Contains(capture.Lines, l => l.Contains("HandleUtility.PickGameObject.LineRenderer"));

                // HiDPI pixelsPerPoint != 1f emits Stubs.Ignored on PickGameObject, PickRectObjects, and FindNearestVertex.
                capture.Lines.Clear();
                GUIUtility.pixelsPerPoint = 2f;
                HandleUtility.PickGameObject(Vector2.zero, false);
                HandleUtility.PickRectObjects(new Rect(0f, 0f, 10f, 10f));
                HandleUtility.FindNearestVertex(Vector2.zero, out _);
                Assert.Contains(capture.Lines, l => l.Contains("HandleUtility.PickGameObject.PixelsPerPoint"));
                Assert.Contains(capture.Lines, l => l.Contains("HandleUtility.PickRectObjects.PixelsPerPoint"));
                Assert.Contains(capture.Lines, l => l.Contains("HandleUtility.FindNearestVertex.PixelsPerPoint"));
            }
            finally
            {
                GUIUtility.pixelsPerPoint = prevPpp;
                Camera.Internal_SetCurrent(prevCam);
                Debug.unityLogger.logHandler = prevHandler;
                foreach (var k in ignoredKeys) Unbound.Runtime.Stubs.Forget(k);
                Object.DestroyImmediate(quad);
                Object.DestroyImmediate(behindQuadGo);
                Object.DestroyImmediate(wideGo);
                Object.DestroyImmediate(lineGo);
                Object.DestroyImmediate(nullMeshGo);
                Object.DestroyImmediate(emptyMr);
                Object.DestroyImmediate(farLight);
                Object.DestroyImmediate(behindLight);
                Object.DestroyImmediate(inRangeLight);
                Object.DestroyImmediate(camGo);
                Object.DestroyImmediate(rt);
            }
        }
    }
}
