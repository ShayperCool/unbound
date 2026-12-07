using System;
using System.Collections;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Text;
using Unity.Collections;
using UnityEngine;
using UnityEngine.Experimental.Rendering;
using UnityEngine.Profiling;
using UnityEngine.Rendering;
using UnityEngine.UIElements;

public class UitkProbe : MonoBehaviour
{
    public UIDocument document;
    public Texture2D picture;

    static readonly CultureInfo Inv = CultureInfo.InvariantCulture;
    readonly StringBuilder m_Out = new StringBuilder();
    readonly List<string> m_Logs = new List<string>();
    bool m_CaptureWarnings;
    readonly List<UnityEngine.Object> m_Owned = new List<UnityEngine.Object>();

    Material m_SampleMat;
    RenderTexture m_SampleRt;
    Texture2D m_SampleCpu;

    T Own<T>(T obj) where T : UnityEngine.Object { m_Owned.Add(obj); return obj; }

    IEnumerator Start()
    {
        var outDir = Environment.GetEnvironmentVariable("ALPHA8_STORAGE_OUT");
        if (string.IsNullOrEmpty(outDir)) outDir = Path.Combine(Application.temporaryCachePath, "alpha8storage");
        Directory.CreateDirectory(outDir);
        var outPath = Path.Combine(outDir, "values.jsonl");

        Application.LogCallback onLog = (cond, _, type) =>
        {
            if (type == LogType.Error || type == LogType.Exception || type == LogType.Assert
                || (m_CaptureWarnings && type == LogType.Warning))
                m_Logs.Add(type + ":" + cond);
        };
        Application.logMessageReceived += onLog;

        bool finished = false;
        int savedMipLimit = QualitySettings.globalTextureMipmapLimit;
        try
        {
            var shader = Shader.Find("Probe/Alpha8Storage/Sample");
            if (shader == null) throw new Exception("Probe/Alpha8Storage/Sample shader missing");
            m_SampleMat = Own(new Material(shader));
            m_SampleRt = Own(new RenderTexture(4, 4, 0, RenderTextureFormat.ARGBFloat, RenderTextureReadWrite.Linear));
            m_SampleRt.Create();
            m_SampleCpu = Own(new Texture2D(4, 4, TextureFormat.RGBAFloat, false, true));

            Record("device.type", SystemInfo.graphicsDeviceType.ToString());
            RecordMetadata();
            RecordCpuApis();
            RecordSampling2D();
            RecordSamplingMipLimit();
            RecordSamplingUiDefault();
            RecordSamplingReinitialize();
            RecordSamplingMultiDim();
            RecordCopyAndBlit();
            RecordAsyncReadback();
            RecordProfilerMemory();

            m_Out.Append("{\"k\":\"complete\",\"v\":true}\n");
            finished = true;
        }
        finally
        {
            QualitySettings.globalTextureMipmapLimit = savedMipLimit;
            Application.logMessageReceived -= onLog;
            foreach (var o in m_Owned) { if (o != null) DestroyImmediate(o); }
            if (!finished) Record("aborted", "true");
            File.WriteAllText(outPath, m_Out.ToString());
#if UNITY_EDITOR
            UnityEditor.EditorApplication.Exit(0);
#else
            Application.Quit(0);
#endif
        }
        yield break;
    }

    void Record(string key, string value)
    {
        m_Out.Append("{\"k\":").Append(JsonStr(key)).Append(",\"v\":").Append(JsonStr(value)).Append("}\n");
    }

    static string JsonStr(string s) =>
        "\"" + (s ?? "").Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\n", "\\n").Replace("\r", "\\r") + "\"";

    static string F4(Color c) =>
        string.Format(Inv, "{0:F4},{1:F4},{2:F4},{3:F4}", c.r, c.g, c.b, c.a);

    static string BytesHex(byte[] data, int maxLen = 64)
    {
        if (data == null) return "null";
        int n = Math.Min(data.Length, maxLen);
        var sb = new StringBuilder(n * 2 + 16);
        sb.Append(data.Length).Append(':');
        for (int i = 0; i < n; i++) sb.Append(data[i].ToString("x2", Inv));
        return sb.ToString();
    }

    void TryCall(string key, Action action)
    {
        m_Logs.Clear();
        m_CaptureWarnings = true;
        string ex = "ok";
        try { action(); }
        catch (Exception e) { ex = e.GetType().Name; }
        finally { m_CaptureWarnings = false; }
        Record(key + ".call", ex);
        Record(key + ".logCount", m_Logs.Count.ToString(Inv));
        if (m_Logs.Count > 0) Record(key + ".log0", m_Logs[0]);
    }

    Color SampleGpu(int mode, Vector4 param)
    {
        m_SampleMat.SetFloat("_Mode", mode);
        m_SampleMat.SetVector("_Params", param);
        Graphics.Blit(null, m_SampleRt, m_SampleMat);
        var prev = RenderTexture.active;
        RenderTexture.active = m_SampleRt;
        m_SampleCpu.ReadPixels(new Rect(0, 0, 1, 1), 0, 0);
        m_SampleCpu.Apply(false, false);
        RenderTexture.active = prev;
        return m_SampleCpu.GetPixel(0, 0);
    }

    Color ReadRtPixel(RenderTexture rt, int x, int y)
    {
        var prev = RenderTexture.active;
        RenderTexture.active = rt;
        var cpu = Own(new Texture2D(rt.width, rt.height, TextureFormat.RGBAFloat, false, true));
        cpu.ReadPixels(new Rect(0, 0, rt.width, rt.height), 0, 0);
        cpu.Apply(false, false);
        RenderTexture.active = prev;
        return cpu.GetPixel(x, y);
    }

    void RecordMetadata()
    {
        var gfLinear = GraphicsFormatUtility.GetGraphicsFormat(TextureFormat.Alpha8, false);
        var gfSrgb = GraphicsFormatUtility.GetGraphicsFormat(TextureFormat.Alpha8, true);
        Record("meta.gf.linear", ((int)gfLinear).ToString(Inv));
        Record("meta.gf.srgb", ((int)gfSrgb).ToString(Inv));
        Record("meta.isAlphaOnly", GraphicsFormatUtility.IsAlphaOnlyFormat(TextureFormat.Alpha8).ToString());
        Record("meta.swizzle", string.Format(Inv, "{0},{1},{2},{3}",
            GraphicsFormatUtility.GetSwizzleR(TextureFormat.Alpha8),
            GraphicsFormatUtility.GetSwizzleG(TextureFormat.Alpha8),
            GraphicsFormatUtility.GetSwizzleB(TextureFormat.Alpha8),
            GraphicsFormatUtility.GetSwizzleA(TextureFormat.Alpha8)));
        Record("meta.blockSize", GraphicsFormatUtility.GetBlockSize(gfLinear).ToString(Inv));
        Record("meta.support.sample", SystemInfo.IsFormatSupported(gfLinear, GraphicsFormatUsage.Sample).ToString());
        Record("meta.support.linear", SystemInfo.IsFormatSupported(gfLinear, GraphicsFormatUsage.Linear).ToString());
        Record("meta.support.render", SystemInfo.IsFormatSupported(gfLinear, GraphicsFormatUsage.Render).ToString());
        Record("meta.support.blend", SystemInfo.IsFormatSupported(gfLinear, GraphicsFormatUsage.Blend).ToString());
        Record("meta.support.getPixels", SystemInfo.IsFormatSupported(gfLinear, GraphicsFormatUsage.GetPixels).ToString());
        Record("meta.support.setPixels", SystemInfo.IsFormatSupported(gfLinear, GraphicsFormatUsage.SetPixels).ToString());
        Record("meta.support.setPixels32", SystemInfo.IsFormatSupported(gfLinear, GraphicsFormatUsage.SetPixels32).ToString());
        Record("meta.support.readPixels", SystemInfo.IsFormatSupported(gfLinear, GraphicsFormatUsage.ReadPixels).ToString());
        Record("meta.support.loadStore", SystemInfo.IsFormatSupported(gfLinear, GraphicsFormatUsage.LoadStore).ToString());
        Record("meta.support.texFmt", SystemInfo.SupportsTextureFormat(TextureFormat.Alpha8).ToString());
    }

    void RecordCpuApis()
    {
        var tex = Own(new Texture2D(2, 2, TextureFormat.Alpha8, false, false));
        tex.LoadRawTextureData(new byte[] { 17, 85, 170, 238 });
        tex.Apply(false, false);
        Record("cpu.format", tex.format.ToString());
        Record("cpu.gf", ((int)tex.graphicsFormat).ToString(Inv));
        Record("cpu.raw", BytesHex(tex.GetRawTextureData()));
        var p32 = tex.GetPixels32();
        Record("cpu.p32.0", string.Format(Inv, "{0},{1},{2},{3}", p32[0].r, p32[0].g, p32[0].b, p32[0].a));
        Record("cpu.p32.3", string.Format(Inv, "{0},{1},{2},{3}", p32[3].r, p32[3].g, p32[3].b, p32[3].a));
        var pf = tex.GetPixels();
        Record("cpu.pf.0", F4(pf[0]));
        Record("cpu.pf.3", F4(pf[3]));
        Record("cpu.getPixel.1_0", F4(tex.GetPixel(1, 0)));
        Record("cpu.getPixelBilinear", F4(tex.GetPixelBilinear(0.5f, 0.5f)));

        tex.SetPixelData(new byte[] { 30, 60, 90, 120 }, 0);
        tex.Apply(false, false);
        var data = tex.GetPixelData<byte>(0);
        Record("cpu.setPixelData", string.Format(Inv, "{0},{1},{2},{3}", data[0], data[1], data[2], data[3]));

        tex.SetPixels32(new[] { new Color32(10, 20, 30, 40), new Color32(50, 60, 70, 80), new Color32(90, 100, 110, 120), new Color32(130, 140, 150, 160) });
        tex.Apply(false, false);
        Record("cpu.afterSetPixels32", BytesHex(tex.GetRawTextureData()));
    }

    void RecordSampling2D()
    {
        // 4x4 mipmapped Alpha8 with explicit per-mip data (mip0: 16 bytes, mip1: 4 bytes, mip2: 1 byte).
        var tex = Own(new Texture2D(4, 4, TextureFormat.Alpha8, true, false));
        tex.filterMode = FilterMode.Point;
        tex.wrapMode = TextureWrapMode.Clamp;
        var mip0 = new byte[]
        {
            20, 40, 60, 80,
            100, 120, 140, 160,
            180, 200, 220, 240,
            15, 55, 95, 255
        };
        var mip1 = new byte[] { 33, 99, 165, 231 };
        var mip2 = new byte[] { 128 };
        tex.SetPixelData(mip0, 0);
        tex.SetPixelData(mip1, 1);
        tex.SetPixelData(mip2, 2);
        tex.Apply(false, false);

        m_SampleMat.SetTexture("_Tex2D", tex);
        Record("sample2d.point.0_0", F4(SampleGpu(0, new Vector4(0.125f, 0.125f, 0, 0))));
        Record("sample2d.point.3_3", F4(SampleGpu(0, new Vector4(0.875f, 0.875f, 0, 0))));
        Record("sample2d.lod0", F4(SampleGpu(1, new Vector4(0.375f, 0.375f, 0, 0))));
        Record("sample2d.lod1", F4(SampleGpu(1, new Vector4(0.25f, 0.75f, 0, 1))));
        Record("sample2d.lod2", F4(SampleGpu(1, new Vector4(0.5f, 0.5f, 0, 2))));
        Record("sample2d.load.m0", F4(SampleGpu(2, new Vector4(2, 1, 0, 0))));
        Record("sample2d.load.m1", F4(SampleGpu(2, new Vector4(1, 0, 1, 0))));
        Record("sample2d.load.m2", F4(SampleGpu(2, new Vector4(0, 0, 2, 0))));

        // Bilinear filtering between texels (0,0)=20, (1,0)=40, (0,1)=100, (1,1)=120 -> avg 70/255
        tex.filterMode = FilterMode.Bilinear;
        Record("sample2d.bilinear.mid", F4(SampleGpu(1, new Vector4(0.25f, 0.25f, 0, 0))));

        // Gather R/G/B/A around texel boundary (0.25, 0.25) -> expects R/G/B = 0,0,0,0 and A = 4 neighbors
        Record("sample2d.gather.r", F4(SampleGpu(3, new Vector4(0.25f, 0.25f, 0, 0))));
        Record("sample2d.gather.g", F4(SampleGpu(4, new Vector4(0.25f, 0.25f, 0, 0))));
        Record("sample2d.gather.b", F4(SampleGpu(5, new Vector4(0.25f, 0.25f, 0, 0))));
        Record("sample2d.gather.a", F4(SampleGpu(6, new Vector4(0.25f, 0.25f, 0, 0))));

        // Linear=true control (Alpha8 has no sRGB conversion either way)
        var texLin = Own(new Texture2D(2, 2, TextureFormat.Alpha8, false, true));
        texLin.filterMode = FilterMode.Point;
        texLin.LoadRawTextureData(new byte[] { 64, 128, 192, 255 });
        texLin.Apply(false, false);
        m_SampleMat.SetTexture("_Tex2D", texLin);
        Record("sample2d.linearTrue.1_0", F4(SampleGpu(0, new Vector4(0.75f, 0.25f, 0, 0))));

        // Auto-generated mipmaps + makeNoLongerReadable=true
        var texAuto = Own(new Texture2D(4, 4, TextureFormat.Alpha8, true, false));
        texAuto.filterMode = FilterMode.Point;
        texAuto.SetPixelData(mip0, 0);
        texAuto.Apply(true, true);
        m_SampleMat.SetTexture("_Tex2D", texAuto);
        Record("sample2d.autoMip.nonReadable.m0", F4(SampleGpu(1, new Vector4(0.125f, 0.125f, 0, 0))));
        Record("sample2d.autoMip.nonReadable.m1", F4(SampleGpu(1, new Vector4(0.25f, 0.25f, 0, 1))));
        Record("sample2d.autoMip.nonReadable.m2", F4(SampleGpu(1, new Vector4(0.5f, 0.5f, 0, 2))));
    }

    void RecordSamplingMipLimit()
    {
        var tex = Own(new Texture2D(4, 4, TextureFormat.Alpha8, true, false));
        tex.ignoreMipmapLimit = false;
        tex.filterMode = FilterMode.Point;
        tex.wrapMode = TextureWrapMode.Clamp;
        var mip0 = new byte[16];
        for (int i = 0; i < 16; i++) mip0[i] = 40;
        var mip1 = new byte[] { 180, 200, 220, 240 };
        var mip2 = new byte[] { 100 };
        tex.SetPixelData(mip0, 0);
        tex.SetPixelData(mip1, 1);
        tex.SetPixelData(mip2, 2);
        tex.Apply(false, false);

        m_SampleMat.SetTexture("_Tex2D", tex);
        Record("miplimit.0.before", F4(SampleGpu(1, new Vector4(0.125f, 0.125f, 0, 0))));
        QualitySettings.globalTextureMipmapLimit = 1;
        Record("miplimit.1.sample", F4(SampleGpu(1, new Vector4(0.25f, 0.25f, 0, 0))));
        Record("miplimit.1.load", F4(SampleGpu(2, new Vector4(1, 1, 0, 0))));
        QualitySettings.globalTextureMipmapLimit = 0;
        Record("miplimit.0.restored", F4(SampleGpu(1, new Vector4(0.125f, 0.125f, 0, 0))));
    }

    void RecordSamplingUiDefault()
    {
        var uiShader = Shader.Find("UI/Default");
        Record("uidefault.found", (uiShader != null).ToString());
        if (uiShader == null) return;
        var mat = Own(new Material(uiShader));
        var tex = Own(new Texture2D(2, 2, TextureFormat.Alpha8, false, false));
        tex.filterMode = FilterMode.Point;
        tex.LoadRawTextureData(new byte[] { 128, 128, 128, 128 });
        tex.Apply(false, false);
        mat.SetTexture("_MainTex", tex);
        mat.SetColor("_Color", new Color(0.5f, 0.25f, 0.75f, 1.0f));
        var rt = Own(new RenderTexture(4, 4, 0, RenderTextureFormat.ARGBFloat, RenderTextureReadWrite.Linear));
        rt.Create();
        var prev = RenderTexture.active;
        RenderTexture.active = rt;
        GL.Clear(true, true, Color.clear);
        RenderTexture.active = prev;
        Graphics.Blit(tex, rt, mat);
        Record("uidefault.blit", F4(ReadRtPixel(rt, 1, 1)));
    }

    void RecordSamplingReinitialize()
    {
        var tex = Own(new Texture2D(2, 2, TextureFormat.RGBA32, false, false));
        tex.filterMode = FilterMode.Point;
        tex.SetPixels32(new[] { new Color32(10, 20, 30, 40), new Color32(10, 20, 30, 40), new Color32(10, 20, 30, 40), new Color32(10, 20, 30, 40) });
        tex.Apply(false, false);

        tex.Reinitialize(2, 2, TextureFormat.Alpha8, false);
        tex.LoadRawTextureData(new byte[] { 204, 204, 204, 204 });
        tex.Apply(false, false);
        m_SampleMat.SetTexture("_Tex2D", tex);
        Record("reinit.rgbaToAlpha8", F4(SampleGpu(0, new Vector4(0.25f, 0.25f, 0, 0))));

        tex.Reinitialize(2, 2, TextureFormat.RGBA32, false);
        tex.SetPixels32(new[] { new Color32(51, 102, 153, 204), new Color32(51, 102, 153, 204), new Color32(51, 102, 153, 204), new Color32(51, 102, 153, 204) });
        tex.Apply(false, false);
        m_SampleMat.SetTexture("_Tex2D", tex);
        Record("reinit.alpha8ToRgba", F4(SampleGpu(0, new Vector4(0.25f, 0.25f, 0, 0))));
    }

    void RecordSamplingMultiDim()
    {
        // Texture2DArray (Alpha8)
        var arr = Own(new Texture2DArray(4, 4, 2, TextureFormat.Alpha8, true, false));
        arr.filterMode = FilterMode.Point;
        var s0m0 = new byte[16]; var s1m0 = new byte[16];
        for (int i = 0; i < 16; i++) { s0m0[i] = (byte)(30 + i * 5); s1m0[i] = (byte)(150 + i * 5); }
        arr.SetPixelData(s0m0, 0, 0);
        arr.SetPixelData(new byte[] { 44, 55, 66, 77 }, 1, 0);
        arr.SetPixelData(s1m0, 0, 1);
        arr.SetPixelData(new byte[] { 188, 199, 210, 221 }, 1, 1);
        arr.Apply(false, false);
        m_SampleMat.SetTexture("_Tex2DArray", arr);
        Record("multidim.arr.s0.m0", F4(SampleGpu(7, new Vector4(0.125f, 0.125f, 0, 0))));
        Record("multidim.arr.s1.m0", F4(SampleGpu(7, new Vector4(0.125f, 0.125f, 1, 0))));
        Record("multidim.arr.s0.m1", F4(SampleGpu(7, new Vector4(0.75f, 0.25f, 0, 1))));
        Record("multidim.arr.s1.load", F4(SampleGpu(8, new Vector4(1, 1, 1, 1))));

        // Texture3D (Alpha8)
        var vol = Own(new Texture3D(4, 4, 2, TextureFormat.Alpha8, true));
        vol.filterMode = FilterMode.Point;
        var v0 = new byte[32];
        for (int i = 0; i < 16; i++) { v0[i] = 50; v0[16 + i] = 210; }
        vol.SetPixelData(v0, 0);
        vol.SetPixelData(new byte[] { 111, 122, 133, 144 }, 1);
        vol.Apply(false, false);
        m_SampleMat.SetTexture("_Tex3D", vol);
        Record("multidim.3d.z0.m0", F4(SampleGpu(9, new Vector4(0.25f, 0.25f, 0.25f, 0))));
        Record("multidim.3d.z1.m0", F4(SampleGpu(9, new Vector4(0.25f, 0.25f, 0.75f, 0))));
        Record("multidim.3d.m1.load", F4(SampleGpu(10, new Vector4(1, 0, 0, 1))));

        // Cubemap (Alpha8)
        var cube = Own(new Cubemap(4, TextureFormat.Alpha8, true));
        cube.filterMode = FilterMode.Point;
        byte[] faceVals = { 30, 70, 110, 150, 190, 230 };
        for (int f = 0; f < 6; f++)
        {
            var buf = new byte[16];
            for (int i = 0; i < 16; i++) buf[i] = faceVals[f];
            cube.SetPixelData(buf, 0, (CubemapFace)f);
        }
        cube.Apply(true, false);
        m_SampleMat.SetTexture("_TexCube", cube);
        Record("multidim.cube.px", F4(SampleGpu(11, new Vector4(1, 0, 0, 0))));
        Record("multidim.cube.nx", F4(SampleGpu(11, new Vector4(-1, 0, 0, 0))));
        Record("multidim.cube.py", F4(SampleGpu(11, new Vector4(0, 1, 0, 0))));
        Record("multidim.cube.nz", F4(SampleGpu(11, new Vector4(0, 0, -1, 0))));

        // CubemapArray (Alpha8)
        var cubeArr = Own(new CubemapArray(4, 2, TextureFormat.Alpha8, false));
        cubeArr.filterMode = FilterMode.Point;
        for (int c = 0; c < 2; c++)
            for (int f = 0; f < 6; f++)
            {
                var buf = new byte[16];
                byte val = (byte)(c == 0 ? 40 + f * 20 : 140 + f * 20);
                for (int i = 0; i < 16; i++) buf[i] = val;
                cubeArr.SetPixelData(buf, 0, (CubemapFace)f, c);
            }
        cubeArr.Apply(false, false);
        m_SampleMat.SetTexture("_TexCubeArray", cubeArr);
        Record("multidim.cubearr.c0.px", F4(SampleGpu(12, new Vector4(1, 0, 0, 0))));
        Record("multidim.cubearr.c1.pz", F4(SampleGpu(12, new Vector4(0, 0, 1, 1))));
    }

    void RecordCopyAndBlit()
    {
        // Alpha8 -> Alpha8 whole, mip, region
        var srcA = Own(new Texture2D(4, 4, TextureFormat.Alpha8, true, false));
        srcA.filterMode = FilterMode.Point;
        var a0 = new byte[16];
        for (int i = 0; i < 16; i++) a0[i] = (byte)(20 + i * 15);
        srcA.SetPixelData(a0, 0);
        srcA.SetPixelData(new byte[] { 60, 120, 180, 240 }, 1);
        srcA.SetPixelData(new byte[] { 150 }, 2);
        srcA.Apply(false, false);

        var dstA = Own(new Texture2D(4, 4, TextureFormat.Alpha8, true, false));
        dstA.filterMode = FilterMode.Point;
        dstA.SetPixelData(new byte[16], 0);
        dstA.SetPixelData(new byte[4], 1);
        dstA.SetPixelData(new byte[1], 2);
        dstA.Apply(false, false);

        TryCall("copy.a8ToA8.whole", () => Graphics.CopyTexture(srcA, dstA));
        m_SampleMat.SetTexture("_Tex2D", dstA);
        Record("copy.a8ToA8.whole.m0", F4(SampleGpu(2, new Vector4(3, 2, 0, 0))));
        Record("copy.a8ToA8.whole.m1", F4(SampleGpu(2, new Vector4(1, 1, 1, 0))));
        Record("copy.a8ToA8.whole.cpu", BytesHex(dstA.GetRawTextureData()));

        var dstRegion = Own(new Texture2D(4, 4, TextureFormat.Alpha8, false, false));
        dstRegion.filterMode = FilterMode.Point;
        dstRegion.LoadRawTextureData(new byte[] { 5,5,5,5, 5,5,5,5, 5,5,5,5, 5,5,5,5 });
        dstRegion.Apply(false, false);
        TryCall("copy.a8ToA8.region", () => Graphics.CopyTexture(srcA, 0, 0, 1, 1, 2, 2, dstRegion, 0, 0, 2, 0));
        m_SampleMat.SetTexture("_Tex2D", dstRegion);
        Record("copy.a8ToA8.region.hit", F4(SampleGpu(2, new Vector4(2, 0, 0, 0))));
        Record("copy.a8ToA8.region.miss", F4(SampleGpu(2, new Vector4(0, 0, 0, 0))));
        Record("copy.a8ToA8.region.cpu", BytesHex(dstRegion.GetRawTextureData()));

        // CommandBuffer.CopyTexture(Alpha8 -> Alpha8)
        var dstCmd = Own(new Texture2D(4, 4, TextureFormat.Alpha8, false, false));
        dstCmd.filterMode = FilterMode.Point;
        dstCmd.LoadRawTextureData(new byte[16]);
        dstCmd.Apply(false, false);
        var cb = new CommandBuffer();
        cb.CopyTexture(srcA, 0, 0, dstCmd, 0, 0);
        Graphics.ExecuteCommandBuffer(cb);
        cb.Dispose();
        m_SampleMat.SetTexture("_Tex2D", dstCmd);
        Record("copy.cmd.a8ToA8", F4(SampleGpu(2, new Vector4(1, 2, 0, 0))));

        // Alpha8 <-> R8 (both 1 byte/texel)
        var r8 = Own(new Texture2D(4, 4, TextureFormat.R8, false, true));
        r8.filterMode = FilterMode.Point;
        r8.LoadRawTextureData(new byte[16]);
        r8.Apply(false, false);
        TryCall("copy.a8ToR8.whole", () => Graphics.CopyTexture(srcA, 0, 0, r8, 0, 0));
        m_SampleMat.SetTexture("_Tex2D", r8);
        Record("copy.a8ToR8.gpu", F4(SampleGpu(2, new Vector4(2, 1, 0, 0))));
        Record("copy.a8ToR8.cpu", BytesHex(r8.GetRawTextureData()));

        var r8Src = Own(new Texture2D(4, 4, TextureFormat.R8, false, true));
        r8Src.filterMode = FilterMode.Point;
        var r8Data = new byte[16];
        for (int i = 0; i < 16; i++) r8Data[i] = (byte)(250 - i * 10);
        r8Src.LoadRawTextureData(r8Data);
        r8Src.Apply(false, false);
        var a8FromR8 = Own(new Texture2D(4, 4, TextureFormat.Alpha8, false, false));
        a8FromR8.filterMode = FilterMode.Point;
        a8FromR8.LoadRawTextureData(new byte[16]);
        a8FromR8.Apply(false, false);
        TryCall("copy.r8ToA8.whole", () => Graphics.CopyTexture(r8Src, 0, 0, a8FromR8, 0, 0));
        m_SampleMat.SetTexture("_Tex2D", a8FromR8);
        Record("copy.r8ToA8.gpu", F4(SampleGpu(2, new Vector4(1, 0, 0, 0))));
        Record("copy.r8ToA8.cpu", BytesHex(a8FromR8.GetRawTextureData()));

        // Alpha8 <-> RenderTexture(R8)
        var rtR8 = Own(new RenderTexture(4, 4, 0, RenderTextureFormat.R8, RenderTextureReadWrite.Linear));
        rtR8.filterMode = FilterMode.Point;
        rtR8.Create();
        TryCall("copy.a8ToRtR8", () => Graphics.CopyTexture(srcA, 0, 0, rtR8, 0, 0));
        m_SampleMat.SetTexture("_Tex2D", rtR8);
        Record("copy.a8ToRtR8.gpu", F4(SampleGpu(2, new Vector4(2, 1, 0, 0))));

        var a8FromRt = Own(new Texture2D(4, 4, TextureFormat.Alpha8, false, false));
        a8FromRt.filterMode = FilterMode.Point;
        a8FromRt.LoadRawTextureData(new byte[16]);
        a8FromRt.Apply(false, false);
        TryCall("copy.rtR8ToA8", () => Graphics.CopyTexture(rtR8, 0, 0, a8FromRt, 0, 0));
        m_SampleMat.SetTexture("_Tex2D", a8FromRt);
        Record("copy.rtR8ToA8.gpu", F4(SampleGpu(2, new Vector4(2, 1, 0, 0))));

        // Alpha8 <-> RGBA32 (mismatched bytes/texel: 1 vs 4)
        var rgba = Own(new Texture2D(4, 4, TextureFormat.RGBA32, false, true));
        rgba.filterMode = FilterMode.Point;
        var rgbaInit = new Color32[16];
        for (int i = 0; i < 16; i++) rgbaInit[i] = new Color32(11, 22, 33, 44);
        rgba.SetPixels32(rgbaInit);
        rgba.Apply(false, false);
        TryCall("copy.a8ToRgba.mip", () => Graphics.CopyTexture(srcA, 0, 0, rgba, 0, 0));
        m_SampleMat.SetTexture("_Tex2D", rgba);
        Record("copy.a8ToRgba.mip.gpu", F4(SampleGpu(2, new Vector4(0, 0, 0, 0))));

        TryCall("copy.a8ToRgba.region", () => Graphics.CopyTexture(srcA, 0, 0, 0, 0, 2, 2, rgba, 0, 0, 0, 0));
        m_SampleMat.SetTexture("_Tex2D", rgba);
        Record("copy.a8ToRgba.region.gpu", F4(SampleGpu(2, new Vector4(0, 0, 0, 0))));

        var a8DstForRgba = Own(new Texture2D(4, 4, TextureFormat.Alpha8, false, false));
        a8DstForRgba.filterMode = FilterMode.Point;
        a8DstForRgba.LoadRawTextureData(new byte[] { 77,77,77,77, 77,77,77,77, 77,77,77,77, 77,77,77,77 });
        a8DstForRgba.Apply(false, false);
        TryCall("copy.rgbaToA8.region", () => Graphics.CopyTexture(rgba, 0, 0, 0, 0, 2, 2, a8DstForRgba, 0, 0, 0, 0));
        m_SampleMat.SetTexture("_Tex2D", a8DstForRgba);
        Record("copy.rgbaToA8.region.gpu", F4(SampleGpu(2, new Vector4(0, 0, 0, 0))));

        // Alpha8 Texture2DArray slice -> Alpha8 Texture2D
        var arrA = Own(new Texture2DArray(4, 4, 2, TextureFormat.Alpha8, false, false));
        var slice1 = new byte[16];
        for (int i = 0; i < 16; i++) slice1[i] = (byte)(100 + i * 4);
        arrA.SetPixelData(new byte[16], 0, 0);
        arrA.SetPixelData(slice1, 0, 1);
        arrA.Apply(false, false);
        var dstFromArr = Own(new Texture2D(4, 4, TextureFormat.Alpha8, false, false));
        dstFromArr.filterMode = FilterMode.Point;
        dstFromArr.LoadRawTextureData(new byte[16]);
        dstFromArr.Apply(false, false);
        TryCall("copy.arrSliceTo2D", () => Graphics.CopyTexture(arrA, 1, 0, dstFromArr, 0, 0));
        m_SampleMat.SetTexture("_Tex2D", dstFromArr);
        Record("copy.arrSliceTo2D.gpu", F4(SampleGpu(2, new Vector4(3, 1, 0, 0))));

        // Graphics.Blit(Alpha8 -> RenderTexture ARGB32 / R8)
        var rtArgb = Own(new RenderTexture(4, 4, 0, RenderTextureFormat.ARGB32, RenderTextureReadWrite.Linear));
        rtArgb.Create();
        Graphics.Blit(srcA, rtArgb);
        Record("blit.a8ToRtArgb", F4(ReadRtPixel(rtArgb, 2, 1)));

        var rtR8Blit = Own(new RenderTexture(4, 4, 0, RenderTextureFormat.R8, RenderTextureReadWrite.Linear));
        rtR8Blit.Create();
        Graphics.Blit(srcA, rtR8Blit);
        m_SampleMat.SetTexture("_Tex2D", rtR8Blit);
        Record("blit.a8ToRtR8", F4(SampleGpu(2, new Vector4(2, 1, 0, 0))));

        // Graphics.ConvertTexture
        var convRgba = Own(new Texture2D(4, 4, TextureFormat.RGBA32, false, true));
        convRgba.filterMode = FilterMode.Point;
        convRgba.Apply(false, false);
        bool conv1 = false;
        TryCall("convert.a8ToRgba", () => conv1 = Graphics.ConvertTexture(srcA, convRgba));
        Record("convert.a8ToRgba.ok", conv1.ToString());
        m_SampleMat.SetTexture("_Tex2D", convRgba);
        Record("convert.a8ToRgba.gpu", F4(SampleGpu(2, new Vector4(2, 1, 0, 0))));

        var convA8 = Own(new Texture2D(4, 4, TextureFormat.Alpha8, false, false));
        convA8.filterMode = FilterMode.Point;
        convA8.LoadRawTextureData(new byte[16]);
        convA8.Apply(false, false);
        bool conv2 = false;
        TryCall("convert.rgbaToA8", () => conv2 = Graphics.ConvertTexture(rgba, convA8));
        Record("convert.rgbaToA8.ok", conv2.ToString());
        m_SampleMat.SetTexture("_Tex2D", convA8);
        Record("convert.rgbaToA8.gpu", F4(SampleGpu(2, new Vector4(0, 0, 0, 0))));
    }

    void RecordAsyncReadback()
    {
        var tex = Own(new Texture2D(4, 4, TextureFormat.Alpha8, true, false));
        var m0 = new byte[]
        {
            10, 20, 30, 40,
            50, 60, 70, 80,
            90, 100, 110, 120,
            130, 140, 150, 160
        };
        var m1 = new byte[] { 45, 95, 145, 195 };
        tex.SetPixelData(m0, 0);
        tex.SetPixelData(m1, 1);
        tex.SetPixelData(new byte[] { 120 }, 2);
        tex.Apply(false, false);

        void RunReq(string key, Func<AsyncGPUReadbackRequest> make)
        {
            m_Logs.Clear();
            m_CaptureWarnings = true;
            AsyncGPUReadbackRequest req = default;
            string ex = "ok";
            try
            {
                req = make();
                req.WaitForCompletion();
            }
            catch (Exception e) { ex = e.GetType().Name; }
            finally { m_CaptureWarnings = false; }
            Record(key + ".call", ex);
            Record(key + ".err", req.hasError.ToString());
            if (!req.hasError && req.done)
            {
                var raw = req.GetData<byte>().ToArray();
                Record(key + ".bytes", BytesHex(raw, 64));
            }
            if (m_Logs.Count > 0) Record(key + ".log0", m_Logs[0]);
        }

        RunReq("readback.implicit", () => AsyncGPUReadback.Request(tex));
        RunReq("readback.a8", () => AsyncGPUReadback.Request(tex, 0, TextureFormat.Alpha8));
        RunReq("readback.r8", () => AsyncGPUReadback.Request(tex, 0, TextureFormat.R8));
        RunReq("readback.rgba32", () => AsyncGPUReadback.Request(tex, 0, TextureFormat.RGBA32));
        RunReq("readback.mip1.rgba32", () => AsyncGPUReadback.Request(tex, 1, TextureFormat.RGBA32));
        RunReq("readback.region.rgba32", () => AsyncGPUReadback.Request(tex, 0, 1, 2, 1, 2, 0, 1, TextureFormat.RGBA32));
        RunReq("readback.region.r8", () => AsyncGPUReadback.Request(tex, 0, 1, 2, 1, 2, 0, 1, TextureFormat.R8));
    }

    void RecordProfilerMemory()
    {
        var a8NoMip = Own(new Texture2D(64, 64, TextureFormat.Alpha8, false, false));
        long a8Before = Profiler.GetRuntimeMemorySizeLong(a8NoMip);
        a8NoMip.Apply(false, false);
        long a8Readable = Profiler.GetRuntimeMemorySizeLong(a8NoMip);
        a8NoMip.Apply(false, true);
        long a8NonReadable = Profiler.GetRuntimeMemorySizeLong(a8NoMip);

        var a8Mip = Own(new Texture2D(64, 64, TextureFormat.Alpha8, true, false));
        a8Mip.Apply(true, false);
        long a8MipReadable = Profiler.GetRuntimeMemorySizeLong(a8Mip);

        var r8NoMip = Own(new Texture2D(64, 64, TextureFormat.R8, false, true));
        r8NoMip.Apply(false, false);
        long r8Readable = Profiler.GetRuntimeMemorySizeLong(r8NoMip);

        var r8Mip = Own(new Texture2D(64, 64, TextureFormat.R8, true, true));
        r8Mip.Apply(true, false);
        long r8MipReadable = Profiler.GetRuntimeMemorySizeLong(r8Mip);

        var rgbaNoMip = Own(new Texture2D(64, 64, TextureFormat.RGBA32, false, true));
        rgbaNoMip.Apply(false, false);
        long rgbaReadable = Profiler.GetRuntimeMemorySizeLong(rgbaNoMip);

        if (SystemInfo.graphicsDeviceType == GraphicsDeviceType.OpenGLCore)
        {
            Record("mem.a8.64.beforeApply", a8Before.ToString(Inv));
            Record("mem.a8.64.readable", a8Readable.ToString(Inv));
            Record("mem.a8.64.nonReadable", a8NonReadable.ToString(Inv));
            Record("mem.a8.64.mip.readable", a8MipReadable.ToString(Inv));
            Record("mem.r8.64.readable", r8Readable.ToString(Inv));
            Record("mem.rgba.64.readable", rgbaReadable.ToString(Inv));
        }
        Record("mem.a8_eq_r8", (a8Readable == r8Readable).ToString());
        Record("mem.a8_mip_eq_r8_mip", (a8MipReadable == r8MipReadable).ToString());
        Record("mem.rgba_minus_a8", (rgbaReadable - a8Readable).ToString(Inv));
    }
}
