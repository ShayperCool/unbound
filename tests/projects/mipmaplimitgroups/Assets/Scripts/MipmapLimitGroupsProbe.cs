using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;
using UnityEditor;
using UnityEngine;

/// <summary>
/// Measures TextureMipmapLimitGroups, QualitySettings.Get/SetTextureMipmapLimitSettings,
/// MipmapLimitDescriptor constructors, and per-group GPU mip sampling on Texture2D and
/// Texture2DArray in Editor Play mode.
/// </summary>
public sealed class MipmapLimitGroupsProbe : MonoBehaviour
{
    const int Cell = 64;
    static readonly Color32[] Palette =
    {
        new Color32(255, 0, 0, 255),
        new Color32(0, 255, 0, 255),
        new Color32(0, 0, 255, 255),
        new Color32(255, 255, 0, 255),
        new Color32(255, 0, 255, 255),
        new Color32(0, 255, 255, 255),
        new Color32(255, 128, 0, 255),
    };

    readonly List<string> m_Lines = new List<string>();
    string m_Directory;

    struct Case
    {
        public string Name;
        public Texture Texture;
        public Material Material;
    }

    readonly List<Case> m_Cases = new List<Case>();
    Camera m_Camera;
    RenderTexture m_Target;
    Texture2D m_Readback;

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void StartProbe()
    {
        var dir = Environment.GetEnvironmentVariable("MIPMAP_LIMIT_GROUPS_OUT");
        if (string.IsNullOrEmpty(dir)) return;
        var probe = new GameObject("MipmapLimitGroupsProbe").AddComponent<MipmapLimitGroupsProbe>();
        probe.m_Directory = dir;
    }

    void Add(string key, object value)
    {
        string json = value is string s ? "\"" + s.Replace("\\", "\\\\").Replace("\"", "\\\"") + "\""
            : value is bool b ? (b ? "true" : "false")
            : Convert.ToString(value, CultureInfo.InvariantCulture);
        m_Lines.Add("{\"k\": \"" + key + "\", \"v\": " + json + "}");
    }

    static string CatchType(Action action)
    {
        try { action(); return "none"; }
        catch (Exception e) { return e.GetType().Name; }
    }

    static Mesh Quad(float x0)
    {
        var m = new Mesh();
        m.vertices = new[] { new Vector3(x0, 0, 0), new Vector3(x0 + Cell, 0, 0), new Vector3(x0 + Cell, Cell, 0), new Vector3(x0, Cell, 0) };
        m.uv = new[] { new Vector2(0, 0), new Vector2(1, 0), new Vector2(1, 1), new Vector2(0, 1) };
        m.triangles = new[] { 0, 2, 1, 0, 3, 2 };
        return m;
    }

    static Texture2D MakeTex2D(MipmapLimitDescriptor desc, bool lockUnreadable = false)
    {
        var t = new Texture2D(64, 64, TextureFormat.RGBA32, -1, false, false, desc);
        for (int mip = 0; mip < t.mipmapCount; mip++)
        {
            int s = Mathf.Max(1, 64 >> mip);
            t.SetPixels32(Enumerable.Repeat(Palette[mip], s * s).ToArray(), mip);
        }
        t.filterMode = FilterMode.Point;
        t.Apply(false, lockUnreadable);
        return t;
    }

    static Texture2DArray MakeTexArray(MipmapLimitDescriptor desc)
    {
        var a = new Texture2DArray(64, 64, 2, TextureFormat.RGBA32, -1, false, false, desc);
        for (int mip = 0; mip < a.mipmapCount; mip++)
        {
            int s = Mathf.Max(1, 64 >> mip);
            var px = Enumerable.Repeat(Palette[mip], s * s).ToArray();
            a.SetPixels32(px, 0, mip);
            a.SetPixels32(px, 1, mip);
        }
        a.filterMode = FilterMode.Point;
        a.Apply(false, false);
        return a;
    }

    void AddCase(string name, Texture texture, bool array = false)
    {
        var mat = new Material(Shader.Find(array ? "Probe/Array" : "Probe/Tex"));
        mat.SetTexture(array ? "_Tex" : "_MainTex", texture);
        m_Cases.Add(new Case { Name = name, Texture = texture, Material = mat });
    }

    void Start()
    {
        // Initial serialized groups and settings on starting level 1 (Low).
        Add("init.groups", string.Join(",", TextureMipmapLimitGroups.GetGroups()));
        Add("init.hasUI", TextureMipmapLimitGroups.HasGroup("UI"));
        Add("init.hasMissing", TextureMipmapLimitGroups.HasGroup("Missing"));
        var uiS = QualitySettings.GetTextureMipmapLimitSettings("UI");
        var envS = QualitySettings.GetTextureMipmapLimitSettings("Env");
        Add("init.ui", (int)uiS.limitBiasMode + "," + uiS.limitBias);
        Add("init.env", (int)envS.limitBiasMode + "," + envS.limitBias);

        // Validation exceptions.
        Add("validation.createEmpty", CatchType(() => TextureMipmapLimitGroups.CreateGroup("")));
        Add("validation.createDup", CatchType(() => TextureMipmapLimitGroups.CreateGroup("UI")));
        Add("validation.removeMissing", CatchType(() => TextureMipmapLimitGroups.RemoveGroup("Missing")));
        Add("validation.getMissing", CatchType(() => QualitySettings.GetTextureMipmapLimitSettings("Missing")));
        Add("validation.setMissing", CatchType(() => QualitySettings.SetTextureMipmapLimitSettings("Missing", default)));

        // Textures exercising each descriptor path.
        var uiTex = MakeTex2D(new MipmapLimitDescriptor(true, "UI"));
        var envTex = MakeTex2D(new MipmapLimitDescriptor(true, "Env"));
        var ungroupedTex = MakeTex2D(new MipmapLimitDescriptor(true, null));
        var ignoredTex = MakeTex2D(new MipmapLimitDescriptor(false, "UI"));
        var unknownTex = MakeTex2D(new MipmapLimitDescriptor(true, "Dynamic"));
        var lockedUiTex = MakeTex2D(new MipmapLimitDescriptor(true, "UI"), lockUnreadable: true);
        var arrEnv = MakeTexArray(new MipmapLimitDescriptor(true, "Env"));
        var importedPngUi = Resources.Load<Texture2D>("pngUI");
        var serializedAssetEnv = Resources.Load<Texture2D>("assetEnv");

        Add("meta.groups",
            (uiTex.mipmapLimitGroup ?? "<null>") + "|" +
            (envTex.mipmapLimitGroup ?? "<null>") + "|" +
            (ungroupedTex.mipmapLimitGroup ?? "<null>") + "|" +
            (ignoredTex.mipmapLimitGroup ?? "<null>") + "|" +
            (unknownTex.mipmapLimitGroup ?? "<null>") + "|" +
            (arrEnv.mipmapLimitGroup ?? "<null>") + "|" +
            (importedPngUi != null ? (importedPngUi.mipmapLimitGroup ?? "<null>") : "<missing>") + "|" +
            (serializedAssetEnv != null ? (serializedAssetEnv.mipmapLimitGroup ?? "<null>") : "<missing>"));

        AddCase("ui", uiTex);
        AddCase("env", envTex);
        AddCase("ungrouped", ungroupedTex);
        AddCase("ignored", ignoredTex);
        AddCase("unknown", unknownTex);
        AddCase("lockedUi", lockedUiTex);
        AddCase("arrayEnv", arrEnv, array: true);
        AddCase("pngUI", importedPngUi);
        AddCase("assetEnv", serializedAssetEnv);

        int width = Cell * m_Cases.Count;
        var camGo = new GameObject("ProbeCamera");
        camGo.transform.position = new Vector3(width / 2f, Cell / 2f, -10);
        m_Camera = camGo.AddComponent<Camera>();
        m_Camera.orthographic = true;
        m_Camera.orthographicSize = Cell / 2f;
        m_Camera.clearFlags = CameraClearFlags.SolidColor;
        m_Camera.backgroundColor = Color.black;
        m_Camera.nearClipPlane = 1;
        m_Camera.farClipPlane = 20;
        m_Target = new RenderTexture(width, Cell, 24, RenderTextureFormat.ARGB32, RenderTextureReadWrite.Linear);
        m_Camera.targetTexture = m_Target;
        m_Camera.aspect = (float)width / Cell;
        m_Readback = new Texture2D(width, Cell, TextureFormat.RGBA32, false, true);
        for (int i = 0; i < m_Cases.Count; i++)
        {
            var go = new GameObject("Quad " + m_Cases[i].Name);
            go.AddComponent<MeshFilter>().sharedMesh = Quad(i * Cell);
            go.AddComponent<MeshRenderer>().sharedMaterial = m_Cases[i].Material;
        }

        Step("start");

        QualitySettings.SetQualityLevel(0);
        Step("level0");

        QualitySettings.globalTextureMipmapLimit = 3;
        Step("global3");

        QualitySettings.SetTextureMipmapLimitSettings("Env", new TextureMipmapLimitSettings
        {
            limitBiasMode = TextureMipmapLimitBiasMode.OffsetGlobalLimit,
            limitBias = -5,
        });
        Step("envNegClamp");

        QualitySettings.SetTextureMipmapLimitSettings("UI", new TextureMipmapLimitSettings
        {
            limitBiasMode = TextureMipmapLimitBiasMode.OverrideGlobalLimit,
            limitBias = 2,
        });
        Step("uiOverride2");

        TextureMipmapLimitGroups.CreateGroup("Dynamic");
        QualitySettings.SetTextureMipmapLimitSettings("Dynamic", new TextureMipmapLimitSettings
        {
            limitBiasMode = TextureMipmapLimitBiasMode.OverrideGlobalLimit,
            limitBias = 1,
        });
        Add("dynamic.groups", string.Join(",", TextureMipmapLimitGroups.GetGroups()));
        Step("dynamicCreated");

        TextureMipmapLimitGroups.RemoveGroup("UI");
        Add("removed.groups", string.Join(",", TextureMipmapLimitGroups.GetGroups()));
        Add("removed.uiGroupProp", uiTex.mipmapLimitGroup ?? "<null>");
        Step("uiRemoved");

        Add("complete", true);
        Directory.CreateDirectory(m_Directory);
        File.WriteAllLines(Path.Combine(m_Directory, "values.jsonl"), m_Lines);
        EditorApplication.Exit(0);
    }

    static string Hex(Color32 c) => $"{c.r:x2}{c.g:x2}{c.b:x2}";

    void Step(string label)
    {
        m_Camera.Render();
        var prev = RenderTexture.active;
        RenderTexture.active = m_Target;
        m_Readback.ReadPixels(new Rect(0, 0, m_Target.width, m_Target.height), 0, 0);
        m_Readback.Apply(false);
        RenderTexture.active = prev;

        var pixels = m_Readback.GetPixels32();
        for (int i = 0; i < m_Cases.Count; i++)
        {
            var c = m_Cases[i];
            int active = c.Texture is Texture2D t2d ? t2d.activeMipmapLimit : ((Texture2DArray)c.Texture).activeMipmapLimit;
            var sampled = new List<string>();
            for (int y = 0; y < 2; y++)
                for (int x = 0; x < 8; x++)
                    sampled.Add(Hex(pixels[y * m_Target.width + i * Cell + x]));
            string px = sampled.Distinct().Count() == 1 ? sampled[0] : string.Join(" ", sampled);
            Add(label + "." + c.Name, active + ":" + px);
        }
    }
}
