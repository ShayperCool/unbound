using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Text;
using UnityEngine;
using UnityEngine.UIElements;
#if UNITY_EDITOR
using UnityEditor;
using UnityEditorInternal;
#endif

public class SpriteEditorUtilsProbe : MonoBehaviour
{
    static bool s_Booted;
    int m_Frame;
    bool m_Done;

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Boot()
    {
        if (s_Booted) return;
        s_Booted = true;
        if (string.IsNullOrEmpty(Environment.GetEnvironmentVariable("SPRITE_EDITOR_UTILS_OUT")))
            return;
        var go = new GameObject("SpriteEditorUtilsProbe");
        DontDestroyOnLoad(go);
        go.AddComponent<SpriteEditorUtilsProbe>();
    }

    void Update()
    {
        if (m_Done) return;
        if (m_Frame++ < 2) return;
        m_Done = true;
#if UNITY_EDITOR
        Run();
#endif
    }

    static readonly List<string> s_Rows = new List<string>();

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

    static string TryType(Func<string> fn)
    {
        try { return fn(); }
        catch (TargetInvocationException tie) when (tie.InnerException != null)
        {
            return "EX:" + tie.InnerException.GetType().Name;
        }
        catch (Exception e) { return "EX:" + e.GetType().Name; }
    }

    static string Rects(Rect[] rects)
    {
        if (rects == null) return "<null>";
        var sb = new StringBuilder();
        sb.Append(rects.Length).Append(':');
        for (int i = 0; i < rects.Length; i++)
        {
            if (i > 0) sb.Append(';');
            var r = rects[i];
            sb.AppendFormat(CultureInfo.InvariantCulture, "({0:0.###},{1:0.###},{2:0.###},{3:0.###})", r.x, r.y, r.width, r.height);
        }
        return sb.ToString();
    }

    static string C32(Color32 c) => string.Format(CultureInfo.InvariantCulture, "{0},{1},{2},{3}", c.r, c.g, c.b, c.a);

    static string V4(Vector4 v) => string.Format(CultureInfo.InvariantCulture, "({0:0.####},{1:0.####},{2:0.####},{3:0.####})", v.x, v.y, v.z, v.w);

    static Texture2D MakeClear(int w, int h, bool mipChain = false, bool linear = false)
    {
        var tex = new Texture2D(w, h, TextureFormat.RGBA32, mipChain, linear);
        var clear = new Color32[w * h];
        tex.SetPixels32(clear);
        tex.Apply(mipChain, false);
        return tex;
    }

    static void FillRect(Texture2D tex, int x0, int y0, int rw, int rh, Color32 color)
    {
        for (int y = y0; y < y0 + rh; y++)
            for (int x = x0; x < x0 + rw; x++)
                tex.SetPixel(x, y, color);
    }

    static Texture2D MakeQuadrants(int w, int h, bool mipChain = false)
    {
        var tex = new Texture2D(w, h, TextureFormat.RGBA32, mipChain, false);
        tex.filterMode = FilterMode.Point;
        tex.wrapMode = TextureWrapMode.Clamp;
        int hw = w / 2, hh = h / 2;
        FillRect(tex, 0, 0, hw, hh, new Color32(255, 0, 0, 255));       // BL = Red
        FillRect(tex, hw, 0, w - hw, hh, new Color32(0, 255, 0, 255)); // BR = Green
        FillRect(tex, 0, hh, hw, h - hh, new Color32(0, 0, 255, 255)); // TL = Blue
        FillRect(tex, hw, hh, w - hw, h - hh, new Color32(255, 255, 0, 255)); // TR = Yellow
        tex.Apply(mipChain, false);
        return tex;
    }

    static string SampleQuadrants(Texture2D tex)
    {
        if (tex == null) return "<null>";
        int w = tex.width, h = tex.height;
        Color32 bl = tex.GetPixel(w / 4, h / 4);
        Color32 br = tex.GetPixel(3 * w / 4, h / 4);
        Color32 tl = tex.GetPixel(w / 4, 3 * h / 4);
        Color32 tr = tex.GetPixel(3 * w / 4, 3 * h / 4);
        return $"BL={C32(bl)}|BR={C32(br)}|TL={C32(tl)}|TR={C32(tr)}";
    }

#if UNITY_EDITOR
    static void Run()
    {
        string outDir = Environment.GetEnvironmentVariable("SPRITE_EDITOR_UTILS_OUT");
        if (string.IsNullOrEmpty(outDir)) return;

        try
        {
            const string singlePath = "Assets/Sprites/ProbeSingleSprite.png";
            const string multiPath = "Assets/Sprites/ProbeMultiSprite.png";
            const string defaultPath = "Assets/Sprites/ProbeDefaultTex.png";
            RecordInternalSpriteUtility(singlePath, multiPath);
            RecordPreviewHelpers();
            RecordSpriteUtilityWindow();
            RecordTextureUtil(singlePath);
            RecordSavedRenderTargetAndBlitMaterial();
            RecordSpriteUtility(singlePath, multiPath, defaultPath);
            RecordSpriteInspector(singlePath, multiPath);

            s_Rows.Add("{\"k\":\"complete\",\"v\":true}");
        }
        catch (Exception e)
        {
            var inner = e is TargetInvocationException tie && tie.InnerException != null ? tie.InnerException : e;
            Row("run.exception", inner.GetType().FullName + ":" + inner.Message);
        }
        finally
        {
            Directory.CreateDirectory(outDir);
            File.WriteAllText(Path.Combine(outDir, "values.jsonl"), string.Join("\n", s_Rows) + "\n");
            if (Application.isBatchMode) EditorApplication.Exit(0);
            else Application.Quit();
        }
    }

    static void RecordInternalSpriteUtility(string singlePath, string multiPath)
    {
        var inst = new InternalSpriteUtility();
        Row("isu.ctor", inst.GetType().FullName);

        // Null texture
        Row("isu.grid5.null", TryType(() => Rects(InternalSpriteUtility.GenerateGridSpriteRectangles(null, Vector2.zero, new Vector2(8, 8), Vector2.zero, false))));
        Row("isu.grid4.null", TryType(() => Rects(InternalSpriteUtility.GenerateGridSpriteRectangles(null, Vector2.zero, new Vector2(8, 8), Vector2.zero))));
        Row("isu.auto.null", TryType(() => Rects(InternalSpriteUtility.GenerateAutomaticSpriteRectangles(null, 4, 0))));

        // Grid tests on 16x16 with 2 occupied 8x8 cells (top-left y=8..15 x=0..7 and bottom-right y=0..7 x=8..15)
        var gridTex = MakeClear(16, 16);
        FillRect(gridTex, 2, 10, 4, 4, new Color32(255, 255, 255, 255)); // top-left quadrant
        FillRect(gridTex, 10, 2, 4, 4, new Color32(255, 255, 255, 1));  // bottom-right quadrant, alpha=1!
        gridTex.Apply(false, false);

        Row("isu.grid.keepFalse", Rects(InternalSpriteUtility.GenerateGridSpriteRectangles(gridTex, Vector2.zero, new Vector2(8, 8), Vector2.zero, false)));
        Row("isu.grid.keepTrue", Rects(InternalSpriteUtility.GenerateGridSpriteRectangles(gridTex, Vector2.zero, new Vector2(8, 8), Vector2.zero, true)));
        Row("isu.grid.overload4", Rects(InternalSpriteUtility.GenerateGridSpriteRectangles(gridTex, Vector2.zero, new Vector2(8, 8), Vector2.zero)));
        Row("isu.grid.offsetPad", Rects(InternalSpriteUtility.GenerateGridSpriteRectangles(gridTex, new Vector2(2, 1), new Vector2(5, 6), new Vector2(2, 1), true)));
        Row("isu.grid.fractional", Rects(InternalSpriteUtility.GenerateGridSpriteRectangles(gridTex, new Vector2(1.7f, 2.3f), new Vector2(5.6f, 4.4f), new Vector2(1.5f, 1.5f), true)));
        Row("isu.grid.negOffset", Rects(InternalSpriteUtility.GenerateGridSpriteRectangles(gridTex, new Vector2(-2, -1), new Vector2(8, 8), Vector2.zero, false)));
        Row("isu.grid.negPad", Rects(InternalSpriteUtility.GenerateGridSpriteRectangles(gridTex, Vector2.zero, new Vector2(8, 8), new Vector2(-2, -2), true)));
        Row("isu.grid.fracNegPad", Rects(InternalSpriteUtility.GenerateGridSpriteRectangles(gridTex, new Vector2(1, 1), new Vector2(5.5f, 5.5f), new Vector2(-0.5f, -0.5f), true)));
        Row("isu.grid.largerThanTex", Rects(InternalSpriteUtility.GenerateGridSpriteRectangles(gridTex, Vector2.zero, new Vector2(32, 32), Vector2.zero, true)));

        // Fractional keepEmptyRects=false boundary checks
        var fracKeepTex = MakeClear(16, 16);
        fracKeepTex.SetPixel(4, 5, new Color32(255, 255, 255, 255));
        fracKeepTex.SetPixel(9, 6, new Color32(255, 255, 255, 255));
        fracKeepTex.Apply(false, false);
        Row("isu.grid.fracKeepFalse", Rects(InternalSpriteUtility.GenerateGridSpriteRectangles(fracKeepTex, new Vector2(1.7f, 2.3f), new Vector2(5.6f, 4.4f), new Vector2(1.5f, 1.5f), false)));
        DestroyImmediate(fracKeepTex);

        var fracBoundYTex = MakeClear(16, 16);
        fracBoundYTex.SetPixel(4, 4, new Color32(255, 255, 255, 255));
        fracBoundYTex.Apply(false, false);
        Row("isu.grid.fracBoundY", Rects(InternalSpriteUtility.GenerateGridSpriteRectangles(fracBoundYTex, new Vector2(1.7f, 2.3f), new Vector2(5.6f, 4.4f), new Vector2(1.5f, 1.5f), false)));
        DestroyImmediate(fracBoundYTex);

        var fracBoundXTex = MakeClear(16, 16);
        fracBoundXTex.SetPixel(6, 5, new Color32(255, 255, 255, 255));
        fracBoundXTex.Apply(false, false);
        Row("isu.grid.fracBoundX", Rects(InternalSpriteUtility.GenerateGridSpriteRectangles(fracBoundXTex, new Vector2(1.7f, 2.3f), new Vector2(5.6f, 4.4f), new Vector2(1.5f, 1.5f), false)));
        DestroyImmediate(fracBoundXTex);

        // Completely transparent texture
        var emptyTex = MakeClear(16, 16);
        Row("isu.grid.emptyFalse", Rects(InternalSpriteUtility.GenerateGridSpriteRectangles(emptyTex, Vector2.zero, new Vector2(8, 8), Vector2.zero, false)));
        Row("isu.grid.emptyTrue", Rects(InternalSpriteUtility.GenerateGridSpriteRectangles(emptyTex, Vector2.zero, new Vector2(8, 8), Vector2.zero, true)));
        Row("isu.auto.empty", Rects(InternalSpriteUtility.GenerateAutomaticSpriteRectangles(emptyTex, 4, 0)));

        // Full opaque texture
        var fullTex = MakeQuadrants(12, 8);
        Row("isu.auto.full", Rects(InternalSpriteUtility.GenerateAutomaticSpriteRectangles(fullTex, 4, 0)));

        // Automatic: multiple islands, row-band ordering, diagonal 8-connectivity, minRectSize, extrudeSize
        var autoTex = MakeClear(32, 32);
        // Bottom row: left (2,2,6,6) and right (20,2,6,6)
        FillRect(autoTex, 2, 2, 6, 6, new Color32(255, 0, 0, 255));
        FillRect(autoTex, 20, 2, 6, 6, new Color32(0, 255, 0, 255));
        // Top row: left (4,20,6,6) and right (18,22,6,6) (different y within same row band)
        FillRect(autoTex, 4, 20, 6, 6, new Color32(0, 0, 255, 255));
        FillRect(autoTex, 18, 22, 6, 6, new Color32(255, 255, 0, 255));
        // Small island (2x2) near bottom-right island at (16,4) -> dist 2 from (20,2,6,6) vs dist 8 from (2,2,6,6)
        FillRect(autoTex, 16, 4, 2, 2, new Color32(255, 255, 255, 255));
        autoTex.Apply(false, false);

        Row("isu.auto.multiMin4", Rects(InternalSpriteUtility.GenerateAutomaticSpriteRectangles(autoTex, 4, 0)));
        Row("isu.auto.multiMin1", Rects(InternalSpriteUtility.GenerateAutomaticSpriteRectangles(autoTex, 1, 0)));
        Row("isu.auto.multiExtrude3", Rects(InternalSpriteUtility.GenerateAutomaticSpriteRectangles(autoTex, 4, 3)));
        Row("isu.auto.multiMin20", Rects(InternalSpriteUtility.GenerateAutomaticSpriteRectangles(autoTex, 20, 0)));
        Row("isu.auto.negParams", Rects(InternalSpriteUtility.GenerateAutomaticSpriteRectangles(autoTex, -2, -1)));

        // Diagonal 8-connectivity
        var diagTex = MakeClear(16, 16);
        FillRect(diagTex, 2, 2, 4, 4, new Color32(255, 0, 0, 255)); // x=2..5, y=2..5
        FillRect(diagTex, 6, 6, 4, 4, new Color32(0, 255, 0, 255)); // touches corner (5,5)-(6,6)
        diagTex.Apply(false, false);
        Row("isu.auto.diag8", Rects(InternalSpriteUtility.GenerateAutomaticSpriteRectangles(diagTex, 2, 0)));

        // Nested containment: hollow 14x14 ring containing a 4x4 inner island
        var nestTex = MakeClear(20, 20);
        FillRect(nestTex, 2, 2, 14, 2, new Color32(255, 0, 0, 255));
        FillRect(nestTex, 2, 14, 14, 2, new Color32(255, 0, 0, 255));
        FillRect(nestTex, 2, 2, 2, 14, new Color32(255, 0, 0, 255));
        FillRect(nestTex, 14, 2, 2, 14, new Color32(255, 0, 0, 255));
        FillRect(nestTex, 7, 7, 4, 4, new Color32(0, 255, 0, 255));
        nestTex.Apply(false, false);
        Row("isu.auto.nested", Rects(InternalSpriteUtility.GenerateAutomaticSpriteRectangles(nestTex, 4, 0)));

        // Arch scanned after two earlier inner islands (tests replacing/removing ALL contained rects)
        var archTex = MakeClear(24, 16);
        FillRect(archTex, 4, 2, 4, 4, new Color32(255, 0, 0, 255));
        FillRect(archTex, 10, 2, 4, 4, new Color32(0, 255, 0, 255));
        FillRect(archTex, 18, 2, 2, 10, new Color32(0, 0, 255, 255));
        FillRect(archTex, 2, 10, 18, 2, new Color32(0, 0, 255, 255));
        FillRect(archTex, 2, 3, 2, 9, new Color32(0, 0, 255, 255));
        archTex.Apply(false, false);
        Row("isu.auto.arch2", Rects(InternalSpriteUtility.GenerateAutomaticSpriteRectangles(archTex, 4, 0)));
        DestroyImmediate(archTex);

        // Touching extruded rows: (2,2,4,4) and (10,10,4,4) with extrudeSize=2 -> y=[0..8] and y=[8..16]
        var touchTex = MakeClear(24, 24);
        FillRect(touchTex, 2, 2, 4, 4, new Color32(255, 0, 0, 255));
        FillRect(touchTex, 10, 10, 4, 4, new Color32(0, 255, 0, 255));
        touchTex.Apply(false, false);
        Row("isu.auto.touchExtrude", Rects(InternalSpriteUtility.GenerateAutomaticSpriteRectangles(touchTex, 4, 2)));
        DestroyImmediate(touchTex);

        // Downward UnionRect pivot ordering test (S=(14,2,2,2) merges with C=(14,12,4,4) at dist 8 vs A=(0,2,4,4) at dist 10 and B=(22,11,4,4) at dist 9.22)
        var unionDownTex = MakeClear(28, 20);
        FillRect(unionDownTex, 0, 2, 4, 4, new Color32(255, 0, 0, 255));
        FillRect(unionDownTex, 22, 11, 4, 4, new Color32(0, 255, 0, 255));
        FillRect(unionDownTex, 14, 12, 4, 4, new Color32(0, 0, 255, 255));
        FillRect(unionDownTex, 14, 2, 2, 2, new Color32(255, 255, 255, 255));
        unionDownTex.Apply(false, false);
        Row("isu.auto.unionDown", Rects(InternalSpriteUtility.GenerateAutomaticSpriteRectangles(unionDownTex, 4, 0)));
        DestroyImmediate(unionDownTex);

        // Automatic alpha=1 threshold test
        var alpha1Tex = MakeClear(16, 16);
        FillRect(alpha1Tex, 2, 2, 6, 6, new Color32(255, 255, 255, 1));
        alpha1Tex.Apply(false, false);
        Row("isu.auto.alpha1", Rects(InternalSpriteUtility.GenerateAutomaticSpriteRectangles(alpha1Tex, 4, 0)));
        DestroyImmediate(alpha1Tex);

        // Small-island absorption distance metric: edge picks A(0,0,20,4), center picks B(25,0,4,4)
        var distTex = MakeClear(32, 8);
        FillRect(distTex, 0, 0, 20, 4, new Color32(255, 0, 0, 255));
        FillRect(distTex, 25, 0, 4, 4, new Color32(0, 255, 0, 255));
        FillRect(distTex, 21, 0, 2, 2, new Color32(255, 255, 255, 255));
        distTex.Apply(false, false);
        Row("isu.auto.distMetric", Rects(InternalSpriteUtility.GenerateAutomaticSpriteRectangles(distTex, 4, 0)));
        DestroyImmediate(distTex);

        // Two small islands distinguishing reverse/forward/non-mutating absorption order
        var twoSmallTex = MakeClear(24, 8);
        FillRect(twoSmallTex, 0, 0, 4, 4, new Color32(255, 0, 0, 255));
        FillRect(twoSmallTex, 20, 0, 4, 4, new Color32(0, 255, 0, 255));
        FillRect(twoSmallTex, 10, 0, 2, 2, new Color32(255, 255, 255, 255));
        FillRect(twoSmallTex, 15, 2, 2, 2, new Color32(255, 255, 0, 255));
        twoSmallTex.Apply(false, false);
        Row("isu.auto.twoSmall", Rects(InternalSpriteUtility.GenerateAutomaticSpriteRectangles(twoSmallTex, 4, 0)));
        DestroyImmediate(twoSmallTex);

        // Same-x vertical stacking in one row-band (tests yMax tie-breaker)
        var tieTex = MakeClear(24, 24);
        FillRect(tieTex, 2, 2, 4, 4, new Color32(255, 0, 0, 255));   // y=2..6
        FillRect(tieTex, 2, 8, 4, 4, new Color32(0, 255, 0, 255));   // y=8..12
        FillRect(tieTex, 10, 2, 4, 12, new Color32(0, 0, 255, 255)); // spans y=2..14, overlaps both
        tieTex.Apply(false, false);
        Row("isu.auto.sameXTie", Rects(InternalSpriteUtility.GenerateAutomaticSpriteRectangles(tieTex, 2, 0)));

        // Extrude clamping at texture borders
        var edgeTex = MakeClear(10, 10);
        FillRect(edgeTex, 0, 0, 4, 4, new Color32(255, 255, 255, 255));
        edgeTex.Apply(false, false);
        Row("isu.auto.extrudeClamp", Rects(InternalSpriteUtility.GenerateAutomaticSpriteRectangles(edgeTex, 2, 5)));

        // Non-readable runtime texture (Apply(false, true))
        var unrdTex = MakeClear(16, 16);
        FillRect(unrdTex, 2, 2, 6, 6, new Color32(255, 255, 255, 255));
        unrdTex.Apply(false, true);
        Row("isu.grid.unreadableRuntime", TryType(() => Rects(InternalSpriteUtility.GenerateGridSpriteRectangles(unrdTex, Vector2.zero, new Vector2(8, 8), Vector2.zero, false))));
        Row("isu.auto.unreadableRuntime", TryType(() => Rects(InternalSpriteUtility.GenerateAutomaticSpriteRectangles(unrdTex, 2, 0))));

        // Imported textures (readable and non-readable)
        var impReadable = AssetDatabase.LoadAssetAtPath<Texture2D>(singlePath);
        var impNonReadable = AssetDatabase.LoadAssetAtPath<Texture2D>(multiPath);
        Row("isu.auto.impReadable", TryType(() => Rects(InternalSpriteUtility.GenerateAutomaticSpriteRectangles(impReadable, 2, 0))));
        Row("isu.auto.impNonReadable", TryType(() => Rects(InternalSpriteUtility.GenerateAutomaticSpriteRectangles(impNonReadable, 2, 0))));
        Row("isu.grid.impNonReadable", TryType(() => Rects(InternalSpriteUtility.GenerateGridSpriteRectangles(impNonReadable, Vector2.zero, new Vector2(8, 8), Vector2.zero, false))));

        DestroyImmediate(gridTex);
        DestroyImmediate(emptyTex);
        DestroyImmediate(fullTex);
        DestroyImmediate(autoTex);
        DestroyImmediate(diagTex);
        DestroyImmediate(nestTex);
        DestroyImmediate(tieTex);
        DestroyImmediate(edgeTex);
        DestroyImmediate(unrdTex);
    }

    static void RecordPreviewHelpers()
    {
        var editorAsm = typeof(Editor).Assembly;
        var phType = editorAsm.GetType("UnityEditor.PreviewHelpers");
        Row("ph.type", phType != null ? phType.FullName : "<null>");
        var inst = Activator.CreateInstance(phType);
        Row("ph.ctor", inst != null ? inst.GetType().FullName : "<null>");

        var adjust = phType.GetMethod("AdjustWidthAndHeightForStaticPreview", BindingFlags.Static | BindingFlags.NonPublic | BindingFlags.Public);
        var cases = new[]
        {
            ("smaller", 16, 16, 64, 64),
            ("exact", 64, 64, 64, 64),
            ("wide", 256, 64, 64, 64),
            ("tall", 64, 256, 64, 64),
            ("veryThin", 512, 4, 64, 64),
            ("tiny1x1", 1, 1, 64, 64),
            ("tinyTarget", 64, 64, 1, 1),
            ("asym1", 200, 100, 64, 32),
            ("asym2", 200, 100, 32, 64),
            ("roundHalf", 300, 100, 64, 64),
        };
        foreach (var (name, tw, th, w, h) in cases)
        {
            object[] args = { tw, th, w, h };
            adjust.Invoke(null, args);
            Row("ph.adjust." + name, $"{args[2]}x{args[3]}");
        }
    }

    static void RecordSpriteUtilityWindow()
    {
        var editorAsm = typeof(Editor).Assembly;
        var suwType = editorAsm.GetType("UnityEditor.SpriteUtilityWindow");
        var setApply = suwType.GetMethod("SetApplySpriteEditorWindow", BindingFlags.Static | BindingFlags.NonPublic);
        var apply = suwType.GetMethod("ApplySpriteEditorWindow", BindingFlags.Static | BindingFlags.NonPublic);
        var setShow = suwType.GetMethod("SetShowSpriteEditorWindow", BindingFlags.Static | BindingFlags.NonPublic);
        var show = suwType.GetMethod("ShowSpriteEditorWindow", BindingFlags.Static | BindingFlags.NonPublic);

        int count = 0;
        setApply.Invoke(null, new object[] { new Action(() => count++) });
        apply.Invoke(null, null);
        apply.Invoke(null, null);
        Row("suw.apply.count", count);

        setApply.Invoke(null, new object[] { null });
        Row("suw.apply.nullReset", TryType(() => { apply.Invoke(null, null); return "ok:" + count; }));

        int showCalls = 0;
        setShow.Invoke(null, new object[] { new Func<bool>(() => { showCalls++; return true; }) });
        bool showResult = (bool)show.Invoke(null, new object[] { null });
        Row("suw.show.obsolete", $"{showResult}:{showCalls}");
    }

    static void RecordTextureUtil(string singlePath)
    {
        var editorAsm = typeof(Editor).Assembly;
        var tuType = editorAsm.GetType("UnityEditor.TextureUtil");
        MethodInfo M(string n) => tuType.GetMethod(n, BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic);

        var tPotNoMip = new Texture2D(16, 32, TextureFormat.RGBA32, false, false);
        var tPotMip = new Texture2D(16, 32, TextureFormat.RGBA32, true, true);
        var tNpot = new Texture2D(10, 12, TextureFormat.RGBA32, false, false);
        var rtNoMip = new RenderTexture(32, 16, 0);
        rtNoMip.Create();
        var rtMip = new RenderTexture(32, 16, 0) { useMipMap = true };
        rtMip.Create();
        var cube = new Cubemap(8, TextureFormat.RGBA32, true);
        var t3d = new Texture3D(4, 4, 4, TextureFormat.RGBA32, false);
        var t3dSrgb = new Texture3D(4, 4, 4, UnityEngine.Experimental.Rendering.GraphicsFormat.R8G8B8A8_SRGB, UnityEngine.Experimental.Rendering.TextureCreationFlags.None);
        var tArr = new Texture2DArray(8, 8, 3, TextureFormat.RGBA32, true);
        var tArrLin = new Texture2DArray(8, 8, 3, TextureFormat.RGBA32, false, true);
        var cubeArrSrgb = new CubemapArray(4, 2, TextureFormat.RGBA32, false, false);
        var cubeArrLin = new CubemapArray(4, 2, TextureFormat.RGBA32, false, true);
        var rtLin = new RenderTexture(16, 16, 0, RenderTextureFormat.ARGB32, RenderTextureReadWrite.Linear);
        rtLin.Create();
        var rtSrgb = new RenderTexture(16, 16, 0, RenderTextureFormat.ARGB32, RenderTextureReadWrite.sRGB);
        rtSrgb.Create();
        var impSingle = AssetDatabase.LoadAssetAtPath<Texture2D>(singlePath);

        Row("tu.mipCount.null", TryType(() => M("GetMipmapCount").Invoke(null, new object[] { null }).ToString()));
        Row("tu.mipCount.potNoMip", M("GetMipmapCount").Invoke(null, new object[] { tPotNoMip }));
        Row("tu.mipCount.potMip", M("GetMipmapCount").Invoke(null, new object[] { tPotMip }));
        Row("tu.mipCount.npot", M("GetMipmapCount").Invoke(null, new object[] { tNpot }));
        Row("tu.mipCount.rtNoMip", M("GetMipmapCount").Invoke(null, new object[] { rtNoMip }));
        Row("tu.mipCount.rtMip", M("GetMipmapCount").Invoke(null, new object[] { rtMip }));
        Row("tu.mipCount.cube", M("GetMipmapCount").Invoke(null, new object[] { cube }));
        Row("tu.mipCount.t3d", M("GetMipmapCount").Invoke(null, new object[] { t3d }));
        Row("tu.mipCount.tArr", M("GetMipmapCount").Invoke(null, new object[] { tArr }));
        Row("tu.mipCount.impSingle", M("GetMipmapCount").Invoke(null, new object[] { impSingle }));

        Row("tu.hasMip.null", TryType(() => M("HasMipMap").Invoke(null, new object[] { null }).ToString()));
        Row("tu.hasMip.potNoMip", M("HasMipMap").Invoke(null, new object[] { tPotNoMip }));
        Row("tu.hasMip.potMip", M("HasMipMap").Invoke(null, new object[] { tPotMip }));
        Row("tu.hasMip.rtNoMip", M("HasMipMap").Invoke(null, new object[] { rtNoMip }));
        Row("tu.hasMip.rtMip", M("HasMipMap").Invoke(null, new object[] { rtMip }));

        Row("tu.gpuSize.null", TryType(() => $"{M("GetGPUWidth").Invoke(null, new object[] { null })}x{M("GetGPUHeight").Invoke(null, new object[] { null })}"));
        Row("tu.gpuSize.t2d", $"{M("GetGPUWidth").Invoke(null, new object[] { tPotNoMip })}x{M("GetGPUHeight").Invoke(null, new object[] { tPotNoMip })}");
        Row("tu.gpuSize.rt", $"{M("GetGPUWidth").Invoke(null, new object[] { rtNoMip })}x{M("GetGPUHeight").Invoke(null, new object[] { rtNoMip })}");

        Row("tu.npot.null", TryType(() => M("IsNonPowerOfTwo").Invoke(null, new object[] { null }).ToString()));
        Row("tu.npot.pot", M("IsNonPowerOfTwo").Invoke(null, new object[] { tPotNoMip }));
        Row("tu.npot.npot", M("IsNonPowerOfTwo").Invoke(null, new object[] { tNpot }));

        Row("tu.defaultCompQual", M("GetDefaultCompressionQuality").Invoke(null, null));
        Row("tu.linearSampled.null", TryType(() => M("GetLinearSampled").Invoke(null, new object[] { null }).ToString()));
        Row("tu.linearSampled.srgb", M("GetLinearSampled").Invoke(null, new object[] { tPotNoMip }));
        Row("tu.linearSampled.linear", M("GetLinearSampled").Invoke(null, new object[] { tPotMip }));
        Row("tu.linearSampled.tArrSrgb", M("GetLinearSampled").Invoke(null, new object[] { tArr }));
        Row("tu.linearSampled.tArrLin", M("GetLinearSampled").Invoke(null, new object[] { tArrLin }));
        Row("tu.linearSampled.t3d", M("GetLinearSampled").Invoke(null, new object[] { t3d }));
        Row("tu.linearSampled.t3dSrgb", M("GetLinearSampled").Invoke(null, new object[] { t3dSrgb }));
        Row("tu.linearSampled.cube", M("GetLinearSampled").Invoke(null, new object[] { cube }));
        Row("tu.linearSampled.cubeArrSrgb", M("GetLinearSampled").Invoke(null, new object[] { cubeArrSrgb }));
        Row("tu.linearSampled.cubeArrLin", M("GetLinearSampled").Invoke(null, new object[] { cubeArrLin }));
        Row("tu.linearSampled.rtSrgb", M("GetLinearSampled").Invoke(null, new object[] { rtSrgb }));
        Row("tu.linearSampled.rtLin", M("GetLinearSampled").Invoke(null, new object[] { rtLin }));

        Row("tu.texelSize.null", TryType(() => V4((Vector4)M("GetTexelSizeVector").Invoke(null, new object[] { null }))));
        Row("tu.texelSize.t2d", V4((Vector4)M("GetTexelSizeVector").Invoke(null, new object[] { tPotNoMip })));
        Row("tu.texelSize.rt", V4((Vector4)M("GetTexelSizeVector").Invoke(null, new object[] { rtNoMip })));

        Row("tu.storageMem.null", TryType(() => M("GetStorageMemorySizeLong").Invoke(null, new object[] { null }).ToString()));
        Row("tu.storageMem.potNoMip", M("GetStorageMemorySizeLong").Invoke(null, new object[] { tPotNoMip }));
        Row("tu.storageMem.potMip", M("GetStorageMemorySizeLong").Invoke(null, new object[] { tPotMip }));
        Row("tu.storageMem.cube", M("GetStorageMemorySizeLong").Invoke(null, new object[] { cube }));
        Row("tu.storageMem.t3d", M("GetStorageMemorySizeLong").Invoke(null, new object[] { t3d }));
        Row("tu.storageMem.tArr", M("GetStorageMemorySizeLong").Invoke(null, new object[] { tArr }));
        Row("tu.storageMem.rtNoMip", M("GetStorageMemorySizeLong").Invoke(null, new object[] { rtNoMip }));

        var usageType = editorAsm.GetType("UnityEditor.TextureUsageMode");
        foreach (var v in Enum.GetValues(usageType))
        {
            Row("tu.isRGBM." + v, M("IsRGBMUsageMode").Invoke(null, new[] { v }));
            Row("tu.isDoubleLDR." + v, M("IsDoubleLDRUsageMode").Invoke(null, new[] { v }));
        }

        DestroyImmediate(tPotNoMip);
        DestroyImmediate(tPotMip);
        DestroyImmediate(tNpot);
        rtNoMip.Release();
        DestroyImmediate(rtNoMip);
        rtMip.Release();
        DestroyImmediate(rtMip);
        DestroyImmediate(cube);
        DestroyImmediate(t3d);
        DestroyImmediate(t3dSrgb);
        DestroyImmediate(tArr);
        DestroyImmediate(tArrLin);
        DestroyImmediate(cubeArrSrgb);
        DestroyImmediate(cubeArrLin);
        rtLin.Release();
        DestroyImmediate(rtLin);
        rtSrgb.Release();
        DestroyImmediate(rtSrgb);
    }

    static string R4(Rect r) => string.Format(CultureInfo.InvariantCulture, "({0:0.###},{1:0.###},{2:0.###},{3:0.###})", r.x, r.y, r.width, r.height);

    static void RecordSavedRenderTargetAndBlitMaterial()
    {
        var editorAsm = typeof(Editor).Assembly;
        var savedRtType = editorAsm.GetType("UnityEditor.SavedRenderTargetState");
        var restore = savedRtType.GetMethod("Restore", BindingFlags.Instance | BindingFlags.NonPublic | BindingFlags.Public);
        var rawVpProp = typeof(ShaderUtil).GetProperty("rawViewportRect", BindingFlags.Static | BindingFlags.NonPublic);
        var rawScissorProp = typeof(ShaderUtil).GetProperty("rawScissorRect", BindingFlags.Static | BindingFlags.NonPublic);
        var setRtNoVp = typeof(EditorGUIUtility).GetMethod("SetRenderTextureNoViewport", BindingFlags.Static | BindingFlags.NonPublic);

        var rtA = RenderTexture.GetTemporary(128, 128, 0);
        var rtB = RenderTexture.GetTemporary(64, 64, 0);
        var origActive = RenderTexture.active;
        try
        {
            RenderTexture.active = rtA;
            Row("vp.afterSetActive", R4((Rect)rawVpProp.GetValue(null)));

            GL.Viewport(new Rect(8, 12, 32, 24));
            Row("vp.afterGLViewport", R4((Rect)rawVpProp.GetValue(null)));

            setRtNoVp.Invoke(null, new object[] { rtB });
            Row("vp.noVpTarget", ReferenceEquals(RenderTexture.active, rtB));
            Row("vp.noVpPreserved", R4((Rect)rawVpProp.GetValue(null)));

            RenderTexture.active = rtA;
            GL.Viewport(new Rect(5, 7, 30, 20));
            rawScissorProp.SetValue(null, new Rect(1, 2, 10, 10));
            Row("scissor.afterSet", R4((Rect)rawScissorProp.GetValue(null)));
            var cb = new UnityEngine.Rendering.CommandBuffer();
            cb.EnableScissorRect(new Rect(2, 4, 14, 12));
            Graphics.ExecuteCommandBuffer(cb);
            Row("scissor.afterEnable", R4((Rect)rawScissorProp.GetValue(null)));
            GL.LoadIdentity();

            var saved = Activator.CreateInstance(savedRtType, BindingFlags.Instance | BindingFlags.NonPublic | BindingFlags.Public, null, null, null);
            RenderTexture.active = rtB;
            GL.Viewport(new Rect(0, 0, 16, 16));
            rawScissorProp.SetValue(null, new Rect(3, 4, 6, 8));
            GL.MultMatrix(Matrix4x4.Translate(new Vector3(10, 20, 30)));
            restore.Invoke(saved, null);

            Row("savedRT.restored", ReferenceEquals(RenderTexture.active, rtA));
            Row("savedRT.vpRestored", R4((Rect)rawVpProp.GetValue(null)));
            Row("savedRT.scissorRestored", R4((Rect)rawScissorProp.GetValue(null)));
            Row("savedRT.modelviewRestored", GL.modelview == Matrix4x4.identity);
            rawScissorProp.SetValue(null, new Rect(0, 0, 0, 0));
            Row("scissor.afterZeroWhileEnabled", R4((Rect)rawScissorProp.GetValue(null)));
            rawScissorProp.SetValue(null, new Rect(2, 4, 14, 12));
            Row("scissor.afterReSetPostZero", R4((Rect)rawScissorProp.GetValue(null)));
            cb.Clear();
            cb.DisableScissorRect();
            Graphics.ExecuteCommandBuffer(cb);
            cb.Dispose();
        }
        finally
        {
            RenderTexture.active = origActive;
            RenderTexture.ReleaseTemporary(rtA);
            RenderTexture.ReleaseTemporary(rtB);
        }

        var blitProp = typeof(EditorGUIUtility).GetProperty("GUITextureBlit2SRGBMaterial", BindingFlags.Static | BindingFlags.NonPublic);
        var blitMat = (Material)blitProp.GetValue(null);
        Row("egu.blit2srgb.nonNull", blitMat != null);
        Row("egu.blit2srgb.shader", blitMat != null && blitMat.shader != null ? blitMat.shader.name : "<null>");
        Row("egu.blit2srgb.manualFloat", blitMat != null ? blitMat.GetFloat("_ManualTex2SRGB").ToString("0.###", CultureInfo.InvariantCulture) : "<null>");
        Row("egu.blit2srgb.hideFlags", blitMat != null ? ((int)blitMat.hideFlags).ToString(CultureInfo.InvariantCulture) : "<null>");
    }

    static void RecordSpriteUtility(string singlePath, string multiPath, string defaultPath)
    {
        var editorAsm = typeof(Editor).Assembly;
        var suType = editorAsm.GetType("UnityEditor.SpriteUtility");
        MethodInfo M(string n, params Type[] types) => types.Length == 0
            ? suType.GetMethod(n, BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic)
            : suType.GetMethod(n, BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic, null, types, null);

        // previewSpriteDefaultMaterial
        var prevMatProp = suType.GetProperty("previewSpriteDefaultMaterial", BindingFlags.Static | BindingFlags.NonPublic);
        var prevMat = (Material)prevMatProp.GetValue(null);
        Row("su.prevMat.nonNull", prevMat != null);
        Row("su.prevMat.shader", prevMat != null && prevMat.shader != null ? prevMat.shader.name : "<null>");

        var impSingleTex = AssetDatabase.LoadAssetAtPath<Texture2D>(singlePath);
        var impSingleSprite = AssetDatabase.LoadAssetAtPath<Sprite>(singlePath);
        var impMultiTex = AssetDatabase.LoadAssetAtPath<Texture2D>(multiPath);
        var impDefaultTex = AssetDatabase.LoadAssetAtPath<Texture2D>(defaultPath);
        var runtimeTex = MakeQuadrants(8, 8, false);
        var runtimeGo = new GameObject("RuntimeProbeGO");

        // ExistingAssets
        var existingFn = M("ExistingAssets");
        Row("su.existing.empty", existingFn.Invoke(null, new object[] { Array.Empty<UnityEngine.Object>() }));
        Row("su.existing.runtimeOnly", existingFn.Invoke(null, new object[] { new UnityEngine.Object[] { runtimeTex, runtimeGo } }));
        Row("su.existing.asset", existingFn.Invoke(null, new object[] { new UnityEngine.Object[] { impSingleTex } }));
        Row("su.existing.mixed", existingFn.Invoke(null, new object[] { new UnityEngine.Object[] { runtimeTex, impSingleSprite } }));
        Row("su.existing.nullElem", TryType(() => existingFn.Invoke(null, new object[] { new UnityEngine.Object[] { null } }).ToString()));
        Row("su.existing.nullArr", TryType(() => existingFn.Invoke(null, new object[] { null }).ToString()));

        // RemapObjectToSprite
        var remapFn = M("RemapObjectToSprite");
        Row("su.remap.null", remapFn.Invoke(null, new object[] { null }) == null);
        Row("su.remap.sprite", ReferenceEquals(remapFn.Invoke(null, new object[] { impSingleSprite }), impSingleSprite));
        Row("su.remap.singleTex", ((Sprite)remapFn.Invoke(null, new object[] { impSingleTex }))?.name ?? "<null>");
        Row("su.remap.multiTex", ((Sprite)remapFn.Invoke(null, new object[] { impMultiTex }))?.name ?? "<null>");
        Row("su.remap.defaultTex", remapFn.Invoke(null, new object[] { impDefaultTex }) == null);
        Row("su.remap.runtimeTex", remapFn.Invoke(null, new object[] { runtimeTex }) == null);
        Row("su.remap.go", remapFn.Invoke(null, new object[] { runtimeGo }) == null);

        // TextureToSprites / TextureToSprite
        var t2ssFn = M("TextureToSprites");
        var t2sFn = M("TextureToSprite");
        string Names(List<Sprite> list) => list == null ? "<null>" : $"{list.Count}:{string.Join(",", list.Select(s => s.name))}";
        Row("su.t2ss.single", Names((List<Sprite>)t2ssFn.Invoke(null, new object[] { impSingleTex })));
        Row("su.t2ss.multi", Names((List<Sprite>)t2ssFn.Invoke(null, new object[] { impMultiTex })));
        Row("su.t2ss.default", Names((List<Sprite>)t2ssFn.Invoke(null, new object[] { impDefaultTex })));
        Row("su.t2ss.runtime", Names((List<Sprite>)t2ssFn.Invoke(null, new object[] { runtimeTex })));
        Row("su.t2ss.null", TryType(() => Names((List<Sprite>)t2ssFn.Invoke(null, new object[] { null }))));
        Row("su.t2s.single", ((Sprite)t2sFn.Invoke(null, new object[] { impSingleTex }))?.name ?? "<null>");
        Row("su.t2s.default", t2sFn.Invoke(null, new object[] { impDefaultTex }) == null);

        // GenerateDefaultSprite reimport branch (TextureImporterType.Sprite with SpriteImportMode.None)
        const string modeNonePath = "Assets/Sprites/ProbeSpriteModeNone.png";
        AssetDatabase.CopyAsset(defaultPath, modeNonePath);
        var modeNoneImp = AssetImporter.GetAtPath(modeNonePath) as TextureImporter;
        if (modeNoneImp != null)
        {
            modeNoneImp.textureType = TextureImporterType.Sprite;
            modeNoneImp.spriteImportMode = SpriteImportMode.None;
            modeNoneImp.SaveAndReimport();
        }
        var modeNoneTex = AssetDatabase.LoadAssetAtPath<Texture2D>(modeNonePath);
        Row("su.t2ss.modeNoneBefore", AssetDatabase.LoadAllAssetsAtPath(modeNonePath).OfType<Sprite>().Count());
        Row("su.t2ss.modeNone", Names((List<Sprite>)t2ssFn.Invoke(null, new object[] { modeNoneTex })));
        var modeNoneImpAfter = AssetImporter.GetAtPath(modeNonePath) as TextureImporter;
        Row("su.t2ss.modeNoneAfterMode", modeNoneImpAfter != null ? modeNoneImpAfter.spriteImportMode.ToString() : "<null>");
        AssetDatabase.DeleteAsset(modeNonePath);

        // GetSpriteFromPathsOrObjects
        var getSpritesFn = M("GetSpriteFromPathsOrObjects");
        Row("su.getSprites.sprite", Names((List<Sprite>)getSpritesFn.Invoke(null, new object[] { new UnityEngine.Object[] { impSingleSprite }, Array.Empty<string>(), EventType.DragUpdated })));
        Row("su.getSprites.tex", Names((List<Sprite>)getSpritesFn.Invoke(null, new object[] { new UnityEngine.Object[] { impMultiTex }, Array.Empty<string>(), EventType.DragUpdated })));
        Row("su.getSprites.runtime", Names((List<Sprite>)getSpritesFn.Invoke(null, new object[] { new UnityEngine.Object[] { runtimeTex }, Array.Empty<string>(), EventType.DragUpdated })));

        // DropSpriteToSceneToCreateGO
        var dropFn = M("DropSpriteToSceneToCreateGO");
        var dropped = (GameObject)dropFn.Invoke(null, new object[] { impSingleSprite, new Vector3(1, 2, 3) });
        Row("su.drop.name", dropped.name);
        Row("su.drop.pos", $"{dropped.transform.position.x},{dropped.transform.position.y},{dropped.transform.position.z}");
        Row("su.drop.srSprite", ReferenceEquals(dropped.GetComponent<SpriteRenderer>()?.sprite, impSingleSprite));
        Row("su.drop.selected", ReferenceEquals(Selection.activeObject, dropped));
        DestroyImmediate(dropped);

        var unnamedSprite = Sprite.Create(runtimeTex, new Rect(0, 0, 8, 8), new Vector2(0.5f, 0.5f));
        unnamedSprite.name = "";
        var droppedUnnamed = (GameObject)dropFn.Invoke(null, new object[] { unnamedSprite, Vector3.zero });
        Row("su.drop.unnamed", droppedUnnamed.name);
        DestroyImmediate(droppedUnnamed);
        DestroyImmediate(unnamedSprite);

        // CreateTemporaryDuplicate
        var dupFn = M("CreateTemporaryDuplicate");
        Row("su.dup.null", dupFn.Invoke(null, new object[] { null, 8, 8 }) == null);

        var rawVpProp = typeof(ShaderUtil).GetProperty("rawViewportRect", BindingFlags.Static | BindingFlags.NonPublic);
        var origActive = RenderTexture.active;
        var sentinelRt = RenderTexture.GetTemporary(32, 32, 0);
        RenderTexture.active = sentinelRt;
        GL.Viewport(new Rect(4, 6, 12, 10));
        runtimeTex.alphaIsTransparency = true;
        var dup8 = (Texture2D)dupFn.Invoke(null, new object[] { runtimeTex, 8, 8 });
        Row("su.dup.rtRestored", ReferenceEquals(RenderTexture.active, sentinelRt));
        Row("su.dup.vpRestored", R4((Rect)rawVpProp.GetValue(null)));
        RenderTexture.active = origActive;
        RenderTexture.ReleaseTemporary(sentinelRt);

        Row("su.dup.8x8.meta", dup8 == null ? "<null>" : $"{dup8.width}x{dup8.height}:{dup8.format}:mips={dup8.mipmapCount}:alpha={dup8.alphaIsTransparency}");
        Row("su.dup.8x8.pixels", SampleQuadrants(dup8));
        if (dup8 != null) DestroyImmediate(dup8);

        var mipTex = MakeQuadrants(8, 8, true);
        var dupMip = (Texture2D)dupFn.Invoke(null, new object[] { mipTex, 4, 4 });
        Row("su.dup.4x4mip.meta", dupMip == null ? "<null>" : $"{dupMip.width}x{dupMip.height}:{dupMip.format}:mips={dupMip.mipmapCount}");
        Row("su.dup.4x4mip.pixels", SampleQuadrants(dupMip));
        if (dupMip != null) DestroyImmediate(dupMip);
        DestroyImmediate(mipTex);

        // Non-readable imported texture duplicate
        var dupImp = (Texture2D)dupFn.Invoke(null, new object[] { impDefaultTex, 8, 8 });
        Row("su.dup.impNonReadable.meta", dupImp == null ? "<null>" : $"{dupImp.width}x{dupImp.height}:{dupImp.format}");
        Row("su.dup.impNonReadable.pixels", SampleQuadrants(dupImp));
        if (dupImp != null) DestroyImmediate(dupImp);

        // RenderStaticPreview (4-arg and 5-arg)
        var rsp4 = M("RenderStaticPreview", typeof(Sprite), typeof(Color), typeof(int), typeof(int));
        var rsp5 = M("RenderStaticPreview", typeof(Sprite), typeof(Color), typeof(int), typeof(int), typeof(Matrix4x4));

        Row("su.rsp4.null", rsp4.Invoke(null, new object[] { null, Color.white, 32, 32 }) == null);
        var prevWhite = (Texture2D)rsp4.Invoke(null, new object[] { impSingleSprite, Color.white, 32, 32 });
        Row("su.rsp4.white.meta", prevWhite == null ? "<null>" : $"{prevWhite.width}x{prevWhite.height}:{prevWhite.format}:hf={(int)prevWhite.hideFlags}:fm={prevWhite.filterMode}:wm={prevWhite.wrapMode}:aniso={prevWhite.anisoLevel}");
        Row("su.rsp4.white.pixels", SampleQuadrants(prevWhite));
        if (prevWhite != null) DestroyImmediate(prevWhite);

        var prevRed = (Texture2D)rsp5.Invoke(null, new object[] { impSingleSprite, new Color(1, 0, 0, 1), 32, 32, Matrix4x4.identity });
        Row("su.rsp5.red.pixels", SampleQuadrants(prevRed));
        if (prevRed != null) DestroyImmediate(prevRed);

        DestroyImmediate(runtimeTex);
        DestroyImmediate(runtimeGo);
    }

    static void RecordSpriteInspector(string singlePath, string multiPath)
    {
        var editorAsm = typeof(Editor).Assembly;
        var siType = editorAsm.GetType("UnityEditor.SpriteInspector");
        var build5 = siType.GetMethod("BuildPreviewTexture", BindingFlags.Static | BindingFlags.Public, null,
            new[] { typeof(Sprite), typeof(Material), typeof(bool), typeof(int), typeof(int) }, null);
        var build7 = siType.GetMethod("BuildPreviewTexture", BindingFlags.Static | BindingFlags.Public, null,
            new[] { typeof(Sprite), typeof(Material), typeof(bool), typeof(int), typeof(int), typeof(Color), typeof(Matrix4x4) }, null);

        var impSingleSprite = AssetDatabase.LoadAssetAtPath<Sprite>(singlePath);

        // Null sprite
        Row("si.build5.null", build5.Invoke(null, new object[] { null, null, false, 64, 64 }) == null);

        // Small 8x8 sprite into 64x64 (tests minWidth=64 upscaling!)
        var pSmall = (Texture2D)build5.Invoke(null, new object[] { impSingleSprite, null, false, 64, 64 });
        Row("si.build5.small64.meta", pSmall == null ? "<null>" : $"{pSmall.width}x{pSmall.height}:{pSmall.format}:hf={(int)pSmall.hideFlags}:fm={pSmall.filterMode}");
        Row("si.build5.small64.pixels", SampleQuadrants(pSmall));
        if (pSmall != null) DestroyImmediate(pSmall);

        // Polygon mode (skips AdjustWidthAndHeight)
        var pPoly = (Texture2D)build5.Invoke(null, new object[] { impSingleSprite, null, true, 40, 20 });
        Row("si.build5.poly40x20.meta", pPoly == null ? "<null>" : $"{pPoly.width}x{pPoly.height}");
        if (pPoly != null) DestroyImmediate(pPoly);

        // Custom material property restoration (_MainTex & _MainTex_TexelSize)
        var customMat = new Material(Shader.Find("Sprites/Default"));
        var origTex = MakeClear(4, 4);
        customMat.SetTexture("_MainTex", origTex);
        var pMat = (Texture2D)build7.Invoke(null, new object[] { impSingleSprite, customMat, false, 32, 32, Color.white, Matrix4x4.identity });
        Row("si.build7.mat.pixels", SampleQuadrants(pMat));
        Row("si.build7.mat.restoredTex", ReferenceEquals(customMat.GetTexture("_MainTex"), origTex));
        if (pMat != null) DestroyImmediate(pMat);
        DestroyImmediate(customMat);
        DestroyImmediate(origTex);

        // Editor.CreateEditor(sprite)
        var ed = Editor.CreateEditor(impSingleSprite);
        try
        {
            Row("si.editor.type", ed != null ? ed.GetType().FullName : "<null>");
            Row("si.editor.hasPreview", ed.HasPreviewGUI());
            Row("si.editor.info", ed.GetInfoString());

            var staticPrev = ed.RenderStaticPreview(singlePath, null, 64, 64);
            Row("si.editor.rsp.meta", staticPrev == null ? "<null>" : $"{staticPrev.width}x{staticPrev.height}:{staticPrev.format}");
            Row("si.editor.rsp.pixels", SampleQuadrants(staticPrev));
            if (staticPrev != null) DestroyImmediate(staticPrev);

            var ve = ed.CreateInspectorGUI();
            Row("si.editor.gui.nonNull", ve != null);
            Row("si.editor.gui.childCount", ve != null ? ve.childCount : -1);
            if (ve != null && ve.childCount >= 2)
            {
                Row("si.editor.gui.child0", ve[0].GetType().Name);
                var lv = ve[1] as ListView;
                Row("si.editor.gui.child1", ve[1].GetType().Name);
                if (lv != null)
                {
                    Row("si.editor.gui.lv.name", lv.name);
                    Row("si.editor.gui.lv.headerTitle", lv.headerTitle);
                    Row("si.editor.gui.lv.bindingPath", lv.bindingPath);
                    var udProp = lv.userData as SerializedProperty;
                    Row("si.editor.gui.lv.userDataIsProp", udProp != null);
                    Row("si.editor.gui.lv.userDataPath", udProp != null ? udProp.propertyPath : "<null>");
                }
            }
        }
        finally
        {
            DestroyImmediate(ed);
        }

        // Sprite SerializedObject m_Pivot & m_ScriptableObjects + SpriteInspector binding
        var customTex = MakeQuadrants(16, 8);
        var customSprite = Sprite.Create(customTex, new Rect(0, 0, 16, 8), new Vector2(0.25f, 0.75f), 100f);
        var attachedSo = ScriptableObject.CreateInstance<SpriteProbeData>();
        attachedSo.name = "ProbeSO";
        customSprite.AddScriptableObject(attachedSo);
        var soSprite = new SerializedObject(customSprite);
        var pPivot = soSprite.FindProperty("m_Pivot");
        var pObjs = soSprite.FindProperty("m_ScriptableObjects");
        Row("si.so.pivotFound", pPivot != null);
        Row("si.so.pivotType", pPivot != null ? pPivot.propertyType.ToString() : "<null>");
        Row("si.so.pivotVal", pPivot != null ? string.Format(CultureInfo.InvariantCulture, "({0:0.###},{1:0.###})", pPivot.vector2Value.x, pPivot.vector2Value.y) : "<null>");
        Row("si.so.objsFound", pObjs != null);
        Row("si.so.objsIsArray", pObjs != null && pObjs.isArray);
        Row("si.so.objsSize", pObjs != null ? pObjs.arraySize : -1);
        Row("si.so.objs0Name", pObjs != null && pObjs.arraySize > 0 ? (pObjs.GetArrayElementAtIndex(0).objectReferenceValue?.name ?? "<null>") : "<null>");
        var edCustom = Editor.CreateEditor(customSprite);
        try
        {
            var alignField = siType.GetField("m_SpriteAlignmentContent", BindingFlags.Instance | BindingFlags.NonPublic);
            var alignContent = alignField?.GetValue(edCustom) as GUIContent;
            Row("si.custom.alignText", alignContent != null ? alignContent.text : "<null>");
            var veCustom = edCustom.CreateInspectorGUI();
            var lvCustom = veCustom != null && veCustom.childCount >= 2 ? veCustom[1] as ListView : null;
            var udCustom = lvCustom?.userData as SerializedProperty;
            Row("si.custom.lvUserDataSize", udCustom != null ? udCustom.arraySize : -1);
        }
        finally
        {
            DestroyImmediate(edCustom);
            DestroyImmediate(attachedSo);
            DestroyImmediate(customSprite);
            DestroyImmediate(customTex);
        }

        // Non-readable multi-sprite sub-asset preview
        var subSprites = AssetDatabase.LoadAllAssetsAtPath(multiPath).OfType<Sprite>().OrderBy(s => s.name).ToArray();
        Row("si.multi.count", subSprites.Length);
        if (subSprites.Length > 0)
        {
            var edSub = Editor.CreateEditor(subSprites[0]);
            Row("si.multi.info", edSub.GetInfoString());
            Row("si.multi.hasPreview", edSub.HasPreviewGUI());
            DestroyImmediate(edSub);
        }
    }
#endif
}

public class SpriteProbeData : ScriptableObject { }
