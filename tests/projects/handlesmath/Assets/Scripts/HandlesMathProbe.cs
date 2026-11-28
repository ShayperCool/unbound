using System;
using System.Collections;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Text;
using System.Threading;
using UnityEditor;
using UnityEngine;
using UnityEngine.Rendering;
using UnityEngine.UIElements;

/// <summary>
/// Records, in Editor Play mode (batch mode via a RenderTexture-backed UIDocument/IMGUIContainer),
/// what Handles and HandleUtility answer without a scene view: colours, lineThickness, inverseMatrix,
/// Bezier and disc geometry, 2D line math, selection ID encoding, SetCamera / BeginGUI / EndGUI,
/// projection, distance and closest-point functions, control picking, cap Layout/MouseMove passes,
/// and mouse drag/zoom deltas. Nothing here draws handles.
/// </summary>
public sealed class HandlesMathProbe : MonoBehaviour
{
    StringBuilder m_Output;
    string m_Directory;
    bool m_Done;
    bool m_GuiRan;
    Camera m_Perspective, m_Ortho, m_ScreenCam;
    RenderTexture m_PanelRt, m_PerspRt, m_OrthoRt;
    GUIStyle m_FixedStyle;

    const BindingFlags Internal = BindingFlags.NonPublic | BindingFlags.Static;
    static readonly MethodInfo s_BeginHandles = typeof(HandleUtility).GetMethod("BeginHandles", Internal);
    static readonly MethodInfo s_EndHandles = typeof(HandleUtility).GetMethod("EndHandles", Internal);
    static readonly MethodInfo s_DiscPoints = typeof(Handles).GetMethod("SetDiscSectionPoints", Internal);
    static readonly MethodInfo s_SetCurrentCamera = typeof(Handles).GetMethod("Internal_SetCurrentCamera", Internal);

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void StartProbe()
    {
        var directory = Environment.GetEnvironmentVariable("HANDLES_MATH_OUT");
        if (string.IsNullOrEmpty(directory)) return;
        var go = new GameObject("HandlesMathProbe");
        var doc = go.AddComponent<UIDocument>();
        var settings = ScriptableObject.CreateInstance<PanelSettings>();
        settings.scaleMode = PanelScaleMode.ConstantPixelSize;
        settings.scale = 1f;
        doc.panelSettings = settings;
        var probe = go.AddComponent<HandlesMathProbe>();
        probe.m_Directory = directory;
        probe.m_Output = new StringBuilder();
        probe.m_FixedStyle = new GUIStyle
        {
            fixedWidth = 50f,
            fixedHeight = 20f,
            padding = new RectOffset(2, 4, 6, 8),
        };
        probe.MakeCameras();
        probe.RecordOutsideGui();
    }

    void MakeCameras()
    {
        m_PerspRt = new RenderTexture(320, 180, 16, RenderTextureFormat.ARGB32) { name = "PerspRT" };
        m_PerspRt.Create();
        m_OrthoRt = new RenderTexture(320, 180, 16, RenderTextureFormat.ARGB32) { name = "OrthoRT" };
        m_OrthoRt.Create();

        var ortho = new GameObject("OrthoCamera").AddComponent<Camera>();
        ortho.transform.SetPositionAndRotation(new Vector3(0, 0, -10), Quaternion.identity);
        ortho.orthographic = true;
        ortho.orthographicSize = 5;
        ortho.depth = -10;
        ortho.targetTexture = m_OrthoRt;
        m_Ortho = ortho;

        var camera = new GameObject("ProbeCamera").AddComponent<Camera>();
        camera.transform.SetPositionAndRotation(new Vector3(1, 2, -10), Quaternion.Euler(10, 20, 0));
        camera.fieldOfView = 60;
        camera.nearClipPlane = 0.3f;
        camera.farClipPlane = 1000;
        camera.depth = 0;
        camera.targetTexture = m_PerspRt;
        m_Perspective = camera;

        var screenCam = new GameObject("ScreenCamera").AddComponent<Camera>();
        screenCam.transform.SetPositionAndRotation(new Vector3(0, 0, -5), Quaternion.identity);
        screenCam.depth = -20;
        m_ScreenCam = screenCam;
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
            Put("error", "IMGUIContainer handler did not run");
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

    static object Try(Func<object> read)
    {
        try { return read(); }
        catch (TargetInvocationException ex) { return "throws " + ex.InnerException.GetType().Name; }
        catch (Exception ex) { return "throws " + ex.GetType().Name; }
    }

    static object TryMsg(Func<object> read)
    {
        try { return read(); }
        catch (TargetInvocationException ex) { return "throws " + ex.InnerException.GetType().Name + ": " + ex.InnerException.Message; }
        catch (Exception ex) { return "throws " + ex.GetType().Name + ": " + ex.Message; }
    }

    static object[] V(Vector2 v) => new object[] { v.x, v.y };
    static object[] V(Vector3 v) => new object[] { v.x, v.y, v.z };
    static object[] V(Vector4 v) => new object[] { v.x, v.y, v.z, v.w };
    static object[] C(Color c) => new object[] { c.r, c.g, c.b, c.a };
    static object[] R(Rect r) => new object[] { r.x, r.y, r.width, r.height };
    static object[] M(Matrix4x4 m) => Enumerable.Range(0, 16).Select(i => (object)m[i]).ToArray();
    static object RayVal(Ray r) => new object[] { V(r.origin), V(r.direction) };
    static string Name(Camera c) => c == null ? "null" : c.name;

    static readonly Vector3 P0 = new Vector3(0.5f, 0.25f, 0);
    static readonly Vector3 P1 = new Vector3(2, 1, 3);
    static readonly Vector3 P2 = new Vector3(-1.5f, 0.75f, 1);
    static readonly Quaternion Turn = Quaternion.Euler(30, 45, 10);
    static readonly Vector3[] Poly = { new Vector3(-2, -1, 0), new Vector3(0, 1.5f, 1), new Vector3(2, -0.5f, 2), new Vector3(3, 1, 0) };

    void RecordOutsideGui()
    {
        Put("colors",
            C(Handles.xAxisColor), C(Handles.yAxisColor), C(Handles.zAxisColor), C(Handles.centerColor),
            C(Handles.selectedColor), C(Handles.preselectionColor), C(Handles.secondaryColor),
            C(Handles.elementColor), C(Handles.elementPreselectionColor), C(Handles.elementSelectionColor),
            C(Handles.UIColliderHandleColor));
        Put("state", Handles.lineThickness, M(Handles.inverseMatrix), HandleUtility.nearestControl, Name(Camera.current));

        var previous = Handles.matrix;
        var trs = Matrix4x4.TRS(new Vector3(1, 2, 3), Turn, new Vector3(2, 0.5f, 1));
        Handles.matrix = trs;
        Put("matrix/trs", M(Handles.inverseMatrix),
            HandleUtility.GetHandleSize(P1), V(HandleUtility.WorldToGUIPoint(P1)), V(HandleUtility.WorldToGUIPointWithDepth(P1)));
        using (new Handles.DrawingScope(Matrix4x4.Scale(new Vector3(4, 2, 0.5f))))
            Put("matrix/scope", M(Handles.inverseMatrix));
        Put("matrix/scopeRestored", M(Handles.inverseMatrix));

        Handles.matrix = Matrix4x4.Scale(new Vector3(2, 0, 4));
        Put("matrix/singular", M(Handles.inverseMatrix));
        Handles.matrix = Matrix4x4.TRS(new Vector3(1, 2, 3), Quaternion.identity, new Vector3(2, 0, 4));
        Put("matrix/singularTrs", M(Handles.inverseMatrix));
        Handles.matrix = Matrix4x4.zero;
        Put("matrix/zero", M(Handles.inverseMatrix));
        var nonAffineDiag = Matrix4x4.identity;
        nonAffineDiag.m33 = 2f;
        Handles.matrix = nonAffineDiag;
        Put("matrix/nonAffineDiag", M(Handles.inverseMatrix));
        Handles.matrix = Matrix4x4.Perspective(60f, 1f, 0.3f, 1000f);
        Put("matrix/perspective", M(Handles.inverseMatrix));
        Handles.matrix = Matrix4x4.Scale(new Vector3(1f, 1f, 1e-5f));
        Put("matrix/nearSing1e5", M(Handles.inverseMatrix));
        Handles.matrix = Matrix4x4.Scale(new Vector3(1f, 1f, 2e-6f));
        Put("matrix/nearSing2e6", M(Handles.inverseMatrix));
        Handles.matrix = Matrix4x4.Scale(new Vector3(1f, 1f, 5e-7f));
        Put("matrix/nearSing5e7", M(Handles.inverseMatrix));
        Handles.matrix = Matrix4x4.Scale(new Vector3(1f, 1f, 1e-7f));
        Put("matrix/nearSing1e7", M(Handles.inverseMatrix));
        Handles.matrix = Matrix4x4.Scale(new Vector3(1e-10f, 1e-10f, 1e-10f));
        Put("matrix/tiny1e10", M(Handles.inverseMatrix));
        Handles.matrix = Matrix4x4.Scale(new Vector3(1e-20f, 1e-20f, 1e-20f));
        Put("matrix/tiny1e20", M(Handles.inverseMatrix));
        Handles.matrix = previous;

        Put("noCamera", HandleUtility.GetHandleSize(P1), V(HandleUtility.WorldToGUIPoint(P1)),
            V(HandleUtility.WorldToGUIPointWithDepth(P1)),
            V(HandleUtility.WorldToGUIPointWithDepth(m_Perspective, P1)),
            V(HandleUtility.WorldToGUIPointWithDepth(m_Ortho, P1)),
            V(HandleUtility.WorldToGUIPointWithDepth(null, P1)));

        Put("math2d",
            HandleUtility.DistancePointToLine(new Vector2(3, 4), new Vector2(0, 0), new Vector2(10, 2)),
            HandleUtility.DistancePointToLine(new Vector2(3, 4), new Vector2(1, 1), new Vector2(1, 1)),
            HandleUtility.DistancePointToLineSegment(new Vector2(3, 4), new Vector2(0, 0), new Vector2(10, 2)),
            HandleUtility.DistancePointToLineSegment(new Vector2(-3, 4), new Vector2(0, 0), new Vector2(10, 2)),
            HandleUtility.DistancePointToLineSegment(new Vector2(13, 4), new Vector2(0, 0), new Vector2(10, 2)),
            HandleUtility.DistancePointToLineSegment(new Vector2(3, 4), new Vector2(1, 1), new Vector2(1, 1)));

        Put("selectionId",
            V(HandleUtility.EncodeSelectionId(0)), V(HandleUtility.EncodeSelectionId(1)),
            V(HandleUtility.EncodeSelectionId(0x12345678)), V(HandleUtility.EncodeSelectionId(-1)),
            HandleUtility.DecodeSelectionId(HandleUtility.EncodeSelectionId(0)),
            HandleUtility.DecodeSelectionId(HandleUtility.EncodeSelectionId(0x12345678)),
            HandleUtility.DecodeSelectionId(new Vector4(0.5f, 0.25f, 1, 0)),
            HandleUtility.DecodeSelectionId(HandleUtility.EncodeSelectionId(-1)));

        Vector3 b0 = new Vector3(0, 0, 0), b1 = new Vector3(4, 0, 0), t0 = new Vector3(1, 3, 0), t1 = new Vector3(3, -2, 1);
        Put("bezierPoints",
            Try(() => HandleBezier(Handles.MakeBezierPoints(b0, b1, t0, t1, 1))),
            Try(() => HandleBezier(Handles.MakeBezierPoints(b0, b1, t0, t1, 2))),
            Try(() => HandleBezier(Handles.MakeBezierPoints(b0, b1, t0, t1, 5))),
            Try(() => HandleBezier(Handles.MakeBezierPoints(b0, b1, t0, t1, 0))),
            Try(() => HandleBezier(Handles.MakeBezierPoints(b0, b1, t0, t1, -2))));

        Put("bezierDistance",
            HandleUtility.DistancePointBezier(new Vector3(2, 1, 0), b0, b1, t0, t1),
            HandleUtility.DistancePointBezier(new Vector3(2, 3, 0), b0, b1, t0, t1),
            HandleUtility.DistancePointBezier(new Vector3(-1, -1, 0), b0, b1, t0, t1),
            HandleUtility.DistancePointBezier(new Vector3(5, 0, 2), b0, b1, t0, t1),
            HandleUtility.DistancePointBezier(new Vector3(1.37f, 0.91f, 0.12f), b0, b1, t0, t1),
            HandleUtility.DistancePointBezier(new Vector3(3.1f, -0.4f, 0.3f), b0, b1, t0, t1),
            HandleUtility.DistancePointBezier(new Vector3(2, 1, 0), b0, b0, b0, b0),
            HandleUtility.DistancePointBezier(new Vector3(1e-4f, 1f, 0f), Vector3.zero, new Vector3(2e-4f, 0f, 0f), new Vector3(6e-5f, 0f, 0f), new Vector3(1.4e-4f, 0f, 0f)),
            HandleUtility.DistancePointBezier(new Vector3(1e-4f, 1f, 0f), Vector3.zero, new Vector3(2e-4f, 2e-4f, 0f), new Vector3(6e-5f, 6e-5f, 0f), new Vector3(1.4e-4f, 1.4e-4f, 0f)),
            HandleUtility.DistancePointBezier(new Vector3(1e-5f, 1f, 0f), Vector3.zero, new Vector3(2e-5f, 2e-5f, 0f), new Vector3(6e-6f, 6e-6f, 0f), new Vector3(1.4e-5f, 1.4e-5f, 0f)));

        Put("discPoints",
            Try(() => Disc(5, P0, Vector3.up, new Vector3(2, 0, 0), 90, 1.5f)),
            Try(() => Disc(4, P1, new Vector3(0, 1, 1), new Vector3(1, 0, 0), 270, 0.5f)),
            Try(() => Disc(3, P0, Vector3.forward, new Vector3(1, 1, 0), -60, 2)),
            Try(() => Disc(2, P0, Vector3.up, Vector3.up, 90, 1)),
            Try(() => Disc(3, P0, Vector3.zero, Vector3.right, 90, 2)),
            Try(() => Disc(3, P0, Vector3.up, Vector3.zero, 90, 2)),
            Try(() => Disc(1, P0, Vector3.up, Vector3.right, 90, 2)),
            Try(() => Disc(0, P0, Vector3.up, Vector3.right, 90, 2)),
            Try(() => { s_DiscPoints.Invoke(null, new object[] { null, P0, Vector3.up, Vector3.right, 90f, 2f }); return "ok"; }),
            Try(() => Disc(3, Vector3.zero, Vector3.up, new Vector3(5e-6f, 0, 0), 90, 10)),
            Try(() => Disc(3, Vector3.zero, Vector3.up, new Vector3(5e-7f, 0, 0), 90, 10)),
            Try(() => Disc(3, Vector3.zero, new Vector3(0, 5e-6f, 0), Vector3.right, 90, 10)),
            Try(() => Disc(3, Vector3.zero, new Vector3(0, 5e-7f, 0), Vector3.right, 90, 10)));

        // CalcLineTranslation and WorldPointToSizedRect work without Event.current.
        Put("calcLine/noCam",
            HandleUtility.CalcLineTranslation(new Vector2(10, 20), new Vector2(22, 13), P1, new Vector3(1, 0.5f, 0)),
            HandleUtility.CalcLineTranslation(new Vector2(10, 20), new Vector2(22, 13), P1, new Vector3(1, 0.5f, -2)),
            HandleUtility.CalcLineTranslation(new Vector2(10, 20), new Vector2(22, 13), P1, Vector3.zero));

        var anchors = new List<object>();
        foreach (TextAnchor anchor in Enum.GetValues(typeof(TextAnchor)))
        {
            m_FixedStyle.alignment = anchor;
            anchors.Add(R(HandleUtility.WorldPointToSizedRect(P1, GUIContent.none, m_FixedStyle)));
        }
        m_FixedStyle.alignment = TextAnchor.UpperLeft;
        Put("sizedRect/anchors", anchors.ToArray());

        Put("outside",
            Try(() => HandleUtility.DistanceToCircle(P1, 0.5f)),
            Try(() => HandleUtility.DistanceToLine(P0, P1)),
            Try(() => HandleUtility.DistanceToRectangle(P1, Turn, 0.5f)),
            Try(() => HandleUtility.DistanceToCube(P1, Turn, 0.5f)),
            Try(() => HandleUtility.DistanceToCone(P1, Turn, 0.5f)),
            Try(() => HandleUtility.DistanceToPolyLine(Poly)),
            Try(() => HandleUtility.ClosestPointToPolyLine(Poly)),
            Try(() => HandleUtility.acceleration),
            Try(() => HandleUtility.niceMouseDelta),
            Try(() => HandleUtility.niceMouseDeltaZoom),
            Try(() => HandleUtility.nearestControl),
            Try(() => { HandleUtility.AddControl(5, 1); return HandleUtility.nearestControl; }),
            Try(() => { HandleUtility.AddControl(6, 0); return HandleUtility.nearestControl; }),
            Try(() => { HandleUtility.AddControl(7, -1); return HandleUtility.nearestControl; }),
            Try(() => { HandleUtility.AddDefaultControl(8); return HandleUtility.nearestControl; }),
            Try(() => { Handles.SetCamera(m_Perspective); return Name(Camera.current); }),
            Try(() => { Handles.SetCamera(new Rect(10, 20, 100, 50), m_ScreenCam); return "ok"; }),
            Try(() => { Handles.SetCamera(new Rect(10, 20, 100, 50), null); return "ok"; }),
            Try(() => { Handles.BeginGUI(); Handles.EndGUI(); return "ok"; }),
            Try(() => { Handles.BeginGUI(new Rect(0, 0, 100, 100)); return "ok"; }),
            Try(() =>
            {
                s_SetCurrentCamera.Invoke(null, new object[] { m_Perspective });
                try { Handles.BeginGUI(); return "ok"; }
                finally { s_SetCurrentCamera.Invoke(null, new object[] { null }); }
            }),
            Try(() =>
            {
                s_SetCurrentCamera.Invoke(null, new object[] { m_Perspective });
                try { Handles.EndGUI(); return "ok"; }
                finally { s_SetCurrentCamera.Invoke(null, new object[] { null }); }
            }));

        // Worker-thread checks for native bindings.
        var workerResults = new object[4];
        var worker = new Thread(() =>
        {
            workerResults[0] = WorkerThrows("get_inverseMatrix", () => _ = Handles.inverseMatrix);
            workerResults[1] = WorkerThrows("Internal_MakeBezierPoints", () => Handles.MakeBezierPoints(b0, b1, t0, t1, 2));
            workerResults[2] = WorkerThrows("DistancePointBezier", () => HandleUtility.DistancePointBezier(P0, b0, b1, t0, t1));
            workerResults[3] = WorkerThrows("SetDiscSectionPoints", () => s_DiscPoints.Invoke(null, new object[] { new Vector3[2], P0, Vector3.up, Vector3.right, 90f, 1f }));
        });
        worker.Start();
        worker.Join();
        Put("worker", workerResults);
    }

    static bool WorkerThrows(string method, Action action)
    {
        try
        {
            action();
            return false;
        }
        catch (TargetInvocationException ex) when (ex.InnerException is UnityException ue)
        {
            return ue.Message.StartsWith(method + " can only be called from the main thread.");
        }
        catch (UnityException ue)
        {
            return ue.Message.StartsWith(method + " can only be called from the main thread.");
        }
    }

    static object HandleBezier(Vector3[] points) => points.Select(p => (object)V(p)).ToArray();

    static object Disc(int count, Vector3 center, Vector3 normal, Vector3 from, float angle, float radius)
    {
        var points = new Vector3[count];
        s_DiscPoints.Invoke(null, new object[] { points, center, normal, from, angle, radius });
        return points.Select(p => (object)V(p)).ToArray();
    }

    object[] Projection(bool withCamera)
    {
        object screenPixel;
        if (withCamera)
            screenPixel = Try(() => V(HandleUtility.GUIPointToScreenPixelCoordinate(Event.current.mousePosition)));
        else
            screenPixel = Try(() =>
            {
                var p = HandleUtility.GUIPointToScreenPixelCoordinate(Event.current.mousePosition);
                return new object[] { p.x, Screen.height - p.y };
            });

        var logs = new List<string>();
        Application.LogCallback capture = (msg, _, type) =>
        {
            if (type == LogType.Error) logs.Add(msg);
        };
        object rayVal;
        Application.logMessageReceived += capture;
        try { rayVal = Try(() => RayVal(HandleUtility.GUIPointToWorldRay(Event.current.mousePosition))); }
        finally { Application.logMessageReceived -= capture; }

        m_FixedStyle.alignment = TextAnchor.MiddleCenter;
        return new object[]
        {
            Name(Camera.current),
            HandleUtility.GetHandleSize(P1),
            V(HandleUtility.WorldToGUIPoint(P1)),
            V(HandleUtility.WorldToGUIPointWithDepth(P2)),
            screenPixel,
            rayVal,
            logs.ToArray(),
            Try(() => HandleUtility.DistanceToCircle(P1, 0.5f)),
            Try(() => HandleUtility.DistanceToRectangle(P1, Turn, 0.5f)),
            Try(() => HandleUtility.DistanceToCube(P1, Turn, 0.75f)),
            Try(() => HandleUtility.DistanceToCone(P2, Turn, 0.75f)),
            Try(() => HandleUtility.DistanceToLine(P0, P1)),
            Try(() => HandleUtility.DistanceToDisc(P0, Vector3.up, 1.5f)),
            Try(() => V(HandleUtility.ClosestPointToDisc(P0, Vector3.up, 1.5f))),
            Try(() => HandleUtility.DistanceToArc(P0, new Vector3(0, 1, 1), Vector3.right, 120, 2)),
            Try(() => V(HandleUtility.ClosestPointToArc(P0, new Vector3(0, 1, 1), Vector3.right, 120, 2))),
            Try(() => HandleUtility.DistanceToPolyLine(Poly)),
            Try(() => V(HandleUtility.ClosestPointToPolyLine(Poly))),
            Try(() => HandleUtility.CalcLineTranslation(Event.current.mousePosition, Event.current.mousePosition + new Vector2(12, -7), P1, new Vector3(1, 0.5f, 0))),
            Try(() => R(HandleUtility.WorldPointToSizedRect(P1, GUIContent.none, m_FixedStyle))),
        };
    }

    object[] Picking(Camera camera)
    {
        var answers = new List<object>();
        var type = Event.current.type;
        Handles.color = Color.red;
        Handles.zTest = CompareFunction.LessEqual;
        Handles.lighting = false;
        Handles.SetCamera(camera);

        Try(() => s_BeginHandles.Invoke(null, null));
        answers.Add(Name(Camera.current));
        answers.Add(C(Handles.color));
        answers.Add(Handles.zTest.ToString());
        answers.Add(Handles.lighting);
        answers.Add(HandleUtility.nearestControl);

        // Set camera inside BeginHandles..EndHandles so caps project through it.
        Handles.SetCamera(camera);
        int id = 10000;
        Handles.DotHandleCap(id + 1, P1, Turn, 0.1f, type);
        Handles.SphereHandleCap(id + 2, P2, Turn, 0.5f, type);
        Handles.ConeHandleCap(id + 3, P0, Turn, 0.5f, type);
        Handles.CircleHandleCap(id + 4, P1, Turn, 0.3f, type);
        Handles.RectangleHandleCap(id + 5, P2, Turn, 0.3f, type);
        Handles.CubeHandleCap(id + 6, P0, Turn, 0.4f, type);
        Handles.CylinderHandleCap(id + 7, P1, Turn, 0.4f, type);
        Handles.ArrowHandleCap(id + 8, P0, Turn, 1f, type);
        int nearest = HandleUtility.nearestControl;
        answers.Add(nearest == 0 ? 0 : nearest - id);

        HandleUtility.AddControl(id + 20, 6);
        answers.Add(HandleUtility.nearestControl == 0 ? 0 : HandleUtility.nearestControl - id);
        HandleUtility.AddDefaultControl(id + 21);
        answers.Add(HandleUtility.nearestControl == 0 ? 0 : HandleUtility.nearestControl - id);
        HandleUtility.AddControl(id + 22, 2);
        answers.Add(HandleUtility.nearestControl == 0 ? 0 : HandleUtility.nearestControl - id);
        HandleUtility.AddControl(id + 23, 3);
        answers.Add(HandleUtility.nearestControl == 0 ? 0 : HandleUtility.nearestControl - id);
        HandleUtility.AddControl(id + 24, 0);
        answers.Add(HandleUtility.nearestControl == 0 ? 0 : HandleUtility.nearestControl - id);
        HandleUtility.nearestControl = id + 25;
        answers.Add(HandleUtility.nearestControl == 0 ? 0 : HandleUtility.nearestControl - id);

        Try(() => s_EndHandles.Invoke(null, null));
        answers.Add(Name(Camera.current));
        return answers.ToArray();
    }

    object[] Deltas() => new object[]
    {
        Try(() => HandleUtility.acceleration),
        Try(() => HandleUtility.niceMouseDelta),
        Try(() => HandleUtility.niceMouseDeltaZoom),
    };

    static Event Mouse(EventType type, Vector2 position, Vector2 delta = default, EventModifiers modifiers = EventModifiers.None) =>
        new Event { type = type, mousePosition = position, delta = delta, modifiers = modifiers, button = 0 };

    void RunInsideGui()
    {
        if (m_GuiRan || Event.current.type != EventType.Layout) return;
        m_GuiRan = true;

        var realEvent = Event.current;
        try
        {
            Put("gui/env", Name(Camera.current), EditorGUIUtility.pixelsPerPoint, R(GUIClip_visibleRect()));

            // SetCamera(Rect, Camera) with and without targetTexture, and inside GUI.BeginGroup.
            var origPerspRect = m_Perspective.pixelRect;
            Handles.SetCamera(new Rect(15, 25, 120, 60), m_Perspective);
            bool perspUnchanged = m_Perspective.pixelRect == origPerspRect;
            Handles.SetCamera(new Rect(15, 25, 120, 60), m_ScreenCam);
            var sr1 = m_ScreenCam.pixelRect;
            GUI.BeginGroup(new Rect(10, 20, 200, 100));
            Handles.SetCamera(new Rect(5, 7, 80, 40), m_ScreenCam);
            var sr2 = m_ScreenCam.pixelRect;
            GUI.EndGroup();
            Put("gui/setCameraRect", perspUnchanged, Name(Camera.current),
                new object[] { sr1.x, Screen.height - sr1.y - sr1.height, sr1.width, sr1.height },
                new object[] { sr2.x, Screen.height - sr2.y - sr2.height, sr2.width, sr2.height });

            // BeginGUI(Rect) delegates to GUILayout.BeginArea.
            Handles.BeginGUI(new Rect(12, 18, 100, 50));
            var unclippedInArea = GUIClip_Unclip(Vector2.zero);
            GUILayout.EndArea();
            Put("gui/beginGuiRect", V(unclippedInArea));

            // SetCamera on Repaint (valid camera vs null) and BeginGUI/EndGUI on Repaint.
            Event.current = Mouse(EventType.Repaint, new Vector2(160, 90));
            var repaintSetCam = Try(() => { Handles.SetCamera(m_Perspective); return Name(Camera.current); });
            var repaintNullCam = Try(() => { Handles.SetCamera(null); return Name(Camera.current); });
            var repaintBeginEnd = Try(() => { Handles.BeginGUI(); Handles.EndGUI(); return Name(Camera.current); });
            Event.current = realEvent;
            Handles.SetCamera(null);
            Put("gui/repaint", repaintSetCam, repaintNullCam, repaintBeginEnd, Name(Camera.current));

            // Projected position of P0 and P1 on m_Perspective so we have guaranteed near-handle pick points.
            var p0Gui = HandleUtility.WorldToGUIPointWithDepth(m_Perspective, P0);
            var p1Gui = HandleUtility.WorldToGUIPointWithDepth(m_Perspective, P1);

            var script = new (string Name, Event Evt)[]
            {
                ("layout.center", Mouse(EventType.Layout, new Vector2(160, 90))),
                ("layout.atP0", Mouse(EventType.Layout, new Vector2(p0Gui.x, p0Gui.y))),
                ("move.atP1", Mouse(EventType.MouseMove, new Vector2(p1Gui.x, p1Gui.y))),
                ("move.corner", Mouse(EventType.MouseMove, new Vector2(40, 30))),
                ("down.atP0", Mouse(EventType.MouseDown, new Vector2(p0Gui.x, p0Gui.y))),
                ("drag.xDom", Mouse(EventType.MouseDrag, new Vector2(150, 80), new Vector2(6, -1))),
                ("drag.evenAfterX", Mouse(EventType.MouseDrag, new Vector2(150, 80), new Vector2(4, -4.1f))),
                ("drag.yDom", Mouse(EventType.MouseDrag, new Vector2(150, 80), new Vector2(1, -6))),
                ("drag.evenAfterY", Mouse(EventType.MouseDrag, new Vector2(150, 80), new Vector2(4.1f, -4))),
                ("drag.shift", Mouse(EventType.MouseDrag, new Vector2(150, 80), new Vector2(3, -4), EventModifiers.Shift)),
                ("drag.alt", Mouse(EventType.MouseDrag, new Vector2(150, 80), new Vector2(-6, 5), EventModifiers.Alt)),
                ("drag.shiftAlt", Mouse(EventType.MouseDrag, new Vector2(150, 80), new Vector2(-6, 5), EventModifiers.Shift | EventModifiers.Alt)),
                ("drag.zero", Mouse(EventType.MouseDrag, new Vector2(150, 80), Vector2.zero)),
            };

            foreach (var (stepName, scripted) in script)
            {
                var origPos = scripted.mousePosition;
                Event.current = scripted;
                Handles.SetCamera(null);
                var answers = new List<object>();
                // Measure mouse deltas before GUI.BeginGroup (which resets event mouse/delta).
                answers.Add(Deltas());
                answers.Add(Projection(false));
                Handles.SetCamera(m_Perspective);
                answers.Add(Projection(true));
                answers.Add(Picking(m_Perspective));

                // Non-identity Handles.matrix with perspective camera.
                Handles.SetCamera(m_Perspective);
                using (new Handles.DrawingScope(Matrix4x4.TRS(new Vector3(0.5f, -0.5f, 1), Quaternion.Euler(0, 15, 0), new Vector3(1.5f, 1, 1))))
                {
                    answers.Add(HandleUtility.GetHandleSize(P1));
                    answers.Add(V(HandleUtility.WorldToGUIPoint(P1)));
                    answers.Add(HandleUtility.DistanceToCube(P0, Turn, 0.5f));
                    answers.Add(HandleUtility.DistanceToPolyLine(Poly));
                    answers.Add(HandleUtility.CalcLineTranslation(Event.current.mousePosition, Event.current.mousePosition + new Vector2(10, -5), P0, Vector3.right));
                }

                // Inside GUI.BeginGroup (distinguishes CameraProjectionCache vs WorldToGUIPoint).
                Handles.SetCamera(m_Perspective);
                GUI.BeginGroup(new Rect(10, 20, 200, 100));
                Event.current.mousePosition = new Vector2(80, 40);
                answers.Add(R(GUIClip_visibleRect()));
                answers.Add(V(HandleUtility.GUIPointToScreenPixelCoordinate(Event.current.mousePosition)));
                answers.Add(RayVal(HandleUtility.GUIPointToWorldRay(Event.current.mousePosition)));
                answers.Add(V(HandleUtility.WorldToGUIPoint(P1)));
                answers.Add(HandleUtility.DistanceToPolyLine(Poly));
                answers.Add(HandleUtility.DistanceToCube(P1, Turn, 0.75f));
                GUI.EndGroup();

                // Orthographic camera.
                Event.current = scripted;
                Event.current.mousePosition = origPos;
                Handles.SetCamera(m_Ortho);
                answers.Add(RayVal(HandleUtility.GUIPointToWorldRay(Event.current.mousePosition)));
                answers.Add(HandleUtility.GetHandleSize(P1));
                answers.Add(HandleUtility.DistanceToCircle(P1, 0.5f));
                answers.Add(HandleUtility.CalcLineTranslation(Event.current.mousePosition, Event.current.mousePosition + new Vector2(8, -4), P1, Vector3.up));

                Handles.SetCamera(null);
                Put("script/" + stepName, answers.ToArray());
            }
        }
        finally
        {
            Event.current = realEvent;
            Handles.SetCamera(null);
        }

        Finish();
    }

    static Rect GUIClip_visibleRect()
    {
        var type = typeof(GUI).Assembly.GetType("UnityEngine.GUIClip");
        var property = type?.GetProperty("visibleRect", BindingFlags.NonPublic | BindingFlags.Public | BindingFlags.Static);
        return property == null ? new Rect(-1, -1, -1, -1) : (Rect)property.GetValue(null);
    }

    static Vector2 GUIClip_Unclip(Vector2 pos)
    {
        var type = typeof(GUI).Assembly.GetType("UnityEngine.GUIClip");
        var method = type?.GetMethod("Unclip", BindingFlags.NonPublic | BindingFlags.Public | BindingFlags.Static, null, new[] { typeof(Vector2) }, null);
        return method == null ? new Vector2(-1, -1) : (Vector2)method.Invoke(null, new object[] { pos });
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
