using System;
using System.Globalization;
using System.IO;
using System.Text;
using UnityEditor;
using UnityEditor.Embree;
using UnityEngine;

public static class EmbreeGpuBvhRunner
{
    const string OutVar = "EMBREE_GPUBVH_OUT";
    static readonly StringBuilder s_Out = new StringBuilder();

    static void Emit(string key, object value)
    {
        string text;
        if (value == null) text = "null";
        else if (value is bool b) text = b ? "true" : "false";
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
        try
        {
            var r = f();
            return r == null ? "null" : r.ToString();
        }
        catch (Exception e)
        {
            return "ERR:" + e.GetType().Name;
        }
    }

    static string FmtWords(uint[] words)
    {
        if (words == null) return "null";
        var sb = new StringBuilder();
        sb.Append("len=").Append(words.Length);
        if (words.Length > 0)
        {
            sb.Append(':');
            for (int i = 0; i < words.Length; i++)
            {
                if (i > 0) sb.Append(',');
                sb.Append(words[i].ToString(CultureInfo.InvariantCulture));
            }
        }
        return sb.ToString();
    }

    static bool IsExecuteMethod()
    {
        foreach (var arg in Environment.GetCommandLineArgs())
            if (arg == "-executeMethod") return true;
        return false;
    }

    [InitializeOnLoadMethod]
    static void AutoRun()
    {
        if (string.IsNullOrEmpty(Environment.GetEnvironmentVariable(OutVar))) return;
        if (IsExecuteMethod()) return;
        Record();
    }

    public static void Record()
    {
        var dir = Environment.GetEnvironmentVariable(OutVar);
        if (string.IsNullOrEmpty(dir)) return;
        Directory.CreateDirectory(dir);
        s_Out.Clear();

        try
        {
            var defOpts = default(GpuBvhBuildOptions);
            Emit("opts.default",
                $"q={(int)defOpts.quality}|min={defOpts.minLeafSize}|max={defOpts.maxLeafSize}|split={defOpts.allowPrimitiveSplits}|top={defOpts.isTopLevel}");
            var opts = new GpuBvhBuildOptions
            {
                quality = GpuBvhBuildQuality.High,
                minLeafSize = 2,
                maxLeafSize = 8,
                allowPrimitiveSplits = true,
                isTopLevel = true,
            };
            Emit("opts.assigned",
                $"q={(int)opts.quality}|min={opts.minLeafSize}|max={opts.maxLeafSize}|split={opts.allowPrimitiveSplits}|top={opts.isTopLevel}");

            var defPrim = default(GpuBvhPrimitiveDescriptor);
            Emit("prim.default", $"lo={defPrim.lowerBound}|hi={defPrim.upperBound}|id={defPrim.primID}");
            var p = new GpuBvhPrimitiveDescriptor
            {
                lowerBound = new Vector3(-1f, 2f, -3f),
                upperBound = new Vector3(4f, 5f, 6f),
                primID = 42u,
            };
            Emit("prim.assigned", $"lo={p.lowerBound}|hi={p.upperBound}|id={p.primID}");

            var baseOpts = new GpuBvhBuildOptions
            {
                quality = GpuBvhBuildQuality.Medium,
                minLeafSize = 1,
                maxLeafSize = 1,
                allowPrimitiveSplits = false,
                isTopLevel = false,
            };

            var one = new[]
            {
                new GpuBvhPrimitiveDescriptor { lowerBound = Vector3.zero, upperBound = Vector3.one, primID = 42u },
            };
            Emit("build.one.blas", TryEval(() => FmtWords(GpuBvh.Build(baseOpts, one))));

            var one99 = new[]
            {
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(-2, 3, -4), upperBound = new Vector3(5, 6, 7), primID = 99u },
            };
            Emit("build.one.nonUnit", TryEval(() => FmtWords(GpuBvh.Build(baseOpts, one99))));

            var topOpts = baseOpts;
            topOpts.isTopLevel = true;
            Emit("build.one.tlas", TryEval(() => FmtWords(GpuBvh.Build(topOpts, one))));

            var two = new[]
            {
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(0, 0, 0), upperBound = new Vector3(1, 1, 1), primID = 10u },
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(2, 0, 0), upperBound = new Vector3(3, 1, 1), primID = 20u },
            };
            Emit("build.two.max1", TryEval(() => FmtWords(GpuBvh.Build(baseOpts, two))));
            Emit("build.two.tlas", TryEval(() => FmtWords(GpuBvh.Build(topOpts, two))));

            var leaf4Opts = new GpuBvhBuildOptions
            {
                quality = GpuBvhBuildQuality.Medium,
                minLeafSize = 2,
                maxLeafSize = 4,
                allowPrimitiveSplits = false,
                isTopLevel = false,
            };
            Emit("build.two.leaf4", TryEval(() => FmtWords(GpuBvh.Build(leaf4Opts, two))));
            var tlasLeaf4 = leaf4Opts;
            tlasLeaf4.isTopLevel = true;
            Emit("build.two.tlasLeaf4", TryEval(() => FmtWords(GpuBvh.Build(tlasLeaf4, two))));

            var six = new GpuBvhPrimitiveDescriptor[6];
            for (uint i = 0; i < 6; i++)
                six[i] = new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(i * 2, 0, 0), upperBound = new Vector3(i * 2 + 1, 1, 1), primID = 100u + i };
            var leaf3Opts = new GpuBvhBuildOptions
            {
                quality = GpuBvhBuildQuality.Medium,
                minLeafSize = 3,
                maxLeafSize = 3,
                allowPrimitiveSplits = false,
                isTopLevel = false,
            };
            Emit("build.six.leaf3", TryEval(() => FmtWords(GpuBvh.Build(leaf3Opts, six))));
            var eight = new GpuBvhPrimitiveDescriptor[8];
            for (uint i = 0; i < 8; i++)
                eight[i] = new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(i * 2, 0, 0), upperBound = new Vector3(i * 2 + 1, 1, 1), primID = 200u + i };
            var leaf4Exact = new GpuBvhBuildOptions
            {
                quality = GpuBvhBuildQuality.Medium,
                minLeafSize = 4,
                maxLeafSize = 4,
                allowPrimitiveSplits = false,
                isTopLevel = false,
            };
            Emit("build.eight.leaf4", TryEval(() => FmtWords(GpuBvh.Build(leaf4Exact, eight))));

            var four = new[]
            {
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(0, 0, 0), upperBound = new Vector3(1, 1, 1), primID = 1u },
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(2, 0, 0), upperBound = new Vector3(3, 1, 1), primID = 2u },
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(4, 0, 0), upperBound = new Vector3(5, 1, 1), primID = 3u },
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(6, 0, 0), upperBound = new Vector3(7, 1, 1), primID = 4u },
            };
            Emit("build.four.max1", TryEval(() => FmtWords(GpuBvh.Build(baseOpts, four))));
            Emit("build.four.tlas", TryEval(() => FmtWords(GpuBvh.Build(topOpts, four))));
            Emit("build.four.leaf4", TryEval(() => FmtWords(GpuBvh.Build(leaf4Opts, four))));
            var leaf2Opts = new GpuBvhBuildOptions
            {
                quality = GpuBvhBuildQuality.Medium,
                minLeafSize = 2,
                maxLeafSize = 2,
                allowPrimitiveSplits = false,
                isTopLevel = false,
            };
            Emit("build.four.leaf2", TryEval(() => FmtWords(GpuBvh.Build(leaf2Opts, four))));
            var highOpts = baseOpts;
            highOpts.quality = GpuBvhBuildQuality.High;
            Emit("build.four.high", TryEval(() => FmtWords(GpuBvh.Build(highOpts, four))));
            var lowOpts = baseOpts;
            lowOpts.quality = GpuBvhBuildQuality.Low;
            Emit("build.four.low", TryEval(() => FmtWords(GpuBvh.Build(lowOpts, four))));

            var max8Opts = new GpuBvhBuildOptions
            {
                quality = GpuBvhBuildQuality.Medium,
                minLeafSize = 1,
                maxLeafSize = 8,
                allowPrimitiveSplits = false,
                isTopLevel = false,
            };
            Emit("build.eight.max8", TryEval(() => FmtWords(GpuBvh.Build(max8Opts, eight))));
            var coincident = new[]
            {
                new GpuBvhPrimitiveDescriptor { lowerBound = Vector3.zero, upperBound = Vector3.zero, primID = 1u },
                new GpuBvhPrimitiveDescriptor { lowerBound = Vector3.zero, upperBound = Vector3.zero, primID = 2u },
                new GpuBvhPrimitiveDescriptor { lowerBound = Vector3.zero, upperBound = Vector3.zero, primID = 3u },
            };
            Emit("build.coincident.three", TryEval(() => FmtWords(GpuBvh.Build(baseOpts, coincident))));

            s_Out.Append("{\"k\":\"complete\",\"v\":true}\n");
            File.WriteAllText(Path.Combine(dir, "values.jsonl"), s_Out.ToString(), new UTF8Encoding(false));
        }
        catch (Exception e)
        {
            Debug.LogException(e);
            if (IsExecuteMethod()) EditorApplication.Exit(1);
            return;
        }

        if (IsExecuteMethod()) EditorApplication.Exit(0);
    }
}
