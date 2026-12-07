using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Text;
using UnityEngine;
using UnityEngine.Experimental.Rendering;
using UnityEngine.Rendering;
using UnityEngine.UIElements;

public class UitkProbe : MonoBehaviour
{
    public UIDocument document;
    public Texture2D picture;

    static readonly CultureInfo Inv = CultureInfo.InvariantCulture;
    readonly StringBuilder m_Out = new StringBuilder();
    readonly List<string> m_Logs = new List<string>();
    readonly List<UnityEngine.Object> m_Owned = new List<UnityEngine.Object>();

    Material m_WriteMat;
    Material m_SampleMat;
    Material m_SampleCmpMat;
    RenderTexture m_SampleOut;
    Texture2D m_SampleRead;

    T Own<T>(T obj) where T : UnityEngine.Object { m_Owned.Add(obj); return obj; }

    void Start()
    {
        var outDir = Environment.GetEnvironmentVariable("DEPTHRT_OUT");
        if (string.IsNullOrEmpty(outDir))
            outDir = Path.Combine(Application.temporaryCachePath, "depthrt");
        Directory.CreateDirectory(outDir);
        var outPath = Path.Combine(outDir, "values.jsonl");

        Application.LogCallback onLog = (cond, _, type) =>
        {
            if (type == LogType.Error || type == LogType.Warning || type == LogType.Exception || type == LogType.Assert)
                m_Logs.Add(type + ":" + cond);
        };
        Application.logMessageReceived += onLog;

        try
        {
            m_WriteMat = Own(new Material(Shader.Find("Probe/DepthRt/WriteDepthPattern")));
            m_SampleMat = Own(new Material(Shader.Find("Probe/DepthRt/SampleDepthLevel")));
            m_SampleCmpMat = Own(new Material(Shader.Find("Probe/DepthRt/SampleDepthCmp")));
            m_SampleOut = Own(new RenderTexture(4, 4, 0, RenderTextureFormat.RFloat));
            m_SampleOut.Create();
            m_SampleRead = Own(new Texture2D(4, 4, TextureFormat.RFloat, false, true));

            Record("device.type", SystemInfo.graphicsDeviceType.ToString());
            Record("device.reversedZ", SystemInfo.usesReversedZBuffer ? "true" : "false");

            TestDescriptorsAndZeroDepth();
            TestBindClearDrawSample();
            TestReadPixelsAndAsyncReadback();
            TestCopyTexture();

            m_Out.Append("{\"k\":\"complete\",\"v\":true}\n");
        }
        catch (Exception ex)
        {
            Record("fatal", ex.GetType().Name + ": " + ex.Message);
        }
        finally
        {
            Application.logMessageReceived -= onLog;
            foreach (var o in m_Owned)
            {
                if (o is RenderTexture rt) rt.Release();
                if (o != null) DestroyImmediate(o);
            }
            File.WriteAllText(outPath, m_Out.ToString());
#if UNITY_EDITOR
            UnityEditor.EditorApplication.Exit(0);
#else
            Application.Quit(0);
#endif
        }
    }

    void Record(string key, string value)
    {
        m_Out.Append("{\"k\":").Append(JsonStr(key)).Append(",\"v\":").Append(JsonStr(value)).Append("}\n");
    }

    static string JsonStr(string s) =>
        "\"" + (s ?? "").Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\n", "\\n").Replace("\r", "\\r") + "\"";

    void RecordLogs(string prefix)
    {
        Record(prefix + ".logCount", m_Logs.Count.ToString(Inv));
        for (int i = 0; i < m_Logs.Count; i++)
            Record(prefix + ".log." + i, m_Logs[i]);
    }

    RenderTexture MakeDepthRt(int size, int depthBits, RenderTextureFormat fmt, bool useMipMap = false)
    {
        var rt = Own(new RenderTexture(size, size, depthBits, fmt));
        rt.filterMode = FilterMode.Point;
        rt.wrapMode = TextureWrapMode.Clamp;
        rt.useMipMap = useMipMap;
        rt.autoGenerateMips = false;
        rt.Create();
        return rt;
    }

    RenderTexture MakeColorRt(int size, int depthBits, RenderTextureFormat fmt)
    {
        var rt = Own(new RenderTexture(size, size, depthBits, fmt, RenderTextureReadWrite.Linear));
        rt.filterMode = FilterMode.Point;
        rt.wrapMode = TextureWrapMode.Clamp;
        rt.Create();
        return rt;
    }

    void FillPattern(RenderTexture rt, float d0, float d1, float d2, float d3, Color col, int mip = 0)
    {
        m_WriteMat.SetFloat("_D0", d0);
        m_WriteMat.SetFloat("_D1", d1);
        m_WriteMat.SetFloat("_D2", d2);
        m_WriteMat.SetFloat("_D3", d3);
        m_WriteMat.SetColor("_Col", col);
        using var cmd = new CommandBuffer();
        cmd.SetRenderTarget(rt, mip);
        cmd.DrawProcedural(Matrix4x4.identity, m_WriteMat, 0, MeshTopology.Triangles, 3, 1);
        Graphics.ExecuteCommandBuffer(cmd);
    }

    void ClearDepthOnly(RenderTexture rt, float depthValue, int mip = 0)
    {
        using var cmd = new CommandBuffer();
        cmd.SetRenderTarget(rt, mip);
        cmd.ClearRenderTarget(true, false, Color.black, depthValue);
        Graphics.ExecuteCommandBuffer(cmd);
    }

    string Sample4Quadrants(RenderTexture depthTex, bool shadowmapRaw = false, int mip = 0)
    {
        using var cmd = new CommandBuffer();
        if (shadowmapRaw)
            cmd.SetShadowSamplingMode(depthTex, ShadowSamplingMode.RawDepth);
        m_SampleMat.SetFloat("_Mip", mip);
        cmd.SetGlobalTexture("_DepthTex", depthTex);
        cmd.Blit(null, m_SampleOut, m_SampleMat);
        Graphics.ExecuteCommandBuffer(cmd);

        var prev = RenderTexture.active;
        RenderTexture.active = m_SampleOut;
        m_SampleRead.ReadPixels(new Rect(0, 0, 4, 4), 0, 0, false);
        m_SampleRead.Apply(false, false);
        RenderTexture.active = prev;

        int[] xs = { 0, 3, 0, 3 };
        int[] ys = { 0, 0, 3, 3 };
        var parts = new string[4];
        for (int i = 0; i < 4; i++)
        {
            float v = m_SampleRead.GetPixel(xs[i], ys[i]).r;
            parts[i] = Mathf.RoundToInt(v * 20f).ToString(Inv);
        }
        return string.Join(",", parts);
    }

    string Sample4QuadrantsCmp(RenderTexture shadowTex, float refDepth)
    {
        m_SampleCmpMat.SetFloat("_Ref", refDepth);
        using var cmd = new CommandBuffer();
        cmd.SetGlobalTexture("_DepthTex", shadowTex);
        cmd.Blit(null, m_SampleOut, m_SampleCmpMat);
        Graphics.ExecuteCommandBuffer(cmd);

        var prev = RenderTexture.active;
        RenderTexture.active = m_SampleOut;
        m_SampleRead.ReadPixels(new Rect(0, 0, 4, 4), 0, 0, false);
        m_SampleRead.Apply(false, false);
        RenderTexture.active = prev;

        int[] xs = { 0, 3, 0, 3 };
        int[] ys = { 0, 0, 3, 3 };
        var parts = new string[4];
        for (int i = 0; i < 4; i++)
        {
            float v = m_SampleRead.GetPixel(xs[i], ys[i]).r;
            parts[i] = Mathf.RoundToInt(v * 20f).ToString(Inv);
        }
        return string.Join(",", parts);
    }

    string ReadColorCenterHex(RenderTexture rt)
    {
        var tex = new Texture2D(1, 1, TextureFormat.RGBA32, false, true);
        var prev = RenderTexture.active;
        RenderTexture.active = rt;
        tex.ReadPixels(new Rect(1, 1, 1, 1), 0, 0, false);
        tex.Apply(false, false);
        RenderTexture.active = prev;
        var c = tex.GetPixels32()[0];
        DestroyImmediate(tex);
        return string.Format(Inv, "{0:x2}{1:x2}{2:x2}{3:x2}", c.r, c.g, c.b, c.a);
    }

    void TestDescriptorsAndZeroDepth()
    {
        m_Logs.Clear();
        var d24 = MakeDepthRt(4, 24, RenderTextureFormat.Depth);
        var d16 = MakeDepthRt(4, 16, RenderTextureFormat.Depth);
        var d32 = MakeDepthRt(4, 32, RenderTextureFormat.Depth);
        var s24 = MakeDepthRt(4, 24, RenderTextureFormat.Shadowmap);
        Record("desc.d24", $"{d24.graphicsFormat}|{d24.depthStencilFormat}|{d24.format}|{d24.depth}|{d24.descriptor.shadowSamplingMode}");
        Record("desc.d16", $"{d16.graphicsFormat}|{d16.depthStencilFormat}|{d16.format}|{d16.depth}|{d16.descriptor.shadowSamplingMode}");
        Record("desc.d32", $"{d32.graphicsFormat}|{d32.depthStencilFormat}|{d32.format}|{d32.depth}|{d32.descriptor.shadowSamplingMode}");
        Record("desc.s24", $"{s24.graphicsFormat}|{s24.depthStencilFormat}|{s24.format}|{s24.depth}|{s24.descriptor.shadowSamplingMode}");
        RecordLogs("desc.std");

        // Zero depth bits with Depth / Shadowmap format (check ctor vs Create timing)
        m_Logs.Clear();
        var d0 = Own(new RenderTexture(4, 4, 0, RenderTextureFormat.Depth));
        Record("desc.d0.ctorLogs", m_Logs.Count.ToString(Inv));
        bool d0Created = d0.Create();
        Record("desc.d0", $"{d0Created}|{d0.graphicsFormat}|{d0.depthStencilFormat}|{d0.format}|{d0.depth}");
        RecordLogs("desc.d0");

        m_Logs.Clear();
        var s0 = Own(new RenderTexture(4, 4, 0, RenderTextureFormat.Shadowmap));
        Record("desc.s0.ctorLogs", m_Logs.Count.ToString(Inv));
        bool s0Created = s0.Create();
        Record("desc.s0", $"{s0Created}|{s0.graphicsFormat}|{s0.depthStencilFormat}|{s0.format}|{s0.depth}");
        RecordLogs("desc.s0");

        // Descriptor with GraphicsFormat.None for BOTH color and depth (no depth buffer)
        m_Logs.Clear();
        var noneNoneDesc = new RenderTextureDescriptor(4, 4, GraphicsFormat.None, GraphicsFormat.None);
        var noneNone = Own(new RenderTexture(noneNoneDesc));
        Record("desc.none_none.ctorLogs", m_Logs.Count.ToString(Inv));
        bool nnCreated = noneNone.Create();
        Record("desc.none_none", $"{nnCreated}|{noneNone.graphicsFormat}|{noneNone.depthStencilFormat}|{noneNone.format}|{noneNone.depth}");
        if (nnCreated)
        {
            ClearDepthOnly(noneNone, 0.75f);
            Record("desc.none_none.after_clear", Sample4Quadrants(noneNone));
            FillPattern(noneNone, 0.2f, 0.4f, 0.6f, 0.8f, Color.white);
            Record("desc.none_none.after_draw", Sample4Quadrants(noneNone));
        }
        RecordLogs("desc.none_none");
    }

    void TestBindClearDrawSample()
    {
        // Control: ordinary Color+Depth RT
        var colorRt = MakeColorRt(4, 24, RenderTextureFormat.ARGB32);
        m_Logs.Clear();
        using (var cmd = new CommandBuffer())
        {
            cmd.SetRenderTarget(colorRt);
            cmd.ClearRenderTarget(true, true, new Color(0.25f, 0.5f, 0.75f, 1f), 0.75f);
            Graphics.ExecuteCommandBuffer(cmd);
        }
        Record("ctrl.color.clear_hex", ReadColorCenterHex(colorRt));
        FillPattern(colorRt, 0.2f, 0.4f, 0.6f, 0.8f, new Color(0.5f, 0.25f, 0.75f, 1f));
        Record("ctrl.color.draw_hex", ReadColorCenterHex(colorRt));
        RecordLogs("ctrl.color");

        // Depth24: clear vs draw control
        var depth24 = MakeDepthRt(4, 24, RenderTextureFormat.Depth);
        m_Logs.Clear();
        ClearDepthOnly(depth24, 0.75f);
        Record("bind.d24.after_clear", Sample4Quadrants(depth24));
        FillPattern(depth24, 0.2f, 0.4f, 0.6f, 0.8f, Color.white);
        Record("bind.d24.after_draw", Sample4Quadrants(depth24));

        // Bind via RenderTexture.active + GL.Clear + Graphics.Blit
        var prev = RenderTexture.active;
        RenderTexture.active = depth24;
        GL.Clear(true, false, Color.black, 0.35f);
        RenderTexture.active = prev;
        Record("bind.d24.after_gl_clear", Sample4Quadrants(depth24));

        m_WriteMat.SetFloat("_D0", 0.15f);
        m_WriteMat.SetFloat("_D1", 0.35f);
        m_WriteMat.SetFloat("_D2", 0.55f);
        m_WriteMat.SetFloat("_D3", 0.85f);
        Graphics.Blit(null, depth24, m_WriteMat, 1);
        Record("bind.d24.after_blit", Sample4Quadrants(depth24));

        // Bind via depthRt.colorBuffer + depthRt.depthBuffer
        using (var cmd = new CommandBuffer())
        {
            cmd.SetRenderTarget(depth24.colorBuffer, depth24.depthBuffer);
            cmd.ClearRenderTarget(true, false, Color.black, 0.65f);
            Graphics.ExecuteCommandBuffer(cmd);
        }
        Record("bind.d24.color_depth_buffers_clear", Sample4Quadrants(depth24));

        // Bind colorRt.colorBuffer + depth24.depthBuffer (cross-target)
        using (var cmd = new CommandBuffer())
        {
            cmd.SetRenderTarget(colorRt.colorBuffer, depth24.depthBuffer);
            cmd.ClearRenderTarget(true, true, new Color(0.1f, 0.2f, 0.3f, 1f), 0.9f);
            m_WriteMat.SetFloat("_D0", 0.25f);
            m_WriteMat.SetFloat("_D1", 0.45f);
            m_WriteMat.SetFloat("_D2", 0.65f);
            m_WriteMat.SetFloat("_D3", 0.95f);
            m_WriteMat.SetColor("_Col", new Color(0.75f, 0.5f, 0.25f, 1f));
            cmd.DrawProcedural(Matrix4x4.identity, m_WriteMat, 0, MeshTopology.Triangles, 3, 1);
            Graphics.ExecuteCommandBuffer(cmd);
        }
        Record("bind.cross.color_hex", ReadColorCenterHex(colorRt));
        Record("bind.cross.depth", Sample4Quadrants(depth24));
        RecordLogs("bind.d24");

        // Shadowmap24: clear + draw + RawDepth vs CompareDepths
        var shadow24 = MakeDepthRt(4, 24, RenderTextureFormat.Shadowmap);
        m_Logs.Clear();
        ClearDepthOnly(shadow24, 0.75f);
        Record("bind.s24.after_clear_raw", Sample4Quadrants(shadow24, shadowmapRaw: true));
        FillPattern(shadow24, 0.2f, 0.4f, 0.6f, 0.8f, Color.white);
        Record("bind.s24.after_draw_raw", Sample4Quadrants(shadow24, shadowmapRaw: true));
        Record("bind.s24.after_draw_cmp05", Sample4QuadrantsCmp(shadow24, 0.5f));
        RecordLogs("bind.s24");
    }

    void TestReadPixelsAndAsyncReadback()
    {
        var colorRt = MakeColorRt(4, 24, RenderTextureFormat.ARGB32);
        FillPattern(colorRt, 0.2f, 0.4f, 0.6f, 0.8f, new Color(0.125f, 0.375f, 0.625f, 1f));

        var depth24 = MakeDepthRt(4, 24, RenderTextureFormat.Depth);
        FillPattern(depth24, 0.2f, 0.4f, 0.6f, 0.8f, Color.white);

        var depth16 = MakeDepthRt(4, 16, RenderTextureFormat.Depth);
        FillPattern(depth16, 0.2f, 0.4f, 0.6f, 0.8f, Color.white);

        var shadow24 = MakeDepthRt(4, 24, RenderTextureFormat.Shadowmap);
        FillPattern(shadow24, 0.2f, 0.4f, 0.6f, 0.8f, Color.white);

        bool gl = SystemInfo.graphicsDeviceType == GraphicsDeviceType.OpenGLCore;

        void RunReadPixelsCase(string name, RenderTexture src, TextureFormat dstFmt, bool recordPixels)
        {
            var dst = new Texture2D(4, 4, dstFmt, false, true);
            var sentinel = new Color32(0xaa, 0x55, 0xcc, 0xff);
            var init = new Color32[16];
            for (int i = 0; i < init.Length; i++) init[i] = sentinel;
            dst.SetPixels32(init);
            dst.Apply(false, false);

            m_Logs.Clear();
            var prev = RenderTexture.active;
            RenderTexture.active = src;
            dst.ReadPixels(new Rect(0, 0, 4, 4), 0, 0, false);
            dst.Apply(false, false);
            RenderTexture.active = prev;

            if (recordPixels)
            {
                var p = dst.GetPixels32()[0];
                var p3 = dst.GetPixels32()[15];
                Record(name + ".px0", string.Format(Inv, "{0:x2}{1:x2}{2:x2}{3:x2}", p.r, p.g, p.b, p.a));
                Record(name + ".px15", string.Format(Inv, "{0:x2}{1:x2}{2:x2}{3:x2}", p3.r, p3.g, p3.b, p3.a));
            }
            RecordLogs(name);
            DestroyImmediate(dst);
        }

        // Control: color RT always reads deterministic drawn pixels.
        RunReadPixelsCase("readpixels.ctrl.color.rgba32", colorRt, TextureFormat.RGBA32, recordPixels: true);
        // On OpenGL Core, ReadPixels on a depth-only RT reads uninitialized heap bytes (non-deterministic across runs);
        // on Vulkan, ReadPixels leaves the destination Texture2D untouched (deterministic sentinel).
        RunReadPixelsCase("readpixels.d24.rgba32", depth24, TextureFormat.RGBA32, recordPixels: !gl);
        RunReadPixelsCase("readpixels.d24.rgbafloat", depth24, TextureFormat.RGBAFloat, recordPixels: !gl);
        RunReadPixelsCase("readpixels.d16.rgba32", depth16, TextureFormat.RGBA32, recordPixels: !gl);
        RunReadPixelsCase("readpixels.s24.rgba32", shadow24, TextureFormat.RGBA32, recordPixels: !gl);

        void RunAsyncCase(string name, RenderTexture src)
        {
            m_Logs.Clear();
            var req = AsyncGPUReadback.Request(src);
            req.WaitForCompletion();
            Record(name + ".state", $"{req.done}|{req.hasError}");
            if (req.done && !req.hasError)
            {
                var data = req.GetData<byte>();
                Record(name + ".len", data.Length.ToString(Inv));
            }
            RecordLogs(name);
        }

        RunAsyncCase("async.ctrl.color", colorRt);
        RunAsyncCase("async.d24", depth24);
        RunAsyncCase("async.d16", depth16);
        RunAsyncCase("async.s24", shadow24);
    }

    void TestCopyTexture()
    {
        // Control: Color -> Color (whole)
        var colSrc = MakeColorRt(4, 0, RenderTextureFormat.ARGB32);
        var colDst = MakeColorRt(4, 0, RenderTextureFormat.ARGB32);
        FillPattern(colSrc, 0.2f, 0.4f, 0.6f, 0.8f, new Color(0.25f, 0.75f, 0.5f, 1f));
        FillPattern(colDst, 0.1f, 0.1f, 0.1f, 0.1f, new Color(0.9f, 0.1f, 0.1f, 1f));
        m_Logs.Clear();
        Graphics.CopyTexture(colSrc, colDst);
        Record("copy.ctrl.col2col.whole", ReadColorCenterHex(colDst));
        RecordLogs("copy.ctrl.col2col.whole");

        // Depth24 -> Depth24 (whole, elem/mip, full-region, sub-region, CommandBuffer)
        var d24Src = MakeDepthRt(4, 24, RenderTextureFormat.Depth);
        var d24Dst = MakeDepthRt(4, 24, RenderTextureFormat.Depth);
        FillPattern(d24Src, 0.2f, 0.4f, 0.6f, 0.8f, Color.white);

        ClearDepthOnly(d24Dst, 0.1f);
        m_Logs.Clear();
        Graphics.CopyTexture(d24Src, d24Dst);
        Record("copy.d24_to_d24.whole", Sample4Quadrants(d24Dst));
        RecordLogs("copy.d24_to_d24.whole");

        ClearDepthOnly(d24Dst, 0.1f);
        m_Logs.Clear();
        Graphics.CopyTexture(d24Src, 0, 0, d24Dst, 0, 0);
        Record("copy.d24_to_d24.elem", Sample4Quadrants(d24Dst));
        RecordLogs("copy.d24_to_d24.elem");

        // Full-subresource region copy (0,0,4,4 -> 0,0) control
        ClearDepthOnly(d24Dst, 0.1f);
        m_Logs.Clear();
        Graphics.CopyTexture(d24Src, 0, 0, 0, 0, 4, 4, d24Dst, 0, 0, 0, 0);
        Record("copy.d24_to_d24.full_region", Sample4Quadrants(d24Dst));
        RecordLogs("copy.d24_to_d24.full_region");

        // Sub-region copy (2x2) -> refused on depth resource
        ClearDepthOnly(d24Dst, 0.1f);
        m_Logs.Clear();
        Graphics.CopyTexture(d24Src, 0, 0, 2, 2, 2, 2, d24Dst, 0, 0, 0, 0);
        Record("copy.d24_to_d24.region", Sample4Quadrants(d24Dst));
        RecordLogs("copy.d24_to_d24.region");

        // CommandBuffer.CopyTexture Depth24 -> Depth24 (whole + full-region + sub-region)
        ClearDepthOnly(d24Dst, 0.1f);
        m_Logs.Clear();
        using (var cmd = new CommandBuffer())
        {
            cmd.CopyTexture(d24Src, d24Dst);
            Graphics.ExecuteCommandBuffer(cmd);
        }
        Record("copy.cmd.d24_to_d24.whole", Sample4Quadrants(d24Dst));
        RecordLogs("copy.cmd.d24_to_d24.whole");

        ClearDepthOnly(d24Dst, 0.1f);
        m_Logs.Clear();
        using (var cmd = new CommandBuffer())
        {
            cmd.CopyTexture(d24Src, 0, 0, 0, 0, 4, 4, d24Dst, 0, 0, 0, 0);
            Graphics.ExecuteCommandBuffer(cmd);
        }
        Record("copy.cmd.d24_to_d24.full_region", Sample4Quadrants(d24Dst));
        RecordLogs("copy.cmd.d24_to_d24.full_region");

        ClearDepthOnly(d24Dst, 0.1f);
        m_Logs.Clear();
        using (var cmd = new CommandBuffer())
        {
            cmd.CopyTexture(d24Src, 0, 0, 2, 0, 2, 2, d24Dst, 0, 0, 0, 2);
            Graphics.ExecuteCommandBuffer(cmd);
        }
        Record("copy.cmd.d24_to_d24.region", Sample4Quadrants(d24Dst));
        RecordLogs("copy.cmd.d24_to_d24.region");

        // Depth16 -> Depth16 (whole + sub-region)
        var d16Src = MakeDepthRt(4, 16, RenderTextureFormat.Depth);
        var d16Dst = MakeDepthRt(4, 16, RenderTextureFormat.Depth);
        FillPattern(d16Src, 0.2f, 0.4f, 0.6f, 0.8f, Color.white);
        ClearDepthOnly(d16Dst, 0.1f);
        m_Logs.Clear();
        Graphics.CopyTexture(d16Src, d16Dst);
        Record("copy.d16_to_d16.whole", Sample4Quadrants(d16Dst));
        RecordLogs("copy.d16_to_d16.whole");

        ClearDepthOnly(d16Dst, 0.1f);
        m_Logs.Clear();
        Graphics.CopyTexture(d16Src, 0, 0, 2, 2, 2, 2, d16Dst, 0, 0, 0, 0);
        Record("copy.d16_to_d16.region", Sample4Quadrants(d16Dst));
        RecordLogs("copy.d16_to_d16.region");

        // Shadowmap24 -> Shadowmap24 (whole + sub-region)
        var s24Src = MakeDepthRt(4, 24, RenderTextureFormat.Shadowmap);
        var s24Dst = MakeDepthRt(4, 24, RenderTextureFormat.Shadowmap);
        FillPattern(s24Src, 0.2f, 0.4f, 0.6f, 0.8f, Color.white);
        ClearDepthOnly(s24Dst, 0.1f);
        m_Logs.Clear();
        Graphics.CopyTexture(s24Src, s24Dst);
        Record("copy.s24_to_s24.whole", Sample4Quadrants(s24Dst, shadowmapRaw: true));
        RecordLogs("copy.s24_to_s24.whole");

        ClearDepthOnly(s24Dst, 0.1f);
        m_Logs.Clear();
        Graphics.CopyTexture(s24Src, 0, 0, 2, 2, 2, 2, s24Dst, 0, 0, 0, 0);
        Record("copy.s24_to_s24.region", Sample4Quadrants(s24Dst, shadowmapRaw: true));
        RecordLogs("copy.s24_to_s24.region");

        // Depth24 <-> Shadowmap24
        ClearDepthOnly(s24Dst, 0.1f);
        m_Logs.Clear();
        Graphics.CopyTexture(d24Src, s24Dst);
        Record("copy.d24_to_s24.whole", Sample4Quadrants(s24Dst, shadowmapRaw: true));
        RecordLogs("copy.d24_to_s24.whole");

        ClearDepthOnly(d24Dst, 0.1f);
        m_Logs.Clear();
        Graphics.CopyTexture(s24Src, d24Dst);
        Record("copy.s24_to_d24.whole", Sample4Quadrants(d24Dst));
        RecordLogs("copy.s24_to_d24.whole");

        // Mismatched depth bits: Depth24 -> Depth16 (whole + elem)
        ClearDepthOnly(d16Dst, 0.1f);
        m_Logs.Clear();
        Graphics.CopyTexture(d24Src, d16Dst);
        Record("copy.d24_to_d16.whole", Sample4Quadrants(d16Dst));
        RecordLogs("copy.d24_to_d16.whole");

        ClearDepthOnly(d16Dst, 0.1f);
        m_Logs.Clear();
        Graphics.CopyTexture(d24Src, 0, 0, d16Dst, 0, 0);
        Record("copy.d24_to_d16.elem", Sample4Quadrants(d16Dst));
        RecordLogs("copy.d24_to_d16.elem");

        // Depth24 / Depth16 <-> Color RT (ARGB32 and RFloat)
        var colArgb = MakeColorRt(4, 0, RenderTextureFormat.ARGB32);
        var colRFloat = MakeColorRt(4, 0, RenderTextureFormat.RFloat);
        FillPattern(colArgb, 0.1f, 0.1f, 0.1f, 0.1f, new Color(0.5f, 0.25f, 0.75f, 1f));
        FillPattern(colRFloat, 0.1f, 0.1f, 0.1f, 0.1f, new Color(0.35f, 0f, 0f, 1f));

        // On Vulkan, depth->color is ignored (dst untouched); on OpenGL Core, D24S8 and RGBA8 share
        // blockSize 4 so the GL backend forwards the cross-aspect copy to the driver without logging.
        m_Logs.Clear();
        Graphics.CopyTexture(d24Src, colArgb);
        if (SystemInfo.graphicsDeviceType != GraphicsDeviceType.OpenGLCore)
            Record("copy.d24_to_argb32.whole.hex", ReadColorCenterHex(colArgb));
        RecordLogs("copy.d24_to_argb32.whole");

        FillPattern(colArgb, 0.1f, 0.1f, 0.1f, 0.1f, new Color(0.5f, 0.25f, 0.75f, 1f));
        m_Logs.Clear();
        Graphics.CopyTexture(d16Src, colArgb);
        Record("copy.d16_to_argb32.whole.hex", ReadColorCenterHex(colArgb));
        RecordLogs("copy.d16_to_argb32.whole");

        m_Logs.Clear();
        Graphics.CopyTexture(d24Src, colRFloat);
        RecordLogs("copy.d24_to_rfloat.whole");

        ClearDepthOnly(d24Dst, 0.1f);
        m_Logs.Clear();
        Graphics.CopyTexture(colArgb, d24Dst);
        Record("copy.argb32_to_d24.whole", Sample4Quadrants(d24Dst));
        RecordLogs("copy.argb32_to_d24.whole");

        ClearDepthOnly(d24Dst, 0.1f);
        m_Logs.Clear();
        Graphics.CopyTexture(colRFloat, d24Dst);
        Record("copy.rfloat_to_d24.whole", Sample4Quadrants(d24Dst));
        RecordLogs("copy.rfloat_to_d24.whole");

        // Depth24 <-> Texture2D (RGBA32)
        var texRgba = Own(new Texture2D(4, 4, TextureFormat.RGBA32, false, true));
        texRgba.Apply(false, false);
        m_Logs.Clear();
        Graphics.CopyTexture(d24Src, texRgba);
        RecordLogs("copy.d24_to_tex2d_rgba.whole");

        m_Logs.Clear();
        Graphics.CopyTexture(texRgba, d24Dst);
        RecordLogs("copy.tex2d_rgba_to_d24.whole");

        // Mipmapped Depth24: depth-only RTs only allocate 1 mip on the GPU even when useMipMap is true.
        var d24MipSrc = MakeDepthRt(8, 24, RenderTextureFormat.Depth, useMipMap: true);
        var d24MipDst = MakeDepthRt(8, 24, RenderTextureFormat.Depth, useMipMap: true);
        Record("copy.mip.count", $"{d24MipSrc.mipmapCount}|{d24MipDst.mipmapCount}");
        m_Logs.Clear();
        Graphics.CopyTexture(d24MipSrc, 0, 0, d24MipDst, 0, 0);
        RecordLogs("copy.mip.mip0");

        m_Logs.Clear();
        Graphics.CopyTexture(d24MipSrc, 0, 1, d24MipDst, 0, 1);
        RecordLogs("copy.mip");
    }
}
