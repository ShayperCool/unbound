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
            Assert.Equal(2147483658u, wTwoTlas[16]);
            Assert.Equal(2147483668u, wTwoTlas[17]);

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

            string[] members =
            {
                "UnityEditor.Embree.GpuBvhBuildOptions.quality",
                "UnityEditor.Embree.GpuBvhBuildOptions.minLeafSize",
                "UnityEditor.Embree.GpuBvhBuildOptions.maxLeafSize",
                "UnityEditor.Embree.GpuBvhBuildOptions.allowPrimitiveSplits",
                "UnityEditor.Embree.GpuBvhBuildOptions.isTopLevel",
                "UnityEditor.Embree.GpuBvhPrimitiveDescriptor.lowerBound",
                "UnityEditor.Embree.GpuBvhPrimitiveDescriptor.upperBound",
                "UnityEditor.Embree.GpuBvhPrimitiveDescriptor.primID",
                "UnityEditor.Embree.GpuBvh.Build",
            };
            var before = new int[members.Length];
            for (int i = 0; i < members.Length; i++)
                before[i] = StubHits(members[i]);

            var o = default(GpuBvhBuildOptions);
            _ = o.quality;
            _ = o.minLeafSize;
            _ = o.maxLeafSize;
            _ = o.allowPrimitiveSplits;
            _ = o.isTopLevel;
            var p = default(GpuBvhPrimitiveDescriptor);
            _ = p.lowerBound;
            _ = p.upperBound;
            _ = p.primID;
            Assert.Empty(GpuBvh.Build(o, new[] { p }));

            for (int i = 0; i < members.Length; i++)
                Assert.True(StubHits(members[i]) > before[i], $"Expected stub hit for {members[i]}");
        }
    }
}
