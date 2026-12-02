using System;
using System.Collections;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Text;
using UnityEditor;
using UnityEngine;
using UnityEngine.Rendering;
using UnityEngine.UIElements;

/// <summary>
/// Measures Unity 6000.0.71f1 Handles 3D manipulator controls, internal color/camera/mesh/hover
/// helpers, and HandleUtility constraint/distance helpers in Editor Play mode.
/// </summary>
public sealed class HandlesManipulatorsProbe : MonoBehaviour
{
    StringBuilder m_Output;
    string m_Directory;
    bool m_Done;
    bool m_GuiRan;
    Camera m_Persp, m_Ortho;
    RenderTexture m_PanelRt, m_PerspRt, m_OrthoRt;

    const BindingFlags StaticAny = BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Static;
    static readonly MethodInfo s_BeginHandles = typeof(HandleUtility).GetMethod("BeginHandles", StaticAny);
    static readonly MethodInfo s_EndHandles = typeof(HandleUtility).GetMethod("EndHandles", StaticAny);

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void StartProbe()
    {
        var directory = Environment.GetEnvironmentVariable("HANDLES_MANIPULATORS_OUT");
        if (string.IsNullOrEmpty(directory)) return;
        var go = new GameObject("HandlesManipulatorsProbe");
        var doc = go.AddComponent<UIDocument>();
        var settings = ScriptableObject.CreateInstance<PanelSettings>();
        settings.scaleMode = PanelScaleMode.ConstantPixelSize;
        settings.scale = 1f;
        doc.panelSettings = settings;
        var probe = go.AddComponent<HandlesManipulatorsProbe>();
        probe.m_Directory = directory;
        probe.m_Output = new StringBuilder();
        probe.MakeCameras();
        probe.RecordOutsideGui();
    }

    void MakeCameras()
    {
        m_PerspRt = new RenderTexture(320, 180, 16, RenderTextureFormat.ARGB32) { name = "PerspRT" };
        m_PerspRt.Create();
        m_OrthoRt = new RenderTexture(320, 180, 16, RenderTextureFormat.ARGB32) { name = "OrthoRT" };
        m_OrthoRt.Create();

        var persp = new GameObject("PerspCam").AddComponent<Camera>();
        persp.transform.SetPositionAndRotation(new Vector3(0f, 0f, -10f), Quaternion.identity);
        persp.fieldOfView = 60f;
        persp.nearClipPlane = 0.3f;
        persp.farClipPlane = 1000f;
        persp.targetTexture = m_PerspRt;
        m_Persp = persp;

        var ortho = new GameObject("OrthoCam").AddComponent<Camera>();
        ortho.transform.SetPositionAndRotation(new Vector3(0f, 0f, -10f), Quaternion.identity);
        ortho.orthographic = true;
        ortho.orthographicSize = 5f;
        ortho.nearClipPlane = 0.3f;
        ortho.farClipPlane = 1000f;
        ortho.targetTexture = m_OrthoRt;
        m_Ortho = ortho;
    }

    IEnumerator Start()
    {
        if (string.IsNullOrEmpty(m_Directory)) yield break;
        yield return null;
        m_PanelRt = new RenderTexture(320, 180, 24, RenderTextureFormat.ARGB32) { name = "PanelRT" };
        m_PanelRt.Create();
        var doc = GetComponent<UIDocument>();
        doc.panelSettings.targetTexture = m_PanelRt;
        var root = doc.rootVisualElement;
        var container = new IMGUIContainer(RunInsideGui);
        container.style.position = Position.Absolute;
        container.style.left = 0;
        container.style.top = 0;
        container.style.width = 320;
        container.style.height = 180;
        root.Add(container);
        yield return null;
        yield return null;

        var down = new Event { type = EventType.MouseDown, mousePosition = new Vector2(160, 90), button = 0, clickCount = 1 };
        using (var evt = MouseDownEvent.GetPooled(down))
        {
            evt.target = container;
            container.SendEvent(evt);
        }

        for (int i = 0; i < 10 && !m_Done; i++)
            yield return null;
        if (!m_Done)
        {
            Put("error", "IMGUIContainer did not run");
            Finish();
        }
    }

    void Finish()
    {
        m_Done = true;
        m_Output.Append("{\"k\":\"complete\",\"v\":true}\n");
        Directory.CreateDirectory(m_Directory);
        File.WriteAllText(Path.Combine(m_Directory, "values.jsonl"), m_Output.ToString());
#if UNITY_EDITOR
        EditorApplication.Exit(0);
#else
        Application.Quit(0);
#endif
    }

    void Put(string key, params object[] values) =>
        m_Output.Append("{\"k\":").Append(Json(key)).Append(",\"v\":").Append(Json(values)).Append("}\n");

    static object Try(Func<object> fn)
    {
        try { return fn(); }
        catch (TargetInvocationException ex) { return "throws " + ex.InnerException.GetType().Name; }
        catch (Exception ex) { return "throws " + ex.GetType().Name; }
    }

    static object[] V(Vector2 v) => new object[] { v.x, v.y };
    static object[] V(Vector3 v) => new object[] { v.x, v.y, v.z };
    static object[] Q(Quaternion q) => new object[] { q.x, q.y, q.z, q.w };
    static object[] C(Color c) => new object[] { c.r, c.g, c.b, c.a };

    static object GetStaticField(Type t, string name)
    {
        var f = t.GetField(name, StaticAny);
        return f != null ? f.GetValue(null) : "MISSING_FIELD";
    }

    static object GetStaticProp(Type t, string name)
    {
        var p = t.GetProperty(name, StaticAny);
        return p != null ? p.GetValue(null) : "MISSING_PROP";
    }

    static object InvokeStatic(Type t, string name, Type[] paramTypes, params object[] args)
    {
        var m = t.GetMethod(name, StaticAny, null, paramTypes, null);
        if (m == null) return "MISSING_METHOD";
        return m.Invoke(null, args);
    }

    void RecordOutsideGui()
    {
        // 1. Internal Handles color / hover / mesh constants & properties
        var constrainPropColorObj = GetStaticField(typeof(Handles), "constrainProportionsScaleHandleColor");
        var constrainPropColor = (Color)constrainPropColorObj.GetType().GetProperty("Color", BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic).GetValue(constrainPropColorObj);
        Put("helpers/fields",
            C((Color)GetStaticField(typeof(Handles), "staticColor")),
            (float)GetStaticField(typeof(Handles), "staticBlend"),
            (float)GetStaticField(typeof(Handles), "backfaceAlphaMultiplier"),
            C((Color)GetStaticField(typeof(Handles), "s_ColliderHandleColor")),
            C((Color)GetStaticField(typeof(Handles), "s_ColliderHandleColorDisabled")),
            C((Color)GetStaticField(typeof(Handles), "s_BoundingBoxHandleColor")),
            C((Color)GetStaticField(typeof(Handles), "s_HoverIntensity")),
            (float)GetStaticField(typeof(Handles), "s_HoverExtraThickness"),
            (float)GetStaticField(typeof(Handles), "s_HoverExtraScale"),
            C((Color)GetStaticField(typeof(Handles), "s_DisabledHandleColor")),
            C(constrainPropColor));

        Put("helpers/axisColors",
            C((Color)InvokeStatic(typeof(Handles), "GetColorByAxis", new[] { typeof(int) }, 0)),
            C((Color)InvokeStatic(typeof(Handles), "GetColorByAxis", new[] { typeof(int) }, 1)),
            C((Color)InvokeStatic(typeof(Handles), "GetColorByAxis", new[] { typeof(int) }, 2)),
            Try(() => C((Color)InvokeStatic(typeof(Handles), "GetColorByAxis", new[] { typeof(int) }, 3))),
            Try(() => C((Color)InvokeStatic(typeof(Handles), "GetColorByAxis", new[] { typeof(int) }, -1))));

        var sampleCol = new Color(0.5f, 0.25f, 0.75f, 0.8f);
        Put("helpers/toActiveColorSpace",
            QualitySettings.activeColorSpace.ToString(),
            C((Color)InvokeStatic(typeof(Handles), "ToActiveColorSpace", new[] { typeof(Color) }, sampleCol)));

        var prevCol = Handles.color;
        var prevLighting = Handles.lighting;
        Handles.color = new Color(0.4f, 0.6f, 0.8f, 0.5f);
        Handles.lighting = true;
        var realLit = (Color)GetStaticProp(typeof(Handles), "realHandleColor");
        Handles.lighting = false;
        var realUnlit = (Color)GetStaticProp(typeof(Handles), "realHandleColor");
        Handles.color = prevCol;
        Handles.lighting = prevLighting;
        Put("helpers/realHandleColor", C(realLit), C(realUnlit));

        var prevLen = (float)GetStaticProp(typeof(Handles), "handleLength");
        var prevProp = (bool)GetStaticProp(typeof(Handles), "proportionalScale");
        typeof(Handles).GetProperty("handleLength", StaticAny)?.SetValue(null, 2.5f);
        typeof(Handles).GetProperty("proportionalScale", StaticAny)?.SetValue(null, true);
        var setLen = (float)GetStaticProp(typeof(Handles), "handleLength");
        var setProp = (bool)GetStaticProp(typeof(Handles), "proportionalScale");
        typeof(Handles).GetProperty("handleLength", StaticAny)?.SetValue(null, prevLen);
        typeof(Handles).GetProperty("proportionalScale", StaticAny)?.SetValue(null, prevProp);
        Put("helpers/props", prevLen, prevProp, setLen, setProp);

        // Cap meshes
        string MeshInfo(string prop)
        {
            var m = GetStaticProp(typeof(Handles), prop) as Mesh;
            return m == null ? "null" : $"{m.name}:{m.vertexCount}";
        }
        Put("helpers/meshes",
            MeshInfo("cubeMesh"), MeshInfo("coneMesh"), MeshInfo("cylinderMesh"),
            MeshInfo("sphereMesh"), MeshInfo("quadMesh"));

        // Camera view helpers
        var mView = Matrix4x4.TRS(new Vector3(1f, 2f, 3f), Quaternion.Euler(0f, 30f, 0f), Vector3.one);
        Put("helpers/cameraViewNoCam",
            Try(() => V((Vector3)InvokeStatic(typeof(Handles), "GetCameraViewFrom", new[] { typeof(Vector3), typeof(Matrix4x4) }, new Vector3(1f, 0f, 0f), mView))),
            (float)InvokeStatic(typeof(Handles), "GetCameraViewLerpForWorldAxis", new[] { typeof(Vector3), typeof(Vector3) }, Vector3.forward, Vector3.forward),
            (float)InvokeStatic(typeof(Handles), "GetCameraViewLerpForWorldAxis", new[] { typeof(Vector3), typeof(Vector3) }, Vector3.forward, Vector3.right),
            (float)InvokeStatic(typeof(Handles), "GetCameraViewLerpForWorldAxis", new[] { typeof(Vector3), typeof(Vector3) }, Vector3.forward, new Vector3(0f, 0.5f, 0.8660254f)),
            (float)InvokeStatic(typeof(Handles), "GetCameraViewLerpForWorldAxis", new[] { typeof(Vector3), typeof(Vector3) }, Vector3.forward, new Vector3(0f, 0.3f, 0.9539392f)),
            (float)InvokeStatic(typeof(Handles), "GetCameraViewLerpForWorldAxis", new[] { typeof(Vector3), typeof(Vector3) }, Vector3.forward, new Vector3(0f, 0.1f, 0.9949874f)),
            (float)InvokeStatic(typeof(Handles), "GetCameraViewLerpForWorldAxis", new[] { typeof(Vector3), typeof(Vector3) }, Vector3.forward, new Vector3(0f, 0.3f, -0.9539392f)),
            (float)InvokeStatic(typeof(Handles), "GetCameraViewLerpForWorldAxis", new[] { typeof(Vector3), typeof(Vector3) }, Vector3.forward, new Vector3(0f, 0.1f, -0.9949874f)));

        // HandleUtility.CalcParamOnConstraint & CalcPositionOnConstraint (perspective + ortho + null cam)
        var calcParam = typeof(HandleUtility).GetMethod("CalcParamOnConstraint", StaticAny);
        var calcPos = typeof(HandleUtility).GetMethod("CalcPositionOnConstraint", StaticAny);
        object CallCalcParam(Camera cam, Vector2 guiPos, Vector3 origin, Vector3 dir)
        {
            var args = new object[] { cam, guiPos, origin, dir, 0f };
            bool ok = (bool)calcParam.Invoke(null, args);
            return new object[] { ok, (float)args[4] };
        }
        object CallCalcPos(Camera cam, Vector2 guiPos, Vector3 origin, Vector3 dir)
        {
            var args = new object[] { cam, guiPos, origin, dir, Vector3.zero };
            bool ok = (bool)calcPos.Invoke(null, args);
            return new object[] { ok, V((Vector3)args[4]) };
        }
        Put("constraint/persp",
            CallCalcParam(m_Persp, new Vector2(160f, 90f), Vector3.zero, Vector3.right),
            CallCalcParam(m_Persp, new Vector2(200f, 90f), Vector3.zero, Vector3.right),
            CallCalcParam(m_Persp, new Vector2(160f, 60f), new Vector3(1f, 0f, 0f), Vector3.up),
            CallCalcParam(m_Persp, new Vector2(160f, 90f), Vector3.zero, Vector3.forward),
            CallCalcPos(m_Persp, new Vector2(200f, 90f), Vector3.zero, Vector3.right),
            CallCalcPos(m_Persp, new Vector2(160f, 60f), new Vector3(1f, 0f, 0f), Vector3.up),
            CallCalcParam(m_Persp, new Vector2(200f, 70f), new Vector3(1f, 2f, 0f), new Vector3(0f, 1f, 1f).normalized),
            CallCalcParam(m_Persp, new Vector2(160f, 90f), Vector3.zero, Vector3.zero),
            CallCalcParam(m_Persp, new Vector2(180f, 110f), new Vector3(1f, 2f, 3f), new Vector3(1f, 1f, 0f).normalized));
        // Also test CalcParamOnConstraint inside GUI (when GUIClip.visibleRect is valid!)
        Put("constraint/ortho",
            CallCalcParam(m_Ortho, new Vector2(160f, 90f), Vector3.zero, Vector3.right),
            CallCalcParam(m_Ortho, new Vector2(200f, 90f), Vector3.zero, Vector3.right),
            CallCalcPos(m_Ortho, new Vector2(200f, 90f), Vector3.zero, Vector3.right),
            CallCalcParam(m_Ortho, new Vector2(160f, 90f), Vector3.zero, Vector3.forward),
            CallCalcParam(m_Ortho, new Vector2(200f, 70f), new Vector3(1f, 2f, 0f), new Vector3(0f, 1f, 1f).normalized));
        Put("constraint/nullCam",
            Try(() => CallCalcParam(null, new Vector2(160f, 90f), Vector3.zero, Vector3.right)),
            Try(() => CallCalcPos(null, new Vector2(160f, 90f), Vector3.zero, Vector3.right)));

        // Outside OnGUI exception behavior for key manipulators
        Put("outside/throws",
            Try(() => Handles.Slider(Vector3.zero, Vector3.right)),
            Try(() => Handles.Slider2D(Vector3.zero, Vector3.forward, Vector3.right, Vector3.up, 1f, Handles.RectangleHandleCap, Vector2.zero)),
            Try(() => Handles.FreeMoveHandle(Vector3.zero, 1f, Vector3.zero, Handles.CircleHandleCap)),
            Try(() => Handles.Disc(Quaternion.identity, Vector3.zero, Vector3.forward, 1f, false, 0f)),
            Try(() => Handles.FreeRotateHandle(Quaternion.identity, Vector3.zero, 1f)),
            Try(() => Handles.ScaleSlider(1f, Vector3.zero, Vector3.right, Quaternion.identity, 1f, 0f)),
            Try(() => Handles.ScaleValueHandle(1f, Vector3.zero, Quaternion.identity, 1f, Handles.CubeHandleCap, 0f)),
            Try(() => Handles.RadiusHandle(Quaternion.identity, Vector3.zero, 1f)),
            Try(() => Handles.PositionHandle(Vector3.zero, Quaternion.identity)),
            Try(() => Handles.RotationHandle(Quaternion.identity, Vector3.zero)),
            Try(() => Handles.ScaleHandle(Vector3.one, Vector3.zero, Quaternion.identity)),
            Try(() => { var p = Vector3.zero; var r = Quaternion.identity; var s = Vector3.one; Handles.TransformHandle(ref p, ref r, ref s); return "ok"; }),
            Try(() => Handles.Button(Vector3.zero, Quaternion.identity, 1f, 1f, Handles.CubeHandleCap)));
    }

    static Event MouseEvt(EventType type, Vector2 pos, Vector2 delta = default, int button = 0, EventModifiers mods = EventModifiers.None) =>
        new Event { type = type, mousePosition = pos, delta = delta, button = button, modifiers = mods };

    void BeginStep(Event evt, Camera cam)
    {
        Event.current = evt;
        Handles.matrix = Matrix4x4.identity;
        Handles.color = Color.white;
        s_BeginHandles.Invoke(null, null);
        Handles.SetCamera(cam);
    }

    static readonly MethodInfo s_SetCurrentCamera = typeof(Handles).GetMethod("Internal_SetCurrentCamera", StaticAny);

    void EndStep()
    {
        s_EndHandles.Invoke(null, null);
        s_SetCurrentCamera.Invoke(null, new object[] { null });
    }

    void RunInsideGui()
    {
        if (m_GuiRan || Event.current.type != EventType.Layout) return;
        m_GuiRan = true;
        var realEvt = Event.current;
        var prevSnap = EditorSnapSettings.snapEnabled;
        var prevGridSnap = EditorSnapSettings.gridSnapEnabled;
        var prevMoveSnap = EditorSnapSettings.move;
        var prevRotateSnap = EditorSnapSettings.rotate;
        var prevScaleSnap = EditorSnapSettings.scale;
        var prevHot = GUIUtility.hotControl;
        var prevNearest = HandleUtility.nearestControl;
        var prevChanged = GUI.changed;
        try
        {
            EditorSnapSettings.snapEnabled = false;
            EditorSnapSettings.gridSnapEnabled = false;
            GUIUtility.hotControl = 0;

            // A. Camera view helpers inside GUI with camera (identity and non-identity matrix)
            var rotMat = Matrix4x4.TRS(new Vector3(5f, 0f, 0f), Quaternion.Euler(0f, 90f, 0f), Vector3.one);
            BeginStep(MouseEvt(EventType.Layout, new Vector2(160, 90)), m_Persp);
            var perspViewFrom = (Vector3)InvokeStatic(typeof(Handles), "GetCameraViewFrom", new[] { typeof(Vector3), typeof(Matrix4x4) }, Vector3.zero, Matrix4x4.identity);
            var perspViewOff = (Vector3)InvokeStatic(typeof(Handles), "GetCameraViewFrom", new[] { typeof(Vector3), typeof(Matrix4x4) }, new Vector3(2f, 1f, 0f), Matrix4x4.identity);
            var perspViewRot = (Vector3)InvokeStatic(typeof(Handles), "GetCameraViewFrom", new[] { typeof(Vector3), typeof(Matrix4x4) }, Vector3.zero, rotMat);
            EndStep();
            BeginStep(MouseEvt(EventType.Layout, new Vector2(160, 90)), m_Ortho);
            var orthoViewFrom = (Vector3)InvokeStatic(typeof(Handles), "GetCameraViewFrom", new[] { typeof(Vector3), typeof(Matrix4x4) }, new Vector3(2f, 1f, 0f), Matrix4x4.identity);
            var orthoViewRot = (Vector3)InvokeStatic(typeof(Handles), "GetCameraViewFrom", new[] { typeof(Vector3), typeof(Matrix4x4) }, Vector3.zero, rotMat);
            EndStep();
            Put("gui/cameraView", V(perspViewFrom), V(perspViewOff), V(orthoViewFrom), V(perspViewRot), V(orthoViewRot));

            // B. IsHovering, SetupHandleColor, GetFadedAxisColor
            BeginStep(MouseEvt(EventType.Repaint, new Vector2(160, 90)), m_Persp);
            HandleUtility.nearestControl = 500;
            GUIUtility.hotControl = 0;
            bool hovNearest = (bool)InvokeStatic(typeof(Handles), "IsHovering", new[] { typeof(int), typeof(Event) }, 500, Event.current);
            bool hovOther = (bool)InvokeStatic(typeof(Handles), "IsHovering", new[] { typeof(int), typeof(Event) }, 501, Event.current);
            GUIUtility.hotControl = 500;
            bool hovHot = (bool)InvokeStatic(typeof(Handles), "IsHovering", new[] { typeof(int), typeof(Event) }, 500, Event.current);
            GUIUtility.hotControl = 0;
            var setupMethod = typeof(Handles).GetMethod("SetupHandleColor", StaticAny);
            Handles.color = Color.red;
            object[] setupArgs = { 500, Event.current, Color.clear, 0f };
            setupMethod.Invoke(null, setupArgs);
            var afterHoverColor = Handles.color;
            var prevOutHover = (Color)setupArgs[2];
            var thickHover = (float)setupArgs[3];

            Handles.color = Color.red;
            GUIUtility.hotControl = 500;
            object[] setupHotArgs = { 500, Event.current, Color.clear, 0f };
            setupMethod.Invoke(null, setupHotArgs);
            var afterHotColor = Handles.color;
            var thickHot = (float)setupHotArgs[3];
            GUIUtility.hotControl = 0;

            Handles.color = Color.red;
            object[] setupIdleArgs = { 501, Event.current, Color.clear, 0f };
            setupMethod.Invoke(null, setupIdleArgs);
            var afterIdleColor = Handles.color;
            var thickIdle = (float)setupIdleArgs[3];

            var fadedNormal = (Color)InvokeStatic(typeof(Handles), "GetFadedAxisColor", new[] { typeof(Color), typeof(float), typeof(int) }, Color.red, 0.5f, 501);
            var fadedZero = (Color)InvokeStatic(typeof(Handles), "GetFadedAxisColor", new[] { typeof(Color), typeof(float), typeof(int) }, Color.red, 0f, 501);
            var fadedNearest = (Color)InvokeStatic(typeof(Handles), "GetFadedAxisColor", new[] { typeof(Color), typeof(float), typeof(int) }, Color.red, 0.5f, 500);
            var fadedClamped = (Color)InvokeStatic(typeof(Handles), "GetFadedAxisColor", new[] { typeof(Color), typeof(float), typeof(int) }, Color.red, 1.5f, 501);
            GUIUtility.hotControl = 500;
            var fadedHot = (Color)InvokeStatic(typeof(Handles), "GetFadedAxisColor", new[] { typeof(Color), typeof(float), typeof(int) }, Color.red, 0.5f, 500);
            GUIUtility.hotControl = 0;

            // IsHovering with a live SceneView (viewportsUnderMouse false vs true, Layout event too)
            bool hovSvFalse = false, hovSvTrueLayout = false;
            var tmpSv = ScriptableObject.CreateInstance<SceneView>();
            try
            {
                var motionProp = typeof(SceneView).GetProperty("sceneViewMotion", BindingFlags.Instance | BindingFlags.NonPublic | BindingFlags.Public);
                var motion = motionProp?.GetValue(tmpSv);
                var underMouseProp = motion?.GetType().GetProperty("viewportsUnderMouse", BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic);
                var layoutEvt = MouseEvt(EventType.Layout, new Vector2(160, 90));
                if (underMouseProp != null)
                {
                    underMouseProp.SetValue(motion, false);
                    hovSvFalse = (bool)InvokeStatic(typeof(Handles), "IsHovering", new[] { typeof(int), typeof(Event) }, 500, layoutEvt);
                    underMouseProp.SetValue(motion, true);
                    hovSvTrueLayout = (bool)InvokeStatic(typeof(Handles), "IsHovering", new[] { typeof(int), typeof(Event) }, 500, layoutEvt);
                    underMouseProp.SetValue(motion, false);
                }
            }
            finally { DestroyImmediate(tmpSv); }
            EndStep();
            Put("gui/hoverAndColor",
                hovNearest, hovOther, hovHot,
                C(prevOutHover), C(afterHoverColor), thickHover,
                C(afterHotColor), thickHot,
                C(afterIdleColor), thickIdle,
                C(fadedNormal), C(fadedZero), C(fadedHot),
                C(fadedNearest), C(fadedClamped),
                hovSvFalse, hovSvTrueLayout);

            // C. DistanceToRectangleInternalWorldSpace & CalcParamOnConstraint inside GUI
            BeginStep(MouseEvt(EventType.Layout, new Vector2(160, 90)), m_Persp);
            var distWorldCenter = (float)InvokeStatic(typeof(HandleUtility), "DistanceToRectangleInternalWorldSpace",
                new[] { typeof(Vector3), typeof(Quaternion), typeof(Vector2) }, Vector3.zero, Quaternion.identity, new Vector2(1f, 1f));
            Event.current.mousePosition = new Vector2(260, 90);
            var distWorldFar = (float)InvokeStatic(typeof(HandleUtility), "DistanceToRectangleInternalWorldSpace",
                new[] { typeof(Vector3), typeof(Quaternion), typeof(Vector2) }, Vector3.zero, Quaternion.identity, new Vector2(1f, 1f));
            Event.current.mousePosition = new Vector2(160, 10);
            var distWorldMiss = (float)InvokeStatic(typeof(HandleUtility), "DistanceToRectangleInternalWorldSpace",
                new[] { typeof(Vector3), typeof(Quaternion), typeof(Vector2) }, new Vector3(0f, -2f, 0f), Quaternion.Euler(90f, 0f, 0f), new Vector2(1f, 1f));

            var calcParamGui = typeof(HandleUtility).GetMethod("CalcParamOnConstraint", StaticAny);
            var calcPosGui = typeof(HandleUtility).GetMethod("CalcPositionOnConstraint", StaticAny);
            object GuiCalcParam(Camera cam, Vector2 guiPos, Vector3 origin, Vector3 dir)
            {
                var args = new object[] { cam, guiPos, origin, dir, 0f };
                bool ok = (bool)calcParamGui.Invoke(null, args);
                return new object[] { ok, (float)args[4] };
            }
            object GuiCalcPos(Camera cam, Vector2 guiPos, Vector3 origin, Vector3 dir)
            {
                var args = new object[] { cam, guiPos, origin, dir, Vector3.zero };
                bool ok = (bool)calcPosGui.Invoke(null, args);
                return new object[] { ok, V((Vector3)args[4]) };
            }
            var guiConstraints = new object[]
            {
                GuiCalcParam(m_Persp, new Vector2(160f, 90f), Vector3.zero, Vector3.right),
                GuiCalcParam(m_Persp, new Vector2(200f, 90f), Vector3.zero, Vector3.right),
                GuiCalcParam(m_Persp, new Vector2(160f, 60f), new Vector3(1f, 0f, 0f), Vector3.up),
                GuiCalcParam(m_Persp, new Vector2(160f, 90f), Vector3.zero, Vector3.forward),
                GuiCalcPos(m_Persp, new Vector2(200f, 90f), Vector3.zero, Vector3.right),
                GuiCalcParam(m_Ortho, new Vector2(200f, 90f), Vector3.zero, Vector3.right),
                GuiCalcPos(m_Ortho, new Vector2(200f, 90f), Vector3.zero, Vector3.right),
                GuiCalcParam(m_Persp, new Vector2(160f, 90f), Vector3.zero, new Vector3(0f, 0.02f, 1f).normalized),
            };
            EndStep();
            BeginStep(MouseEvt(EventType.Layout, new Vector2(160, 90)), m_Ortho);
            var orthoOffsetConstraint = GuiCalcParam(m_Ortho, new Vector2(160f, 90f), new Vector3(5f, 0f, 0f), new Vector3(0f, 1f, 1f).normalized);
            EndStep();
            Put("gui/distRectWorldSpace", distWorldCenter, distWorldFar, distWorldMiss);
            Put("gui/constraint", guiConstraints, orthoOffsetConstraint);

            // D. Handles.Button interaction: Layout -> MouseDown -> MouseUp on target vs off target
            RecordButton();

            // E. Handles.Slider 1D interaction (persp + ortho + snap)
            RecordSlider1D();

            // F. Handles.Slider2D interaction
            RecordSlider2D();

            // G. Handles.FreeMoveHandle interaction (persp + ortho + obsolete overload)
            RecordFreeMove();

            // H. Handles.Disc interaction
            RecordDisc();

            // I. Handles.FreeRotateHandle interaction
            RecordFreeRotate();

            // J. Handles.ScaleSlider & ScaleValueHandle interaction
            RecordScaleHandles();

            // K. Handles.RadiusHandle interaction
            RecordRadiusHandle();

            // L. Composite handles: PositionHandle / DoPositionHandle, RotationHandle / DoRotationHandle,
            //    ScaleHandle / DoScaleHandle, TransformHandle
            RecordCompositeHandles();
        }
        finally
        {
            EditorSnapSettings.snapEnabled = prevSnap;
            EditorSnapSettings.gridSnapEnabled = prevGridSnap;
            EditorSnapSettings.move = prevMoveSnap;
            EditorSnapSettings.rotate = prevRotateSnap;
            EditorSnapSettings.scale = prevScaleSnap;
            GUIUtility.hotControl = prevHot;
            HandleUtility.nearestControl = prevNearest;
            GUI.changed = prevChanged;
            Event.current = realEvt;
            Handles.SetCamera(null);
        }

        Finish();
    }

    void RecordButton()
    {
        var center = HandleUtility.WorldToGUIPointWithDepth(m_Persp, Vector3.zero);
        var cPos = new Vector2(center.x, center.y);
        var farPos = new Vector2(10f, 10f);
        const int id = 20001;

        var capEvents = new List<string>();
        Handles.CapFunction cap = (cid, pos, rot, sz, et) =>
        {
            capEvents.Add(et.ToString());
            Handles.CubeHandleCap(cid, pos, rot, sz, et);
        };

        // 1. Click on button -> returns true on MouseUp
        GUIUtility.hotControl = 0;
        GUI.changed = false;
        var internalButton = typeof(Handles).GetMethod("Button", StaticAny, null,
            new[] { typeof(int), typeof(Vector3), typeof(Quaternion), typeof(float), typeof(float), typeof(Handles.CapFunction) }, null);

        BeginStep(MouseEvt(EventType.Layout, cPos), m_Persp);
        bool rLayout = (bool)internalButton.Invoke(null, new object[] { id, Vector3.zero, Quaternion.identity, 1f, 1f, cap });
        int nearLayout = HandleUtility.nearestControl;
        EndStep();

        BeginStep(MouseEvt(EventType.MouseDown, cPos), m_Persp);
        bool rDown = (bool)internalButton.Invoke(null, new object[] { id, Vector3.zero, Quaternion.identity, 1f, 1f, cap });
        int hotDown = GUIUtility.hotControl;
        bool usedDown = Event.current.type == EventType.Used;
        EndStep();

        BeginStep(MouseEvt(EventType.MouseUp, cPos), m_Persp);
        bool rUp = (bool)internalButton.Invoke(null, new object[] { id, Vector3.zero, Quaternion.identity, 1f, 1f, cap });
        int hotUp = GUIUtility.hotControl;
        bool usedUp = Event.current.type == EventType.Used;
        bool changedUp = GUI.changed;
        EndStep();

        // 2. Release off button -> returns false
        GUIUtility.hotControl = 0;
        BeginStep(MouseEvt(EventType.Layout, cPos), m_Persp);
        internalButton.Invoke(null, new object[] { id, Vector3.zero, Quaternion.identity, 1f, 1f, cap });
        EndStep();
        BeginStep(MouseEvt(EventType.MouseDown, cPos), m_Persp);
        internalButton.Invoke(null, new object[] { id, Vector3.zero, Quaternion.identity, 1f, 1f, cap });
        EndStep();
        BeginStep(MouseEvt(EventType.Layout, farPos), m_Persp);
        internalButton.Invoke(null, new object[] { id, Vector3.zero, Quaternion.identity, 1f, 1f, cap });
        EndStep();
        BeginStep(MouseEvt(EventType.MouseUp, farPos), m_Persp);
        bool rUpOff = (bool)internalButton.Invoke(null, new object[] { id, Vector3.zero, Quaternion.identity, 1f, 1f, cap });
        int hotUpOff = GUIUtility.hotControl;
        EndStep();

        // 3. MouseMove does not invoke capFunction, middle-click works, Alt+left-click ignored
        int capBeforeMove = capEvents.Count;
        BeginStep(MouseEvt(EventType.MouseMove, cPos), m_Persp);
        internalButton.Invoke(null, new object[] { id, Vector3.zero, Quaternion.identity, 1f, 1f, cap });
        EndStep();
        bool moveNoCap = capEvents.Count == capBeforeMove;

        GUIUtility.hotControl = 0;
        BeginStep(MouseEvt(EventType.Layout, cPos), m_Persp);
        internalButton.Invoke(null, new object[] { id, Vector3.zero, Quaternion.identity, 1f, 1f, cap });
        EndStep();
        BeginStep(MouseEvt(EventType.MouseDown, cPos, default, 0, EventModifiers.Alt), m_Persp);
        internalButton.Invoke(null, new object[] { id, Vector3.zero, Quaternion.identity, 1f, 1f, cap });
        int hotAlt = GUIUtility.hotControl;
        EndStep();

        BeginStep(MouseEvt(EventType.MouseDown, cPos, default, 2), m_Persp);
        internalButton.Invoke(null, new object[] { id, Vector3.zero, Quaternion.identity, 1f, 1f, cap });
        bool hotMid = GUIUtility.hotControl == id;
        EndStep();
        BeginStep(MouseEvt(EventType.MouseUp, cPos, default, 2), m_Persp);
        bool rMidUp = (bool)internalButton.Invoke(null, new object[] { id, Vector3.zero, Quaternion.identity, 1f, 1f, cap });
        EndStep();

        Put("button/click", rLayout, nearLayout == id, rDown, hotDown == id, usedDown, rUp, hotUp, usedUp, changedUp, rUpOff, hotUpOff, capEvents.ToArray(), moveNoCap, hotAlt, hotMid, rMidUp);
    }

    void RecordSlider1D()
    {
        var origin = Vector3.zero;
        var dir = Vector3.right;
        var pGui = HandleUtility.WorldToGUIPointWithDepth(m_Persp, new Vector3(0.5f, 0f, 0f));
        var startMouse = new Vector2(pGui.x, pGui.y);
        var dragMouse = startMouse + new Vector2(40f, 0f);
        const int id = 20101;

        GUIUtility.hotControl = 0;
        GUI.changed = false;
        BeginStep(MouseEvt(EventType.Layout, startMouse), m_Persp);
        var posLayout = Handles.Slider(id, origin, dir, 1f, Handles.ArrowHandleCap, 0f);
        bool nearOk = HandleUtility.nearestControl == id;
        EndStep();

        BeginStep(MouseEvt(EventType.MouseDown, startMouse), m_Persp);
        var posDown = Handles.Slider(id, origin, dir, 1f, Handles.ArrowHandleCap, 0f);
        bool hotDown = GUIUtility.hotControl == id;
        bool usedDown = Event.current.type == EventType.Used;
        EndStep();

        BeginStep(MouseEvt(EventType.MouseDrag, dragMouse, dragMouse - startMouse), m_Persp);
        var posDrag = Handles.Slider(id, origin, dir, 1f, Handles.ArrowHandleCap, 0f);
        bool changedDrag = GUI.changed;
        bool usedDrag = Event.current.type == EventType.Used;
        EndStep();

        // With snapping (snap = 0.5f, Control/Command modifier held -> EditorSnapSettings.snapEnabled toggled via actionKey!)
        GUI.changed = false;
        var snapMods = Application.platform == RuntimePlatform.OSXEditor ? EventModifiers.Command : EventModifiers.Control;
        BeginStep(MouseEvt(EventType.MouseDrag, dragMouse, dragMouse - startMouse, 0, snapMods), m_Persp);
        var posDragSnap = Handles.Slider(id, origin, dir, 1f, Handles.ArrowHandleCap, 0.5f);
        EndStep();

        BeginStep(MouseEvt(EventType.MouseUp, dragMouse), m_Persp);
        var posUp = Handles.Slider(id, posDrag, dir, 1f, Handles.ArrowHandleCap, 0f);
        int hotUp = GUIUtility.hotControl;
        bool usedUp = Event.current.type == EventType.Used;
        EndStep();

        Put("slider1d/persp", V(posLayout), nearOk, V(posDown), hotDown, usedDown, V(posDrag), changedDrag, usedDrag, V(posDragSnap), V(posUp), hotUp, usedUp);

        // Ortho + offset overload
        var pOrtho = HandleUtility.WorldToGUIPointWithDepth(m_Ortho, new Vector3(0.5f, 0f, 0f));
        var oStart = new Vector2(pOrtho.x, pOrtho.y);
        var oDrag = oStart + new Vector2(36f, 0f);
        const int id2 = 20102;
        GUIUtility.hotControl = 0;
        GUI.changed = false;
        BeginStep(MouseEvt(EventType.Layout, oStart), m_Ortho);
        Handles.Slider(id2, origin, new Vector3(0.2f, 0f, 0f), dir, 1f, Handles.ArrowHandleCap, 0f);
        bool nearOrtho = HandleUtility.nearestControl == id2;
        EndStep();
        BeginStep(MouseEvt(EventType.MouseDown, oStart), m_Ortho);
        Handles.Slider(id2, origin, new Vector3(0.2f, 0f, 0f), dir, 1f, Handles.ArrowHandleCap, 0f);
        EndStep();
        BeginStep(MouseEvt(EventType.MouseDrag, oDrag, oDrag - oStart), m_Ortho);
        var posOrthoDrag = Handles.Slider(id2, origin, new Vector3(0.2f, 0f, 0f), dir, 1f, Handles.ArrowHandleCap, 0f);
        EndStep();
        BeginStep(MouseEvt(EventType.MouseUp, oDrag), m_Ortho);
        Handles.Slider(id2, posOrthoDrag, new Vector3(0.2f, 0f, 0f), dir, 1f, Handles.ArrowHandleCap, 0f);
        EndStep();
        Put("slider1d/ortho", nearOrtho, V(posOrthoDrag));

        // Depth-angled axis (tests 3D CalcPositionOnConstraint vs 2D CalcLineTranslation), Alt+Click guard, gridSnapActive
        var angDir = new Vector3(0.5f, 0f, 0.8660254f);
        var angCenter = HandleUtility.WorldToGUIPointWithDepth(m_Persp, origin);
        var angStart = new Vector2(angCenter.x, angCenter.y);
        var angDrag = angStart + new Vector2(40f, 0f);
        const int id3 = 20103;
        GUIUtility.hotControl = 0;
        BeginStep(MouseEvt(EventType.Layout, angStart), m_Persp);
        Handles.Slider(id3, origin, angDir, 1f, Handles.CubeHandleCap, 0f);
        EndStep();
        BeginStep(MouseEvt(EventType.MouseDown, angStart, default, 0, EventModifiers.Alt), m_Persp);
        Handles.Slider(id3, origin, angDir, 1f, Handles.CubeHandleCap, 0f);
        int hotAlt1d = GUIUtility.hotControl;
        EndStep();
        BeginStep(MouseEvt(EventType.MouseDown, angStart), m_Persp);
        Handles.Slider(id3, origin, angDir, 1f, Handles.CubeHandleCap, 0f);
        EndStep();
        BeginStep(MouseEvt(EventType.MouseDrag, angDrag, angDrag - angStart), m_Persp);
        var posAngled = Handles.Slider(id3, origin, angDir, 1f, Handles.CubeHandleCap, 0f);
        EndStep();
        var prevTool = Tools.current;
        var prevPivot = Tools.pivotRotation;
        Tools.pivotRotation = PivotRotation.Global;
        Tools.current = Tool.Move;
        EditorSnapSettings.gridSnapEnabled = true;
        EditorSnapSettings.snapEnabled = true;
        bool gridActive1d = EditorSnapSettings.gridSnapActive;
        BeginStep(MouseEvt(EventType.MouseDrag, angDrag, angDrag - angStart), m_Persp);
        var posAngledGrid = Handles.Slider(id3, origin, angDir, 1f, Handles.CubeHandleCap, 0f);
        EndStep();
        EditorSnapSettings.gridSnapEnabled = false;
        EditorSnapSettings.snapEnabled = false;
        Tools.current = prevTool;
        Tools.pivotRotation = prevPivot;
        BeginStep(MouseEvt(EventType.MouseUp, angDrag), m_Persp);
        Handles.Slider(id3, posAngled, angDir, 1f, Handles.CubeHandleCap, 0f);
        EndStep();
        Put("slider1d/angledAndSnap", hotAlt1d, V(posAngled), gridActive1d, V(posAngledGrid));
    }

    void RecordSlider2D()
    {
        var origin = Vector3.zero;
        var pGui = HandleUtility.WorldToGUIPointWithDepth(m_Persp, origin);
        var startMouse = new Vector2(pGui.x, pGui.y);
        var dragMouse = startMouse + new Vector2(30f, -20f);
        const int id = 20201;

        GUIUtility.hotControl = 0;
        GUI.changed = false;
        BeginStep(MouseEvt(EventType.Layout, startMouse), m_Persp);
        var posLayout = Handles.Slider2D(id, origin, Vector3.zero, Vector3.forward, Vector3.right, Vector3.up, 1f, Handles.RectangleHandleCap, Vector2.zero, false);
        bool nearOk = HandleUtility.nearestControl == id;
        EndStep();

        BeginStep(MouseEvt(EventType.MouseDown, startMouse), m_Persp);
        var posDown = Handles.Slider2D(id, origin, Vector3.zero, Vector3.forward, Vector3.right, Vector3.up, 1f, Handles.RectangleHandleCap, Vector2.zero, false);
        bool hotDown = GUIUtility.hotControl == id;
        EndStep();

        BeginStep(MouseEvt(EventType.MouseDrag, dragMouse, dragMouse - startMouse), m_Persp);
        var posDrag = Handles.Slider2D(id, origin, Vector3.zero, Vector3.forward, Vector3.right, Vector3.up, 1f, Handles.RectangleHandleCap, Vector2.zero, false);
        bool changedDrag = GUI.changed;
        EndStep();

        var snapMods = Application.platform == RuntimePlatform.OSXEditor ? EventModifiers.Command : EventModifiers.Control;
        BeginStep(MouseEvt(EventType.MouseDrag, dragMouse, dragMouse - startMouse, 0, snapMods), m_Persp);
        var posDragSnap = Handles.Slider2D(id, origin, Vector3.zero, Vector3.forward, Vector3.right, Vector3.up, 1f, Handles.RectangleHandleCap, new Vector2(0.5f, 0.5f), false);
        EndStep();

        BeginStep(MouseEvt(EventType.MouseUp, dragMouse), m_Persp);
        var posUp = Handles.Slider2D(id, posDrag, Vector3.zero, Vector3.forward, Vector3.right, Vector3.up, 1f, Handles.RectangleHandleCap, Vector2.zero, false);
        int hotUp = GUIUtility.hotControl;
        EndStep();

        Put("slider2d/persp", V(posLayout), nearOk, V(posDown), hotDown, V(posDrag), changedDrag, V(posDragSnap), V(posUp), hotUp);

        // Slider2D edge cases: plane miss on drag leaves pos & GUI.changed untouched; gridSnapEnabled; Camera.current == null (2D)
        const int id2 = 20202;
        var hOrigin = new Vector3(0f, -2f, 0f);
        var hGui = HandleUtility.WorldToGUIPointWithDepth(m_Persp, hOrigin);
        var hStart = new Vector2(hGui.x, hGui.y);
        var hMiss = new Vector2(160f, 10f); // ray aims above horizon, misses horizontal Y=-2 plane
        GUIUtility.hotControl = 0;
        GUI.changed = false;
        BeginStep(MouseEvt(EventType.Layout, hStart), m_Persp);
        Handles.Slider2D(id2, hOrigin, Vector3.zero, Vector3.up, Vector3.right, Vector3.forward, 1f, Handles.CubeHandleCap, Vector2.zero, false);
        EndStep();
        BeginStep(MouseEvt(EventType.MouseDown, hStart), m_Persp);
        Handles.Slider2D(id2, hOrigin, Vector3.zero, Vector3.up, Vector3.right, Vector3.forward, 1f, Handles.CubeHandleCap, Vector2.zero, false);
        bool hotMiss = GUIUtility.hotControl == id2;
        EndStep();
        GUI.changed = false;
        BeginStep(MouseEvt(EventType.MouseDrag, hMiss, hMiss - hStart), m_Persp);
        var posMiss = Handles.Slider2D(id2, hOrigin, Vector3.zero, Vector3.up, Vector3.right, Vector3.forward, 1f, Handles.CubeHandleCap, Vector2.zero, false);
        bool changedMiss = GUI.changed;
        EndStep();
        BeginStep(MouseEvt(EventType.MouseUp, hMiss), m_Persp);
        Handles.Slider2D(id2, hOrigin, Vector3.zero, Vector3.up, Vector3.right, Vector3.forward, 1f, Handles.CubeHandleCap, Vector2.zero, false);
        EndStep();

        // Grid snap on XY plane
        const int id3 = 20203;
        var prevTool2d = Tools.current;
        var prevPivot2d = Tools.pivotRotation;
        Tools.pivotRotation = PivotRotation.Global;
        Tools.current = Tool.Move;
        EditorSnapSettings.gridSnapEnabled = true;
        EditorSnapSettings.snapEnabled = true;
        bool gridActive2d = EditorSnapSettings.gridSnapActive;
        GUIUtility.hotControl = 0;
        BeginStep(MouseEvt(EventType.Layout, startMouse), m_Persp);
        Handles.Slider2D(id3, origin, Vector3.zero, Vector3.forward, Vector3.right, Vector3.up, 1f, Handles.RectangleHandleCap, Vector2.zero, false);
        EndStep();
        BeginStep(MouseEvt(EventType.MouseDown, startMouse), m_Persp);
        Handles.Slider2D(id3, origin, Vector3.zero, Vector3.forward, Vector3.right, Vector3.up, 1f, Handles.RectangleHandleCap, Vector2.zero, false);
        EndStep();
        BeginStep(MouseEvt(EventType.MouseDrag, dragMouse, dragMouse - startMouse), m_Persp);
        var posGrid2D = Handles.Slider2D(id3, origin, Vector3.zero, Vector3.forward, Vector3.right, Vector3.up, 1f, Handles.RectangleHandleCap, Vector2.zero, false);
        EndStep();
        BeginStep(MouseEvt(EventType.MouseUp, dragMouse), m_Persp);
        Handles.Slider2D(id3, posGrid2D, Vector3.zero, Vector3.forward, Vector3.right, Vector3.up, 1f, Handles.RectangleHandleCap, Vector2.zero, false);
        EndStep();
        EditorSnapSettings.gridSnapEnabled = false;
        EditorSnapSettings.snapEnabled = false;
        Tools.current = prevTool2d;
        Tools.pivotRotation = prevPivot2d;

        Put("slider2d/edgeCases", hotMiss, V(posMiss), changedMiss, gridActive2d, V(posGrid2D));
    }

    void RecordFreeMove()
    {
        var origin = new Vector3(0.5f, -0.25f, 0f);
        var pGui = HandleUtility.WorldToGUIPointWithDepth(m_Persp, origin);
        var startMouse = new Vector2(pGui.x, pGui.y);
        var dragMouse = startMouse + new Vector2(25f, -15f);
        const int id = 20301;

        GUIUtility.hotControl = 0;
        GUI.changed = false;
        BeginStep(MouseEvt(EventType.Layout, startMouse), m_Persp);
        var posLayout = Handles.FreeMoveHandle(id, origin, 0.5f, Vector3.zero, Handles.CircleHandleCap);
        bool nearOk = HandleUtility.nearestControl == id;
        EndStep();

        BeginStep(MouseEvt(EventType.MouseDown, startMouse), m_Persp);
        var posDown = Handles.FreeMoveHandle(id, origin, 0.5f, Vector3.zero, Handles.CircleHandleCap);
        bool hotDown = GUIUtility.hotControl == id;
        EndStep();

        BeginStep(MouseEvt(EventType.MouseDrag, dragMouse, dragMouse - startMouse), m_Persp);
        var posDrag = Handles.FreeMoveHandle(id, origin, 0.5f, Vector3.zero, Handles.CircleHandleCap);
        bool changedDrag = GUI.changed;
        EndStep();

        // Repeated drag at same mousePosition (must move 1x, not 2x) + shift suppresses snap
        BeginStep(MouseEvt(EventType.MouseDrag, dragMouse, dragMouse - startMouse), m_Persp);
        var posDragRepeat = Handles.FreeMoveHandle(id, origin, 0.5f, Vector3.zero, Handles.CircleHandleCap);
        EndStep();

        var snapMods = Application.platform == RuntimePlatform.OSXEditor ? EventModifiers.Command : EventModifiers.Control;
        BeginStep(MouseEvt(EventType.MouseDrag, dragMouse, dragMouse - startMouse, 0, snapMods), m_Persp);
        var posDragSnap = Handles.FreeMoveHandle(id, origin, 0.5f, new Vector3(0.5f, 0.5f, 0.5f), Handles.CircleHandleCap);
        EndStep();

        BeginStep(MouseEvt(EventType.MouseDrag, dragMouse, dragMouse - startMouse, 0, EventModifiers.Shift), m_Persp);
        EditorSnapSettings.snapEnabled = true;
        var posDragShift = Handles.FreeMoveHandle(id, origin, 0.5f, new Vector3(0.5f, 0.5f, 0.5f), Handles.CircleHandleCap);
        EditorSnapSettings.snapEnabled = false;
        EndStep();

        BeginStep(MouseEvt(EventType.MouseUp, dragMouse), m_Persp);
        var posUp = Handles.FreeMoveHandle(id, posDrag, 0.5f, Vector3.zero, Handles.CircleHandleCap);
        int hotUp = GUIUtility.hotControl;
        EndStep();

        Put("freemove/persp", V(posLayout), nearOk, V(posDown), hotDown, V(posDrag), changedDrag, V(posUp), hotUp);
        Put("freemove/repeatedAndShift", V(posDragRepeat), V(posDragSnap), V(posDragShift));
    }

    void RecordDisc()
    {
        var center = Vector3.zero;
        var axis = Vector3.forward;
        float radius = 2f;
        var edgeWorld = new Vector3(radius, 0f, 0f);
        var pGui = HandleUtility.WorldToGUIPointWithDepth(m_Persp, edgeWorld);
        var startMouse = new Vector2(pGui.x, pGui.y);
        var dragMouse = startMouse + new Vector2(0f, -35f);
        const int id = 20401;

        GUIUtility.hotControl = 0;
        GUI.changed = false;
        BeginStep(MouseEvt(EventType.Layout, startMouse), m_Persp);
        var rotLayout = Handles.Disc(id, Quaternion.identity, center, axis, radius, false, 0f);
        bool nearOk = HandleUtility.nearestControl == id;
        EndStep();

        BeginStep(MouseEvt(EventType.MouseDown, startMouse), m_Persp);
        var rotDown = Handles.Disc(id, Quaternion.identity, center, axis, radius, false, 0f);
        bool hotDown = GUIUtility.hotControl == id;
        EndStep();

        BeginStep(MouseEvt(EventType.MouseDrag, dragMouse, dragMouse - startMouse), m_Persp);
        var rotDrag = Handles.Disc(id, Quaternion.identity, center, axis, radius, false, 0f);
        bool changedDrag = GUI.changed;
        EndStep();

        var snapMods = Application.platform == RuntimePlatform.OSXEditor ? EventModifiers.Command : EventModifiers.Control;
        BeginStep(MouseEvt(EventType.MouseDrag, dragMouse, dragMouse - startMouse, 0, snapMods), m_Persp);
        var rotDragSnap = Handles.Disc(id, Quaternion.identity, center, axis, radius, false, 15f);
        EndStep();

        BeginStep(MouseEvt(EventType.MouseUp, dragMouse), m_Persp);
        var rotUp = Handles.Disc(id, rotDrag, center, axis, radius, false, 0f);
        int hotUp = GUIUtility.hotControl;
        EndStep();

        Put("disc/persp", Q(rotLayout), nearOk, Q(rotDown), hotDown, Q(rotDrag), changedDrag, Q(rotDragSnap), Q(rotUp), hotUp);

        // Disc edge cases: 12px pick (* 0.3f <= 5), enableRayDrag=true without Shift+ActionKey, gridSnapEnabled+snapEnabled still snaps
        const int id2 = 20402;
        var pick12 = startMouse + new Vector2(12f, 0f);
        GUIUtility.hotControl = 0;
        BeginStep(MouseEvt(EventType.Layout, pick12), m_Persp);
        Handles.Disc(id2, Quaternion.identity, center, axis, radius, false, 0f);
        bool near12 = HandleUtility.nearestControl == id2;
        EndStep();

        var discType = typeof(Handles).Assembly.GetType("UnityEditorInternal.Disc");
        var discDo10 = discType.GetMethod("Do", StaticAny, null,
            new[] { typeof(int), typeof(Quaternion), typeof(Vector3), typeof(Vector3), typeof(float), typeof(bool), typeof(float), typeof(bool), typeof(bool), typeof(Color) }, null);
        GUIUtility.hotControl = 0;
        BeginStep(MouseEvt(EventType.Layout, startMouse), m_Persp);
        discDo10.Invoke(null, new object[] { id2, Quaternion.identity, center, axis, radius, false, 15f, true, true, Handles.secondaryColor });
        EndStep();
        BeginStep(MouseEvt(EventType.MouseDown, startMouse), m_Persp);
        discDo10.Invoke(null, new object[] { id2, Quaternion.identity, center, axis, radius, false, 15f, true, true, Handles.secondaryColor });
        EndStep();
        BeginStep(MouseEvt(EventType.MouseDrag, dragMouse, dragMouse - startMouse), m_Persp);
        var rotRayFlagNoMods = (Quaternion)discDo10.Invoke(null, new object[] { id2, Quaternion.identity, center, axis, radius, false, 0f, true, true, Handles.secondaryColor });
        EndStep();
        EditorSnapSettings.gridSnapEnabled = true;
        EditorSnapSettings.snapEnabled = true;
        BeginStep(MouseEvt(EventType.MouseDrag, dragMouse, Vector2.zero), m_Persp);
        var rotGridSnap = (Quaternion)discDo10.Invoke(null, new object[] { id2, Quaternion.identity, center, axis, radius, false, 15f, true, true, Handles.secondaryColor });
        EndStep();
        EditorSnapSettings.gridSnapEnabled = false;
        EditorSnapSettings.snapEnabled = false;
        BeginStep(MouseEvt(EventType.MouseUp, dragMouse), m_Persp);
        discDo10.Invoke(null, new object[] { id2, rotRayFlagNoMods, center, axis, radius, false, 0f, true, true, Handles.secondaryColor });
        EndStep();
        Put("disc/edgeCases", near12, Q(rotRayFlagNoMods), Q(rotGridSnap));
    }

    void RecordFreeRotate()
    {
        var center = Vector3.zero;
        var pGui = HandleUtility.WorldToGUIPointWithDepth(m_Persp, center);
        var startMouse = new Vector2(pGui.x, pGui.y);
        var dragMouse = startMouse + new Vector2(30f, -15f);
        const int id = 20501;

        GUIUtility.hotControl = 0;
        GUI.changed = false;
        BeginStep(MouseEvt(EventType.Layout, startMouse), m_Persp);
        var rotLayout = Handles.FreeRotateHandle(id, Quaternion.identity, center, 2f);
        bool nearOk = HandleUtility.nearestControl == id;
        EndStep();

        BeginStep(MouseEvt(EventType.MouseDown, startMouse), m_Persp);
        var rotDown = Handles.FreeRotateHandle(id, Quaternion.identity, center, 2f);
        bool hotDown = GUIUtility.hotControl == id;
        EndStep();

        BeginStep(MouseEvt(EventType.MouseDrag, dragMouse, dragMouse - startMouse), m_Persp);
        var rotDrag = Handles.FreeRotateHandle(id, Quaternion.identity, center, 2f);
        bool changedDrag = GUI.changed;
        EndStep();

        BeginStep(MouseEvt(EventType.MouseDrag, dragMouse, dragMouse - startMouse, 0, EventModifiers.Shift), m_Persp);
        var rotShift = Handles.FreeRotateHandle(id, Quaternion.identity, center, 2f);
        EndStep();

        BeginStep(MouseEvt(EventType.MouseUp, dragMouse), m_Persp);
        var rotUp = Handles.FreeRotateHandle(id, rotDrag, center, 2f);
        int hotUp = GUIUtility.hotControl;
        EndStep();

        // Scaled matrix keeps FreeRotate Layout pick radius unscaled
        const int id2 = 20502;
        var edgeOutside1x = startMouse + new Vector2(45f, 0f); // radius=1f projects to ~15.6px, 3x would be ~46.8px
        GUIUtility.hotControl = 0;
        BeginStep(MouseEvt(EventType.Layout, edgeOutside1x), m_Persp);
        Handles.matrix = Matrix4x4.Scale(Vector3.one * 3f);
        Handles.FreeRotateHandle(id2, Quaternion.identity, center, 1f);
        bool nearScaled = HandleUtility.nearestControl == id2;
        Handles.matrix = Matrix4x4.identity;
        EndStep();

        Put("freerotate/persp", Q(rotLayout), nearOk, Q(rotDown), hotDown, Q(rotDrag), changedDrag, Q(rotUp), hotUp);
        Put("freerotate/shiftAndMatrix", Q(rotShift), nearScaled);
    }

    void RecordScaleHandles()
    {
        var center = Vector3.zero;
        // ScaleSlider along +X
        var pTip = HandleUtility.WorldToGUIPointWithDepth(m_Persp, new Vector3(1f, 0f, 0f));
        var startMouse = new Vector2(pTip.x, pTip.y);
        var dragMouse = startMouse + new Vector2(30f, 0f);
        const int idAxis = 20601;

        GUIUtility.hotControl = 0;
        GUI.changed = false;
        BeginStep(MouseEvt(EventType.Layout, startMouse), m_Persp);
        float sLayout = Handles.ScaleSlider(idAxis, 1f, center, Vector3.right, Quaternion.identity, 1f, 0f);
        bool nearAxis = HandleUtility.nearestControl == idAxis;
        EndStep();

        BeginStep(MouseEvt(EventType.MouseDown, startMouse), m_Persp);
        float sDown = Handles.ScaleSlider(idAxis, 1f, center, Vector3.right, Quaternion.identity, 1f, 0f);
        bool hotAxis = GUIUtility.hotControl == idAxis;
        EndStep();

        BeginStep(MouseEvt(EventType.MouseDrag, dragMouse, dragMouse - startMouse), m_Persp);
        float sDrag = Handles.ScaleSlider(idAxis, 1f, center, Vector3.right, Quaternion.identity, 1f, 0f);
        bool changedAxis = GUI.changed;
        EndStep();

        BeginStep(MouseEvt(EventType.MouseUp, dragMouse), m_Persp);
        float sUp = Handles.ScaleSlider(idAxis, sDrag, center, Vector3.right, Quaternion.identity, 1f, 0f);
        int hotAxisUp = GUIUtility.hotControl;
        EndStep();

        Put("scaleslider/persp", sLayout, nearAxis, sDown, hotAxis, sDrag, changedAxis, sUp, hotAxisUp);

        // ScaleSlider with size=2, snap=0.5 (tests snapping 1 + trans/size + Handles.handleLength update)
        const int idAxis2 = 20603;
        var pTip2 = HandleUtility.WorldToGUIPointWithDepth(m_Persp, new Vector3(2f, 0f, 0f));
        var sStart2 = new Vector2(pTip2.x, pTip2.y);
        var sDrag2 = sStart2 + new Vector2(25f, 0f);
        GUIUtility.hotControl = 0;
        EditorSnapSettings.snapEnabled = true;
        BeginStep(MouseEvt(EventType.Layout, sStart2), m_Persp);
        Handles.ScaleSlider(idAxis2, 1f, center, Vector3.right, Quaternion.identity, 2f, 0.5f);
        EndStep();
        BeginStep(MouseEvt(EventType.MouseDown, sStart2), m_Persp);
        Handles.ScaleSlider(idAxis2, 1f, center, Vector3.right, Quaternion.identity, 2f, 0.5f);
        EndStep();
        BeginStep(MouseEvt(EventType.MouseDrag, sDrag2, sDrag2 - sStart2), m_Persp);
        float sDragSnap2 = Handles.ScaleSlider(idAxis2, 1f, center, Vector3.right, Quaternion.identity, 2f, 0.5f);
        EndStep();
        BeginStep(MouseEvt(EventType.Repaint, sDrag2), m_Persp);
        Handles.ScaleSlider(idAxis2, sDragSnap2, center, Vector3.right, Quaternion.identity, 2f, 0.5f);
        float handleLenHot = (float)GetStaticProp(typeof(Handles), "handleLength");
        EndStep();
        BeginStep(MouseEvt(EventType.MouseUp, sDrag2), m_Persp);
        Handles.ScaleSlider(idAxis2, sDragSnap2, center, Vector3.right, Quaternion.identity, 2f, 0.5f);
        EndStep();
        EditorSnapSettings.snapEnabled = false;
        Put("scaleslider/snapAndHandleLength", sDragSnap2, handleLenHot);

        // ScaleValueHandle (SliderScale.DoCenter) without SceneView
        var pCenter = HandleUtility.WorldToGUIPointWithDepth(m_Persp, center);
        var cStart = new Vector2(pCenter.x, pCenter.y);
        var cDrag = cStart + new Vector2(20f, 0f);
        const int idCenter = 20602;

        GUIUtility.hotControl = 0;
        GUI.changed = false;
        BeginStep(MouseEvt(EventType.Layout, cStart), m_Persp);
        float vLayout = Handles.ScaleValueHandle(idCenter, 2f, center, Quaternion.identity, 1f, Handles.CubeHandleCap, 0f);
        bool nearCenter = HandleUtility.nearestControl == idCenter;
        EndStep();

        BeginStep(MouseEvt(EventType.MouseDown, cStart), m_Persp);
        var vDown = Try(() => Handles.ScaleValueHandle(idCenter, 2f, center, Quaternion.identity, 1f, Handles.CubeHandleCap, 0f));
        bool hotCenter = GUIUtility.hotControl == idCenter;
        EndStep();

        GUIUtility.hotControl = idCenter;
        BeginStep(MouseEvt(EventType.MouseDrag, cDrag, cDrag - cStart), m_Persp);
        var vDrag = Try(() => Handles.ScaleValueHandle(idCenter, 2f, center, Quaternion.identity, 1f, Handles.CubeHandleCap, 0f));
        bool changedCenter = GUI.changed;
        EndStep();

        BeginStep(MouseEvt(EventType.MouseUp, cDrag), m_Persp);
        var vUp = Try(() => Handles.ScaleValueHandle(idCenter, vDrag is float vf ? vf : 2f, center, Quaternion.identity, 1f, Handles.CubeHandleCap, 0f));
        int hotCenterUp = GUIUtility.hotControl;
        EndStep();

        Put("scalevalue/persp", vLayout, nearCenter, vDown, hotCenter, vDrag, changedCenter, vUp, hotCenterUp);

        // ScaleValueHandle WITH an active SceneView (tests size*0.15f pick + multiplicative drag along (cam.right+cam.up).normalized)
        const int idCenterSv = 20604;
        var cDragSv = cStart + new Vector2(20f, -20f);
        var sv = ScriptableObject.CreateInstance<SceneView>();
        try
        {
            sv.camera.transform.SetPositionAndRotation(new Vector3(0f, 0f, -10f), Quaternion.identity);
            GUIUtility.hotControl = 0;
            // Offset 12px from center: size=1 -> cap=0.15 (~2.3px half-width), so 12px misses (would hit if cap were 1.0 ~15.6px!)
            BeginStep(MouseEvt(EventType.Layout, cStart + new Vector2(12f, 0f)), m_Persp);
            Handles.ScaleValueHandle(idCenterSv, 2f, center, Quaternion.identity, 1f, Handles.CubeHandleCap, 0f);
            bool near12Px = HandleUtility.nearestControl == idCenterSv;
            EndStep();

            BeginStep(MouseEvt(EventType.Layout, cStart), m_Persp);
            Handles.ScaleValueHandle(idCenterSv, 2f, center, Quaternion.identity, 1f, Handles.CubeHandleCap, 0f);
            bool nearSv = HandleUtility.nearestControl == idCenterSv;
            EndStep();
            BeginStep(MouseEvt(EventType.MouseDown, cStart), m_Persp);
            Handles.ScaleValueHandle(idCenterSv, 2f, center, Quaternion.identity, 1f, Handles.CubeHandleCap, 0f);
            bool hotSv = GUIUtility.hotControl == idCenterSv;
            EndStep();
            BeginStep(MouseEvt(EventType.MouseDrag, cDragSv, cDragSv - cStart), m_Persp);
            float vDragSv = Handles.ScaleValueHandle(idCenterSv, 2f, center, Quaternion.identity, 1f, Handles.CubeHandleCap, 0f);
            EndStep();
            BeginStep(MouseEvt(EventType.MouseUp, cDragSv), m_Persp);
            Handles.ScaleValueHandle(idCenterSv, vDragSv, center, Quaternion.identity, 1f, Handles.CubeHandleCap, 0f);
            int hotSvUp = GUIUtility.hotControl;
            EndStep();
            Put("scalevalue/sceneView", near12Px, nearSv, hotSv, vDragSv, hotSvUp);
        }
        finally { DestroyImmediate(sv); }
    }

    void RecordRadiusHandle()
    {
        var center = Vector3.zero;
        float radius = 2f;
        var pRight = HandleUtility.WorldToGUIPointWithDepth(m_Persp, new Vector3(radius, 0f, 0f));
        var startMouse = new Vector2(pRight.x, pRight.y);
        var dragMouse = startMouse + new Vector2(30f, 0f);

        GUIUtility.hotControl = 0;
        GUI.changed = false;
        BeginStep(MouseEvt(EventType.Layout, startMouse), m_Persp);
        int idBefore = GUIUtility.GetControlID(FocusType.Passive);
        float rLayout = Handles.RadiusHandle(Quaternion.identity, center, radius, false);
        int idAfter = GUIUtility.GetControlID(FocusType.Passive);
        int nearId = HandleUtility.nearestControl;
        EndStep();

        // Now drive via fixed IDs by resetting the control-ID sequence via Layout? No, just use same frame's nearestControl:
        // Record control-ID count consumed by RadiusHandle (idAfter - idBefore - 1) and test a full Layout+Down+Drag+Up where we keep the same IDs by calling RadiusHandle on Layout with same control-ID slot?
        // In IMGUI each call to GetControlID advances within one OnGUI; we can check count and test RadiusHandle with handlesOnly=true too.
        BeginStep(MouseEvt(EventType.Layout, startMouse), m_Persp);
        int idBeforeOnly = GUIUtility.GetControlID(FocusType.Passive);
        float rOnly = Handles.RadiusHandle(Quaternion.identity, center, radius, true);
        int idAfterOnly = GUIUtility.GetControlID(FocusType.Passive);
        EndStep();

        Put("radius/layout", rLayout, idAfter - idBefore - 1, nearId != 0, rOnly, idAfterOnly - idBeforeOnly - 1);

        // Camera-angle filter: looking +Z, mouse at center (160, 90) skips +Z/-Z handles -> nearestControl == 0
        var cGui = HandleUtility.WorldToGUIPointWithDepth(m_Persp, center);
        GUIUtility.hotControl = 0;
        BeginStep(MouseEvt(EventType.Layout, new Vector2(cGui.x, cGui.y)), m_Persp);
        Handles.RadiusHandle(Quaternion.identity, center, radius, false);
        int nearZCenter = HandleUtility.nearestControl;
        EndStep();
        Put("radius/angleFilter", nearZCenter);
    }

    void RecordCompositeHandles()
    {
        var pos = Vector3.zero;
        var rot = Quaternion.identity;
        var scale = Vector3.one;
        var pCenter = HandleUtility.WorldToGUIPointWithDepth(m_Persp, pos);
        var cMouse = new Vector2(pCenter.x, pCenter.y);

        // Note: PositionHandleIds / RotationHandleIds are public structs whose members stay stubbed in
        // this 0-new-public-types batch; test public PositionHandle(pos, rot) / DoPositionHandle /
        // RotationHandle(rot, pos) / DoRotationHandle / ScaleHandle / DoScaleHandle / TransformHandle!
        GUIUtility.hotControl = 0;
        BeginStep(MouseEvt(EventType.Layout, cMouse), m_Persp);
        int b0 = GUIUtility.GetControlID(FocusType.Passive);
        var pOut = Handles.PositionHandle(pos, rot);
        int a0 = GUIUtility.GetControlID(FocusType.Passive);
        var pDoOut = Handles.DoPositionHandle(pos, rot);
        EndStep();
        Put("composite/positionLayout", a0 - b0 - 1, V(pOut), V(pDoOut));

        // PositionHandle drag along +X (using DoPositionHandle with fixed-slot control IDs across Layout/Down/Drag/Up
        // via GUIUtility.GetControlID? Instead test via Slider1D/Slider2D/FreeMove above + PositionHandle Repaint/Layout,
        // AND test PositionHandle drag by inspecting nearestControl after Layout and setting GUIUtility.hotControl!)
        Handles.SetCamera(m_Persp);
        float handleSize = HandleUtility.GetHandleSize(pos);
        Handles.SetCamera(null);
        var xArrowGui = HandleUtility.WorldToGUIPointWithDepth(m_Persp, new Vector3(handleSize * 0.5f, 0f, 0f));
        var xStart = new Vector2(xArrowGui.x, xArrowGui.y);
        GUIUtility.hotControl = 0;
        BeginStep(MouseEvt(EventType.Layout, xStart), m_Persp);
        int pStartId = GUIUtility.GetControlID(FocusType.Passive);
        Handles.PositionHandle(pos, rot);
        int nearPosDelta = HandleUtility.nearestControl - pStartId;
        EndStep();
        Put("composite/positionNearX", handleSize, nearPosDelta);

        // RotationHandle + DoRotationHandle
        GUIUtility.hotControl = 0;
        BeginStep(MouseEvt(EventType.Layout, cMouse), m_Persp);
        int b1 = GUIUtility.GetControlID(FocusType.Passive);
        var rOut = Handles.RotationHandle(rot, pos);
        int a1 = GUIUtility.GetControlID(FocusType.Passive);
        var rDoOut = Handles.DoRotationHandle(rot, pos);
        EndStep();
        Put("composite/rotationLayout", a1 - b1 - 1, Q(rOut), Q(rDoOut));

        var zRingGui = HandleUtility.WorldToGUIPointWithDepth(m_Persp, new Vector3(handleSize, 0f, 0f));
        var zStart = new Vector2(zRingGui.x, zRingGui.y);
        GUIUtility.hotControl = 0;
        BeginStep(MouseEvt(EventType.Layout, zStart), m_Persp);
        int rStartId = GUIUtility.GetControlID(FocusType.Passive);
        Handles.RotationHandle(rot, pos);
        int nearRotDelta = HandleUtility.nearestControl - rStartId;
        EndStep();
        Put("composite/rotationNearZ", nearRotDelta);

        // ScaleHandle + DoScaleHandle
        GUIUtility.hotControl = 0;
        BeginStep(MouseEvt(EventType.Layout, cMouse), m_Persp);
        int b2 = GUIUtility.GetControlID(FocusType.Passive);
        var sOut = Handles.ScaleHandle(scale, pos, rot, 1f);
        int a2 = GUIUtility.GetControlID(FocusType.Passive);
        var sDoOut = Handles.DoScaleHandle(scale, pos, rot, 1f);
        EndStep();
        Put("composite/scaleLayout", a2 - b2 - 1, V(sOut), V(sDoOut));

        // TransformHandle overloads (Layout id counts + unchanged values)
        GUIUtility.hotControl = 0;
        BeginStep(MouseEvt(EventType.Layout, cMouse), m_Persp);
        int b3 = GUIUtility.GetControlID(FocusType.Passive);
        var tp = pos; var tr = rot; var ts = scale;
        Handles.TransformHandle(ref tp, ref tr, ref ts);
        int a3 = GUIUtility.GetControlID(FocusType.Passive);
        int b4 = GUIUtility.GetControlID(FocusType.Passive);
        float us = 1f;
        Handles.TransformHandle(ref tp, ref tr, ref us);
        int a4 = GUIUtility.GetControlID(FocusType.Passive);
        int b5 = GUIUtility.GetControlID(FocusType.Passive);
        Handles.TransformHandle(ref tp, ref tr);
        int a5 = GUIUtility.GetControlID(FocusType.Passive);
        EndStep();
        Put("composite/transformLayout", a3 - b3 - 1, a4 - b4 - 1, a5 - b5 - 1, V(tp), Q(tr), V(ts), us);

        // Composite culling & partial-ref disabled handles:
        // 1. PositionHandle without Shift at center does not pick FreeMove (idXYZ = pStart + 7)
        GUIUtility.hotControl = 0;
        BeginStep(MouseEvt(EventType.Layout, cMouse), m_Persp);
        int p0 = GUIUtility.GetControlID(FocusType.Passive);
        Handles.PositionHandle(pos, rot);
        bool posCenterNotXyz = HandleUtility.nearestControl != p0 + 7;
        EndStep();

        // 2. TransformHandle(ref pos, rot, ref scale) disables rotation rings (clicking at 1.4*handleSize along +X must not pick rotation)
        var tRotRingGui = HandleUtility.WorldToGUIPointWithDepth(m_Persp, new Vector3(handleSize * 1.4f, 0f, 0f));
        var tRotPt = new Vector2(tRotRingGui.x, tRotRingGui.y);
        GUIUtility.hotControl = 0;
        BeginStep(MouseEvt(EventType.Layout, tRotPt), m_Persp);
        var pA = pos; var sA = scale;
        Handles.TransformHandle(ref pA, rot, ref sA);
        int nearNoRot = HandleUtility.nearestControl;
        EndStep();

        // 3. TransformHandle(pos, ref rot, ref scale) disables position arrows (clicking at 0.5*handleSize along +X must not pick position X)
        GUIUtility.hotControl = 0;
        BeginStep(MouseEvt(EventType.Layout, xStart), m_Persp);
        int tNoPosBefore = GUIUtility.GetControlID(FocusType.Passive);
        var rB = rot; var sB = scale;
        Handles.TransformHandle(pos, ref rB, ref sB);
        bool noPosPicked = HandleUtility.nearestControl < tNoPosBefore + 1 || HandleUtility.nearestControl > tNoPosBefore + 7;
        EndStep();

        Put("composite/partialAndCulling", posCenterNotXyz, nearNoRot == 0, noPosPicked);
    }

    static string Json(object value) => value switch
    {
        null => "null",
        string text => "\"" + text.Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\n", "\\n").Replace("\r", "\\r") + "\"",
        bool flag => flag ? "true" : "false",
        float f => float.IsInfinity(f) || float.IsNaN(f) ? "\"" + f.ToString(CultureInfo.InvariantCulture) + "\"" : f.ToString("R", CultureInfo.InvariantCulture),
        IEnumerable items => "[" + string.Join(",", items.Cast<object>().Select(Json)) + "]",
        _ => Convert.ToString(value, CultureInfo.InvariantCulture),
    };
}
