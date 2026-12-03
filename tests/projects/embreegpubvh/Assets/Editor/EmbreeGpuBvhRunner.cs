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

            // TLAS multi-prim leaves and primID >= 2^29
            var tlasLeaf2Opts = new GpuBvhBuildOptions
            {
                quality = GpuBvhBuildQuality.Medium,
                minLeafSize = 2,
                maxLeafSize = 2,
                allowPrimitiveSplits = false,
                isTopLevel = true,
            };
            var fourIds = new[]
            {
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(0, 0, 0), upperBound = new Vector3(1, 1, 1), primID = 10u },
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(2, 0, 0), upperBound = new Vector3(3, 1, 1), primID = 20u },
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(4, 0, 0), upperBound = new Vector3(5, 1, 1), primID = 30u },
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(6, 0, 0), upperBound = new Vector3(7, 1, 1), primID = 40u },
            };
            Emit("tlas.four.leaf2", TryEval(() => FmtWords(GpuBvh.Build(tlasLeaf2Opts, fourIds))));
            var bigIds = new[]
            {
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(0, 0, 0), upperBound = new Vector3(1, 1, 1), primID = (1u << 29) + 5u },
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(2, 0, 0), upperBound = new Vector3(3, 1, 1), primID = (2u << 29) + 7u },
            };
            Emit("tlas.largePrimId", TryEval(() => FmtWords(GpuBvh.Build(topOpts, bigIds))));

            // Asymmetric 3-prim and 5-prim splits
            var rightHeavy = new[]
            {
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(0, 0, 0), upperBound = new Vector3(1, 1, 1), primID = 10u },
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(10, 0, 0), upperBound = new Vector3(11, 1, 1), primID = 20u },
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(12, 0, 0), upperBound = new Vector3(13, 1, 1), primID = 30u },
            };
            Emit("asym.three.rightHeavy", TryEval(() => FmtWords(GpuBvh.Build(baseOpts, rightHeavy))));
            var five = new GpuBvhPrimitiveDescriptor[5];
            for (uint i = 0; i < 5; i++)
                five[i] = new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(i * 2, 0, 0), upperBound = new Vector3(i * 2 + 1, 1, 1), primID = 10u + i };
            Emit("asym.five.line", TryEval(() => FmtWords(GpuBvh.Build(baseOpts, five))));

            // Early-leaf SAH stop threshold controls (minLeafSize=1, maxLeafSize=4)
            var med14 = new GpuBvhBuildOptions
            {
                quality = GpuBvhBuildQuality.Medium,
                minLeafSize = 1,
                maxLeafSize = 4,
                allowPrimitiveSplits = false,
                isTopLevel = false,
            };
            var ov14 = new[]
            {
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(0f, 0, 0), upperBound = new Vector3(1f, 1, 1), primID = 10u },
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(1.4f, 0, 0), upperBound = new Vector3(2.4f, 1, 1), primID = 20u },
            };
            var ov16 = new[]
            {
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(0f, 0, 0), upperBound = new Vector3(1f, 1, 1), primID = 10u },
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(1.6f, 0, 0), upperBound = new Vector3(2.6f, 1, 1), primID = 20u },
            };
            Emit("overlap.two.1.4", TryEval(() => FmtWords(GpuBvh.Build(med14, ov14))));
            Emit("overlap.two.1.6", TryEval(() => FmtWords(GpuBvh.Build(med14, ov16))));

            // Collinear zero-area scrambled points
            var colScrambled = new[]
            {
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(0, 0, 0), upperBound = new Vector3(0, 0, 0), primID = 1u },
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(100, 0, 0), upperBound = new Vector3(100, 0, 0), primID = 2u },
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(1, 0, 0), upperBound = new Vector3(1, 0, 0), primID = 3u },
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(101, 0, 0), upperBound = new Vector3(101, 0, 0), primID = 4u },
            };
            Emit("collinear.scrambled.max1", TryEval(() => FmtWords(GpuBvh.Build(baseOpts, colScrambled))));
            Emit("collinear.scrambled.max4", TryEval(() => FmtWords(GpuBvh.Build(med14, colScrambled))));

            // Single-leaf root header AABB disambiguation controls
            var twoRev = new[]
            {
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(2, 0, 0), upperBound = new Vector3(3, 1, 1), primID = 20u },
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(0, 0, 0), upperBound = new Vector3(1, 1, 1), primID = 10u },
            };
            var twoIdSwap = new[]
            {
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(2, 0, 0), upperBound = new Vector3(3, 1, 1), primID = 10u },
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(0, 0, 0), upperBound = new Vector3(1, 1, 1), primID = 20u },
            };
            var twoYMix = new[]
            {
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(2, 0, 0), upperBound = new Vector3(3, 1, 1), primID = 10u },
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(0, 2, 0), upperBound = new Vector3(1, 3, 1), primID = 20u },
            };
            Emit("singleLeaf.two.rev", TryEval(() => FmtWords(GpuBvh.Build(leaf4Opts, twoRev))));
            Emit("singleLeaf.two.idSwap", TryEval(() => FmtWords(GpuBvh.Build(leaf4Opts, twoIdSwap))));
            Emit("singleLeaf.two.yMix", TryEval(() => FmtWords(GpuBvh.Build(leaf4Opts, twoYMix))));

            // Clustered 20-prim X (Embree BinMapping bin count; dyadic coordinates avoid Mono vs CoreCLR float-gen drift)
            var cl20 = new GpuBvhPrimitiveDescriptor[20];
            for (uint i = 0; i < 18; i++)
                cl20[i] = new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(i * 0.0078125f, 0, 0), upperBound = new Vector3(i * 0.0078125f + 0.00390625f, 1, 1), primID = i + 1 };
            cl20[18] = new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(10, 0, 0), upperBound = new Vector3(11, 1, 1), primID = 19u };
            cl20[19] = new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(100, 0, 0), upperBound = new Vector3(101, 1, 1), primID = 20u };
            Emit("cluster.20.x", TryEval(() => FmtWords(GpuBvh.Build(baseOpts, cl20))));

            // 24 overlapping diagonal + small boxes across Low / Medium / High
            var diag = new GpuBvhPrimitiveDescriptor[24];
            for (uint i = 0; i < 12; i++)
                diag[i] = new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(i, i, i), upperBound = new Vector3(i + 10, i + 10, i + 10), primID = i + 1 };
            for (uint i = 0; i < 12; i++)
                diag[12 + i] = new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(i * 1.5f, i * 1.5f, i * 1.5f), upperBound = new Vector3(i * 1.5f + 0.5f, i * 1.5f + 0.5f, i * 1.5f + 0.5f), primID = 100u + i };
            var low14 = med14; low14.quality = GpuBvhBuildQuality.Low;
            var high14 = med14; high14.quality = GpuBvhBuildQuality.High;
            Emit("diag.low.nosplit", TryEval(() => FmtWords(GpuBvh.Build(low14, diag))));
            Emit("diag.med.nosplit", TryEval(() => FmtWords(GpuBvh.Build(med14, diag))));
            Emit("diag.high.nosplit", TryEval(() => FmtWords(GpuBvh.Build(high14, diag))));

            // 32 non-uniform 3D boxes across Low / Medium / High (dyadic coordinates for exact Mono/CoreCLR inputs)
            var nonUnif = new GpuBvhPrimitiveDescriptor[32];
            uint seed = 123456789u;
            for (uint i = 0; i < 32; i++)
            {
                seed = seed * 1664525u + 1013904223u;
                float x = (seed & 1023u) * 0.0625f;
                seed = seed * 1664525u + 1013904223u;
                float y = (seed & 511u) * 0.0625f;
                seed = seed * 1664525u + 1013904223u;
                float z = (seed & 255u) * 0.0625f;
                seed = seed * 1664525u + 1013904223u;
                float sx = 0.5f + (seed & 63u) * 0.0625f;
                float sy = 0.5f + ((seed >> 8) & 63u) * 0.0625f;
                float sz = 0.5f + ((seed >> 16) & 63u) * 0.0625f;
                nonUnif[i] = new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(x, y, z), upperBound = new Vector3(x + sx, y + sy, z + sz), primID = i + 1 };
            }
            Emit("nonunif32.low.max1", TryEval(() => FmtWords(GpuBvh.Build(lowOpts, nonUnif))));
            Emit("nonunif32.med.max1", TryEval(() => FmtWords(GpuBvh.Build(baseOpts, nonUnif))));
            Emit("nonunif32.high.max1", TryEval(() => FmtWords(GpuBvh.Build(highOpts, nonUnif))));
            Emit("nonunif32.low.max4", TryEval(() => FmtWords(GpuBvh.Build(low14, nonUnif))));
            Emit("nonunif32.med.max4", TryEval(() => FmtWords(GpuBvh.Build(med14, nonUnif))));

            var lowMin2 = leaf2Opts; lowMin2.quality = GpuBvhBuildQuality.Low;
            Emit("low.four.min2", TryEval(() => FmtWords(GpuBvh.Build(lowMin2, fourIds))));

            // Asymmetric collinear zero-area controls (binned SAH, not midpoint split)
            var colAsym3 = new[]
            {
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(0, 0, 0), upperBound = new Vector3(0, 0, 0), primID = 1u },
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(100, 0, 0), upperBound = new Vector3(100, 0, 0), primID = 2u },
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(40, 0, 0), upperBound = new Vector3(40, 0, 0), primID = 3u },
            };
            var colAsym4 = new[]
            {
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(0, 0, 0), upperBound = new Vector3(0, 0, 0), primID = 1u },
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(100, 0, 0), upperBound = new Vector3(100, 0, 0), primID = 2u },
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(20, 0, 0), upperBound = new Vector3(20, 0, 0), primID = 3u },
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(40, 0, 0), upperBound = new Vector3(40, 0, 0), primID = 4u },
            };
            var colY3 = new[]
            {
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(0, 0, 0), upperBound = new Vector3(0, 0, 0), primID = 1u },
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(0, 100, 0), upperBound = new Vector3(0, 100, 0), primID = 2u },
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(0, 40, 0), upperBound = new Vector3(0, 40, 0), primID = 3u },
            };
            Emit("collinear.asym.3", TryEval(() => FmtWords(GpuBvh.Build(baseOpts, colAsym3))));
            Emit("collinear.asym.4", TryEval(() => FmtWords(GpuBvh.Build(baseOpts, colAsym4))));
            Emit("collinear.y.3", TryEval(() => FmtWords(GpuBvh.Build(baseOpts, colY3))));

            // Non-ascending primID controls across BLAS, TLAS, coincident, and Low (Morton) paths
            var fourRevIds = new[]
            {
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(0, 0, 0), upperBound = new Vector3(1, 1, 1), primID = 40u },
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(2, 0, 0), upperBound = new Vector3(3, 1, 1), primID = 30u },
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(4, 0, 0), upperBound = new Vector3(5, 1, 1), primID = 20u },
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(6, 0, 0), upperBound = new Vector3(7, 1, 1), primID = 10u },
            };
            var sixMixIds = new[]
            {
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(0, 0, 0), upperBound = new Vector3(1, 1, 1), primID = 30u },
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(2, 0, 0), upperBound = new Vector3(3, 1, 1), primID = 10u },
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(4, 0, 0), upperBound = new Vector3(5, 1, 1), primID = 20u },
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(6, 0, 0), upperBound = new Vector3(7, 1, 1), primID = 60u },
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(8, 0, 0), upperBound = new Vector3(9, 1, 1), primID = 40u },
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(10, 0, 0), upperBound = new Vector3(11, 1, 1), primID = 50u },
            };
            var coincRev = new[]
            {
                new GpuBvhPrimitiveDescriptor { lowerBound = Vector3.zero, upperBound = Vector3.zero, primID = 30u },
                new GpuBvhPrimitiveDescriptor { lowerBound = Vector3.zero, upperBound = Vector3.zero, primID = 20u },
                new GpuBvhPrimitiveDescriptor { lowerBound = Vector3.zero, upperBound = Vector3.zero, primID = 10u },
            };
            var lowLeaf4 = leaf4Opts; lowLeaf4.quality = GpuBvhBuildQuality.Low;
            Emit("blas.leaf2.revPrimId", TryEval(() => FmtWords(GpuBvh.Build(leaf2Opts, fourRevIds))));
            Emit("tlas.leaf2.revPrimId", TryEval(() => FmtWords(GpuBvh.Build(tlasLeaf2Opts, fourRevIds))));
            Emit("blas.six.leaf3.mixPrimId", TryEval(() => FmtWords(GpuBvh.Build(leaf3Opts, sixMixIds))));
            Emit("coinc.three.revPrimId", TryEval(() => FmtWords(GpuBvh.Build(baseOpts, coincRev))));
            Emit("coinc.three.revPrimId.low", TryEval(() => FmtWords(GpuBvh.Build(lowOpts, coincRev))));
            var concentric = new[]
            {
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(0f, 0f, 0f), upperBound = new Vector3(2f, 2f, 2f), primID = 20u },
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(0.5f, 0.5f, 0.5f), upperBound = new Vector3(1.5f, 1.5f, 1.5f), primID = 10u },
            };
            Emit("singleLeaf.concentric.low", TryEval(() => FmtWords(GpuBvh.Build(lowLeaf4, concentric))));
            var dupId = new[]
            {
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(2f, 0f, 0f), upperBound = new Vector3(3f, 1f, 1f), primID = 10u },
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(0f, 0f, 0f), upperBound = new Vector3(1f, 1f, 1f), primID = 10u },
            };
            Emit("singleLeaf.two.dupId", TryEval(() => FmtWords(GpuBvh.Build(leaf4Opts, dupId))));
            Emit("low.four.min2.revPrimId", TryEval(() => FmtWords(GpuBvh.Build(lowMin2, fourRevIds))));
            Emit("singleLeaf.two.idSwap.low", TryEval(() => FmtWords(GpuBvh.Build(lowLeaf4, twoIdSwap))));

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
