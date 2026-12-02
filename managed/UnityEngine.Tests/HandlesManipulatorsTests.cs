using System;
using System.Collections.Generic;
using System.Reflection;
using UnityEditor;
using UnityEditorInternal;
using UnityEngine;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("EditorState")]
    public sealed class HandlesManipulatorsTests : IDisposable
    {
        static readonly FieldInfo MainThread = typeof(Unbound.Runtime.PlayerLoopDriver).GetField("s_MainThreadId", BindingFlags.Static | BindingFlags.NonPublic);
        readonly object m_PrevMainThread = MainThread.GetValue(null);
        readonly Camera m_PrevCam = Camera.current;
        readonly Event m_PrevEvt = Event.current;
        readonly Matrix4x4 m_PrevMatrix = Handles.matrix;
        readonly Color m_PrevColor = Handles.color;
        readonly bool m_PrevLighting = Handles.lighting;
        readonly int m_PrevHot = GUIUtility.hotControl;
        readonly bool m_PrevChanged = GUI.changed;
        readonly bool m_PrevEnabled = GUI.enabled;
        readonly bool m_PrevSnap = EditorSnapSettings.snapEnabled;
        readonly bool m_PrevGridSnap = EditorSnapSettings.gridSnapEnabled;

        public HandlesManipulatorsTests() => MainThread.SetValue(null, Environment.CurrentManagedThreadId);

        public void Dispose()
        {
            EditorSnapSettings.snapEnabled = m_PrevSnap;
            EditorSnapSettings.gridSnapEnabled = m_PrevGridSnap;
            GUI.enabled = m_PrevEnabled;
            GUI.changed = m_PrevChanged;
            GUIUtility.hotControl = m_PrevHot;
            Handles.lighting = m_PrevLighting;
            Handles.color = m_PrevColor;
            Handles.matrix = m_PrevMatrix;
            Event.current = m_PrevEvt;
            Camera.Internal_SetCurrent(m_PrevCam);
            MainThread.SetValue(null, m_PrevMainThread);
        }

        sealed class LogCapture : ILogHandler
        {
            public readonly List<string> Lines = new();
            public void LogFormat(LogType logType, Object context, string format, params object[] args) =>
                Lines.Add(string.Format(format, args));
            public void LogException(Exception exception, Object context) => Lines.Add(exception.ToString());
        }

        static (Camera cam, GameObject go, RenderTexture rt) CreateCamera(bool ortho = false)
        {
            var rt = new RenderTexture(320, 180, 16, RenderTextureFormat.ARGB32);
            var go = new GameObject(ortho ? "OrthoManipCam" : "PerspManipCam");
            var cam = go.AddComponent<Camera>();
            cam.transform.SetPositionAndRotation(new Vector3(0f, 0f, -10f), Quaternion.identity);
            cam.orthographic = ortho;
            if (ortho) cam.orthographicSize = 5f;
            else cam.fieldOfView = 60f;
            cam.nearClipPlane = 0.3f;
            cam.farClipPlane = 1000f;
            cam.targetTexture = rt;
            return (cam, go, rt);
        }

        static Event MakeMouse(EventType type, Vector2 pos, Vector2 delta = default, int button = 0, EventModifiers mods = EventModifiers.None) =>
            new Event { type = type, mousePosition = pos, delta = delta, button = button, modifiers = mods };

        static void BeginStep(Event evt, Camera cam)
        {
            Event.current = evt;
            Handles.matrix = Matrix4x4.identity;
            Handles.color = Color.white;
            HandleUtility.BeginHandles();
            Handles.SetCamera(cam);
        }

        static void EndStep()
        {
            HandleUtility.EndHandles();
            Handles.Internal_SetCurrentCamera(null);
        }

        [Fact]
        public void HelperConstantsAxisColorsFadeAndCameraViewMatchMeasured6000_0()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            using var engine = Unbound.Runtime.MainThreadCheck.Engine();

            Assert.Equal(new Color(0.5f, 0.5f, 0.5f, 0f), Handles.staticColor);
            Assert.Equal(0.6f, Handles.staticBlend, 5);
            Assert.Equal(0.2f, Handles.backfaceAlphaMultiplier, 5);
            Assert.Equal(new Color(1f, 1f, 1f, 1.33f), Handles.s_HoverIntensity);
            Assert.Equal(1f, Handles.s_HoverExtraThickness, 5);
            Assert.Equal(1.05f, Handles.s_HoverExtraScale, 5);
            Assert.Equal(0.6f, Handles.kCameraViewThreshold, 5);
            Assert.Equal(new Color(0.5f, 0.5f, 0.5f, 0.5f), Handles.s_DisabledHandleColor);

            Assert.Equal(Handles.xAxisColor, Handles.GetColorByAxis(0));
            Assert.Equal(Handles.yAxisColor, Handles.GetColorByAxis(1));
            Assert.Equal(Handles.zAxisColor, Handles.GetColorByAxis(2));
            Assert.Throws<IndexOutOfRangeException>(() => Handles.GetColorByAxis(3));
            Assert.Throws<IndexOutOfRangeException>(() => Handles.GetColorByAxis(-1));

            Handles.color = new Color(0.4f, 0.6f, 0.8f, 0.5f);
            Handles.lighting = true;
            Assert.Equal(0.75f, Handles.realHandleColor.a, 5);
            Handles.lighting = false;
            Assert.Equal(0.25f, Handles.realHandleColor.a, 5);

            float prevLen = Handles.handleLength;
            bool prevProp = Handles.proportionalScale;
            try
            {
                Handles.handleLength = 3.25f;
                Handles.proportionalScale = true;
                Assert.Equal(3.25f, Handles.handleLength, 5);
                Assert.True(Handles.proportionalScale);
            }
            finally
            {
                Handles.handleLength = prevLen;
                Handles.proportionalScale = prevProp;
            }

            Assert.Equal(1f, Handles.GetCameraViewLerpForWorldAxis(Vector3.forward, Vector3.forward), 5);
            Assert.Equal(0f, Handles.GetCameraViewLerpForWorldAxis(Vector3.forward, Vector3.right), 5);
            Assert.Equal(0f, Handles.GetCameraViewLerpForWorldAxis(Vector3.forward, new Vector3(0f, 0.5f, 0.8660254f)), 5);
            Assert.InRange(Handles.GetCameraViewLerpForWorldAxis(Vector3.forward, new Vector3(0f, 0.3f, 0.9539392f)), 0.7988f, 0.7991f);
            Assert.Equal(1f, Handles.GetCameraViewLerpForWorldAxis(Vector3.forward, new Vector3(0f, 0.1f, 0.9949874f)), 5);

            Assert.Throws<NullReferenceException>(() => Handles.GetCameraViewFrom(Vector3.zero, Matrix4x4.identity));

            var (persp, perspGo, perspRt) = CreateCamera(false);
            var (ortho, orthoGo, orthoRt) = CreateCamera(true);
            try
            {
                Camera.Internal_SetCurrent(persp);
                Assert.Equal(Vector3.forward, Handles.GetCameraViewFrom(Vector3.zero, Matrix4x4.identity));
                Camera.Internal_SetCurrent(ortho);
                Assert.Equal(Vector3.forward, Handles.GetCameraViewFrom(new Vector3(2f, 1f, 0f), Matrix4x4.identity));
            }
            finally
            {
                Object.DestroyImmediate(perspGo);
                Object.DestroyImmediate(perspRt);
                Object.DestroyImmediate(orthoGo);
                Object.DestroyImmediate(orthoRt);
            }

            // GetFadedAxisColor fades all channels linearly by (1 - fade), and skips fade when hot.
            GUIUtility.hotControl = 0;
            Assert.Equal(new Color(0.5f, 0f, 0f, 0.5f), Handles.GetFadedAxisColor(Color.red, 0.5f, 999));
            Assert.Equal(Color.red, Handles.GetFadedAxisColor(Color.red, 0f, 999));
            GUIUtility.hotControl = 999;
            Assert.Equal(Color.red, Handles.GetFadedAxisColor(Color.red, 0.5f, 999));
            GUIUtility.hotControl = 0;

            // SetupHandleColor sets selectedColor when hot and preserves prevColor & thickness.
            Event.current = MakeMouse(EventType.Repaint, new Vector2(10f, 10f));
            Handles.color = Color.red;
            GUIUtility.hotControl = 777;
            Handles.SetupHandleColor(777, Event.current, out Color prevOut, out float thickness);
            Assert.Equal(Color.red, prevOut);
            Assert.Equal(Handles.selectedColor, Handles.color);
            Assert.Equal(Handles.lineThickness, thickness, 5);
        }

        [Fact]
        public void CalcParamAndPositionOnConstraintMatchMeasuredGeometry()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            using var engine = Unbound.Runtime.MainThreadCheck.Engine();

            Assert.Throws<NullReferenceException>(() =>
                HandleUtility.CalcParamOnConstraint(null, new Vector2(160f, 90f), Vector3.zero, Vector3.right, out _));
            Assert.Throws<NullReferenceException>(() =>
                HandleUtility.CalcPositionOnConstraint(null, new Vector2(160f, 90f), Vector3.zero, Vector3.right, out _));

            var (persp, perspGo, perspRt) = CreateCamera(false);
            GUIClip.Push(new Rect(0f, 0f, 320f, 180f), Vector2.zero, Vector2.zero, false);
            try
            {
                BeginStep(MakeMouse(EventType.Layout, new Vector2(160f, 90f)), persp);
                Assert.True(HandleUtility.CalcParamOnConstraint(persp, new Vector2(160f, 90f), Vector3.zero, Vector3.right, out float t0));
                Assert.Equal(0f, t0, 4);
                Assert.True(HandleUtility.CalcPositionOnConstraint(persp, new Vector2(200f, 90f), Vector3.zero, Vector3.right, out Vector3 p1));
                Assert.InRange(p1.x, 2.565f, 2.567f);
                Assert.False(HandleUtility.CalcParamOnConstraint(persp, new Vector2(160f, 90f), Vector3.zero, Vector3.forward, out _));
                Assert.False(HandleUtility.CalcParamOnConstraint(persp, new Vector2(160f, 90f), Vector3.zero, Vector3.zero, out _));
                EndStep();
            }
            finally
            {
                GUIClip.Pop();
                Object.DestroyImmediate(perspGo);
                Object.DestroyImmediate(perspRt);
            }
        }

        [Fact]
        public void ButtonSliderSlider2DFreeMoveDiscFreeRotateScaleManipulatorsWorkEndToEnd()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            using var engine = Unbound.Runtime.MainThreadCheck.Engine();

            EditorSnapSettings.snapEnabled = false;
            EditorSnapSettings.gridSnapEnabled = false;
            var (persp, perspGo, perspRt) = CreateCamera(false);
            GUIClip.Push(new Rect(0f, 0f, 320f, 180f), Vector2.zero, Vector2.zero, false);
            try
            {
                var centerGui = HandleUtility.WorldToGUIPointWithDepth(persp, Vector3.zero);
                var cMouse = new Vector2(centerGui.x, centerGui.y);

                // Button: click & release on button returns true; release off-target returns false
                const int btnId = 31001;
                GUIUtility.hotControl = 0;
                BeginStep(MakeMouse(EventType.Layout, cMouse), persp);
                Assert.False(Handles.Button(btnId, Vector3.zero, Quaternion.identity, 1f, 1f, Handles.CubeHandleCap));
                Assert.Equal(btnId, HandleUtility.nearestControl);
                EndStep();
                BeginStep(MakeMouse(EventType.MouseDown, cMouse), persp);
                Assert.False(Handles.Button(btnId, Vector3.zero, Quaternion.identity, 1f, 1f, Handles.CubeHandleCap));
                Assert.Equal(btnId, GUIUtility.hotControl);
                EndStep();
                BeginStep(MakeMouse(EventType.MouseUp, cMouse), persp);
                Assert.True(Handles.Button(btnId, Vector3.zero, Quaternion.identity, 1f, 1f, Handles.CubeHandleCap));
                Assert.Equal(0, GUIUtility.hotControl);
                EndStep();

                // Off-target release clears hotControl and returns false
                BeginStep(MakeMouse(EventType.Layout, cMouse), persp);
                Handles.Button(btnId, Vector3.zero, Quaternion.identity, 1f, 1f, Handles.CubeHandleCap);
                EndStep();
                BeginStep(MakeMouse(EventType.MouseDown, cMouse), persp);
                Handles.Button(btnId, Vector3.zero, Quaternion.identity, 1f, 1f, Handles.CubeHandleCap);
                Assert.Equal(btnId, GUIUtility.hotControl);
                EndStep();
                var farMouse = new Vector2(5f, 5f);
                BeginStep(MakeMouse(EventType.Layout, farMouse), persp);
                Handles.Button(btnId, Vector3.zero, Quaternion.identity, 1f, 1f, Handles.CubeHandleCap);
                Assert.NotEqual(btnId, HandleUtility.nearestControl);
                EndStep();
                BeginStep(MakeMouse(EventType.MouseUp, farMouse), persp);
                Assert.False(Handles.Button(btnId, Vector3.zero, Quaternion.identity, 1f, 1f, Handles.CubeHandleCap));
                Assert.Equal(0, GUIUtility.hotControl);
                EndStep();

                // Slider 1D: drag + snap
                const int sliderId = 31002;
                var xHalf = HandleUtility.WorldToGUIPointWithDepth(persp, new Vector3(0.5f, 0f, 0f));
                var sStart = new Vector2(xHalf.x, xHalf.y);
                var sDrag = sStart + new Vector2(40f, 0f);
                GUIUtility.hotControl = 0;
                GUI.changed = false;
                BeginStep(MakeMouse(EventType.Layout, sStart), persp);
                Handles.Slider(sliderId, Vector3.zero, Vector3.right, 1f, Handles.ArrowHandleCap, 0f);
                Assert.Equal(sliderId, HandleUtility.nearestControl);
                EndStep();
                BeginStep(MakeMouse(EventType.MouseDown, sStart), persp);
                Handles.Slider(sliderId, Vector3.zero, Vector3.right, 1f, Handles.ArrowHandleCap, 0f);
                Assert.Equal(sliderId, GUIUtility.hotControl);
                EndStep();
                BeginStep(MakeMouse(EventType.MouseDrag, sDrag, sDrag - sStart), persp);
                var dragged = Handles.Slider(sliderId, Vector3.zero, Vector3.right, 1f, Handles.ArrowHandleCap, 0f);
                Assert.True(GUI.changed);
                Assert.InRange(dragged.x, 2.565f, 2.567f);
                EndStep();
                var snapMods = Application.platform == RuntimePlatform.OSXEditor ? EventModifiers.Command : EventModifiers.Control;
                BeginStep(MakeMouse(EventType.MouseDrag, sDrag, sDrag - sStart, 0, snapMods), persp);
                var snapped = Handles.Slider(sliderId, Vector3.zero, Vector3.right, 1f, Handles.ArrowHandleCap, 0.5f);
                Assert.Equal(2.5f, snapped.x, 4);
                EndStep();
                BeginStep(MakeMouse(EventType.MouseUp, sDrag), persp);
                Handles.Slider(sliderId, dragged, Vector3.right, 1f, Handles.ArrowHandleCap, 0f);
                Assert.Equal(0, GUIUtility.hotControl);
                EndStep();

                // Slider2D: drag on XY plane
                const int s2dId = 31003;
                var s2Drag = cMouse + new Vector2(30f, -20f);
                GUIUtility.hotControl = 0;
                BeginStep(MakeMouse(EventType.Layout, cMouse), persp);
                Handles.Slider2D(s2dId, Vector3.zero, Vector3.forward, Vector3.right, Vector3.up, 1f, Handles.RectangleHandleCap, Vector2.zero);
                Assert.Equal(s2dId, HandleUtility.nearestControl);
                EndStep();
                BeginStep(MakeMouse(EventType.MouseDown, cMouse), persp);
                Handles.Slider2D(s2dId, Vector3.zero, Vector3.forward, Vector3.right, Vector3.up, 1f, Handles.RectangleHandleCap, Vector2.zero);
                EndStep();
                BeginStep(MakeMouse(EventType.MouseDrag, s2Drag, s2Drag - cMouse), persp);
                var p2 = Handles.Slider2D(s2dId, Vector3.zero, Vector3.forward, Vector3.right, Vector3.up, 1f, Handles.RectangleHandleCap, Vector2.zero);
                Assert.InRange(p2.x, 1.92f, 1.93f);
                Assert.InRange(p2.y, 1.28f, 1.29f);
                EndStep();
                BeginStep(MakeMouse(EventType.MouseUp, s2Drag), persp);
                Handles.Slider2D(s2dId, p2, Vector3.forward, Vector3.right, Vector3.up, 1f, Handles.RectangleHandleCap, Vector2.zero);
                Assert.Equal(0, GUIUtility.hotControl);
                EndStep();

                // Disc: drag + snap
                const int discId = 31004;
                var edge = HandleUtility.WorldToGUIPointWithDepth(persp, new Vector3(2f, 0f, 0f));
                var dStart = new Vector2(edge.x, edge.y);
                var dDrag = dStart + new Vector2(0f, -35f);
                GUIUtility.hotControl = 0;
                BeginStep(MakeMouse(EventType.Layout, dStart), persp);
                Handles.Disc(discId, Quaternion.identity, Vector3.zero, Vector3.forward, 2f, false, 0f);
                Assert.Equal(discId, HandleUtility.nearestControl);
                EndStep();
                BeginStep(MakeMouse(EventType.MouseDown, dStart), persp);
                Handles.Disc(discId, Quaternion.identity, Vector3.zero, Vector3.forward, 2f, false, 0f);
                EndStep();
                BeginStep(MakeMouse(EventType.MouseDrag, dDrag, dDrag - dStart), persp);
                var qDrag = Handles.Disc(discId, Quaternion.identity, Vector3.zero, Vector3.forward, 2f, false, 0f);
                Assert.InRange(qDrag.z, 0.2895f, 0.2899f);
                EndStep();
                BeginStep(MakeMouse(EventType.MouseUp, dDrag), persp);
                Handles.Disc(discId, qDrag, Vector3.zero, Vector3.forward, 2f, false, 0f);
                Assert.Equal(0, GUIUtility.hotControl);
                EndStep();

                // ScaleSlider: drag along +X
                const int scaleId = 31005;
                var tip = HandleUtility.WorldToGUIPointWithDepth(persp, new Vector3(1f, 0f, 0f));
                var scStart = new Vector2(tip.x, tip.y);
                var scDrag = scStart + new Vector2(30f, 0f);
                GUIUtility.hotControl = 0;
                BeginStep(MakeMouse(EventType.Layout, scStart), persp);
                Handles.ScaleSlider(scaleId, 1f, Vector3.zero, Vector3.right, Quaternion.identity, 1f, 0f);
                Assert.Equal(scaleId, HandleUtility.nearestControl);
                EndStep();
                BeginStep(MakeMouse(EventType.MouseDown, scStart), persp);
                Handles.ScaleSlider(scaleId, 1f, Vector3.zero, Vector3.right, Quaternion.identity, 1f, 0f);
                EndStep();
                BeginStep(MakeMouse(EventType.MouseDrag, scDrag, scDrag - scStart), persp);
                float scaled = Handles.ScaleSlider(scaleId, 1f, Vector3.zero, Vector3.right, Quaternion.identity, 1f, 0f);
                Assert.InRange(scaled, 2.92f, 2.93f);
                EndStep();
                BeginStep(MakeMouse(EventType.MouseUp, scDrag), persp);
                Handles.ScaleSlider(scaleId, scaled, Vector3.zero, Vector3.right, Quaternion.identity, 1f, 0f);
                Assert.Equal(0, GUIUtility.hotControl);
                EndStep();

                // FreeMoveHandle: drag in screen plane
                const int fmId = 31006;
                var fmStartPos = new Vector3(0.5f, -0.25f, 0f);
                var fmGui = HandleUtility.WorldToGUIPointWithDepth(persp, fmStartPos);
                var fmStart = new Vector2(fmGui.x, fmGui.y);
                var fmDrag = fmStart + new Vector2(25f, -15f);
                GUIUtility.hotControl = 0;
                BeginStep(MakeMouse(EventType.Layout, fmStart), persp);
                Handles.FreeMoveHandle(fmId, fmStartPos, 0.5f, Vector3.zero, Handles.SphereHandleCap);
                Assert.Equal(fmId, HandleUtility.nearestControl);
                EndStep();
                BeginStep(MakeMouse(EventType.MouseDown, fmStart), persp);
                Handles.FreeMoveHandle(fmId, fmStartPos, 0.5f, Vector3.zero, Handles.SphereHandleCap);
                Assert.Equal(fmId, GUIUtility.hotControl);
                EndStep();
                BeginStep(MakeMouse(EventType.MouseDrag, fmDrag, fmDrag - fmStart), persp);
                var fmMoved = Handles.FreeMoveHandle(fmId, fmStartPos, 0.5f, Vector3.zero, Handles.SphereHandleCap);
                Assert.InRange(fmMoved.x, 2.10f, 2.11f);
                Assert.InRange(fmMoved.y, 0.71f, 0.72f);
                EndStep();
                BeginStep(MakeMouse(EventType.MouseUp, fmDrag), persp);
                Handles.FreeMoveHandle(fmId, fmMoved, 0.5f, Vector3.zero, Handles.SphereHandleCap);
                Assert.Equal(0, GUIUtility.hotControl);
                EndStep();

                // FreeRotateHandle: drag rotates around view-plane perpendicular axis
                const int frId = 31007;
                var frDrag = cMouse + new Vector2(30f, -15f);
                GUIUtility.hotControl = 0;
                BeginStep(MakeMouse(EventType.Layout, cMouse), persp);
                Handles.FreeRotateHandle(frId, Quaternion.identity, Vector3.zero, 2f);
                Assert.Equal(frId, HandleUtility.nearestControl);
                EndStep();
                BeginStep(MakeMouse(EventType.MouseDown, cMouse), persp);
                Handles.FreeRotateHandle(frId, Quaternion.identity, Vector3.zero, 2f);
                Assert.Equal(frId, GUIUtility.hotControl);
                EndStep();
                BeginStep(MakeMouse(EventType.MouseDrag, frDrag, frDrag - cMouse), persp);
                var frRot = Handles.FreeRotateHandle(frId, Quaternion.identity, Vector3.zero, 2f);
                Assert.InRange(frRot.x, 0.128f, 0.130f);
                Assert.InRange(frRot.y, -0.259f, -0.257f);
                EndStep();
                BeginStep(MakeMouse(EventType.MouseUp, frDrag), persp);
                Handles.FreeRotateHandle(frId, frRot, Vector3.zero, 2f);
                Assert.Equal(0, GUIUtility.hotControl);
                EndStep();

                // Proportional scale axis (SliderScale.DoAxis 12-arg): scales all 3 axes uniformly
                const int propScaleId = 31008;
                GUIUtility.hotControl = 0;
                var initScale = new Vector3(1f, 2f, 4f);
                BeginStep(MakeMouse(EventType.Layout, scStart), persp);
                SliderScale.DoAxis(propScaleId, initScale, 0, Vector3.zero, Vector3.right, Quaternion.identity, 1f, 0f, 0f, 1f, initScale, true);
                Assert.Equal(propScaleId, HandleUtility.nearestControl);
                EndStep();
                BeginStep(MakeMouse(EventType.MouseDown, scStart), persp);
                SliderScale.DoAxis(propScaleId, initScale, 0, Vector3.zero, Vector3.right, Quaternion.identity, 1f, 0f, 0f, 1f, initScale, true);
                EndStep();
                BeginStep(MakeMouse(EventType.MouseDrag, scDrag, scDrag - scStart), persp);
                var propAfter = SliderScale.DoAxis(propScaleId, initScale, 0, Vector3.zero, Vector3.right, Quaternion.identity, 1f, 0f, 0f, 1f, initScale, true);
                Assert.InRange(propAfter.x, 2.92f, 2.93f);
                Assert.Equal(propAfter.x * 2f, propAfter.y, 4);
                Assert.Equal(propAfter.x * 4f, propAfter.z, 4);
                EndStep();
                BeginStep(MakeMouse(EventType.MouseUp, scDrag), persp);
                SliderScale.DoAxis(propScaleId, propAfter, 0, Vector3.zero, Vector3.right, Quaternion.identity, 1f, 0f, 0f, 1f, initScale, true);
                Assert.Equal(0, GUIUtility.hotControl);
                EndStep();

                // ScaleValueHandle without SceneView: MouseDown sets hotControl and throws NRE; MouseDrag keeps value unchanged
                const int svId = 31009;
                GUIUtility.hotControl = 0;
                BeginStep(MakeMouse(EventType.Layout, cMouse), persp);
                Handles.ScaleValueHandle(svId, 2f, Vector3.zero, Quaternion.identity, 1f, Handles.CubeHandleCap, 0f);
                Assert.Equal(svId, HandleUtility.nearestControl);
                EndStep();
                BeginStep(MakeMouse(EventType.MouseDown, cMouse), persp);
                Assert.Throws<NullReferenceException>(() =>
                    Handles.ScaleValueHandle(svId, 2f, Vector3.zero, Quaternion.identity, 1f, Handles.CubeHandleCap, 0f));
                Assert.Equal(svId, GUIUtility.hotControl);
                EndStep();
                BeginStep(MakeMouse(EventType.MouseDrag, cMouse + new Vector2(20f, 0f), new Vector2(20f, 0f)), persp);
                Assert.Equal(2f, Handles.ScaleValueHandle(svId, 2f, Vector3.zero, Quaternion.identity, 1f, Handles.CubeHandleCap, 0f), 5);
                EndStep();
                BeginStep(MakeMouse(EventType.MouseUp, cMouse + new Vector2(20f, 0f)), persp);
                Handles.ScaleValueHandle(svId, 2f, Vector3.zero, Quaternion.identity, 1f, Handles.CubeHandleCap, 0f);
                Assert.Equal(0, GUIUtility.hotControl);
                EndStep();

                // RadiusHandle preserves GUI.changed when an earlier handle changes
                var radPos = HandleUtility.WorldToGUIPointWithDepth(persp, new Vector3(2f, 0f, 0f));
                var radStart = new Vector2(radPos.x, radPos.y);
                var radDrag = radStart + new Vector2(20f, 0f);
                GUIUtility.hotControl = 0;
                GUI.changed = false;
                // First Layout finds the +X handle ID (first of the 6 radius handles)
                BeginStep(MakeMouse(EventType.Layout, radStart), persp);
                int radBefore = GUIUtility.GetControlID(FocusType.Passive);
                Assert.Equal(2f, Handles.RadiusHandle(Quaternion.identity, Vector3.zero, 2f), 5);
                int radFirstId = radBefore + 1;
                Assert.Equal(radFirstId, HandleUtility.nearestControl);
                EndStep();
                // Simulate MouseDown directly with matching hotControl on the first handle (reset control ID sequence by using DoRadiusHandle)
                // Because GUIUtility.GetControlID advances monotonically outside OnGUI containers, verify GUI.changed preservation directly
                GUI.changed = true;
                BeginStep(MakeMouse(EventType.Layout, radStart), persp);
                Assert.Equal(2f, Handles.RadiusHandle(Quaternion.identity, Vector3.zero, 2f), 5);
                Assert.True(GUI.changed);
                EndStep();

                // Composite handles allocate exact control ID counts on Layout (all TransformHandle overloads included)
                BeginStep(MakeMouse(EventType.Layout, cMouse), persp);
                int before = GUIUtility.GetControlID(FocusType.Passive);
                Assert.Equal(Vector3.zero, Handles.PositionHandle(Vector3.zero, Quaternion.identity));
                Assert.Equal(7, GUIUtility.GetControlID(FocusType.Passive) - before - 1);

                before = GUIUtility.GetControlID(FocusType.Passive);
                Assert.Equal(Quaternion.identity, Handles.RotationHandle(Quaternion.identity, Vector3.zero));
                Assert.Equal(5, GUIUtility.GetControlID(FocusType.Passive) - before - 1);

                before = GUIUtility.GetControlID(FocusType.Passive);
                Assert.Equal(Vector3.one, Handles.ScaleHandle(Vector3.one, Vector3.zero, Quaternion.identity, 1f));
                Assert.Equal(4, GUIUtility.GetControlID(FocusType.Passive) - before - 1);

                before = GUIUtility.GetControlID(FocusType.Passive);
                var tp = Vector3.zero; var tr = Quaternion.identity; var ts = Vector3.one;
                Handles.TransformHandle(ref tp, ref tr, ref ts);
                Assert.Equal(16, GUIUtility.GetControlID(FocusType.Passive) - before - 1);

                before = GUIUtility.GetControlID(FocusType.Passive);
                Handles.TransformHandle(ref tp, tr, ref ts);
                Assert.Equal(16, GUIUtility.GetControlID(FocusType.Passive) - before - 1);

                before = GUIUtility.GetControlID(FocusType.Passive);
                Handles.TransformHandle(tp, ref tr, ref ts);
                Assert.Equal(16, GUIUtility.GetControlID(FocusType.Passive) - before - 1);

                before = GUIUtility.GetControlID(FocusType.Passive);
                float us = 1f;
                Handles.TransformHandle(ref tp, ref tr, ref us);
                Assert.Equal(16, GUIUtility.GetControlID(FocusType.Passive) - before - 1);

                before = GUIUtility.GetControlID(FocusType.Passive);
                Handles.TransformHandle(ref tp, tr, ref us);
                Assert.Equal(16, GUIUtility.GetControlID(FocusType.Passive) - before - 1);

                before = GUIUtility.GetControlID(FocusType.Passive);
                Handles.TransformHandle(tp, ref tr, ref us);
                Assert.Equal(16, GUIUtility.GetControlID(FocusType.Passive) - before - 1);

                before = GUIUtility.GetControlID(FocusType.Passive);
                Handles.TransformHandle(ref tp, ref tr);
                Assert.Equal(16, GUIUtility.GetControlID(FocusType.Passive) - before - 1);

                before = GUIUtility.GetControlID(FocusType.Passive);
                Assert.Equal(2f, Handles.RadiusHandle(Quaternion.identity, Vector3.zero, 2f));
                Assert.Equal(6, GUIUtility.GetControlID(FocusType.Passive) - before - 1);
                EndStep();
            }
            finally
            {
                GUIClip.Pop();
                Object.DestroyImmediate(perspGo);
                Object.DestroyImmediate(perspRt);
            }
        }

        [Fact]
        public void ManipulatorsThrowNullReferenceOutsideOnGUI()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            using var engine = Unbound.Runtime.MainThreadCheck.Engine();

            Event.current = null;
            Assert.Throws<NullReferenceException>(() => Handles.Slider(Vector3.zero, Vector3.right));
            Assert.Throws<NullReferenceException>(() => Handles.Slider2D(Vector3.zero, Vector3.forward, Vector3.right, Vector3.up, 1f, null, Vector2.zero));
            Assert.Throws<NullReferenceException>(() => Handles.FreeMoveHandle(Vector3.zero, 1f, Vector3.zero, null));
            Assert.Throws<NullReferenceException>(() => Handles.Disc(Quaternion.identity, Vector3.zero, Vector3.forward, 1f, false, 0f));
            Assert.Throws<NullReferenceException>(() => Handles.FreeRotateHandle(Quaternion.identity, Vector3.zero, 1f));
            Assert.Throws<NullReferenceException>(() => Handles.ScaleSlider(1f, Vector3.zero, Vector3.right, Quaternion.identity, 1f, 0f));
            Assert.Throws<NullReferenceException>(() => Handles.ScaleValueHandle(1f, Vector3.zero, Quaternion.identity, 1f, null, 0f));
            Assert.Throws<NullReferenceException>(() => Handles.RadiusHandle(Quaternion.identity, Vector3.zero, 1f));
            Assert.Throws<NullReferenceException>(() => Handles.PositionHandle(Vector3.zero, Quaternion.identity));
            Assert.Throws<NullReferenceException>(() => Handles.DoPositionHandle(Vector3.zero, Quaternion.identity));
            Assert.Throws<NullReferenceException>(() => Handles.RotationHandle(Quaternion.identity, Vector3.zero));
            Assert.Throws<NullReferenceException>(() => Handles.DoRotationHandle(Quaternion.identity, Vector3.zero));
            Assert.Throws<NullReferenceException>(() => Handles.ScaleHandle(Vector3.one, Vector3.zero, Quaternion.identity));
            Assert.Throws<NullReferenceException>(() => Handles.DoScaleHandle(Vector3.one, Vector3.zero, Quaternion.identity, 1f));
            Assert.Throws<NullReferenceException>(() => Handles.Button(Vector3.zero, Quaternion.identity, 1f, 1f, null));
            Assert.Throws<NullReferenceException>(() =>
            {
                var p = Vector3.zero; var r = Quaternion.identity; var s = Vector3.one;
                Handles.TransformHandle(ref p, ref r, ref s);
            });
        }

        [Fact]
        public void UnmeasuredReleaseReportsStubsNotImplemented()
        {
            var prevHandler = Debug.unityLogger.logHandler;
            var capture = new LogCapture();
            Debug.unityLogger.logHandler = capture;
            string[] keys =
            {
                "UnityEditor.Handles.Slider",
                "UnityEditor.Handles.Slider2D",
                "UnityEditor.Handles.FreeMoveHandle",
                "UnityEditor.Handles.Disc",
                "UnityEditor.Handles.FreeRotateHandle",
                "UnityEditor.Handles.ScaleSlider",
                "UnityEditor.Handles.ScaleValueHandle",
                "UnityEditor.Handles.RadiusHandle",
                "UnityEditor.Handles.DoPositionHandle",
                "UnityEditor.Handles.RotationHandle",
                "UnityEditor.Handles.ScaleHandle",
                "UnityEditor.Handles.TransformHandle",
                "UnityEditor.Handles.GetColorByAxis",
                "UnityEditor.Handles.ToActiveColorSpace",
                "UnityEditor.Handles.IsHovering",
                "UnityEditor.Handles.SetupHandleColor",
                "UnityEditor.Handles.GetFadedAxisColor",
                "UnityEditor.Handles.GetCameraViewLerpForWorldAxis",
                "UnityEditor.Handles.GetCameraViewFrom",
                "UnityEditor.HandleUtility.CalcParamOnConstraint",
                "UnityEditor.HandleUtility.CalcPositionOnConstraint",
                "UnityEditor.HandleUtility.DistanceToRectangleInternalWorldSpace",
                "UnityEditorInternal.Slider1D.Do",
                "UnityEditorInternal.Slider2D.Do",
                "UnityEditorInternal.FreeMove.Do",
                "UnityEditorInternal.Disc.Do",
                "UnityEditorInternal.FreeRotate.Do",
                "UnityEditorInternal.SliderScale.DoAxis",
                "UnityEditorInternal.SliderScale.DoCenter",
                "UnityEditorInternal.Button.Do",
            };
            foreach (var k in keys) Unbound.Runtime.Stubs.Forget(k);
            try
            {
                using var release = TestRelease.Pin(TestRelease.Unmeasured);
                _ = Handles.Slider(Vector3.zero, Vector3.right);
                _ = Handles.Slider2D(Vector3.zero, Vector3.forward, Vector3.right, Vector3.up, 1f, null, Vector2.zero);
                _ = Handles.FreeMoveHandle(Vector3.zero, 1f, Vector3.zero, null);
                _ = Handles.Disc(Quaternion.identity, Vector3.zero, Vector3.forward, 1f, false, 0f);
                _ = Handles.FreeRotateHandle(Quaternion.identity, Vector3.zero, 1f);
                _ = Handles.ScaleSlider(1f, Vector3.zero, Vector3.right, Quaternion.identity, 1f, 0f);
                _ = Handles.ScaleValueHandle(1f, Vector3.zero, Quaternion.identity, 1f, null, 0f);
                _ = Handles.RadiusHandle(Quaternion.identity, Vector3.zero, 1f);
                _ = Handles.DoPositionHandle(Vector3.zero, Quaternion.identity);
                _ = Handles.RotationHandle(Quaternion.identity, Vector3.zero);
                _ = Handles.ScaleHandle(Vector3.one, Vector3.zero, Quaternion.identity);
                var p = Vector3.zero; var r = Quaternion.identity; var s = Vector3.one;
                Handles.TransformHandle(ref p, ref r, ref s);
                _ = Handles.GetColorByAxis(0);
                _ = Handles.ToActiveColorSpace(Color.white);
                _ = Handles.IsHovering(0, null);
                Handles.SetupHandleColor(0, null, out _, out _);
                _ = Handles.GetFadedAxisColor(Color.white, 0f, 0);
                _ = Handles.GetCameraViewLerpForWorldAxis(Vector3.forward, Vector3.right);
                _ = Handles.GetCameraViewFrom(Vector3.zero, Matrix4x4.identity);
                _ = HandleUtility.CalcParamOnConstraint(null, Vector2.zero, Vector3.zero, Vector3.right, out _);
                _ = HandleUtility.CalcPositionOnConstraint(null, Vector2.zero, Vector3.zero, Vector3.right, out _);
                _ = HandleUtility.DistanceToRectangleInternalWorldSpace(Vector3.zero, Quaternion.identity, Vector2.one);
                _ = Slider1D.Do(1, Vector3.zero, Vector3.right, 1f, null, 0f);
                _ = Slider2D.Do(1, Vector3.zero, Vector3.forward, Vector3.right, Vector3.up, 1f, null, 0f, false);
                _ = FreeMove.Do(1, Vector3.zero, 1f, Vector3.zero, null);
                _ = Disc.Do(1, Quaternion.identity, Vector3.zero, Vector3.forward, 1f, false, 0f);
                _ = FreeRotate.Do(1, Quaternion.identity, Vector3.zero, 1f);
                _ = SliderScale.DoAxis(1, 1f, Vector3.zero, Vector3.right, Quaternion.identity, 1f, 0f);
                _ = SliderScale.DoCenter(1, 1f, Vector3.zero, Quaternion.identity, 1f, null, 0f);
                _ = Button.Do(1, Vector3.zero, Quaternion.identity, 1f, 1f, null);

                foreach (var k in keys)
                    Assert.Contains(capture.Lines, l => l.Contains(k));
            }
            finally
            {
                foreach (var k in keys) Unbound.Runtime.Stubs.Forget(k);
                Debug.unityLogger.logHandler = prevHandler;
            }
        }
    }
}
