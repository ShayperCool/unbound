using System;
using System.Collections;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Text;
using UnityEditor;
using UnityEngine;
using UnityEngine.Rendering;
using UnityEngine.UIElements;

[SelectionBase]
public sealed class HandlesVisualSelectionBase : MonoBehaviour { }

/// <summary>
/// Measures visual Handles drawing, all 8 *HandleCap Repaint draws, zTest depth interaction,
/// Handles.lighting shading, HandleUtility materials, GPU picking (PickGameObject / PickRectObjects),
/// and vertex snapping (FindNearestVertex) in Editor Play mode on a dedicated 128x128 RenderTexture.
/// </summary>
public sealed class HandlesVisualProbe : MonoBehaviour
{
    const int Size = 128;

    StringBuilder m_Output;
    string m_Directory;
    bool m_Done;
    bool m_Ran;
    Camera m_Cam;
    RenderTexture m_PanelRt, m_SceneRt;
    Texture2D m_Readback;

    GameObject m_FrontCube, m_BackCube, m_SideParent, m_SideChild, m_SubmeshObj;

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void StartProbe()
    {
        var directory = Environment.GetEnvironmentVariable("HANDLES_VISUAL_OUT");
        if (string.IsNullOrEmpty(directory)) return;
        var go = new GameObject("HandlesVisualProbe");
        var probe = go.AddComponent<HandlesVisualProbe>();
        probe.m_Directory = directory;
        probe.m_Output = new StringBuilder();
        probe.SetupScene();
    }

    void SetupScene()
    {
        m_SceneRt = new RenderTexture(Size, Size, 24, RenderTextureFormat.ARGB32) { name = "HandlesVisualRT" };
        m_SceneRt.Create();
        m_Readback = new Texture2D(Size, Size, TextureFormat.RGBA32, false);

        var camGo = new GameObject("HandlesVisualCam");
        m_Cam = camGo.AddComponent<Camera>();
        m_Cam.transform.SetPositionAndRotation(new Vector3(0f, 0f, -5f), Quaternion.identity);
        m_Cam.fieldOfView = 60f;
        m_Cam.nearClipPlane = 0.1f;
        m_Cam.farClipPlane = 100f;
        m_Cam.clearFlags = CameraClearFlags.SolidColor;
        m_Cam.backgroundColor = Color.black;
        m_Cam.allowHDR = false;
        m_Cam.allowMSAA = false;
        m_Cam.targetTexture = m_SceneRt;
        m_Cam.enabled = false;

        m_FrontCube = GameObject.CreatePrimitive(PrimitiveType.Cube);
        m_FrontCube.name = "FrontCube";
        m_FrontCube.transform.position = new Vector3(0f, 0f, 0f);
        m_FrontCube.transform.localScale = new Vector3(1.2f, 1.2f, 0.5f);
        var unlitMat = new Material(Shader.Find("Hidden/Internal-Colored"));
        unlitMat.SetColor("_Color", new Color(0.25f, 0.35f, 0.5f, 1f));
        unlitMat.SetInt("_SrcBlend", (int)BlendMode.One);
        unlitMat.SetInt("_DstBlend", (int)BlendMode.Zero);
        unlitMat.SetInt("_ZWrite", 1);
        unlitMat.SetInt("_ZTest", (int)CompareFunction.LessEqual);
        unlitMat.SetInt("_Cull", (int)CullMode.Back);
        m_FrontCube.GetComponent<MeshRenderer>().sharedMaterial = unlitMat;

        m_BackCube = GameObject.CreatePrimitive(PrimitiveType.Cube);
        m_BackCube.name = "BackCube";
        m_BackCube.transform.position = new Vector3(0f, 0f, 2f);
        m_BackCube.transform.localScale = new Vector3(1.5f, 1.5f, 0.5f);

        m_SideParent = new GameObject("SideParent");
        m_SideParent.AddComponent<HandlesVisualSelectionBase>();
        m_SideParent.transform.position = new Vector3(1.8f, 0f, 0f);
        m_SideChild = GameObject.CreatePrimitive(PrimitiveType.Cube);
        m_SideChild.name = "SideChild";
        m_SideChild.transform.SetParent(m_SideParent.transform, false);
        m_SideChild.transform.localScale = new Vector3(0.9f, 0.9f, 0.9f);

        // 2-submesh quad on the left side: submesh 0 = upper half, submesh 1 = lower half
        m_SubmeshObj = new GameObject("SubmeshQuad");
        m_SubmeshObj.transform.position = new Vector3(-1.8f, 0f, 0f);
        var mf = m_SubmeshObj.AddComponent<MeshFilter>();
        var mr = m_SubmeshObj.AddComponent<MeshRenderer>();
        var mesh = new Mesh { name = "TwoSubmesh" };
        mesh.vertices = new[]
        {
            new Vector3(-0.6f,  0.0f, 0f), new Vector3(0.6f,  0.0f, 0f), new Vector3(0.6f,  0.9f, 0f), new Vector3(-0.6f,  0.9f, 0f),
            new Vector3(-0.6f, -0.9f, 0f), new Vector3(0.6f, -0.9f, 0f), new Vector3(0.6f,  0.0f, 0f), new Vector3(-0.6f,  0.0f, 0f),
        };
        mesh.subMeshCount = 2;
        mesh.SetTriangles(new[] { 0, 2, 1, 0, 3, 2 }, 0);
        mesh.SetTriangles(new[] { 4, 6, 5, 4, 7, 6 }, 1);
        mesh.RecalculateNormals();
        mesh.RecalculateBounds();
        mf.sharedMesh = mesh;
        var mat = new Material(Shader.Find("Standard"));
        mr.sharedMaterials = new[] { mat, mat };
    }

    IEnumerator Start()
    {
        if (string.IsNullOrEmpty(m_Directory)) yield break;
        for (int i = 0; i < 30 && !m_Done; i++)
            yield return null;
        if (!m_Done)
        {
            Record("error", "timeout_waiting_for_repaint");
            Finish();
        }
    }

    void OnGUI()
    {
        if (string.IsNullOrEmpty(m_Directory) || m_Ran || Event.current == null || Event.current.type != EventType.Repaint) return;
        RunInsideGui();
    }

    void RunInsideGui()
    {
        if (m_Ran || Event.current == null || Event.current.type != EventType.Repaint) return;
        m_Ran = true;
        try
        {
            RecordMaterials();
            RenderScenario("lines_basic", false, DrawLinesBasic);
            RenderScenario("aa_and_polys", false, DrawAaAndPolys);
            RenderScenario("discs_and_arcs", false, DrawDiscsAndArcs);
            RenderScenario("caps_lit_unlit", false, DrawCapsLitUnlit);
            RenderScenario("ztest_depth", true, DrawZTestDepth);
            RecordPickingAndVertices();
        }
        catch (Exception e)
        {
            Record("exception", e.GetType().Name + ": " + e.Message);
        }
        Finish();
    }

    void RecordMaterials()
    {
        var hm = HandleUtility.handleMaterial;
        Record("mat.handleMaterial.notNull", hm != null);
        Record("mat.handleMaterial.shader", hm != null && hm.shader != null ? hm.shader.name : "null");
        var applyWire = typeof(HandleUtility).GetMethod("ApplyWireMaterial",
            System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Static, null, Type.EmptyTypes, null);
        var applyDotted = typeof(HandleUtility).GetMethod("ApplyDottedWireMaterial",
            System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Static, null, Type.EmptyTypes, null);
        applyWire?.Invoke(null, null);
        applyDotted?.Invoke(null, null);
        Record("mat.applyWireAndDotted.ok", applyWire != null && applyDotted != null);
    }

    void RenderScenario(string name, bool renderSceneDepth, Action draw)
    {
        var prevRt = RenderTexture.active;
        var prevMatrix = Handles.matrix;
        var prevColor = Handles.color;
        var prevZTest = Handles.zTest;
        var prevLighting = Handles.lighting;
        var prevCam = Camera.current;
        try
        {
            if (renderSceneDepth)
            {
                m_FrontCube.SetActive(true);
                m_BackCube.SetActive(false);
                m_SideParent.SetActive(false);
                m_SubmeshObj.SetActive(false);
                bool prevAsync = ShaderUtil.allowAsyncCompilation;
                ShaderUtil.allowAsyncCompilation = false;
                try { m_Cam.Render(); }
                finally { ShaderUtil.allowAsyncCompilation = prevAsync; }
            }
            RenderTexture.active = m_SceneRt;
            if (!renderSceneDepth)
                GL.Clear(true, true, Color.black, 1f);

            var rect = new Rect(0f, 0f, Size, Size);
            Handles.SetCamera(rect, m_Cam);
            Handles.matrix = Matrix4x4.identity;
            Handles.color = Color.white;
            Handles.zTest = CompareFunction.Always;
            Handles.lighting = true;

            draw();

            m_Readback.ReadPixels(new Rect(0, 0, Size, Size), 0, 0);
            m_Readback.Apply(false, false);
            var pixels = m_Readback.GetPixels32();
            int nonBlack = 0;
            for (int i = 0; i < pixels.Length; i++)
                if (pixels[i].r > 4 || pixels[i].g > 4 || pixels[i].b > 4)
                    nonBlack++;
            Record("img." + name + ".hasPixels", nonBlack > 0);
            if (name == "ztest_depth")
            {
                // Top half (LessEqual behind FrontCube) vs bottom half (Always behind FrontCube).
                // ReadPixels row 0 is bottom of image: y=70 is top half (red occluded by FrontCube),
                // y=58 is bottom half (green drawn on top of FrontCube).
                Color32 topCenter = pixels[70 * Size + 64];
                Color32 botCenter = pixels[58 * Size + 64];
                Record("ztest.lessEqualOccluded", topCenter.r < 128 && topCenter.g < 150 && topCenter.b > 100);
                Record("ztest.alwaysOnTop", botCenter.g > 200 && botCenter.r < 64);
            }
            File.WriteAllBytes(Path.Combine(m_Directory, name + ".png"), m_Readback.EncodeToPNG());
        }
        finally
        {
            m_FrontCube.SetActive(true);
            m_BackCube.SetActive(true);
            m_SideParent.SetActive(true);
            m_SubmeshObj.SetActive(true);
            Handles.matrix = prevMatrix;
            Handles.color = prevColor;
            Handles.zTest = prevZTest;
            Handles.lighting = prevLighting;
            Camera.SetupCurrent(prevCam);
            RenderTexture.active = prevRt;
        }
    }

    void DrawLinesBasic()
    {
        Handles.color = Color.red;
        Handles.DrawLine(new Vector3(-2.2f, 1.8f, 0f), new Vector3(2.2f, 1.8f, 0f));
        Handles.color = Color.green;
        Handles.DrawLine(new Vector3(-2.2f, 1.2f, 0f), new Vector3(2.2f, 1.2f, 0f), 6f);
        Handles.color = Color.blue;
        Handles.DrawLines(new[]
        {
            new Vector3(-2.2f, 0.5f, 0f), new Vector3(-0.3f, 0.5f, 0f),
            new Vector3(0.3f, 0.5f, 0f), new Vector3(2.2f, 0.5f, 0f),
        });
        Handles.color = Color.yellow;
        Handles.DrawPolyLine(new Vector3(-2.2f, -0.2f, 0f), new Vector3(-0.8f, 0.1f, 0f), new Vector3(0.8f, -0.5f, 0f), new Vector3(2.2f, -0.2f, 0f));
        Handles.color = Color.cyan;
        Handles.DrawDottedLine(new Vector3(-2.2f, -1.0f, 0f), new Vector3(2.2f, -1.0f, 0f), 4f);
        Handles.DrawBezier(
            new Vector3(-2.2f, -1.8f, 0f), new Vector3(2.2f, -1.8f, 0f),
            new Vector3(-1.0f, -0.8f, 0f), new Vector3(1.0f, -2.5f, 0f),
            Color.magenta, null, 4f);
        Handles.color = Color.white;
        Handles.DrawWireCube(new Vector3(0f, 0f, 0.5f), new Vector3(1.0f, 1.0f, 1.0f));
    }

    void DrawAaAndPolys()
    {
        Handles.color = Color.white;
        Handles.DrawAAPolyLine(5f, new Vector3(-2.2f, 1.5f, 0f), new Vector3(0f, 2.0f, 0f), new Vector3(2.2f, 1.5f, 0f));
        Handles.DrawAAPolyLine(6f,
            new[] { Color.red, Color.green, Color.blue },
            new[] { new Vector3(-2.2f, 0.6f, 0f), new Vector3(0f, 0.9f, 0f), new Vector3(2.2f, 0.6f, 0f) });
        Handles.color = new Color(1f, 0.5f, 0f, 1f);
        Handles.DrawAAConvexPolygon(
            new Vector3(-2.0f, -0.2f, 0f), new Vector3(-0.3f, -0.2f, 0f),
            new Vector3(-0.5f, -1.6f, 0f), new Vector3(-1.8f, -1.6f, 0f));
        Handles.DrawSolidRectangleWithOutline(
            new[]
            {
                new Vector3(0.3f, -0.2f, 0f), new Vector3(2.0f, -0.2f, 0f),
                new Vector3(2.0f, -1.6f, 0f), new Vector3(0.3f, -1.6f, 0f),
            },
            new Color(0.2f, 0.8f, 0.3f, 0.6f), Color.white);
    }

    void DrawDiscsAndArcs()
    {
        Handles.color = Color.red;
        Handles.DrawWireDisc(new Vector3(-1.5f, 1.2f, 0f), Vector3.back, 0.8f);
        Handles.color = Color.green;
        Handles.DrawWireDisc(new Vector3(1.5f, 1.2f, 0f), Vector3.back, 0.8f, 4f);
        Handles.color = Color.cyan;
        Handles.DrawWireArc(new Vector3(-1.5f, -0.1f, 0f), Vector3.back, Vector3.right, 150f, 0.7f, 4f);
        Handles.color = new Color(0.2f, 0.4f, 1f, 0.85f);
        Handles.DrawSolidDisc(new Vector3(-1.5f, -1.5f, 0f), Vector3.back, 0.75f);
        Handles.color = new Color(1f, 0.3f, 0.2f, 0.85f);
        Handles.DrawSolidArc(new Vector3(1.5f, -1.3f, 0f), Vector3.back, Vector3.right, 135f, 0.85f);
    }

    void DrawCapsLitUnlit()
    {
        Handles.lighting = true;
        Handles.color = new Color(0.9f, 0.3f, 0.2f, 1f);
        Handles.CubeHandleCap(1, new Vector3(-1.8f, 1.1f, 0f), Quaternion.Euler(20f, 35f, 0f), 0.7f, EventType.Repaint);
        Handles.color = new Color(0.2f, 0.9f, 0.3f, 1f);
        Handles.SphereHandleCap(2, new Vector3(-0.6f, 1.1f, 0f), Quaternion.identity, 0.7f, EventType.Repaint);
        Handles.color = new Color(0.2f, 0.4f, 1.0f, 1f);
        Handles.ConeHandleCap(3, new Vector3(0.6f, 1.1f, 0f), Quaternion.Euler(-20f, 30f, 0f), 0.7f, EventType.Repaint);
        Handles.color = new Color(1.0f, 0.8f, 0.2f, 1f);
        Handles.CylinderHandleCap(4, new Vector3(1.8f, 1.1f, 0f), Quaternion.Euler(25f, 20f, 0f), 0.6f, EventType.Repaint);

        Handles.lighting = false;
        Handles.color = Color.cyan;
        Handles.RectangleHandleCap(5, new Vector3(-1.8f, -1.0f, 0f), Quaternion.identity, 0.45f, EventType.Repaint);
        Handles.color = Color.magenta;
        Handles.DotHandleCap(6, new Vector3(-0.6f, -1.0f, 0f), Quaternion.identity, 0.35f, EventType.Repaint);
        Handles.color = Color.yellow;
        Handles.CircleHandleCap(7, new Vector3(0.6f, -1.0f, 0f), Quaternion.identity, 0.45f, EventType.Repaint);
        Handles.color = Color.white;
        Handles.ArrowHandleCap(8, new Vector3(1.8f, -1.2f, 0f), Quaternion.Euler(-60f, 0f, 0f), 0.9f, EventType.Repaint);
    }

    void DrawZTestDepth()
    {
        // FrontCube is rendered at z=0 with depth buffer populated.
        // Top half: LessEqual — line & cap at z=+1 behind FrontCube should be occluded by cube!
        Handles.zTest = CompareFunction.LessEqual;
        Handles.color = Color.red;
        Handles.DrawLine(new Vector3(-2.0f, 0.25f, 1.0f), new Vector3(2.0f, 0.25f, 1.0f), 6f);
        Handles.CubeHandleCap(10, new Vector3(0f, 0.25f, 1.0f), Quaternion.identity, 0.6f, EventType.Repaint);

        // Bottom half: Always — line & cap at z=+1 behind FrontCube should draw ON TOP!
        Handles.zTest = CompareFunction.Always;
        Handles.color = Color.green;
        Handles.DrawLine(new Vector3(-2.0f, -0.25f, 1.0f), new Vector3(2.0f, -0.25f, 1.0f), 6f);
        Handles.CubeHandleCap(11, new Vector3(0f, -0.25f, 1.0f), Quaternion.identity, 0.6f, EventType.Repaint);
    }

    void RecordPickingAndVertices()
    {
        var prevRt = RenderTexture.active;
        var prevCam = Camera.current;
        try
        {
            RenderTexture.active = m_SceneRt;
            var rect = new Rect(0f, 0f, Size, Size);
            Handles.SetCamera(rect, m_Cam);

            // Center of 128x128 viewport hits FrontCube (z=0), occluding BackCube (z=2).
            Vector2 center = new Vector2(Size * 0.5f, Size * 0.5f);
            Vector2 corner = new Vector2(2f, 2f);
            Vector2 sidePt = HandleUtility.WorldToGUIPoint(m_SideChild.transform.position);
            Vector2 sub0Pt = HandleUtility.WorldToGUIPoint(new Vector3(-1.8f, 0.45f, 0f));
            Vector2 sub1Pt = HandleUtility.WorldToGUIPoint(new Vector3(-1.8f, -0.45f, 0f));

            var hitFront = HandleUtility.PickGameObject(center, false);
            Record("pick.front", hitFront != null ? hitFront.name : "null");

            var hitMiss = HandleUtility.PickGameObject(corner, false, null, null, out int missMatIdx);
            Record("pick.miss", hitMiss != null ? hitMiss.name : "null");
            Record("pick.missMat", missMatIdx);

            var hitIgnore = HandleUtility.PickGameObject(center, false, new[] { m_FrontCube });
            Record("pick.ignoreFront", hitIgnore != null ? hitIgnore.name : "null");

            var hitFilter = HandleUtility.PickGameObject(center, false, null, new[] { m_BackCube });
            Record("pick.filterBack", hitFilter != null ? hitFilter.name : "null");

            var hitEmptyFilter = HandleUtility.PickGameObject(center, false, null, Array.Empty<GameObject>());
            Record("pick.emptyFilter", hitEmptyFilter != null ? hitEmptyFilter.name : "null");

            var hitNullElemFilter = HandleUtility.PickGameObject(center, false, null, new GameObject[] { null });
            Record("pick.nullElemFilter", hitNullElemFilter != null ? hitNullElemFilter.name : "null");

            SceneVisibilityManager.instance.DisablePicking(m_FrontCube, false);
            var hitDisabled = HandleUtility.PickGameObject(center, false);
            SceneVisibilityManager.instance.EnablePicking(m_FrontCube, false);
            Record("pick.visibilityDisabled", hitDisabled != null ? hitDisabled.name : "null");

            var prevSel = Selection.activeGameObject;
            try
            {
                Selection.activeGameObject = null;
                var hitSideNoBase = HandleUtility.PickGameObject(sidePt, false);
                var hitSideBase = HandleUtility.PickGameObject(sidePt, true, null, null, out int firstMatIdx);
                Record("pick.sideNoBase", hitSideNoBase != null ? hitSideNoBase.name : "null");
                Record("pick.sideSelectBase", hitSideBase != null ? hitSideBase.name : "null");
                Record("pick.sideSelectBaseMat", firstMatIdx);

                // Picking-disabled [SelectionBase] parent is skipped by FindSelectionBaseForPicking.
                SceneVisibilityManager.instance.DisablePicking(m_SideParent, false);
                var hitSideBaseDisabled = HandleUtility.PickGameObject(sidePt, true);
                SceneVisibilityManager.instance.EnablePicking(m_SideParent, false);
                Record("pick.sideBaseDisabled", hitSideBaseDisabled != null ? hitSideBaseDisabled.name : "null");

                // Second-click selectPrefabRoot: when SideParent is already selected, picking SideChild returns SideChild.
                Selection.activeGameObject = m_SideParent;
                var hitSideSecond = HandleUtility.PickGameObject(sidePt, true, null, null, out int secondMatIdx);
                Record("pick.sideSecondClick", hitSideSecond != null ? hitSideSecond.name : "null");
                Record("pick.sideSecondClickMat", secondMatIdx);
            }
            finally
            {
                Selection.activeGameObject = prevSel;
            }

            // Measure whether Handles.SetCamera alters RenderTexture.active when targetTexture is non-null.
            RenderTexture.active = null;
            Handles.SetCamera(rect, m_Cam);
            Record("camera.setCameraActiveRT", RenderTexture.active == null ? "null" : RenderTexture.active.name);
            RenderTexture.active = m_SceneRt;
            Handles.SetCamera(rect, m_Cam);

            // Measure DrawAAPolyLine short colors array behavior under Repaint.
            var aaLogs = new List<string>();
            Application.LogCallback onLog = (msg, _, type) => aaLogs.Add(type + ":" + msg);
            Application.logMessageReceived += onLog;
            try
            {
                Handles.DrawAAPolyLine(2f, new[] { Color.red }, new[] { Vector3.zero, Vector3.right });
            }
            finally
            {
                Application.logMessageReceived -= onLog;
            }
            Record("aa.shortColorsLog", string.Join(" | ", aaLogs));

            var hitSub0 = HandleUtility.PickGameObject(sub0Pt, out int matIdx0);
            var hitSub1 = HandleUtility.PickGameObject(sub1Pt, out int matIdx1);
            Record("pick.submesh0.name", hitSub0 != null ? hitSub0.name : "null");
            Record("pick.submesh0.matIndex", matIdx0);
            Record("pick.submesh1.name", hitSub1 != null ? hitSub1.name : "null");
            Record("pick.submesh1.matIndex", matIdx1);

            // Plain multi-submesh object with selectPrefabRoot=true and no selection: materialIndex resets to 0.
            var prevSubSel = Selection.activeGameObject;
            try
            {
                Selection.activeGameObject = null;
                var hitSub1Base = HandleUtility.PickGameObject(sub1Pt, true, null, null, out int sub1BaseMat);
                Record("pick.submesh1SelectBase.name", hitSub1Base != null ? hitSub1Base.name : "null");
                Record("pick.submesh1SelectBase.matIndex", sub1BaseMat);
            }
            finally { Selection.activeGameObject = prevSubSel; }

            var rectAll = HandleUtility.PickRectObjects(new Rect(0f, 0f, Size, Size));
            Record("pick.rectAll", string.Join(",", rectAll.Select(g => g.name).OrderBy(n => n, StringComparer.Ordinal)));

            var rectRight = HandleUtility.PickRectObjects(new Rect(Size * 0.65f, 0f, Size * 0.35f, Size));
            Record("pick.rectRight", string.Join(",", rectRight.Select(g => g.name).OrderBy(n => n, StringComparer.Ordinal)));

            // Partial-overlap control: left half of viewport covers half of FrontCube (vp.x in [0.39, 0.61]).
            var rectHalfFront = HandleUtility.PickRectObjects(new Rect(0f, 0f, Size * 0.5f, Size));
            Record("pick.rectHalfFront", rectHalfFront.Any(g => g == m_FrontCube));

            // Spanning-quad control: large quad whose 4 corners all project outside a small central marquee rect.
            var spanGo = GameObject.CreatePrimitive(PrimitiveType.Quad);
            spanGo.name = "SpanQuad";
            spanGo.transform.position = new Vector3(0f, 0f, 0.5f);
            spanGo.transform.localScale = new Vector3(12f, 12f, 1f);
            try
            {
                var rectCenterSmall = HandleUtility.PickRectObjects(new Rect(Size * 0.4375f, Size * 0.4375f, Size * 0.125f, Size * 0.125f));
                Record("pick.rectSpanningQuad", rectCenterSmall.Any(g => g == spanGo));
            }
            finally
            {
                DestroyImmediate(spanGo);
            }

            // FindNearestVertex
            Vector3 frontCornerWorld = m_FrontCube.transform.TransformPoint(new Vector3(0.5f, 0.5f, -0.5f));
            Vector2 frontCornerGui = HandleUtility.WorldToGUIPoint(frontCornerWorld);
            bool vHit = HandleUtility.FindNearestVertex(frontCornerGui, out Vector3 vPos);
            Record("vertex.hit", vHit);
            Record("vertex.hitPos", FormatVec3(vPos));

            bool vIgnore = HandleUtility.FindNearestVertex(frontCornerGui, null, new[] { m_FrontCube.transform }, out Vector3 vIgnPos);
            Record("vertex.ignoreFront", vIgnore);
            Record("vertex.ignoreFrontPos", FormatVec3(vIgnPos));

            bool vList = HandleUtility.FindNearestVertex(sidePt, new[] { m_SideChild.transform }, null, out Vector3 vListPos);
            Record("vertex.explicitList", vList);
            Record("vertex.explicitListX", Math.Round(vListPos.x, 3));

            bool vEmpty = HandleUtility.FindNearestVertex(center, Array.Empty<Transform>(), null, out _);
            Record("vertex.emptyList", vEmpty);

            // Far-distance vertex query (~60.8 px from FrontCube's nearest corner) to measure radius cutoff.
            bool vFar = HandleUtility.FindNearestVertex(corner, new[] { m_FrontCube.transform }, null, out _, out GameObject vFarGo);
            Record("vertex.farMiss", vFar);
            Record("vertex.farMissGo", vFarGo != null ? vFarGo.name : "null");

            // PickRectObjects far-clipped cube (z = 200 > farClipPlane 100) and diagonal mesh corner miss controls.
            var farCube = GameObject.CreatePrimitive(PrimitiveType.Cube);
            farCube.name = "FarCube";
            farCube.transform.position = new Vector3(0f, 0f, 200f);
            var diagGo = new GameObject("DiagMesh");
            var diagMf = diagGo.AddComponent<MeshFilter>();
            var diagMr = diagGo.AddComponent<MeshRenderer>();
            var diagMesh = new Mesh();
            diagMesh.vertices = new[] { new Vector3(-2.5f, -2.5f, 0f), new Vector3(2.5f, 2.5f, 0f), new Vector3(2.4f, 2.5f, 0f) };
            diagMesh.triangles = new[] { 0, 1, 2 };
            diagMesh.RecalculateBounds();
            diagMf.sharedMesh = diagMesh;
            diagMr.sharedMaterial = new Material(Shader.Find("Unlit/Color"));
            try
            {
                var rectWithFar = HandleUtility.PickRectObjects(new Rect(0f, 0f, Size, Size));
                Record("pick.rectFarClipped", rectWithFar.Any(g => g == farCube));
                var rectCorner = HandleUtility.PickRectObjects(new Rect(0f, 0f, 16f, 16f));
                Record("pick.rectDiagonalMiss", rectCorner.Any(g => g == diagGo));
            }
            finally
            {
                DestroyImmediate(farCube);
                DestroyImmediate(diagGo);
                DestroyImmediate(diagMesh);
            }

            // Measure DrawAAPolyLine(width, colors, points) interaction with non-white Handles.color.
            var prevClear = m_Cam.clearFlags;
            var prevBg = m_Cam.backgroundColor;
            var prevColor = Handles.color;
            var prevZTest = Handles.zTest;
            var tintRt = new RenderTexture(Size, Size, 24, RenderTextureFormat.ARGB32);
            tintRt.Create();
            try
            {
                m_Cam.targetTexture = tintRt;
                m_Cam.clearFlags = CameraClearFlags.SolidColor;
                m_Cam.backgroundColor = Color.black;
                RenderTexture.active = tintRt;
                GL.Clear(true, true, Color.black);
                Handles.SetCamera(rect, m_Cam);
                Handles.zTest = CompareFunction.Always;
                Handles.color = new Color(1f, 0f, 0f, 0.5f);
                Handles.DrawAAPolyLine(8f,
                    new[] { Color.white, Color.white },
                    new[] { new Vector3(-2f, 0f, 0f), new Vector3(2f, 0f, 0f) });
                var tex = new Texture2D(Size, Size, TextureFormat.RGBA32, false);
                tex.ReadPixels(new Rect(0, 0, Size, Size), 0, 0);
                tex.Apply();
                Color32 px = tex.GetPixel(Size / 2, Size / 2);
                DestroyImmediate(tex);
                // Record coarse classification ("red" vs "white") so minor AA alpha rounding does not flake.
                Record("aa.tintedMultiColorHasGreen", px.g > 32);
                Record("aa.tintedMultiColorHasRed", px.r > 64);
            }
            finally
            {
                Handles.color = prevColor;
                Handles.zTest = prevZTest;
                m_Cam.clearFlags = prevClear;
                m_Cam.backgroundColor = prevBg;
                m_Cam.targetTexture = m_SceneRt;
                RenderTexture.active = m_SceneRt;
                tintRt.Release();
                DestroyImmediate(tintRt);
            }

            // Null Camera.current controls for PickGameObject, PickRectObjects, and FindNearestVertex.
            Camera.SetupCurrent(null);
            Record("pick.nullCam", CatchName(() => HandleUtility.PickGameObject(center, false)));
            Record("pick.rectNullCam", CatchName(() => HandleUtility.PickRectObjects(new Rect(0f, 0f, Size, Size))));
            Record("vertex.nullCam", CatchName(() => HandleUtility.FindNearestVertex(center, out _)));
        }
        finally
        {
            Camera.SetupCurrent(prevCam);
            RenderTexture.active = prevRt;
        }
    }

    static string CatchName(Action act)
    {
        try { act(); return "none"; }
        catch (Exception e) { return e.GetType().Name; }
    }

    static string FormatVec3(Vector3 v) =>
        string.Format(CultureInfo.InvariantCulture, "{0:F3},{1:F3},{2:F3}", v.x, v.y, v.z);

    void Record(string key, object value)
    {
        string json;
        if (value == null) json = "null";
        else if (value is bool b) json = b ? "true" : "false";
        else if (value is int iv) json = iv.ToString(CultureInfo.InvariantCulture);
        else if (value is float fv) json = fv.ToString("R", CultureInfo.InvariantCulture);
        else if (value is double dv) json = dv.ToString("R", CultureInfo.InvariantCulture);
        else json = "\"" + value.ToString().Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\n", "\\n") + "\"";
        m_Output.Append("{\"k\":\"").Append(key).Append("\",\"v\":").Append(json).Append("}\n");
    }

    void Finish()
    {
        if (m_Done) return;
        m_Done = true;
        Record("complete", true);
        Directory.CreateDirectory(m_Directory);
        File.WriteAllText(Path.Combine(m_Directory, "values.jsonl"), m_Output.ToString());
        EditorApplication.Exit(0);
    }
}
