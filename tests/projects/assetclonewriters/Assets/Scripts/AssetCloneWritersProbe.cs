using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using Unity.Collections;
using UnityEditor;
using UnityEngine;
using Object = UnityEngine.Object;

/// <summary>
/// Measures GPU visibility of unapplied SetPixels32, SetPixelData, LoadRawTextureData, and
/// ReadPixels writes on Texture2D sources and clones (before and after Apply, across mip levels
/// and with an active GetPixelData store).
/// </summary>
public sealed class AssetCloneWritersProbe : MonoBehaviour
{
    static readonly Color32 Red = new Color32(255, 0, 0, 255);
    static readonly Color32 Green = new Color32(0, 255, 0, 255);
    static readonly Color32 Blue = new Color32(0, 0, 255, 255);
    static readonly Color32 Cyan = new Color32(0, 255, 255, 255);
    static readonly Color32 Yellow = new Color32(255, 255, 0, 255);
    static readonly Color32 Magenta = new Color32(255, 0, 255, 255);
    static readonly Color32 White = new Color32(255, 255, 255, 255);

    readonly List<string> m_Lines = new List<string>();
    string m_Directory;
    Material m_Sample;
    RenderTexture m_SampleRt;
    Texture2D m_Readback;

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void StartProbe()
    {
        var dir = Environment.GetEnvironmentVariable("ASSET_CLONE_WRITERS_OUT");
        if (string.IsNullOrEmpty(dir)) return;
        var probe = new GameObject("AssetCloneWritersProbe").AddComponent<AssetCloneWritersProbe>();
        probe.m_Directory = dir;
    }

    void Add(string key, object value)
    {
        string json = value is string s ? "\"" + s.Replace("\\", "\\\\").Replace("\"", "\\\"") + "\""
            : value is bool b ? (b ? "true" : "false")
            : Convert.ToString(value, CultureInfo.InvariantCulture);
        m_Lines.Add("{\"k\": \"" + key + "\", \"v\": " + json + "}");
    }

    static string Hex(Color32 c) => $"{c.r:x2}{c.g:x2}{c.b:x2}{c.a:x2}";
    static string Hex(Color c) => Hex((Color32)c);

    static Color32[] Fill32(int count, Color32 c)
    {
        var arr = new Color32[count];
        for (int i = 0; i < count; i++) arr[i] = c;
        return arr;
    }

    static byte[] FillBytes(int count, Color32 c)
    {
        var arr = new byte[count * 4];
        for (int i = 0; i < count; i++)
        {
            arr[i * 4 + 0] = c.r;
            arr[i * 4 + 1] = c.g;
            arr[i * 4 + 2] = c.b;
            arr[i * 4 + 3] = c.a;
        }
        return arr;
    }

    static byte[] BuildRawChain(Color32 m0, Color32 m1, Color32 m2)
    {
        var bytes = new byte[(16 + 4 + 1) * 4];
        FillBytes(16, m0).CopyTo(bytes, 0);
        FillBytes(4, m1).CopyTo(bytes, 16 * 4);
        FillBytes(1, m2).CopyTo(bytes, 20 * 4);
        return bytes;
    }

    Texture2D MakeBaseTexture(string label)
    {
        var t = new Texture2D(4, 4, TextureFormat.RGBA32, true, true)
        {
            name = label,
            filterMode = FilterMode.Point,
            wrapMode = TextureWrapMode.Clamp,
        };
        t.SetPixels32(Fill32(16, Red), 0);
        t.SetPixels32(Fill32(4, Red), 1);
        t.SetPixels32(Fill32(1, Red), 2);
        t.Apply(false, false);
        return t;
    }

    string SampleGpu(Texture2D t, int mip)
    {
        var prev = RenderTexture.active;
        m_Sample.SetFloat("_Level", mip);
        Graphics.Blit(t, m_SampleRt, m_Sample);
        RenderTexture.active = m_SampleRt;
        m_Readback.ReadPixels(new Rect(0, 0, 1, 1), 0, 0, false);
        RenderTexture.active = prev;
        return Hex(m_Readback.GetPixel(0, 0));
    }

    void RecordMips(string prefix, Texture2D t)
    {
        for (int m = 0; m < t.mipmapCount; m++)
        {
            Add($"{prefix}.gpu.m{m}", SampleGpu(t, m));
            Add($"{prefix}.cpu.m{m}", Hex(t.GetPixels32(m)[0]));
        }
    }

    void RunWriterCase(string name, Action<Texture2D> writeSource, Action<Texture2D> writeClone)
    {
        var src = MakeBaseTexture(name);
        writeSource(src);
        RecordMips($"{name}.src.beforeClone", src);

        var clone = Object.Instantiate(src);
        RecordMips($"{name}.clone.initial", clone);
        RecordMips($"{name}.src.afterClone", src);

        writeClone(clone);
        RecordMips($"{name}.clone.afterWriteNoApply", clone);
        RecordMips($"{name}.src.afterCloneWrite", src);

        clone.Apply(false, false);
        RecordMips($"{name}.clone.afterApply", clone);
        RecordMips($"{name}.src.afterCloneApply", src);

        Object.DestroyImmediate(clone);
        RecordMips($"{name}.src.afterDestroy", src);

        src.Apply(false, false);
        RecordMips($"{name}.src.afterSourceApply", src);

        Object.DestroyImmediate(src);
    }

    void RunStoreCase(string name, Action<Texture2D> write)
    {
        var src = MakeBaseTexture(name);
        var view = src.GetPixelData<Color32>(0);
        Add($"{name}.viewLen", view.Length);
        write(src);
        Add($"{name}.src.gpu.m0", SampleGpu(src, 0));
        Add($"{name}.src.cpu.m0", Hex(src.GetPixels32(0)[0]));
        var clone = Object.Instantiate(src);
        Add($"{name}.clone.gpu.m0", SampleGpu(clone, 0));
        Add($"{name}.clone.cpu.m0", Hex(clone.GetPixels32(0)[0]));
        Add($"{name}.src.afterClone.gpu.m0", SampleGpu(src, 0));
        src.Apply(false, false);
        Add($"{name}.src.afterApply.gpu.m0", SampleGpu(src, 0));
        Object.DestroyImmediate(clone);
        Object.DestroyImmediate(src);
    }

    void ClearRt(RenderTexture rt, Color c)
    {
        var prev = RenderTexture.active;
        RenderTexture.active = rt;
        GL.Clear(true, true, c);
        RenderTexture.active = prev;
    }

    void ReadFromRt(Texture2D dst, RenderTexture rt, Color clearColor, bool recalcMips)
    {
        var prev = RenderTexture.active;
        RenderTexture.active = rt;
        GL.Clear(true, true, clearColor);
        dst.ReadPixels(new Rect(0, 0, 4, 4), 0, 0, recalcMips);
        RenderTexture.active = prev;
    }

    void Start()
    {
        m_Sample = new Material(Shader.Find("Probe/CloneWriterMipLevels"));
        m_SampleRt = new RenderTexture(1, 1, 0, RenderTextureFormat.ARGB32, RenderTextureReadWrite.Linear);
        m_SampleRt.Create();
        m_Readback = new Texture2D(1, 1, TextureFormat.RGBA32, false, true);

        var readSrcRt = new RenderTexture(4, 4, 0, RenderTextureFormat.ARGB32, RenderTextureReadWrite.Linear);
        readSrcRt.Create();

        // 1. SetPixels32 (full mip0 + mip1 unapplied edits)
        RunWriterCase(
            "setpixels32",
            t => { t.SetPixels32(Fill32(16, Green), 0); t.SetPixels32(Fill32(4, Cyan), 1); },
            t => { t.SetPixels32(Fill32(16, Blue), 0); t.SetPixels32(Fill32(4, Yellow), 1); });

        // 2. SetPixelData(byte[])
        RunWriterCase(
            "setpixeldata.array",
            t => { t.SetPixelData(FillBytes(16, Green), 0); t.SetPixelData(FillBytes(4, Cyan), 1); },
            t => { t.SetPixelData(FillBytes(16, Blue), 0); t.SetPixelData(FillBytes(4, Yellow), 1); });

        // 3. SetPixelData(NativeArray<byte>)
        RunWriterCase(
            "setpixeldata.native",
            t =>
            {
                using var m0 = new NativeArray<byte>(FillBytes(16, Green), Allocator.Temp);
                using var m1 = new NativeArray<byte>(FillBytes(4, Cyan), Allocator.Temp);
                t.SetPixelData(m0, 0);
                t.SetPixelData(m1, 1);
            },
            t =>
            {
                using var m0 = new NativeArray<byte>(FillBytes(16, Blue), Allocator.Temp);
                using var m1 = new NativeArray<byte>(FillBytes(4, Yellow), Allocator.Temp);
                t.SetPixelData(m0, 0);
                t.SetPixelData(m1, 1);
            });

        // 4. LoadRawTextureData(byte[])
        RunWriterCase(
            "loadraw.bytes",
            t => t.LoadRawTextureData(BuildRawChain(Green, Cyan, Yellow)),
            t => t.LoadRawTextureData(BuildRawChain(Blue, Magenta, White)));

        // 5. LoadRawTextureData(NativeArray<byte>)
        RunWriterCase(
            "loadraw.native",
            t =>
            {
                using var raw = new NativeArray<byte>(BuildRawChain(Green, Cyan, Yellow), Allocator.Temp);
                t.LoadRawTextureData(raw);
            },
            t =>
            {
                using var raw = new NativeArray<byte>(BuildRawChain(Blue, Magenta, White), Allocator.Temp);
                t.LoadRawTextureData(raw);
            });

        // 6. ReadPixels(recalculateMipMaps: true)
        RunWriterCase(
            "readpixels.recalcTrue",
            t => ReadFromRt(t, readSrcRt, Color.green, true),
            t => ReadFromRt(t, readSrcRt, Color.blue, true));

        // 7. ReadPixels(recalculateMipMaps: false)
        RunWriterCase(
            "readpixels.recalcFalse",
            t => ReadFromRt(t, readSrcRt, Color.green, false),
            t => ReadFromRt(t, readSrcRt, Color.blue, false));

        // 8. Active GetPixelData<Color32>(0) store controls across all four writers
        RunStoreCase("store.setpixels32", t => t.SetPixels32(Fill32(16, Green), 0));
        RunStoreCase("store.setpixeldata", t => t.SetPixelData(FillBytes(16, Green), 0));
        RunStoreCase("store.loadraw", t => t.LoadRawTextureData(BuildRawChain(Green, Cyan, Yellow)));
        RunStoreCase("store.readpixels", t => ReadFromRt(t, readSrcRt, Color.green, false));

        RenderTexture.active = null;
        readSrcRt.Release();
        Object.DestroyImmediate(readSrcRt);
        m_SampleRt.Release();
        Object.DestroyImmediate(m_SampleRt);
        Object.DestroyImmediate(m_Readback);
        Object.DestroyImmediate(m_Sample);

        Add("complete", true);
        Directory.CreateDirectory(m_Directory);
        File.WriteAllLines(Path.Combine(m_Directory, "values.jsonl"), m_Lines);
        EditorApplication.Exit(0);
    }
}
