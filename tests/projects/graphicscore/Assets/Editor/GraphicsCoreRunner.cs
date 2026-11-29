using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Text;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.Rendering;
using UnityEngine.SceneManagement;

public static class GraphicsCoreRunner
{
    static readonly StringBuilder s_Out = new StringBuilder();

    static void Emit(string key, object value)
    {
        string text;
        if (value == null) text = "null";
        else if (value is bool b) text = b ? "true" : "false";
        else if (value is float f) text = f.ToString("R", CultureInfo.InvariantCulture);
        else text = value.ToString();
        s_Out.Append("{\"k\":").Append(JsonStr(key)).Append(",\"v\":").Append(JsonStr(text)).Append("}\n");
    }

    static string JsonStr(string s)
    {
        var sb = new StringBuilder(s.Length + 2).Append('"');
        foreach (char c in s)
        {
            if (c == '\\') sb.Append("\\\\");
            else if (c == '"') sb.Append("\\\"");
            else if (c == '\n') sb.Append("\\n");
            else if (c == '\r') sb.Append("\\r");
            else if (c == '\t') sb.Append("\\t");
            else sb.Append(c);
        }
        return sb.Append('"').ToString();
    }

    static string TryEval(Func<object> f)
    {
        try { var r = f(); return r == null ? "null" : r.ToString(); }
        catch (TargetInvocationException tie) { var e = tie.InnerException ?? tie; return "ERR:" + e.GetType().Name; }
        catch (Exception e) { return "ERR:" + e.GetType().Name; }
    }

    static string FmtAssets<T>(HashSet<T> set) where T : UnityEngine.Object
    {
        if (set == null) return "<null>";
        return string.Join(",", set.Select(a => a == null ? "<null>" : a.name).OrderBy(n => n, StringComparer.Ordinal));
    }

    public static void Record()
    {
        var dir = Environment.GetEnvironmentVariable("GRAPHICS_CORE_OUT");
        if (string.IsNullOrEmpty(dir)) return;
        Directory.CreateDirectory(dir);
        int code = 0;
        try
        {
            RecordShaderUtil();
            RecordSystemInfo();
            RecordQualitySettings();
            RecordLightmapping();

            s_Out.Append("{\"k\":\"complete\",\"v\":true}\n");
            File.WriteAllText(Path.Combine(dir, "values.jsonl"), s_Out.ToString(), new UTF8Encoding(false));
        }
        catch (Exception e)
        {
            Debug.LogException(e);
            code = 1;
        }
        finally
        {
            EditorApplication.Exit(code);
        }
    }

    [InitializeOnLoadMethod]
    static void RunInUnbound()
    {
        if (Application.isBatchMode) return;
        var dir = Environment.GetEnvironmentVariable("GRAPHICS_CORE_OUT");
        if (string.IsNullOrEmpty(dir)) return;
        Record();
    }

    static void RecordShaderUtil()
    {
        bool initial = ShaderUtil.allowAsyncCompilation;
        Emit("su.async.init", initial);
        ShaderUtil.allowAsyncCompilation = false;
        Emit("su.async.false", ShaderUtil.allowAsyncCompilation);
        ShaderUtil.allowAsyncCompilation = true;
        Emit("su.async.true", ShaderUtil.allowAsyncCompilation);
        ShaderUtil.allowAsyncCompilation = initial;

        var npot = typeof(ShaderUtil).GetProperty("hardwareSupportsFullNPOT", BindingFlags.Static | BindingFlags.NonPublic | BindingFlags.Public);
        Emit("su.npot.found", npot != null);
        if (npot != null)
            Emit("su.npot.val", (bool)npot.GetValue(null));
    }

    static void RecordSystemInfo()
    {
        Emit("si.gpuRecorder", SystemInfo.supportsGpuRecorder);
        Emit("si.devGpuRecorder", UnityEngine.Device.SystemInfo.supportsGpuRecorder);
    }

    static void RecordQualitySettings()
    {
        string[] platforms = { "Standalone", "Android", "iPhone", "iOS", "WebGL", "tvOS", "UnknownPlatform", "", null };
        var internalGet = typeof(QualitySettings).GetMethod("InternalGetRenderPipelineAssetsForPlatform",
            BindingFlags.Static | BindingFlags.NonPublic | BindingFlags.Public);
        Emit("qs.internalGet.found", internalGet != null);

        foreach (var p in platforms)
        {
            string tag = p == null ? "null" : (p.Length == 0 ? "empty" : p);
            Emit($"qs.count.{tag}", TryEval(() => QualitySettings.GetActiveQualityLevelsForPlatformCount(p)));
            Emit($"qs.active.{tag}", TryEval(() => string.Join(",", QualitySettings.GetActiveQualityLevelsForPlatform(p))));

            if (internalGet != null)
            {
                Emit($"qs.internal.{tag}", TryEval(() =>
                {
                    var arr = (ScriptableObject[])internalGet.Invoke(null, new object[] { p });
                    if (arr == null) return "<null>";
                    return arr.Length + ":" + string.Join(",", arr.Select(a => a == null ? "<null>" : a.name));
                }));
            }

            Emit($"qs.rp2.{tag}", TryEval(() =>
            {
                QualitySettings.GetRenderPipelineAssetsForPlatform<RenderPipelineAsset>(p, out var set);
                return FmtAssets(set);
            }));

            Emit($"qs.rp3.{tag}", TryEval(() =>
            {
                QualitySettings.GetRenderPipelineAssetsForPlatform<RenderPipelineAsset>(p, out var set, out bool all);
                return $"{FmtAssets(set)}|all={all}";
            }));

            Emit($"qs.rpA.{tag}", TryEval(() =>
            {
                QualitySettings.GetRenderPipelineAssetsForPlatform<ProbeRpA>(p, out var set, out bool all);
                return $"{FmtAssets(set)}|all={all}";
            }));
        }
    }

    static void RecordLightmapping()
    {
        int updatedCount = 0;
        Action onUpdated = () => updatedCount++;
        Lightmapping.lightingDataUpdated += onUpdated;
        try
        {
            var sA = EditorSceneManager.OpenScene("Assets/Scenes/Probe.unity", OpenSceneMode.Single);
            var sB = EditorSceneManager.NewScene(NewSceneSetup.EmptyScene, NewSceneMode.Additive);

            Emit("lm.init.a", Lightmapping.GetLightingDataAssetForScene(sA) == null ? "null" : Lightmapping.GetLightingDataAssetForScene(sA).name);
            Emit("lm.init.b", Lightmapping.GetLightingDataAssetForScene(sB) == null ? "null" : Lightmapping.GetLightingDataAssetForScene(sB).name);

            Emit("lm.setNull.a", TryEval(() => { Lightmapping.SetLightingDataAssetForScene(sA, null); return Lightmapping.GetLightingDataAssetForScene(sA) == null ? "null" : Lightmapping.GetLightingDataAssetForScene(sA).name; }));
            Emit("lm.setNull.invalid", TryEval(() => { Lightmapping.SetLightingDataAssetForScene(default, null); return "ok"; }));

            updatedCount = 0;
            Emit("lm.clearLda", TryEval(() => { Lightmapping.ClearLightingDataAsset(); return "ok"; }));
            Emit("lm.clearLda.after", Lightmapping.lightingDataAsset == null ? "null" : Lightmapping.lightingDataAsset.name);
            Emit("lm.clearLda.updated", updatedCount);

            updatedCount = 0;
            Emit("lm.clear", TryEval(() => { Lightmapping.Clear(); return "ok"; }));
            Emit("lm.clear.lightmaps", LightmapSettings.lightmaps.Length);
            Emit("lm.clear.updated", updatedCount);

            Emit("lm.clearDiskCache", TryEval(() => { Lightmapping.ClearDiskCache(); return "ok"; }));
        }
        finally
        {
            Lightmapping.lightingDataUpdated -= onUpdated;
        }
    }
}
