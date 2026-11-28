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
    }
}
