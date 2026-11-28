using System;
using System.Collections;
using System.Collections.Generic;
using System.IO;
using System.Text;
using UnityEngine;
using UnityEngine.UIElements;

/// <summary>
/// Measures built-in render pipeline OnGUI immediate draws (GL.Begin/End, Graphics.DrawTexture,
/// Graphics.DrawMeshNow) interleaved with GUI.DrawTexture across five camera/overlay setups:
/// 1. No camera: undrawn clear pixel & cross-frame persistence, strict call-order interleaving
///    and GUI.depth ordering across two behaviours.
/// 2. Full-screen camera + ScreenSpaceOverlay Canvas + UIDocument panel: z-order of OnGUI
///    immediate draws relative to overlay UI and camera clear alpha.
/// 3. Sub-rect camera (0.25, 0.25, 0.5, 0.5): OnGUI immediate draws outside and inside the
///    camera rect use the full screen viewport.
/// 4. Offscreen-only camera (targetTexture set): OnGUI immediate draws go to the screen, not the
///    offscreen RenderTexture.
/// </summary>
public sealed class OnGuiImmediateProbe : MonoBehaviour
{
    sealed class DepthSlave : MonoBehaviour
    {
        public bool Active;
        public int Depth;
        public Material Mat;
        public Texture2D Tex;

        void OnGUI()
        {
            if (!Active) return;
            GUI.depth = Depth;
            if (Event.current.type != EventType.Repaint) return;
            // Draw a GL quad on the left half (10..50, 120..160) and a GUI.DrawTexture on (30..70, 120..160).
            if (Depth == 10)
            {
                DrawGlRect(Mat, new Rect(10, 120, 40, 40), new Color(1f, 0f, 0f, 1f));
                GUI.DrawTexture(new Rect(30, 120, 40, 40), Tex);
            }
            else
            {
                // Front behaviour (depth 0) overlaps both back draws.
                DrawGlRect(Mat, new Rect(20, 120, 20, 40), new Color(0f, 1f, 0f, 1f));
                GUI.DrawTexture(new Rect(40, 120, 20, 40), Tex);
            }
        }
    }

    StringBuilder m_Out;
    string m_Dir;
    int m_Phase;
    bool m_DrawFrame1Only;

    Material m_Colored;
    Mesh m_UnitQuad;
    Texture2D m_Red, m_Green, m_Yellow, m_Cyan, m_White, m_Black;
    DepthSlave m_BackDepth, m_FrontDepth;

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void StartProbe()
    {
        var dir = Environment.GetEnvironmentVariable("ONGUI_IMMEDIATE_OUT");
        if (string.IsNullOrEmpty(dir)) return;
        var go = new GameObject("OnGuiImmediateProbe");
        var probe = go.AddComponent<OnGuiImmediateProbe>();
        probe.m_Dir = dir;
        probe.m_Out = new StringBuilder();
        probe.Init();
    }

    static Texture2D Solid(Color32 c)
    {
        var t = new Texture2D(2, 2, TextureFormat.RGBA32, false) { filterMode = FilterMode.Point };
        t.SetPixels32(new[] { c, c, c, c });
        t.Apply(false);
        return t;
    }

    static void DrawGlRect(Material mat, Rect r, Color c)
    {
        mat.SetPass(0);
        GL.Begin(GL.QUADS);
        GL.Color(c);
        GL.Vertex3(r.xMin, r.yMin, 0f);
        GL.Vertex3(r.xMax, r.yMin, 0f);
        GL.Vertex3(r.xMax, r.yMax, 0f);
        GL.Vertex3(r.xMin, r.yMax, 0f);
        GL.End();
    }

    void Init()
    {
        m_Colored = new Material(Shader.Find("Hidden/Internal-Colored"));
        m_Colored.hideFlags = HideFlags.HideAndDontSave;
        m_Colored.SetInt("_SrcBlend", (int)UnityEngine.Rendering.BlendMode.SrcAlpha);
        m_Colored.SetInt("_DstBlend", (int)UnityEngine.Rendering.BlendMode.OneMinusSrcAlpha);
        m_Colored.SetInt("_Cull", (int)UnityEngine.Rendering.CullMode.Off);
        m_Colored.SetInt("_ZWrite", 0);

        m_UnitQuad = new Mesh { name = "UnitQuad" };
        m_UnitQuad.vertices = new[]
        {
            new Vector3(0f, 0f, 0f),
            new Vector3(1f, 0f, 0f),
            new Vector3(1f, 1f, 0f),
            new Vector3(0f, 1f, 0f),
        };
        m_UnitQuad.colors = new[] { Color.magenta, Color.magenta, Color.magenta, Color.magenta };
        m_UnitQuad.triangles = new[] { 0, 1, 2, 0, 2, 3 };
        m_UnitQuad.RecalculateBounds();

        m_Red = Solid(new Color32(255, 0, 0, 255));
        m_Green = Solid(new Color32(0, 255, 0, 255));
        m_Yellow = Solid(new Color32(255, 255, 0, 255));
        m_Cyan = Solid(new Color32(0, 255, 255, 255));
        m_White = Solid(new Color32(255, 255, 255, 255));
        m_Black = Solid(new Color32(0, 0, 0, 255));

        m_BackDepth = new GameObject("DepthBack").AddComponent<DepthSlave>();
        m_BackDepth.Depth = 10;
        m_BackDepth.Mat = m_Colored;
        m_BackDepth.Tex = m_Cyan;

        m_FrontDepth = new GameObject("DepthFront").AddComponent<DepthSlave>();
        m_FrontDepth.Depth = 0;
        m_FrontDepth.Mat = m_Colored;
        m_FrontDepth.Tex = m_Yellow;
    }

    void Put(string key, object value) =>
        m_Out.Append("{\"k\":").Append(Json(key)).Append(",\"v\":").Append(Json(value)).Append("}\n");

    static int[] Rgba(Texture2D shot, int guiX, int guiY)
    {
        // GUI coordinates are top-left; ReadPixels is bottom-left.
        Color32 c = shot.GetPixel(guiX, shot.height - 1 - guiY);
        return new[] { (int)c.r, (int)c.g, (int)c.b, (int)c.a };
    }

    void OnGUI()
    {
        if (Event.current.type != EventType.Repaint) return;
        switch (m_Phase)
        {
            case 1:
                // Phase 1a: draw a green GL quad on one frame only, then check persistence on next frame.
                if (m_DrawFrame1Only)
                {
                    DrawGlRect(m_Colored, new Rect(10, 10, 40, 40), new Color(0f, 1f, 0f, 1f));
                }
                break;

            case 2:
                // Phase 2: strict interleaving with no camera.
                GUI.DrawTexture(new Rect(0, 0, 240, 115), m_Black);
                GUI.DrawTexture(new Rect(10, 10, 80, 60), m_Red);
                Graphics.DrawTexture(new Rect(40, 20, 80, 60), m_Green);
                DrawGlRect(m_Colored, new Rect(70, 30, 80, 60), new Color(0f, 0f, 1f, 1f));
                GUI.DrawTexture(new Rect(100, 40, 80, 60), m_Yellow);
                m_Colored.SetPass(0);
                Graphics.DrawMeshNow(m_UnitQuad, Matrix4x4.TRS(new Vector3(130, 50, 0), Quaternion.identity, new Vector3(80, 60, 1)));
                break;

            case 3:
                // Phase 3: full-screen camera + Canvas + UIDocument; OnGUI immediate draws overlap both.
                DrawGlRect(m_Colored, new Rect(40, 50, 120, 40), new Color(0f, 0f, 1f, 1f));
                Graphics.DrawTexture(new Rect(80, 70, 120, 40), m_Green);
                break;

            case 4:
                // Phase 4: sub-rect camera (0.25, 0.25, 0.5, 0.5); draws outside and inside rect.
                DrawGlRect(m_Colored, new Rect(10, 10, 40, 40), new Color(0f, 0f, 1f, 1f));
                DrawGlRect(m_Colored, new Rect(140, 70, 40, 40), new Color(0f, 1f, 0f, 1f));
                Graphics.DrawTexture(new Rect(260, 130, 40, 40), m_Red);
                break;

            case 5:
                // Phase 5: offscreen-only camera; draws must go to screen, not RT.
                DrawGlRect(m_Colored, new Rect(20, 20, 40, 40), new Color(0f, 1f, 0f, 1f));
                Graphics.DrawTexture(new Rect(100, 20, 40, 40), m_Red);
                break;
        }
    }

    static Texture2D CaptureScreen(string saveDir = null, string saveName = null)
    {
        var shot = new Texture2D(Screen.width, Screen.height, TextureFormat.RGBA32, false);
        shot.ReadPixels(new Rect(0, 0, Screen.width, Screen.height), 0, 0);
        shot.Apply(false);
        if (!string.IsNullOrEmpty(saveDir) && !string.IsNullOrEmpty(saveName) && Environment.GetEnvironmentVariable("ONGUI_SAVE_PNG") == "1")
        {
            Directory.CreateDirectory(saveDir);
            File.WriteAllBytes(Path.Combine(saveDir, saveName + ".png"), shot.EncodeToPNG());
        }
        return shot;
    }

    IEnumerator Start()
    {
        // Let initial frames settle before capturing.
        yield return null;
        yield return null;

        // Phase 0: no camera, no draws.
        m_Phase = 0;
        yield return new WaitForEndOfFrame();
        var shot = CaptureScreen();
        Put("screen", new[] { shot.width, shot.height });
        Put("nocam.blank", Rgba(shot, 160, 90));
        Destroy(shot);

        // Phase 1: draw GL quad on one frame, then draw nothing on the next frame (checks clear/persistence).
        m_Phase = 1;
        m_DrawFrame1Only = true;
        yield return new WaitForEndOfFrame();
        shot = CaptureScreen();
        Put("nocam.frame1_drawn", Rgba(shot, 25, 25));
        Destroy(shot);

        m_DrawFrame1Only = false;
        yield return new WaitForEndOfFrame();
        shot = CaptureScreen();
        Put("nocam.frame2_after_nodraw", Rgba(shot, 25, 25));
        Destroy(shot);

        // Phase 2: no camera, strict interleaving + GUI.depth across two behaviours.
        m_Phase = 2;
        m_BackDepth.Active = true;
        m_FrontDepth.Active = true;
        yield return null;
        yield return new WaitForEndOfFrame();
        shot = CaptureScreen();
        Put("nocam.interleave.gui1", Rgba(shot, 20, 20));
        Put("nocam.interleave.gfx_over_gui1", Rgba(shot, 50, 30));
        Put("nocam.interleave.gl_over_gfx", Rgba(shot, 80, 40));
        Put("nocam.interleave.gui2_over_gl", Rgba(shot, 110, 50));
        Put("nocam.interleave.mesh_over_gui2", Rgba(shot, 140, 60));
        Put("nocam.interleave.mesh_only", Rgba(shot, 190, 90));
        Put("nocam.interleave.undrawn", Rgba(shot, 290, 160));
        Put("nocam.depth.back_gl", Rgba(shot, 15, 140));
        Put("nocam.depth.front_gl_over_back_gl", Rgba(shot, 25, 140));
        Put("nocam.depth.front_gl_over_back_gui", Rgba(shot, 35, 140));
        Put("nocam.depth.front_gui_over_back_gui", Rgba(shot, 50, 140));
        Put("nocam.depth.back_gui_only", Rgba(shot, 65, 140));
        Destroy(shot);
        m_BackDepth.Active = false;
        m_FrontDepth.Active = false;

        // Phase 3: full-screen camera (alpha 0.5) + ScreenSpaceOverlay Canvas + UIDocument + OnGUI immediate.
        var camGo = new GameObject("MainCamera");
        var cam = camGo.AddComponent<Camera>();
        cam.clearFlags = CameraClearFlags.SolidColor;
        cam.backgroundColor = new Color(0.2f, 0.2f, 0.2f, 0.5f);

        var canvasGo = new GameObject("OverlayCanvas", typeof(RectTransform));
        var canvas = canvasGo.AddComponent<Canvas>();
        canvas.renderMode = RenderMode.ScreenSpaceOverlay;
        canvas.sortingOrder = 0;
        var quadGo = new GameObject("CanvasQuad", typeof(RectTransform));
        quadGo.transform.SetParent(canvasGo.transform, false);
        // Anchor the quad's origin at the canvas's bottom-left corner so its mesh is in screen pixels.
        var quadRect = (RectTransform)quadGo.transform;
        quadRect.anchorMin = Vector2.zero;
        quadRect.anchorMax = Vector2.zero;
        quadRect.pivot = Vector2.zero;
        quadRect.anchoredPosition = Vector2.zero;
        var cr = quadGo.AddComponent<CanvasRenderer>();
        var canvasMesh = new Mesh();
        // Bottom-left canvas coordinates: x in 20..200, y in 40..160 (GUI y 20..140).
        canvasMesh.vertices = new[]
        {
            new Vector3(20, 40, 0), new Vector3(200, 40, 0),
            new Vector3(200, 160, 0), new Vector3(20, 160, 0),
        };
        canvasMesh.uv = new[] { Vector2.zero, Vector2.right, Vector2.one, Vector2.up };
        canvasMesh.triangles = new[] { 0, 1, 2, 0, 2, 3 };
        cr.SetMesh(canvasMesh);
        cr.SetMaterial(Canvas.GetDefaultCanvasMaterial(), Texture2D.whiteTexture);
        cr.SetColor(new Color(0f, 1f, 1f, 1f));

        var panelSettings = ScriptableObject.CreateInstance<PanelSettings>();
        panelSettings.scaleMode = PanelScaleMode.ConstantPixelSize;
        panelSettings.sortingOrder = 1f;
        var docGo = new GameObject("UiDoc");
        var doc = docGo.AddComponent<UIDocument>();
        doc.panelSettings = panelSettings;
        var box = new VisualElement();
        box.style.position = Position.Absolute;
        box.style.left = 60;
        box.style.top = 40;
        box.style.width = 140;
        box.style.height = 100;
        box.style.backgroundColor = new Color(1f, 0.5f, 0f, 1f);
        doc.rootVisualElement.Add(box);

        m_Phase = 3;
        yield return null;
        yield return null;
        yield return new WaitForEndOfFrame();
        shot = CaptureScreen(m_Dir, "phase3");
        Put("cam_overlay.bg", Rgba(shot, 5, 5));
        Put("cam_overlay.canvas", Rgba(shot, 30, 30));
        Put("cam_overlay.uitk", Rgba(shot, 180, 50));
        Put("cam_overlay.gl_over_canvas", Rgba(shot, 50, 60));
        Put("cam_overlay.gl_over_uitk", Rgba(shot, 70, 60));
        Put("cam_overlay.gfx_over_uitk", Rgba(shot, 120, 80));
        Destroy(shot);
        Destroy(canvasGo);
        Destroy(docGo);
        Destroy(panelSettings);
        Destroy(canvasMesh);

        // Phase 4: sub-rect camera (0.25, 0.25, 0.5, 0.5).
        cam.backgroundColor = new Color(0.3f, 0.1f, 0.1f, 1f);
        cam.rect = new Rect(0.25f, 0.25f, 0.5f, 0.5f);
        m_Phase = 4;
        yield return null;
        yield return new WaitForEndOfFrame();
        shot = CaptureScreen(m_Dir, "phase4");
        Put("cam_subrect.inside_bg", Rgba(shot, 100, 90));
        Put("cam_subrect.gl_outside_tl", Rgba(shot, 25, 25));
        Put("cam_subrect.gl_inside", Rgba(shot, 160, 90));
        Put("cam_subrect.gfx_outside_br", Rgba(shot, 280, 150));
        Destroy(shot);

        // Phase 5: offscreen-only camera.
        var rt = new RenderTexture(64, 64, 0, RenderTextureFormat.ARGB32);
        rt.Create();
        cam.rect = new Rect(0f, 0f, 1f, 1f);
        cam.backgroundColor = new Color(0.1f, 0.1f, 0.4f, 1f);
        cam.targetTexture = rt;
        m_Phase = 5;
        yield return null;
        yield return new WaitForEndOfFrame();
        shot = CaptureScreen();
        Put("cam_offscreen.screen_gl", Rgba(shot, 40, 40));
        Put("cam_offscreen.screen_gfx", Rgba(shot, 120, 40));
        Destroy(shot);

        var prevRt = RenderTexture.active;
        RenderTexture.active = rt;
        var rtRead = new Texture2D(64, 64, TextureFormat.RGBA32, false);
        rtRead.ReadPixels(new Rect(0, 0, 64, 64), 0, 0);
        rtRead.Apply(false);
        RenderTexture.active = prevRt;
        Color32 rtPx = rtRead.GetPixel(32, 32);
        Put("cam_offscreen.rt_center", new[] { (int)rtPx.r, (int)rtPx.g, (int)rtPx.b, (int)rtPx.a });
        Destroy(rtRead);
        cam.targetTexture = null;
        rt.Release();
        Destroy(rt);
        Destroy(camGo);

        Put("complete", true);
        Directory.CreateDirectory(m_Dir);
        File.WriteAllText(Path.Combine(m_Dir, "values.jsonl"), m_Out.ToString());
#if UNITY_EDITOR
        UnityEditor.EditorApplication.Exit(0);
#else
        Application.Quit(0);
#endif
    }

    static string Json(object value)
    {
        if (value == null) return "null";
        if (value is bool b) return b ? "true" : "false";
        if (value is int i) return i.ToString();
        if (value is string s) return "\"" + s.Replace("\\", "\\\\").Replace("\"", "\\\"") + "\"";
        if (value is int[] arr)
        {
            var sb = new StringBuilder("[");
            for (int k = 0; k < arr.Length; k++)
            {
                if (k > 0) sb.Append(',');
                sb.Append(arr[k]);
            }
            return sb.Append(']').ToString();
        }
        return "\"" + value + "\"";
    }
}
