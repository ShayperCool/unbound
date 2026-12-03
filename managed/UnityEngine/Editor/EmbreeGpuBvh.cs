using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using Unbound.Runtime;
using UnityEngine;

namespace UnityEditor.Embree
{
    public enum GpuBvhBuildQuality
    {
        Low = 0,
        Medium = 1,
        High = 2,
    }

    [StructLayout(LayoutKind.Sequential)]
    public partial struct GpuBvhBuildOptions
    {
        GpuBvhBuildQuality m_Quality;
        uint m_MinLeafSize;
        uint m_MaxLeafSize;
        bool m_AllowPrimitiveSplits;
        bool m_IsTopLevel;

        public GpuBvhBuildQuality quality
        {
            [Unbound.ImplementedIn(Compat.EmbreeGpuBvhFamily)]
            readonly get
            {
                if (!Compat.EmbreeGpuBvhMeasured) { Stubs.NotImplemented("UnityEditor.Embree.GpuBvhBuildOptions.quality"); return default; }
                return m_Quality;
            }
            [Unbound.ImplementedIn(Compat.EmbreeGpuBvhFamily)]
            set
            {
                if (!Compat.EmbreeGpuBvhMeasured) { Stubs.NotImplemented("UnityEditor.Embree.GpuBvhBuildOptions.quality"); return; }
                m_Quality = value;
            }
        }

        public uint minLeafSize
        {
            [Unbound.ImplementedIn(Compat.EmbreeGpuBvhFamily)]
            readonly get
            {
                if (!Compat.EmbreeGpuBvhMeasured) { Stubs.NotImplemented("UnityEditor.Embree.GpuBvhBuildOptions.minLeafSize"); return default; }
                return m_MinLeafSize;
            }
            [Unbound.ImplementedIn(Compat.EmbreeGpuBvhFamily)]
            set
            {
                if (!Compat.EmbreeGpuBvhMeasured) { Stubs.NotImplemented("UnityEditor.Embree.GpuBvhBuildOptions.minLeafSize"); return; }
                m_MinLeafSize = value;
            }
        }

        public uint maxLeafSize
        {
            [Unbound.ImplementedIn(Compat.EmbreeGpuBvhFamily)]
            readonly get
            {
                if (!Compat.EmbreeGpuBvhMeasured) { Stubs.NotImplemented("UnityEditor.Embree.GpuBvhBuildOptions.maxLeafSize"); return default; }
                return m_MaxLeafSize;
            }
            [Unbound.ImplementedIn(Compat.EmbreeGpuBvhFamily)]
            set
            {
                if (!Compat.EmbreeGpuBvhMeasured) { Stubs.NotImplemented("UnityEditor.Embree.GpuBvhBuildOptions.maxLeafSize"); return; }
                m_MaxLeafSize = value;
            }
        }

        public bool allowPrimitiveSplits
        {
            [Unbound.ImplementedIn(Compat.EmbreeGpuBvhFamily)]
            readonly get
            {
                if (!Compat.EmbreeGpuBvhMeasured) { Stubs.NotImplemented("UnityEditor.Embree.GpuBvhBuildOptions.allowPrimitiveSplits"); return default; }
                return m_AllowPrimitiveSplits;
            }
            [Unbound.ImplementedIn(Compat.EmbreeGpuBvhFamily)]
            set
            {
                if (!Compat.EmbreeGpuBvhMeasured) { Stubs.NotImplemented("UnityEditor.Embree.GpuBvhBuildOptions.allowPrimitiveSplits"); return; }
                m_AllowPrimitiveSplits = value;
            }
        }

        public bool isTopLevel
        {
            [Unbound.ImplementedIn(Compat.EmbreeGpuBvhFamily)]
            readonly get
            {
                if (!Compat.EmbreeGpuBvhMeasured) { Stubs.NotImplemented("UnityEditor.Embree.GpuBvhBuildOptions.isTopLevel"); return default; }
                return m_IsTopLevel;
            }
            [Unbound.ImplementedIn(Compat.EmbreeGpuBvhFamily)]
            set
            {
                if (!Compat.EmbreeGpuBvhMeasured) { Stubs.NotImplemented("UnityEditor.Embree.GpuBvhBuildOptions.isTopLevel"); return; }
                m_IsTopLevel = value;
            }
        }
    }

    [StructLayout(LayoutKind.Sequential)]
    public partial struct GpuBvhPrimitiveDescriptor
    {
        Vector3 m_LowerBound;
        Vector3 m_UpperBound;
        uint m_PrimID;

        public Vector3 lowerBound
        {
            [Unbound.ImplementedIn(Compat.EmbreeGpuBvhFamily)]
            readonly get
            {
                if (!Compat.EmbreeGpuBvhMeasured) { Stubs.NotImplemented("UnityEditor.Embree.GpuBvhPrimitiveDescriptor.lowerBound"); return default; }
                return m_LowerBound;
            }
            [Unbound.ImplementedIn(Compat.EmbreeGpuBvhFamily)]
            set
            {
                if (!Compat.EmbreeGpuBvhMeasured) { Stubs.NotImplemented("UnityEditor.Embree.GpuBvhPrimitiveDescriptor.lowerBound"); return; }
                m_LowerBound = value;
            }
        }

        public Vector3 upperBound
        {
            [Unbound.ImplementedIn(Compat.EmbreeGpuBvhFamily)]
            readonly get
            {
                if (!Compat.EmbreeGpuBvhMeasured) { Stubs.NotImplemented("UnityEditor.Embree.GpuBvhPrimitiveDescriptor.upperBound"); return default; }
                return m_UpperBound;
            }
            [Unbound.ImplementedIn(Compat.EmbreeGpuBvhFamily)]
            set
            {
                if (!Compat.EmbreeGpuBvhMeasured) { Stubs.NotImplemented("UnityEditor.Embree.GpuBvhPrimitiveDescriptor.upperBound"); return; }
                m_UpperBound = value;
            }
        }

        public uint primID
        {
            [Unbound.ImplementedIn(Compat.EmbreeGpuBvhFamily)]
            readonly get
            {
                if (!Compat.EmbreeGpuBvhMeasured) { Stubs.NotImplemented("UnityEditor.Embree.GpuBvhPrimitiveDescriptor.primID"); return default; }
                return m_PrimID;
            }
            [Unbound.ImplementedIn(Compat.EmbreeGpuBvhFamily)]
            set
            {
                if (!Compat.EmbreeGpuBvhMeasured) { Stubs.NotImplemented("UnityEditor.Embree.GpuBvhPrimitiveDescriptor.primID"); return; }
                m_PrimID = value;
            }
        }
    }

    /// <summary>Builds Unity 6000.0's BVH2 GPU word buffer (16-word header, 16-word internal nodes,
    /// and 4-word bottom-level leaf primitive entries) using binned SAH splitting.</summary>
    public static partial class GpuBvh
    {
        const int HeaderWords = 16;
        const int InternalNodeWords = 16;
        const int LeafPrimWords = 4;
        const uint FormatVersion = 1u;
        const uint LeafFlagBit = 1u << 31;
        const int LeafCountShift = 29;
        const uint LeafPayloadMask = (1u << 29) - 1u;
        const uint RootParentSentinel = int.MaxValue;
        const uint MaxSupportedLeafSize = 4u;
        const int SahBinCount = 16;
        const float TraversalCost = 1.0f;

        struct Aabb
        {
            public Vector3 Min;
            public Vector3 Max;

            public static Aabb Empty => new Aabb
            {
                Min = new Vector3(float.PositiveInfinity, float.PositiveInfinity, float.PositiveInfinity),
                Max = new Vector3(float.NegativeInfinity, float.NegativeInfinity, float.NegativeInfinity),
            };

            public void Expand(Vector3 lo, Vector3 hi)
            {
                if (lo.x < Min.x) Min.x = lo.x;
                if (lo.y < Min.y) Min.y = lo.y;
                if (lo.z < Min.z) Min.z = lo.z;
                if (hi.x > Max.x) Max.x = hi.x;
                if (hi.y > Max.y) Max.y = hi.y;
                if (hi.z > Max.z) Max.z = hi.z;
            }

            public void Expand(in Aabb other) => Expand(other.Min, other.Max);

            public float HalfSurfaceArea()
            {
                float dx = Max.x - Min.x;
                float dy = Max.y - Min.y;
                float dz = Max.z - Min.z;
                if (dx < 0f || dy < 0f || dz < 0f || !float.IsFinite(dx) || !float.IsFinite(dy) || !float.IsFinite(dz))
                    return 0f;
                return dx * dy + dy * dz + dz * dx;
            }
        }

        struct BuildNode
        {
            public bool IsLeaf;
            public int Left;
            public int Right;
            public int PrimStart;
            public int PrimCount;
            public Aabb Bounds;
        }

        [Unbound.ImplementedIn(Compat.EmbreeGpuBvhFamily)]
        public static uint[] Build(GpuBvhBuildOptions options, Span<GpuBvhPrimitiveDescriptor> prims)
        {
            if (!Compat.EmbreeGpuBvhMeasured)
            {
                Stubs.NotImplemented("UnityEditor.Embree.GpuBvh.Build");
                return Array.Empty<uint>();
            }
            if (prims.Length == 0)
                throw new ArgumentException("GpuBvh.Build requires at least one primitive.", nameof(prims));

            int maxLeaf = (int)Math.Clamp(options.maxLeafSize == 0u ? 1u : options.maxLeafSize, 1u, MaxSupportedLeafSize);
            int minLeaf = (int)Math.Clamp(options.minLeafSize == 0u ? 1u : options.minLeafSize, 1u, (uint)maxLeaf);

            int n = prims.Length;
            var order = new int[n];
            var scratch = new int[n];
            for (int i = 0; i < n; i++)
                order[i] = i;

            var nodes = new List<BuildNode>(Math.Max(1, 2 * n - 1));
            int rootIdx = BuildRecursive(prims, order, scratch, 0, n, minLeaf, maxLeaf, nodes);

            if (nodes[rootIdx].IsLeaf)
            {
                // Single-leaf root: emit only the 16-word header with prims[0]'s bounds, matching Unity 6000.0.
                var single = new uint[HeaderWords];
                single[0] = 0u;
                single[1] = 0u;
                single[2] = EncodeLeafRef(nodes[rootIdx].PrimCount, 0u);
                single[3] = FormatVersion;
                WriteAabb(single, 4, prims[order[0]].lowerBound, prims[order[0]].upperBound);
                return single;
            }

            // Assign internal node indices level-wise (children allocated consecutively before recursing)
            // and leaf primitive offsets in left-to-right DFS order.
            int internalCount = 0;
            for (int i = 0; i < nodes.Count; i++)
                if (!nodes[i].IsLeaf)
                    internalCount++;

            var internalIndexOf = new int[nodes.Count];
            Array.Fill(internalIndexOf, -1);
            var parentOfInternal = new uint[internalCount];
            int nextInternal = 0;
            internalIndexOf[rootIdx] = nextInternal++;
            parentOfInternal[0] = RootParentSentinel;

            var queue = new Queue<int>(internalCount);
            queue.Enqueue(rootIdx);
            while (queue.Count > 0)
            {
                int cur = queue.Dequeue();
                uint curOut = (uint)internalIndexOf[cur];
                var node = nodes[cur];
                if (!nodes[node.Left].IsLeaf)
                {
                    int li = nextInternal++;
                    internalIndexOf[node.Left] = li;
                    parentOfInternal[li] = curOut;
                    queue.Enqueue(node.Left);
                }
                if (!nodes[node.Right].IsLeaf)
                {
                    int ri = nextInternal++;
                    internalIndexOf[node.Right] = ri;
                    parentOfInternal[ri] = curOut;
                    queue.Enqueue(node.Right);
                }
            }

            bool isTopLevel = options.isTopLevel;
            int totalWords = HeaderWords + internalCount * InternalNodeWords + (isTopLevel ? 0 : n * LeafPrimWords);
            var words = new uint[totalWords];

            words[0] = (uint)internalCount;
            words[1] = (uint)n;
            words[2] = 0u;
            words[3] = FormatVersion;
            WriteAabb(words, 4, nodes[rootIdx].Bounds.Min, nodes[rootIdx].Bounds.Max);

            int leafBaseWord = HeaderWords + internalCount * InternalNodeWords;
            int nextLeafPrim = 0;
            EmitSubtree(rootIdx, prims, order, nodes, internalIndexOf, parentOfInternal, isTopLevel, words, leafBaseWord, ref nextLeafPrim);
            return words;
        }

        static uint EncodeLeafRef(int primCount, uint payload)
        {
            uint countBits = (uint)Math.Clamp(primCount - 1, 0, 3);
            return LeafFlagBit | (countBits << LeafCountShift) | (payload & LeafPayloadMask);
        }

        static uint EmitSubtree(
            int nodeIdx,
            Span<GpuBvhPrimitiveDescriptor> prims,
            int[] order,
            List<BuildNode> nodes,
            int[] internalIndexOf,
            uint[] parentOfInternal,
            bool isTopLevel,
            uint[] words,
            int leafBaseWord,
            ref int nextLeafPrim)
        {
            var node = nodes[nodeIdx];
            if (node.IsLeaf)
            {
                if (isTopLevel)
                    return EncodeLeafRef(node.PrimCount, prims[order[node.PrimStart]].primID);

                uint startOffset = (uint)nextLeafPrim;
                for (int i = 0; i < node.PrimCount; i++)
                {
                    int w = leafBaseWord + nextLeafPrim * LeafPrimWords;
                    words[w + 3] = prims[order[node.PrimStart + i]].primID;
                    nextLeafPrim++;
                }
                return EncodeLeafRef(node.PrimCount, startOffset);
            }

            uint leftRef = EmitSubtree(node.Left, prims, order, nodes, internalIndexOf, parentOfInternal, isTopLevel, words, leafBaseWord, ref nextLeafPrim);
            uint rightRef = EmitSubtree(node.Right, prims, order, nodes, internalIndexOf, parentOfInternal, isTopLevel, words, leafBaseWord, ref nextLeafPrim);

            int outIdx = internalIndexOf[nodeIdx];
            int baseWord = HeaderWords + outIdx * InternalNodeWords;
            words[baseWord + 0] = leftRef;
            words[baseWord + 1] = rightRef;
            words[baseWord + 2] = parentOfInternal[outIdx];
            words[baseWord + 3] = 0u;
            WriteAabb(words, baseWord + 4, nodes[node.Left].Bounds.Min, nodes[node.Left].Bounds.Max);
            WriteAabb(words, baseWord + 10, nodes[node.Right].Bounds.Min, nodes[node.Right].Bounds.Max);
            return (uint)outIdx;
        }

        static int BuildRecursive(
            Span<GpuBvhPrimitiveDescriptor> prims,
            int[] order,
            int[] scratch,
            int start,
            int count,
            int minLeaf,
            int maxLeaf,
            List<BuildNode> nodes)
        {
            var bounds = Aabb.Empty;
            var centroidMin = new Vector3(float.PositiveInfinity, float.PositiveInfinity, float.PositiveInfinity);
            var centroidMax = new Vector3(float.NegativeInfinity, float.NegativeInfinity, float.NegativeInfinity);
            for (int i = start; i < start + count; i++)
            {
                ref readonly var p = ref prims[order[i]];
                bounds.Expand(p.lowerBound, p.upperBound);
                var c = (p.lowerBound + p.upperBound) * 0.5f;
                if (c.x < centroidMin.x) centroidMin.x = c.x;
                if (c.y < centroidMin.y) centroidMin.y = c.y;
                if (c.z < centroidMin.z) centroidMin.z = c.z;
                if (c.x > centroidMax.x) centroidMax.x = c.x;
                if (c.y > centroidMax.y) centroidMax.y = c.y;
                if (c.z > centroidMax.z) centroidMax.z = c.z;
            }

            if (count <= minLeaf)
                return AddLeaf(nodes, start, count, bounds);

            int split = FindSahSplit(prims, order, scratch, start, count, bounds, centroidMin, centroidMax, out float bestCost);
            if (count <= maxLeaf && bestCost >= count)
                return AddLeaf(nodes, start, count, bounds);

            if (split <= start || split >= start + count)
                split = start + count / 2;

            int leftCount = split - start;
            int rightCount = count - leftCount;
            int leftIdx = BuildRecursive(prims, order, scratch, start, leftCount, minLeaf, maxLeaf, nodes);
            int rightIdx = BuildRecursive(prims, order, scratch, split, rightCount, minLeaf, maxLeaf, nodes);

            int idx = nodes.Count;
            nodes.Add(new BuildNode
            {
                IsLeaf = false,
                Left = leftIdx,
                Right = rightIdx,
                Bounds = bounds,
            });
            return idx;
        }

        static int AddLeaf(List<BuildNode> nodes, int start, int count, in Aabb bounds)
        {
            int idx = nodes.Count;
            nodes.Add(new BuildNode
            {
                IsLeaf = true,
                PrimStart = start,
                PrimCount = count,
                Bounds = bounds,
            });
            return idx;
        }

        static int FindSahSplit(
            Span<GpuBvhPrimitiveDescriptor> prims,
            int[] order,
            int[] scratch,
            int start,
            int count,
            in Aabb parentBounds,
            Vector3 centroidMin,
            Vector3 centroidMax,
            out float bestCost)
        {
            bestCost = float.PositiveInfinity;
            float parentArea = parentBounds.HalfSurfaceArea();
            if (parentArea <= 0f)
                return start + count / 2;

            int bestAxis = -1;
            int bestBin = -1;
            float bestExtent = 0f;
            float bestMin = 0f;

            Span<Aabb> binBounds = stackalloc Aabb[SahBinCount];
            Span<int> binCounts = stackalloc int[SahBinCount];
            Span<Aabb> leftBounds = stackalloc Aabb[SahBinCount - 1];
            Span<int> leftCounts = stackalloc int[SahBinCount - 1];

            for (int axis = 0; axis < 3; axis++)
            {
                float cMin = GetAxis(centroidMin, axis);
                float cMax = GetAxis(centroidMax, axis);
                float extent = cMax - cMin;
                if (!(extent > 0f) || !float.IsFinite(extent))
                    continue;

                for (int b = 0; b < SahBinCount; b++)
                {
                    binBounds[b] = Aabb.Empty;
                    binCounts[b] = 0;
                }

                float scale = SahBinCount / extent;
                for (int i = start; i < start + count; i++)
                {
                    ref readonly var p = ref prims[order[i]];
                    float c = 0.5f * (GetAxis(p.lowerBound, axis) + GetAxis(p.upperBound, axis));
                    int b = (int)((c - cMin) * scale);
                    if (b < 0) b = 0;
                    else if (b >= SahBinCount) b = SahBinCount - 1;
                    binCounts[b]++;
                    binBounds[b].Expand(p.lowerBound, p.upperBound);
                }

                var acc = Aabb.Empty;
                int accCount = 0;
                for (int b = 0; b < SahBinCount - 1; b++)
                {
                    if (binCounts[b] > 0)
                    {
                        acc.Expand(binBounds[b]);
                        accCount += binCounts[b];
                    }
                    leftBounds[b] = acc;
                    leftCounts[b] = accCount;
                }

                acc = Aabb.Empty;
                accCount = 0;
                for (int b = SahBinCount - 1; b >= 1; b--)
                {
                    if (binCounts[b] > 0)
                    {
                        acc.Expand(binBounds[b]);
                        accCount += binCounts[b];
                    }
                    int lc = leftCounts[b - 1];
                    if (lc == 0 || accCount == 0)
                        continue;
                    float cost = TraversalCost + (leftBounds[b - 1].HalfSurfaceArea() * lc + acc.HalfSurfaceArea() * accCount) / parentArea;
                    if (cost < bestCost)
                    {
                        bestCost = cost;
                        bestAxis = axis;
                        bestBin = b;
                        bestExtent = extent;
                        bestMin = cMin;
                    }
                }
            }

            if (bestAxis < 0)
                return start + count / 2;

            // Stable partition of order[start .. start+count) using the shared scratch buffer.
            float splitScale = SahBinCount / bestExtent;
            int leftEnd = start;
            int rightCount = 0;
            for (int i = start; i < start + count; i++)
            {
                int idx = order[i];
                ref readonly var p = ref prims[idx];
                float c = 0.5f * (GetAxis(p.lowerBound, bestAxis) + GetAxis(p.upperBound, bestAxis));
                int b = (int)((c - bestMin) * splitScale);
                if (b < 0) b = 0;
                else if (b >= SahBinCount) b = SahBinCount - 1;
                if (b < bestBin) order[leftEnd++] = idx;
                else scratch[rightCount++] = idx;
            }
            for (int i = 0; i < rightCount; i++)
                order[leftEnd + i] = scratch[i];
            return leftEnd;
        }

        static float GetAxis(Vector3 v, int axis) => axis == 0 ? v.x : axis == 1 ? v.y : v.z;

        static void WriteAabb(uint[] words, int offset, Vector3 lo, Vector3 hi)
        {
            words[offset + 0] = BitConverter.SingleToUInt32Bits(lo.x);
            words[offset + 1] = BitConverter.SingleToUInt32Bits(lo.y);
            words[offset + 2] = BitConverter.SingleToUInt32Bits(lo.z);
            words[offset + 3] = BitConverter.SingleToUInt32Bits(hi.x);
            words[offset + 4] = BitConverter.SingleToUInt32Bits(hi.y);
            words[offset + 5] = BitConverter.SingleToUInt32Bits(hi.z);
        }
    }
}
