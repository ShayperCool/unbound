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
using UnityEditor.ShortcutManagement;
using UnityEditor.TerrainTools;
#endif

public class TerrainWizardsLayersProbe : MonoBehaviour
{
    static bool s_Booted;
    bool m_Done;
    bool m_LayoutDone;
    bool m_RepaintDone;
    int m_DragStage;
    Vector2 m_DragPos = new Vector2(10f, 20f);
    string m_OutDir;
    UIDocument m_Doc;
    RenderTexture m_PanelRt;
    static readonly List<string> s_Rows = new List<string>();

#if UNITY_EDITOR
    public class SampleWizard : ScriptableWizard
    {
        public int value = 7;
        public readonly List<string> events = new List<string>();
        public bool forceModified;

        void OnEnable() => events.Add("OnEnable");
        void OnWizardUpdate() => events.Add("OnWizardUpdate");
        void OnWizardCreate() => events.Add("OnWizardCreate");
        void OnWizardOtherButton() => events.Add("OnWizardOtherButton");

        protected override bool DrawWizardGUI()
        {
            bool changed = base.DrawWizardGUI();
            return changed || forceModified;
        }
    }

    public class SampleTerrainWizard : TerrainWizard
    {
        public readonly List<string> events = new List<string>();
        void OnEnable() => events.Add("OnEnable");
    }

    public class DummyPaintTool : TerrainPaintTool<DummyPaintTool>
    {
        public override string GetName() => "DummyPaintTool";
        public override string GetDescription() => "Dummy";
    }

    public class DummyOverlayTool : TerrainPaintToolWithOverlays<DummyOverlayTool>
    {
        public override string GetName() => "DummyOverlayTool";
        public override string GetDescription() => "Dummy";
    }

    sealed class TestLayerCustomUI : ITerrainLayerCustomUI
    {
        public bool returnValue;
        public int callCount;
        public TerrainLayer lastLayer;
        public Terrain lastTerrain;

        public bool OnTerrainLayerGUI(TerrainLayer terrainLayer, Terrain terrain)
        {
            callCount++;
            lastLayer = terrainLayer;
            lastTerrain = terrain;
            return returnValue;
        }
    }

    Terrain m_GuiTerrain;
    TerrainData m_GuiTd;
    GameObject m_GuiMeshPrefab;
    Mesh m_GuiMesh;
    Material m_GuiMat;
    Texture2D m_GuiTexRgba;
    Texture2D m_GuiTexRgb;
    Texture2D m_GuiNormalTex;
    Texture2D m_GuiMaskTex;
    TerrainLayer m_GuiLayer;
    Editor m_GuiLayerEd;
    TestLayerCustomUI m_GuiCustomUi;
    SampleWizard m_GuiWizard;
    TerrainDetailMeshWizard m_GuiMeshWiz;
    TerrainDetailTextureWizard m_GuiTexWiz;
#endif

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Boot()
    {
        if (s_Booted) return;
        s_Booted = true;
        string outDir = Environment.GetEnvironmentVariable("TERRAIN_WIZARDS_LAYERS_OUT");
        if (string.IsNullOrEmpty(outDir)) return;
        var go = new GameObject("TerrainWizardsLayersProbeHost");
        DontDestroyOnLoad(go);
        var doc = go.AddComponent<UIDocument>();
        var settings = ScriptableObject.CreateInstance<PanelSettings>();
        settings.scaleMode = PanelScaleMode.ConstantPixelSize;
        settings.scale = 1f;
        doc.panelSettings = settings;
        var host = go.AddComponent<TerrainWizardsLayersProbe>();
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

    static string TryType(Func<string> f)
    {
        try { return f(); }
        catch (TargetInvocationException tie) when (tie.InnerException != null)
        {
            return "EX:" + tie.InnerException.GetType().Name;
        }
        catch (Exception e) { return "EX:" + e.GetType().Name; }
    }

    static string FmtV2(Vector2 v) => string.Format(CultureInfo.InvariantCulture, "{0:F2},{1:F2}", v.x, v.y);
    static string C32(Color32 c) => string.Format(CultureInfo.InvariantCulture, "{0},{1},{2},{3}", c.r, c.g, c.b, c.a);

    static object GetField(object target, string name)
    {
        for (var t = target.GetType(); t != null; t = t.BaseType)
        {
            var f = t.GetField(name, BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.DeclaredOnly);
            if (f != null) return f.GetValue(target);
        }
        throw new MissingFieldException(target.GetType().FullName, name);
    }

    static void SetField(object target, string name, object value)
    {
        for (var t = target.GetType(); t != null; t = t.BaseType)
        {
            var f = t.GetField(name, BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.DeclaredOnly);
            if (f != null) { f.SetValue(target, value); return; }
        }
        throw new MissingFieldException(target.GetType().FullName, name);
    }

    static object Invoke(object target, string name, params object[] args)
    {
        for (var t = target.GetType(); t != null; t = t.BaseType)
        {
            var m = t.GetMethod(name, BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.DeclaredOnly);
            if (m != null) return m.Invoke(target, args);
        }
        throw new MissingMethodException(target.GetType().FullName, name);
    }

    IEnumerator Start()
    {
#if UNITY_EDITOR
        try
        {
            RunNonGui();
            SetupGuiFixtures();
        }
        catch (Exception ex)
        {
            Debug.LogException(ex);
            Finish();
            yield break;
        }

        m_PanelRt = new RenderTexture(640, 640, 16, RenderTextureFormat.ARGB32) { name = "PanelRT" };
        m_PanelRt.Create();
        m_Doc.panelSettings.targetTexture = m_PanelRt;
        var container = new IMGUIContainer(RunGuiPass);
        container.style.position = Position.Absolute;
        container.style.left = 0;
        container.style.top = 0;
        container.style.width = 640;
        container.style.height = 640;
        m_Doc.rootVisualElement.Add(container);

        yield return null;
        yield return null;

        var ev = new Event { type = EventType.MouseDown, mousePosition = new Vector2(10, 10), button = 0, clickCount = 1 };
        using (var evt = MouseDownEvent.GetPooled(ev))
        {
            evt.target = container;
            container.SendEvent(evt);
        }
        yield return null;

        // Drive PreviewGUI.Drag2D across MouseDown -> MouseDrag -> MouseDrag+Shift -> MouseUp in its own IMGUIContainer
        // so GetControlID produces the exact same control id on every dispatched event.
        m_Doc.rootVisualElement.Remove(container);
        var dragContainer = new IMGUIContainer(RunDragContainer);
        dragContainer.style.position = Position.Absolute;
        dragContainer.style.left = 0;
        dragContainer.style.top = 0;
        dragContainer.style.width = 200;
        dragContainer.style.height = 200;
        m_Doc.rootVisualElement.Add(dragContainer);
        yield return null;
        for (int stage = 1; stage <= 4; stage++)
        {
            m_DragStage = stage;
            var dev = new Event { type = EventType.MouseDown, mousePosition = new Vector2(50, 50), button = 0, clickCount = 1 };
            using (var devt = MouseDownEvent.GetPooled(dev))
            {
                devt.target = dragContainer;
                dragContainer.SendEvent(devt);
            }
            m_DragStage = 0;
            yield return null;
        }

        CleanupGuiFixtures();
        Finish();
#else
        Finish();
        yield break;
#endif
    }

    void Finish()
    {
        if (m_Done) return;
        m_Done = true;
        if (m_PanelRt != null)
        {
            if (m_Doc != null && m_Doc.panelSettings != null) m_Doc.panelSettings.targetTexture = null;
            m_PanelRt.Release();
            DestroyImmediate(m_PanelRt);
            m_PanelRt = null;
        }
        Directory.CreateDirectory(m_OutDir);
        s_Rows.Add("{\"k\":\"complete\",\"v\":true}");
        File.WriteAllLines(Path.Combine(m_OutDir, "values.jsonl"), s_Rows);
#if UNITY_EDITOR
        if (Application.isBatchMode) EditorApplication.Exit(0);
        else EditorApplication.isPlaying = false;
#endif
    }

#if UNITY_EDITOR
    static Mesh MakeSimpleMesh()
    {
        var m = new Mesh { name = "ProbeMesh" };
        m.vertices = new[] { Vector3.zero, Vector3.right, Vector3.up };
        m.uv = new[] { Vector2.zero, Vector2.right, Vector2.up };
        m.triangles = new[] { 0, 1, 2 };
        m.RecalculateBounds();
        return m;
    }

    static GameObject MakeMeshPrefab(string name, Mesh mesh, Material mat)
    {
        var go = new GameObject(name);
        go.AddComponent<MeshFilter>().sharedMesh = mesh;
        go.AddComponent<MeshRenderer>().sharedMaterial = mat;
        return go;
    }

    static Texture2D MakeSolidTexture(int w, int h, TextureFormat fmt, bool mipChain, TextureWrapMode wrap, Color32 color)
    {
        var tex = new Texture2D(w, h, fmt, mipChain) { wrapMode = wrap };
        var px = new Color32[w * h];
        for (int i = 0; i < px.Length; i++) px[i] = color;
        tex.SetPixels32(px);
        tex.Apply(mipChain, false);
        return tex;
    }

    void RunNonGui()
    {
        // 1. ScriptableWizard defaults, DisplayWizard overloads, null button handling, properties
        {
            var raw = ScriptableObject.CreateInstance<SampleWizard>();
            Row("sw.raw.help", raw.helpString);
            Row("sw.raw.err", raw.errorString);
            Row("sw.raw.createBtn", raw.createButtonName);
            Row("sw.raw.otherBtn", raw.otherButtonName);
            Row("sw.raw.isValid", raw.isValid);
            Row("sw.raw.events", string.Join(",", raw.events));

            raw.helpString = "Helpful";
            raw.errorString = "Broken";
            raw.createButtonName = "Apply";
            raw.otherButtonName = "Reset";
            raw.isValid = false;
            Row("sw.set.vals", raw.helpString + "|" + raw.errorString + "|" + raw.createButtonName + "|" + raw.otherButtonName + "|" + raw.isValid);

            raw.helpString = null;
            raw.errorString = null;
            raw.createButtonName = null;
            raw.otherButtonName = null;
            Row("sw.setNull.vals", (raw.helpString == "") + "|" + (raw.errorString == "") + "|" + (raw.createButtonName == "") + "|" + (raw.otherButtonName == ""));
            DestroyImmediate(raw);

            var w1 = ScriptableWizard.DisplayWizard<SampleWizard>("Title1");
            Row("sw.disp1.title", w1.titleContent.text);
            Row("sw.disp1.btns", w1.createButtonName + "|" + w1.otherButtonName);
            Row("sw.disp1.events", string.Join(",", w1.events));
            w1.Close();

            var w2 = ScriptableWizard.DisplayWizard<SampleWizard>("Title2", "Go");
            Row("sw.disp2.btns", w2.createButtonName + "|" + w2.otherButtonName);
            w2.Close();

            var w3 = ScriptableWizard.DisplayWizard<SampleWizard>("Title3", "Go", "Alt");
            Row("sw.disp3.btns", w3.createButtonName + "|" + w3.otherButtonName);
            w3.Close();

            var w4 = ScriptableWizard.DisplayWizard("Title4", typeof(SampleWizard));
            Row("sw.disp4.type", w4.GetType().Name + "|" + w4.titleContent.text + "|" + w4.createButtonName + "|" + w4.otherButtonName);
            w4.Close();

            var w5 = ScriptableWizard.DisplayWizard("Title5", typeof(SampleWizard), "Run");
            Row("sw.disp5.btns", w5.createButtonName + "|" + w5.otherButtonName);
            w5.Close();

            var w6 = ScriptableWizard.DisplayWizard("Title6", typeof(SampleWizard), null, null);
            Row("sw.disp6.nullBtns", (w6.createButtonName == null) + "|" + (w6.otherButtonName == null));
            w6.Close();

            var nonWiz = ScriptableWizard.DisplayWizard("NonWiz", typeof(ScriptableObject));
            Row("sw.dispNonWiz.isNull", nonWiz == null);
        }

        // 2. TerrainWizard DisplayTerrainWizard singleton reuse, ResetDefaults, terrainData, TerrainDataIsPersistent, FlushHeightmapModification
        {
            var tw1 = TerrainWizard.DisplayTerrainWizard<SampleTerrainWizard>("TW Title 1", "Create1");
            Row("tw.disp1.title", tw1.titleContent.text);
            Row("tw.disp1.btns", tw1.createButtonName + "|" + tw1.otherButtonName);
            Row("tw.disp1.valid", tw1.isValid);
            Row("tw.disp1.err", tw1.errorString);
            Row("tw.disp1.events", string.Join(",", tw1.events));

            tw1.otherButtonName = "Keep?";
            var tw2 = TerrainWizard.DisplayTerrainWizard<SampleTerrainWizard>("TW Title 2", "Create2");
            Row("tw.disp2.same", ReferenceEquals(tw1, tw2));
            Row("tw.disp2.title", tw2.titleContent.text);
            Row("tw.disp2.btns", tw2.createButtonName + "|" + tw2.otherButtonName);

            var tGo = new GameObject("ProbeTerrain");
            var terrain = tGo.AddComponent<Terrain>();
            tw1.ResetDefaults(terrain);
            Row("tw.noTd.valid", tw1.isValid);
            Row("tw.noTd.err", tw1.errorString);
            Row("tw.noTd.tdNull", typeof(TerrainWizard).GetProperty("terrainData", BindingFlags.Instance | BindingFlags.NonPublic).GetValue(tw1) == null);

            var td = new TerrainData();
            terrain.terrainData = td;
            tw1.ResetDefaults(terrain);
            Row("tw.withTd.valid", tw1.isValid);
            Row("tw.withTd.err", tw1.errorString);
            Row("tw.withTd.tdSame", ReferenceEquals(typeof(TerrainWizard).GetProperty("terrainData", BindingFlags.Instance | BindingFlags.NonPublic).GetValue(tw1), td));
            Row("tw.withTd.persistent", (bool)typeof(TerrainWizard).GetProperty("TerrainDataIsPersistent", BindingFlags.Instance | BindingFlags.NonPublic).GetValue(tw1));
            Row("tw.flush", TryType(() => { Invoke(tw1, "FlushHeightmapModification"); return "ok"; }));

            // Persistent TerrainData asset
            var tdAsset = AssetDatabase.LoadAssetAtPath<TerrainData>("Assets/ProbeTerrainData.asset");
            terrain.terrainData = tdAsset;
            Row("tw.assetTd.loaded", tdAsset != null);
            Row("tw.assetTd.persistent", (bool)typeof(TerrainWizard).GetProperty("TerrainDataIsPersistent", BindingFlags.Instance | BindingFlags.NonPublic).GetValue(tw1));
            terrain.terrainData = null;

            tw1.Close();
            DestroyImmediate(td);
            DestroyImmediate(tGo);
        }

        // 3. TerrainDetailMeshWizard
        {
            var mesh = MakeSimpleMesh();
            var mat = new Material(Shader.Find("Hidden/Internal-Colored"));
            var prefab = MakeMeshPrefab("ProbeDetailMeshPrefab", mesh, mat);
            var tGo = new GameObject("ProbeMeshTerrain");
            var terrain = tGo.AddComponent<Terrain>();
            var td = new TerrainData();
            terrain.terrainData = td;

            var mw = TerrainWizard.DisplayTerrainWizard<TerrainDetailMeshWizard>("Add Detail Mesh", "Add");
            Row("dmw.minSize", FmtV2(mw.minSize));
            Row("dmw.init.valid", mw.isValid);
            Row("dmw.init.err", mw.errorString);

            mw.ResetDefaults(terrain, -1);
            Row("dmw.new.valid", mw.isValid);
            Row("dmw.new.errNonEmpty", !string.IsNullOrEmpty(mw.errorString));
            Row("dmw.new.instancing", (bool)GetField(mw, "m_UseInstancing"));
            Row("dmw.new.densityScale", (bool)GetField(mw, "m_UseDensityScaling"));
            Row("dmw.new.renderMode", GetField(mw, "m_RenderMode").ToString());
            Row("dmw.new.seedPos", (int)GetField(mw, "m_NoiseSeed") >= 1);

            SetField(mw, "m_DetailPrefab", prefab);
            SetField(mw, "m_MinWidth", 1.25f);
            SetField(mw, "m_MaxWidth", 2.5f);
            SetField(mw, "m_HoleEdgePadding", 40f);
            SetField(mw, "m_AlignToGround", 50f);
            SetField(mw, "positionJitter", 75f);
            SetField(mw, "m_RenderMode", TerrainDetailMeshRenderMode.Grass);
            SetField(mw, "m_UseInstancing", true);
            Invoke(mw, "OnWizardUpdate");
            Row("dmw.newWithPrefab.valid", mw.isValid);
            Row("dmw.newWithPrefab.notAutoApplied", td.detailPrototypes.Length);

            Invoke(mw, "OnWizardCreate");
            Row("dmw.afterCreate.len", td.detailPrototypes.Length);
            var p0 = td.detailPrototypes[0];
            Row("dmw.afterCreate.p0", string.Format(CultureInfo.InvariantCulture,
                "{0}|{1}|{2}|{3:F2}|{4:F2}|{5:F2}|{6:F2}|{7:F2}",
                p0.usePrototypeMesh, p0.useInstancing, p0.renderMode,
                p0.minWidth, p0.maxWidth, p0.holeEdgePadding, p0.alignToGround, p0.positionJitter));

            // Edit mode (index = 0): non-instanced Grass + auto-apply on OnWizardUpdate + clamping on ResetDefaults
            td.detailPrototypes = new[]
            {
                new DetailPrototype
                {
                    prototype = prefab,
                    usePrototypeMesh = true,
                    useInstancing = false,
                    renderMode = DetailRenderMode.GrassBillboard,
                    holeEdgePadding = 1.5f,
                    alignToGround = -0.2f,
                    positionJitter = 2.0f,
                }
            };
            int billboardErrs = 0;
            Application.LogCallback cb = (msg, _, type) =>
            {
                if (type == LogType.Error && msg.Contains("Detail meshes can't be rendered as billboards"))
                    billboardErrs++;
            };
            Application.logMessageReceived += cb;
            try { mw.ResetDefaults(terrain, 0); }
            finally { Application.logMessageReceived -= cb; }
            Row("dmw.editBillboard.errCount", billboardErrs);
            Row("dmw.editBillboard.mode", GetField(mw, "m_RenderMode").ToString());
            Row("dmw.editBillboard.clampedPct", string.Format(CultureInfo.InvariantCulture, "{0:F1}|{1:F1}|{2:F1}",
                (float)GetField(mw, "m_HoleEdgePadding"), (float)GetField(mw, "m_AlignToGround"), (float)GetField(mw, "positionJitter")));
            Row("dmw.editBillboard.appliedMode", td.detailPrototypes[0].renderMode.ToString());

            SetField(mw, "m_MinWidth", 3.0f);
            SetField(mw, "m_MaxWidth", 4.0f);
            Invoke(mw, "OnWizardUpdate");
            Row("dmw.editAutoApply.widths", string.Format(CultureInfo.InvariantCulture, "{0:F1}|{1:F1}", td.detailPrototypes[0].minWidth, td.detailPrototypes[0].maxWidth));

            mw.Close();
            DestroyImmediate(td);
            DestroyImmediate(tGo);
            DestroyImmediate(prefab);
            DestroyImmediate(mat);
            DestroyImmediate(mesh);
        }

        // 4. TerrainDetailTextureWizard
        {
            var tex = MakeSolidTexture(16, 16, TextureFormat.RGBA32, true, TextureWrapMode.Repeat, new Color32(0, 255, 0, 255));
            var tGo = new GameObject("ProbeTexTerrain");
            var terrain = tGo.AddComponent<Terrain>();
            var td = new TerrainData();
            terrain.terrainData = td;

            var tw = TerrainWizard.DisplayTerrainWizard<TerrainDetailTextureWizard>("Add Grass Texture", "Add");
            Row("dtw.minSize", FmtV2(tw.minSize));

            // Negative & inverted min/max widths/heights clamp in OnWizardUpdate even when terrain == null
            SetField(tw, "m_MinWidth", -2f);
            SetField(tw, "m_MaxWidth", -5f);
            SetField(tw, "m_MinHeight", 3f);
            SetField(tw, "m_MaxHeight", 1f);
            Invoke(tw, "OnWizardUpdate");
            Row("dtw.clamp.vals", string.Format(CultureInfo.InvariantCulture, "{0:F1}|{1:F1}|{2:F1}|{3:F1}|{4}",
                (float)GetField(tw, "m_MinWidth"), (float)GetField(tw, "m_MaxWidth"),
                (float)GetField(tw, "m_MinHeight"), (float)GetField(tw, "m_MaxHeight"), tw.isValid));

            tw.ResetDefaults(terrain, -1);
            Row("dtw.new.valid", tw.isValid);
            Row("dtw.new.errNonEmpty", !string.IsNullOrEmpty(tw.errorString));
            Row("dtw.new.billboard", (bool)GetField(tw, "m_Billboard"));
            Row("dtw.new.densityScale", (bool)GetField(tw, "m_UseDensityScaling"));
            Row("dtw.new.seedPos", (int)GetField(tw, "m_NoiseSeed") >= 1);

            SetField(tw, "m_DetailTexture", tex);
            SetField(tw, "m_Billboard", false);
            SetField(tw, "m_HoleEdgePadding", 25f);
            SetField(tw, "m_AlignToGround", 60f);
            SetField(tw, "m_PositionJitter", 80f);
            Invoke(tw, "OnWizardUpdate");
            Row("dtw.newWithTex.valid", tw.isValid);
            Row("dtw.newWithTex.notAutoApplied", td.detailPrototypes.Length);

            Invoke(tw, "OnWizardCreate");
            Row("dtw.afterCreate.len", td.detailPrototypes.Length);
            var tp0 = td.detailPrototypes[0];
            Row("dtw.afterCreate.p0", string.Format(CultureInfo.InvariantCulture, "{0}|{1}|{2}|{3:F2}|{4:F2}|{5:F2}",
                tp0.usePrototypeMesh, tp0.useInstancing, tp0.renderMode,
                tp0.holeEdgePadding, tp0.alignToGround, tp0.positionJitter));

            // Edit mode (index = 0): flip back to GrassBillboard via OnWizardOtherButton
            tw.ResetDefaults(terrain, 0);
            Row("dtw.edit.billboard", (bool)GetField(tw, "m_Billboard"));
            SetField(tw, "m_Billboard", true);
            Invoke(tw, "OnWizardOtherButton");
            Row("dtw.edit.afterOther", td.detailPrototypes[0].renderMode.ToString());

            tw.Close();
            DestroyImmediate(td);
            DestroyImmediate(tGo);
            DestroyImmediate(tex);
        }

        // 5. TerrainLayerInspector: CreateEditor resolution, HasPreviewGUI, RenderStaticPreview
        {
            var layer = new TerrainLayer();
            var so = new SerializedObject(layer);
            foreach (var propPath in new[] {
                "m_DiffuseTexture", "m_NormalMapTexture", "m_MaskMapTexture",
                "m_TileSize", "m_TileOffset", "m_Specular", "m_Metallic",
                "m_Smoothness", "m_NormalScale", "m_DiffuseRemapMin", "m_DiffuseRemapMax",
                "m_MaskMapRemapMin.x", "m_MaskMapRemapMax.w", "m_SmoothnessSource" })
            {
                var p = so.FindProperty(propPath);
                Row("tl.so." + propPath, p != null ? p.propertyType + "|" + p.type : "<null>");
            }
            var ed = Editor.CreateEditor(layer);
            Row("tli.createEditor.type", ed != null ? ed.GetType().FullName : "<null>");
            Row("tli.hasPreview.valid", ed.HasPreviewGUI());

            // Missing asset path, layer without diffuse, and layer with solid red 32x16 diffuse texture
            Row("tli.staticPreview.missing", ed.RenderStaticPreview("Assets/DoesNotExistLayer.terrainlayer", null, 64, 64) == null);
            Row("tli.staticPreview.noDiffuse", ed.RenderStaticPreview("Assets/ProbeLayerNoDiffuse.terrainlayer", null, 64, 64) == null);

            var prev = ed.RenderStaticPreview("Assets/ProbeLayer.terrainlayer", null, 64, 64);
            Row("tli.staticPreview.nonNull", prev != null);
            if (prev != null)
            {
                Row("tli.staticPreview.size", prev.width + "x" + prev.height + "|" + prev.format + "|" + prev.mipmapCount);
                var c = prev.GetPixel(prev.width / 2, prev.height / 2);
                Row("tli.staticPreview.pixel", C32((Color32)c));
                DestroyImmediate(prev);
            }

            DestroyImmediate(layer);
            Row("tli.hasPreview.destroyedTarget", ed.HasPreviewGUI());
            DestroyImmediate(ed);
        }

        // 6. TerrainToolShortcutContext
        {
            var tiType = typeof(TerrainWizard).Assembly.GetType("UnityEditor.TerrainInspector");
            var activeField = tiType.GetField("s_activeTerrainInspector", BindingFlags.Static | BindingFlags.NonPublic | BindingFlags.Public);
            int prevActive = (int)activeField.GetValue(null);
            try
            {
                var ctor = typeof(TerrainToolShortcutContext).GetConstructor(BindingFlags.Instance | BindingFlags.NonPublic | BindingFlags.Public, null, new[] { tiType }, null);
                var ctxNull = (TerrainToolShortcutContext)ctor.Invoke(new object[] { null });
                var teProp = typeof(TerrainToolShortcutContext).GetProperty("terrainEditor", BindingFlags.Instance | BindingFlags.NonPublic | BindingFlags.Public);
                Row("tsc.null.editorNull", teProp.GetValue(ctxNull) == null);

                activeField.SetValue(null, 0);
                Row("tsc.null.activeWhen0", ((IShortcutContext)ctxNull).active);
                activeField.SetValue(null, 12345);
                Row("tsc.null.activeWhenNon0", TryType(() => ((IShortcutContext)ctxNull).active.ToString()));
                Row("tsc.null.selectPaint", TryType(() => { ctxNull.SelectPaintTool<DummyPaintTool>(); return "ok"; }));
                Row("tsc.null.selectOverlay", TryType(() => { ctxNull.SelectPaintToolWithOverlays<DummyOverlayTool>(); return "ok"; }));

                var ti = ScriptableObject.CreateInstance(tiType);
                var ctx = (TerrainToolShortcutContext)ctor.Invoke(new object[] { ti });
                Row("tsc.ti.editorSame", ReferenceEquals(teProp.GetValue(ctx), ti));
                activeField.SetValue(null, 0);
                Row("tsc.ti.active0", ((IShortcutContext)ctx).active);
                activeField.SetValue(null, ti.GetInstanceID());
                Row("tsc.ti.activeSelf", ((IShortcutContext)ctx).active);
                activeField.SetValue(null, ti.GetInstanceID() + 1);
                Row("tsc.ti.activeOther", ((IShortcutContext)ctx).active);
                DestroyImmediate(ti);
            }
            finally
            {
                activeField.SetValue(null, prevActive);
            }
        }
    }

    void SetupGuiFixtures()
    {
        m_GuiMesh = MakeSimpleMesh();
        m_GuiMat = new Material(Shader.Find("Hidden/Internal-Colored"));
        m_GuiMeshPrefab = MakeMeshPrefab("GuiDetailPrefab", m_GuiMesh, m_GuiMat);
        m_GuiTexRgba = MakeSolidTexture(16, 16, TextureFormat.RGBA32, true, TextureWrapMode.Repeat, new Color32(0, 255, 0, 255));
        m_GuiTexRgb = MakeSolidTexture(16, 16, TextureFormat.RGB24, false, TextureWrapMode.Clamp, new Color32(0, 0, 255, 255));
        m_GuiNormalTex = MakeSolidTexture(16, 16, TextureFormat.RGBA32, true, TextureWrapMode.Repeat, new Color32(128, 128, 255, 255));
        m_GuiMaskTex = MakeSolidTexture(16, 16, TextureFormat.RGBA32, true, TextureWrapMode.Repeat, new Color32(255, 255, 255, 255));

        var go = new GameObject("GuiTerrain");
        m_GuiTerrain = go.AddComponent<Terrain>();
        m_GuiTd = new TerrainData();
        m_GuiTerrain.terrainData = m_GuiTd;

        m_GuiLayer = new TerrainLayer
        {
            diffuseTexture = m_GuiTexRgba,
            normalMapTexture = m_GuiNormalTex,
            maskMapTexture = m_GuiMaskTex,
            smoothnessSource = TerrainLayerSmoothnessSource.DiffuseAlphaChannel,
        };
        m_GuiCustomUi = new TestLayerCustomUI { returnValue = true };

        m_GuiWizard = ScriptableWizard.DisplayWizard<SampleWizard>("GuiWiz", "Create", "Other");
        m_GuiWizard.helpString = "Wizard help text";
        m_GuiWizard.errorString = "Wizard error text";

        m_GuiMeshWiz = TerrainWizard.DisplayTerrainWizard<TerrainDetailMeshWizard>("GuiMeshWiz", "Add");
        m_GuiMeshWiz.ResetDefaults(m_GuiTerrain, -1);
        SetField(m_GuiMeshWiz, "m_DetailPrefab", m_GuiMeshPrefab);

        m_GuiTexWiz = TerrainWizard.DisplayTerrainWizard<TerrainDetailTextureWizard>("GuiTexWiz", "Add");
        m_GuiTexWiz.ResetDefaults(m_GuiTerrain, -1);
        SetField(m_GuiTexWiz, "m_DetailTexture", m_GuiTexRgba);
    }

    void RunGuiPass()
    {
        var evt = Event.current.type;
        if (evt == EventType.Layout && !m_LayoutDone)
        {
            m_LayoutDone = true;
            RecordGui("layout");
        }
        else if (evt == EventType.MouseDown && m_LayoutDone && !m_RepaintDone)
        {
            m_RepaintDone = true;
            RecordGui("mouseDown");
            var prev = Event.current;
            try
            {
                Event.current = new Event { type = EventType.Repaint };
                Row("gui.repaint.onPreviewGui", TryType(() =>
                {
                    m_GuiLayerEd.OnPreviewGUI(new Rect(0, 0, 128, 128), GUIStyle.none);
                    return "ok";
                }));
                var previewGuiType = typeof(Editor).Assembly.GetType("PreviewGUI");
                var beginSv = previewGuiType.GetMethod("BeginScrollView", BindingFlags.Static | BindingFlags.NonPublic | BindingFlags.Public);
                var endSv = previewGuiType.GetMethod("EndScrollView", BindingFlags.Static | BindingFlags.NonPublic | BindingFlags.Public);
                beginSv.Invoke(null, new object[] { new Rect(0, 0, 100, 100), new Vector2(5f, 7f), new Rect(0, 0, 60, 60), (GUIStyle)"PreHorizontalScrollbar", (GUIStyle)"PreHorizontalScrollbarThumb" });
                Row("gui.repaint.svFit", FmtV2((Vector2)endSv.Invoke(null, null)));
                beginSv.Invoke(null, new object[] { new Rect(0, 0, 50, 50), new Vector2(5f, 7f), new Rect(0, 0, 200, 200), (GUIStyle)"PreHorizontalScrollbar", (GUIStyle)"PreHorizontalScrollbarThumb" });
                Row("gui.repaint.svOverflow", FmtV2((Vector2)endSv.Invoke(null, null)));
                Event.current = new Event { type = EventType.Used };
                beginSv.Invoke(null, new object[] { new Rect(0, 0, 100, 100), new Vector2(5f, 7f), new Rect(0, 0, 60, 60), (GUIStyle)"PreHorizontalScrollbar", (GUIStyle)"PreHorizontalScrollbarThumb" });
                Row("gui.used.svFit", FmtV2((Vector2)endSv.Invoke(null, null)));
            }
            finally
            {
                Event.current = prev;
            }
        }
    }

    void RunDragContainer()
    {
        if (m_DragStage == 0 || Event.current.type != EventType.MouseDown) return;
        var previewGuiType = typeof(Editor).Assembly.GetType("PreviewGUI");
        var drag2D = previewGuiType.GetMethod("Drag2D", BindingFlags.Static | BindingFlags.Public);
        var wide = new Rect(0, 0, 140, 140);
        var narrow = new Rect(0, 0, 40, 140);
        var prev = Event.current;
        try
        {
            if (m_DragStage == 1)
            {
                // Narrow rect (width <= 50) ignores MouseDown; wide rect captures hotControl & uses event
                GUIUtility.hotControl = 0;
                Event.current = new Event { type = EventType.MouseDown, mousePosition = new Vector2(10, 10) };
                m_DragPos = (Vector2)drag2D.Invoke(null, new object[] { m_DragPos, narrow });
                Row("previewGui.drag.narrowHot", GUIUtility.hotControl);

                Event.current = new Event { type = EventType.MouseDown, mousePosition = new Vector2(50, 50) };
                m_DragPos = (Vector2)drag2D.Invoke(null, new object[] { m_DragPos, wide });
                Row("previewGui.drag.downUsed", (GUIUtility.hotControl != 0) + "|" + Event.current.type);
            }
            else if (m_DragStage == 2)
            {
                // Allocate the same dummy narrow ID first so wide gets the exact same control id as stage 1
                Event.current = new Event { type = EventType.Layout };
                drag2D.Invoke(null, new object[] { m_DragPos, narrow });
                Event.current = new Event { type = EventType.MouseDrag, mousePosition = new Vector2(60, 55), delta = new Vector2(10, 5) };
                GUI.changed = false;
                m_DragPos = (Vector2)drag2D.Invoke(null, new object[] { m_DragPos, wide });
                Row("previewGui.drag.move", FmtV2(m_DragPos) + "|" + Event.current.type + "|" + GUI.changed);
            }
            else if (m_DragStage == 3)
            {
                Event.current = new Event { type = EventType.Layout };
                drag2D.Invoke(null, new object[] { m_DragPos, narrow });
                Event.current = new Event { type = EventType.MouseDrag, mousePosition = new Vector2(70, 60), delta = new Vector2(10, 5), modifiers = EventModifiers.Shift };
                GUI.changed = false;
                m_DragPos = (Vector2)drag2D.Invoke(null, new object[] { m_DragPos, wide });
                Row("previewGui.drag.moveShift", FmtV2(m_DragPos) + "|" + Event.current.type + "|" + GUI.changed);
            }
            else if (m_DragStage == 4)
            {
                Event.current = new Event { type = EventType.Layout };
                drag2D.Invoke(null, new object[] { m_DragPos, narrow });
                Event.current = new Event { type = EventType.MouseUp, mousePosition = new Vector2(70, 60) };
                m_DragPos = (Vector2)drag2D.Invoke(null, new object[] { m_DragPos, wide });
                Row("previewGui.drag.upHot", GUIUtility.hotControl);
            }
        }
        finally
        {
            Event.current = prev;
        }
    }

    void RecordGui(string pass)
    {
        // 1. ScriptableWizard.OnGUI (with modified=true triggering InvokeWizardUpdate)
        m_GuiWizard.events.Clear();
        m_GuiWizard.forceModified = true;
        Row("gui." + pass + ".swOnGui", TryType(() => { Invoke(m_GuiWizard, "OnGUI"); return "ok"; }));
        Row("gui." + pass + ".swEvents", string.Join(",", m_GuiWizard.events));
        var insp = GetField(m_GuiWizard, "m_Inspector") as Editor;
        Row("gui." + pass + ".swInspector", (insp != null) + "|" + (insp != null ? insp.hideFlags.ToString() : ""));

        // 2. TerrainDetailMeshWizard.DrawWizardGUI (instanced=true and instanced=false)
        SetField(m_GuiMeshWiz, "m_UseInstancing", true);
        Row("gui." + pass + ".dmwInst", TryType(() => ((bool)Invoke(m_GuiMeshWiz, "DrawWizardGUI")).ToString()));
        SetField(m_GuiMeshWiz, "m_UseInstancing", false);
        Row("gui." + pass + ".dmwNonInst", TryType(() => ((bool)Invoke(m_GuiMeshWiz, "DrawWizardGUI")).ToString()));

        // 3. TerrainDetailTextureWizard.DrawWizardGUI
        Row("gui." + pass + ".dtw", TryType(() => ((bool)Invoke(m_GuiTexWiz, "DrawWizardGUI")).ToString()));

        // 4. TerrainLayerUtility.ShowTerrainLayerGUI: frame 1 binds customUI after DrawFoldoutInspector,
        //    frame 2 invokes customUI (returnValue=true short-circuits), frame 3 returnValue=false falls through,
        //    frame 4 customGUI=null clears customUI.
        UnityEditorInternal.InternalEditorUtility.SetIsInspectorExpanded(m_GuiLayer, true);
        if (m_GuiLayerEd != null) { DestroyImmediate(m_GuiLayerEd); m_GuiLayerEd = null; }
        m_GuiCustomUi.callCount = 0;
        m_GuiCustomUi.returnValue = true;

        TerrainLayerUtility.ShowTerrainLayerGUI(m_GuiTerrain, m_GuiLayer, ref m_GuiLayerEd, m_GuiCustomUi);
        Row("gui." + pass + ".show1", (m_GuiLayerEd != null ? m_GuiLayerEd.GetType().Name : "<null>") + "|" + m_GuiCustomUi.callCount);

        TerrainLayerUtility.ShowTerrainLayerGUI(m_GuiTerrain, m_GuiLayer, ref m_GuiLayerEd, m_GuiCustomUi);
        Row("gui." + pass + ".show2", m_GuiCustomUi.callCount + "|" + ReferenceEquals(m_GuiCustomUi.lastLayer, m_GuiLayer) + "|" + ReferenceEquals(m_GuiCustomUi.lastTerrain, m_GuiTerrain));

        m_GuiCustomUi.returnValue = false;
        SetField(m_GuiLayerEd, "m_ShowMaskRemap", true);
        m_GuiLayer.smoothnessSource = TerrainLayerSmoothnessSource.Constant;
        TerrainLayerUtility.ShowTerrainLayerGUI(m_GuiTerrain, m_GuiLayer, ref m_GuiLayerEd, m_GuiCustomUi);
        Row("gui." + pass + ".show3", m_GuiCustomUi.callCount);

        TerrainLayerUtility.ShowTerrainLayerGUI(m_GuiTerrain, m_GuiLayer, ref m_GuiLayerEd, null);
        Row("gui." + pass + ".show4", m_GuiCustomUi.callCount);

        // Diffuse without alpha + null normal/mask path
        m_GuiLayer.diffuseTexture = m_GuiTexRgb;
        m_GuiLayer.normalMapTexture = null;
        m_GuiLayer.maskMapTexture = null;
        TerrainLayerUtility.ShowTerrainLayerGUI(m_GuiTerrain, m_GuiLayer, ref m_GuiLayerEd, null);
        Row("gui." + pass + ".show5.noAlpha", m_GuiCustomUi.callCount);

        // Restore diffuse for OnPreviewGUI
        m_GuiLayer.diffuseTexture = m_GuiTexRgba;
        m_GuiLayer.normalMapTexture = m_GuiNormalTex;
        m_GuiLayer.maskMapTexture = m_GuiMaskTex;
        m_GuiLayer.smoothnessSource = TerrainLayerSmoothnessSource.DiffuseAlphaChannel;

        // 5. TerrainLayerInspector.OnPreviewGUI & PreviewGUI.CycleButton
        Row("gui." + pass + ".onPreviewGui", TryType(() =>
        {
            m_GuiLayerEd.OnPreviewGUI(new Rect(0, 0, 128, 128), GUIStyle.none);
            return "ok";
        }));
        var previewGuiType = typeof(Editor).Assembly.GetType("PreviewGUI");
        var cycleMethod = previewGuiType.GetMethod("CycleButton", BindingFlags.Static | BindingFlags.Public);
        int cyc = (int)cycleMethod.Invoke(null, new object[] { 0, new[] { new GUIContent("A"), new GUIContent("B") } });
        Row("gui." + pass + ".cycleBtn", cyc);

        if (pass == "layout")
        {
            var beginSv = previewGuiType.GetMethod("BeginScrollView", BindingFlags.Static | BindingFlags.NonPublic | BindingFlags.Public);
            var endSv = previewGuiType.GetMethod("EndScrollView", BindingFlags.Static | BindingFlags.NonPublic | BindingFlags.Public);
            beginSv.Invoke(null, new object[] { new Rect(0, 0, 100, 100), new Vector2(5f, 7f), new Rect(0, 0, 60, 60), (GUIStyle)"PreHorizontalScrollbar", (GUIStyle)"PreHorizontalScrollbarThumb" });
            Row("gui.layout.svFit", FmtV2((Vector2)endSv.Invoke(null, null)));
            beginSv.Invoke(null, new object[] { new Rect(0, 0, 50, 50), new Vector2(5f, 7f), new Rect(0, 0, 200, 200), (GUIStyle)"PreHorizontalScrollbar", (GUIStyle)"PreHorizontalScrollbarThumb" });
            Row("gui.layout.svOverflow", FmtV2((Vector2)endSv.Invoke(null, null)));
        }
    }

    void CleanupGuiFixtures()
    {
        if (m_GuiWizard != null)
        {
            var insp = GetField(m_GuiWizard, "m_Inspector") as Editor;
            m_GuiWizard.Close();
            Row("gui.wizardClose.inspectorDestroyed", insp == null);
        }
        if (m_GuiMeshWiz != null) m_GuiMeshWiz.Close();
        if (m_GuiTexWiz != null) m_GuiTexWiz.Close();
        if (m_GuiLayerEd != null) DestroyImmediate(m_GuiLayerEd);
        if (m_GuiLayer != null) DestroyImmediate(m_GuiLayer);
        if (m_GuiTd != null) DestroyImmediate(m_GuiTd);
        if (m_GuiTerrain != null) DestroyImmediate(m_GuiTerrain.gameObject);
        if (m_GuiMeshPrefab != null) DestroyImmediate(m_GuiMeshPrefab);
        if (m_GuiMat != null) DestroyImmediate(m_GuiMat);
        if (m_GuiMesh != null) DestroyImmediate(m_GuiMesh);
        if (m_GuiTexRgba != null) DestroyImmediate(m_GuiTexRgba);
        if (m_GuiTexRgb != null) DestroyImmediate(m_GuiTexRgb);
        if (m_GuiNormalTex != null) DestroyImmediate(m_GuiNormalTex);
        if (m_GuiMaskTex != null) DestroyImmediate(m_GuiMaskTex);
    }
#endif
}
