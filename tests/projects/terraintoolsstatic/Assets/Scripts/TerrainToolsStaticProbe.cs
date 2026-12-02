using System;
using System.Collections;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Reflection;
using System.Text;
using UnityEngine;
using UnityEngine.Rendering;
using UnityEngine.TerrainUtils;
using UnityEngine.UIElements;
#if UNITY_EDITOR
using UnityEditor;
using UnityEditor.EditorTools;
using UnityEditor.TerrainTools;
using UnityEditorInternal;
#endif

public class TerrainToolsStaticProbe : MonoBehaviour
{
    static bool s_Booted;
    bool m_Done;
    bool m_LayoutDone;
    bool m_RepaintDone;
    string m_OutDir;
    RenderTexture m_PanelRt;
    static readonly List<string> s_Rows = new List<string>();

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Boot()
    {
        if (s_Booted) return;
        s_Booted = true;
        string outDir = Environment.GetEnvironmentVariable("TERRAIN_TOOLS_STATIC_OUT");
        if (string.IsNullOrEmpty(outDir)) return;
        var go = new GameObject("TerrainToolsStaticProbeHost");
        DontDestroyOnLoad(go);
        var doc = go.AddComponent<UIDocument>();
        var settings = ScriptableObject.CreateInstance<PanelSettings>();
        settings.scaleMode = PanelScaleMode.ConstantPixelSize;
        settings.scale = 1f;
        doc.panelSettings = settings;
        var host = go.AddComponent<TerrainToolsStaticProbe>();
        host.m_OutDir = outDir;
        host.RunNonGui();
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
                    if (c < 0x20) sb.Append("\\u").Append(((int)c).ToString("x4", CultureInfo.InvariantCulture));
                    else sb.Append(c);
                    break;
            }
        }
        return sb.ToString();
    }

    static string Try(Func<string> f)
    {
        try { return f(); }
        catch (TargetInvocationException tie) when (tie.InnerException != null)
        {
            return "EX:" + tie.InnerException.GetType().Name + ":" + tie.InnerException.Message;
        }
        catch (Exception e) { return "EX:" + e.GetType().Name + ":" + e.Message; }
    }

    static string TryType(Func<string> f)
    {
        try { return f(); }
        catch (TargetInvocationException tie) when (tie.InnerException != null)
        {
            return "EX:" + tie.InnerException.GetType().Name;
        }
        catch (Exception e) { return "EX:" + e.GetType().Name; }
    }

    static string V2(Vector2 v) => $"{v.x.ToString("0.###", CultureInfo.InvariantCulture)},{v.y.ToString("0.###", CultureInfo.InvariantCulture)}";
    static string V3(Vector3 v) => $"{v.x.ToString("0.###", CultureInfo.InvariantCulture)},{v.y.ToString("0.###", CultureInfo.InvariantCulture)},{v.z.ToString("0.###", CultureInfo.InvariantCulture)}";

#if UNITY_EDITOR
    static readonly List<string> s_Logs = new List<string>();
    static void CaptureLog(string condition, string stackTrace, LogType type) => s_Logs.Add($"{type}:{condition}");
    static string CaptureLogs(Action action)
    {
        s_Logs.Clear();
        Application.logMessageReceived += CaptureLog;
        try { action(); }
        finally { Application.logMessageReceived -= CaptureLog; }
        return s_Logs.Count == 0 ? "<none>" : string.Join(" | ", s_Logs);
    }

    class ProbeLegacyPaintTool : TerrainPaintTool<ProbeLegacyPaintTool>
    {
        public override string GetName() => "ProbeLegacy";
        public override string GetDescription() => "ProbeLegacyDesc";
    }

    class ProbeOverlayPaintTool : TerrainPaintToolWithOverlays<ProbeOverlayPaintTool>
    {
        public int enterCount;
        public int exitCount;
        public override string GetName() => "ProbeOverlay";
        public override string GetDescription() => "ProbeOverlayDesc";
        public override void OnEnterToolMode() => enterCount++;
        public override void OnExitToolMode() => exitCount++;
    }

    class ProbeDummyRPAsset : RenderPipelineAsset<ProbeDummyRP>
    {
        public Material customDefaultMat;
        public Material customTerrainMat;
        public Shader customDefaultShader;
        public Shader customTerrainDetailLit;
        public override Material defaultMaterial => customDefaultMat;
        public override Material defaultTerrainMaterial => customTerrainMat;
        public override Shader defaultShader => customDefaultShader;
        public override Shader terrainDetailLitShader => customTerrainDetailLit;
        protected override RenderPipeline CreatePipeline() => new ProbeDummyRP();
    }

    class ProbeDummyRP : RenderPipeline
    {
        protected override void Render(ScriptableRenderContext context, Camera[] cameras) { }
    }

    void RunNonGui()
    {
        try
        {
            RecordSpriteMaskUtility();
            RecordTerrainUtilityInternals();
            RecordTerrainPaintTools();
            RecordBrushesOverlay();
            RecordPaintDetailsToolUtility();
            RecordTerrainEditorUtility();
            RecordPaintTreesUtilsAndInspectorUtil();
            RecordGraphicsSettingsDefaults();
            RecordShaderUtilHasTangentChannel();
        }
        catch (Exception e)
        {
            Row("run.nonGuiException", e.GetType().FullName + ":" + e.Message);
            Finish();
        }
    }

    IEnumerator Start()
    {
        if (m_Done || string.IsNullOrEmpty(m_OutDir)) yield break;
        m_PanelRt = new RenderTexture(320, 180, 16, RenderTextureFormat.ARGB32) { name = "PanelRT" };
        m_PanelRt.Create();
        var doc = GetComponent<UIDocument>();
        doc.panelSettings.targetTexture = m_PanelRt;
        var container = new IMGUIContainer(RunInsideGui);
        container.style.position = Position.Absolute;
        container.style.left = 0;
        container.style.top = 0;
        container.style.width = 320;
        container.style.height = 180;
        doc.rootVisualElement.Add(container);

        yield return null;
        yield return null;

        var ev = new Event { type = EventType.MouseDown, mousePosition = new Vector2(10, 10), button = 0, clickCount = 1 };
        using (var evt = MouseDownEvent.GetPooled(ev))
        {
            evt.target = container;
            container.SendEvent(evt);
        }
        yield return null;
        yield return null;
        Finish();
    }

    void RunInsideGui()
    {
        if (m_Done) return;
        try
        {
            RecordTerrainInspectorUtilityGui(Event.current.type);
        }
        catch (Exception e)
        {
            Row("run.guiException", e.GetType().FullName + ":" + e.Message);
            Finish();
        }
    }

    void Finish()
    {
        if (m_Done) return;
        m_Done = true;
        if (m_PanelRt != null)
        {
            m_PanelRt.Release();
            DestroyImmediate(m_PanelRt);
            m_PanelRt = null;
        }
        s_Rows.Add("{\"k\":\"complete\",\"v\":true}");
        Directory.CreateDirectory(m_OutDir);
        File.WriteAllText(Path.Combine(m_OutDir, "values.jsonl"), string.Join("\n", s_Rows) + "\n");
        if (Application.isBatchMode) EditorApplication.Exit(0);
        else Application.Quit(0);
    }

    static Terrain MakeTerrain(string name, Vector3 pos, int groupId, bool autoConnect, Vector3? size = null)
    {
        var go = new GameObject(name);
        go.transform.position = pos;
        var td = new TerrainData();
        td.heightmapResolution = 33;
        td.size = size ?? new Vector3(100, 50, 100);
        var t = go.AddComponent<Terrain>();
        t.terrainData = td;
        t.groupingID = groupId;
        t.allowAutoConnect = autoConnect;
        return t;
    }

    static void DestroyTerrain(Terrain t)
    {
        if (t == null) return;
        var td = t.terrainData;
        var go = t.gameObject;
        DestroyImmediate(go);
        if (td != null) DestroyImmediate(td);
    }

    static void RecordSpriteMaskUtility()
    {
        string logTrue = CaptureLogs(() => UnityEditorInternal.SpriteMaskUtility.EnableDebugMode(true));
        Row("smu.enableTrue.logs", logTrue);
        string logFalse = CaptureLogs(() => UnityEditorInternal.SpriteMaskUtility.EnableDebugMode(false));
        Row("smu.enableFalse.logs", logFalse);
    }

    static void RecordTerrainUtilityInternals()
    {
        var tuType = typeof(TerrainUtility);
        var mValid = tuType.GetMethod("ValidTerrainsExist", BindingFlags.Static | BindingFlags.NonPublic);
        var mClear = tuType.GetMethod("ClearConnectivity", BindingFlags.Static | BindingFlags.NonPublic);
        var mCollect = tuType.GetMethod("CollectTerrains", BindingFlags.Static | BindingFlags.NonPublic);

        Row("tu.valid.none", mValid.Invoke(null, null));
        Row("tu.collect.noneTrue", mCollect.Invoke(null, new object[] { true }) == null);
        Row("tu.collect.noneFalse", mCollect.Invoke(null, new object[] { false }) == null);
        Row("tu.clear.none", Try(() => { mClear.Invoke(null, null); return "ok"; }));

        var t0 = MakeTerrain("TU_A", new Vector3(0, 0, 0), 0, true);
        var t1 = MakeTerrain("TU_B", new Vector3(100, 0, 0), 0, true);
        var t2 = MakeTerrain("TU_NoAuto", new Vector3(200, 0, 0), 0, false);
        var t3 = MakeTerrain("TU_G7", new Vector3(0, 0, 0), 7, true);
        var goNoData = new GameObject("TU_NoData");
        var tNoData = goNoData.AddComponent<Terrain>();
        tNoData.groupingID = 9;
        tNoData.allowAutoConnect = true;

        try
        {
            Row("tu.valid.some", mValid.Invoke(null, null));

            t0.gameObject.SetActive(false);
            t1.gameObject.SetActive(false);
            t2.gameObject.SetActive(false);
            t3.gameObject.SetActive(false);
            goNoData.SetActive(false);
            Row("tu.valid.allInactive", mValid.Invoke(null, null));
            t0.gameObject.SetActive(true);
            t1.gameObject.SetActive(true);
            t2.gameObject.SetActive(true);
            t3.gameObject.SetActive(true);
            goNoData.SetActive(true);

            // ClearConnectivity clears allowAutoConnect==true, preserves allowAutoConnect==false
            t0.SetNeighbors(null, null, t1, null);
            t2.SetNeighbors(t1, null, null, null);
            mClear.Invoke(null, null);
            Row("tu.clear.autoCleared", t0.rightNeighbor == null);
            Row("tu.clear.manualPreserved", t2.leftNeighbor == t1);

            // CollectTerrains(true) vs CollectTerrains(false)
            var gAuto = (Dictionary<int, TerrainMap>)mCollect.Invoke(null, new object[] { true });
            Row("tu.collect.autoGroups", gAuto == null ? -1 : gAuto.Count);
            Row("tu.collect.autoG0Count", gAuto != null && gAuto.ContainsKey(0) ? gAuto[0].terrainTiles.Count : -1);
            Row("tu.collect.autoG7Count", gAuto != null && gAuto.ContainsKey(7) ? gAuto[7].terrainTiles.Count : -1);
            Row("tu.collect.autoHasG9", gAuto != null && gAuto.ContainsKey(9));

            var gAll = (Dictionary<int, TerrainMap>)mCollect.Invoke(null, new object[] { false });
            Row("tu.collect.allGroups", gAll == null ? -1 : gAll.Count);
            Row("tu.collect.allG0Count", gAll != null && gAll.ContainsKey(0) ? gAll[0].terrainTiles.Count : -1);
            Row("tu.collect.allG0Tile2", gAll != null && gAll.ContainsKey(0) ? (gAll[0].GetTerrain(2, 0) == t2).ToString() : "missing");

            // Only non-auto terrains -> CollectTerrains(true) returns null, (false) returns 1 group
            t0.gameObject.SetActive(false);
            t1.gameObject.SetActive(false);
            t3.gameObject.SetActive(false);
            goNoData.SetActive(false);
            Row("tu.collect.onlyManualAuto", mCollect.Invoke(null, new object[] { true }) == null);
            var gOnlyManual = (Dictionary<int, TerrainMap>)mCollect.Invoke(null, new object[] { false });
            Row("tu.collect.onlyManualAll", gOnlyManual == null ? -1 : gOnlyManual.Count);
        }
        finally
        {
            DestroyTerrain(t0);
            DestroyTerrain(t1);
            DestroyTerrain(t2);
            DestroyTerrain(t3);
            DestroyImmediate(goNoData);
        }
    }

    static void RecordTerrainPaintTools()
    {
        // Legacy TerrainPaintTool<T>
        var legacy = ScriptableSingleton<ProbeLegacyPaintTool>.instance;
        Row("tpt.legacy.notNull", legacy != null);
        Row("tpt.legacy.name", legacy.GetName());
        Row("tpt.legacy.desc", legacy.GetDescription());
        Row("tpt.legacy.onPaint", legacy.OnPaint(null, null));
        Row("tpt.legacy.virtuals", Try(() =>
        {
            legacy.OnEnable();
            legacy.OnDisable();
            legacy.OnEnterToolMode();
            legacy.OnExitToolMode();
            legacy.OnSceneGUI(null, null);
            legacy.OnRenderBrushPreview(null, null);
            legacy.OnInspectorGUI(null, null);
            return "ok";
        }));
        DestroyImmediate(legacy);

        // New TerrainPaintToolWithOverlays<T> / Base
        var overlay = ScriptableObject.CreateInstance<ProbeOverlayPaintTool>();
        try
        {
            Row("tpto.onIcon", overlay.OnIcon);
            Row("tpto.offIcon", overlay.OffIcon);
            Row("tpto.iconIndex", overlay.IconIndex);
            Row("tpto.category", overlay.Category);
            Row("tpto.hasToolSettings", overlay.HasToolSettings);
            Row("tpto.hasBrushMask", overlay.HasBrushMask);
            Row("tpto.hasBrushAttributes", overlay.HasBrushAttributes);
            Row("tpto.terrainInit", overlay.Terrain == null);
            Row("tpto.onPaint", overlay.OnPaint(null, null));

            // Check default interface properties on ITerrainPaintToolWithOverlays
            var iface = typeof(TerrainPaintToolWithOverlaysBase).GetInterface("ITerrainPaintToolWithOverlays");
            Row("tpto.ifaceFound", iface != null);
            if (iface != null)
            {
                Row("tpto.ifaceIconIndex", iface.GetProperty("IconIndex").GetValue(overlay));
                Row("tpto.ifaceCategory", iface.GetProperty("Category").GetValue(overlay));
                Row("tpto.ifaceHasMask", iface.GetProperty("HasBrushMask").GetValue(overlay));
                Row("tpto.ifaceHasAttrs", iface.GetProperty("HasBrushAttributes").GetValue(overlay));
                Row("tpto.ifaceHasSettings", iface.GetProperty("HasToolSettings").GetValue(overlay));
            }

            overlay.OnActivated();
            Row("tpto.onActivatedEnter", overlay.enterCount);
            overlay.OnWillBeDeactivated();
            Row("tpto.onDeactivatedExit", overlay.exitCount);

            #pragma warning disable 618
            Row("tpto.virtuals", Try(() =>
            {
                overlay.OnEnable();
                overlay.OnDisable();
                overlay.OnToolSettingsGUI(null, null);
                overlay.OnToolSettingsGUI(null, null, true);
                overlay.OnInspectorGUI(null, null);
                overlay.OnInspectorGUI(null, null, true);
                overlay.OnSceneGUI(null, null);
                overlay.OnRenderBrushPreview(null, null);
                return "ok";
            }));
            #pragma warning restore 618

            // OnToolGUI with null window throws NullReferenceException (window.GetType() in Debug.Assert),
            // and with a SceneView when no active TerrainInspector clears Terrain and returns cleanly.
            var t = MakeTerrain("TPTO_T", Vector3.zero, 0, true);
            var sv = ScriptableObject.CreateInstance<SceneView>();
            try
            {
                overlay.Terrain = t;
                Row("tpto.terrainSet", overlay.Terrain == t);
                Row("tpto.onToolGuiNull.ex", TryType(() => { overlay.OnToolGUI(null); return "ok"; }));
                Row("tpto.onToolGuiNull.terrainCleared", overlay.Terrain == null);

                overlay.Terrain = t;
                string svLog = CaptureLogs(() => overlay.OnToolGUI(sv));
                Row("tpto.onToolGuiSv.terrainCleared", overlay.Terrain == null);
                Row("tpto.onToolGuiSv.logs", svLog);
            }
            finally
            {
                DestroyImmediate(sv);
                DestroyTerrain(t);
            }
        }
        finally
        {
            DestroyImmediate(overlay);
        }
    }

    static void RecordBrushesOverlay()
    {
        var prevSel = Selection.activeObject;
        var plainGo = new GameObject("BO_Plain");
        var t = MakeTerrain("BO_Terrain", Vector3.zero, 0, true);
        var overlay = ScriptableObject.CreateInstance<ProbeOverlayPaintTool>();
        var mIsToolValid = typeof(BrushesOverlay).GetMethod("IsToolValid", BindingFlags.Static | BindingFlags.NonPublic);
        var mOnGui = typeof(BrushesOverlay).GetMethod("OnGUI", BindingFlags.Static | BindingFlags.NonPublic);

        try
        {
            Selection.activeObject = null;
            Row("bo.isSelected.null", BrushesOverlay.IsSelectedObjectTerrain());
            Selection.activeObject = plainGo;
            Row("bo.isSelected.plain", BrushesOverlay.IsSelectedObjectTerrain());
            Selection.activeObject = t.gameObject;
            Row("bo.isSelected.terrain", BrushesOverlay.IsSelectedObjectTerrain());

            Row("bo.activeTool.default", BrushesOverlay.ActiveTerrainTool == null);
            ToolManager.SetActiveTool(overlay);
            Row("bo.activeTool.overlay", BrushesOverlay.ActiveTerrainTool == overlay);
            ToolManager.RestorePreviousTool();

            // IsToolValid cases
            object[] argsNull = new object[] { null };
            Row("bo.isToolValid.null", mIsToolValid.Invoke(null, argsNull));

            Selection.activeObject = null;
            overlay.Terrain = null;
            object[] argsNoSel = new object[] { overlay };
            Row("bo.isToolValid.noSel", mIsToolValid.Invoke(null, argsNoSel));

            Selection.activeObject = plainGo;
            object[] argsPlainSel = new object[] { overlay };
            Row("bo.isToolValid.plainSel", mIsToolValid.Invoke(null, argsPlainSel));

            Selection.activeObject = t.gameObject;
            object[] argsTerrainSel = new object[] { overlay };
            Row("bo.isToolValid.terrainSel", mIsToolValid.Invoke(null, argsTerrainSel));
            Row("bo.isToolValid.assignedTerrain", overlay.Terrain == t);

            Selection.activeObject = null;
            object[] argsPreset = new object[] { overlay };
            Row("bo.isToolValid.presetTerrain", mIsToolValid.Invoke(null, argsPreset));

            // OnGUI when no active terrain inspector returns cleanly
            Row("bo.onGui.noInspector", Try(() => { mOnGui.Invoke(null, new object[] { BrushGUIEditFlags.All }); return "ok"; }));
        }
        finally
        {
            Selection.activeObject = prevSel;
            DestroyImmediate(overlay);
            DestroyImmediate(plainGo);
            DestroyTerrain(t);
        }
    }

    static void RecordPaintDetailsToolUtility()
    {
        var t1 = MakeTerrain("PD_T1", Vector3.zero, 0, true, new Vector3(100, 50, 100));
        var t2 = MakeTerrain("PD_T2", new Vector3(100, 0, 0), 0, true, new Vector3(100, 50, 100));
        var texA = new Texture2D(4, 4, TextureFormat.RGBA32, false) { name = "DetailTexA" };
        var texB = new Texture2D(4, 4, TextureFormat.RGBA32, false) { name = "DetailTexB" };
        var meshGo = new GameObject("DetailMeshGo");
        var mf = meshGo.AddComponent<MeshFilter>();
        var mr = meshGo.AddComponent<MeshRenderer>();
        var mesh = new Mesh { name = "DetailBox" };
        mesh.vertices = new[] { new Vector3(-0.5f, 0, -0.5f), new Vector3(0.5f, 0, -0.5f), new Vector3(0, 1, 0.5f) };
        mesh.triangles = new[] { 0, 1, 2 };
        mesh.RecalculateBounds();
        mf.sharedMesh = mesh;

        try
        {
            var dp0 = new DetailPrototype { prototypeTexture = texA, minWidth = 1f, maxWidth = 2f, minHeight = 1f, maxHeight = 2f };
            var dp1 = new DetailPrototype { prototypeTexture = texB, minWidth = 0.5f, maxWidth = 1.5f, minHeight = 0.5f, maxHeight = 1.5f };
            var dpMesh = new DetailPrototype { usePrototypeMesh = true, prototype = meshGo, renderMode = DetailRenderMode.VertexLit };
            var dpMissingTex = new DetailPrototype { usePrototypeMesh = false, prototypeTexture = null };
            var dpMissingMesh = new DetailPrototype { usePrototypeMesh = true, prototype = null };

            t1.terrainData.detailPrototypes = new[] { dp0, dp1 };
            t2.terrainData.detailPrototypes = new[] { new DetailPrototype(dp1) };

            // FindDetailPrototype
            Row("pd.find.invalidNeg1", PaintDetailsToolUtility.FindDetailPrototype(t2, t1, -1));
            Row("pd.find.outOfRange", PaintDetailsToolUtility.FindDetailPrototype(t2, t1, 2));
            Row("pd.find.neg2", TryType(() => PaintDetailsToolUtility.FindDetailPrototype(t2, t1, -2).ToString()));
            Row("pd.find.sameTerrain", PaintDetailsToolUtility.FindDetailPrototype(t1, t1, 1));
            Row("pd.find.matchOther", PaintDetailsToolUtility.FindDetailPrototype(t2, t1, 1));
            Row("pd.find.noMatchOther", PaintDetailsToolUtility.FindDetailPrototype(t2, t1, 0));

            // CopyDetailPrototype
            int copiedIdx = PaintDetailsToolUtility.CopyDetailPrototype(t2, t1, 0);
            Row("pd.copy.index", copiedIdx);
            Row("pd.copy.newLen", t2.terrainData.detailPrototypes.Length);
            Row("pd.copy.equals", t2.terrainData.detailPrototypes[copiedIdx].Equals(t1.terrainData.detailPrototypes[0]));
            Row("pd.copy.distinctRef", !ReferenceEquals(t2.terrainData.detailPrototypes[copiedIdx], t1.terrainData.detailPrototypes[0]));

            // GetMaxDetailInstancesPerPatch
            t1.terrainData.SetDetailResolution(64, 16);
            t1.terrainData.SetDetailScatterMode(DetailScatterMode.InstanceCountMode);
            Row("pd.maxPerPatch.instCount", PaintDetailsToolUtility.GetMaxDetailInstancesPerPatch(t1.terrainData));

            t1.terrainData.SetDetailScatterMode(DetailScatterMode.CoverageMode);
            t1.terrainData.detailPrototypes = Array.Empty<DetailPrototype>();
            Row("pd.maxPerPatch.covEmpty", PaintDetailsToolUtility.GetMaxDetailInstancesPerPatch(t1.terrainData));
            t1.terrainData.detailPrototypes = new[] { dp0, dp1 };
            Row("pd.maxPerPatch.covTwo", PaintDetailsToolUtility.GetMaxDetailInstancesPerPatch(t1.terrainData));

            // LoadDetailIcons
            var emptyIcons = PaintDetailsToolUtility.LoadDetailIcons(Array.Empty<DetailPrototype>());
            Row("pd.icons.emptyLen", emptyIcons.Length);
            var icons = PaintDetailsToolUtility.LoadDetailIcons(new[] { dp0, dpMissingTex, dpMesh, dpMissingMesh });
            Row("pd.icons.len", icons.Length);
            Row("pd.icons.0", $"{icons[0].text}|{icons[0].tooltip}|{icons[0].image == texA}");
            Row("pd.icons.1", $"{icons[1].text}|{icons[1].tooltip}|{icons[1].image == null}");
            Row("pd.icons.2", $"{icons[2].text}|{icons[2].tooltip}");
            Row("pd.icons.3", $"{icons[3].text}|{icons[3].tooltip}|{icons[3].image == null}");

            // ResetDetailsUtilityData + DrawClampedDetailPatchGUI null vs non-null list outside OnGUI
            Row("pd.reset", Try(() => { PaintDetailsToolUtility.ResetDetailsUtilityData(); return "ok"; }));
            Row("pd.drawNullList", Try(() =>
            {
                PaintDetailsToolUtility.DrawClampedDetailPatchGUI(-1, null, Vector2.zero, t1, null);
                return "ok";
            }));
            Row("pd.drawNonNullOutsideGui", TryType(() =>
            {
                PaintDetailsToolUtility.DrawClampedDetailPatchGUI(0, new List<Vector4>(), Vector2.zero, t1, null);
                return "ok";
            }));
        }
        finally
        {
            DestroyImmediate(texA);
            DestroyImmediate(texB);
            DestroyImmediate(meshGo);
            DestroyImmediate(mesh);
            DestroyTerrain(t1);
            DestroyTerrain(t2);
        }
    }

    static void RecordTerrainEditorUtility()
    {
        var teuType = typeof(PaintDetailsToolUtility).Assembly.GetType("UnityEditor.TerrainEditorUtility");
        var mIsLod = teuType.GetMethod("IsLODTreePrototype", BindingFlags.Static | BindingFlags.NonPublic);
        var mRemTree = teuType.GetMethod("RemoveTree", BindingFlags.Static | BindingFlags.NonPublic);
        var mRemDetail = teuType.GetMethod("RemoveDetail", BindingFlags.Static | BindingFlags.NonPublic);

        var plainGo = new GameObject("TEU_Plain");
        var lodGo = new GameObject("TEU_Lod");
        lodGo.AddComponent<LODGroup>();
        var t = MakeTerrain("TEU_T", Vector3.zero, 0, true);
        var goNoData = new GameObject("TEU_NoData");
        var tNoData = goNoData.AddComponent<Terrain>();

        try
        {
            Row("teu.isLod.null", mIsLod.Invoke(null, new object[] { null }));
            Row("teu.isLod.plain", mIsLod.Invoke(null, new object[] { plainGo }));
            Row("teu.isLod.lod", mIsLod.Invoke(null, new object[] { lodGo }));

            // RemoveTree / RemoveDetail with null terrainData -> no-op
            Row("teu.remTree.noData", Try(() => { mRemTree.Invoke(null, new object[] { tNoData, 0 }); return "ok"; }));
            Row("teu.remDetail.noData", Try(() => { mRemDetail.Invoke(null, new object[] { tNoData, 0 }); return "ok"; }));

            t.terrainData.treePrototypes = new[]
            {
                new TreePrototype { prefab = plainGo },
                new TreePrototype { prefab = lodGo }
            };
            mRemTree.Invoke(null, new object[] { t, 0 });
            Row("teu.remTree.afterLen", t.terrainData.treePrototypes.Length);
            Row("teu.remTree.remaining", t.terrainData.treePrototypes[0].prefab == lodGo);

            var tex = new Texture2D(4, 4, TextureFormat.RGBA32, false);
            t.terrainData.detailPrototypes = new[]
            {
                new DetailPrototype { prototypeTexture = tex, minWidth = 1f },
                new DetailPrototype { prototypeTexture = tex, minWidth = 3f }
            };
            mRemDetail.Invoke(null, new object[] { t, 0 });
            Row("teu.remDetail.afterLen", t.terrainData.detailPrototypes.Length);
            Row("teu.remDetail.remainingMinW", t.terrainData.detailPrototypes[0].minWidth);
            DestroyImmediate(tex);
        }
        finally
        {
            DestroyImmediate(plainGo);
            DestroyImmediate(lodGo);
            DestroyImmediate(goNoData);
            DestroyTerrain(t);
        }
    }

    static void RecordPaintTreesUtilsAndInspectorUtil()
    {
        var ptuType = typeof(PaintDetailsToolUtility).Assembly.GetType("UnityEditor.TerrainTools.PaintTreesUtils");
        var tiuType = typeof(Editor).Assembly.GetType("UnityEditor.TerrainInspectorUtil");

        var mCount = tiuType.GetMethod("GetPrototypeCount", BindingFlags.Static | BindingFlags.Public);
        var mRenderable = tiuType.GetMethod("PrototypeIsRenderable", BindingFlags.Static | BindingFlags.Public);
        var mExtent = tiuType.GetMethod("GetPrototypeExtent", BindingFlags.Static | BindingFlags.Public);

        var mValTree = ptuType.GetMethod("ValidateTreePrototype", BindingFlags.Static | BindingFlags.Public);
        var mFindTree = ptuType.GetMethod("FindTreePrototype", BindingFlags.Static | BindingFlags.Public);
        var mCopyTree = ptuType.GetMethod("CopyTreePrototype", BindingFlags.Static | BindingFlags.Public);
        var mPlaceTree = ptuType.GetMethod("PlaceTree", BindingFlags.Static | BindingFlags.Public);

        var t1 = MakeTerrain("PT_T1", Vector3.zero, 0, true);
        var t2 = MakeTerrain("PT_T2", new Vector3(100, 0, 0), 0, true);
        var emptyGo = new GameObject("TreeEmpty");
        var meshGo = new GameObject("TreeMesh");
        var mf = meshGo.AddComponent<MeshFilter>();
        var mr = meshGo.AddComponent<MeshRenderer>();
        var mat = new Material(Shader.Find("Standard"));
        mr.sharedMaterial = mat;
        var mesh = new Mesh { name = "TreeBox" };
        mesh.vertices = new[]
        {
            new Vector3(-1, 0, -2),
            new Vector3(1, 0, -2),
            new Vector3(1, 4, 2),
            new Vector3(-1, 4, 2)
        };
        mesh.triangles = new[] { 0, 1, 2, 0, 2, 3 };
        mesh.RecalculateBounds();
        mf.sharedMesh = mesh;

        var noMeshGo = new GameObject("TreeNoMesh");
        noMeshGo.AddComponent<MeshFilter>();
        noMeshGo.AddComponent<MeshRenderer>().sharedMaterial = mat;

        var childOnlyGo = new GameObject("TreeChildOnly");
        var childMrGo = new GameObject("ChildMesh");
        childMrGo.transform.SetParent(childOnlyGo.transform, false);
        childMrGo.AddComponent<MeshFilter>().sharedMesh = mesh;
        childMrGo.AddComponent<MeshRenderer>().sharedMaterial = mat;

        var lodGo = new GameObject("TreeLod");
        var lodGroup = lodGo.AddComponent<LODGroup>();
        var lodChild = new GameObject("Lod0");
        lodChild.transform.SetParent(lodGo.transform, false);
        var cmf = lodChild.AddComponent<MeshFilter>();
        cmf.sharedMesh = mesh;
        var cmr = lodChild.AddComponent<MeshRenderer>();
        cmr.sharedMaterial = mat;
        lodGroup.SetLODs(new[] { new LOD(0.1f, new Renderer[] { cmr }) });
        lodGroup.RecalculateBounds();

        var bigMesh = new Mesh { name = "TreeBigBox" };
        bigMesh.vertices = new[]
        {
            new Vector3(-3, 0, -3),
            new Vector3(3, 0, -3),
            new Vector3(3, 10, 3),
            new Vector3(-3, 10, 3)
        };
        bigMesh.triangles = new[] { 0, 1, 2, 0, 2, 3 };
        bigMesh.RecalculateBounds();

        var scaledGo = new GameObject("TreeScaled");
        scaledGo.transform.localScale = new Vector3(2f, 3f, 2f);
        scaledGo.AddComponent<MeshFilter>().sharedMesh = mesh;
        scaledGo.AddComponent<MeshRenderer>().sharedMaterial = mat;

        var rotGo = new GameObject("TreeRot");
        rotGo.transform.localRotation = Quaternion.Euler(0f, 90f, 0f);
        rotGo.AddComponent<MeshFilter>().sharedMesh = mesh;
        rotGo.AddComponent<MeshRenderer>().sharedMaterial = mat;

        var offsetLodGo = new GameObject("TreeOffsetLod");
        offsetLodGo.transform.localScale = new Vector3(2f, 1f, 1f);
        var offsetLg = offsetLodGo.AddComponent<LODGroup>();
        var offsetChild = new GameObject("OffsetChild");
        offsetChild.transform.SetParent(offsetLodGo.transform, false);
        offsetChild.transform.localPosition = new Vector3(5f, 0f, 0f);
        offsetChild.transform.localScale = new Vector3(1f, 2f, 1f);
        offsetChild.AddComponent<MeshFilter>().sharedMesh = mesh;
        var offsetMr = offsetChild.AddComponent<MeshRenderer>();
        offsetMr.sharedMaterial = mat;
        offsetLg.SetLODs(new[] { new LOD(0.1f, new Renderer[] { offsetMr }) });
        offsetLg.RecalculateBounds();

        var multiLodGo = new GameObject("TreeMultiLod");
        var multiLg = multiLodGo.AddComponent<LODGroup>();
        var mLod0 = new GameObject("MLod0");
        mLod0.transform.SetParent(multiLodGo.transform, false);
        mLod0.AddComponent<MeshFilter>().sharedMesh = mesh;
        var mMr0 = mLod0.AddComponent<MeshRenderer>();
        mMr0.sharedMaterial = mat;
        var mLod1 = new GameObject("MLod1");
        mLod1.transform.SetParent(multiLodGo.transform, false);
        mLod1.AddComponent<MeshFilter>().sharedMesh = bigMesh;
        var mMr1 = mLod1.AddComponent<MeshRenderer>();
        mMr1.sharedMaterial = mat;
        multiLg.SetLODs(new[]
        {
            new LOD(0.5f, new Renderer[] { mMr0 }),
            new LOD(0.1f, new Renderer[] { mMr1 }),
        });
        multiLg.RecalculateBounds();

        var disabledGo = new GameObject("TreeDisabledMr");
        disabledGo.AddComponent<MeshFilter>().sharedMesh = mesh;
        var disabledMr = disabledGo.AddComponent<MeshRenderer>();
        disabledMr.sharedMaterial = mat;
        disabledMr.enabled = false;

        var noMatGo = new GameObject("TreeNoMat");
        noMatGo.AddComponent<MeshFilter>().sharedMesh = mesh;
        var noMatMr = noMatGo.AddComponent<MeshRenderer>();
        noMatMr.sharedMaterials = Array.Empty<Material>();

        var nullMatGo = new GameObject("TreeNullMat");
        nullMatGo.AddComponent<MeshFilter>().sharedMesh = mesh;
        var nullMatMr = nullMatGo.AddComponent<MeshRenderer>();
        nullMatMr.sharedMaterials = new Material[] { null };

        var twoChildLodGo = new GameObject("TreeTwoChildLod");
        var twoLg = twoChildLodGo.AddComponent<LODGroup>();
        var tcA = new GameObject("TC_A");
        tcA.transform.SetParent(twoChildLodGo.transform, false);
        tcA.transform.localPosition = new Vector3(-2f, 0f, 0f);
        tcA.AddComponent<MeshFilter>().sharedMesh = mesh;
        var tcMrA = tcA.AddComponent<MeshRenderer>();
        tcMrA.sharedMaterial = mat;
        var tcB = new GameObject("TC_B");
        tcB.transform.SetParent(twoChildLodGo.transform, false);
        tcB.transform.localPosition = new Vector3(2f, 0f, 0f);
        tcB.AddComponent<MeshFilter>().sharedMesh = mesh;
        var tcMrB = tcB.AddComponent<MeshRenderer>();
        tcMrB.sharedMaterial = mat;
        twoLg.SetLODs(new[] { new LOD(0.1f, new Renderer[] { tcMrA, tcMrB }) });
        twoLg.RecalculateBounds();

        var mutGo = new GameObject("TreeMut");
        mutGo.AddComponent<MeshFilter>().sharedMesh = mesh;
        mutGo.AddComponent<MeshRenderer>().sharedMaterial = mat;

        var nullThenMat1Go = new GameObject("TreeNullThenMat1Sub");
        nullThenMat1Go.AddComponent<MeshFilter>().sharedMesh = mesh;
        nullThenMat1Go.AddComponent<MeshRenderer>().sharedMaterials = new Material[] { null, mat };

        var twoSubMesh = new Mesh { name = "TreeTwoSubMesh" };
        twoSubMesh.vertices = new[]
        {
            new Vector3(-1, 0, -2),
            new Vector3(1, 0, -2),
            new Vector3(1, 4, 2),
            new Vector3(-1, 4, 2)
        };
        twoSubMesh.subMeshCount = 2;
        twoSubMesh.SetTriangles(new[] { 0, 1, 2 }, 0);
        twoSubMesh.SetTriangles(new[] { 0, 2, 3 }, 1);
        twoSubMesh.RecalculateBounds();

        var nullThenMat2Go = new GameObject("TreeNullThenMat2Sub");
        nullThenMat2Go.AddComponent<MeshFilter>().sharedMesh = twoSubMesh;
        nullThenMat2Go.AddComponent<MeshRenderer>().sharedMaterials = new Material[] { null, mat };

        var matThenNull2Go = new GameObject("TreeMatThenNull2Sub");
        matThenNull2Go.AddComponent<MeshFilter>().sharedMesh = twoSubMesh;
        matThenNull2Go.AddComponent<MeshRenderer>().sharedMaterials = new Material[] { mat, null };

        var matThenNull1Go = new GameObject("TreeMatThenNull1Sub");
        matThenNull1Go.AddComponent<MeshFilter>().sharedMesh = mesh;
        matThenNull1Go.AddComponent<MeshRenderer>().sharedMaterials = new Material[] { mat, null };

        var oneMat2Go = new GameObject("TreeOneMat2Sub");
        oneMat2Go.AddComponent<MeshFilter>().sharedMesh = twoSubMesh;
        oneMat2Go.AddComponent<MeshRenderer>().sharedMaterials = new Material[] { mat };

        var twoMat2Go = new GameObject("TreeTwoMat2Sub");
        twoMat2Go.AddComponent<MeshFilter>().sharedMesh = twoSubMesh;
        twoMat2Go.AddComponent<MeshRenderer>().sharedMaterials = new Material[] { mat, mat };

        try
        {
            Row("tiu.count.empty", mCount.Invoke(null, new object[] { t1.terrainData }));

            t1.terrainData.treePrototypes = new[]
            {
                new TreePrototype { prefab = null },
                new TreePrototype { prefab = emptyGo },
                new TreePrototype { prefab = meshGo, bendFactor = 0.25f },
                new TreePrototype { prefab = lodGo, bendFactor = 0.5f },
                new TreePrototype { prefab = noMeshGo },
                new TreePrototype { prefab = childOnlyGo },
                new TreePrototype { prefab = scaledGo },
                new TreePrototype { prefab = rotGo },
                new TreePrototype { prefab = offsetLodGo },
                new TreePrototype { prefab = multiLodGo },
                new TreePrototype { prefab = disabledGo },
                new TreePrototype { prefab = noMatGo },
                new TreePrototype { prefab = nullMatGo },
                new TreePrototype { prefab = twoChildLodGo },
                new TreePrototype { prefab = mutGo },
                new TreePrototype { prefab = nullThenMat1Go },
                new TreePrototype { prefab = nullThenMat2Go },
                new TreePrototype { prefab = matThenNull2Go },
                new TreePrototype { prefab = matThenNull1Go },
                new TreePrototype { prefab = oneMat2Go },
                new TreePrototype { prefab = twoMat2Go },
            };
            t2.terrainData.treePrototypes = new[]
            {
                new TreePrototype { prefab = meshGo, bendFactor = 0.25f }
            };

            Row("tiu.count.twentyone", mCount.Invoke(null, new object[] { t1.terrainData }));
            Row("tiu.renderable.0null", mRenderable.Invoke(null, new object[] { t1.terrainData, 0 }));
            Row("tiu.renderable.1empty", mRenderable.Invoke(null, new object[] { t1.terrainData, 1 }));
            Row("tiu.renderable.2mesh", mRenderable.Invoke(null, new object[] { t1.terrainData, 2 }));
            Row("tiu.renderable.3lod", mRenderable.Invoke(null, new object[] { t1.terrainData, 3 }));
            Row("tiu.renderable.4noMesh", mRenderable.Invoke(null, new object[] { t1.terrainData, 4 }));
            Row("tiu.renderable.5childOnly", mRenderable.Invoke(null, new object[] { t1.terrainData, 5 }));
            Row("tiu.renderable.6scaled", mRenderable.Invoke(null, new object[] { t1.terrainData, 6 }));
            Row("tiu.renderable.7rot", mRenderable.Invoke(null, new object[] { t1.terrainData, 7 }));
            Row("tiu.renderable.8offsetLod", mRenderable.Invoke(null, new object[] { t1.terrainData, 8 }));
            Row("tiu.renderable.9multiLod", mRenderable.Invoke(null, new object[] { t1.terrainData, 9 }));
            Row("tiu.renderable.10disabled", mRenderable.Invoke(null, new object[] { t1.terrainData, 10 }));
            Row("tiu.renderable.11noMat", mRenderable.Invoke(null, new object[] { t1.terrainData, 11 }));
            Row("tiu.renderable.12nullMat", mRenderable.Invoke(null, new object[] { t1.terrainData, 12 }));
            Row("tiu.renderable.13twoChildLod", mRenderable.Invoke(null, new object[] { t1.terrainData, 13 }));
            Row("tiu.renderable.15nullThenMat1Sub", mRenderable.Invoke(null, new object[] { t1.terrainData, 15 }));
            Row("tiu.renderable.16nullThenMat2Sub", mRenderable.Invoke(null, new object[] { t1.terrainData, 16 }));
            Row("tiu.renderable.17matThenNull2Sub", mRenderable.Invoke(null, new object[] { t1.terrainData, 17 }));
            Row("tiu.renderable.18matThenNull1Sub", mRenderable.Invoke(null, new object[] { t1.terrainData, 18 }));
            Row("tiu.renderable.19oneMat2Sub", mRenderable.Invoke(null, new object[] { t1.terrainData, 19 }));
            Row("tiu.renderable.20twoMat2Sub", mRenderable.Invoke(null, new object[] { t1.terrainData, 20 }));
            Row("tiu.renderable.neg1", mRenderable.Invoke(null, new object[] { t1.terrainData, -1 }));
            Row("tiu.renderable.oob", mRenderable.Invoke(null, new object[] { t1.terrainData, 99 }));
            Row("tiu.extent.0null", V3((Vector3)mExtent.Invoke(null, new object[] { t1.terrainData, 0 })));
            Row("tiu.extent.1empty", V3((Vector3)mExtent.Invoke(null, new object[] { t1.terrainData, 1 })));
            Row("tiu.extent.2mesh", V3((Vector3)mExtent.Invoke(null, new object[] { t1.terrainData, 2 })));
            Row("tiu.extent.3lod", V3((Vector3)mExtent.Invoke(null, new object[] { t1.terrainData, 3 })));
            Row("tiu.extent.4noMesh", V3((Vector3)mExtent.Invoke(null, new object[] { t1.terrainData, 4 })));
            Row("tiu.extent.5childOnly", V3((Vector3)mExtent.Invoke(null, new object[] { t1.terrainData, 5 })));
            Row("tiu.extent.6scaled", V3((Vector3)mExtent.Invoke(null, new object[] { t1.terrainData, 6 })));
            Row("tiu.extent.7rot", V3((Vector3)mExtent.Invoke(null, new object[] { t1.terrainData, 7 })));
            Row("tiu.extent.8offsetLod", V3((Vector3)mExtent.Invoke(null, new object[] { t1.terrainData, 8 })));
            Row("tiu.extent.9multiLod", V3((Vector3)mExtent.Invoke(null, new object[] { t1.terrainData, 9 })));
            Row("tiu.extent.10disabled", V3((Vector3)mExtent.Invoke(null, new object[] { t1.terrainData, 10 })));
            Row("tiu.extent.11noMat", V3((Vector3)mExtent.Invoke(null, new object[] { t1.terrainData, 11 })));
            Row("tiu.extent.12nullMat", V3((Vector3)mExtent.Invoke(null, new object[] { t1.terrainData, 12 })));
            Row("tiu.extent.13twoChildLod", V3((Vector3)mExtent.Invoke(null, new object[] { t1.terrainData, 13 })));
            Row("tiu.extent.14mutBefore", V3((Vector3)mExtent.Invoke(null, new object[] { t1.terrainData, 14 })));
            mutGo.transform.localScale = new Vector3(5f, 5f, 5f);
            Row("tiu.extent.14mutNoRefresh", V3((Vector3)mExtent.Invoke(null, new object[] { t1.terrainData, 14 })));
            t1.terrainData.RefreshPrototypes();
            Row("tiu.extent.14mutAfterRefresh", V3((Vector3)mExtent.Invoke(null, new object[] { t1.terrainData, 14 })));
            Row("tiu.extent.15nullThenMat1Sub", V3((Vector3)mExtent.Invoke(null, new object[] { t1.terrainData, 15 })));
            Row("tiu.extent.16nullThenMat2Sub", V3((Vector3)mExtent.Invoke(null, new object[] { t1.terrainData, 16 })));
            Row("tiu.extent.17matThenNull2Sub", V3((Vector3)mExtent.Invoke(null, new object[] { t1.terrainData, 17 })));
            Row("tiu.extent.18matThenNull1Sub", V3((Vector3)mExtent.Invoke(null, new object[] { t1.terrainData, 18 })));
            Row("tiu.extent.19oneMat2Sub", V3((Vector3)mExtent.Invoke(null, new object[] { t1.terrainData, 19 })));
            Row("tiu.extent.20twoMat2Sub", V3((Vector3)mExtent.Invoke(null, new object[] { t1.terrainData, 20 })));

            Row("ptu.validate.neg1", mValTree.Invoke(null, new object[] { t1, -1 }));
            Row("ptu.validate.oob", mValTree.Invoke(null, new object[] { t1, 21 }));
            Row("ptu.validate.0null", mValTree.Invoke(null, new object[] { t1, 0 }));
            Row("ptu.validate.1empty", mValTree.Invoke(null, new object[] { t1, 1 }));
            Row("ptu.validate.2mesh", mValTree.Invoke(null, new object[] { t1, 2 }));
            Row("ptu.validate.3lod", mValTree.Invoke(null, new object[] { t1, 3 }));
            Row("ptu.validate.4noMesh", mValTree.Invoke(null, new object[] { t1, 4 }));
            Row("ptu.validate.5childOnly", mValTree.Invoke(null, new object[] { t1, 5 }));

            Row("ptu.find.neg1", mFindTree.Invoke(null, new object[] { t2, t1, -1 }));
            Row("ptu.find.oob", mFindTree.Invoke(null, new object[] { t2, t1, 21 }));
            Row("ptu.find.same", mFindTree.Invoke(null, new object[] { t1, t1, 2 }));
            Row("ptu.find.match", mFindTree.Invoke(null, new object[] { t2, t1, 2 }));
            Row("ptu.find.noMatch", mFindTree.Invoke(null, new object[] { t2, t1, 3 }));

            int cIdx = (int)mCopyTree.Invoke(null, new object[] { t2, t1, 3 });
            Row("ptu.copy.idx", cIdx);
            Row("ptu.copy.len", t2.terrainData.treePrototypes.Length);
            Row("ptu.copy.equals", t2.terrainData.treePrototypes[cIdx].Equals(t1.terrainData.treePrototypes[3]));
            Row("ptu.copy.distinct", !ReferenceEquals(t2.terrainData.treePrototypes[cIdx], t1.terrainData.treePrototypes[3]));

            mPlaceTree.Invoke(null, new object[] { t1, 2, new Vector3(0.25f, 0f, 0.75f), new Color(0.5f, 0.6f, 0.7f, 1f), 1.5f, 1.2f, 0.8f });
            Row("ptu.place.count", t1.terrainData.treeInstanceCount);
            var ti = t1.terrainData.GetTreeInstance(0);
            Row("ptu.place.pos", V3(ti.position));
            Row("ptu.place.proto", ti.prototypeIndex);
            Row("ptu.place.scales", $"{ti.heightScale.ToString("0.###", CultureInfo.InvariantCulture)},{ti.widthScale.ToString("0.###", CultureInfo.InvariantCulture)},{ti.rotation.ToString("0.###", CultureInfo.InvariantCulture)}");
            Row("ptu.place.lightmapColor", $"{ti.lightmapColor.r},{ti.lightmapColor.g},{ti.lightmapColor.b},{ti.lightmapColor.a}");
        }
        finally
        {
            DestroyImmediate(emptyGo);
            DestroyImmediate(meshGo);
            DestroyImmediate(noMeshGo);
            DestroyImmediate(childOnlyGo);
            DestroyImmediate(scaledGo);
            DestroyImmediate(rotGo);
            DestroyImmediate(offsetLodGo);
            DestroyImmediate(multiLodGo);
            DestroyImmediate(disabledGo);
            DestroyImmediate(noMatGo);
            DestroyImmediate(nullMatGo);
            DestroyImmediate(twoChildLodGo);
            DestroyImmediate(mutGo);
            DestroyImmediate(nullThenMat1Go);
            DestroyImmediate(nullThenMat2Go);
            DestroyImmediate(matThenNull2Go);
            DestroyImmediate(matThenNull1Go);
            DestroyImmediate(oneMat2Go);
            DestroyImmediate(twoMat2Go);
            DestroyImmediate(lodGo);
            DestroyImmediate(mat);
            DestroyImmediate(mesh);
            DestroyImmediate(bigMesh);
            DestroyImmediate(twoSubMesh);
            DestroyTerrain(t1);
            DestroyTerrain(t2);
        }
    }

    static void RecordGraphicsSettingsDefaults()
    {
        var gsType = typeof(GraphicsSettings);
        var mDefMat = gsType.GetMethod("GetDefaultMaterial", BindingFlags.Static | BindingFlags.NonPublic);
        var mDefShader = gsType.GetMethod("GetDefaultShader", BindingFlags.Static | BindingFlags.NonPublic);
        var matEnum = gsType.Assembly.GetType("UnityEngine.Rendering.DefaultMaterialType");
        var shaderEnum = gsType.Assembly.GetType("UnityEngine.Rendering.DefaultShaderType");

        var prevRp = GraphicsSettings.defaultRenderPipeline;
        var rp = ScriptableObject.CreateInstance<ProbeDummyRPAsset>();
        var matDef = new Material(Shader.Find("Unlit/Color")) { name = "RP_DefMat" };
        var matTerr = new Material(Shader.Find("Unlit/Color")) { name = "RP_TerrMat" };
        var shDef = Shader.Find("Unlit/Color");
        var shDet = Shader.Find("Sprites/Default");
        rp.customDefaultMat = matDef;
        rp.customTerrainMat = matTerr;
        rp.customDefaultShader = shDef;
        rp.customTerrainDetailLit = shDet;

        try
        {
            GraphicsSettings.defaultRenderPipeline = null;
            Row("gs.defMat.noRp", mDefMat.Invoke(null, new object[] { Enum.Parse(matEnum, "Terrain") }) == null);
            Row("gs.defShader.noRp", mDefShader.Invoke(null, new object[] { Enum.Parse(shaderEnum, "Default") }) == null);

            GraphicsSettings.defaultRenderPipeline = rp;
            Row("gs.defMat.default", ReferenceEquals(mDefMat.Invoke(null, new object[] { Enum.Parse(matEnum, "Default") }), matDef));
            Row("gs.defMat.terrain", ReferenceEquals(mDefMat.Invoke(null, new object[] { Enum.Parse(matEnum, "Terrain") }), matTerr));
            Row("gs.defMat.invalid", TryType(() => mDefMat.Invoke(null, new object[] { Enum.ToObject(matEnum, 999) })?.ToString() ?? "null"));
            Row("gs.defShader.default", ReferenceEquals(mDefShader.Invoke(null, new object[] { Enum.Parse(shaderEnum, "Default") }), shDef));
            Row("gs.defShader.detailLit", ReferenceEquals(mDefShader.Invoke(null, new object[] { Enum.Parse(shaderEnum, "TerrainDetailLit") }), shDet));
            Row("gs.defShader.invalid", TryType(() => mDefShader.Invoke(null, new object[] { Enum.ToObject(shaderEnum, 999) })?.ToString() ?? "null"));
        }
        finally
        {
            GraphicsSettings.defaultRenderPipeline = prevRp;
            DestroyImmediate(rp);
            DestroyImmediate(matDef);
            DestroyImmediate(matTerr);
        }
    }

    static void RecordShaderUtilHasTangentChannel()
    {
        var mHasTan = typeof(ShaderUtil).GetMethod("HasTangentChannel", BindingFlags.Static | BindingFlags.NonPublic);
        Row("su.hasTan.null", TryType(() => mHasTan.Invoke(null, new object[] { null }).ToString()));
        foreach (var name in new[] { "Unlit/Color", "Sprites/Default", "Standard", "Nature/Terrain/Standard", "Nature/Terrain/Diffuse", "Probe/WithTangent", "Probe/WithTangent0", "Probe/TangentInV2f", "Probe/NoTangentTerrain" })
        {
            var sh = Shader.Find(name);
            string key = name.Replace('/', '_').Replace(' ', '_');
            if (sh == null)
            {
                Row("su.hasTan." + key, "<missing>");
                continue;
            }
            if (name.StartsWith("Probe/"))
            {
                var m = new Material(sh);
                ShaderUtil.CompilePass(m, 0, true);
                DestroyImmediate(m);
            }
            Row("su.hasTan." + key, mHasTan.Invoke(null, new object[] { sh }).ToString());
        }
    }

    static bool ValidationDrawsHelpBox(Material mat)
    {
        var r = EditorGUILayout.BeginVertical();
        TerrainInspectorUtility.TerrainShaderValidationGUI(mat);
        EditorGUILayout.EndVertical();
        return r.height > 0f;
    }

    void RecordTerrainInspectorUtilityGui(EventType evt)
    {
        if (evt == EventType.Layout)
        {
            if (m_LayoutDone) return;
            m_LayoutDone = true;
        }
        else if (evt == EventType.MouseDown)
        {
            if (m_RepaintDone) return;
            m_RepaintDone = true;
        }
        else
        {
            return;
        }
        string pfx = evt == EventType.Layout ? "tiuGui.layout." : "tiuGui.mouseDown.";

        // TerrainShaderValidationGUI
        var matUnlit = new Material(Shader.Find("Unlit/Color"));
        var shNoTan = Shader.Find("Probe/NoTangentTerrain");
        var matNoTan = shNoTan != null ? new Material(shNoTan) : null;
        var shWithTan = Shader.Find("Probe/WithTangent");
        var matWithTan = shWithTan != null ? new Material(shWithTan) : null;
        var prevRp = GraphicsSettings.defaultRenderPipeline;
        var customRp = ScriptableObject.CreateInstance<ProbeDummyRPAsset>();
        try
        {
            GraphicsSettings.defaultRenderPipeline = null;
            Row(pfx + "valNull.drew", ValidationDrawsHelpBox(null));
            Row(pfx + "valUnlit.drew", ValidationDrawsHelpBox(matUnlit));
            if (matNoTan != null)
                Row(pfx + "valNoTan.drew", ValidationDrawsHelpBox(matNoTan));
            if (matWithTan != null)
                Row(pfx + "valWithTan.drew", ValidationDrawsHelpBox(matWithTan));

            GraphicsSettings.defaultRenderPipeline = customRp;
            Row(pfx + "valCustomRp.drew", ValidationDrawsHelpBox(matUnlit));
            GraphicsSettings.defaultRenderPipeline = prevRp;

            var mScaled = typeof(TerrainInspectorUtility).GetMethod("ScaledSliderWithRounding", BindingFlags.Static | BindingFlags.NonPublic);
            var mPower = typeof(TerrainInspectorUtility).GetMethod("PowerSlider", BindingFlags.Static | BindingFlags.NonPublic);
            var mEgPowerStr = typeof(EditorGUILayout).GetMethod("PowerSlider", BindingFlags.Static | BindingFlags.NonPublic, null,
                new[] { typeof(string), typeof(float), typeof(float), typeof(float), typeof(float), typeof(GUILayoutOption[]) }, null);
            var mEgPowerGc = typeof(EditorGUILayout).GetMethod("PowerSlider", BindingFlags.Static | BindingFlags.NonPublic, null,
                new[] { typeof(GUIContent), typeof(float), typeof(float), typeof(float), typeof(float), typeof(GUILayoutOption[]) }, null);

            var gc = new GUIContent("Test");
            float s1 = (float)mScaled.Invoke(null, new object[] { gc, 0.333f, 0f, 1f, 100f, 1f });
            float s2 = (float)mScaled.Invoke(null, new object[] { gc, 1.5f, 0f, 1f, 100f, 1f });
            float p1 = (float)mPower.Invoke(null, new object[] { gc, 0.5f, 0f, 1f, 2f, null });
            float p2 = (float)mPower.Invoke(null, new object[] { gc, 2.5f, 0f, 1f, 2f, null });
            float ep1 = (float)mEgPowerStr.Invoke(null, new object[] { "S", 0.4f, 0f, 1f, 2f, Array.Empty<GUILayoutOption>() });
            float ep2 = (float)mEgPowerGc.Invoke(null, new object[] { gc, 0.6f, 0f, 1f, 2f, Array.Empty<GUILayoutOption>() });

            Row(pfx + "scaled.mid", s1.ToString("0.###", CultureInfo.InvariantCulture));
            Row(pfx + "scaled.over", s2.ToString("0.###", CultureInfo.InvariantCulture));
            Row(pfx + "power.mid", p1.ToString("0.###", CultureInfo.InvariantCulture));
            Row(pfx + "power.over", p2.ToString("0.###", CultureInfo.InvariantCulture));
            Row(pfx + "egPowerStr", ep1.ToString("0.###", CultureInfo.InvariantCulture));
            Row(pfx + "egPowerGc", ep2.ToString("0.###", CultureInfo.InvariantCulture));
        }
        finally
        {
            GraphicsSettings.defaultRenderPipeline = prevRp;
            DestroyImmediate(customRp);
            DestroyImmediate(matUnlit);
            if (matNoTan != null) DestroyImmediate(matNoTan);
            if (matWithTan != null) DestroyImmediate(matWithTan);
        }
    }
#endif
}
