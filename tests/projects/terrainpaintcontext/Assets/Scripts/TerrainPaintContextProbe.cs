using System;
using System.Collections;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Reflection;
using System.Text;
using UnityEngine;
using UnityEngine.TerrainTools;
using UnityEngine.TerrainUtils;
#if UNITY_EDITOR
using UnityEditor;
using UnityEditor.ShortcutManagement;
using UnityEditor.TerrainTools;
#endif

public class TerrainPaintContextProbe : MonoBehaviour
{
    static bool s_Booted;
    string m_OutDir;
    bool m_Ran;
    int m_Frames;
    static readonly List<string> s_Rows = new List<string>();
    static readonly List<UnityEngine.Object> s_Cleanup = new List<UnityEngine.Object>();

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Boot()
    {
        if (s_Booted) return;
        s_Booted = true;
        string outDir = Environment.GetEnvironmentVariable("TERRAIN_PAINT_CONTEXT_OUT");
        if (string.IsNullOrEmpty(outDir)) return;
        var go = new GameObject("TerrainPaintContextProbeHost");
        DontDestroyOnLoad(go);
        var host = go.AddComponent<TerrainPaintContextProbe>();
        host.m_OutDir = outDir;
    }

    void Update()
    {
        if (m_Ran) return;
        if (m_Frames++ < 1) return;
        m_Ran = true;
        RunAll();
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
                default: sb.Append(c); break;
            }
        }
        return sb.ToString();
    }

    static string F4(float v) => float.IsNaN(v) ? "NaN" : v.ToString("0.####", CultureInfo.InvariantCulture);
    static string V2(Vector2 v) => $"{F4(v.x)},{F4(v.y)}";
    static string V2I(Vector2Int v) => $"{v.x},{v.y}";
    static string V4(Vector4 v) => $"{F4(v.x)},{F4(v.y)},{F4(v.z)},{F4(v.w)}";
    static string R4(Rect r) => $"{F4(r.x)},{F4(r.y)},{F4(r.width)},{F4(r.height)}";
    static string RI(RectInt r) => $"{r.x},{r.y},{r.width},{r.height}";

    static T Track<T>(T obj) where T : UnityEngine.Object
    {
        if (obj != null) s_Cleanup.Add(obj);
        return obj;
    }

    static Terrain MakeTerrain(string name, Vector3 pos, Vector3 size, int heightmapRes = 33, int alphamapRes = 16, int detailRes = 16)
    {
        var data = Track(new TerrainData());
        data.heightmapResolution = heightmapRes;
        data.size = size;
        data.alphamapResolution = alphamapRes;
        data.SetDetailResolution(detailRes, 8);
        var go = Track(new GameObject(name));
        go.transform.position = pos;
        var terrain = go.AddComponent<Terrain>();
        terrain.terrainData = data;
        return terrain;
    }

    static Color32 ReadRtPixel(RenderTexture rt, int x, int y)
    {
        var prev = RenderTexture.active;
        RenderTexture.active = rt;
        var tex = new Texture2D(rt.width, rt.height, TextureFormat.RGBA32, false, true);
        tex.ReadPixels(new Rect(0, 0, rt.width, rt.height), 0, 0);
        tex.Apply(false);
        var px = (Color32)tex.GetPixel(x, y);
        DestroyImmediate(tex);
        RenderTexture.active = prev;
        return px;
    }

    static string C32(Color32 c) => $"{c.r},{c.g},{c.b},{c.a}";

    static string CatchType(Action action)
    {
        try
        {
            action();
            return "OK";
        }
        catch (TargetInvocationException tie) when (tie.InnerException != null)
        {
            return "EX:" + tie.InnerException.GetType().Name;
        }
        catch (Exception ex)
        {
            return "EX:" + ex.GetType().Name;
        }
    }

    void RunAll()
    {
        try
        {
            ProbeBrushTransform();
            ProbePaintContextAndUtility();
#if UNITY_EDITOR
            ProbeTerrainPaintUtilityEditor();
            ProbePaintTreesDetailsContext();
            ProbeDetailBrushBounds();
            ProbeDetailBrushRepresentation();
            ProbeContextsAndShortcuts();
            ProbeSpriteMetaData();
#endif
        }
        finally
        {
            for (int i = s_Cleanup.Count - 1; i >= 0; i--)
            {
                if (s_Cleanup[i] != null)
                    DestroyImmediate(s_Cleanup[i]);
            }
            s_Cleanup.Clear();
            Directory.CreateDirectory(m_OutDir);
            s_Rows.Add("{\"k\":\"complete\",\"v\":true}");
            File.WriteAllLines(Path.Combine(m_OutDir, "values.jsonl"), s_Rows, new UTF8Encoding(false));
#if UNITY_EDITOR
            if (Application.isBatchMode) EditorApplication.Exit(0);
            else Application.Quit(0);
#else
            Application.Quit(0);
#endif
            Destroy(gameObject);
        }
    }

    void ProbeBrushTransform()
    {
        BrushTransform def = default;
        Row("bt.def.origin", V2(def.brushOrigin));
        Row("bt.def.u", V2(def.brushU));
        Row("bt.def.v", V2(def.brushV));
        Row("bt.def.targetOrigin", V2(def.targetOrigin));
        Row("bt.def.targetX", V2(def.targetX));
        Row("bt.def.targetY", V2(def.targetY));
        Row("bt.def.bounds", R4(def.GetBrushXYBounds()));

        var ortho = new BrushTransform(new Vector2(10f, 20f), new Vector2(4f, 0f), new Vector2(0f, 8f));
        Row("bt.ortho.targetOrigin", V2(ortho.targetOrigin));
        Row("bt.ortho.targetX", V2(ortho.targetX));
        Row("bt.ortho.targetY", V2(ortho.targetY));
        Row("bt.ortho.bounds", R4(ortho.GetBrushXYBounds()));
        Row("bt.ortho.fromUV", V2(ortho.FromBrushUV(new Vector2(0.25f, 0.5f))));
        Row("bt.ortho.toUV", V2(ortho.ToBrushUV(new Vector2(11f, 24f))));

        // Non-orthogonal sheared axes: det = 10*8 - 4*(-2) = 88
        var shear = new BrushTransform(new Vector2(5f, -3f), new Vector2(10f, 4f), new Vector2(-2f, 8f));
        Row("bt.shear.targetOrigin", V2(shear.targetOrigin));
        Row("bt.shear.targetX", V2(shear.targetX));
        Row("bt.shear.targetY", V2(shear.targetY));
        Row("bt.shear.bounds", R4(shear.GetBrushXYBounds()));
        Vector2 xy = shear.FromBrushUV(new Vector2(0.3f, 0.7f));
        Row("bt.shear.fromUV", V2(xy));
        Row("bt.shear.roundtrip", V2(shear.ToBrushUV(xy)));

        // Singular matrix: det = 2*2 - 4*1 = 0 -> invDet = 1.0f
        var singular = new BrushTransform(new Vector2(1f, 2f), new Vector2(2f, 4f), new Vector2(1f, 2f));
        Row("bt.singular.targetOrigin", V2(singular.targetOrigin));
        Row("bt.singular.targetX", V2(singular.targetX));
        Row("bt.singular.targetY", V2(singular.targetY));
        Row("bt.singular.bounds", R4(singular.GetBrushXYBounds()));

        var fromRect = BrushTransform.FromRect(new Rect(10f, 20f, 30f, 40f));
        Row("bt.rect.origin", V2(fromRect.brushOrigin));
        Row("bt.rect.u", V2(fromRect.brushU));
        Row("bt.rect.v", V2(fromRect.brushV));
        Row("bt.rect.bounds", R4(fromRect.GetBrushXYBounds()));
    }

    void ProbePaintContextAndUtility()
    {
        Row("pc.kNormalizedHeightScale", F4(PaintContext.kNormalizedHeightScale));

        var flags = BindingFlags.Static | BindingFlags.NonPublic | BindingFlags.Public;
        var clampMethod = typeof(PaintContext).GetMethod("ClampContextResolution", flags);
        Row("pc.clamp.neg", clampMethod.Invoke(null, new object[] { -5 }));
        Row("pc.clamp.zero", clampMethod.Invoke(null, new object[] { 0 }));
        Row("pc.clamp.one", clampMethod.Invoke(null, new object[] { 1 }));
        Row("pc.clamp.512", clampMethod.Invoke(null, new object[] { 512 }));
        Row("pc.clamp.8192", clampMethod.Invoke(null, new object[] { 8192 }));
        Row("pc.clamp.9999", clampMethod.Invoke(null, new object[] { 9999 }));

        // Builtin materials (cached singleton + exact shader name)
        var mPaint1 = TerrainPaintUtility.GetBuiltinPaintMaterial();
        var mPaint2 = TerrainPaintUtility.GetBuiltinPaintMaterial();
        Row("tpu.mat.paint.valid", mPaint1 != null && mPaint1.shader != null);
        Row("tpu.mat.paint.shader", mPaint1 != null && mPaint1.shader != null ? mPaint1.shader.name : "<null>");
        Row("tpu.mat.paint.same", ReferenceEquals(mPaint1, mPaint2));

        var mBlit1 = TerrainPaintUtility.GetBlitMaterial();
        var mBlit2 = TerrainPaintUtility.GetBlitMaterial();
        Row("tpu.mat.blit.shader", mBlit1 != null && mBlit1.shader != null ? mBlit1.shader.name : "<null>");
        Row("tpu.mat.blit.same", ReferenceEquals(mBlit1, mBlit2));

        var mHeight1 = TerrainPaintUtility.GetHeightBlitMaterial();
        var mHeight2 = TerrainPaintUtility.GetHeightBlitMaterial();
        Row("tpu.mat.height.shader", mHeight1 != null && mHeight1.shader != null ? mHeight1.shader.name : "<null>");
        Row("tpu.mat.height.same", ReferenceEquals(mHeight1, mHeight2));

        var mLayer1 = TerrainPaintUtility.GetCopyTerrainLayerMaterial();
        var mLayer2 = TerrainPaintUtility.GetCopyTerrainLayerMaterial();
        Row("tpu.mat.layer.shader", mLayer1 != null && mLayer1.shader != null ? mLayer1.shader.name : "<null>");
        Row("tpu.mat.layer.same", ReferenceEquals(mLayer1, mLayer2));

        var copyProp = typeof(TerrainPaintUtility).GetProperty("paintTextureUsesCopyTexture", flags);
        Row("tpu.paintTextureUsesCopyTexture", copyProp.GetValue(null));

        // GetBrushWorldSizeLimits
        TerrainPaintUtility.GetBrushWorldSizeLimits(out float min0, out float max0, 100f, 0);
        Row("tpu.limits.res0", $"{F4(min0)},{F4(max0)}");
        TerrainPaintUtility.GetBrushWorldSizeLimits(out float minNeg, out float maxNeg, 100f, -4);
        Row("tpu.limits.resNeg", $"{F4(minNeg)},{F4(maxNeg)}");
        TerrainPaintUtility.GetBrushWorldSizeLimits(out float min1, out float max1, 200f, 100, 2, 500);
        Row("tpu.limits.custom", $"{F4(min1)},{F4(max1)}");
        TerrainPaintUtility.GetBrushWorldSizeLimits(out float minDef, out float maxDef, 100f, 100);
        Row("tpu.limits.default", $"{F4(minDef)},{F4(maxDef)}");
        TerrainPaintUtility.GetBrushWorldSizeLimits(out float minHuge, out float maxHuge, 100f, 100, 1, int.MaxValue);
        Row("tpu.limits.clampedToMaxTex", Mathf.Approximately(maxHuge, SystemInfo.maxTextureSize * (100f / 100f)));

        // Build 2x2 connected terrain grid with varying Y positions and heights
        var t00 = MakeTerrain("T00", new Vector3(0f, 10f, 0f), new Vector3(100f, 50f, 100f), 33, 16, 16);
        var t10 = MakeTerrain("T10", new Vector3(100f, 5f, 0f), new Vector3(100f, 80f, 100f), 33, 16, 16);
        var t01 = MakeTerrain("T01", new Vector3(0f, 20f, 100f), new Vector3(100f, 40f, 100f), 33, 16, 16);
        var t11 = MakeTerrain("T11", new Vector3(100f, 0f, 100f), new Vector3(100f, 100f, 100f), 33, 16, 16);
        t00.SetNeighbors(null, t01, t10, null);
        t10.SetNeighbors(t00, t11, null, null);
        t01.SetNeighbors(null, null, t11, t00);
        t11.SetNeighbors(t01, null, null, t10);

        // CalculateBrushTransform
        var bt0 = TerrainPaintUtility.CalculateBrushTransform(t00, new Vector2(0.5f, 0.25f), 20f, 0f);
        Row("tpu.calcBT.0.origin", V2(bt0.brushOrigin));
        Row("tpu.calcBT.0.u", V2(bt0.brushU));
        Row("tpu.calcBT.0.v", V2(bt0.brushV));
        Row("tpu.calcBT.0.bounds", R4(bt0.GetBrushXYBounds()));

        var bt90 = TerrainPaintUtility.CalculateBrushTransform(t00, new Vector2(0.5f, 0.5f), 10f, 90f);
        Row("tpu.calcBT.90.origin", V2(bt90.brushOrigin));
        Row("tpu.calcBT.90.u", V2(bt90.brushU));
        Row("tpu.calcBT.90.v", V2(bt90.brushV));

        var bt45 = TerrainPaintUtility.CalculateBrushTransform(t00, new Vector2(0.25f, 0.75f), 16f, 45f);
        Row("tpu.calcBT.45.origin", V2(bt45.brushOrigin));
        Row("tpu.calcBT.45.u", V2(bt45.brushU));
        Row("tpu.calcBT.45.v", V2(bt45.brushV));

        // CalcPixelRectFromBounds
        var calcRectMethod = typeof(TerrainPaintUtility).GetMethod("CalcPixelRectFromBounds", flags);
        var rShared = (RectInt)calcRectMethod.Invoke(null, new object[] { t00, new Rect(25f, 25f, 50f, 50f), 33, 33, 0, true });
        var rSharedPad = (RectInt)calcRectMethod.Invoke(null, new object[] { t00, new Rect(25f, 25f, 50f, 50f), 33, 33, 2, true });
        var rNoShared = (RectInt)calcRectMethod.Invoke(null, new object[] { t00, new Rect(25f, 25f, 50f, 50f), 16, 16, 1, false });
        Row("tpu.calcRect.shared", RI(rShared));
        Row("tpu.calcRect.sharedPad", RI(rSharedPad));
        Row("tpu.calcRect.noShared", RI(rNoShared));

        // Multi-tile PaintContext spanning all 4 tiles around corner (100, 100)
        var pc4 = PaintContext.CreateFromBounds(t00, new Rect(80f, 80f, 40f, 40f), 16, 16, 0, true, true);
        Row("pc4.origin", pc4.originTerrain.name);
        Row("pc4.pixelRect", RI(pc4.pixelRect));
        Row("pc4.targetWH", $"{pc4.targetTextureWidth},{pc4.targetTextureHeight}");
        Row("pc4.pixelSize", V2(pc4.pixelSize));
        Row("pc4.terrainCount", pc4.terrainCount);
        Row("pc4.heightMin", F4(pc4.heightWorldSpaceMin));
        Row("pc4.heightSize", F4(pc4.heightWorldSpaceSize));
        var tileNames4 = new List<string>();
        var tileRects4 = new SortedDictionary<string, string>(StringComparer.Ordinal);
        for (int i = 0; i < pc4.terrainCount; i++)
        {
            var tn = pc4.GetTerrain(i).name;
            tileNames4.Add(tn);
            tileRects4[tn] = RI(pc4.GetClippedPixelRectInTerrainPixels(i)) + "|" + RI(pc4.GetClippedPixelRectInRenderTexturePixels(i));
        }
        tileNames4.Sort(StringComparer.Ordinal);
        Row("pc4.tiles", string.Join(",", tileNames4));
        foreach (var kv in tileRects4)
            Row("pc4.tile." + kv.Key, kv.Value);

        // BuildTransformPaintContextUVToPaintContextUV & SetupTerrainToolMaterialProperties
        var pcA = PaintContext.CreateFromBounds(t00, new Rect(10f, 20f, 40f, 30f), 33, 33, 1, true, true);
        var pcB = PaintContext.CreateFromBounds(t00, new Rect(15f, 10f, 50f, 40f), 16, 16, 0, false, true);
        TerrainPaintUtility.BuildTransformPaintContextUVToPaintContextUV(pcA, pcB, out Vector4 scaleOffset);
        Row("tpu.uvToUV", V4(scaleOffset));

        var propMat = Track(new Material(mPaint1.shader));
        TerrainPaintUtility.SetupTerrainToolMaterialProperties(pcA, in bt45, propMat);
        Row("tpu.setupMat.scales", V4(propMat.GetVector("_PCUVToBrushUVScales")));
        Row("tpu.setupMat.offset", V4(propMat.GetVector("_PCUVToBrushUVOffset")));

        // CreateRenderTargets & Cleanup (restoreRenderTexture true & false)
        var sentinelRt = RenderTexture.GetTemporary(4, 4, 0, RenderTextureFormat.ARGB32);
        RenderTexture.active = sentinelRt;
        var pcRt = new PaintContext(t00, new RectInt(0, 0, 8, 8), 16, 16, true, true);
        pcRt.CreateRenderTargets(RenderTextureFormat.ARGB32);
        Row("pcRt.src.wh", $"{pcRt.sourceRenderTexture.width},{pcRt.sourceRenderTexture.height}");
        Row("pcRt.src.depth", pcRt.sourceRenderTexture.depth);
        Row("pcRt.src.wrap", pcRt.sourceRenderTexture.wrapMode);
        Row("pcRt.src.filter", pcRt.sourceRenderTexture.filterMode);
        Row("pcRt.dst.wh", $"{pcRt.destinationRenderTexture.width},{pcRt.destinationRenderTexture.height}");
        Row("pcRt.dst.depth", pcRt.destinationRenderTexture.depth);
        Row("pcRt.oldMatchesSentinel", ReferenceEquals(pcRt.oldRenderTexture, sentinelRt));
        RenderTexture.active = pcRt.destinationRenderTexture;
        pcRt.Cleanup(true);
        Row("pcRt.cleanupTrue.activeRestored", ReferenceEquals(RenderTexture.active, sentinelRt));
        Row("pcRt.cleanupTrue.nulled", pcRt.sourceRenderTexture == null && pcRt.destinationRenderTexture == null && pcRt.oldRenderTexture == null);

        pcRt.CreateRenderTargets(RenderTextureFormat.ARGB32);
        RenderTexture.active = null;
        pcRt.Cleanup(false);
        Row("pcRt.cleanupFalse.activeNotRestored", RenderTexture.active == null);
        RenderTexture.active = null;
        RenderTexture.ReleaseTemporary(sentinelRt);

        // Gather + Scatter with custom textures/RTs across 2 tiles (T00 & T10) + outside padding
        var tex00 = Track(new Texture2D(16, 16, TextureFormat.RGBA32, false, true));
        var tex10 = Track(new Texture2D(16, 16, TextureFormat.RGBA32, false, true));
        var px00 = new Color32[256];
        var px10 = new Color32[256];
        for (int i = 0; i < 256; i++)
        {
            px00[i] = new Color32(255, 0, 0, 255);
            px10[i] = new Color32(0, 255, 0, 255);
        }
        tex00.SetPixels32(px00); tex00.Apply(false);
        tex10.SetPixels32(px10); tex10.Apply(false);

        // Pixel rect spans x=[-2..19] (22 wide: -2..-1 outside T00 left edge, 0..15 T00, 15..19 T10 with sharedBoundaryTexel=true), y=[2..6] (4 tall)
        var pcGS = new PaintContext(t00, new RectInt(-2, 2, 22, 4), 16, 16, sharedBoundaryTexel: true, fillOutsideTerrain: true);
        pcGS.CreateRenderTargets(RenderTextureFormat.ARGB32);
        var infoLines = new SortedDictionary<string, string>(StringComparer.Ordinal);
        int beforeCount = 0, afterCount = 0;
        pcGS.Gather(
            info =>
            {
                info.userData = info.terrain.name;
                infoLines[info.terrain.name] = $"{RI(info.clippedTerrainPixels)}|{RI(info.clippedPCPixels)}|{RI(info.paddedTerrainPixels)}|{RI(info.paddedPCPixels)}|{info.gatherEnable}|{info.scatterEnable}";
                return info.terrain == t00 ? tex00 : tex10;
            },
            new Color(0f, 0f, 1f, 1f),
            beforeBlit: info => beforeCount++,
            afterBlit: info => afterCount++);
        Row("pcGS.beforeCount", beforeCount);
        Row("pcGS.afterCount", afterCount);
        foreach (var kv in infoLines)
            Row("pcGS.info." + kv.Key, kv.Value);
        // Sample padded outside-left pixel (x=0 -> terrain x=-2), T00 interior (x=4 -> terrain x=2), T10 interior (x=19 -> T10 x=2)
        Row("pcGS.gather.padLeft", C32(ReadRtPixel(pcGS.sourceRenderTexture, 0, 1)));
        Row("pcGS.gather.t00", C32(ReadRtPixel(pcGS.sourceRenderTexture, 4, 1)));
        Row("pcGS.gather.t10", C32(ReadRtPixel(pcGS.sourceRenderTexture, 19, 1)));

        // Same Gather with fillOutsideTerrain=false -> outside-left should stay defaultColor (0,0,255,255)
        var pcNoPad = new PaintContext(t00, new RectInt(-2, 2, 8, 4), 16, 16, sharedBoundaryTexel: true, fillOutsideTerrain: false);
        pcNoPad.CreateRenderTargets(RenderTextureFormat.ARGB32);
        pcNoPad.Gather(info => tex00, new Color(0f, 0f, 1f, 1f));
        Row("pcNoPad.gather.outsideLeft", C32(ReadRtPixel(pcNoPad.sourceRenderTexture, 0, 1)));
        Row("pcNoPad.gather.inside", C32(ReadRtPixel(pcNoPad.sourceRenderTexture, 4, 1)));
        pcNoPad.Cleanup();

        // Test gatherEnable=false inside beforeBlit skips afterBlit
        int disabledAfter = 0;
        pcGS.Gather(
            info => tex00,
            new Color(0f, 0f, 0f, 1f),
            beforeBlit: info => { info.gatherEnable = false; },
            afterBlit: info => disabledAfter++);
        Row("pcGS.disabledGatherAfter", disabledAfter);

        // Test mismatched resolution skips tile cleanly
        var wrongSizeTex = Track(new Texture2D(4, 4, TextureFormat.RGBA32, false, true));
        int mismatchBefore = 0;
        pcGS.Gather(
            info => wrongSizeTex,
            new Color(0f, 0f, 0f, 1f),
            beforeBlit: info => mismatchBefore++);
        Row("pcGS.mismatchBefore", mismatchBefore);

        // Scatter: fill destinationRenderTexture with (0,0,255,255) and scatter to a 16x16 RT for T00 only
        var dstRt00 = RenderTexture.GetTemporary(16, 16, 0, RenderTextureFormat.ARGB32);
        var prevActive = RenderTexture.active;
        RenderTexture.active = dstRt00;
        GL.Clear(true, true, new Color(0f, 0f, 0f, 1f));
        RenderTexture.active = pcGS.destinationRenderTexture;
        GL.Clear(true, true, new Color(0f, 0f, 1f, 1f));
        RenderTexture.active = prevActive;

        int scatterBefore = 0, scatterAfter = 0;
        pcGS.Scatter(
            info => info.terrain == t00 ? dstRt00 : null,
            beforeBlit: info => scatterBefore++,
            afterBlit: info => scatterAfter++);
        Row("pcGS.scatter.before", scatterBefore);
        Row("pcGS.scatter.after", scatterAfter);
        Row("pcGS.scatter.inside", C32(ReadRtPixel(dstRt00, 4, 3)));
        Row("pcGS.scatter.outside", C32(ReadRtPixel(dstRt00, 4, 10)));

        int disabledScatterAfter = 0;
        pcGS.Scatter(
            info => dstRt00,
            beforeBlit: info => { info.scatterEnable = false; },
            afterBlit: info => disabledScatterAfter++);
        Row("pcGS.disabledScatterAfter", disabledScatterAfter);
        RenderTexture.ReleaseTemporary(dstRt00);

        // Null delegate no-ops
        pcGS.Gather(null, Color.black);
        pcGS.Scatter(null);
        Row("pcGS.nullDelegates", "OK");
        pcGS.Cleanup();

        // CollectNormals on instanced terrain
        t00.drawInstanced = true;
        var pcNorm = TerrainPaintUtility.CollectNormals(t00, new Rect(10f, 10f, 30f, 30f));
        Row("tpu.collectNormals.valid", pcNorm != null && pcNorm.sourceRenderTexture != null);
        Row("tpu.collectNormals.targetWH", $"{pcNorm.targetTextureWidth},{pcNorm.targetTextureHeight}");
        TerrainPaintUtility.ReleaseContextResources(pcNorm);
        t00.drawInstanced = false;

        // Alphamap utilities: FindTerrainLayerIndex, AddTerrainLayer, GetTerrainAlphaMapChecked, BeginPaintTexture, GatherAlphamap
        var layer0 = Track(new TerrainLayer()); layer0.name = "Layer0";
        var layer1 = Track(new TerrainLayer()); layer1.name = "Layer1";
        Row("tpu.findLayer.empty", TerrainPaintUtility.FindTerrainLayerIndex(t00, layer0));
        Row("tpu.beginPaintTex.nullLayer", TerrainPaintUtility.BeginPaintTexture(t00, new Rect(0f, 0f, 50f, 50f), null) == null);
        Row("tpu.alphaMapChecked.oob", CatchType(() => TerrainPaintUtility.GetTerrainAlphaMapChecked(t00, 5)));
        Row("tpu.alphaMapChecked.neg", CatchType(() =>
        {
            var r = TerrainPaintUtility.GetTerrainAlphaMapChecked(t00, -1);
            Row("tpu.alphaMapChecked.negInfo", r == null ? "<null>" : $"{r.name}|{r.width}x{r.height}|blk={r == Texture2D.blackTexture}|wht={r == Texture2D.whiteTexture}");
        }));
        Row("tpu.tdAlphaMap.oob", CatchType(() =>
        {
            var r = t00.terrainData.GetAlphamapTexture(5);
            Row("tpu.tdAlphaMap.oobInfo", r == null ? "<null>" : $"{r.name}|{r.width}x{r.height}|blk={r == Texture2D.blackTexture}");
        }));

        var addLayerMethod = typeof(TerrainPaintUtility).GetMethod("AddTerrainLayer", flags);
        int idx0 = (int)addLayerMethod.Invoke(null, new object[] { t00, layer0 });
        Row("tpu.addLayer.idx0", idx0);
        Row("tpu.findLayer.afterAdd", TerrainPaintUtility.FindTerrainLayerIndex(t00, layer0));
        Row("tpu.alphaMapChecked.valid", TerrainPaintUtility.GetTerrainAlphaMapChecked(t00, 0) != null);

        // GatherAlphamap with addLayerIfDoesntExist=false leaves layer1 absent
        var pcAlphaNoAdd = PaintContext.CreateFromBounds(t00, new Rect(10f, 10f, 20f, 20f), 16, 16);
        pcAlphaNoAdd.CreateRenderTargets(RenderTextureFormat.R8);
        pcAlphaNoAdd.GatherAlphamap(layer1, addLayerIfDoesntExist: false);
        Row("pc.gatherAlpha.noAddCount", t00.terrainData.terrainLayers.Length);
        pcAlphaNoAdd.Cleanup();

        // GatherAlphamap with addLayerIfDoesntExist=true adds layer1 and fires onTerrainTileBeforePaint
#if UNITY_EDITOR
        Undo.IncrementCurrentGroup();
        // Ensure TerrainPaintUtilityEditor static ctor has hooked PaintContext.onTerrainTileBeforePaint
        _ = TerrainPaintUtilityEditor.GetDefaultBrushPreviewMaterial();
#endif
        var pcAlphaAdd = TerrainPaintUtility.BeginPaintTexture(t00, new Rect(10f, 10f, 20f, 20f), layer1);
        Row("pc.beginPaintTex.addedCount", t00.terrainData.terrainLayers.Length);
        Row("pc.beginPaintTex.layer1Idx", TerrainPaintUtility.FindTerrainLayerIndex(t00, layer1));
        Row("pc.beginPaintTex.rtFormat", pcAlphaAdd.sourceRenderTexture.format);
#if UNITY_EDITOR
        Row("pc.beginPaintTex.undoGroupName", Undo.GetCurrentGroupName());
#endif
        TerrainPaintUtility.ReleaseContextResources(pcAlphaAdd);

        // GatherAlphamap on layer0 (full weight 1.0) reads ~255 in R
        var pcAlpha0 = TerrainPaintUtility.BeginPaintTexture(t00, new Rect(10f, 10f, 20f, 20f), layer0);
        Row("pc.gatherAlpha.layer0.r", ReadRtPixel(pcAlpha0.sourceRenderTexture, 1, 1).r);
        TerrainPaintUtility.ReleaseContextResources(pcAlpha0);

        // ApplyDelayedActions when empty
        PaintContext.ApplyDelayedActions();
        Row("pc.applyDelayed.empty", "OK");
    }

#if UNITY_EDITOR
    class ProbeDeactivateTool : TerrainPaintToolWithOverlays<ProbeDeactivateTool>
    {
        public int exitCount;
        public override string GetName() => "ProbeDeactivateTool";
        public override string GetDescription() => "Probe";
        public override void OnExitToolMode() => exitCount++;
    }

    void ProbeTerrainPaintUtilityEditor()
    {
        var mPrev1 = TerrainPaintUtilityEditor.GetDefaultBrushPreviewMaterial();
        var mPrev2 = TerrainPaintUtilityEditor.GetDefaultBrushPreviewMaterial();
        Row("tpue.mat.valid", mPrev1 != null && mPrev1.shader != null);
        Row("tpue.mat.shader", mPrev1 != null && mPrev1.shader != null ? mPrev1.shader.name : "<null>");
        Row("tpue.mat.same", ReferenceEquals(mPrev1, mPrev2));

        var terrain = MakeTerrain("TPUE_T", new Vector3(12f, 34f, 56f), new Vector3(100f, 60f, 100f), 33, 16, 16);

        // UpdateTerrainDataUndo: records once per undo group
        Undo.IncrementCurrentGroup();
        int g1 = Undo.GetCurrentGroup();
        TerrainPaintUtilityEditor.UpdateTerrainDataUndo(terrain.terrainData, "TerrainUndoA");
        Row("tpue.undo.groupName1", Undo.GetCurrentGroupName());
        TerrainPaintUtilityEditor.UpdateTerrainDataUndo(terrain.terrainData, "TerrainUndoIgnoredSameGroup");
        Row("tpue.undo.sameGroupName", Undo.GetCurrentGroupName());
        Undo.IncrementCurrentGroup();
        TerrainPaintUtilityEditor.UpdateTerrainDataUndo(terrain.terrainData, "TerrainUndoB");
        Row("tpue.undo.groupName2", Undo.GetCurrentGroupName());
        Row("tpue.undo.groupChanged", Undo.GetCurrentGroup() != g1);

        // DrawBrushPreview sets all expected uniforms and restores filterMode
        var pc = new PaintContext(terrain, new RectInt(4, 6, 9, 7), 33, 33, true, true);
        pc.CreateRenderTargets(RenderTextureFormat.R8);
        pc.sourceRenderTexture.filterMode = FilterMode.Bilinear;
        pc.destinationRenderTexture.filterMode = FilterMode.Trilinear;
        var brushTex = Track(new Texture2D(4, 4, TextureFormat.RGBA32, false, true));
        var brushXform = TerrainPaintUtility.CalculateBrushTransform(terrain, new Vector2(0.25f, 0.5f), 20f, 0f);
        var capShader = Shader.Find("Probe/BrushPreviewCapture");
        Row("tpue.capShader.found", capShader != null);
        var procMat = Track(new Material(capShader != null ? capShader : mPrev1.shader));

        TerrainPaintUtilityEditor.DrawBrushPreview(pc, TerrainBrushPreviewMode.SourceRenderTexture, brushTex, brushXform, procMat, 0);
        Row("tpue.draw.src.quadRez", V4(procMat.GetVector("_QuadRez")));
        Row("tpue.draw.src.hmX", V4(procMat.GetVector("_HeightmapUV_PCPixelsX")));
        Row("tpue.draw.src.hmY", V4(procMat.GetVector("_HeightmapUV_PCPixelsY")));
        Row("tpue.draw.src.hmOff", V4(procMat.GetVector("_HeightmapUV_Offset")));
        Row("tpue.draw.src.objX", V4(procMat.GetVector("_ObjectPos_PCPixelsX")));
        Row("tpue.draw.src.objH", V4(procMat.GetVector("_ObjectPos_HeightMapSample")));
        Row("tpue.draw.src.objY", V4(procMat.GetVector("_ObjectPos_PCPixelsY")));
        Row("tpue.draw.src.objOff", V4(procMat.GetVector("_ObjectPos_Offset")));
        Row("tpue.draw.src.buX", V4(procMat.GetVector("_BrushUV_PCPixelsX")));
        Row("tpue.draw.src.buY", V4(procMat.GetVector("_BrushUV_PCPixelsY")));
        Row("tpue.draw.src.buOff", V4(procMat.GetVector("_BrushUV_Offset")));
        Row("tpue.draw.src.worldOff", V4(procMat.GetVector("_TerrainObjectToWorldOffset")));
        Row("tpue.draw.src.hmTexSame", ReferenceEquals(procMat.GetTexture("_Heightmap"), pc.sourceRenderTexture));
        Row("tpue.draw.src.brushTexSame", ReferenceEquals(procMat.GetTexture("_BrushTex"), brushTex));
        Row("tpue.draw.src.filterRestored", pc.sourceRenderTexture.filterMode);

        TerrainPaintUtilityEditor.DrawBrushPreview(pc, TerrainBrushPreviewMode.DestinationRenderTexture, brushTex, brushXform, procMat, 0);
        Row("tpue.draw.dst.hmTexSame", ReferenceEquals(procMat.GetTexture("_Heightmap"), pc.destinationRenderTexture));
        Row("tpue.draw.dst.filterRestored", pc.destinationRenderTexture.filterMode);
        pc.Cleanup();

        // TerrainPaintToolWithOverlaysBase.OnWillBeDeactivated calls PaintContext.ApplyDelayedActions + OnExitToolMode
        var tool = Track(ScriptableObject.CreateInstance<ProbeDeactivateTool>());
        tool.OnWillBeDeactivated();
        Row("tpue.tool.exitCount", tool.exitCount);
    }

    void ProbePaintTreesDetailsContext()
    {
        // Build 3x3 grid of terrains centered on C
        var c = MakeTerrain("C", new Vector3(100, 0, 100), new Vector3(100, 50, 100));
        var l = MakeTerrain("L", new Vector3(0, 0, 100), new Vector3(100, 50, 100));
        var r = MakeTerrain("R", new Vector3(200, 0, 100), new Vector3(100, 50, 100));
        var t = MakeTerrain("T", new Vector3(100, 0, 200), new Vector3(100, 50, 100));
        var b = MakeTerrain("B", new Vector3(100, 0, 0), new Vector3(100, 50, 100));
        var lt = MakeTerrain("LT", new Vector3(0, 0, 200), new Vector3(100, 50, 100));
        var rt = MakeTerrain("RT", new Vector3(200, 0, 200), new Vector3(100, 50, 100));
        var rb = MakeTerrain("RB", new Vector3(200, 0, 0), new Vector3(100, 50, 100));
        var lb = MakeTerrain("LB", new Vector3(0, 0, 0), new Vector3(100, 50, 100));

        c.SetNeighbors(l, t, r, b);
        l.SetNeighbors(null, lt, c, lb);
        r.SetNeighbors(c, rt, null, rb);
        t.SetNeighbors(lt, null, rt, c);
        b.SetNeighbors(lb, c, rb, null);

        string FmtCtx(PaintTreesDetailsContext ctx)
        {
            var sb = new StringBuilder();
            for (int i = 0; i < 4; i++)
            {
                if (i > 0) sb.Append(";");
                sb.Append(ctx.neighborTerrains[i] != null ? ctx.neighborTerrains[i].name : "<null>");
                sb.Append("@");
                sb.Append(V2(ctx.neighborUvs[i]));
            }
            return sb.ToString();
        }

        Row("ptdc.lt", FmtCtx(PaintTreesDetailsContext.Create(c, new Vector2(0.2f, 0.8f))));
        Row("ptdc.rt", FmtCtx(PaintTreesDetailsContext.Create(c, new Vector2(0.8f, 0.8f))));
        Row("ptdc.rb", FmtCtx(PaintTreesDetailsContext.Create(c, new Vector2(0.8f, 0.2f))));
        Row("ptdc.lb", FmtCtx(PaintTreesDetailsContext.Create(c, new Vector2(0.2f, 0.2f))));
        Row("ptdc.mid", FmtCtx(PaintTreesDetailsContext.Create(c, new Vector2(0.5f, 0.5f))));

        // Diagonal fallback when direct left is null but top.left exists
        c.SetNeighbors(null, t, r, b);
        Row("ptdc.diagFallback", FmtCtx(PaintTreesDetailsContext.Create(c, new Vector2(0.2f, 0.8f))));

        // Setter roundtrip
        var ctxSet = PaintTreesDetailsContext.Create(c, new Vector2(0.25f, 0.25f));
        var customTerrains = new Terrain[] { c };
        var customUvs = new Vector2[] { new Vector2(0.1f, 0.9f) };
        ctxSet.neighborTerrains = customTerrains;
        ctxSet.neighborUvs = customUvs;
        Row("ptdc.setters", $"{ctxSet.neighborTerrains.Length}:{ctxSet.neighborTerrains[0].name}:{V2(ctxSet.neighborUvs[0])}");
    }

    void ProbeDetailBrushBounds()
    {
        DetailBrushBounds def = default;
        Row("dbb.def", $"{V2I(def.min)}|{V2I(def.max)}|{RI(def.bounds)}");

        var t = MakeTerrain("DBB_T", Vector3.zero, new Vector3(100, 50, 100), 33, 16, 16);
        var ctxCenter = PaintTreesDetailsContext.Create(t, new Vector2(0.5f, 0.5f));
        var bEven = new DetailBrushBounds(t.terrainData, ctxCenter, 4, 0);
        Row("dbb.even", $"{V2I(bEven.min)}|{V2I(bEven.max)}|{RI(bEven.bounds)}|{V2I(bEven.GetBrushOffset(0, 0))}|{V2I(bEven.GetBrushOffset(2, 3))}");

        var bOdd = new DetailBrushBounds(t.terrainData, ctxCenter, 5, 0);
        Row("dbb.odd", $"{V2I(bOdd.min)}|{V2I(bOdd.max)}|{RI(bOdd.bounds)}|{V2I(bOdd.GetBrushOffset(0, 0))}|{V2I(bOdd.GetBrushOffset(2, 3))}");

        var ctxEdgeMin = PaintTreesDetailsContext.Create(t, new Vector2(0.0f, 0.0f));
        var bMin = new DetailBrushBounds(t.terrainData, ctxEdgeMin, 6, 0);
        Row("dbb.edgeMin", $"{V2I(bMin.min)}|{V2I(bMin.max)}|{RI(bMin.bounds)}|{V2I(bMin.GetBrushOffset(0, 0))}");

        var ctxEdgeMax = PaintTreesDetailsContext.Create(t, new Vector2(0.99f, 0.99f));
        var bMax = new DetailBrushBounds(t.terrainData, ctxEdgeMax, 6, 0);
        Row("dbb.edgeMax", $"{V2I(bMax.min)}|{V2I(bMax.max)}|{RI(bMax.bounds)}|{V2I(bMax.GetBrushOffset(0, 0))}");

        // Out of bounds neighbor UV (uvIndex = 1 has uv = (1.5, 0.5) or (0.5, -0.5) -> outside [0, 16))
        var bOob = new DetailBrushBounds(t.terrainData, ctxCenter, 4, 1);
        Row("dbb.oob", $"{V2I(bOob.min)}|{V2I(bOob.max)}|{RI(bOob.bounds)}|{V2I(bOob.GetBrushOffset(0, 0))}");
    }

    void ProbeDetailBrushRepresentation()
    {
        var rep = new DetailBrushRepresentation();
        rep.Update(null, 5);
        Row("dbr.null.00", F4(rep.GetStrength(0, 0)));
        Row("dbr.null.clamp", F4(rep.GetStrength(new Vector2Int(-3, 9))));

        var tex = Track(new Texture2D(4, 4, TextureFormat.RGBA32, false, true));
        for (int y = 0; y < 4; y++)
            for (int x = 0; x < 4; x++)
                tex.SetPixel(x, y, new Color((x + y * 4) / 15f, 0f, 0f, 1f));
        tex.Apply(false);

        // size <= kMinBrushSize (3) -> all 1.0
        rep.Update(tex, 3);
        Row("dbr.size3.00", F4(rep.GetStrength(0, 0)));
        Row("dbr.size3.22", F4(rep.GetStrength(2, 2)));

        // size > 3 -> bilinear sampled from r channel
        rep.Update(tex, 6);
        Row("dbr.size6.00", F4(rep.GetStrength(0, 0)));
        Row("dbr.size6.32", F4(rep.GetStrength(3, 2)));
        Row("dbr.size6.55", F4(rep.GetStrength(5, 5)));
        Row("dbr.size6.clamp", F4(rep.GetStrength(new Vector2Int(99, -5))));

        // Cache hit without forceUpdate vs miss with forceUpdate
        tex.SetPixel(0, 0, new Color(1f, 0f, 0f, 1f));
        tex.SetPixel(1, 0, new Color(1f, 0f, 0f, 1f));
        tex.SetPixel(0, 1, new Color(1f, 0f, 0f, 1f));
        tex.SetPixel(1, 1, new Color(1f, 0f, 0f, 1f));
        tex.Apply(false);
        rep.Update(tex, 6, forceUpdate: false);
        Row("dbr.cache.noForce", F4(rep.GetStrength(0, 0)));
        rep.Update(tex, 6, forceUpdate: true);
        Row("dbr.cache.force", F4(rep.GetStrength(0, 0)));

        // Non-readable texture behavior in Unity 6000.0.71f1
        var nrTex = Track(new Texture2D(4, 4, TextureFormat.RGBA32, false, true));
        for (int y = 0; y < 4; y++)
            for (int x = 0; x < 4; x++)
                nrTex.SetPixel(x, y, new Color(0.25f, 0f, 0f, 1f));
        nrTex.Apply(false, makeNoLongerReadable: true);
        var repNr = new DetailBrushRepresentation();
        repNr.Update(nrTex, 4);
        Row("dbr.nonReadable.00", F4(repNr.GetStrength(0, 0)));
        Row("dbr.nonReadable.22", F4(repNr.GetStrength(2, 2)));
    }

    void ProbeContextsAndShortcuts()
    {
        var flags = BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic;

        // OnInspectorGUIContext
        var igc = new OnInspectorGUIContext();
        igc.ShowBrushesGUI(5, BrushGUIEditFlags.None);
        igc.ShowBrushesGUI(5, BrushGUIEditFlags.All);
        igc.Repaint(RepaintFlags.UI | RepaintFlags.Scene);
        Row("ctx.inspector.ok", "OK");

        // Internal OnPaintContext
        var asm = typeof(OnInspectorGUIContext).Assembly;
        var opcType = asm.GetType("UnityEditor.TerrainTools.OnPaintContext");
        var dummyTex = Track(new Texture2D(2, 2));
        var hit = new RaycastHit();
        var opc = (IOnPaint)Activator.CreateInstance(opcType, flags, null, new object[] { hit, dummyTex, new Vector2(0.3f, 0.7f), 0.8f, 12.5f }, null);
        Row("ctx.paint.init", $"{ReferenceEquals(opc.brushTexture, dummyTex)}|{V2(opc.uv)}|{F4(opc.brushStrength)}|{F4(opc.brushSize)}|{opc.hitValidTerrain}");
        opcType.GetMethod("Set", flags).Invoke(opc, new object[] { true, hit, null, new Vector2(0.1f, 0.2f), 0.4f, 6.0f });
        Row("ctx.paint.set", $"{opc.brushTexture == null}|{V2(opc.uv)}|{F4(opc.brushStrength)}|{F4(opc.brushSize)}|{opc.hitValidTerrain}");
        opc.Repaint(RepaintFlags.UI | RepaintFlags.Scene);
#pragma warning disable 618
        opc.RepaintAllInspectors();
#pragma warning restore 618
        Row("ctx.paint.repaint", "OK");

        // Internal OnSceneGUIContext
        var osgType = asm.GetType("UnityEditor.TerrainTools.OnSceneGUIContext");
        var osg = (IOnSceneGUI)Activator.CreateInstance(osgType, flags, null, new object[] { null, hit, dummyTex, 0.5f, 10f, 42 }, null);
        Row("ctx.scene.init", $"{osg.sceneView == null}|{ReferenceEquals(osg.brushTexture, dummyTex)}|{F4(osg.brushStrength)}|{F4(osg.brushSize)}|{osg.hitValidTerrain}|{osg.controlId}");
        osgType.GetMethod("Set", flags).Invoke(osg, new object[] { null, true, hit, null, 0.9f, 20f, 99 });
        Row("ctx.scene.set", $"{osg.brushTexture == null}|{F4(osg.brushStrength)}|{F4(osg.brushSize)}|{osg.hitValidTerrain}|{osg.controlId}");
        osg.Repaint(RepaintFlags.UI | RepaintFlags.Scene);
        Row("ctx.scene.repaint", "OK");
    }

    void ProbeSpriteMetaData()
    {
        SpriteMetaData def = default;
        Row("smd.def", $"{def.name ?? "<null>"}|{R4(def.rect)}|{def.alignment}|{V2(def.pivot)}|{V4(def.border)}");

        var smd = new SpriteMetaData
        {
            name = "Tile_0",
            rect = new Rect(1f, 2f, 32f, 64f),
            alignment = 9,
            pivot = new Vector2(0.25f, 0.75f),
            border = new Vector4(1f, 2f, 3f, 4f)
        };
        var customField = typeof(SpriteMetaData).GetField("customData", BindingFlags.Instance | BindingFlags.NonPublic | BindingFlags.Public);
        object boxed = smd;
        customField.SetValue(boxed, "meta-custom");
        smd = (SpriteMetaData)boxed;
        Row("smd.set", $"{smd.name}|{R4(smd.rect)}|{smd.alignment}|{V2(smd.pivot)}|{V4(smd.border)}|{customField.GetValue(smd)}");
    }
#endif
}
