using System;
using System.Collections;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Reflection;
using System.Text;
using UnityEngine;
using UnityEngine.UIElements;
#if UNITY_EDITOR
using UnityEditor;
using UnityEditor.TerrainTools;
#endif

public class TerrainDetailClampedProbe : MonoBehaviour
{
    static bool s_Booted;
    bool m_Done;
    bool m_GuiReady;
    bool m_GuiRan;
    string m_OutDir;
    RenderTexture m_PanelRt;
    RenderTexture m_CamRt;
    UIDocument m_Doc;
    static readonly List<string> s_Rows = new List<string>();

#if UNITY_EDITOR
    SceneView m_SceneView;
    Camera m_Cam;
    GameObject m_CamGo;
    GameObject m_TerrainGo;
    Terrain m_Terrain;
    TerrainData m_TerrainData;
    Texture2D m_Tex;
    Material m_Mat;
    Mesh m_TallMesh;
    GameObject m_TallPrefab;
    Mesh m_Mesh1000;
    GameObject m_Prefab1000;
    GameObject m_InvalidPrefab;
    Vector2 m_SavedMinMax;
    List<Vector4> m_SavedPositions;
    int m_FrontPatchIndex = -1;
    Vector2 m_FrontIconPos;
#endif

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Boot()
    {
        if (s_Booted) return;
        s_Booted = true;
        string outDir = Environment.GetEnvironmentVariable("TERRAIN_DETAIL_CLAMPED_OUT");
        if (string.IsNullOrEmpty(outDir)) return;
        var go = new GameObject("TerrainDetailClampedProbeHost");
        DontDestroyOnLoad(go);
        var doc = go.AddComponent<UIDocument>();
        var settings = ScriptableObject.CreateInstance<PanelSettings>();
        settings.scaleMode = PanelScaleMode.ConstantPixelSize;
        settings.scale = 1f;
        doc.panelSettings = settings;
        var host = go.AddComponent<TerrainDetailClampedProbe>();
        host.m_OutDir = outDir;
        host.m_Doc = doc;
    }

    static void Row(string key, object value)
    {
        string text = value == null ? "<null>" : Convert.ToString(value, CultureInfo.InvariantCulture);
        s_Rows.Add("{\"k\":\"" + Esc(key) + "\",\"v\":\"" + Esc(text) + "\"}");
    }

    static string Esc(string s)
    {
        if (s == null) return "";
        var sb = new StringBuilder(s.Length);
        foreach (char c in s)
        {
            switch (c)
            {
                case '\\': sb.Append("\\\\"); break;
                case '"': sb.Append("\\\""); break;
                case '\n': sb.Append("\\n"); break;
                case '\r': sb.Append("\\r"); break;
                case '\t': sb.Append("\\t"); break;
                default:
                    if (c < 0x20) sb.AppendFormat(CultureInfo.InvariantCulture, "\\u{0:x4}", (int)c);
                    else sb.Append(c);
                    break;
            }
        }
        return sb.ToString();
    }

    static string Fmt(Vector2Int[] pts)
    {
        if (pts == null) return "<null>";
        var sb = new StringBuilder("[");
        for (int i = 0; i < pts.Length; i++)
        {
            if (i > 0) sb.Append(',');
            sb.AppendFormat(CultureInfo.InvariantCulture, "({0},{1})", pts[i].x, pts[i].y);
        }
        sb.Append(']');
        return sb.ToString();
    }

    static string FmtV2(Vector2 v) => string.Format(CultureInfo.InvariantCulture, "{0:F3},{1:F3}", v.x, v.y);
    static string FmtV4(Vector4 v) => string.Format(CultureInfo.InvariantCulture, "{0:F2},{1:F2},{2:F2},{3:F0}", v.x, v.y, v.z, v.w);

    static Mesh MakeMesh(string name, int verts, float minY, float maxY)
    {
        var m = new Mesh { name = name };
        var v = new Vector3[verts];
        var uv = new Vector2[verts];
        for (int i = 0; i < verts; i++)
        {
            float y = i == 0 ? minY : (i == 1 ? maxY : 0.5f);
            v[i] = new Vector3((i % 2) * 0.5f - 0.25f, y, 0f);
            uv[i] = Vector2.zero;
        }
        m.vertices = v;
        m.uv = uv;
        m.triangles = verts >= 3 ? new[] { 0, 1, 2 } : Array.Empty<int>();
        m.RecalculateBounds();
        return m;
    }

    static GameObject MakePrefab(string name, Mesh m, Material mat)
    {
        var go = new GameObject(name);
        go.AddComponent<MeshFilter>().sharedMesh = m;
        var r = go.AddComponent<MeshRenderer>();
        if (mat != null) r.sharedMaterial = mat;
        return go;
    }

    static void FillPatch(TerrainData td, int layer, int px, int py, int perPatch, int total, int maxPerCell = 16)
    {
        var map = td.GetDetailLayer(0, 0, td.detailWidth, td.detailHeight, layer);
        int rem = total;
        for (int ly = 0; ly < perPatch; ly++)
            for (int lx = 0; lx < perPatch; lx++)
            {
                int c = Math.Min(maxPerCell, rem);
                map[py * perPatch + ly, px * perPatch + lx] = c;
                rem -= c;
            }
        td.SetDetailLayer(0, 0, layer, map);
    }

#if UNITY_EDITOR
    sealed class FakeEditContext : IOnSceneGUI
    {
        public SceneView sceneView { get; set; }
        public Texture brushTexture { get; set; }
        public float brushStrength { get; set; }
        public float brushSize { get; set; }
        public bool hitValidTerrain { get; set; }
        public RaycastHit raycastHit { get; set; }
        public int controlId { get; set; }
        public void Repaint(RepaintFlags flag = RepaintFlags.UI) { }
    }

    static PropertyInfo s_ShowWarningsProp;
    static FieldInfo s_ShowTextField;
    static FieldInfo s_LastSvField;
    static FieldInfo s_CurrSvField;
    static PropertyInfo s_CamVeProp;

    static void ResolveReflection()
    {
        var awType = typeof(EditorWindow).Assembly.GetType("UnityEditor.AnnotationWindow");
        s_ShowWarningsProp = awType?.GetProperty("ShowTerrainDebugWarnings", BindingFlags.Public | BindingFlags.Static);
        s_ShowTextField = typeof(PaintDetailsToolUtility).GetField("s_ShowTooManyDetailText", BindingFlags.NonPublic | BindingFlags.Static);
        s_LastSvField = typeof(SceneView).GetField("s_LastActiveSceneView", BindingFlags.NonPublic | BindingFlags.Static);
        s_CurrSvField = typeof(SceneView).GetField("s_CurrentDrawingSceneView", BindingFlags.NonPublic | BindingFlags.Static);
        s_CamVeProp = typeof(SceneView).GetProperty("cameraViewVisualElement", BindingFlags.NonPublic | BindingFlags.Instance);
    }

    static bool GetShowWarnings() => (bool)s_ShowWarningsProp.GetValue(null);
    static void SetShowWarnings(bool v) => s_ShowWarningsProp.SetValue(null, v);
    static bool GetShowTooManyText() => s_ShowTextField != null && (bool)s_ShowTextField.GetValue(null);

    IEnumerator Start()
    {
        if (m_Done || string.IsNullOrEmpty(m_OutDir)) yield break;
        ResolveReflection();
        m_PanelRt = new RenderTexture(800, 600, 16, RenderTextureFormat.ARGB32) { name = "PanelRT" };
        m_PanelRt.Create();
        m_Doc.panelSettings.targetTexture = m_PanelRt;
        m_CamRt = new RenderTexture(800, 600, 16, RenderTextureFormat.ARGB32) { name = "CamRT" };
        m_CamRt.Create();

        var container = new IMGUIContainer(RunInsideGui);
        container.style.position = Position.Absolute;
        container.style.left = 0f;
        container.style.top = 0f;
        container.style.width = 800f;
        container.style.height = 600f;
        m_Doc.rootVisualElement.Add(container);

        m_Tex = new Texture2D(4, 4);
        m_Mat = new Material(Shader.Find("Hidden/Internal-Colored") ?? Shader.Find("Standard"));
        m_TallMesh = MakeMesh("TallMesh", 4, -0.5f, 2.5f);
        m_TallPrefab = MakePrefab("TallPrefab", m_TallMesh, m_Mat);
        m_Mesh1000 = MakeMesh("Mesh1000", 1000, 0f, 1.5f);
        m_Prefab1000 = MakePrefab("Prefab1000", m_Mesh1000, m_Mat);
        m_InvalidPrefab = MakePrefab("InvalidPrefab", m_Mesh1000, null);

        RunNonGuiChecks();
        PrepareGuiScene();

        yield return null;
        yield return null;

        m_GuiReady = true;
        using (var evt = MouseDownEvent.GetPooled(new Event { type = EventType.MouseDown, mousePosition = new Vector2(10f, 10f), button = 0, clickCount = 1 }))
        {
            evt.target = container;
            container.SendEvent(evt);
        }

        yield return null;
        Finish();
    }

    void RunNonGuiChecks()
    {
        // 1. Dirty count increments on TerrainData mutations
        {
            var td = new TerrainData { size = new Vector3(100, 10, 100) };
            int d0 = EditorUtility.GetDirtyCount(td);
            td.SetDetailResolution(64, 64);
            int d1 = EditorUtility.GetDirtyCount(td);
            td.SetDetailScatterMode(DetailScatterMode.InstanceCountMode);
            int d2 = EditorUtility.GetDirtyCount(td);
            td.detailPrototypes = new[] { new DetailPrototype { prototypeTexture = m_Tex, renderMode = DetailRenderMode.Grass } };
            int d3 = EditorUtility.GetDirtyCount(td);
            FillPatch(td, 0, 0, 0, 64, 10);
            int d4 = EditorUtility.GetDirtyCount(td);
            td.SetHoles(0, 0, new bool[2, 2]);
            int d5 = EditorUtility.GetDirtyCount(td);
            td.RemoveDetailPrototype(0);
            int d6 = EditorUtility.GetDirtyCount(td);
            td.size = new Vector3(200, 20, 200);
            int d7 = EditorUtility.GetDirtyCount(td);
            td.heightmapResolution = 65;
            int d8 = EditorUtility.GetDirtyCount(td);
            Row("dirty.res.inc", d1 > d0);
            Row("dirty.mode.inc", d2 > d1);
            Row("dirty.protos.inc", d3 > d2);
            Row("dirty.layer.inc", d4 > d3);
            Row("dirty.holes.inc", d5 > d4);
            Row("dirty.rem.inc", d6 > d5);
            Row("dirty.size.inc", d7 > d6);
            Row("dirty.hmRes.inc", d8 > d7);
            DestroyImmediate(td);
        }

        // 2. Empty / zero-resolution TerrainData
        {
            var td = new TerrainData { size = new Vector3(100, 10, 100) };
            Row("clamped.empty", Fmt(td.GetClampedDetailPatches(1f)));
            td.SetDetailResolution(0, 16);
            Row("clamped.zeroRes", Fmt(td.GetClampedDetailPatches(1f)));
            DestroyImmediate(td);
        }

        // 3. InstanceCountMode exact thresholds, renderMode separation, meshes, instancing, density scaling
        {
            var td = new TerrainData { size = new Vector3(100, 10, 100) };
            td.SetDetailResolution(64, 64);
            td.SetDetailScatterMode(DetailScatterMode.InstanceCountMode);
            td.detailPrototypes = new[]
            {
                new DetailPrototype { prototypeTexture = m_Tex, renderMode = DetailRenderMode.Grass, usePrototypeMesh = false, useDensityScaling = true },
                new DetailPrototype { prototypeTexture = m_Tex, renderMode = DetailRenderMode.Grass, usePrototypeMesh = false, useDensityScaling = true },
                new DetailPrototype { prototypeTexture = m_Tex, renderMode = DetailRenderMode.GrassBillboard, usePrototypeMesh = false, useDensityScaling = true },
                new DetailPrototype { prototype = m_Prefab1000, usePrototypeMesh = true, renderMode = DetailRenderMode.VertexLit, useInstancing = false, useDensityScaling = true },
                new DetailPrototype { prototype = m_Prefab1000, usePrototypeMesh = true, renderMode = DetailRenderMode.VertexLit, useInstancing = true, useDensityScaling = true },
                new DetailPrototype { prototype = m_Prefab1000, usePrototypeMesh = true, renderMode = DetailRenderMode.Grass, useInstancing = false, useDensityScaling = true },
                new DetailPrototype { prototype = m_InvalidPrefab, usePrototypeMesh = true, renderMode = DetailRenderMode.VertexLit, useInstancing = false, useDensityScaling = true },
                new DetailPrototype { prototypeTexture = null, renderMode = DetailRenderMode.Grass, usePrototypeMesh = false, useDensityScaling = true },
            };

            FillPatch(td, 0, 0, 0, 64, 16384);
            Row("ic.grass.16384", Fmt(td.GetClampedDetailPatches(1f)));
            FillPatch(td, 0, 0, 0, 64, 16385);
            Row("ic.grass.16385", Fmt(td.GetClampedDetailPatches(1f)));
            Row("ic.grass.16385.d0", Fmt(td.GetClampedDetailPatches(0f)));
            Row("ic.grass.16385.dneg", Fmt(td.GetClampedDetailPatches(-1f)));
            Row("ic.grass.16385.d05", Fmt(td.GetClampedDetailPatches(0.5f)));

            FillPatch(td, 0, 0, 0, 64, 8192);
            Row("ic.grass.8192.d2", Fmt(td.GetClampedDetailPatches(2f)));
            FillPatch(td, 0, 0, 0, 64, 8193);
            Row("ic.grass.8193.d2", Fmt(td.GetClampedDetailPatches(2f)));

            // 2 Grass layers sum
            FillPatch(td, 0, 0, 0, 64, 8192);
            FillPatch(td, 1, 0, 0, 64, 8192);
            Row("ic.2grass.sum65536", Fmt(td.GetClampedDetailPatches(1f)));
            FillPatch(td, 1, 0, 0, 64, 8193);
            Row("ic.2grass.sum65540", Fmt(td.GetClampedDetailPatches(1f)));

            // Grass + GrassBillboard stay separate
            FillPatch(td, 0, 0, 0, 64, 16384);
            FillPatch(td, 1, 0, 0, 64, 0);
            FillPatch(td, 2, 0, 0, 64, 16384);
            Row("ic.grassAndBb.16384each", Fmt(td.GetClampedDetailPatches(1f)));
            FillPatch(td, 2, 0, 0, 64, 16385);
            Row("ic.grassAndBb.bb16385", Fmt(td.GetClampedDetailPatches(1f)));
            FillPatch(td, 0, 0, 0, 64, 0);
            FillPatch(td, 2, 0, 0, 64, 0);

            // Non-instanced 1000-vert VertexLit mesh
            FillPatch(td, 3, 0, 0, 64, 65);
            Row("ic.mesh1000.65", Fmt(td.GetClampedDetailPatches(1f)));
            FillPatch(td, 3, 0, 0, 64, 66);
            Row("ic.mesh1000.66", Fmt(td.GetClampedDetailPatches(1f)));
            FillPatch(td, 3, 0, 0, 64, 0);

            // Instanced 1000-vert mesh skipped
            FillPatch(td, 4, 0, 0, 64, 1000);
            Row("ic.instMesh1000.1000", Fmt(td.GetClampedDetailPatches(1f)));
            FillPatch(td, 4, 0, 0, 64, 0);

            // Grass-mode mesh combined with Grass texture (65*1000 + 134*4 = 65536 vs + 135*4 = 65540)
            FillPatch(td, 5, 0, 0, 64, 65);
            FillPatch(td, 0, 0, 0, 64, 134);
            Row("ic.grassMeshPlusTex.65536", Fmt(td.GetClampedDetailPatches(1f)));
            FillPatch(td, 0, 0, 0, 64, 135);
            Row("ic.grassMeshPlusTex.65540", Fmt(td.GetClampedDetailPatches(1f)));
            FillPatch(td, 5, 0, 0, 64, 0);
            FillPatch(td, 0, 0, 0, 64, 0);

            // Invalid prototypes skipped
            FillPatch(td, 6, 0, 0, 64, 1000);
            FillPatch(td, 7, 0, 0, 64, 20000);
            Row("ic.invalidProtos", Fmt(td.GetClampedDetailPatches(1f)));

            // useDensityScaling = false ignores density = 0
            td.detailPrototypes = new[]
            {
                new DetailPrototype { prototypeTexture = m_Tex, renderMode = DetailRenderMode.Grass, usePrototypeMesh = false, useDensityScaling = false },
            };
            FillPatch(td, 0, 0, 0, 64, 16385);
            Row("ic.noDensityScale.d0", Fmt(td.GetClampedDetailPatches(0f)));

            // Negative density multi-layer order and extreme negative density 32-bit wraparound
            td.SetDetailResolution(64, 64);
            td.detailPrototypes = new[]
            {
                new DetailPrototype { prototypeTexture = m_Tex, renderMode = DetailRenderMode.Grass, usePrototypeMesh = false, useDensityScaling = true },
                new DetailPrototype { prototypeTexture = m_Tex, renderMode = DetailRenderMode.Grass, usePrototypeMesh = false, useDensityScaling = false },
            };
            FillPatch(td, 0, 0, 0, 64, 16384);
            FillPatch(td, 1, 0, 0, 64, 16385);
            Row("ic.neg.L0scaled_L1unscaled", Fmt(td.GetClampedDetailPatches(-1f)));
            td.SetDetailResolution(64, 64);
            FillPatch(td, 1, 0, 0, 64, 16385);
            FillPatch(td, 0, 0, 0, 64, 16384);
            Row("ic.neg.L1unscaled_L0scaled", Fmt(td.GetClampedDetailPatches(-1f)));

            var m3 = MakeMesh("M3", 3, 0f, 1f);
            var p3 = MakePrefab("P3", m3, m_Mat);
            td.SetDetailResolution(64, 64);
            td.detailPrototypes = new[] { new DetailPrototype { prototype = p3, usePrototypeMesh = true, renderMode = DetailRenderMode.VertexLit, useInstancing = false, useDensityScaling = true } };
            var map3 = new int[64, 64];
            map3[0, 0] = 16;
            map3[0, 1] = 1;
            td.SetDetailLayer(0, 0, 0, map3);
            Row("ic.neg.extremeM3", Fmt(td.GetClampedDetailPatches(-67108864f)));
            DestroyImmediate(p3);
            DestroyImmediate(m3);
            DestroyImmediate(td);
        }

        // 4. Patch ordering in 2x2 grid
        {
            var td = new TerrainData { size = new Vector3(100, 10, 100) };
            td.SetDetailResolution(128, 64);
            td.SetDetailScatterMode(DetailScatterMode.InstanceCountMode);
            td.detailPrototypes = new[] { new DetailPrototype { prototypeTexture = m_Tex, renderMode = DetailRenderMode.Grass } };
            FillPatch(td, 0, 1, 0, 64, 16385);
            FillPatch(td, 0, 0, 1, 64, 16385);
            FillPatch(td, 0, 1, 1, 64, 16385);
            Row("ic.order2x2", Fmt(td.GetClampedDetailPatches(1f)));
            DestroyImmediate(td);
        }

        // 5. CoverageMode threshold (value=255 and value=1)
        {
            var td = new TerrainData { size = new Vector3(1000, 10, 1000) };
            td.SetDetailResolution(16, 16);
            td.SetDetailScatterMode(DetailScatterMode.CoverageMode);
            td.detailPrototypes = new[]
            {
                new DetailPrototype
                {
                    prototypeTexture = m_Tex,
                    renderMode = DetailRenderMode.Grass,
                    useDensityScaling = true,
                    minWidth = 1f,
                    maxWidth = 1f,
                    density = 1f,
                },
            };
            var map255 = new int[16, 16];
            var map1 = new int[16, 16];
            for (int y = 0; y < 16; y++)
                for (int x = 0; x < 16; x++)
                {
                    map255[y, x] = 255;
                    map1[y, x] = 1;
                }
            td.SetDetailLayer(0, 0, 0, map255);
            Row("cov.val255.d0", Fmt(td.GetClampedDetailPatches(0f)));
            Row("cov.val255.dneg", Fmt(td.GetClampedDetailPatches(-1f)));
            Row("cov.val255.below", Fmt(td.GetClampedDetailPatches(0.1280394f)));
            Row("cov.val255.above", Fmt(td.GetClampedDetailPatches(0.1280396f)));
            Row("cov.val255.d1", Fmt(td.GetClampedDetailPatches(1f)));

            td.SetDetailLayer(0, 0, 0, map1);
            Row("cov.val1.below", Fmt(td.GetClampedDetailPatches(0.1280394f)));
            Row("cov.val1.above", Fmt(td.GetClampedDetailPatches(0.1280396f)));

            // Two non-instanced CoverageMode layers in the same patch (checks random carry vs per-layer reset)
            td.detailPrototypes = new[]
            {
                new DetailPrototype { prototypeTexture = m_Tex, renderMode = DetailRenderMode.Grass, useDensityScaling = true, minWidth = 1f, maxWidth = 1f, density = 1f },
                new DetailPrototype { prototypeTexture = m_Tex, renderMode = DetailRenderMode.Grass, useDensityScaling = true, minWidth = 1f, maxWidth = 1f, density = 1f },
            };
            td.SetDetailLayer(0, 0, 0, map255);
            td.SetDetailLayer(0, 0, 1, map255);
            Row("cov.2layer.0.09010", Fmt(td.GetClampedDetailPatches(0.09010f)));
            Row("cov.2layer.0.09015", Fmt(td.GetClampedDetailPatches(0.09015f)));
            Row("cov.2layer.0.09020", Fmt(td.GetClampedDetailPatches(0.09020f)));
            DestroyImmediate(td);
        }

        // 5b. CoverageMode + HasHoles (adjacent-patch hole RNG path + half-hole with value=1 + distant-hole 2x2 controls)
        {
            var td = new TerrainData { heightmapResolution = 33, size = new Vector3(2000, 10, 2000) };
            td.SetDetailResolution(32, 16);
            td.SetDetailScatterMode(DetailScatterMode.CoverageMode);
            td.detailPrototypes = new[]
            {
                new DetailPrototype
                {
                    prototypeTexture = m_Tex,
                    renderMode = DetailRenderMode.Grass,
                    useDensityScaling = true,
                    minWidth = 1f,
                    maxWidth = 1f,
                    density = 1f,
                    holeEdgePadding = 10f,
                },
            };
            var map = new int[32, 32];
            for (int y = 0; y < 16; y++)
                for (int x = 0; x < 16; x++)
                    map[y, x] = 255;
            td.SetDetailLayer(0, 0, 0, map);
            td.SetHoles(16, 0, new bool[16, 1]);
            Row("cov.adjhole.0.1280394", Fmt(td.GetClampedDetailPatches(0.1280394f)));
            Row("cov.adjhole.0.1280396", Fmt(td.GetClampedDetailPatches(0.1280396f)));
            Row("cov.adjhole.0.12825", Fmt(td.GetClampedDetailPatches(0.12825f)));
            Row("cov.adjhole.0.12835", Fmt(td.GetClampedDetailPatches(0.12835f)));
            Row("cov.adjhole.0.12840", Fmt(td.GetClampedDetailPatches(0.12840f)));
            Row("cov.adjhole.0.130", Fmt(td.GetClampedDetailPatches(0.130f)));
            var map1 = new int[32, 32];
            for (int y = 0; y < 16; y++)
                for (int x = 0; x < 16; x++)
                    map1[y, x] = 1;
            td.SetDetailLayer(0, 0, 0, map1);
            td.SetHoles(0, 0, new bool[8, 16]);
            Row("cov.val1.halfhole.d0.15", Fmt(td.GetClampedDetailPatches(0.15f)));
            Row("cov.val1.halfhole.d0.20", Fmt(td.GetClampedDetailPatches(0.20f)));
            DestroyImmediate(td);

            // Distant hole in patch (1,1) with holeEdgePadding=0f on 2x2 terrain (hm33 vs hm129)
            foreach (int hmRes in new[] { 33, 129 })
            {
                var tdDist = new TerrainData { heightmapResolution = hmRes, size = new Vector3(2000, 10, 2000) };
                tdDist.SetDetailResolution(32, 16);
                tdDist.SetDetailScatterMode(DetailScatterMode.CoverageMode);
                tdDist.detailPrototypes = new[]
                {
                    new DetailPrototype
                    {
                        prototypeTexture = m_Tex,
                        renderMode = DetailRenderMode.Grass,
                        useDensityScaling = true,
                        minWidth = 1f,
                        maxWidth = 1f,
                        density = 1f,
                        holeEdgePadding = 0f,
                    },
                };
                tdDist.SetDetailLayer(0, 0, 0, map);
                int last = hmRes - 2;
                tdDist.SetHoles(last, last, new bool[1, 1]);
                string tag = "hm" + hmRes;
                Row("cov.disthole." + tag + ".0.1280394", Fmt(tdDist.GetClampedDetailPatches(0.1280394f)));
                Row("cov.disthole." + tag + ".0.1281", Fmt(tdDist.GetClampedDetailPatches(0.1281f)));

                // Tiny non-zero holeEdgePadding=0.01f with distant hole at (last, last)
                tdDist.detailPrototypes = new[]
                {
                    new DetailPrototype
                    {
                        prototypeTexture = m_Tex,
                        renderMode = DetailRenderMode.Grass,
                        useDensityScaling = true,
                        minWidth = 1f,
                        maxWidth = 1f,
                        density = 1f,
                        holeEdgePadding = 0.01f,
                    },
                };
                Row("cov.disthole." + tag + ".pad0.01.0.1280394", Fmt(tdDist.GetClampedDetailPatches(0.1280394f)));
                Row("cov.disthole." + tag + ".pad0.01.0.1281", Fmt(tdDist.GetClampedDetailPatches(0.1281f)));

                // Same 2x2 distant hole in InstanceCountMode with negative density (L0 scaled + L1 unscaled; perPatch=64 so 16385 fits at <=16/cell)
                tdDist.SetDetailResolution(128, 64);
                tdDist.SetDetailScatterMode(DetailScatterMode.InstanceCountMode);
                tdDist.detailPrototypes = new[]
                {
                    new DetailPrototype { prototypeTexture = m_Tex, renderMode = DetailRenderMode.Grass, useDensityScaling = true, holeEdgePadding = 0f, minWidth = 1f, maxWidth = 1f },
                    new DetailPrototype { prototypeTexture = m_Tex, renderMode = DetailRenderMode.Grass, useDensityScaling = false, holeEdgePadding = 0f, minWidth = 1f, maxWidth = 1f },
                };
                FillPatch(tdDist, 0, 0, 0, 64, 16384);
                FillPatch(tdDist, 1, 0, 0, 64, 16385);
                Row("ic.disthole." + tag + ".neg", Fmt(tdDist.GetClampedDetailPatches(-1f)));
                tdDist.detailPrototypes = new[]
                {
                    new DetailPrototype { prototypeTexture = m_Tex, renderMode = DetailRenderMode.Grass, useDensityScaling = true, holeEdgePadding = 0.01f, minWidth = 1f, maxWidth = 1f },
                    new DetailPrototype { prototypeTexture = m_Tex, renderMode = DetailRenderMode.Grass, useDensityScaling = false, holeEdgePadding = 0.01f, minWidth = 1f, maxWidth = 1f },
                };
                Row("ic.disthole." + tag + ".pad0.01.neg", Fmt(tdDist.GetClampedDetailPatches(-1f)));
                DestroyImmediate(tdDist);
            }

            // 4x4 terrain (hm129 -> holesRes=128) probing testHoles trigger across pad=0, pad=-1, pad=1e-4, pad=0.01
            // and holes at (127,127), (60,60), and (32,0) (immediately adjacent to patch (0,0) = [0..31]x[0..31]).
            {
                var td4 = new TerrainData { heightmapResolution = 129, size = new Vector3(4000, 10, 4000) };
                td4.SetDetailResolution(64, 16);
                td4.SetDetailScatterMode(DetailScatterMode.CoverageMode);
                var map4 = new int[64, 64];
                for (int y = 0; y < 16; y++)
                    for (int x = 0; x < 16; x++)
                        map4[y, x] = 255;
                td4.detailPrototypes = new[]
                {
                    new DetailPrototype { prototypeTexture = m_Tex, renderMode = DetailRenderMode.Grass, useDensityScaling = true, minWidth = 1f, maxWidth = 1f, density = 1f, holeEdgePadding = 0f },
                };
                td4.SetDetailLayer(0, 0, 0, map4);
                td4.SetHoles(127, 127, new bool[1, 1]);
                Row("cov.4x4.hm129.pad0.hole127", Fmt(td4.GetClampedDetailPatches(0.1280394f)));
                td4.detailPrototypes = new[]
                {
                    new DetailPrototype { prototypeTexture = m_Tex, renderMode = DetailRenderMode.Grass, useDensityScaling = true, minWidth = 1f, maxWidth = 1f, density = 1f, holeEdgePadding = -1f },
                };
                Row("cov.4x4.hm129.padNeg.hole127", Fmt(td4.GetClampedDetailPatches(0.1280394f)));
                td4.detailPrototypes = new[]
                {
                    new DetailPrototype { prototypeTexture = m_Tex, renderMode = DetailRenderMode.Grass, useDensityScaling = true, minWidth = 1f, maxWidth = 1f, density = 1f, holeEdgePadding = 0.0001f },
                };
                Row("cov.4x4.hm129.pad1e4.hole127", Fmt(td4.GetClampedDetailPatches(0.1280394f)));
                td4.detailPrototypes = new[]
                {
                    new DetailPrototype { prototypeTexture = m_Tex, renderMode = DetailRenderMode.Grass, useDensityScaling = true, minWidth = 1f, maxWidth = 1f, density = 1f, holeEdgePadding = 0.01f },
                };
                Row("cov.4x4.hm129.pad0.01.hole127", Fmt(td4.GetClampedDetailPatches(0.1280394f)));
                td4.SetHoles(127, 127, new bool[,] { { true } });
                td4.SetHoles(32, 0, new bool[1, 1]);
                td4.detailPrototypes = new[]
                {
                    new DetailPrototype { prototypeTexture = m_Tex, renderMode = DetailRenderMode.Grass, useDensityScaling = true, minWidth = 1f, maxWidth = 1f, density = 1f, holeEdgePadding = 0f },
                };
                Row("cov.4x4.hm129.pad0.hole32", Fmt(td4.GetClampedDetailPatches(0.1280394f)));
                td4.SetHoles(32, 0, new bool[,] { { true } });
                td4.SetHoles(31, 0, new bool[1, 1]);
                Row("cov.4x4.hm129.pad0.hole31", Fmt(td4.GetClampedDetailPatches(0.1280394f)));
                DestroyImmediate(td4);
            }
        }

        // 6. Holes + holeEdgePadding (grass tight boundary, cylinder mesh XZ radius vs AABB diagonal, positionJitter, legacy distribution)
        {
            var td = new TerrainData { heightmapResolution = 33, size = new Vector3(100, 10, 100) };
            td.SetDetailResolution(64, 64);
            td.SetDetailScatterMode(DetailScatterMode.InstanceCountMode);
            td.detailPrototypes = new[] { new DetailPrototype { prototypeTexture = m_Tex, renderMode = DetailRenderMode.Grass, holeEdgePadding = 0f, minWidth = 1f, maxWidth = 1f } };
            FillPatch(td, 0, 0, 0, 64, 16400);
            Row("holes.none", Fmt(td.GetClampedDetailPatches(1f)));
            td.SetHoles(0, 0, new bool[16, 32]);
            Row("holes.half", Fmt(td.GetClampedDetailPatches(1f)));
            DestroyImmediate(td);
        }
        {
            // Occupied rows ly=0..16 (y in [0, 26.5625] of 100), hole strip at y in [28.125, 31.25] (hole row 9):
            // grass radius = 0.5, so pad=5.6 (2.80 units) keeps 16385 -> clamped while pad=5.9 (2.95 units) culls below 16385 -> not clamped.
            var td = new TerrainData { heightmapResolution = 33, size = new Vector3(100, 10, 100) };
            td.SetDetailResolution(64, 64);
            td.SetDetailScatterMode(DetailScatterMode.InstanceCountMode);
            td.detailPrototypes = new[] { new DetailPrototype { prototypeTexture = m_Tex, renderMode = DetailRenderMode.Grass, holeEdgePadding = 0f, minWidth = 1f, maxWidth = 1f } };
            FillPatch(td, 0, 0, 0, 64, 16386);
            td.SetHoles(0, 9, new bool[1, 32]);
            Row("holes.pad0", Fmt(td.GetClampedDetailPatches(1f)));
            td.detailPrototypes = new[] { new DetailPrototype { prototypeTexture = m_Tex, renderMode = DetailRenderMode.Grass, holeEdgePadding = 3.0f, minWidth = 1f, maxWidth = 1f } };
            Row("holes.pad3.0", Fmt(td.GetClampedDetailPatches(1f)));
            td.detailPrototypes = new[] { new DetailPrototype { prototypeTexture = m_Tex, renderMode = DetailRenderMode.Grass, holeEdgePadding = 3.5f, minWidth = 1f, maxWidth = 1f } };
            Row("holes.pad3.5", Fmt(td.GetClampedDetailPatches(1f)));
            td.detailPrototypes = new[] { new DetailPrototype { prototypeTexture = m_Tex, renderMode = DetailRenderMode.Grass, holeEdgePadding = 4.5f, minWidth = 1f, maxWidth = 1f } };
            Row("holes.pad4.5", Fmt(td.GetClampedDetailPatches(1f)));
            td.detailPrototypes = new[] { new DetailPrototype { prototypeTexture = m_Tex, renderMode = DetailRenderMode.Grass, holeEdgePadding = 5.6f, minWidth = 1f, maxWidth = 1f } };
            Row("holes.pad5.6", Fmt(td.GetClampedDetailPatches(1f)));
            td.detailPrototypes = new[] { new DetailPrototype { prototypeTexture = m_Tex, renderMode = DetailRenderMode.Grass, holeEdgePadding = 5.9f, minWidth = 1f, maxWidth = 1f } };
            Row("holes.pad5.9", Fmt(td.GetClampedDetailPatches(1f)));
            td.detailPrototypes = new[] { new DetailPrototype { prototypeTexture = m_Tex, renderMode = DetailRenderMode.Grass, holeEdgePadding = 10f, minWidth = 1f, maxWidth = 1f } };
            Row("holes.pad10", Fmt(td.GetClampedDetailPatches(1f)));
            DestroyImmediate(td);
        }
        {
            // Non-instanced unit-radius cylinder mesh (vertex XZ radius = 1.0, AABB diagonal = sqrt(2) = 1.4142):
            // distinguishes exact vertex XZ radius, R2 sequence indexing, positionJitter, legacy distribution,
            // and minWidth != maxWidth PerlinNoise width scaling at the hole boundary.
            var cyl = new Mesh { name = "Cyl1000" };
            var v = new Vector3[1000];
            var uv = new Vector2[1000];
            for (int i = 0; i < 1000; i++)
            {
                float a = (i % 16) * (Mathf.PI * 2f / 16f);
                v[i] = new Vector3(Mathf.Cos(a), i % 2, Mathf.Sin(a));
                uv[i] = Vector2.zero;
            }
            cyl.vertices = v;
            cyl.uv = uv;
            cyl.triangles = new[] { 0, 1, 2 };
            cyl.RecalculateBounds();
            var pcyl = MakePrefab("PCyl1000", cyl, m_Mat);

            var td = new TerrainData { heightmapResolution = 129, size = new Vector3(100, 10, 100) };
            td.SetDetailResolution(64, 64);
            td.SetDetailScatterMode(DetailScatterMode.InstanceCountMode);
            td.SetHoles(0, 4, new bool[1, 128]);
            var map = new int[64, 64];
            map[0, 10] = 16; map[0, 11] = 16; map[0, 12] = 16; map[0, 13] = 16; map[0, 14] = 2;
            td.detailPrototypes = new[] { new DetailPrototype { prototype = pcyl, usePrototypeMesh = true, renderMode = DetailRenderMode.VertexLit, useInstancing = false, minWidth = 1f, maxWidth = 1f, holeEdgePadding = 1.6f } };
            td.SetDetailLayer(0, 0, 0, map);
            Row("holes.cyl.pad1.6", Fmt(td.GetClampedDetailPatches(1f)));
            td.detailPrototypes = new[] { new DetailPrototype { prototype = pcyl, usePrototypeMesh = true, renderMode = DetailRenderMode.VertexLit, useInstancing = false, minWidth = 1f, maxWidth = 1f, holeEdgePadding = 1.72f } };
            Row("holes.cyl.pad1.72", Fmt(td.GetClampedDetailPatches(1f)));
            td.detailPrototypes = new[] { new DetailPrototype { prototype = pcyl, usePrototypeMesh = true, renderMode = DetailRenderMode.VertexLit, useInstancing = false, minWidth = 1f, maxWidth = 1f, holeEdgePadding = 1.8f } };
            Row("holes.cyl.pad1.8", Fmt(td.GetClampedDetailPatches(1f)));

            // positionJitter = 0.5f and 1.0f bracketing the hole-edge clamp flip
            td.detailPrototypes = new[] { new DetailPrototype { prototype = pcyl, usePrototypeMesh = true, renderMode = DetailRenderMode.VertexLit, useInstancing = false, minWidth = 1f, maxWidth = 1f, holeEdgePadding = 1.55f, positionJitter = 0.5f } };
            Row("holes.cyl.jitter05.pad1.55", Fmt(td.GetClampedDetailPatches(1f)));
            td.detailPrototypes = new[] { new DetailPrototype { prototype = pcyl, usePrototypeMesh = true, renderMode = DetailRenderMode.VertexLit, useInstancing = false, minWidth = 1f, maxWidth = 1f, holeEdgePadding = 1.70f, positionJitter = 0.5f } };
            Row("holes.cyl.jitter05.pad1.70", Fmt(td.GetClampedDetailPatches(1f)));

            td.detailPrototypes = new[] { new DetailPrototype { prototype = pcyl, usePrototypeMesh = true, renderMode = DetailRenderMode.VertexLit, useInstancing = false, minWidth = 1f, maxWidth = 1f, holeEdgePadding = 1.55f, positionJitter = 1f } };
            Row("holes.cyl.jitter1.pad1.55", Fmt(td.GetClampedDetailPatches(1f)));
            td.detailPrototypes = new[] { new DetailPrototype { prototype = pcyl, usePrototypeMesh = true, renderMode = DetailRenderMode.VertexLit, useInstancing = false, minWidth = 1f, maxWidth = 1f, holeEdgePadding = 1.58f, positionJitter = 1f } };
            Row("holes.cyl.jitter1.pad1.58", Fmt(td.GetClampedDetailPatches(1f)));
            td.detailPrototypes = new[] { new DetailPrototype { prototype = pcyl, usePrototypeMesh = true, renderMode = DetailRenderMode.VertexLit, useInstancing = false, minWidth = 1f, maxWidth = 1f, holeEdgePadding = 1.65f, positionJitter = 1f } };
            Row("holes.cyl.jitter1.pad1.65", Fmt(td.GetClampedDetailPatches(1f)));
            td.detailPrototypes = new[] { new DetailPrototype { prototype = pcyl, usePrototypeMesh = true, renderMode = DetailRenderMode.VertexLit, useInstancing = false, minWidth = 1f, maxWidth = 1f, holeEdgePadding = 1.72f, positionJitter = 1f } };
            Row("holes.cyl.jitter1.pad1.72", Fmt(td.GetClampedDetailPatches(1f)));

            // QualitySettings.useLegacyDetailDistribution = true bracketing the hole-edge clamp flip
            bool prevLegacyCyl = QualitySettings.useLegacyDetailDistribution;
            try
            {
                QualitySettings.useLegacyDetailDistribution = true;
                td.detailPrototypes = new[] { new DetailPrototype { prototype = pcyl, usePrototypeMesh = true, renderMode = DetailRenderMode.VertexLit, useInstancing = false, minWidth = 1f, maxWidth = 1f, holeEdgePadding = 1.55f } };
                Row("holes.cyl.legacy.pad1.55", Fmt(td.GetClampedDetailPatches(1f)));
                td.detailPrototypes = new[] { new DetailPrototype { prototype = pcyl, usePrototypeMesh = true, renderMode = DetailRenderMode.VertexLit, useInstancing = false, minWidth = 1f, maxWidth = 1f, holeEdgePadding = 1.60f } };
                Row("holes.cyl.legacy.pad1.60", Fmt(td.GetClampedDetailPatches(1f)));
                td.detailPrototypes = new[] { new DetailPrototype { prototype = pcyl, usePrototypeMesh = true, renderMode = DetailRenderMode.VertexLit, useInstancing = false, minWidth = 1f, maxWidth = 1f, holeEdgePadding = 1.72f } };
                Row("holes.cyl.legacy.pad1.72", Fmt(td.GetClampedDetailPatches(1f)));
            }
            finally
            {
                QualitySettings.useLegacyDetailDistribution = prevLegacyCyl;
            }

            // minWidth != maxWidth PerlinNoise width scaling (noiseSpread=0 vs non-zero noiseSpread=0.1)
            td.detailPrototypes = new[] { new DetailPrototype { prototype = pcyl, usePrototypeMesh = true, renderMode = DetailRenderMode.VertexLit, useInstancing = false, minWidth = 1f, maxWidth = 2f, noiseSpread = 0f, holeEdgePadding = 1.0f } };
            Row("holes.cyl.width1to2.pad1.0", Fmt(td.GetClampedDetailPatches(1f)));
            td.detailPrototypes = new[] { new DetailPrototype { prototype = pcyl, usePrototypeMesh = true, renderMode = DetailRenderMode.VertexLit, useInstancing = false, minWidth = 1f, maxWidth = 2f, noiseSpread = 0f, holeEdgePadding = 1.3f } };
            Row("holes.cyl.width1to2.pad1.3", Fmt(td.GetClampedDetailPatches(1f)));
            td.detailPrototypes = new[] { new DetailPrototype { prototype = pcyl, usePrototypeMesh = true, renderMode = DetailRenderMode.VertexLit, useInstancing = false, minWidth = 1f, maxWidth = 2f, noiseSpread = 0.1f, holeEdgePadding = 0.95f } };
            Row("holes.cyl.width1to2.ns0.1.pad0.95", Fmt(td.GetClampedDetailPatches(1f)));
            td.detailPrototypes = new[] { new DetailPrototype { prototype = pcyl, usePrototypeMesh = true, renderMode = DetailRenderMode.VertexLit, useInstancing = false, minWidth = 1f, maxWidth = 2f, noiseSpread = 0.1f, holeEdgePadding = 1.05f } };
            Row("holes.cyl.width1to2.ns0.1.pad1.05", Fmt(td.GetClampedDetailPatches(1f)));
            td.detailPrototypes = new[] { new DetailPrototype { prototype = pcyl, usePrototypeMesh = true, renderMode = DetailRenderMode.VertexLit, useInstancing = false, minWidth = 1f, maxWidth = 2f, noiseSpread = 0.1f, holeEdgePadding = 1.15f } };
            Row("holes.cyl.width1to2.ns0.1.pad1.15", Fmt(td.GetClampedDetailPatches(1f)));

            // Inverted widths (minWidth=4, maxWidth=1, noiseSpread=0) in 1x1 patch
            td.detailPrototypes = new[] { new DetailPrototype { prototype = pcyl, usePrototypeMesh = true, renderMode = DetailRenderMode.VertexLit, useInstancing = false, minWidth = 4f, maxWidth = 1f, noiseSpread = 0f, holeEdgePadding = 1.0f } };
            Row("holes.cyl.width4to1.pad1.0", Fmt(td.GetClampedDetailPatches(1f)));

            // Single diagonal hole cell (17, 4) distinguishing axis-aligned box (max=1.942) vs Euclidean circle/cross (hypot=2.581)
            var tdDiag = new TerrainData { heightmapResolution = 129, size = new Vector3(100, 10, 100) };
            tdDiag.SetDetailResolution(64, 64);
            tdDiag.SetDetailScatterMode(DetailScatterMode.InstanceCountMode);
            tdDiag.SetHoles(17, 4, new bool[1, 1]);
            tdDiag.detailPrototypes = new[] { new DetailPrototype { prototype = pcyl, usePrototypeMesh = true, renderMode = DetailRenderMode.VertexLit, useInstancing = false, minWidth = 1f, maxWidth = 1f, holeEdgePadding = 1.9f } };
            tdDiag.SetDetailLayer(0, 0, 0, map);
            Row("holes.cyl.diag.pad1.9", Fmt(tdDiag.GetClampedDetailPatches(1f)));
            tdDiag.detailPrototypes = new[] { new DetailPrototype { prototype = pcyl, usePrototypeMesh = true, renderMode = DetailRenderMode.VertexLit, useInstancing = false, minWidth = 1f, maxWidth = 1f, holeEdgePadding = 2.2f } };
            Row("holes.cyl.diag.pad2.2", Fmt(tdDiag.GetClampedDetailPatches(1f)));
            tdDiag.detailPrototypes = new[] { new DetailPrototype { prototype = pcyl, usePrototypeMesh = true, renderMode = DetailRenderMode.VertexLit, useInstancing = false, minWidth = 1f, maxWidth = 1f, holeEdgePadding = 2.6f } };
            Row("holes.cyl.diag.pad2.6", Fmt(tdDiag.GetClampedDetailPatches(1f)));
            DestroyImmediate(tdDiag);

            // holeEdgePadding = 0f exact cell-boundary controls (no epsilon bleed into adjacent cells):
            // 1) hm1025 (holesRes=1024): bracket holeEdgePadding=0f minimum UV radius around 1e-6f:
            //    - cell (lx=50, ly=8, c=15): uvz*1024 = 135.0000 (exact edge, dist=0) -> both (809,134) and (809,135) cull
            //    - cell (lx=22, ly=8, c=15): uvx*1024 = 359.000977 (dist=9.54e-7 UV < 1e-6) -> (358,135) vs (359,135)
            //    - cell (lx=8,  ly=4, c=15): uvz*1024 = 74.001709  (dist=1.67e-6 UV > 1e-6) -> (137,73) vs (137,74)
            {
                var tdB1 = new TerrainData { heightmapResolution = 1025, size = new Vector3(100, 10, 100) };
                tdB1.SetDetailResolution(64, 64);
                tdB1.SetDetailScatterMode(DetailScatterMode.InstanceCountMode);
                tdB1.detailPrototypes = new[] { new DetailPrototype { prototype = pcyl, usePrototypeMesh = true, renderMode = DetailRenderMode.VertexLit, useInstancing = false, minWidth = 1f, maxWidth = 1f, holeEdgePadding = 0f, positionJitter = 0f } };
                var mB1 = new int[64, 64];
                mB1[0, 0] = 16; mB1[0, 1] = 16; mB1[0, 2] = 16; mB1[0, 3] = 2; mB1[8, 50] = 16;
                tdB1.SetDetailLayer(0, 0, 0, mB1);
                foreach (var pt in new[] { (809, 134), (809, 135), (803, 142), (804, 142) })
                {
                    tdB1.SetHoles(pt.Item1, pt.Item2, new bool[1, 1]);
                    Row("holes.pad0.hm1025.c_" + pt.Item1 + "_" + pt.Item2, Fmt(tdB1.GetClampedDetailPatches(1f)));
                    tdB1.SetHoles(pt.Item1, pt.Item2, new bool[,] { { true } });
                }
                mB1[8, 50] = 0; mB1[8, 22] = 16;
                tdB1.SetDetailLayer(0, 0, 0, mB1);
                foreach (var pt in new[] { (358, 135), (359, 135) })
                {
                    tdB1.SetHoles(pt.Item1, pt.Item2, new bool[1, 1]);
                    Row("holes.pad0.hm1025.lt1e6_" + pt.Item1 + "_" + pt.Item2, Fmt(tdB1.GetClampedDetailPatches(1f)));
                    tdB1.SetHoles(pt.Item1, pt.Item2, new bool[,] { { true } });
                }
                mB1[8, 22] = 0; mB1[4, 8] = 16;
                tdB1.SetDetailLayer(0, 0, 0, mB1);
                foreach (var pt in new[] { (137, 73), (137, 74) })
                {
                    tdB1.SetHoles(pt.Item1, pt.Item2, new bool[1, 1]);
                    Row("holes.pad0.hm1025.gt1e6_" + pt.Item1 + "_" + pt.Item2, Fmt(tdB1.GetClampedDetailPatches(1f)));
                    tdB1.SetHoles(pt.Item1, pt.Item2, new bool[,] { { true } });
                }
                DestroyImmediate(tdB1);
            }
            // 2) hm129 (holesRes=128): cell (lx=16, ly=50, c=11) at uvx*128 = 33.999512 (dist=3.81e-6 UV > 1e-6)
            {
                var tdB2 = new TerrainData { heightmapResolution = 129, size = new Vector3(100, 10, 100) };
                tdB2.SetDetailResolution(64, 64);
                tdB2.SetDetailScatterMode(DetailScatterMode.InstanceCountMode);
                tdB2.detailPrototypes = new[] { new DetailPrototype { prototype = pcyl, usePrototypeMesh = true, renderMode = DetailRenderMode.VertexLit, useInstancing = false, minWidth = 1f, maxWidth = 1f, holeEdgePadding = 0f, positionJitter = 0f } };
                var mB2 = new int[64, 64];
                mB2[0, 0] = 16; mB2[0, 1] = 16; mB2[0, 2] = 16; mB2[0, 3] = 2; mB2[50, 16] = 16;
                tdB2.SetDetailLayer(0, 0, 0, mB2);
                foreach (var pt in new[] { (31, 101), (32, 101), (34, 101) })
                {
                    tdB2.SetHoles(pt.Item1, pt.Item2, new bool[1, 1]);
                    Row("holes.pad0.hm129.c_" + pt.Item1 + "_" + pt.Item2, Fmt(tdB2.GetClampedDetailPatches(1f)));
                    tdB2.SetHoles(pt.Item1, pt.Item2, new bool[,] { { true } });
                }
                DestroyImmediate(tdB2);
            }

            // 2-layer patch with holes (Layer 0 far at ly=32, Layer 1 near hole at ly=0,lx=10 -> r2LayerOffset = 1)
            td.SetDetailResolution(64, 64);
            td.detailPrototypes = new[]
            {
                new DetailPrototype { prototype = pcyl, usePrototypeMesh = true, renderMode = DetailRenderMode.VertexLit, useInstancing = false, minWidth = 1f, maxWidth = 1f, holeEdgePadding = 1.65f },
                new DetailPrototype { prototype = pcyl, usePrototypeMesh = true, renderMode = DetailRenderMode.VertexLit, useInstancing = false, minWidth = 1f, maxWidth = 1f, holeEdgePadding = 1.65f },
            };
            var mL0 = new int[64, 64];
            mL0[32, 10] = 16; mL0[32, 11] = 16; mL0[32, 12] = 16; mL0[32, 13] = 16;
            var mL1 = new int[64, 64];
            mL1[0, 10] = 2;
            td.SetDetailLayer(0, 0, 0, mL0);
            td.SetDetailLayer(0, 0, 1, mL1);
            Row("holes.cyl.2layer.pad1.65", Fmt(td.GetClampedDetailPatches(1f)));
            td.detailPrototypes = new[]
            {
                new DetailPrototype { prototype = pcyl, usePrototypeMesh = true, renderMode = DetailRenderMode.VertexLit, useInstancing = false, minWidth = 1f, maxWidth = 1f, holeEdgePadding = 1.80f },
                new DetailPrototype { prototype = pcyl, usePrototypeMesh = true, renderMode = DetailRenderMode.VertexLit, useInstancing = false, minWidth = 1f, maxWidth = 1f, holeEdgePadding = 1.80f },
            };
            Row("holes.cyl.2layer.pad1.80", Fmt(td.GetClampedDetailPatches(1f)));
            td.detailPrototypes = new[]
            {
                new DetailPrototype { prototype = pcyl, usePrototypeMesh = true, renderMode = DetailRenderMode.VertexLit, useInstancing = false, minWidth = 1f, maxWidth = 1f, holeEdgePadding = 1.95f },
                new DetailPrototype { prototype = pcyl, usePrototypeMesh = true, renderMode = DetailRenderMode.VertexLit, useInstancing = false, minWidth = 1f, maxWidth = 1f, holeEdgePadding = 1.95f },
            };
            Row("holes.cyl.2layer.pad1.95", Fmt(td.GetClampedDetailPatches(1f)));

            // 2x2 patches inverted widths (minWidth=4, maxWidth=1) with adjacent-patch hole at y=66
            var td2 = new TerrainData { heightmapResolution = 129, size = new Vector3(100, 10, 100) };
            td2.SetDetailResolution(128, 64);
            td2.SetDetailScatterMode(DetailScatterMode.InstanceCountMode);
            td2.SetHoles(0, 66, new bool[1, 128]);
            td2.detailPrototypes = new[] { new DetailPrototype { prototype = pcyl, usePrototypeMesh = true, renderMode = DetailRenderMode.VertexLit, useInstancing = false, minWidth = 4f, maxWidth = 1f, noiseSpread = 0f, holeEdgePadding = 1.0f } };
            var m2 = new int[128, 128];
            m2[63, 10] = 16; m2[63, 11] = 16; m2[63, 12] = 16; m2[63, 13] = 16; m2[63, 14] = 2;
            td2.SetDetailLayer(0, 0, 0, m2);
            Row("holes.cyl.2x2.width4to1.adjHole", Fmt(td2.GetClampedDetailPatches(1f)));
            DestroyImmediate(td2);

            // 2x2 PerlinNoise < 0 overshoot control (minWidth=10, maxWidth=1, noiseSpread=2.1 at lx=0, ly=63 -> width ~10.94 > 10.0)
            // Hole at z=62.5 (12.5 past z=50): pad=1.20 gives 10*1.20=12.0 < 12.5 while actual radius 10.94*1.20=13.13 > 12.77.
            foreach (int hmRes in new[] { 33, 129 })
            {
                int holesRes = hmRes - 1;
                int holeRow = (holesRes * 5) / 8; // z = 62.5
                var tdOver = new TerrainData { heightmapResolution = hmRes, size = new Vector3(100, 10, 100) };
                tdOver.SetDetailResolution(128, 64);
                tdOver.SetDetailScatterMode(DetailScatterMode.InstanceCountMode);
                tdOver.SetHoles(0, holeRow, new bool[1, holesRes]);
                var mOver = new int[128, 128];
                mOver[0, 10] = 16; mOver[0, 11] = 16; mOver[0, 12] = 16; mOver[0, 13] = 2; mOver[63, 0] = 16;
                string tag = "hm" + hmRes;
                tdOver.detailPrototypes = new[] { new DetailPrototype { prototype = pcyl, usePrototypeMesh = true, renderMode = DetailRenderMode.VertexLit, useInstancing = false, minWidth = 10f, maxWidth = 1f, noiseSpread = 2.1f, holeEdgePadding = 1.10f } };
                tdOver.SetDetailLayer(0, 0, 0, mOver);
                Row("holes.cyl.2x2.perlinOver." + tag + ".pad1.10", Fmt(tdOver.GetClampedDetailPatches(1f)));
                tdOver.detailPrototypes = new[] { new DetailPrototype { prototype = pcyl, usePrototypeMesh = true, renderMode = DetailRenderMode.VertexLit, useInstancing = false, minWidth = 10f, maxWidth = 1f, noiseSpread = 2.1f, holeEdgePadding = 1.20f } };
                Row("holes.cyl.2x2.perlinOver." + tag + ".pad1.20", Fmt(tdOver.GetClampedDetailPatches(1f)));
                tdOver.detailPrototypes = new[] { new DetailPrototype { prototype = pcyl, usePrototypeMesh = true, renderMode = DetailRenderMode.VertexLit, useInstancing = false, minWidth = 10f, maxWidth = 1f, noiseSpread = 2.1f, holeEdgePadding = 1.30f } };
                Row("holes.cyl.2x2.perlinOver." + tag + ".pad1.30", Fmt(tdOver.GetClampedDetailPatches(1f)));
                DestroyImmediate(tdOver);
            }

            DestroyImmediate(pcyl);
            DestroyImmediate(cyl);
            DestroyImmediate(td);
        }
        {
            // GrassBillboard (2 RNG floats per instance vs 3 for Grass/VertexLit) at hole boundary
            // plus testHoles with negative density on multi-layer InstanceCountMode
            bool prevLegBb = QualitySettings.useLegacyDetailDistribution;
            try
            {
                var td = new TerrainData { heightmapResolution = 33, size = new Vector3(100, 10, 100) };
                td.SetDetailResolution(64, 64);
                td.SetDetailScatterMode(DetailScatterMode.InstanceCountMode);
                td.SetHoles(0, 9, new bool[1, 32]);
                td.detailPrototypes = new[] { new DetailPrototype { prototypeTexture = m_Tex, renderMode = DetailRenderMode.GrassBillboard, holeEdgePadding = 6.10f, minWidth = 1f, maxWidth = 1f, positionJitter = 1f } };
                FillPatch(td, 0, 0, 0, 64, 16386);
                Row("holes.bb.jitter1.pad6.10", Fmt(td.GetClampedDetailPatches(1f)));
                td.detailPrototypes = new[] { new DetailPrototype { prototypeTexture = m_Tex, renderMode = DetailRenderMode.GrassBillboard, holeEdgePadding = 6.25f, minWidth = 1f, maxWidth = 1f, positionJitter = 1f } };
                Row("holes.bb.jitter1.pad6.25", Fmt(td.GetClampedDetailPatches(1f)));

                QualitySettings.useLegacyDetailDistribution = true;
                td.detailPrototypes = new[] { new DetailPrototype { prototypeTexture = m_Tex, renderMode = DetailRenderMode.GrassBillboard, holeEdgePadding = 5.95f, minWidth = 1f, maxWidth = 1f } };
                Row("holes.bb.legacy.pad5.95", Fmt(td.GetClampedDetailPatches(1f)));
                td.detailPrototypes = new[] { new DetailPrototype { prototypeTexture = m_Tex, renderMode = DetailRenderMode.GrassBillboard, holeEdgePadding = 6.10f, minWidth = 1f, maxWidth = 1f } };
                Row("holes.bb.legacy.pad6.10", Fmt(td.GetClampedDetailPatches(1f)));
                QualitySettings.useLegacyDetailDistribution = prevLegBb;

                // testHoles == true with negative density on layer 0 (scaled) + layer 1 (unscaled, 16385)
                td.SetDetailResolution(64, 64);
                td.detailPrototypes = new[]
                {
                    new DetailPrototype { prototypeTexture = m_Tex, renderMode = DetailRenderMode.Grass, useDensityScaling = true, holeEdgePadding = 0f, minWidth = 1f, maxWidth = 1f },
                    new DetailPrototype { prototypeTexture = m_Tex, renderMode = DetailRenderMode.Grass, useDensityScaling = false, holeEdgePadding = 0f, minWidth = 1f, maxWidth = 1f },
                };
                td.SetHoles(0, 31, new bool[1, 32]);
                FillPatch(td, 0, 0, 0, 64, 16384);
                FillPatch(td, 1, 0, 0, 64, 16385);
                Row("holes.neg.L0scaled_L1unscaled", Fmt(td.GetClampedDetailPatches(-1f)));
                DestroyImmediate(td);
            }
            finally
            {
                QualitySettings.useLegacyDetailDistribution = prevLegBb;
            }
        }
        {
            // positionJitter != 0 and QualitySettings.useLegacyDetailDistribution with holes
            bool prevLeg = QualitySettings.useLegacyDetailDistribution;
            var solidHalf = new bool[16, 32];
            for (int y = 0; y < 16; y++)
                for (int x = 0; x < 32; x++)
                    solidHalf[y, x] = true;
            try
            {
                var td = new TerrainData { heightmapResolution = 33, size = new Vector3(100, 10, 100) };
                td.SetDetailResolution(64, 64);
                td.SetDetailScatterMode(DetailScatterMode.InstanceCountMode);
                td.detailPrototypes = new[] { new DetailPrototype { prototypeTexture = m_Tex, renderMode = DetailRenderMode.Grass, holeEdgePadding = 0f, minWidth = 1f, maxWidth = 1f, positionJitter = 1f } };
                FillPatch(td, 0, 0, 0, 64, 16400);
                td.SetHoles(0, 0, new bool[16, 32]);
                Row("holes.jitter1.half", Fmt(td.GetClampedDetailPatches(1f)));
                td.SetHoles(0, 0, solidHalf);
                td.SetHoles(0, 31, new bool[1, 32]);
                Row("holes.jitter1.far", Fmt(td.GetClampedDetailPatches(1f)));

                QualitySettings.useLegacyDetailDistribution = true;
                td.SetHoles(0, 0, new bool[16, 32]);
                Row("holes.legacy.half", Fmt(td.GetClampedDetailPatches(1f)));
                td.SetHoles(0, 0, solidHalf);
                td.SetHoles(0, 31, new bool[1, 32]);
                Row("holes.legacy.far", Fmt(td.GetClampedDetailPatches(1f)));
                DestroyImmediate(td);
            }
            finally
            {
                QualitySettings.useLegacyDetailDistribution = prevLeg;
            }
        }

        // 7. AnnotationWindow.ShowTerrainDebugWarnings
        {
            bool orig = GetShowWarnings();
            Row("aw.default", orig);
            SetShowWarnings(false);
            Row("aw.afterFalse", GetShowWarnings());
            Row("aw.prefFalse", EditorPrefs.GetBool("Terrain.ShowDebugWarnings", true));
            SetShowWarnings(true);
            Row("aw.afterTrue", GetShowWarnings());
            Row("aw.prefTrue", EditorPrefs.GetBool("Terrain.ShowDebugWarnings", false));
            SetShowWarnings(orig);
        }
    }

    void PrepareGuiScene()
    {
        m_SceneView = ScriptableObject.CreateInstance<SceneView>();
        m_SceneView.position = new Rect(0, 0, 800, 600);
        m_SceneView.drawGizmos = true;
        var camVe = s_CamVeProp?.GetValue(m_SceneView) as VisualElement;
        if (camVe != null)
        {
            camVe.style.position = Position.Absolute;
            camVe.style.left = 0f;
            camVe.style.top = 0f;
            camVe.style.width = 800f;
            camVe.style.height = 600f;
            m_Doc.rootVisualElement.Add(camVe);
        }

        m_CamGo = new GameObject("ProbeCam");
        m_Cam = m_CamGo.AddComponent<Camera>();
        m_Cam.enabled = false;
        m_Cam.targetTexture = m_CamRt;
        m_Cam.fieldOfView = 60f;
        m_Cam.nearClipPlane = 0.3f;
        m_Cam.farClipPlane = 1000f;
        m_Cam.transform.position = new Vector3(50f, 80f, -40f);
        m_Cam.transform.LookAt(new Vector3(50f, 0f, 50f));

        m_TerrainData = new TerrainData { heightmapResolution = 33, size = new Vector3(100, 10, 100) };
        var heights = new float[33, 33];
        for (int y = 0; y < 33; y++)
            for (int x = 0; x < 33; x++)
                heights[y, x] = (x >= 16 && y >= 16) ? 0.5f : 0.1f;
        m_TerrainData.SetHeights(0, 0, heights);
        m_TerrainData.SetDetailResolution(128, 64);
        m_TerrainData.SetDetailScatterMode(DetailScatterMode.InstanceCountMode);
        m_TerrainData.detailPrototypes = new[]
        {
            new DetailPrototype { prototypeTexture = m_Tex, renderMode = DetailRenderMode.Grass, usePrototypeMesh = false, maxHeight = 2f, useDensityScaling = true },
            new DetailPrototype { prototype = m_TallPrefab, usePrototypeMesh = true, renderMode = DetailRenderMode.VertexLit, useInstancing = false, maxHeight = 2f, useDensityScaling = true },
            new DetailPrototype { prototype = m_TallPrefab, usePrototypeMesh = false, prototypeTexture = m_Tex, renderMode = DetailRenderMode.GrassBillboard, maxHeight = 10f, useDensityScaling = true },
        };
        FillPatch(m_TerrainData, 0, 0, 0, 64, 16385);
        FillPatch(m_TerrainData, 0, 1, 1, 64, 16385);

        m_TerrainGo = new GameObject("ProbeTerrain");
        m_TerrainGo.transform.position = new Vector3(10f, 0f, 5f);
        m_Terrain = m_TerrainGo.AddComponent<Terrain>();
        m_Terrain.terrainData = m_TerrainData;
        m_Terrain.detailObjectDensity = 1f;
        m_Terrain.drawTreesAndFoliage = false;
    }

    void RunInsideGui()
    {
        if (m_Done || !m_GuiReady || m_GuiRan) return;
        var ev = Event.current;
        if (ev == null || ev.type != EventType.MouseDown) return;
        m_GuiRan = true;

        var prevLast = s_LastSvField?.GetValue(null);
        var prevCurr = s_CurrSvField?.GetValue(null);
        var prevWarn = GetShowWarnings();
        var prevEvent = Event.current;
        int prevHot = GUIUtility.hotControl;

        try
        {
            Row("gui.viewport", string.Format(CultureInfo.InvariantCulture, "{0:F0}x{1:F0}", m_SceneView.cameraViewport.width, m_SceneView.cameraViewport.height));

            // Guard: ShowTerrainDebugWarnings == false
            PaintDetailsToolUtility.ResetDetailsUtilityData();
            SetShowWarnings(false);
            s_CurrSvField?.SetValue(null, null);
            int rWarnOff = PaintDetailsToolUtility.ClampedDetailPatchesGUI(m_Terrain, out var mmWarnOff, out var posWarnOff);
            Row("gui.guard.warnOff", string.Format(CultureInfo.InvariantCulture, "{0}|{1}|{2}", rWarnOff, FmtV2(mmWarnOff), posWarnOff == null ? "null" : posWarnOff.Count.ToString(CultureInfo.InvariantCulture)));

            // Guard: currentDrawingSceneView == null throws NullReferenceException
            SetShowWarnings(true);
            string nullSvEx = "none";
            try { PaintDetailsToolUtility.ClampedDetailPatchesGUI(m_Terrain, out _, out _); }
            catch (Exception ex) { nullSvEx = ex.GetType().Name; }
            Row("gui.guard.nullSv", nullSvEx);

            // Guard: drawGizmos == false
            s_LastSvField?.SetValue(null, m_SceneView);
            s_CurrSvField?.SetValue(null, m_SceneView);
            m_SceneView.drawGizmos = false;
            int rNoGizmo = PaintDetailsToolUtility.ClampedDetailPatchesGUI(m_Terrain, out var mmNoGizmo, out var posNoGizmo);
            Row("gui.guard.noGizmo", string.Format(CultureInfo.InvariantCulture, "{0}|{1}|{2}", rNoGizmo, FmtV2(mmNoGizmo), posNoGizmo == null ? "null" : posNoGizmo.Count.ToString(CultureInfo.InvariantCulture)));
            m_SceneView.drawGizmos = true;

            // Guard: null terrain / null terrainData / empty prototypes
            Row("gui.guard.nullTerrain", PaintDetailsToolUtility.ClampedDetailPatchesGUI(null, out _, out _));
            var emptyGo = new GameObject("EmptyT");
            var emptyT = emptyGo.AddComponent<Terrain>();
            Row("gui.guard.nullData", PaintDetailsToolUtility.ClampedDetailPatchesGUI(emptyT, out _, out _));
            var emptyTd = new TerrainData();
            emptyT.terrainData = emptyTd;
            Row("gui.guard.emptyProtos", PaintDetailsToolUtility.ClampedDetailPatchesGUI(emptyT, out _, out _));
            DestroyImmediate(emptyGo);
            DestroyImmediate(emptyTd);

            // Live projection + hit testing
            Handles.SetCamera(m_Cam);
            PaintDetailsToolUtility.ResetDetailsUtilityData();
            Event.current = new Event { type = EventType.Layout, mousePosition = new Vector2(0f, 0f) };
            int idxMiss = PaintDetailsToolUtility.ClampedDetailPatchesGUI(m_Terrain, out m_SavedMinMax, out m_SavedPositions);
            Row("gui.layout.idx", idxMiss);
            Row("gui.layout.minMax", FmtV2(m_SavedMinMax));
            Row("gui.layout.count", m_SavedPositions == null ? -1 : m_SavedPositions.Count);
            if (m_SavedPositions != null)
            {
                for (int i = 0; i < m_SavedPositions.Count; i++)
                    Row("gui.layout.pos" + i, FmtV4(m_SavedPositions[i]));
                if (m_SavedPositions.Count > 0)
                {
                    var front = m_SavedPositions[m_SavedPositions.Count - 1];
                    m_FrontIconPos = new Vector2(front.x, front.y);
                }
            }

            // MouseMove over front icon: returns patch index, does NOT consume event
            Event.current = new Event { type = EventType.MouseMove, mousePosition = m_FrontIconPos };
            int idxMove = PaintDetailsToolUtility.ClampedDetailPatchesGUI(m_Terrain, out _, out _);
            Row("gui.mouseMove.idx", idxMove);
            Row("gui.mouseMove.evType", Event.current.type.ToString());
            Row("gui.mouseMove.showText", GetShowTooManyText());

            // MouseDown over front icon: returns patch index, consumes event, does NOT toggle text
            Event.current = new Event { type = EventType.MouseDown, mousePosition = m_FrontIconPos };
            int idxDown = PaintDetailsToolUtility.ClampedDetailPatchesGUI(m_Terrain, out _, out _);
            Row("gui.mouseDown.idx", idxDown);
            Row("gui.mouseDown.evType", Event.current.type.ToString());
            Row("gui.mouseDown.showText", GetShowTooManyText());

            // MouseUp over front icon: returns patch index, consumes event, toggles text true
            Event.current = new Event { type = EventType.MouseUp, mousePosition = m_FrontIconPos };
            m_FrontPatchIndex = PaintDetailsToolUtility.ClampedDetailPatchesGUI(m_Terrain, out _, out _);
            Row("gui.mouseUp1.idx", m_FrontPatchIndex);
            Row("gui.mouseUp1.evType", Event.current.type.ToString());
            Row("gui.mouseUp1.showText", GetShowTooManyText());

            // hotControl != 0 skips hover hit test
            GUIUtility.hotControl = 42;
            Event.current = new Event { type = EventType.MouseMove, mousePosition = m_FrontIconPos };
            Row("gui.hotControl.idx", PaintDetailsToolUtility.ClampedDetailPatchesGUI(m_Terrain, out _, out _));
            GUIUtility.hotControl = 0;

            // Non-repaint DrawClampedDetailPatchGUI is a no-op (keeps showText true when idx >= 0)
            Event.current = new Event { type = EventType.Layout, mousePosition = m_FrontIconPos };
            PaintDetailsToolUtility.DrawClampedDetailPatchGUI(m_FrontPatchIndex, m_SavedPositions, m_SavedMinMax, m_Terrain, null);
            Row("gui.drawLayout.showText", GetShowTooManyText());

            // Repaint draw with tooltip visible
            Event.current = new Event { type = EventType.Repaint, mousePosition = m_FrontIconPos };
            PaintDetailsToolUtility.DrawClampedDetailPatchGUI(m_FrontPatchIndex, m_SavedPositions, m_SavedMinMax, m_Terrain, null);
            Row("gui.drawRepaint.ok", true);
            Row("gui.drawRepaint.showText", GetShowTooManyText());

            // Repaint draw with hotControl != 0 and hitValidTerrain == true
            GUIUtility.hotControl = 99;
            var fakeCtx = new FakeEditContext
            {
                sceneView = m_SceneView,
                hitValidTerrain = true,
                raycastHit = new RaycastHit(),
                controlId = 99,
            };
            Event.current = new Event { type = EventType.Repaint, mousePosition = m_FrontIconPos };
            PaintDetailsToolUtility.DrawClampedDetailPatchGUI(-1, m_SavedPositions, m_SavedMinMax, m_Terrain, fakeCtx);
            Row("gui.drawRepaintHot.ok", true);
            Row("gui.drawRepaintHot.showText", GetShowTooManyText());
            GUIUtility.hotControl = 0;

            // Second/third MouseUp toggles showText (false -> true -> false)
            Event.current = new Event { type = EventType.MouseUp, mousePosition = m_FrontIconPos };
            PaintDetailsToolUtility.ClampedDetailPatchesGUI(m_Terrain, out _, out _);
            Row("gui.mouseUp2.showText", GetShowTooManyText());
            Event.current = new Event { type = EventType.MouseUp, mousePosition = m_FrontIconPos };
            PaintDetailsToolUtility.ClampedDetailPatchesGUI(m_Terrain, out _, out _);
            Row("gui.mouseUp3.showText", GetShowTooManyText());

            // Cache invalidation via SetDetailLayer dirty count bump
            FillPatch(m_TerrainData, 0, 1, 1, 64, 0);
            Event.current = new Event { type = EventType.Layout, mousePosition = Vector2.zero };
            PaintDetailsToolUtility.ClampedDetailPatchesGUI(m_Terrain, out _, out var afterClear);
            Row("gui.cache.afterClear", afterClear == null ? -1 : afterClear.Count);

            // Cache invalidation via terrain.detailObjectDensity change
            m_Terrain.detailObjectDensity = 0f;
            PaintDetailsToolUtility.ClampedDetailPatchesGUI(m_Terrain, out _, out var afterZeroDensity);
            Row("gui.cache.afterZeroDensity", afterZeroDensity == null ? -1 : afterZeroDensity.Count);

            m_Terrain.detailObjectDensity = 1f;
            PaintDetailsToolUtility.ClampedDetailPatchesGUI(m_Terrain, out _, out var afterRestoreDensity);
            Row("gui.cache.afterRestoreDensity", afterRestoreDensity == null ? -1 : afterRestoreDensity.Count);

            PaintDetailsToolUtility.ResetDetailsUtilityData();
            Row("gui.reset.showText", GetShowTooManyText());
            Handles.SetCamera(null);
        }
        catch (Exception ex)
        {
            Row("gui.exception", ex.GetType().FullName + ":" + ex.Message);
        }
        finally
        {
            GUIUtility.hotControl = prevHot;
            Event.current = prevEvent;
            SetShowWarnings(prevWarn);
            s_LastSvField?.SetValue(null, prevLast);
            s_CurrSvField?.SetValue(null, prevCurr);
        }
    }

    void Finish()
    {
        if (m_Done) return;
        m_Done = true;
        s_Rows.Add("{\"k\":\"complete\",\"v\":true}");
        Directory.CreateDirectory(m_OutDir);
        File.WriteAllText(Path.Combine(m_OutDir, "values.jsonl"), string.Join("\n", s_Rows) + "\n");
        Cleanup();
        if (Application.isBatchMode) EditorApplication.Exit(0);
        else Application.Quit(0);
    }

    void Cleanup()
    {
        PaintDetailsToolUtility.ResetDetailsUtilityData();
        if (m_TerrainGo != null) DestroyImmediate(m_TerrainGo);
        if (m_TerrainData != null) DestroyImmediate(m_TerrainData);
        if (m_CamGo != null) DestroyImmediate(m_CamGo);
        if (m_TallPrefab != null) DestroyImmediate(m_TallPrefab);
        if (m_Prefab1000 != null) DestroyImmediate(m_Prefab1000);
        if (m_InvalidPrefab != null) DestroyImmediate(m_InvalidPrefab);
        if (m_TallMesh != null) DestroyImmediate(m_TallMesh);
        if (m_Mesh1000 != null) DestroyImmediate(m_Mesh1000);
        if (m_Mat != null) DestroyImmediate(m_Mat);
        if (m_Tex != null) DestroyImmediate(m_Tex);
        if (m_SceneView != null) DestroyImmediate(m_SceneView);
        if (m_CamRt != null) DestroyImmediate(m_CamRt);
        if (m_PanelRt != null) DestroyImmediate(m_PanelRt);
    }
#endif
}
