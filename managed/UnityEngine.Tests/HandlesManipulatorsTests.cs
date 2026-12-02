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
            var constrainCol = (Color)Handles.constrainProportionsScaleHandleColor;
            Assert.Equal(190f / 255f, constrainCol.r, 5);
            Assert.Equal(190f / 255f, constrainCol.g, 5);
            Assert.Equal(190f / 255f, constrainCol.b, 5);
            Assert.Equal(1f, constrainCol.a, 5);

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
            // Asymmetric towards-camera range (170..175 deg): dot=-0.9539 (~162.5 deg) stays 0, dot=-0.995 (~174.3 deg) fades
            Assert.Equal(0f, Handles.GetCameraViewLerpForWorldAxis(Vector3.forward, new Vector3(0f, 0.3f, -0.9539392f)), 5);
            Assert.InRange(Handles.GetCameraViewLerpForWorldAxis(Vector3.forward, new Vector3(0f, 0.1f, -0.9949874f)), 0.86f, 0.90f);

            Assert.Throws<NullReferenceException>(() => Handles.GetCameraViewFrom(Vector3.zero, Matrix4x4.identity));

            var (persp, perspGo, perspRt) = CreateCamera(false);
            var (ortho, orthoGo, orthoRt) = CreateCamera(true);
            var rotMat = Matrix4x4.TRS(new Vector3(5f, 0f, 0f), Quaternion.Euler(0f, 90f, 0f), Vector3.one);
            try
            {
                Camera.Internal_SetCurrent(persp);
                Assert.Equal(Vector3.forward, Handles.GetCameraViewFrom(Vector3.zero, Matrix4x4.identity));
                var pRot = Handles.GetCameraViewFrom(Vector3.zero, rotMat);
                Assert.Equal(1f, pRot.x, 4);
                Assert.Equal(0f, pRot.y, 4);
                Assert.Equal(0f, pRot.z, 4);
                Camera.Internal_SetCurrent(ortho);
                Assert.Equal(Vector3.forward, Handles.GetCameraViewFrom(new Vector3(2f, 1f, 0f), Matrix4x4.identity));
                var oRot = Handles.GetCameraViewFrom(Vector3.zero, rotMat);
                Assert.Equal(1f, oRot.x, 4);
                Assert.Equal(0f, oRot.y, 4);
                Assert.Equal(0f, oRot.z, 4);
            }
            finally
            {
                Object.DestroyImmediate(perspGo);
                Object.DestroyImmediate(perspRt);
                Object.DestroyImmediate(orthoGo);
                Object.DestroyImmediate(orthoRt);
            }

            // GetFadedAxisColor uses Color.Lerp(col, Color.clear, fade) and skips fade when hot or hovered (nearestControl).
            GUIUtility.hotControl = 0;
            HandleUtility.nearestControl = 0;
            Assert.Equal(new Color(0.5f, 0f, 0f, 0.5f), Handles.GetFadedAxisColor(Color.red, 0.5f, 999));
            Assert.Equal(Color.red, Handles.GetFadedAxisColor(Color.red, 0f, 999));
            Assert.Equal(Color.clear, Handles.GetFadedAxisColor(Color.red, 1.5f, 999));
            HandleUtility.nearestControl = 999;
            Assert.Equal(Color.red, Handles.GetFadedAxisColor(Color.red, 0.5f, 999));
            HandleUtility.nearestControl = 0;
            GUIUtility.hotControl = 999;
            Assert.Equal(Color.red, Handles.GetFadedAxisColor(Color.red, 0.5f, 999));
            GUIUtility.hotControl = 0;

            // IsHovering checks SceneView.lastActiveSceneView.sceneViewMotion.viewportsUnderMouse regardless of Event.type
            // SetupHandleColor brightens/thickens on hover and sets selectedColor when hot.
            var sv = ScriptableObject.CreateInstance<SceneView>();
            try
            {
                HandleUtility.nearestControl = 777;
                GUIUtility.hotControl = 0;
                var layoutEvt = MakeMouse(EventType.Layout, new Vector2(10f, 10f));
                sv.sceneViewMotion.viewportsUnderMouse = false;
                Assert.False(Handles.IsHovering(777, layoutEvt));
                sv.sceneViewMotion.viewportsUnderMouse = true;
                Assert.True(Handles.IsHovering(777, layoutEvt));

                Handles.color = new Color(0.5f, 0.5f, 0.5f, 0.8f);
                Handles.SetupHandleColor(777, layoutEvt, out Color prevHover, out float hoverThickness);
                Assert.Equal(new Color(0.5f, 0.5f, 0.5f, 0.8f), prevHover);
                Assert.Equal(0.5f, Handles.color.r, 5);
                Assert.Equal(1f, Handles.color.a, 5); // 0.8 * 1.33 clamped to 1.0
                Assert.Equal(Handles.lineThickness + Handles.s_HoverExtraThickness, hoverThickness, 5);

                sv.sceneViewMotion.viewportsUnderMouse = false;
            }
            finally
            {
                HandleUtility.nearestControl = 0;
                Object.DestroyImmediate(sv);
            }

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
                // Grazing perspective ray (dot ~0.02 <= 0.05) must return false
                Assert.False(HandleUtility.CalcParamOnConstraint(persp, new Vector2(160f, 90f), Vector3.zero, new Vector3(0f, 0.02f, 1f).normalized, out _));
                // Horizon ray miss in DistanceToRectangleInternalWorldSpace returns +Infinity
                Event.current.mousePosition = new Vector2(160f, 10f);
                Assert.True(float.IsPositiveInfinity(HandleUtility.DistanceToRectangleInternalWorldSpace(new Vector3(0f, -2f, 0f), Quaternion.Euler(90f, 0f, 0f), Vector2.one)));
                EndStep();

                // Ortho offset origin uses camera.transform.position - constraintOrigin
                var (ortho, orthoGo, orthoRt) = CreateCamera(true);
                try
                {
                    BeginStep(MakeMouse(EventType.Layout, new Vector2(160f, 90f)), ortho);
                    Assert.True(HandleUtility.CalcParamOnConstraint(ortho, new Vector2(160f, 90f), new Vector3(5f, 0f, 0f), new Vector3(0f, 1f, 1f).normalized, out float tOrtho));
                    Assert.InRange(tOrtho, 3.535f, 3.536f);
                    EndStep();
                }
                finally
                {
                    Object.DestroyImmediate(orthoGo);
                    Object.DestroyImmediate(orthoRt);
                }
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

            const string monoNreMsg = "Object reference not set to an instance of an object";
            static void AssertOutsideGuiNre(Action call)
            {
                var ex = Assert.Throws<NullReferenceException>(call);
                Assert.Equal(monoNreMsg, ex.Message);
            }

            Event.current = null;
            AssertOutsideGuiNre(() => Handles.Slider(Vector3.zero, Vector3.right));
            AssertOutsideGuiNre(() => Handles.Slider2D(Vector3.zero, Vector3.forward, Vector3.right, Vector3.up, 1f, null, Vector2.zero));
            AssertOutsideGuiNre(() => Handles.FreeMoveHandle(Vector3.zero, 1f, Vector3.zero, null));
            AssertOutsideGuiNre(() => Handles.Disc(Quaternion.identity, Vector3.zero, Vector3.forward, 1f, false, 0f));
            AssertOutsideGuiNre(() => Handles.FreeRotateHandle(Quaternion.identity, Vector3.zero, 1f));
            AssertOutsideGuiNre(() => Handles.ScaleSlider(1f, Vector3.zero, Vector3.right, Quaternion.identity, 1f, 0f));
            AssertOutsideGuiNre(() => Handles.ScaleValueHandle(1f, Vector3.zero, Quaternion.identity, 1f, null, 0f));
            AssertOutsideGuiNre(() => Handles.RadiusHandle(Quaternion.identity, Vector3.zero, 1f));
            AssertOutsideGuiNre(() => Handles.PositionHandle(Vector3.zero, Quaternion.identity));
            AssertOutsideGuiNre(() => Handles.DoPositionHandle(Vector3.zero, Quaternion.identity));
            AssertOutsideGuiNre(() => Handles.RotationHandle(Quaternion.identity, Vector3.zero));
            AssertOutsideGuiNre(() => Handles.DoRotationHandle(Quaternion.identity, Vector3.zero));
            AssertOutsideGuiNre(() => Handles.ScaleHandle(Vector3.one, Vector3.zero, Quaternion.identity));
            AssertOutsideGuiNre(() => Handles.DoScaleHandle(Vector3.one, Vector3.zero, Quaternion.identity, 1f));
            AssertOutsideGuiNre(() => Handles.Button(Vector3.zero, Quaternion.identity, 1f, 1f, null));
            AssertOutsideGuiNre(() =>
            {
                var p = Vector3.zero; var r = Quaternion.identity; var s = Vector3.one;
                Handles.TransformHandle(ref p, ref r, ref s);
            });
        }

        [Fact]
        public void ManipulatorEdgeCasesGridSnapAndRayDragNoticesWork()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            using var engine = Unbound.Runtime.MainThreadCheck.Engine();

            var prevTool = Tools.current;
            var prevPivotRot = Tools.pivotRotation;
            var prevGridSize = GridSettings.size;
            var prevHandler = Debug.unityLogger.logHandler;
            var capture = new LogCapture();
            var (persp, perspGo, perspRt) = CreateCamera(false);
            GUIClip.Push(new Rect(0f, 0f, 320f, 180f), Vector2.zero, Vector2.zero, false);
            try
            {
                EditorSnapSettings.snapEnabled = false;
                EditorSnapSettings.gridSnapEnabled = false;
                var centerGui = HandleUtility.WorldToGUIPointWithDepth(persp, Vector3.zero);
                var cMouse = new Vector2(centerGui.x, centerGui.y);

                // 1. Slider1D: depth-angled axis uses 3D CalcPositionOnConstraint + Alt guard + gridSnapActive
                var angDir = new Vector3(0.5f, 0f, 0.8660254f);
                var angDrag = cMouse + new Vector2(40f, 0f);
                const int s1dAng = 32001;
                GUIUtility.hotControl = 0;
                BeginStep(MakeMouse(EventType.Layout, cMouse), persp);
                Handles.Slider(s1dAng, Vector3.zero, angDir, 1f, Handles.CubeHandleCap, 0f);
                EndStep();
                BeginStep(MakeMouse(EventType.MouseDown, cMouse, default, 0, EventModifiers.Alt), persp);
                Handles.Slider(s1dAng, Vector3.zero, angDir, 1f, Handles.CubeHandleCap, 0f);
                Assert.Equal(0, GUIUtility.hotControl);
                EndStep();
                BeginStep(MakeMouse(EventType.MouseDown, cMouse), persp);
                Handles.Slider(s1dAng, Vector3.zero, angDir, 1f, Handles.CubeHandleCap, 0f);
                Assert.Equal(s1dAng, GUIUtility.hotControl);
                EndStep();
                BeginStep(MakeMouse(EventType.MouseDrag, angDrag, angDrag - cMouse), persp);
                var posAng = Handles.Slider(s1dAng, Vector3.zero, angDir, 1f, Handles.CubeHandleCap, 0f);
                Assert.InRange(posAng.x, 4.61f, 4.63f);
                Assert.InRange(posAng.z, 7.99f, 8.01f);
                EndStep();

                // Grid snap active on Slider1D
                Tools.pivotRotation = PivotRotation.Global;
                Tools.current = Tool.Move;
                GridSettings.size = Vector3.one;
                EditorSnapSettings.gridSnapEnabled = true;
                EditorSnapSettings.snapEnabled = true;
                Assert.True(EditorSnapSettings.gridSnapActive);
                BeginStep(MakeMouse(EventType.MouseDrag, angDrag, angDrag - cMouse), persp);
                var posGrid = Handles.Slider(s1dAng, Vector3.zero, angDir, 1f, Handles.CubeHandleCap, 0f);
                Assert.Equal(5f, posGrid.x, 4);
                Assert.Equal(8f, posGrid.z, 4);
                EndStep();
                EditorSnapSettings.gridSnapEnabled = false;
                EditorSnapSettings.snapEnabled = false;
                BeginStep(MakeMouse(EventType.MouseUp, angDrag), persp);
                Handles.Slider(s1dAng, posAng, angDir, 1f, Handles.CubeHandleCap, 0f);
                Assert.Equal(0, GUIUtility.hotControl);
                EndStep();

                // 2. Slider2D: plane miss leaves pos & GUI.changed untouched; 2D (Camera.current == null) works
                const int s2dMiss = 32002;
                var hOrigin = new Vector3(0f, -2f, 0f);
                var hGui = HandleUtility.WorldToGUIPointWithDepth(persp, hOrigin);
                var hStart = new Vector2(hGui.x, hGui.y);
                var hMiss = new Vector2(160f, 10f);
                GUIUtility.hotControl = 0;
                BeginStep(MakeMouse(EventType.Layout, hStart), persp);
                Handles.Slider2D(s2dMiss, hOrigin, Vector3.up, Vector3.right, Vector3.forward, 1f, Handles.CubeHandleCap, Vector2.zero, true);
                EndStep();
                BeginStep(MakeMouse(EventType.MouseDown, hStart), persp);
                Handles.Slider2D(s2dMiss, hOrigin, Vector3.up, Vector3.right, Vector3.forward, 1f, Handles.CubeHandleCap, Vector2.zero, true);
                Assert.Equal(s2dMiss, GUIUtility.hotControl);
                EndStep();
                GUI.changed = false;
                BeginStep(MakeMouse(EventType.MouseDrag, hMiss, hMiss - hStart), persp);
                var afterMiss = Handles.Slider2D(s2dMiss, hOrigin, Vector3.up, Vector3.right, Vector3.forward, 1f, Handles.CubeHandleCap, Vector2.zero, true);
                Assert.Equal(hOrigin, afterMiss);
                Assert.False(GUI.changed);
                EndStep();
                BeginStep(MakeMouse(EventType.Repaint, hMiss), persp);
                Handles.Slider2D(s2dMiss, hOrigin, Vector3.up, Vector3.right, Vector3.forward, 1f, Handles.CubeHandleCap, Vector2.zero, true);
                EndStep();
                BeginStep(MakeMouse(EventType.MouseUp, hMiss), persp);
                Handles.Slider2D(s2dMiss, hOrigin, Vector3.up, Vector3.right, Vector3.forward, 1f, Handles.CubeHandleCap, Vector2.zero, true);
                EndStep();

                // 2D mode (Camera.current == null)
                const int s2dNoCam = 32003;
                Event.current = MakeMouse(EventType.MouseDown, new Vector2(10f, 20f));
                Camera.Internal_SetCurrent(null);
                HandleUtility.nearestControl = s2dNoCam;
                GUIUtility.hotControl = 0;
                Handles.Slider2D(s2dNoCam, Vector3.zero, Vector3.forward, Vector3.right, Vector3.up, 1f, null, Vector2.zero, false);
                Assert.Equal(s2dNoCam, GUIUtility.hotControl);
                Event.current = MakeMouse(EventType.MouseDrag, new Vector2(25f, 32f));
                var pNoCam = Handles.Slider2D(s2dNoCam, Vector3.zero, Vector3.forward, Vector3.right, Vector3.up, 1f, null, Vector2.zero, false);
                Assert.Equal(15f, pNoCam.x, 4);
                Assert.Equal(12f, pNoCam.y, 4);
                Event.current = MakeMouse(EventType.MouseUp, new Vector2(25f, 32f));
                Handles.Slider2D(s2dNoCam, pNoCam, Vector3.forward, Vector3.right, Vector3.up, 1f, null, Vector2.zero, false);
                Assert.Equal(0, GUIUtility.hotControl);

                // 3. FreeMove: repeated drag at same mousePosition does not double; Shift suppresses snap
                const int fmId = 32004;
                var fmDrag = cMouse + new Vector2(25f, -15f);
                GUIUtility.hotControl = 0;
                BeginStep(MakeMouse(EventType.Layout, cMouse), persp);
                Handles.FreeMoveHandle(fmId, Vector3.zero, 0.5f, Vector3.zero, Handles.CircleHandleCap);
                EndStep();
                BeginStep(MakeMouse(EventType.MouseDown, cMouse), persp);
                Handles.FreeMoveHandle(fmId, Vector3.zero, 0.5f, Vector3.zero, Handles.CircleHandleCap);
                EndStep();
                BeginStep(MakeMouse(EventType.MouseDrag, fmDrag, fmDrag - cMouse), persp);
                var fm1 = Handles.FreeMoveHandle(fmId, Vector3.zero, 0.5f, Vector3.zero, Handles.CircleHandleCap);
                EndStep();
                BeginStep(MakeMouse(EventType.MouseDrag, fmDrag, fmDrag - cMouse), persp);
                var fm2 = Handles.FreeMoveHandle(fmId, Vector3.zero, 0.5f, Vector3.zero, Handles.CircleHandleCap);
                Assert.Equal(fm1.x, fm2.x, 4);
                Assert.Equal(fm1.y, fm2.y, 4);
                EndStep();
                EditorSnapSettings.snapEnabled = true;
                BeginStep(MakeMouse(EventType.MouseDrag, fmDrag, Vector2.zero, 0, EventModifiers.Shift), persp);
                var fmShift = Handles.FreeMoveHandle(fmId, Vector3.zero, 0.5f, new Vector3(0.5f, 0.5f, 0.5f), Handles.CircleHandleCap);
                Assert.Equal(fm1.x, fmShift.x, 4);
                EndStep();
                EditorSnapSettings.snapEnabled = false;
                BeginStep(MakeMouse(EventType.MouseUp, fmDrag), persp);
                Handles.FreeMoveHandle(fmId, fm1, 0.5f, Vector3.zero, Handles.CircleHandleCap);
                EndStep();

                // 4. Disc: 12px pick, enableRayDrag=true without Shift+ActionKey, gridSnapEnabled+snapEnabled
                const int discId = 32005;
                var dEdge = HandleUtility.WorldToGUIPointWithDepth(persp, new Vector3(2f, 0f, 0f));
                var dStart = new Vector2(dEdge.x, dEdge.y);
                var dDrag = dStart + new Vector2(0f, -35f);
                GUIUtility.hotControl = 0;
                BeginStep(MakeMouse(EventType.Layout, dStart + new Vector2(12f, 0f)), persp);
                Handles.Disc(discId, Quaternion.identity, Vector3.zero, Vector3.forward, 2f, false, 0f);
                Assert.Equal(discId, HandleUtility.nearestControl);
                EndStep();
                BeginStep(MakeMouse(EventType.Layout, dStart), persp);
                Disc.Do(discId, Quaternion.identity, Vector3.zero, Vector3.forward, 2f, false, 15f, true, true, Handles.secondaryColor);
                EndStep();
                BeginStep(MakeMouse(EventType.MouseDown, dStart), persp);
                Disc.Do(discId, Quaternion.identity, Vector3.zero, Vector3.forward, 2f, false, 15f, true, true, Handles.secondaryColor);
                EndStep();
                BeginStep(MakeMouse(EventType.MouseDrag, dDrag, dDrag - dStart), persp);
                var dRot = Disc.Do(discId, Quaternion.identity, Vector3.zero, Vector3.forward, 2f, false, 0f, true, true, Handles.secondaryColor);
                Assert.InRange(dRot.z, 0.2895f, 0.2899f);
                EndStep();
                EditorSnapSettings.gridSnapEnabled = true;
                EditorSnapSettings.snapEnabled = true;
                BeginStep(MakeMouse(EventType.MouseDrag, dDrag, Vector2.zero), persp);
                var dRotGrid = Disc.Do(discId, Quaternion.identity, Vector3.zero, Vector3.forward, 2f, false, 15f, true, true, Handles.secondaryColor);
                Assert.InRange(dRotGrid.z, 0.2587f, 0.2589f);
                EndStep();
                EditorSnapSettings.gridSnapEnabled = false;
                EditorSnapSettings.snapEnabled = false;
                BeginStep(MakeMouse(EventType.Repaint, dDrag), persp);
                Disc.Do(discId, dRot, Vector3.zero, Vector3.forward, 2f, false, 15f, true, true, Handles.secondaryColor);
                EndStep();
                BeginStep(MakeMouse(EventType.MouseUp, dDrag), persp);
                Disc.Do(discId, dRot, Vector3.zero, Vector3.forward, 2f, false, 0f, true, true, Handles.secondaryColor);
                EndStep();

                // 5. SliderScale.DoCenter with live SceneView: size*0.15f pick + multiplicative drag
                const int svCenterId = 32006;
                var sv = ScriptableObject.CreateInstance<SceneView>();
                try
                {
                    sv.camera.transform.SetPositionAndRotation(new Vector3(0f, 0f, -10f), Quaternion.identity);
                    GUIUtility.hotControl = 0;
                    BeginStep(MakeMouse(EventType.Layout, cMouse + new Vector2(12f, 0f)), persp);
                    Handles.ScaleValueHandle(svCenterId, 2f, Vector3.zero, Quaternion.identity, 1f, Handles.CubeHandleCap, 0f);
                    Assert.NotEqual(svCenterId, HandleUtility.nearestControl);
                    EndStep();
                    BeginStep(MakeMouse(EventType.Layout, cMouse), persp);
                    Handles.ScaleValueHandle(svCenterId, 2f, Vector3.zero, Quaternion.identity, 1f, Handles.CubeHandleCap, 0f);
                    Assert.Equal(svCenterId, HandleUtility.nearestControl);
                    EndStep();
                    BeginStep(MakeMouse(EventType.MouseDown, cMouse), persp);
                    Handles.ScaleValueHandle(svCenterId, 2f, Vector3.zero, Quaternion.identity, 1f, Handles.CubeHandleCap, 0f);
                    Assert.Equal(svCenterId, GUIUtility.hotControl);
                    EndStep();
                    var cDragSv = cMouse + new Vector2(20f, -20f);
                    BeginStep(MakeMouse(EventType.MouseDrag, cDragSv, cDragSv - cMouse), persp);
                    float vSv = Handles.ScaleValueHandle(svCenterId, 2f, Vector3.zero, Quaternion.identity, 1f, Handles.CubeHandleCap, 0f);
                    Assert.InRange(vSv, 5.62f, 5.64f);
                    EndStep();
                    BeginStep(MakeMouse(EventType.MouseUp, cDragSv), persp);
                    Handles.ScaleValueHandle(svCenterId, vSv, Vector3.zero, Quaternion.identity, 1f, Handles.CubeHandleCap, 0f);
                    Assert.Equal(0, GUIUtility.hotControl);
                    EndStep();
                }
                finally { Object.DestroyImmediate(sv); }

                // 6. RadiusHandle camera-angle filter skips +Z/-Z handles at screen center
                GUIUtility.hotControl = 0;
                BeginStep(MakeMouse(EventType.Layout, cMouse), persp);
                Handles.RadiusHandle(Quaternion.identity, Vector3.zero, 2f, false);
                Assert.Equal(0, HandleUtility.nearestControl);
                EndStep();

                // 7. Ray-drag (actionKey + shift) logs Stubs.Ignored loudly for FreeMove, Disc, FreeRotate
                var rayMods = (Application.platform == RuntimePlatform.OSXEditor ? EventModifiers.Command : EventModifiers.Control) | EventModifiers.Shift;
                Debug.unityLogger.logHandler = capture;
                Unbound.Runtime.Stubs.Forget("UnityEditorInternal.FreeMove.Do.RayDrag");
                Unbound.Runtime.Stubs.Forget("UnityEditorInternal.FreeMove.Do.VertexDragging");
                Unbound.Runtime.Stubs.Forget("UnityEditor.VertexSnapping.HandleMouseMove");
                Unbound.Runtime.Stubs.Forget("UnityEditorInternal.Disc.Do");
                Unbound.Runtime.Stubs.Forget("UnityEditorInternal.FreeRotate.Do");
                GUIUtility.hotControl = 32010;
                BeginStep(MakeMouse(EventType.MouseDrag, cMouse, new Vector2(5f, 5f), 0, rayMods), persp);
                FreeMove.Do(32010, Vector3.zero, 1f, Vector3.zero, Handles.CircleHandleCap);
                EndStep();
                GUIUtility.hotControl = 32011;
                BeginStep(MakeMouse(EventType.MouseDrag, cMouse, new Vector2(5f, 5f), 0, rayMods), persp);
                Disc.Do(32011, Quaternion.identity, Vector3.zero, Vector3.forward, 1f, false, 0f);
                EndStep();
                GUIUtility.hotControl = 32012;
                BeginStep(MakeMouse(EventType.MouseDrag, cMouse, new Vector2(5f, 5f), 0, rayMods), persp);
                FreeRotate.Do(32012, Quaternion.identity, Vector3.zero, 1f);
                EndStep();
                GUIUtility.hotControl = 0;
                Assert.Contains(capture.Lines, l => l.Contains("UnityEditorInternal.FreeMove.Do.RayDrag"));
                Assert.Contains(capture.Lines, l => l.Contains("UnityEditorInternal.Disc.Do"));
                Assert.Contains(capture.Lines, l => l.Contains("UnityEditorInternal.FreeRotate.Do"));

                // 8. FreeMove.Do with Tools.vertexDragging logs distinct Stubs.Ignored notices on MouseMove and MouseDrag
                capture.Lines.Clear();
                bool prevVertexDrag = Tools.vertexDragging;
                var prevIgnore = HandleUtility.ignoreRaySnapObjects;
                try
                {
                    Tools.vertexDragging = true;
                    HandleUtility.ignoreRaySnapObjects = null;
                    GUIUtility.hotControl = 0;
                    BeginStep(MakeMouse(EventType.MouseMove, cMouse), persp);
                    FreeMove.Do(32013, Vector3.zero, 1f, Vector3.zero, Handles.CircleHandleCap);
                    EndStep();
                    Assert.Contains(capture.Lines, l => l.Contains("UnityEditor.VertexSnapping.HandleMouseMove"));

                    GUIUtility.hotControl = 32013;
                    BeginStep(MakeMouse(EventType.MouseDrag, cMouse, new Vector2(5f, 5f)), persp);
                    FreeMove.Do(32013, Vector3.zero, 1f, Vector3.zero, Handles.CircleHandleCap);
                    EndStep();
                    GUIUtility.hotControl = 0;
                    Assert.Contains(capture.Lines, l => l.Contains("UnityEditorInternal.FreeMove.Do.VertexDragging") && l.Contains("SetupIgnoreRaySnapObjects"));
                }
                finally
                {
                    Tools.vertexDragging = prevVertexDrag;
                    HandleUtility.ignoreRaySnapObjects = prevIgnore;
                }

                // 9. Button with null capFunction throws NullReferenceException on Layout inside OnGUI (matching Unity)
                BeginStep(MakeMouse(EventType.Layout, cMouse), persp);
                Assert.Throws<NullReferenceException>(() => Handles.Button(32014, Vector3.zero, Quaternion.identity, 1f, 1f, null));
                EndStep();
            }
            finally
            {
                Debug.unityLogger.logHandler = prevHandler;
                Unbound.Runtime.Stubs.Forget("UnityEditorInternal.FreeMove.Do.RayDrag");
                Unbound.Runtime.Stubs.Forget("UnityEditorInternal.FreeMove.Do.VertexDragging");
                Unbound.Runtime.Stubs.Forget("UnityEditor.VertexSnapping.HandleMouseMove");
                Unbound.Runtime.Stubs.Forget("UnityEditorInternal.Disc.Do");
                Unbound.Runtime.Stubs.Forget("UnityEditorInternal.FreeRotate.Do");
                GridSettings.size = prevGridSize;
                Tools.pivotRotation = prevPivotRot;
                Tools.current = prevTool;
                GUIClip.Pop();
                Object.DestroyImmediate(perspGo);
                Object.DestroyImmediate(perspRt);
            }
        }

        [Fact]
        public void UnmeasuredReleaseReportsStubsNotImplemented()
        {
            var prevHandler = Debug.unityLogger.logHandler;
            var capture = new LogCapture();
            Debug.unityLogger.logHandler = capture;
            string[] keys =
            {
                "UnityEditor.Handles.Button",
                "UnityEditor.Handles.Slider",
                "UnityEditor.Handles.Slider2D",
                "UnityEditor.Handles.FreeMoveHandle",
                "UnityEditor.Handles.Disc",
                "UnityEditor.Handles.FreeRotateHandle",
                "UnityEditor.Handles.ScaleSlider",
                "UnityEditor.Handles.ScaleValueHandle",
                "UnityEditor.Handles.RadiusHandle",
                "UnityEditor.Handles.DoRadiusHandle",
                "UnityEditor.Handles.DoPositionHandle",
                "UnityEditor.Handles.RotationHandle",
                "UnityEditor.Handles.DoRotationHandle",
                "UnityEditor.Handles.ScaleHandle",
                "UnityEditor.Handles.DoScaleHandle",
                "UnityEditor.Handles.TransformHandle",
                "UnityEditor.Handles.GetColorByAxis",
                "UnityEditor.Handles.ToActiveColorSpace",
                "UnityEditor.Handles.IsHovering",
                "UnityEditor.Handles.SetupHandleColor",
                "UnityEditor.Handles.GetFadedAxisColor",
                "UnityEditor.Handles.GetCameraViewLerpForWorldAxis",
                "UnityEditor.Handles.GetCameraViewFrom",
                "UnityEditor.Handles.DrawTwoShadedWireDisc",
                "UnityEditor.Handles.realHandleColor",
                "UnityEditor.Handles.handleLength",
                "UnityEditor.Handles.proportionalScale",
                "UnityEditor.Handles.cubeMesh",
                "UnityEditor.Handles.coneMesh",
                "UnityEditor.Handles.cylinderMesh",
                "UnityEditor.Handles.sphereMesh",
                "UnityEditor.Handles.quadMesh",
                "UnityEditor.SceneView.sceneViewMotion",
                "UnityEditor.SceneViewMotion.ctor",
                "UnityEditor.SceneViewMotion.viewportsUnderMouse",
                "UnityEditor.HandleUtility.CalcParamOnConstraint",
                "UnityEditor.HandleUtility.CalcPositionOnConstraint",
                "UnityEditor.HandleUtility.DistanceToRectangleInternalWorldSpace",
                "UnityEditorInternal.Slider1D.ctor",
                "UnityEditorInternal.Slider1D.Do",
                "UnityEditorInternal.Slider2D.ctor",
                "UnityEditorInternal.Slider2D.Do",
                "UnityEditorInternal.FreeMove.ctor",
                "UnityEditorInternal.FreeMove.Do",
                "UnityEditorInternal.Disc.ctor",
                "UnityEditorInternal.Disc.Do",
                "UnityEditorInternal.FreeRotate.ctor",
                "UnityEditorInternal.FreeRotate.Do",
                "UnityEditorInternal.SliderScale.ctor",
                "UnityEditorInternal.SliderScale.DoAxis",
                "UnityEditorInternal.SliderScale.DoCenter",
                "UnityEditorInternal.Button.ctor",
                "UnityEditorInternal.Button.Do",
            };
            foreach (var k in keys) Unbound.Runtime.Stubs.Forget(k);
            try
            {
                using var release = TestRelease.Pin(TestRelease.Unmeasured);
                _ = Handles.Button(1, Vector3.zero, Quaternion.identity, 1f, 1f, null);
                _ = Handles.Slider(Vector3.zero, Vector3.right);
                _ = Handles.Slider2D(Vector3.zero, Vector3.forward, Vector3.right, Vector3.up, 1f, null, Vector2.zero);
                _ = Handles.FreeMoveHandle(Vector3.zero, 1f, Vector3.zero, null);
                _ = Handles.Disc(Quaternion.identity, Vector3.zero, Vector3.forward, 1f, false, 0f);
                _ = Handles.FreeRotateHandle(Quaternion.identity, Vector3.zero, 1f);
                _ = Handles.ScaleSlider(1f, Vector3.zero, Vector3.right, Quaternion.identity, 1f, 0f);
                _ = Handles.ScaleValueHandle(1f, Vector3.zero, Quaternion.identity, 1f, null, 0f);
                _ = Handles.RadiusHandle(Quaternion.identity, Vector3.zero, 1f);
                _ = Handles.DoRadiusHandle(Quaternion.identity, Vector3.zero, 1f, false);
                _ = Handles.DoPositionHandle(Vector3.zero, Quaternion.identity);
                _ = Handles.RotationHandle(Quaternion.identity, Vector3.zero);
                _ = Handles.DoRotationHandle(Quaternion.identity, Vector3.zero);
                _ = Handles.ScaleHandle(Vector3.one, Vector3.zero, Quaternion.identity);
                _ = Handles.DoScaleHandle(Vector3.one, Vector3.zero, Quaternion.identity, 1f);
                var p = Vector3.zero; var r = Quaternion.identity; var s = Vector3.one;
                Handles.TransformHandle(ref p, ref r, ref s);
                _ = Handles.GetColorByAxis(0);
                _ = Handles.ToActiveColorSpace(Color.white);
                _ = Handles.IsHovering(0, null);
                Handles.SetupHandleColor(0, null, out _, out _);
                _ = Handles.GetFadedAxisColor(Color.white, 0f, 0);
                _ = Handles.GetCameraViewLerpForWorldAxis(Vector3.forward, Vector3.right);
                _ = Handles.GetCameraViewFrom(Vector3.zero, Matrix4x4.identity);
                Handles.DrawTwoShadedWireDisc(Vector3.zero, Vector3.up, 1f);
                _ = Handles.realHandleColor;
                _ = Handles.handleLength;
                _ = Handles.proportionalScale;
                _ = Handles.cubeMesh;
                _ = Handles.coneMesh;
                _ = Handles.cylinderMesh;
                _ = Handles.sphereMesh;
                _ = Handles.quadMesh;
                var sv = ScriptableObject.CreateInstance<SceneView>();
                try { _ = sv.sceneViewMotion; }
                finally { Object.DestroyImmediate(sv); }
                var svm = new SceneViewMotion();
                _ = svm.viewportsUnderMouse;
                _ = HandleUtility.CalcParamOnConstraint(null, Vector2.zero, Vector3.zero, Vector3.right, out _);
                _ = HandleUtility.CalcPositionOnConstraint(null, Vector2.zero, Vector3.zero, Vector3.right, out _);
                _ = HandleUtility.DistanceToRectangleInternalWorldSpace(Vector3.zero, Quaternion.identity, Vector2.one);
                _ = new Slider1D();
                _ = Slider1D.Do(1, Vector3.zero, Vector3.right, 1f, null, 0f);
                _ = new Slider2D();
                _ = Slider2D.Do(1, Vector3.zero, Vector3.forward, Vector3.right, Vector3.up, 1f, null, 0f, false);
                _ = new FreeMove();
                _ = FreeMove.Do(1, Vector3.zero, 1f, Vector3.zero, null);
                _ = new Disc();
                _ = Disc.Do(1, Quaternion.identity, Vector3.zero, Vector3.forward, 1f, false, 0f);
                _ = new FreeRotate();
                _ = FreeRotate.Do(1, Quaternion.identity, Vector3.zero, 1f);
                _ = new SliderScale();
                _ = SliderScale.DoAxis(1, 1f, Vector3.zero, Vector3.right, Quaternion.identity, 1f, 0f);
                _ = SliderScale.DoCenter(1, 1f, Vector3.zero, Quaternion.identity, 1f, null, 0f);
                _ = new Button();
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
