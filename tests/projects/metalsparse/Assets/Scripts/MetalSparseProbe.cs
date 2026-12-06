using System;
using System.Collections;
using System.Collections.Generic;
using System.IO;
using System.Text;
using Unity.Collections;
using UnityEngine;
using UnityEngine.Experimental.Rendering;
using UnityEngine.Rendering;

/// <summary>
/// Measures Unity 6000.0.71f1 macOS Metal behavior for SparseTexture (16 KiB tile sizes per format,
/// format support, 64 KiB minimum size check, mipmap counts, unloaded-tile GPU sampling),
/// SystemInfo.GetTiledRenderTargetStorageSize across formats and sample counts, and
/// GraphicsBuffer.LockBufferForWrite / GetData while locked / BeginWrite assertion cases.
/// </summary>
public sealed class MetalSparseProbe : MonoBehaviour
{
    const string OutVariable = "METAL_SPARSE_OUT";
    static readonly StringBuilder s_Output = new StringBuilder();
    static readonly HashSet<string> s_Keys = new HashSet<string>();
    static readonly List<string> s_Logs = new List<string>();

    static string Quote(string s)
    {
        var b = new StringBuilder("\"");
        foreach (char c in s)
        {
            if (c == '"' || c == '\\') b.Append('\\').Append(c);
            else if (c < 32) b.Append("\\u").Append(((int)c).ToString("x4"));
            else b.Append(c);
        }
        return b.Append('"').ToString();
    }

    static void Record(string key, string value)
    {
        if (!s_Keys.Add(key)) value = "duplicate key";
        s_Output.Append("{\"k\":").Append(Quote(key)).Append(",\"v\":").Append(Quote(value)).Append("}\n");
    }

    static string Describe(Exception e) =>
        "throws " + e.GetType().Name + ": " + e.Message + (e.InnerException != null ? " (inner " + e.InnerException.GetType().Name + ")" : "");

    static void Try(string key, Func<string> action)
    {
        try { Record(key, action()); }
        catch (Exception e) { Record(key, Describe(e)); }
    }

    static void OnLog(string message, string stack, LogType type)
    {
        if (message.StartsWith("Unbound:", StringComparison.Ordinal)) return;
        lock (s_Logs) s_Logs.Add(type + ": " + message);
    }

    static string DrainLogs()
    {
        lock (s_Logs)
        {
            if (s_Logs.Count == 0) return "";
            var joined = string.Join(" | ", s_Logs);
            s_Logs.Clear();
            return joined;
        }
    }

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.BeforeSceneLoad)]
    static void Boot()
    {
        if (Environment.GetEnvironmentVariable(OutVariable) == null) return;
        Application.runInBackground = true;
        DontDestroyOnLoad(new GameObject("MetalSparseProbe").AddComponent<MetalSparseProbe>().gameObject);
    }

    IEnumerator Start()
    {
        yield return null;
        Application.logMessageReceivedThreaded += OnLog;
        int exitCode = 0;
        try
        {
            DrainLogs();
            ProbeSparseFormats();
            ProbeSparseSizesAndMips();
            ProbeSparseUnloadedSampling();
            ProbeTiledStorage();
            ProbeLockBufferEdgeCases();
        }
        catch (Exception e)
        {
            Record("error", e.ToString());
            exitCode = 1;
        }
        Application.logMessageReceivedThreaded -= OnLog;
        s_Output.Append("{\"k\":\"complete\",\"v\":true}\n");
        var outPath = Environment.GetEnvironmentVariable(OutVariable);
        Directory.CreateDirectory(Path.GetDirectoryName(outPath));
        File.WriteAllText(outPath, s_Output.ToString());
        yield return null;
#if UNITY_EDITOR
        UnityEditor.EditorApplication.Exit(exitCode);
#else
        Application.Quit(exitCode);
#endif
    }

    static string InspectSparse(SparseTexture t, bool? sup = null)
    {
        string prefix = sup.HasValue ? $"sup={sup.Value} " : "";
        string log = DrainLogs();
        if (t == null)
            return $"{prefix}null=True log={log}";
        string res = $"{prefix}null=False created={t.isCreated} tile={t.tileWidth}x{t.tileHeight} mips={t.mipmapCount} gf={t.graphicsFormat} log={log}";
        DestroyImmediate(t);
        return res;
    }

    // ------------------------------------------------------------------ SparseTexture formats

    static void ProbeSparseFormats()
    {
        Record("sparse.supported", SystemInfo.supportsSparseTextures.ToString());
        Record("sparse.device", SystemInfo.graphicsDeviceType.ToString());

        var graphicsFormats = new[]
        {
            GraphicsFormat.R8_UNorm,
            GraphicsFormat.R8_SNorm,
            GraphicsFormat.R8_UInt,
            GraphicsFormat.R8_SInt,
            GraphicsFormat.R8_SRGB,
            GraphicsFormat.R8G8_UNorm,
            GraphicsFormat.R16_UNorm,
            GraphicsFormat.R16_SFloat,
            GraphicsFormat.R16_UInt,
            GraphicsFormat.R16_SInt,
            GraphicsFormat.R8G8B8A8_UNorm,
            GraphicsFormat.R8G8B8A8_SRGB,
            GraphicsFormat.B8G8R8A8_UNorm,
            GraphicsFormat.B8G8R8A8_SRGB,
            GraphicsFormat.R16G16_UNorm,
            GraphicsFormat.R16G16_SFloat,
            GraphicsFormat.R32_SFloat,
            GraphicsFormat.R32_UInt,
            GraphicsFormat.A2B10G10R10_UNormPack32,
            GraphicsFormat.B10G11R11_UFloatPack32,
            GraphicsFormat.R16G16B16A16_UNorm,
            GraphicsFormat.R16G16B16A16_SFloat,
            GraphicsFormat.R32G32_SFloat,
            GraphicsFormat.R32G32B32A32_SFloat,
            GraphicsFormat.R32G32B32A32_UInt,
            GraphicsFormat.None,
            GraphicsFormat.R8G8B8_UNorm,
            GraphicsFormat.RGBA_DXT1_UNorm,
        };

        foreach (var fmt in graphicsFormats)
        {
            DrainLogs();
            bool usageSupported = SystemInfo.IsFormatSupported(fmt, GraphicsFormatUsage.Sparse);
            Try("sparse.gf." + fmt, () => InspectSparse(new SparseTexture(512, 512, fmt, 1), usageSupported));
        }

        var textureFormats = new (string Name, TextureFormat Fmt, bool Linear)[]
        {
            ("R8", TextureFormat.R8, false),
            ("RG16", TextureFormat.RG16, false),
            ("R16", TextureFormat.R16, false),
            ("RHalf", TextureFormat.RHalf, false),
            ("RGBA32", TextureFormat.RGBA32, false),
            ("RGBA32.linear", TextureFormat.RGBA32, true),
            ("BGRA32", TextureFormat.BGRA32, false),
            ("RG32", TextureFormat.RG32, false),
            ("RGHalf", TextureFormat.RGHalf, false),
            ("RFloat", TextureFormat.RFloat, false),
            ("RGBAHalf", TextureFormat.RGBAHalf, false),
            ("RGFloat", TextureFormat.RGFloat, false),
            ("RGBAFloat", TextureFormat.RGBAFloat, false),
            ("DXT1Crunched", TextureFormat.DXT1Crunched, false),
        };

        foreach (var (name, fmt, linear) in textureFormats)
        {
            DrainLogs();
            Try("sparse.tf." + name, () => InspectSparse(new SparseTexture(512, 512, fmt, 1, linear)));
        }

        foreach (var df in new[] { DefaultFormat.LDR, DefaultFormat.HDR })
        {
            DrainLogs();
            Try("sparse.df." + df, () => InspectSparse(new SparseTexture(512, 512, df, 1)));
        }
    }

    // ------------------------------------------------------------------ SparseTexture sizes and mips

    static void ProbeSparseSizesAndMips()
    {
        var sizeCases = new (string Name, int W, int H, GraphicsFormat Fmt, int Mips)[]
        {
            ("rgba32.32x32", 32, 32, GraphicsFormat.R8G8B8A8_UNorm, 1),
            ("rgba32.64x64", 64, 64, GraphicsFormat.R8G8B8A8_UNorm, 1),
            ("rgba32.128x64", 128, 64, GraphicsFormat.R8G8B8A8_UNorm, 1),
            ("rgba32.128x128", 128, 128, GraphicsFormat.R8G8B8A8_UNorm, 1),
            ("rgba32.192x192", 192, 192, GraphicsFormat.R8G8B8A8_UNorm, 1),
            ("rgba32.256x256.mip1", 256, 256, GraphicsFormat.R8G8B8A8_UNorm, 1),
            ("rgba32.256x256.mip2", 256, 256, GraphicsFormat.R8G8B8A8_UNorm, 2),
            ("rgba32.256x256.mip3", 256, 256, GraphicsFormat.R8G8B8A8_UNorm, 3),
            ("r8.64x64", 64, 64, GraphicsFormat.R8_UNorm, 1),
            ("r8.128x128", 128, 128, GraphicsFormat.R8_UNorm, 1),
            ("r8.256x128", 256, 128, GraphicsFormat.R8_UNorm, 1),
            ("r8.256x256", 256, 256, GraphicsFormat.R8_UNorm, 1),
            ("rgbahalf.32x32", 32, 32, GraphicsFormat.R16G16B16A16_SFloat, 1),
            ("rgbahalf.64x32", 64, 32, GraphicsFormat.R16G16B16A16_SFloat, 1),
            ("rgbahalf.64x64", 64, 64, GraphicsFormat.R16G16B16A16_SFloat, 1),
            ("rgbahalf.128x64", 128, 64, GraphicsFormat.R16G16B16A16_SFloat, 1),
            ("rgbafloat.32x32", 32, 32, GraphicsFormat.R32G32B32A32_SFloat, 1),
            ("rgbafloat.64x32", 64, 32, GraphicsFormat.R32G32B32A32_SFloat, 1),
            ("rgbafloat.64x64", 64, 64, GraphicsFormat.R32G32B32A32_SFloat, 1),
        };

        foreach (var (name, w, h, fmt, mips) in sizeCases)
        {
            DrainLogs();
            Try("sparse.size." + name, () => InspectSparse(new SparseTexture(w, h, fmt, mips)));
        }
    }

    // ------------------------------------------------------------------ Unloaded-tile sampling

    static Color32 SampleUnloadedCenter(GraphicsFormat fmt)
    {
        var tex = new SparseTexture(256, 256, fmt, 1);
        tex.filterMode = FilterMode.Point;
        var prev = RenderTexture.active;
        var rt = new RenderTexture(64, 64, 0, GraphicsFormat.R8G8B8A8_UNorm);
        rt.Create();
        Graphics.Blit(tex, rt);
        RenderTexture.active = rt;
        var read = new Texture2D(64, 64, TextureFormat.RGBA32, false);
        read.ReadPixels(new Rect(0, 0, 64, 64), 0, 0);
        read.Apply();
        RenderTexture.active = prev;
        Color32 c = read.GetPixel(32, 32);
        DestroyImmediate(read);
        rt.Release();
        DestroyImmediate(tex);
        return c;
    }

    static string FmtColor(Color32 c) => $"{c.r},{c.g},{c.b},{c.a}";

    static void ProbeSparseUnloadedSampling()
    {
        foreach (var fmt in new[]
        {
            GraphicsFormat.R8G8B8A8_UNorm,
            GraphicsFormat.B8G8R8A8_UNorm,
            GraphicsFormat.R8_UNorm,
            GraphicsFormat.R16G16B16A16_SFloat,
            GraphicsFormat.R32G32B32A32_SFloat,
        })
        {
            DrainLogs();
            Record("sparse.unloaded." + fmt, FmtColor(SampleUnloadedCenter(fmt)));
            Record("sparse.unloaded." + fmt + ".logs", DrainLogs());
        }
    }

    // ------------------------------------------------------------------ GetTiledRenderTargetStorageSize

    static void ProbeTiledStorage()
    {
        DrainLogs();
        Record("tiled.max", SystemInfo.maxTiledPixelStorageSize.ToString());
        var formats = new[]
        {
            GraphicsFormat.R8_UNorm,
            GraphicsFormat.R8G8_UNorm,
            GraphicsFormat.R16_UNorm,
            GraphicsFormat.R16_SFloat,
            GraphicsFormat.R8G8B8A8_UNorm,
            GraphicsFormat.R8G8B8A8_SRGB,
            GraphicsFormat.B8G8R8A8_UNorm,
            GraphicsFormat.B8G8R8A8_SRGB,
            GraphicsFormat.B5G6R5_UNormPack16,
            GraphicsFormat.R4G4B4A4_UNormPack16,
            GraphicsFormat.A2B10G10R10_UNormPack32,
            GraphicsFormat.B10G11R11_UFloatPack32,
            GraphicsFormat.E5B9G9R9_UFloatPack32,
            GraphicsFormat.R16G16_SFloat,
            GraphicsFormat.R32_SFloat,
            GraphicsFormat.R16G16B16A16_SFloat,
            GraphicsFormat.R32G32_SFloat,
            GraphicsFormat.R32G32B32A32_SFloat,
            GraphicsFormat.D16_UNorm,
            GraphicsFormat.D24_UNorm_S8_UInt,
            GraphicsFormat.D32_SFloat,
            GraphicsFormat.D32_SFloat_S8_UInt,
            GraphicsFormat.S8_UInt,
            GraphicsFormat.None,
            GraphicsFormat.RGBA_DXT1_UNorm,
            GraphicsFormat.RGBA_ASTC4X4_UNorm,
            GraphicsFormat.RGB_ETC2_UNorm,
        };
        var samples = new[] { 1, 2, 4, 8, 0, -1 };
        foreach (var fmt in formats)
        {
            foreach (var s in samples)
                Try($"tiled.{fmt}.{s}", () => SystemInfo.GetTiledRenderTargetStorageSize(fmt, s).ToString());
        }
        Record("tiled.logs", DrainLogs());
    }

    // ------------------------------------------------------------------ LockBufferForWrite edge cases

    static string ReadAll(GraphicsBuffer buf)
    {
        var data = new int[buf.count];
        for (int i = 0; i < data.Length; i++) data[i] = -9;
        buf.GetData(data);
        return string.Join(",", data);
    }

    static void ProbeLockBufferEdgeCases()
    {
        var buf = new GraphicsBuffer(GraphicsBuffer.Target.Structured, GraphicsBuffer.UsageFlags.LockBufferForWrite, 8, 4);
        buf.SetData(new[] { 10, 11, 12, 13, 14, 15, 16, 17 });

        DrainLogs();
        var a1 = buf.LockBufferForWrite<int>(2, 3);
        a1[0] = 200; a1[2] = 202;
        Record("lock.whileLocked.full", ReadAll(buf));
        var slice = new int[3];
        buf.GetData(slice, 0, 2, 3);
        Record("lock.whileLocked.slice", string.Join(",", slice));
        buf.UnlockBufferAfterWrite<int>(3);
        Record("lock.whileLocked.after", ReadAll(buf));
        Record("lock.whileLocked.logs", DrainLogs());

        DrainLogs();
        var z0 = buf.LockBufferForWrite<int>(0, 0);
        buf.UnlockBufferAfterWrite<int>(0);
        Record("lock.zero.at0", $"len={z0.Length} log={DrainLogs()}");

        DrainLogs();
        var z7 = buf.LockBufferForWrite<int>(7, 0);
        buf.UnlockBufferAfterWrite<int>(0);
        Record("lock.zero.at7", $"len={z7.Length} log={DrainLogs()}");

        DrainLogs();
        var z8 = buf.LockBufferForWrite<int>(8, 0);
        buf.UnlockBufferAfterWrite<int>(0);
        Record("lock.zero.at8", $"len={z8.Length} log={DrainLogs()}");

        DrainLogs();
        var d1 = buf.LockBufferForWrite<int>(0, 2);
        d1[0] = 300;
        var d2 = buf.LockBufferForWrite<int>(4, 2);
        d2[0] = 400;
        Record("lock.double.logsBeforeUnlock", DrainLogs());
        Record("lock.double.whileLocked", ReadAll(buf));
        buf.UnlockBufferAfterWrite<int>(2);
        Record("lock.double.afterUnlock", ReadAll(buf));
        Record("lock.double.logsAfterUnlock", DrainLogs());

        DrainLogs();
        var n1 = buf.LockBufferForWrite<int>(1, 2);
        n1[0] = 500;
        Try("lock.negUnlock.call", () => { buf.UnlockBufferAfterWrite<int>(-1); return "ok"; });
        Record("lock.negUnlock.getData", ReadAll(buf));
        Record("lock.negUnlock.logsBeforeRelock", DrainLogs());
        var n2 = buf.LockBufferForWrite<int>(0, 1);
        buf.UnlockBufferAfterWrite<int>(0);
        Record("lock.negUnlock.logsAfterRelock", DrainLogs());
        Record("lock.negUnlock.after", ReadAll(buf));

        buf.Release();
    }
}
