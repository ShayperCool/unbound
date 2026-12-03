using System;
using System.Collections;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Text;
using UnityEngine;
using UnityEngine.Experimental.Rendering;
using UnityEngine.Rendering;

/// <summary>
/// Measures <see cref="GraphicsTexture"/>, <see cref="GraphicsTextureDescriptor"/>,
/// <see cref="Texture.graphicsTexture"/>, <see cref="GraphicsTexture.active"/>, and all
/// <see cref="Graphics"/> <c>GraphicsTexture</c> and <c>BlitMultiTap</c> overloads in
/// Unity 6000.0.71f1. Writes <c>values.jsonl</c> into <c>GRAPHICS_TEXTURE_OUT</c> and exits.
/// </summary>
public sealed class GraphicsTextureProbe : MonoBehaviour
{
    readonly StringBuilder m_Out = new StringBuilder();
    readonly List<UnityEngine.Object> m_Owned = new List<UnityEngine.Object>();
    readonly List<GraphicsTexture> m_OwnedGt = new List<GraphicsTexture>();
    readonly List<string> m_Logs = new List<string>();

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Boot() => new GameObject("GraphicsTextureProbe").AddComponent<GraphicsTextureProbe>();

    static string Esc(string s) => s == null ? "" : s.Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\n", "\\n").Replace("\r", "\\r");
    static string F(float v) => float.IsNaN(v) ? "NaN" : float.IsPositiveInfinity(v) ? "Inf" : float.IsNegativeInfinity(v) ? "-Inf" : v.ToString("F4", CultureInfo.InvariantCulture);

    void RecStr(string key, string val) =>
        m_Out.Append("{\"k\":\"").Append(Esc(key)).Append("\",\"v\":\"").Append(Esc(val)).Append("\"}\n");

    void RecInt(string key, int val) =>
        m_Out.Append("{\"k\":\"").Append(Esc(key)).Append("\",\"v\":").Append(val.ToString(CultureInfo.InvariantCulture)).Append("}\n");

    void RecBool(string key, bool val) =>
        m_Out.Append("{\"k\":\"").Append(Esc(key)).Append("\",\"v\":").Append(val ? "true" : "false").Append("}\n");

    string FmtDesc(GraphicsTextureDescriptor d) =>
        string.Format(CultureInfo.InvariantCulture,
            "w={0}|h={1}|d={2}|arr={3}|fmt={4}|dim={5}|mip={6}|ms={7}|flg={8}",
            d.width, d.height, d.depth, d.arrayLength, (int)d.format, (int)d.dimension, d.mipCount, d.numSamples, (int)d.flags);

    string TryDesc(GraphicsTexture gt)
    {
        if (gt == null) return "null";
        try { return FmtDesc(gt.descriptor); }
        catch (Exception ex) { return "EX:" + ex.GetType().Name; }
    }

    string TryState(GraphicsTexture gt)
    {
        if (gt == null) return "null";
        try { return gt.state.ToString(); }
        catch (Exception ex) { return "EX:" + ex.GetType().Name; }
    }

    string FmtColor(Color c) =>
        string.Format(CultureInfo.InvariantCulture, "{0:F3},{1:F3},{2:F3},{3:F3}", c.r, c.g, c.b, c.a);

    void OnLog(string condition, string stackTrace, LogType type)
    {
        if (type == LogType.Error || type == LogType.Warning || type == LogType.Exception || type == LogType.Assert)
            m_Logs.Add(type + ":" + condition);
    }

    string CaptureLogs(Action action)
    {
        m_Logs.Clear();
        string exTag = "";
        try { action(); }
        catch (Exception ex) { exTag = "EX:" + ex.GetType().Name + "|"; }
        return exTag + (m_Logs.Count == 0 ? "ok" : string.Join(";", m_Logs));
    }

    GraphicsTexture Own(GraphicsTexture gt) { if (gt != null) m_OwnedGt.Add(gt); return gt; }

    IEnumerator Start()
    {
        yield return null;
        Application.logMessageReceived += OnLog;
        int exitCode = 0;
        var steps = RunAll();
        while (true)
        {
            bool hasNext = false;
            try { hasNext = steps.MoveNext(); }
            catch (Exception ex)
            {
                Debug.LogException(ex);
                exitCode = 1;
                break;
            }
            if (!hasNext) break;
            yield return steps.Current;
        }
        try
        {
            if (exitCode == 0)
            {
                m_Out.Append("{\"k\":\"complete\",\"v\":true}\n");
                var dir = Environment.GetEnvironmentVariable("GRAPHICS_TEXTURE_OUT");
                if (!string.IsNullOrEmpty(dir))
                {
                    Directory.CreateDirectory(dir);
                    File.WriteAllText(Path.Combine(dir, "values.jsonl"), m_Out.ToString());
                }
                else
                {
                    Debug.Log(m_Out.ToString());
                }
            }
        }
        finally
        {
            Application.logMessageReceived -= OnLog;
            RenderTexture.active = null;
            foreach (var gt in m_OwnedGt)
            {
                try { gt?.Dispose(); } catch { }
            }
            m_OwnedGt.Clear();
            foreach (var obj in m_Owned)
                if (obj != null) DestroyImmediate(obj);
            m_Owned.Clear();
        }

#if UNITY_EDITOR
        UnityEditor.EditorApplication.Exit(exitCode);
#else
        Application.Quit(exitCode);
#endif
    }

    IEnumerator RunAll()
    {
        // --- 1. GraphicsTextureDescriptor defaults ---
        var defDesc = new GraphicsTextureDescriptor();
        RecStr("desc.default", FmtDesc(defDesc));
        var zeroDesc = default(GraphicsTextureDescriptor);
        RecStr("desc.zero", FmtDesc(zeroDesc));

        // --- 2. Standalone GraphicsTexture construction, state, descriptor, Dispose ---
        var rtDesc = new GraphicsTextureDescriptor
        {
            width = 16,
            height = 16,
            depth = 1,
            arrayLength = 0,
            format = GraphicsFormat.R32G32B32A32_SFloat,
            dimension = TextureDimension.Tex2D,
            mipCount = 1,
            numSamples = 1,
            flags = GraphicsTextureDescriptorFlags.RenderTarget,
        };
        var rtDescArr1 = rtDesc;
        rtDescArr1.arrayLength = 1;
        RecStr("standalone.rtArr1.log", CaptureLogs(() => { var g = new GraphicsTexture(rtDescArr1); RecStr("standalone.rtArr1.desc", TryDesc(g)); g.Dispose(); }));
        var gtRt = Own(new GraphicsTexture(rtDesc));
        RecStr("standalone.rt.state0", TryState(gtRt));
        RecStr("standalone.rt.desc0", TryDesc(gtRt));

        var texDesc = new GraphicsTextureDescriptor
        {
            width = 16,
            height = 16,
            depth = 1,
            arrayLength = 0,
            format = GraphicsFormat.R8G8B8A8_UNorm,
            dimension = TextureDimension.Tex2D,
            mipCount = 1,
            numSamples = 1,
            flags = GraphicsTextureDescriptorFlags.None,
        };
        var gtTex = Own(new GraphicsTexture(texDesc));
        RecStr("standalone.tex.state0", TryState(gtTex));
        RecStr("standalone.tex.desc0", TryDesc(gtTex));

        var texMip0Desc = texDesc;
        texMip0Desc.mipCount = 0;
        RecStr("standalone.texMip0.log", CaptureLogs(() => { var g = new GraphicsTexture(texMip0Desc); RecStr("standalone.texMip0.desc", TryDesc(g)); g.Dispose(); }));

        var arrDesc = new GraphicsTextureDescriptor
        {
            width = 8,
            height = 8,
            depth = 1,
            arrayLength = 3,
            format = GraphicsFormat.R32G32B32A32_SFloat,
            dimension = TextureDimension.Tex2DArray,
            mipCount = 1,
            numSamples = 1,
            flags = GraphicsTextureDescriptorFlags.RenderTarget,
        };
        var gtArr = Own(new GraphicsTexture(arrDesc));
        RecStr("standalone.arr.desc0", TryDesc(gtArr));

        var cubeDesc = new GraphicsTextureDescriptor
        {
            width = 8,
            height = 8,
            depth = 1,
            arrayLength = 0,
            format = GraphicsFormat.R32G32B32A32_SFloat,
            dimension = TextureDimension.Cube,
            mipCount = 1,
            numSamples = 1,
            flags = GraphicsTextureDescriptorFlags.RenderTarget,
        };
        GraphicsTexture gtCube = null;
        RecStr("standalone.cube.arr0", CaptureLogs(() => { gtCube = Own(new GraphicsTexture(cubeDesc)); }));
        if (gtCube == null)
        {
            cubeDesc.arrayLength = 6;
            gtCube = Own(new GraphicsTexture(cubeDesc));
        }
        RecStr("standalone.cube.desc0", TryDesc(gtCube));

        // Wait one frame for render-thread init
        yield return null;
        RecStr("standalone.rt.state1", TryState(gtRt));
        RecStr("standalone.rt.desc1", TryDesc(gtRt));
        RecStr("standalone.tex.state1", TryState(gtTex));
        RecStr("standalone.tex.desc1", TryDesc(gtTex));

        // Invalid descriptors
        var badZero = default(GraphicsTextureDescriptor);
        RecStr("standalone.invalidZero", CaptureLogs(() => { var g = new GraphicsTexture(badZero); RecStr("standalone.invalidZero.state", TryState(g)); RecStr("standalone.invalidZero.desc", TryDesc(g)); g.Dispose(); }));

        var badRwMsaa = new GraphicsTextureDescriptor
        {
            width = 8, height = 8, depth = 1, arrayLength = 1,
            format = GraphicsFormat.R8G8B8A8_UNorm, dimension = TextureDimension.Tex2D,
            mipCount = 1, numSamples = 4,
            flags = GraphicsTextureDescriptorFlags.RenderTarget | GraphicsTextureDescriptorFlags.RandomWriteTarget,
        };
        RecStr("standalone.invalidRwMsaa", CaptureLogs(() => { var g = new GraphicsTexture(badRwMsaa); RecStr("standalone.invalidRwMsaa.state", TryState(g)); g.Dispose(); }));

        // Dispose lifecycle
        var gtTemp = new GraphicsTexture(rtDesc);
        yield return null;
        RecStr("dispose.before", TryState(gtTemp));
        gtTemp.Dispose();
        RecStr("dispose.immediateState", TryState(gtTemp));
        RecStr("dispose.immediateDesc", TryDesc(gtTemp));
        yield return null;
        RecStr("dispose.afterFrameState", TryState(gtTemp));
        RecStr("dispose.doubleDispose", CaptureLogs(() => gtTemp.Dispose()));

        // --- 3. Texture.graphicsTexture across texture subclasses ---
        var t2dUnapplied = new Texture2D(8, 8, TextureFormat.RGBA32, true, true);
        m_Owned.Add(t2dUnapplied);
        RecStr("tex2d.beforeApply.state", TryState(t2dUnapplied.graphicsTexture));
        RecStr("tex2d.beforeApply.desc", TryDesc(t2dUnapplied.graphicsTexture));
        t2dUnapplied.SetPixel(0, 0, new Color(1f, 0.25f, 0.5f, 1f));
        t2dUnapplied.Apply(false, false);
        yield return null;
        var t2dGt1 = t2dUnapplied.graphicsTexture;
        var t2dGt2 = t2dUnapplied.graphicsTexture;
        RecStr("tex2d.afterApply.state", TryState(t2dGt1));
        RecStr("tex2d.afterApply.desc", TryDesc(t2dGt1));
        RecBool("tex2d.sameRef", ReferenceEquals(t2dGt1, t2dGt2));

        var rtUncreated = new RenderTexture(16, 16, 0, GraphicsFormat.R32G32B32A32_SFloat);
        m_Owned.Add(rtUncreated);
        RecStr("rt.uncreated.state", TryState(rtUncreated.graphicsTexture));
        RecStr("rt.uncreated.desc", TryDesc(rtUncreated.graphicsTexture));
        rtUncreated.Create();
        yield return null;
        var rtGt1 = rtUncreated.graphicsTexture;
        RecStr("rt.created.state", TryState(rtGt1));
        RecStr("rt.created.desc", TryDesc(rtGt1));
        rtUncreated.Release();
        yield return null;
        RecStr("rt.released.state", TryState(rtUncreated.graphicsTexture));

        var texArr = new Texture2DArray(8, 8, 3, GraphicsFormat.R8G8B8A8_UNorm, TextureCreationFlags.None);
        m_Owned.Add(texArr);
        texArr.Apply(false, false);
        yield return null;
        RecStr("texArr.state", TryState(texArr.graphicsTexture));
        RecStr("texArr.desc", TryDesc(texArr.graphicsTexture));

        var cubemap = new Cubemap(8, GraphicsFormat.R8G8B8A8_UNorm, TextureCreationFlags.None);
        m_Owned.Add(cubemap);
        cubemap.Apply(false, false);
        yield return null;
        RecStr("cubemap.state", TryState(cubemap.graphicsTexture));
        RecStr("cubemap.desc", TryDesc(cubemap.graphicsTexture));

        var tex3d = new Texture3D(4, 4, 4, GraphicsFormat.R8G8B8A8_UNorm, TextureCreationFlags.None);
        m_Owned.Add(tex3d);
        tex3d.Apply(false, false);
        yield return null;
        RecStr("tex3d.state", TryState(tex3d.graphicsTexture));
        RecStr("tex3d.desc", TryDesc(tex3d.graphicsTexture));

        // --- 4. GraphicsTexture.active & Graphics.SetRenderTarget(GraphicsTexture, ...) ---
        RenderTexture.active = null;
        RecBool("active.defaultNull", GraphicsTexture.active == null);

        var rtA = new RenderTexture(16, 16, 0, GraphicsFormat.R32G32B32A32_SFloat) { filterMode = FilterMode.Point };
        rtA.Create();
        m_Owned.Add(rtA);
        var rtB = new RenderTexture(16, 16, 0, GraphicsFormat.R32G32B32A32_SFloat) { filterMode = FilterMode.Point };
        rtB.Create();
        m_Owned.Add(rtB);
        var readFloat = new Texture2D(16, 16, TextureFormat.RGBAFloat, false);
        m_Owned.Add(readFloat);

        Color ReadActivePixel(int x, int y)
        {
            readFloat.ReadPixels(new Rect(0, 0, 16, 16), 0, 0);
            readFloat.Apply(false, false);
            return readFloat.GetPixel(x, y);
        }

        RenderTexture.active = rtA;
        RecBool("active.afterRtSet.nonNull", GraphicsTexture.active != null);
        RecStr("active.afterRtSet.desc", TryDesc(GraphicsTexture.active));

        // Set GraphicsTexture.active to standalone RT GraphicsTexture
        GraphicsTexture.active = gtRt;
        RecBool("active.afterGtSet.rtActiveNull", RenderTexture.active == null);
        RecBool("active.afterGtSet.gtNonNull", GraphicsTexture.active != null);
        GL.Clear(false, true, new Color(0.25f, 0.5f, 0.75f, 1f));
        RecStr("active.standaloneClearRead", FmtColor(ReadActivePixel(4, 4)));

        // Set GraphicsTexture.active to rtB.graphicsTexture
        GraphicsTexture.active = rtB.graphicsTexture;
        RecBool("active.afterRtGtSet.rtActiveIsRtB", RenderTexture.active == rtB);
        RecBool("active.afterRtGtSet.rtActiveNull", RenderTexture.active == null);
        GL.Clear(false, true, new Color(0.125f, 0.375f, 0.625f, 1f));
        RenderTexture.active = rtB;
        RecStr("active.rtGtClearRead", FmtColor(ReadActivePixel(4, 4)));

        // Setting non-RT GraphicsTexture as active
        GraphicsTexture.active = gtRt;
        RecStr("active.nonRtLog", CaptureLogs(() => GraphicsTexture.active = gtTex));
        RecStr("active.afterNonRtDesc", TryDesc(GraphicsTexture.active));

        // Graphics.SetRenderTarget(GraphicsTexture, mip, face, slice)
        Graphics.SetRenderTarget(gtRt, 0, CubemapFace.Unknown, 0);
        GL.Clear(false, true, new Color(0.8f, 0.2f, 0.1f, 1f));
        RecStr("setRt.2d", FmtColor(ReadActivePixel(8, 8)));

        // 2D array slice 1 via Graphics.SetRenderTarget(gtArr, ...)
        Graphics.SetRenderTarget(gtArr, 0, CubemapFace.Unknown, 0);
        GL.Clear(false, true, new Color(1f, 0f, 0f, 1f));
        Graphics.SetRenderTarget(gtArr, 0, CubemapFace.Unknown, 1);
        GL.Clear(false, true, new Color(0f, 1f, 0f, 1f));
        Graphics.SetRenderTarget(gtArr, 0, CubemapFace.Unknown, 2);
        GL.Clear(false, true, new Color(0f, 0f, 1f, 1f));
        // Copy 8x8 into 16x16 via region copy
        var rt8 = new RenderTexture(8, 8, 0, GraphicsFormat.R32G32B32A32_SFloat) { filterMode = FilterMode.Point };
        rt8.Create();
        m_Owned.Add(rt8);
        var read8 = new Texture2D(8, 8, TextureFormat.RGBAFloat, false);
        m_Owned.Add(read8);
        Color ReadRt8(RenderTexture r)
        {
            RenderTexture.active = r;
            read8.ReadPixels(new Rect(0, 0, 8, 8), 0, 0);
            read8.Apply(false, false);
            return read8.GetPixel(2, 2);
        }
        Graphics.CopyTexture(gtArr, 0, rt8.graphicsTexture, 0);
        RecStr("setRt.arr.slice0", FmtColor(ReadRt8(rt8)));
        Graphics.CopyTexture(gtArr, 1, rt8.graphicsTexture, 0);
        RecStr("setRt.arr.slice1", FmtColor(ReadRt8(rt8)));
        Graphics.CopyTexture(gtArr, 2, rt8.graphicsTexture, 0);
        RecStr("setRt.arr.slice2", FmtColor(ReadRt8(rt8)));

        // Cubemap face +Y via Graphics.SetRenderTarget(gtCube, 0, CubemapFace.PositiveY, 0)
        Graphics.SetRenderTarget(gtCube, 0, CubemapFace.PositiveX, 0);
        GL.Clear(false, true, new Color(0.9f, 0.1f, 0f, 1f));
        Graphics.SetRenderTarget(gtCube, 0, CubemapFace.PositiveY, 0);
        GL.Clear(false, true, new Color(0.1f, 0.9f, 0f, 1f));
        Graphics.CopyTexture(gtCube, (int)CubemapFace.PositiveX, rt8.graphicsTexture, 0);
        RecStr("setRt.cube.posX", FmtColor(ReadRt8(rt8)));
        Graphics.CopyTexture(gtCube, (int)CubemapFace.PositiveY, rt8.graphicsTexture, 0);
        RecStr("setRt.cube.posY", FmtColor(ReadRt8(rt8)));

        // Graphics.SetRenderTarget(null, ...)
        Graphics.SetRenderTarget((GraphicsTexture)null, 0, CubemapFace.Unknown, 0);
        RecBool("setRt.nullActive", GraphicsTexture.active == null);

        // SetRenderTarget on non-RT GraphicsTexture
        RecStr("setRt.nonRtLog", CaptureLogs(() => Graphics.SetRenderTarget(gtTex, 0, CubemapFace.Unknown, 0)));

        // --- 5. Graphics.CopyTexture(GraphicsTexture, ...) all 4 overloads ---
        Graphics.SetRenderTarget(gtRt, 0, CubemapFace.Unknown, 0);
        GL.Clear(false, true, new Color(0.2f, 0.4f, 0.6f, 1f));
        Graphics.CopyTexture(gtRt, rtA.graphicsTexture);
        RenderTexture.active = rtA;
        RecStr("copy.whole", FmtColor(ReadActivePixel(3, 3)));

        // Region copy: clear rtB to black, copy 4x4 from gtRt into (6,6) of rtB
        RenderTexture.active = rtB;
        GL.Clear(false, true, Color.black);
        Graphics.CopyTexture(gtRt, 0, 0, 0, 0, 4, 4, rtB.graphicsTexture, 0, 0, 6, 6);
        RenderTexture.active = rtB;
        RecStr("copy.region.inside", FmtColor(ReadActivePixel(7, 7)));
        RecStr("copy.region.outside", FmtColor(ReadActivePixel(1, 1)));

        // Mip copy: 16x16 mip 0 (16x16) -> mip 1 (8x8)
        var rtMip = new RenderTexture(16, 16, 0, GraphicsFormat.R32G32B32A32_SFloat) { useMipMap = true, autoGenerateMips = false, filterMode = FilterMode.Point };
        rtMip.Create();
        m_Owned.Add(rtMip);
        Graphics.SetRenderTarget(rtMip.graphicsTexture, 1, CubemapFace.Unknown, 0);
        GL.Clear(false, true, new Color(0.75f, 0.25f, 0.5f, 1f));
        Graphics.CopyTexture(rtMip.graphicsTexture, 0, 1, rt8.graphicsTexture, 0, 0);
        RecStr("copy.mip1", FmtColor(ReadRt8(rt8)));

        // CopyTexture null error
        RecStr("copy.nullSrc", CaptureLogs(() => Graphics.CopyTexture((GraphicsTexture)null, rtA.graphicsTexture)));

        // --- 6. Graphics.ConvertTexture(GraphicsTexture, ...) ---
        var srcTex = new Texture2D(4, 4, TextureFormat.RGBA32, false, true) { filterMode = FilterMode.Point };
        m_Owned.Add(srcTex);
        for (int y = 0; y < 4; y++)
            for (int x = 0; x < 4; x++)
                srcTex.SetPixel(x, y, new Color((x + 0.5f) / 4f, (y + 0.5f) / 4f, 0.5f, 1f));
        srcTex.Apply(false, false);

        var dstTex = new Texture2D(8, 8, TextureFormat.RGBAFloat, false, true) { filterMode = FilterMode.Point };
        m_Owned.Add(dstTex);
        dstTex.Apply(false, false);
        yield return null;

        bool convOk = false;
        string convLog = CaptureLogs(() => convOk = Graphics.ConvertTexture(srcTex.graphicsTexture, dstTex.graphicsTexture));
        RecBool("convert.2d.ret", convOk);
        RecStr("convert.2d.log", convLog);
        Graphics.CopyTexture(dstTex.graphicsTexture, rt8.graphicsTexture);
        RecStr("convert.2d.pixel", FmtColor(ReadRt8(rt8)));

        // ConvertTexture into 2DArray slice 1
        var dstArrTex = new Texture2DArray(8, 8, 2, GraphicsFormat.R32G32B32A32_SFloat, TextureCreationFlags.None);
        m_Owned.Add(dstArrTex);
        dstArrTex.Apply(false, false);
        yield return null;
        bool convArrOk = false;
        string convArrLog = CaptureLogs(() => convArrOk = Graphics.ConvertTexture(srcTex.graphicsTexture, 0, dstArrTex.graphicsTexture, 1));
        RecBool("convert.arr.ret", convArrOk);
        RecStr("convert.arr.log", convArrLog);
        Graphics.CopyTexture(dstArrTex.graphicsTexture, 1, rt8.graphicsTexture, 0);
        RecStr("convert.arr.slice1", FmtColor(ReadRt8(rt8)));

        // ConvertTexture into RenderTarget destination (expected error/false)
        bool convRtOk = false;
        string convRtLog = CaptureLogs(() => convRtOk = Graphics.ConvertTexture(srcTex.graphicsTexture, rt8.graphicsTexture));
        RecBool("convert.rtDst.ret", convRtOk);
        RecStr("convert.rtDst.log", convRtLog);

        // ConvertTexture from standalone 2D RenderTarget GraphicsTexture (4x4 RGBA8 -> 8x8 RGBAFloat Texture2D)
        var gtConvSrc = Own(new GraphicsTexture(new GraphicsTextureDescriptor
        {
            width = 4, height = 4, depth = 1, arrayLength = 0,
            format = GraphicsFormat.R8G8B8A8_UNorm, dimension = TextureDimension.Tex2D,
            mipCount = 1, numSamples = 1, flags = GraphicsTextureDescriptorFlags.RenderTarget,
        }));
        var dstTexStand = new Texture2D(8, 8, TextureFormat.RGBAFloat, false, true) { filterMode = FilterMode.Point };
        m_Owned.Add(dstTexStand);
        dstTexStand.Apply(false, false);
        yield return null;
        GraphicsTexture.active = gtConvSrc;
        GL.Clear(true, true, new Color(0.2f, 0.6f, 0.8f, 1.0f));
        GraphicsTexture.active = null;
        bool convStandOk = false;
        string convStandLog = CaptureLogs(() => convStandOk = Graphics.ConvertTexture(gtConvSrc, dstTexStand.graphicsTexture));
        RecBool("convert.standalone.ret", convStandOk);
        RecStr("convert.standalone.log", convStandLog);
        RenderTexture.active = rt8;
        GL.Clear(true, true, Color.black);
        RenderTexture.active = null;
        Graphics.CopyTexture(dstTexStand.graphicsTexture, rt8.graphicsTexture);
        RecStr("convert.standalone.pixel", FmtColor(ReadRt8(rt8)));

        // --- 7. Graphics.Blit(Texture, GraphicsTexture, ...) all 7 overloads ---
        var mtShader = Shader.Find("Hidden/GfxTexMultiTap");
        var mtMat = new Material(mtShader);
        m_Owned.Add(mtMat);
        mtMat.SetFloat("_Mode", 0f);
        mtMat.SetColor("_Tint", new Color(0.5f, 1f, 0.5f, 1f));

        // 7a. Blit(src, gt)
        Graphics.Blit(srcTex, gtRt);
        RecBool("blit.gt.activeMatches", GraphicsTexture.active != null);
        RecStr("blit.gt.plain", FmtColor(ReadActivePixel(2, 2)));

        // 7b. Blit(src, gt, scale, offset) -> map [0,1] to [0.5,1] in X, [0,0.5] in Y
        Graphics.Blit(srcTex, gtRt, new Vector2(0.5f, 0.5f), new Vector2(0.5f, 0f));
        RecStr("blit.gt.scaleOffset", FmtColor(ReadActivePixel(2, 2)));

        // 7c. Blit(src, gt, mat) -> runs all passes? Or pass 0 + pass 1?
        Graphics.Blit(srcTex, gtRt, mtMat);
        RecStr("blit.gt.matAll", FmtColor(ReadActivePixel(2, 2)));

        // 7d. Blit(src, gt, mat, pass=0) and pass=1
        Graphics.Blit(srcTex, gtRt, mtMat, 0);
        RecStr("blit.gt.matPass0", FmtColor(ReadActivePixel(2, 2)));
        Graphics.Blit(srcTex, gtRt, mtMat, 1);
        RecStr("blit.gt.matPass1", FmtColor(ReadActivePixel(2, 2)));

        // 7d2. Blit(src, mat, pass, slice) into currently active standalone GraphicsTexture
        GraphicsTexture.active = gtRt;
        GL.Clear(false, true, Color.black);
        Graphics.Blit(srcTex, mtMat, 0, 0);
        RecBool("blit.activeStandalone.stillActive", GraphicsTexture.active != null && RenderTexture.active == null);
        RecStr("blit.activeStandalone.pixel", FmtColor(ReadActivePixel(2, 2)));

        // 7e. Blit(src, gtArr, mat, pass=0, destDepthSlice=2)
        Graphics.Blit(srcTex, gtArr, mtMat, 0, 2);
        Graphics.CopyTexture(gtArr, 2, rt8.graphicsTexture, 0);
        RecStr("blit.gt.matPassSlice2", FmtColor(ReadRt8(rt8)));

        // 7f. Blit(srcArr, gtArr, srcSlice, dstSlice) and scale/offset slice overload
        var srcArr = new Texture2DArray(8, 8, 2, GraphicsFormat.R32G32B32A32_SFloat, TextureCreationFlags.None) { filterMode = FilterMode.Point };
        m_Owned.Add(srcArr);
        var c0 = new Color[64];
        var c1 = new Color[64];
        for (int i = 0; i < 64; i++) { c0[i] = new Color(0.9f, 0.2f, 0.1f, 1f); c1[i] = new Color(0.1f, 0.8f, 0.4f, 1f); }
        srcArr.SetPixels(c0, 0);
        srcArr.SetPixels(c1, 1);
        srcArr.Apply(false, false);
        yield return null;

        Graphics.Blit(srcArr, gtArr, 1, 0);
        Graphics.CopyTexture(gtArr, 0, rt8.graphicsTexture, 0);
        RecStr("blit.gt.sliceCopy", FmtColor(ReadRt8(rt8)));

        Graphics.Blit(srcTex, gtArr, new Vector2(0.5f, 0.5f), new Vector2(0.5f, 0.5f), 0, 1);
        Graphics.CopyTexture(gtArr, 1, rt8.graphicsTexture, 0);
        RecStr("blit.gt.scaleOffsetSlice", FmtColor(ReadRt8(rt8)));

        // --- 8. Graphics.BlitMultiTap (all 4 overloads: RenderTexture & GraphicsTexture, with & without destDepthSlice) ---
        var mtUvShader = Shader.Find("Hidden/GfxTexMultiTapUv");
        var mtUvMat = new Material(mtUvShader);
        m_Owned.Add(mtUvMat);

        var offsets = new[]
        {
            new Vector2(-1f, -1f),
            new Vector2(1f, -1f),
            new Vector2(-1f, 1f),
            new Vector2(2f, 0.5f),
        };

        // Measure exact TEXCOORD0..3 produced at center pixel (8,8) of 16x16 RT from 4x4 srcTex
        mtUvMat.SetFloat("_Mode", 1f); // outputs (uv0.x, uv0.y, uv1.x, uv1.y)
        Graphics.BlitMultiTap(srcTex, rtA, mtUvMat, offsets);
        RecBool("blitMt.rt.activeIsRtA", RenderTexture.active == rtA);
        RecStr("blitMt.rt.uv01", FmtColor(ReadActivePixel(8, 8)));

        mtUvMat.SetFloat("_Mode", 2f); // outputs (uv2.x, uv2.y, uv3.x, uv3.y)
        Graphics.BlitMultiTap(srcTex, rtA, mtUvMat, offsets);
        RecStr("blitMt.rt.uv23", FmtColor(ReadActivePixel(8, 8)));

        // Same for GraphicsTexture destination
        mtUvMat.SetFloat("_Mode", 1f);
        Graphics.BlitMultiTap(srcTex, gtRt, mtUvMat, offsets);
        RecBool("blitMt.gt.activeNonNull", GraphicsTexture.active != null);
        RecStr("blitMt.gt.uv01", FmtColor(ReadActivePixel(8, 8)));

        mtUvMat.SetFloat("_Mode", 2f);
        Graphics.BlitMultiTap(srcTex, gtRt, mtUvMat, offsets);
        RecStr("blitMt.gt.uv23", FmtColor(ReadActivePixel(8, 8)));

        // Actual 4-tap average sample of srcTex
        mtUvMat.SetFloat("_Mode", 3f);
        Graphics.BlitMultiTap(srcTex, rtA, mtUvMat, offsets);
        RecStr("blitMt.rt.sample4", FmtColor(ReadActivePixel(8, 8)));
        Graphics.BlitMultiTap(srcTex, gtRt, mtUvMat, offsets);
        RecStr("blitMt.gt.sample4", FmtColor(ReadActivePixel(8, 8)));

        // Single offset (how are unused uv1..uv3 populated?)
        mtUvMat.SetFloat("_Mode", 1f);
        Graphics.BlitMultiTap(srcTex, rtA, mtUvMat, new[] { new Vector2(1f, 2f) });
        RecStr("blitMt.singleOffset.uv01", FmtColor(ReadActivePixel(8, 8)));

        // Multi-pass material (draws all passes)
        Graphics.BlitMultiTap(srcTex, rtA, mtMat, offsets);
        RecStr("blitMt.rt.multiPass", FmtColor(ReadActivePixel(8, 8)));

        // destDepthSlice overloads on 2DArray RT and 2DArray GraphicsTexture
        var rtArr = new RenderTexture(8, 8, 0, GraphicsFormat.R32G32B32A32_SFloat)
        {
            dimension = TextureDimension.Tex2DArray,
            volumeDepth = 3,
            filterMode = FilterMode.Point,
        };
        rtArr.Create();
        m_Owned.Add(rtArr);

        mtUvMat.SetFloat("_Mode", 1f);
        Graphics.BlitMultiTap(srcTex, rtArr, mtUvMat, 2, offsets);
        Graphics.CopyTexture(rtArr, 2, rt8, 0);
        RecStr("blitMt.rtArr.slice2.uv01", FmtColor(ReadRt8(rt8)));

        Graphics.BlitMultiTap(srcTex, gtArr, mtUvMat, 1, offsets);
        Graphics.CopyTexture(gtArr, 1, rt8.graphicsTexture, 0);
        RecStr("blitMt.gtArr.slice1.uv01", FmtColor(ReadRt8(rt8)));

        // BlitMultiTap empty offsets validation
        RecStr("blitMt.emptyOffsets", CaptureLogs(() => Graphics.BlitMultiTap(srcTex, rtA, mtMat)));

        // Disposing active GraphicsTexture
        var gtAct = new GraphicsTexture(rtDesc);
        yield return null;
        GraphicsTexture.active = gtAct;
        RecStr("dispose.activeLog", CaptureLogs(() => gtAct.Dispose()));
        RecBool("dispose.activeCleared", GraphicsTexture.active == null);
    }
}
