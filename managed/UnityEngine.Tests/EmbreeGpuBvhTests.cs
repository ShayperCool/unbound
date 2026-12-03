using System;
using UnityEditor.Embree;
using UnityEngine;
using Xunit;

namespace UnityEngine.Tests
{
    public sealed class EmbreeGpuBvhTests
    {
        static int StubHits(string member)
        {
            foreach (var entry in Unbound.Runtime.Stubs.HitReport())
                if (entry.Key == member)
                    return entry.Value;
            return 0;
        }

        [Fact]
        public void OptionsPrimitivesAndBvhLayoutMatchMeasured6000_0()
        {
            using var pin = TestRelease.Pin(TestRelease.Measured);

            var defOpts = default(GpuBvhBuildOptions);
            Assert.Equal(GpuBvhBuildQuality.Low, defOpts.quality);
            Assert.Equal(0u, defOpts.minLeafSize);
            Assert.Equal(0u, defOpts.maxLeafSize);
            Assert.False(defOpts.allowPrimitiveSplits);
            Assert.False(defOpts.isTopLevel);

            var roundTripOpts = new GpuBvhBuildOptions
            {
                quality = GpuBvhBuildQuality.High,
                minLeafSize = 2,
                maxLeafSize = 4,
                allowPrimitiveSplits = true,
                isTopLevel = true,
            };
            Assert.Equal(GpuBvhBuildQuality.High, roundTripOpts.quality);
            Assert.Equal(2u, roundTripOpts.minLeafSize);
            Assert.Equal(4u, roundTripOpts.maxLeafSize);
            Assert.True(roundTripOpts.allowPrimitiveSplits);
            Assert.True(roundTripOpts.isTopLevel);

            var defPrim = default(GpuBvhPrimitiveDescriptor);
            Assert.Equal(Vector3.zero, defPrim.lowerBound);
            Assert.Equal(Vector3.zero, defPrim.upperBound);
            Assert.Equal(0u, defPrim.primID);
            var roundTripPrim = new GpuBvhPrimitiveDescriptor
            {
                lowerBound = new Vector3(-1f, 2f, -3f),
                upperBound = new Vector3(4f, 5f, 6f),
                primID = 42u,
            };
            Assert.Equal(new Vector3(-1f, 2f, -3f), roundTripPrim.lowerBound);
            Assert.Equal(new Vector3(4f, 5f, 6f), roundTripPrim.upperBound);
            Assert.Equal(42u, roundTripPrim.primID);

            var opts = new GpuBvhBuildOptions
            {
                quality = GpuBvhBuildQuality.Medium,
                minLeafSize = 1,
                maxLeafSize = 1,
                allowPrimitiveSplits = false,
                isTopLevel = false,
            };

            Assert.Throws<ArgumentException>(() => GpuBvh.Build(opts, Span<GpuBvhPrimitiveDescriptor>.Empty));

            var one = new[]
            {
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(-2, 3, -4), upperBound = new Vector3(5, 6, 7), primID = 99u },
            };
            uint[] wOne = GpuBvh.Build(opts, one);
            Assert.Equal(16, wOne.Length);
            Assert.Equal(0u, wOne[0]);
            Assert.Equal(0u, wOne[1]);
            Assert.Equal(2147483648u, wOne[2]);
            Assert.Equal(1u, wOne[3]);
            Assert.Equal(-2f, BitConverter.UInt32BitsToSingle(wOne[4]));
            Assert.Equal(7f, BitConverter.UInt32BitsToSingle(wOne[9]));

            // Single-leaf root header AABB uses order[0]: lowest primID on Medium/High, first Morton primitive on Low.
            var twoRev = new[]
            {
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(2, 0, 0), upperBound = new Vector3(3, 1, 1), primID = 20u },
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(0, 0, 0), upperBound = new Vector3(1, 1, 1), primID = 10u },
            };
            var leaf24 = new GpuBvhBuildOptions { quality = GpuBvhBuildQuality.Medium, minLeafSize = 2, maxLeafSize = 4 };
            uint[] wRev = GpuBvh.Build(leaf24, twoRev);
            Assert.Equal(16, wRev.Length);
            Assert.Equal(0f, BitConverter.UInt32BitsToSingle(wRev[4]));
            Assert.Equal(1f, BitConverter.UInt32BitsToSingle(wRev[7]));

            var twoIdSwap = new[]
            {
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(2, 0, 0), upperBound = new Vector3(3, 1, 1), primID = 10u },
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(0, 0, 0), upperBound = new Vector3(1, 1, 1), primID = 20u },
            };
            uint[] wIdSwapMed = GpuBvh.Build(leaf24, twoIdSwap);
            Assert.Equal(2f, BitConverter.UInt32BitsToSingle(wIdSwapMed[4]));
            Assert.Equal(3f, BitConverter.UInt32BitsToSingle(wIdSwapMed[7]));
            var lowLeaf24 = leaf24; lowLeaf24.quality = GpuBvhBuildQuality.Low;
            uint[] wIdSwapLow = GpuBvh.Build(lowLeaf24, twoIdSwap);
            Assert.Equal(0f, BitConverter.UInt32BitsToSingle(wIdSwapLow[4]));
            Assert.Equal(1f, BitConverter.UInt32BitsToSingle(wIdSwapLow[7]));

            var two = new[]
            {
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(0, 0, 0), upperBound = new Vector3(1, 1, 1), primID = 10u },
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(2, 0, 0), upperBound = new Vector3(3, 1, 1), primID = 20u },
            };
            uint[] wTwoBlas = GpuBvh.Build(opts, two);
            Assert.Equal(40, wTwoBlas.Length);
            Assert.Equal(1u, wTwoBlas[0]);
            Assert.Equal(2u, wTwoBlas[1]);
            Assert.Equal(2147483648u, wTwoBlas[16]);
            Assert.Equal(2147483649u, wTwoBlas[17]);
            Assert.Equal(2147483647u, wTwoBlas[18]);
            Assert.Equal(10u, wTwoBlas[35]);
            Assert.Equal(20u, wTwoBlas[39]);

            var topOpts = opts;
            topOpts.isTopLevel = true;
            uint[] wTwoTlas = GpuBvh.Build(topOpts, two);
            Assert.Equal(32, wTwoTlas.Length);
            Assert.Equal(2u, wTwoTlas[1]);
            Assert.Equal(2147483658u, wTwoTlas[16]);
            Assert.Equal(2147483668u, wTwoTlas[17]);

            // TLAS multi-prim leaves emit leaf count in words[1] and preserve high primID bits without count bits.
            var four = new[]
            {
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(0, 0, 0), upperBound = new Vector3(1, 1, 1), primID = 10u },
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(2, 0, 0), upperBound = new Vector3(3, 1, 1), primID = 20u },
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(4, 0, 0), upperBound = new Vector3(5, 1, 1), primID = 30u },
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(6, 0, 0), upperBound = new Vector3(7, 1, 1), primID = 40u },
            };
            var tlasLeaf2 = new GpuBvhBuildOptions { quality = GpuBvhBuildQuality.Medium, minLeafSize = 2, maxLeafSize = 2, isTopLevel = true };
            uint[] wTlas2 = GpuBvh.Build(tlasLeaf2, four);
            Assert.Equal(32, wTlas2.Length);
            Assert.Equal(2u, wTlas2[1]);
            Assert.Equal((1u << 31) | 10u, wTlas2[16]);
            Assert.Equal((1u << 31) | 30u, wTlas2[17]);

            var bigIds = new[]
            {
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(0, 0, 0), upperBound = new Vector3(1, 1, 1), primID = (1u << 29) + 5u },
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(2, 0, 0), upperBound = new Vector3(3, 1, 1), primID = (2u << 29) + 7u },
            };
            uint[] wBig = GpuBvh.Build(topOpts, bigIds);
            Assert.Equal((1u << 31) | ((1u << 29) + 5u), wBig[16]);
            Assert.Equal((1u << 31) | ((2u << 29) + 7u), wBig[17]);

            // Collinear zero-area points use binned SAH (including asymmetric 3- and 4-point distributions).
            var collinear = new[]
            {
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(0, 0, 0), upperBound = new Vector3(0, 0, 0), primID = 1u },
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(100, 0, 0), upperBound = new Vector3(100, 0, 0), primID = 2u },
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(1, 0, 0), upperBound = new Vector3(1, 0, 0), primID = 3u },
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(101, 0, 0), upperBound = new Vector3(101, 0, 0), primID = 4u },
            };
            uint[] wCol = GpuBvh.Build(opts, collinear);
            Assert.Equal(80, wCol.Length);
            Assert.Equal(1f, BitConverter.UInt32BitsToSingle(wCol[23]));
            Assert.Equal(100f, BitConverter.UInt32BitsToSingle(wCol[26]));

            var colAsym3 = new[]
            {
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(0, 0, 0), upperBound = new Vector3(0, 0, 0), primID = 1u },
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(100, 0, 0), upperBound = new Vector3(100, 0, 0), primID = 2u },
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(40, 0, 0), upperBound = new Vector3(40, 0, 0), primID = 3u },
            };
            uint[] wColAsym3 = GpuBvh.Build(opts, colAsym3);
            Assert.Equal(60, wColAsym3.Length);
            Assert.Equal(40f, BitConverter.UInt32BitsToSingle(wColAsym3[20]));
            Assert.Equal(100f, BitConverter.UInt32BitsToSingle(wColAsym3[23]));
            Assert.Equal(0f, BitConverter.UInt32BitsToSingle(wColAsym3[26]));
            Assert.Equal(1u, wColAsym3[51]);
            Assert.Equal(3u, wColAsym3[55]);
            Assert.Equal(2u, wColAsym3[59]);

            var colAsym4 = new[]
            {
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(0, 0, 0), upperBound = new Vector3(0, 0, 0), primID = 1u },
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(100, 0, 0), upperBound = new Vector3(100, 0, 0), primID = 2u },
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(20, 0, 0), upperBound = new Vector3(20, 0, 0), primID = 3u },
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(40, 0, 0), upperBound = new Vector3(40, 0, 0), primID = 4u },
            };
            uint[] wColAsym4 = GpuBvh.Build(opts, colAsym4);
            Assert.Equal(80, wColAsym4.Length);
            Assert.Equal(0f, BitConverter.UInt32BitsToSingle(wColAsym4[20]));
            Assert.Equal(20f, BitConverter.UInt32BitsToSingle(wColAsym4[23]));
            Assert.Equal(40f, BitConverter.UInt32BitsToSingle(wColAsym4[26]));
            Assert.Equal(100f, BitConverter.UInt32BitsToSingle(wColAsym4[29]));
            Assert.Equal(1u, wColAsym4[67]);
            Assert.Equal(3u, wColAsym4[71]);
            Assert.Equal(4u, wColAsym4[75]);
            Assert.Equal(2u, wColAsym4[79]);

            // Non-ascending primIDs: Medium/High stably sort by primID across BLAS, TLAS, and coincident leaves; Low keeps Morton order.
            var fourRevIds = new[]
            {
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(0, 0, 0), upperBound = new Vector3(1, 1, 1), primID = 40u },
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(2, 0, 0), upperBound = new Vector3(3, 1, 1), primID = 30u },
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(4, 0, 0), upperBound = new Vector3(5, 1, 1), primID = 20u },
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(6, 0, 0), upperBound = new Vector3(7, 1, 1), primID = 10u },
            };
            var blasLeaf2 = new GpuBvhBuildOptions { quality = GpuBvhBuildQuality.Medium, minLeafSize = 2, maxLeafSize = 2, isTopLevel = false };
            uint[] wBlasRev = GpuBvh.Build(blasLeaf2, fourRevIds);
            Assert.Equal(48, wBlasRev.Length);
            Assert.Equal(30u, wBlasRev[35]);
            Assert.Equal(40u, wBlasRev[39]);
            Assert.Equal(10u, wBlasRev[43]);
            Assert.Equal(20u, wBlasRev[47]);

            uint[] wTlasRev = GpuBvh.Build(tlasLeaf2, fourRevIds);
            Assert.Equal(32, wTlasRev.Length);
            Assert.Equal((1u << 31) | 30u, wTlasRev[16]);
            Assert.Equal((1u << 31) | 10u, wTlasRev[17]);

            var lowLeaf2 = blasLeaf2; lowLeaf2.quality = GpuBvhBuildQuality.Low;
            uint[] wLowRev = GpuBvh.Build(lowLeaf2, fourRevIds);
            Assert.Equal(48, wLowRev.Length);
            Assert.Equal(40u, wLowRev[35]);
            Assert.Equal(30u, wLowRev[39]);
            Assert.Equal(20u, wLowRev[43]);
            Assert.Equal(10u, wLowRev[47]);

            var coincRev = new[]
            {
                new GpuBvhPrimitiveDescriptor { lowerBound = Vector3.zero, upperBound = Vector3.zero, primID = 30u },
                new GpuBvhPrimitiveDescriptor { lowerBound = Vector3.zero, upperBound = Vector3.zero, primID = 20u },
                new GpuBvhPrimitiveDescriptor { lowerBound = Vector3.zero, upperBound = Vector3.zero, primID = 10u },
            };
            uint[] wCoincRev = GpuBvh.Build(opts, coincRev);
            Assert.Equal(60, wCoincRev.Length);
            Assert.Equal(10u, wCoincRev[51]);
            Assert.Equal(20u, wCoincRev[55]);
            Assert.Equal(30u, wCoincRev[59]);

            // Low breaks equal Morton codes by input index (not primID), both in tree leaves and single-leaf roots.
            var lowOpts = opts; lowOpts.quality = GpuBvhBuildQuality.Low;
            uint[] wCoincRevLow = GpuBvh.Build(lowOpts, coincRev);
            Assert.Equal(60, wCoincRevLow.Length);
            Assert.Equal(2147483648u, wCoincRevLow[16]);
            Assert.Equal(1u, wCoincRevLow[17]);
            Assert.Equal(30u, wCoincRevLow[51]);
            Assert.Equal(20u, wCoincRevLow[55]);
            Assert.Equal(10u, wCoincRevLow[59]);

            var concentric = new[]
            {
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(0f, 0f, 0f), upperBound = new Vector3(2f, 2f, 2f), primID = 20u },
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(0.5f, 0.5f, 0.5f), upperBound = new Vector3(1.5f, 1.5f, 1.5f), primID = 10u },
            };
            uint[] wConcLow = GpuBvh.Build(lowLeaf24, concentric);
            Assert.Equal(16, wConcLow.Length);
            Assert.Equal(0f, BitConverter.UInt32BitsToSingle(wConcLow[4]));
            Assert.Equal(2f, BitConverter.UInt32BitsToSingle(wConcLow[7]));

            var dupId = new[]
            {
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(2f, 0f, 0f), upperBound = new Vector3(3f, 1f, 1f), primID = 10u },
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(0f, 0f, 0f), upperBound = new Vector3(1f, 1f, 1f), primID = 10u },
            };
            uint[] wDupId = GpuBvh.Build(leaf24, dupId);
            Assert.Equal(16, wDupId.Length);
            Assert.Equal(2f, BitConverter.UInt32BitsToSingle(wDupId[4]));
            Assert.Equal(3f, BitConverter.UInt32BitsToSingle(wDupId[7]));

            // Subnormal centroid extent where both SAH scale (3.96f / 2e-39f = +Inf) and Morton scale (1013.76f / 2e-39f = +Inf)
            // overflow to +Infinity: guards skip the overflowing axis and fall back cleanly to start + count / 2.
            var subnormal = new[]
            {
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(0f, 0f, 0f), upperBound = new Vector3(0f, 0f, 0f), primID = 1u },
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(1e-39f, 0f, 0f), upperBound = new Vector3(1e-39f, 0f, 0f), primID = 2u },
                new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(4e-40f, 0f, 0f), upperBound = new Vector3(4e-40f, 0f, 0f), primID = 3u },
            };
            uint[] wSubMed = GpuBvh.Build(opts, subnormal);
            Assert.Equal(60, wSubMed.Length);
            Assert.Equal(2u, wSubMed[0]);
            Assert.Equal(3u, wSubMed[1]);
            Assert.Equal(4e-40f, BitConverter.UInt32BitsToSingle(wSubMed[20]));
            Assert.Equal(1e-39f, BitConverter.UInt32BitsToSingle(wSubMed[23]));
            Assert.Equal(0f, BitConverter.UInt32BitsToSingle(wSubMed[26]));
            Assert.Equal(1u, wSubMed[51]);
            Assert.Equal(2u, wSubMed[55]);
            Assert.Equal(3u, wSubMed[59]);

            uint[] wSubLow = GpuBvh.Build(lowOpts, subnormal);
            Assert.Equal(60, wSubLow.Length);
            Assert.Equal(2u, wSubLow[0]);
            Assert.Equal(3u, wSubLow[1]);
            Assert.Equal(1u, wSubLow[51]);
            Assert.Equal(2u, wSubLow[55]);
            Assert.Equal(3u, wSubLow[59]);

            // Early-leaf SAH stop threshold: dx=1.4 stays single leaf, dx=1.6 splits.
            var med14 = new GpuBvhBuildOptions { quality = GpuBvhBuildQuality.Medium, minLeafSize = 1, maxLeafSize = 4 };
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
            Assert.Equal(16, GpuBvh.Build(med14, ov14).Length);
            Assert.Equal(40, GpuBvh.Build(med14, ov16).Length);

            // Low (Morton) vs Medium (SAH) produce distinct trees on overlapping diagonal boxes.
            var diag = new GpuBvhPrimitiveDescriptor[24];
            for (uint i = 0; i < 12; i++)
                diag[i] = new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(i, i, i), upperBound = new Vector3(i + 10, i + 10, i + 10), primID = i + 1 };
            for (uint i = 0; i < 12; i++)
                diag[12 + i] = new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(i * 1.5f, i * 1.5f, i * 1.5f), upperBound = new Vector3(i * 1.5f + 0.5f, i * 1.5f + 0.5f, i * 1.5f + 0.5f), primID = 100u + i };
            var low14 = med14; low14.quality = GpuBvhBuildQuality.Low;
            Assert.Equal(23u, GpuBvh.Build(low14, diag)[0]);
            Assert.Equal(10u, GpuBvh.Build(med14, diag)[0]);

            // Unmeasured allowPrimitiveSplits=true and oversize leaves (>4) report Stubs.Ignored loudly.
            var splitKey = "UnityEditor.Embree.GpuBvh.Build: allowPrimitiveSplits is not implemented; building without primitive splits";
            int splitBefore = StubHits(splitKey);
            var splitOpts = med14; splitOpts.allowPrimitiveSplits = true;
            _ = GpuBvh.Build(splitOpts, diag);
            Assert.True(StubHits(splitKey) > splitBefore);

            var oversizeKey = "UnityEditor.Embree.GpuBvh.Build: leaf sizes above 4 are clamped to 4 (2-bit leaf count limit)";
            int oversizeBefore = StubHits(oversizeKey);
            var ov6 = new GpuBvhPrimitiveDescriptor[6];
            for (uint i = 0; i < 6; i++)
                ov6[i] = new GpuBvhPrimitiveDescriptor { lowerBound = new Vector3(i * 0.1f, 0, 0), upperBound = new Vector3(1f + i * 0.1f, 1, 1), primID = i + 1 };
            _ = GpuBvh.Build(new GpuBvhBuildOptions { quality = GpuBvhBuildQuality.Medium, minLeafSize = 1, maxLeafSize = 8 }, ov6);
            Assert.True(StubHits(oversizeKey) > oversizeBefore);

            // Degenerate coincident/zero-area primitives do not loop or throw and match Unity's BFS order.
            var coincident = new[]
            {
                new GpuBvhPrimitiveDescriptor { lowerBound = Vector3.zero, upperBound = Vector3.zero, primID = 1u },
                new GpuBvhPrimitiveDescriptor { lowerBound = Vector3.zero, upperBound = Vector3.zero, primID = 2u },
                new GpuBvhPrimitiveDescriptor { lowerBound = Vector3.zero, upperBound = Vector3.zero, primID = 3u },
            };
            uint[] wDeg = GpuBvh.Build(opts, coincident);
            Assert.Equal(16 + 2 * 16 + 3 * 4, wDeg.Length);
            Assert.Equal(1u, wDeg[16]);
            Assert.Equal(2147483648u, wDeg[17]);
            Assert.Equal(2147483649u, wDeg[32]);
            Assert.Equal(2147483650u, wDeg[33]);
            Assert.Equal(1u, wDeg[51]);
            Assert.Equal(2u, wDeg[55]);
            Assert.Equal(3u, wDeg[59]);

            // Zero leaf sizes are clamped to 1 rather than crashing.
            uint[] wZero = GpuBvh.Build(default(GpuBvhBuildOptions), two);
            Assert.Equal(wTwoBlas, wZero);
        }

        [Fact]
        public void UnmeasuredFamilyReportsStubNotImplemented()
        {
            using var pin = TestRelease.Pin(TestRelease.Unmeasured);

            string[] props =
            {
                "UnityEditor.Embree.GpuBvhBuildOptions.quality",
                "UnityEditor.Embree.GpuBvhBuildOptions.minLeafSize",
                "UnityEditor.Embree.GpuBvhBuildOptions.maxLeafSize",
                "UnityEditor.Embree.GpuBvhBuildOptions.allowPrimitiveSplits",
                "UnityEditor.Embree.GpuBvhBuildOptions.isTopLevel",
                "UnityEditor.Embree.GpuBvhPrimitiveDescriptor.lowerBound",
                "UnityEditor.Embree.GpuBvhPrimitiveDescriptor.upperBound",
                "UnityEditor.Embree.GpuBvhPrimitiveDescriptor.primID",
            };
            var before = new int[props.Length];
            for (int i = 0; i < props.Length; i++)
                before[i] = StubHits(props[i]);
            int buildBefore = StubHits("UnityEditor.Embree.GpuBvh.Build");

            var o = default(GpuBvhBuildOptions);
            o.quality = GpuBvhBuildQuality.High;
            o.minLeafSize = 2u;
            o.maxLeafSize = 4u;
            o.allowPrimitiveSplits = true;
            o.isTopLevel = true;
            _ = o.quality;
            _ = o.minLeafSize;
            _ = o.maxLeafSize;
            _ = o.allowPrimitiveSplits;
            _ = o.isTopLevel;

            var p = default(GpuBvhPrimitiveDescriptor);
            p.lowerBound = Vector3.zero;
            p.upperBound = Vector3.one;
            p.primID = 7u;
            _ = p.lowerBound;
            _ = p.upperBound;
            _ = p.primID;

            Assert.Empty(GpuBvh.Build(o, new[] { p }));

            for (int i = 0; i < props.Length; i++)
                Assert.True(StubHits(props[i]) >= before[i] + 2, $"Expected getter and setter stub hits for {props[i]}");
            Assert.True(StubHits("UnityEditor.Embree.GpuBvh.Build") >= buildBefore + 1);
        }
    }
}
