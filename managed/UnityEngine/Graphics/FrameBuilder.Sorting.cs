using System;
using System.Buffers;
using System.Collections.Generic;
using UnityEngine;
using UnityEngine.Rendering;
using UnityEngine.Experimental.Rendering;
using System.Runtime.InteropServices;
using System.Text;

namespace Unbound.Runtime
{
    internal static partial class FrameBuilder
    {
        /// <summary>A renderer list's order, as places in <paramref name="items"/>: delegates sorting
        /// to <c>unbound-world::draw_table</c>'s unified Rust sorter.</summary>
        internal static void SortRendererList(List<DrawItem> items, Span<int> order, SortingCriteria criteria)
        {
            if (criteria == SortingCriteria.None || order.Length <= 1) return;
            SortRendererListNative(items, order, criteria, null, isShadows: false, explicitPass: -1, overrideMaterial: null);
        }

        /// <summary>Coarse power-of-two distance bucket for <see cref="SortingCriteria.QuantizedFrontToBack"/>
        /// when paired with <see cref="SortingCriteria.OptimizeStateChanges"/>: keeps near objects ahead of
        /// far objects for early-Z while allowing identical material/mesh draws within the same depth band
        /// to batch consecutively.</summary>
        static int QuantizeOpaqueDistance(float d) =>
            float.IsNaN(d) ? int.MinValue : d <= 0f ? 0 : (BitConverter.SingleToInt32Bits(d) >> 25);

        static int ResolveSrpPassIndex(Material mat, int explicitPass, bool isShadows, CameraContext.RendererListScratch scratch)
        {
            if (mat == null) return -1;
            if (explicitPass >= 0) return explicitPass;
            var info = mat.shader?.PassInfo;
            if (info == null || !info.Found) return -1;
            if (isShadows) return info.ShadowCasterPass;
            if (scratch != null)
            {
                var m = MatchListPasses(info, scratch);
                return m.HasAny ? m.FirstPass : -1;
            }
            return -1;
        }

        /// <summary>Thin zero-allocation bridge packing <see cref="DrawItem"/> sort keys into scratch
        /// arrays and invoking the unified Rust sorter in <c>unbound-world::draw_table</c>.</summary>
        static void SortRendererListNative(List<DrawItem> items, Span<int> order, SortingCriteria criteria,
            CameraContext.RendererListScratch scratch, bool isShadows = false, int explicitPass = -1,
            Material overrideMaterial = null)
        {
            if (criteria == SortingCriteria.None || order.Length <= 1) return;
            if (!RenderWorldNative.HasNativeSort)
            {
                SortRendererListManagedFallback(items, order, criteria);
                return;
            }
            int n = order.Length;
            ref var kbuf = ref (scratch != null ? ref scratch.NativeSortKeys : ref s_FallbackNativeSortKeys);
            if (kbuf.Length < n) kbuf = new NativeSortKey[Math.Max(n, kbuf.Length * 2)];
            ref var lbuf = ref (scratch != null ? ref scratch.NativeSortLevels : ref s_FallbackNativeSortLevels);

            bool layer = (criteria & SortingCriteria.SortingLayer) != 0;
            bool queue = (criteria & SortingCriteria.RenderQueue) != 0;
            bool backToFront = (criteria & SortingCriteria.BackToFront) != 0;
            bool optimizeState = !backToFront && (criteria & SortingCriteria.OptimizeStateChanges) != 0;
            bool frontToBack = !backToFront && (criteria & SortingCriteria.QuantizedFrontToBack) != 0;
            bool priority = (criteria & SortingCriteria.RendererPriority) != 0;
            bool renderingMeasured = Compat.RenderingMeasured;

            var span = CollectionsMarshal.AsSpan(items);
            int levelCount = 0;
            Material lastMat = null;
            int lastShaderId = 0;
            ulong lastVariantKey = 0UL;

            for (int i = 0; i < n; i++)
            {
                int idx = order[i];
                ref readonly var it = ref span[idx];
                uint groupStart = 0u, groupLen = 0u;
                var groups = it.Groups;
                if (groups != null && groups.Length > 0)
                {
                    int gl = groups.Length;
                    if (levelCount + gl > lbuf.Length)
                        Array.Resize(ref lbuf, Math.Max(levelCount + gl, lbuf.Length * 2));
                    groupStart = (uint)levelCount;
                    groupLen = (uint)gl;
                    for (int g = 0; g < gl; g++)
                    {
                        ref readonly var lv = ref groups[g];
                        lbuf[levelCount++] = new NativeSortLevel
                        {
                            Id = lv.Id,
                            SortingLayer = lv.SortingLayer,
                            SortingOrder = lv.SortingOrder,
                            Distance = lv.Distance,
                        };
                    }
                }

                uint shaderIdKey = 0u;
                ulong variantKey = 0UL;
                ulong stateMat = 0UL;
                ulong highKey = layer
                    ? (((ulong)((uint)it.SortingLayer ^ 0x80000000u) << 32) | ((uint)it.SortingOrder ^ 0x80000000u))
                    : 0UL;
                ulong queueDist = queue ? ((ulong)((uint)it.Queue ^ 0x80000000u) << 32) : 0UL;
                ulong meshHandle = 0UL;
                uint submeshOrStart = 0u;
                if (optimizeState)
                {
                    if (frontToBack && !isShadows)
                        queueDist |= (uint)QuantizeOpaqueDistance(it.Distance) ^ 0x80000000u;
                    var effMat = overrideMaterial ?? it.Material;
                    int shaderId = 0;
                    if (ReferenceEquals(effMat, lastMat))
                    {
                        shaderId = lastShaderId;
                        variantKey = lastVariantKey;
                    }
                    else
                    {
                        lastMat = effMat;
                        if (effMat != null)
                        {
                            variantKey = scratch != null
                                ? effMat.SrpVariantKeyForPass(ResolveSrpPassIndex(effMat, explicitPass, isShadows, scratch), out shaderId)
                                : effMat.SrpVariantKey(out shaderId);
                        }
                        else
                        {
                            variantKey = 0UL;
                        }
                        lastShaderId = shaderId;
                        lastVariantKey = variantKey;
                    }
                    shaderIdKey = (uint)shaderId ^ 0x80000000u;
                    int rawLm = (!isShadows && it.Renderer != null) ? it.Renderer.lightmapIndex : -1;
                    int lm = (rawLm >= 0 && rawLm < 0xFFFE) ? rawLm : -1;
                    uint modeBit = it.Dots.HasValue ? 2u : 0u;
                    bool mirrored = (scratch != null && (it.Dots.HasValue || (it.StaticBatchIndexCount > 0 && it.Renderer is MeshRenderer sbMr && sbMr.m_StaticBatchRoot == null)))
                        ? false : IsMirrored(in it.Model);
                    uint stateBits = (mirrored ? 1u : 0u) | modeBit | ((uint)(ushort)(lm + 1) << 2);
                    int matId = it.Material != null ? it.Material.m_InstanceID : 0;
                    stateMat = ((ulong)stateBits << 32) | ((uint)matId ^ 0x80000000u);
                    meshHandle = it.Mesh;
                    submeshOrStart = it.StaticBatchIndexCount > 0 ? it.StaticBatchIndexStart : (uint)it.Submesh;
                }

                kbuf[i] = new NativeSortKey
                {
                    HighKey = highKey,
                    QueueDist = queueDist,
                    VariantKey = variantKey,
                    StateMat = stateMat,
                    Mesh = meshHandle,
                    Sequence = it.Sequence,
                    ShaderId = shaderIdKey,
                    SubmeshOrIndexStart = submeshOrStart,
                    Index = idx,
                    SortingLayer = it.SortingLayer,
                    SortingOrder = it.SortingOrder,
                    Queue = it.Queue,
                    RendererPriority = priority
                        ? (it.Renderer != null ? it.Renderer.rendererPriority : (renderingMeasured ? it.RendererPriority : 0))
                        : 0,
                    Distance = it.Distance,
                    GroupLevelStart = groupStart,
                    GroupLevelCount = (ushort)groupLen,
                    MaterialInstanceId = TransparentTieBreakId(in it),
                };
            }

            RenderWorldNative.DrawTableSortKeys(kbuf.AsSpan(0, n), lbuf.AsSpan(0, levelCount), (uint)criteria);
            for (int i = 0; i < n; i++) order[i] = kbuf[i].Index;
        }

        readonly struct ListOrderComparer : IComparer<int>
        {
            readonly List<DrawItem> m_Items;
            readonly SortingCriteria m_Criteria;
            internal ListOrderComparer(List<DrawItem> items, SortingCriteria criteria)
            {
                m_Items = items;
                m_Criteria = criteria;
            }
            public int Compare(int a, int b) => CompareForList(m_Items[a], m_Items[b], m_Criteria);
        }

        static void SortRendererListManagedFallback(List<DrawItem> items, Span<int> order, SortingCriteria criteria)
        {
            order.Sort(new ListOrderComparer(items, criteria));
        }

        /// <summary>A renderer list's comparison of two draws for its sorting criteria.</summary>
        internal static int CompareForList(in DrawItem a, in DrawItem b, SortingCriteria criteria)
        {
            bool layer = (criteria & SortingCriteria.SortingLayer) != 0;
            bool queue = (criteria & SortingCriteria.RenderQueue) != 0;
            bool backToFront = (criteria & SortingCriteria.BackToFront) != 0;
            // Renderer priority (lower first) only where the list asks for it: the built-in
            // pipeline ignores it (measured: tests/projects/builtinrp sort_priority_*).
            bool priority = (criteria & SortingCriteria.RendererPriority) != 0;
            if (backToFront && layer && queue && !priority) return CompareTransparent(a, b);
            int c;
            if (layer)
            {
                c = a.SortingLayer.CompareTo(b.SortingLayer);
                if (c != 0) return c;
                c = a.SortingOrder.CompareTo(b.SortingOrder);
                if (c != 0) return c;
            }
            if (priority)
            {
                int pa = a.Renderer != null ? a.Renderer.rendererPriority : (Compat.RenderingMeasured ? a.RendererPriority : 0);
                int pb = b.Renderer != null ? b.Renderer.rendererPriority : (Compat.RenderingMeasured ? b.RendererPriority : 0);
                c = pa.CompareTo(pb);
                if (c != 0) return c;
            }
            if (queue)
            {
                c = a.Queue.CompareTo(b.Queue);
                if (c != 0) return c;
            }
            if (backToFront)
            {
                c = b.Distance.CompareTo(a.Distance);
                if (c != 0) return c;
            }
            else if ((criteria & SortingCriteria.OptimizeStateChanges) != 0)
            {
                if ((criteria & SortingCriteria.QuantizedFrontToBack) != 0)
                {
                    c = QuantizeOpaqueDistance(a.Distance).CompareTo(QuantizeOpaqueDistance(b.Distance));
                    if (c != 0) return c;
                }
                int shA = 0, shB = 0;
                ulong vkA = a.Material != null ? a.Material.SrpVariantKey(out shA) : 0UL;
                ulong vkB = b.Material != null ? b.Material.SrpVariantKey(out shB) : 0UL;
                c = shA.CompareTo(shB);
                if (c != 0) return c;
                c = vkA.CompareTo(vkB);
                if (c != 0) return c;
                int rawLmA = a.Renderer != null ? a.Renderer.lightmapIndex : -1;
                int rawLmB = b.Renderer != null ? b.Renderer.lightmapIndex : -1;
                int lmA = (rawLmA >= 0 && rawLmA < 0xFFFE) ? rawLmA : -1;
                int lmB = (rawLmB >= 0 && rawLmB < 0xFFFE) ? rawLmB : -1;
                uint sbA = (IsMirrored(in a.Model) ? 1u : 0u) | (a.Dots.HasValue ? 2u : 0u) | ((uint)(ushort)(lmA + 1) << 2);
                uint sbB = (IsMirrored(in b.Model) ? 1u : 0u) | (b.Dots.HasValue ? 2u : 0u) | ((uint)(ushort)(lmB + 1) << 2);
                c = sbA.CompareTo(sbB);
                if (c != 0) return c;
                int matA = a.Material != null ? a.Material.GetInstanceID() : 0;
                int matB = b.Material != null ? b.Material.GetInstanceID() : 0;
                c = matA.CompareTo(matB);
                if (c != 0) return c;
                c = a.Mesh.CompareTo(b.Mesh);
                if (c != 0) return c;
                uint subA = a.StaticBatchIndexCount > 0 ? a.StaticBatchIndexStart : (uint)a.Submesh;
                uint subB = b.StaticBatchIndexCount > 0 ? b.StaticBatchIndexStart : (uint)b.Submesh;
                c = subA.CompareTo(subB);
                if (c != 0) return c;
            }
            else if ((criteria & SortingCriteria.QuantizedFrontToBack) != 0)
            {
                c = a.Distance.CompareTo(b.Distance);
                if (c != 0) return c;
            }
            return a.Sequence.CompareTo(b.Sequence);
        }

        /// <summary>Built-in RP sorting criteria for <paramref name="opaqueSortMode"/>:
        /// <see cref="OpaqueSortMode.FrontToBack"/> sorts opaque draws by quantized distance then
        /// shader/material state; <see cref="OpaqueSortMode.NoDistanceSort"/> skips distance
        /// sorting; <see cref="OpaqueSortMode.Default"/> skips distance sorting on mobile GPUs and
        /// uses quantized front-to-back on desktop (Unity Manual: <c>Camera.opaqueSortMode</c>).
        /// </summary>
        internal static uint BuiltinCameraSortCriteria(OpaqueSortMode opaqueSortMode)
        {
            bool noDist = opaqueSortMode switch
            {
                OpaqueSortMode.FrontToBack => false,
                OpaqueSortMode.NoDistanceSort => true,
                _ => Application.isMobilePlatform,
            };
            return noDist
                ? (RenderWorldNative.SortModeBuiltinCamera | RenderWorldNative.SortModeBuiltinNoDistanceSort)
                : RenderWorldNative.SortModeBuiltinCamera;
        }

        static bool HasGrabPassForSort(Material mat)
        {
            if (mat == null || mat.m_Destroyed) return false;
            var shader = mat.shader;
            return shader != null && ShaderPassInfo.Of(shader) is { HasGrabPass: true };
        }

        static readonly Comparison<DrawItem> s_CompareBuiltinWithDist = static (a, b) => CompareBuiltinDraw(in a, in b, noDist: false);
        static readonly Comparison<DrawItem> s_CompareBuiltinNoDist = static (a, b) => CompareBuiltinDraw(in a, in b, noDist: true);

        internal static int CompareBuiltinDraw(in DrawItem a, in DrawItem b, bool noDist)
        {
            bool aTransparent = a.Queue > 2500, bTransparent = b.Queue > 2500;
            if (aTransparent != bTransparent) return aTransparent ? 1 : -1;
            int c;
            if (!aTransparent)
            {
                int depthA = a.Groups?.Length ?? 0, depthB = b.Groups?.Length ?? 0;
                for (int level = 0; ; level++)
                {
                    bool groupA = level < depthA, groupB = level < depthB;
                    if (groupA && groupB)
                    {
                        if (a.Groups[level].Id == b.Groups[level].Id) continue;
                        c = a.Groups[level].SortingLayer.CompareTo(b.Groups[level].SortingLayer);
                        if (c != 0) return c;
                        c = a.Groups[level].SortingOrder.CompareTo(b.Groups[level].SortingOrder);
                        if (c != 0) return c;
                        if (!noDist)
                        {
                            c = a.Groups[level].Distance.CompareTo(b.Groups[level].Distance);
                            if (c != 0) return c;
                        }
                        return a.Groups[level].Id.CompareTo(b.Groups[level].Id);
                    }
                    int layerA = groupA ? a.Groups[level].SortingLayer : a.SortingLayer;
                    int layerB = groupB ? b.Groups[level].SortingLayer : b.SortingLayer;
                    c = layerA.CompareTo(layerB);
                    if (c != 0) return c;
                    int orderA = groupA ? a.Groups[level].SortingOrder : a.SortingOrder;
                    int orderB = groupB ? b.Groups[level].SortingOrder : b.SortingOrder;
                    c = orderA.CompareTo(orderB);
                    if (c != 0) return c;
                    if (groupA || groupB)
                    {
                        if (!noDist)
                        {
                            float distA = groupA ? a.Groups[level].Distance : a.Distance;
                            float distB = groupB ? b.Groups[level].Distance : b.Distance;
                            c = distA.CompareTo(distB);
                            if (c != 0) return c;
                        }
                        // Keep each SortingGroup contiguous and preserve strict weak ordering
                        // across equal-(layer, order[, dist]) ungrouped draws and distinct groups.
                        return groupA.CompareTo(groupB);
                    }
                    break;
                }
                c = a.Queue.CompareTo(b.Queue);
                if (c != 0) return c;
                bool aGrab = HasGrabPassForSort(a.Material);
                bool bGrab = HasGrabPassForSort(b.Material);
                if (aGrab != bGrab) return aGrab ? 1 : -1;
                if (!noDist)
                {
                    c = QuantizeOpaqueDistance(a.Distance).CompareTo(QuantizeOpaqueDistance(b.Distance));
                    if (c != 0) return c;
                }
                int aShader = a.Material?.shader != null ? a.Material.shader.GetInstanceID() : 0;
                int bShader = b.Material?.shader != null ? b.Material.shader.GetInstanceID() : 0;
                c = aShader.CompareTo(bShader);
                if (c != 0) return c;
                int aMat = a.Material != null ? a.Material.GetInstanceID() : 0;
                int bMat = b.Material != null ? b.Material.GetInstanceID() : 0;
                c = aMat.CompareTo(bMat);
                if (c != 0) return c;
                if (!noDist)
                {
                    c = a.Distance.CompareTo(b.Distance);
                    if (c != 0) return c;
                }
                c = a.Mesh.CompareTo(b.Mesh);
                if (c != 0) return c;
                uint aSub = a.StaticBatchIndexCount > 0 ? a.StaticBatchIndexStart : (uint)a.Submesh;
                uint bSub = b.StaticBatchIndexCount > 0 ? b.StaticBatchIndexStart : (uint)b.Submesh;
                c = aSub.CompareTo(bSub);
                if (c != 0) return c;
                return a.Sequence.CompareTo(b.Sequence);
            }
            return CompareTransparent(a, b);
        }

        /// <summary>Unity's order within a camera: opaque before transparent; opaque by sorting
        /// group/layer/order, queue, non-grab before GrabPass within the same queue, optional
        /// quantized front-to-back distance (per <see cref="Camera.opaqueSortMode"/>),
        /// shader/material state, optional exact front-to-back distance, mesh/submesh, then
        /// sequence; transparent by sorting layer, order in layer, queue, then back to front.
        /// Delegates to <c>unbound-world::draw_table</c>'s unified Rust sorter.</summary>
        internal static void SortForCamera(List<DrawItem> items, OpaqueSortMode opaqueSortMode = OpaqueSortMode.Default)
        {
            int n = items.Count;
            if (n <= 1) return;
            uint criteria = BuiltinCameraSortCriteria(opaqueSortMode);
            bool noDist = (criteria & RenderWorldNative.SortModeBuiltinNoDistanceSort) != 0;
            if (!RenderWorldNative.HasNativeSort)
            {
                items.Sort(noDist ? s_CompareBuiltinNoDist : s_CompareBuiltinWithDist);
                return;
            }
            if (s_FallbackNativeSortKeys.Length < n)
                s_FallbackNativeSortKeys = new NativeSortKey[Math.Max(n, s_FallbackNativeSortKeys.Length * 2)];
            if (s_SortForCameraScratch.Length < n)
                s_SortForCameraScratch = new DrawItem[Math.Max(n, s_SortForCameraScratch.Length * 2)];

            var span = CollectionsMarshal.AsSpan(items);
            int levelCount = 0;
            for (int i = 0; i < n; i++)
            {
                ref readonly var it = ref span[i];
                uint groupStart = 0u, groupLen = 0u;
                var groups = it.Groups;
                if (groups != null && groups.Length > 0)
                {
                    int gl = groups.Length;
                    if (levelCount + gl > s_FallbackNativeSortLevels.Length)
                        Array.Resize(ref s_FallbackNativeSortLevels, Math.Max(levelCount + gl, s_FallbackNativeSortLevels.Length * 2));
                    groupStart = (uint)levelCount;
                    groupLen = (uint)gl;
                    for (int g = 0; g < gl; g++)
                    {
                        ref readonly var lv = ref groups[g];
                        s_FallbackNativeSortLevels[levelCount++] = new NativeSortLevel
                        {
                            Id = lv.Id,
                            SortingLayer = lv.SortingLayer,
                            SortingOrder = lv.SortingOrder,
                            Distance = lv.Distance,
                        };
                    }
                }
                int shaderId = it.Material?.shader != null ? it.Material.shader.GetInstanceID() : 0;
                int matId = it.Material != null ? it.Material.GetInstanceID() : 0;
                ushort sortFlags = HasGrabPassForSort(it.Material) ? RenderWorldNative.SortKeyFlagGrabPass : (ushort)0;
                s_FallbackNativeSortKeys[i] = new NativeSortKey
                {
                    StateMat = (uint)matId ^ 0x80000000u,
                    Mesh = it.Mesh,
                    Sequence = it.Sequence,
                    ShaderId = (uint)shaderId ^ 0x80000000u,
                    SubmeshOrIndexStart = it.StaticBatchIndexCount > 0 ? it.StaticBatchIndexStart : (uint)it.Submesh,
                    Index = i,
                    SortingLayer = it.SortingLayer,
                    SortingOrder = it.SortingOrder,
                    Queue = it.Queue,
                    Distance = it.Distance,
                    GroupLevelStart = groupStart,
                    GroupLevelCount = (ushort)groupLen,
                    SortFlags = sortFlags,
                    MaterialInstanceId = TransparentTieBreakId(in it),
                };
            }

            RenderWorldNative.DrawTableSortKeys(
                s_FallbackNativeSortKeys.AsSpan(0, n),
                s_FallbackNativeSortLevels.AsSpan(0, levelCount),
                criteria);
            span.CopyTo(s_SortForCameraScratch.AsSpan(0, n));
            for (int i = 0; i < n; i++)
                span[i] = s_SortForCameraScratch[s_FallbackNativeSortKeys[i].Index];
            Array.Clear(s_SortForCameraScratch, 0, n);
        }

        /// <summary>Tie-break key for equal-distance ungrouped transparent draws. Regular renderers
        /// tie-break by signed material instance ID ascending (matching Unity 6000.0.71f1), while
        /// Canvas UI draws return 0 so elements inside a ScreenSpaceCamera or WorldSpace Canvas
        /// never reorder across distinct materials and always follow UI hierarchy sequence.</summary>
        [System.Runtime.CompilerServices.MethodImpl(System.Runtime.CompilerServices.MethodImplOptions.AggressiveInlining)]
        internal static int TransparentTieBreakId(in DrawItem it)
            => (!it.CanvasDraw && it.Material != null) ? it.Material.SortMaterialInstanceId : 0;

        /// <summary>Transparent order: sorting layer, order in layer, queue, then back to front. A
        /// sorting group takes part as one unit with its own layer, order and distance; draws in
        /// the same group compare one level down. At equal distance, ungrouped draws order before
        /// grouped draws (preserving strict weak ordering and SortingGroup atomicity), then
        /// ties order by signed material instance ID ascending (0 for Canvas draws so UI elements
        /// stay strictly in hierarchy order across materials) and draw sequence ascending
        /// (matching Unity 6000.0.71f1).</summary>
        static int CompareTransparent(in DrawItem a, in DrawItem b)
        {
            int depthA = a.Groups?.Length ?? 0, depthB = b.Groups?.Length ?? 0;
            for (int level = 0; ; level++)
            {
                bool groupA = level < depthA, groupB = level < depthB;
                if (groupA && groupB && a.Groups[level].Id == b.Groups[level].Id) continue;
                int layerA = groupA ? a.Groups[level].SortingLayer : a.SortingLayer;
                int layerB = groupB ? b.Groups[level].SortingLayer : b.SortingLayer;
                int c = layerA.CompareTo(layerB);
                if (c != 0) return c;
                int orderA = groupA ? a.Groups[level].SortingOrder : a.SortingOrder;
                int orderB = groupB ? b.Groups[level].SortingOrder : b.SortingOrder;
                c = orderA.CompareTo(orderB);
                if (c != 0) return c;
                if (!groupA && !groupB)
                {
                    c = a.Queue.CompareTo(b.Queue);
                    if (c != 0) return c;
                }
                float distanceA = groupA ? a.Groups[level].Distance : a.Distance;
                float distanceB = groupB ? b.Groups[level].Distance : b.Distance;
                c = distanceB.CompareTo(distanceA);
                if (c != 0) return c;
                if (groupA && groupB) return a.Groups[level].Id.CompareTo(b.Groups[level].Id);
                if (groupA != groupB) return groupA.CompareTo(groupB);
                int idA = TransparentTieBreakId(in a);
                int idB = TransparentTieBreakId(in b);
                c = idA.CompareTo(idB);
                if (c != 0) return c;
                return a.Sequence.CompareTo(b.Sequence);
            }
        }
    }
}
