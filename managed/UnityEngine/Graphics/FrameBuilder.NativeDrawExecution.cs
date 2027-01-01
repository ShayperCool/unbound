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
        /// <summary>Minimum native segment size (bytes) that justifies flushing a non-empty
        /// managed <see cref="GfxStream"/> to submit directly from Rust instead of appending
        /// into the pending command buffer.</summary>
        internal const uint DirectSubmitMinBytes = 32768u;

        internal static bool ShouldDirectSubmitSegment(bool canDirectSubmit, bool streamPending, uint byteLen) =>
            canDirectSubmit && (!streamPending || byteLen >= DirectSubmitMinBytes);

        internal static long s_NativeDirectEmitCount;
        static readonly List<DrawItem> s_PreCollectedCanvasItems = new List<DrawItem>(32);

        static unsafe void EmitNativeDirectResult(NativeDrawTableState table, List<string> passTags, in NativeShadowEmitResult res, bool setPassTags = true)
        {
            s_NativeDirectEmitCount++;
            if (res.StreamBytesLen == 0 || res.SegmentCount == 0) return;
            ref readonly var seg = ref res.SegmentsPtr[0];
            if (res.SubmittedDirect != 0)
            {
                // Already submitted directly from Rust (`unbound-world`) into `unbound-runtime`!
                GfxStream.RecordDirectNativeDraws((int)seg.DrawCommands);
            }
            else
            {
                if (setPassTags && passTags != null && passTags.Count > 0)
                    GfxStream.PassTags(passTags);
                if (ShouldDirectSubmitSegment(GfxStream.CanDirectSubmitNative, GfxStream.Pending, seg.ByteLen))
                {
                    GfxStream.Flush();
                    if (RenderWorldNative.DrawTableSubmitSegment(table.TableId, 0u))
                        GfxStream.RecordDirectNativeDraws((int)seg.DrawCommands);
                    else
                        GfxStream.AppendNativeDrawBytes(
                            res.StreamBytesPtr + seg.ByteOffset, (int)seg.ByteLen, (int)seg.DrawCommands,
                            res.UsedMaterialsPtr, (int)res.UsedMaterialsCount,
                            res.UsedMeshesPtr, (int)res.UsedMeshesCount);
                }
                else
                {
                    GfxStream.AppendNativeDrawBytes(
                        res.StreamBytesPtr + seg.ByteOffset, (int)seg.ByteLen, (int)seg.DrawCommands,
                        res.UsedMaterialsPtr, (int)res.UsedMaterialsCount,
                        res.UsedMeshesPtr, (int)res.UsedMeshesCount);
                }
            }
            Unbound.Runtime.Profiling.RenderStats.ApplyNativeSegment(
                seg.Draws, seg.InternalSetPasses, seg.Triangles, seg.Vertices,
                seg.FirstMaterial, seg.FirstPassCount, seg.FirstSrpKey,
                seg.LastMaterial, seg.LastPassCount, seg.LastSrpKey);
            s_DrawCount += (int)seg.DrawCommands;
            int usedSlots = (int)res.UsedMatSlotsCount;
            for (int u = 0; u < usedSlots; u++)
            {
                ref readonly var cm = ref table.Materials[res.UsedMatSlotsPtr[u]];
                var dm = cm.DrawnMaterial ?? cm.Material;
                if (dm != null && dm.m_Handle == cm.Handle)
                    dm.MarkProfilerDrawEmitted();
            }
        }

        static unsafe void ReplayNativeMixedList(
            NativeDrawTableState table,
            CullingData data,
            in DrawingSettings drawing,
            RenderQueueRange range,
            List<string> passTags,
            List<DrawItem> listItems,
            CameraContext.RendererListScratch scratch,
            bool isShadows,
            SortingCriteria criteria,
            bool useSortLayer,
            bool useQueue,
            bool useFrontToBack,
            bool optimizeState,
            bool allowAutoInstancing,
            bool srpBatcherSetPass,
            PerObjectData perObjectData,
            uint globalKeywordBits,
            RendererLists.TaggedStates tagged = null,
            bool excludeMotion = false)
        {
            int fbKeyCount = 0;
            int fbLevelCount = 0;
            var fallbackSpan = CollectionsMarshal.AsSpan(listItems);
            bool backToFront = (criteria & SortingCriteria.BackToFront) != 0;
            bool needPerObjLights = !isShadows && (perObjectData & (PerObjectData.LightData | PerObjectData.LightIndices)) != 0;
            bool lightmaps = !isShadows && (perObjectData & PerObjectData.Lightmaps) != 0;
            bool probes = !isShadows && (perObjectData & PerObjectData.LightProbe) != 0;
            bool proxyVolumes = !isShadows && (perObjectData & PerObjectData.LightProbeProxyVolume) != 0;
            bool reflectionProbes = !isShadows && (perObjectData & (PerObjectData.ReflectionProbes | PerObjectData.ReflectionProbeData)) != 0;
            bool pinProbes = reflectionProbes && ReflectionProbe.HasEnabledProbes;
            bool hasBakedProbes = probes && LightProbes.CurrentRenderSet.Positions.Length > 0;

            if (fallbackSpan.Length > 0)
            {
                if (s_FallbackKeysScratch.Length < fallbackSpan.Length)
                    s_FallbackKeysScratch = new NativeSortKey[Math.Max(fallbackSpan.Length, s_FallbackKeysScratch.Length * 2)];
                if (scratch.MaterialHandles.Length < fallbackSpan.Length)
                    Array.Resize(ref scratch.MaterialHandles, Math.Max(fallbackSpan.Length, scratch.MaterialHandles.Length * 2));
                if (needPerObjLights)
                {
                    if (scratch.Order.Length < fallbackSpan.Length)
                        scratch.Order = new int[Math.Max(fallbackSpan.Length, scratch.Order.Length * 2)];
                }
                int keptOrderCount = 0;
                Material lastMat = null;
                int lastShaderId = 0;
                ulong lastVariantKey = 0UL;
                ulong lastMatHandle = 0UL;
                for (int i = 0; i < fallbackSpan.Length; i++)
                {
                    ref readonly var it = ref fallbackSpan[i];
                    if (it.PreFiltered)
                    {
                        if (excludeMotion && ExcludedByMotion(in it)) continue;
                    }
                    else if (LeftOutCore(in it, range, in drawing, motion: false, excludeMotion: excludeMotion, passTags, scratch))
                        continue;
                    if (needPerObjLights) scratch.Order[keptOrderCount++] = i;
                    uint modeBit = it.Dots.HasValue ? 2u : 0u;
                    bool mirrored = (it.Dots.HasValue || (it.StaticBatchIndexCount > 0 && it.Renderer is MeshRenderer sbMr && sbMr.m_StaticBatchRoot == null))
                        ? false : IsMirrored(in it.Model);
                    int rawLm = (!isShadows && it.Renderer != null) ? it.Renderer.lightmapIndex : -1;
                    int lm = (rawLm >= 0 && rawLm < 0xFFFE) ? rawLm : -1;
                    uint lmBits = isShadows ? 0u : ((uint)(ushort)(lm + 1) << 2);
                    uint stateBits = (mirrored ? 1u : 0u) | modeBit | lmBits;
                    var mat = it.Material;
                    int shaderId = 0;
                    ulong variantKey;
                    if (ReferenceEquals(mat, lastMat))
                    {
                        shaderId = lastShaderId;
                        variantKey = lastVariantKey;
                        scratch.MaterialHandles[i] = lastMatHandle;
                    }
                    else
                    {
                        lastMat = mat;
                        int passIdx = ResolveSrpPassIndex(mat, explicitPass: -1, isShadows: isShadows, scratch);
                        variantKey = lastVariantKey = mat != null ? mat.SrpVariantKeyForPass(passIdx, out shaderId) : 0UL;
                        lastShaderId = shaderId;
                        scratch.MaterialHandles[i] = lastMatHandle = mat != null ? mat.Sync(profileDraw: false) : 0UL;
                    }
                    ulong highKey = useSortLayer
                        ? (((ulong)((uint)it.SortingLayer ^ 0x80000000u) << 32) | ((uint)it.SortingOrder ^ 0x80000000u))
                        : 0UL;
                    uint distKey = (!isShadows && !backToFront && useFrontToBack)
                        ? ((uint)QuantizeOpaqueDistance(it.Distance) ^ 0x80000000u)
                        : ZeroDistKey;
                    ulong queueDist = ((ulong)((uint)(useQueue ? it.Queue : 0) ^ 0x80000000u) << 32) | distKey;
                    ulong stateMat = ((ulong)stateBits << 32) | ((uint)(mat != null ? mat.GetInstanceID() : 0) ^ 0x80000000u);
                    uint glStart = 0;
                    ushort glCount = 0;
                    if (it.Groups != null && it.Groups.Length > 0)
                    {
                        int gLen = it.Groups.Length;
                        if (fbLevelCount + gLen > s_FallbackGroupLevelsScratch.Length)
                            Array.Resize(ref s_FallbackGroupLevelsScratch, Math.Max(fbLevelCount + gLen, s_FallbackGroupLevelsScratch.Length * 2));
                        glStart = (uint)fbLevelCount;
                        glCount = (ushort)Math.Min(gLen, ushort.MaxValue);
                        for (int g = 0; g < glCount; g++)
                        {
                            ref readonly var lv = ref it.Groups[g];
                            s_FallbackGroupLevelsScratch[fbLevelCount++] = new NativeSortLevel
                            {
                                Id = lv.Id,
                                SortingLayer = lv.SortingLayer,
                                SortingOrder = lv.SortingOrder,
                                Distance = lv.Distance,
                            };
                        }
                    }
                    int priority = it.Renderer != null ? it.Renderer.rendererPriority : (Compat.RenderingMeasured ? it.RendererPriority : 0);
                    s_FallbackKeysScratch[fbKeyCount++] = new NativeSortKey
                    {
                        HighKey = highKey,
                        QueueDist = queueDist,
                        VariantKey = variantKey,
                        StateMat = stateMat,
                        Mesh = it.Mesh,
                        Sequence = it.Sequence,
                        ShaderId = (uint)shaderId ^ 0x80000000u,
                        SubmeshOrIndexStart = it.StaticBatchIndexCount > 0 ? it.StaticBatchIndexStart : (uint)it.Submesh,
                        Index = ~i,
                        RendererPriority = priority,
                        Distance = it.Distance,
                        GroupLevelStart = glStart,
                        Queue = it.Queue,
                        SortingLayer = it.SortingLayer,
                        SortingOrder = it.SortingOrder,
                        GroupLevelCount = glCount,
                        SortFlags = 0,
                        MaterialInstanceId = TransparentTieBreakId(in it),
                    };
                }
                if (needPerObjLights && keptOrderCount > 0)
                {
                    ApplyPerObjectLightsCore(data, listItems, scratch.Order.AsSpan(0, keptOrderCount), drawing.mainLightIndex, lightmaps,
                        scratch.RendererPlainLights, scratch.RendererBaseLights, scratch.RendererLights, scratch.QueuedLights);
                }
            }

            SyncNativeDrawStringIds(isShadows ? PerObjectData.None : perObjectData, isBuiltinForward: false);
            bool anyFallback = fbKeyCount > 0;
            uint mixRlmStrId = GfxStream.TryGetInternedPropertyId(s_RenderingLayerId);
            uint mixStreamEpoch = GfxStream.CurrentStreamEpoch;
            bool hasScissor = GfxStream.TryGetScissor(out var activeScissor);
            var mixEp = new NativeShadowEmitParams
            {
                SequenceStart = s_Sequence,
                Stamp = table.Stamp,
                RangeLow = range.lowerBound,
                RangeHigh = range.upperBound,
                SortingCriteria = (uint)criteria,
                PerObjectData = (uint)perObjectData,
                GlobalKeywordBits = globalKeywordBits,
                DefaultRenderingLayerMask = DefaultRenderingLayerMask,
                RenderingLayerStrId = mixRlmStrId,
                UseQueue = useQueue ? (byte)1 : (byte)0,
                OptimizeState = (!backToFront && optimizeState) ? (byte)1 : (byte)0,
                AllowAutoInstancing = allowAutoInstancing ? (byte)1 : (byte)0,
                SrpBatcherSetPass = srpBatcherSetPass ? (byte)1 : (byte)0,
                CanDirectEmit = 1,
                PassMode = RenderWorldNative.PassModeSrpTagged,
                DirectSubmit = 0,
                AllSortingLayers = 1,
                IsShadows = isShadows ? (byte)1 : (byte)0,
                HasScissor = hasScissor ? (byte)1 : (byte)0,
                Scissor = activeScissor,
            };

            RenderWorldNative.DrawTableSortAndEmitMixed(
                table.TableId,
                in mixEp,
                s_FallbackKeysScratch.AsSpan(0, fbKeyCount),
                out var mixRes,
                s_FallbackGroupLevelsScratch.AsSpan(0, fbLevelCount));
            if (mixRes.NeedsRlmStringId != 0)
            {
                GfxStream.PassTags(passTags);
                mixRlmStrId = GfxStream.InternPropertyIdForNative(s_RenderingLayerId);
                mixStreamEpoch = GfxStream.CurrentStreamEpoch;
                mixEp.RenderingLayerStrId = mixRlmStrId;
                RenderWorldNative.DrawTableSortAndEmitMixed(table.TableId, in mixEp, ReadOnlySpan<NativeSortKey>.Empty, out mixRes);
            }
            if (mixRes.SegmentCount == 0) return;

            GfxStream.PassTags(passTags);
            var mixedDispatch = ComputeSrpDispatchContext(isShadows, isMotion: false, passTags, range);
            bool checkWindTrees = SpeedTreeWindSystem.HasWindTrees;
            bool measureDotsCrossFade = Compat.RenderingMeasured;
            DrawKeywordTracker keywords = anyFallback ? DrawKeywordTracker.Capture() : default;
            var probeSnapshot = (anyFallback && pinProbes) ? ReflectionProbe.PinSnapshot() : default;
            Material lastPassCountMat = null;
            int lastPassCount = 1;
            int lastSrpPassIndex = -1;
            bool lastHasDisabledTagPass = false;
            var emitItems = CollectionsMarshal.AsSpan(listItems);
            long attachedFlushCount = -1;
            bool canDirectSubmit = GfxStream.CanDirectSubmitNative;
            int taggedBlock = -1;

            try
            {
                int segCount = (int)mixRes.SegmentCount;
                for (int si = 0; si < segCount; si++)
                {
                    ref readonly var seg = ref mixRes.SegmentsPtr[si];
                    if (seg.FallbackIndex < 0)
                    {
                        if (taggedBlock >= 0)
                        {
                            GfxStream.StateOverride(null);
                            taggedBlock = -1;
                        }
                        if (GfxStream.CurrentStreamEpoch != mixStreamEpoch)
                        {
                            mixStreamEpoch = GfxStream.CurrentStreamEpoch;
                            attachedFlushCount = -1;
                            SyncNativeDrawStringIds(perObjectData, isBuiltinForward: false);
                            mixRlmStrId = GfxStream.InternPropertyIdForNative(s_RenderingLayerId);
                            mixEp.RenderingLayerStrId = mixRlmStrId;
                            mixEp.SortingCriteria = (uint)criteria | RenderWorldNative.SortFlagSkipSort;
                            RenderWorldNative.DrawTableSortAndEmitMixed(table.TableId, in mixEp, ReadOnlySpan<NativeSortKey>.Empty, out mixRes);
                            seg = ref mixRes.SegmentsPtr[si];
                        }
                        if (anyFallback) keywords.Apply(keywords.GlobalBits);
                        if (ShouldDirectSubmitSegment(canDirectSubmit, GfxStream.Pending, seg.ByteLen))
                        {
                            GfxStream.Flush();
                            if (RenderWorldNative.DrawTableSubmitSegment(table.TableId, (uint)si))
                                GfxStream.RecordDirectNativeDraws((int)seg.DrawCommands);
                            else
                            {
                                bool attachHandles = attachedFlushCount != GfxStream.FlushCount;
                                GfxStream.AppendNativeDrawBytes(
                                    mixRes.StreamBytesPtr + seg.ByteOffset, (int)seg.ByteLen, (int)seg.DrawCommands,
                                    attachHandles ? mixRes.UsedMaterialsPtr : null, attachHandles ? (int)mixRes.UsedMaterialsCount : 0,
                                    attachHandles ? mixRes.UsedMeshesPtr : null, attachHandles ? (int)mixRes.UsedMeshesCount : 0);
                                attachedFlushCount = GfxStream.FlushCount;
                            }
                        }
                        else
                        {
                            bool attachHandles = attachedFlushCount != GfxStream.FlushCount;
                            GfxStream.AppendNativeDrawBytes(
                                mixRes.StreamBytesPtr + seg.ByteOffset, (int)seg.ByteLen, (int)seg.DrawCommands,
                                attachHandles ? mixRes.UsedMaterialsPtr : null, attachHandles ? (int)mixRes.UsedMaterialsCount : 0,
                                attachHandles ? mixRes.UsedMeshesPtr : null, attachHandles ? (int)mixRes.UsedMeshesCount : 0);
                            attachedFlushCount = GfxStream.FlushCount;
                        }
                        Unbound.Runtime.Profiling.RenderStats.ApplyNativeSegment(
                            seg.Draws, seg.InternalSetPasses, seg.Triangles, seg.Vertices,
                            seg.FirstMaterial, seg.FirstPassCount, seg.FirstSrpKey,
                            seg.LastMaterial, seg.LastPassCount, seg.LastSrpKey);
                        s_DrawCount += (int)seg.DrawCommands;
                    }
                    else
                    {
                        int fi = seg.FallbackIndex;
                        ref readonly var item = ref emitItems[fi];
                        ulong matHandle = scratch.MaterialHandles[fi];
                        int drawnPasses;
                        int srpPassIndex;
                        bool hasDisabledTagPass;
                        if (ReferenceEquals(item.Material, lastPassCountMat))
                        {
                            drawnPasses = lastPassCount;
                            srpPassIndex = lastSrpPassIndex;
                            hasDisabledTagPass = lastHasDisabledTagPass;
                        }
                        else
                        {
                            lastPassCountMat = item.Material;
                            hasDisabledTagPass = lastHasDisabledTagPass = HasDisabledTagPass(item.Material, passTags);
                            if (!hasDisabledTagPass && item.Material.shader?.PassInfo is { Found: true } listed)
                            {
                                var pm = MatchListPasses(listed, scratch);
                                drawnPasses = lastPassCount = pm.Count;
                                srpPassIndex = lastSrpPassIndex = pm.HasAny ? pm.FirstPass : -1;
                            }
                            else
                            {
                                drawnPasses = lastPassCount = 1;
                                srpPassIndex = lastSrpPassIndex = -1;
                            }
                        }
                        if (hasDisabledTagPass && ShaderPassInfo.Of(item.Material.shader) is ShaderPassInfo info)
                        {
                            foreach (var p in TaggedPasses(item.Material, info, passTags, includeDisabled: false))
                            {
                                if (tagged != null) SelectTaggedState(tagged, item.Material, p, ref taggedBlock);
                                EmitRendererListDraw(in item, item.Material, matHandle, p, lightmaps: lightmaps, probes: probes, proxyVolumes: proxyVolumes,
                                    checkReflectionProbes: pinProbes, checkWindTrees: checkWindTrees, measureDotsCrossFade: measureDotsCrossFade,
                                    passes: 1, profileDraw: true, srpBatcherSetPass: srpBatcherSetPass, srpPassIndex: p, ref keywords, mixedDispatch);
                            }
                            continue;
                        }
                        if (tagged != null)
                        {
                            if (tagged.PassTag && drawnPasses > 1) WarnSharedPassTagOnce();
                            SelectTaggedState(tagged, item.Material, srpPassIndex, ref taggedBlock);
                        }
                        // Coalesce consecutive fallback instanced Terrain patches (matches DrawRendererList Path 2).
                        if (item.Setup.HasValue && si + 1 < segCount
                            && IsInstancedTerrainPatch(in item, item.Material, hasOverride: false, passTags, out var headTr, out var headTp))
                        {
                            int maxEnd = Math.Min(segCount, si + GfxStream.MaxGpuInstancesPerBatch);
                            var models = scratch.InstancedModels;
                            var tpData = scratch.InstancedTerrainPatchData;
                            models[0] = item.Model;
                            tpData[0] = headTp;
                            long totalTris = item.Triangles;
                            long totalVerts = item.Vertices;
                            int batchLen = 1;
                            for (int sj = si + 1; sj < maxEnd; sj++)
                            {
                                int nextFi = mixRes.SegmentsPtr[sj].FallbackIndex;
                                if (nextFi < 0 || scratch.MaterialHandles[nextFi] != matHandle) break;
                                ref readonly var next = ref emitItems[nextFi];
                                if (next.Mesh != item.Mesh || next.Submesh != item.Submesh) break;
                                if (!ReferenceEquals(next.Renderer, headTr)) break;
                                if (!IsInstancedTerrainPatch(in next, next.Material, hasOverride: false, passTags, out _, out var nextTp))
                                    break;
                                if (next.Model != item.Model) break;
                                models[batchLen] = next.Model;
                                tpData[batchLen] = nextTp;
                                totalTris += next.Triangles;
                                totalVerts += next.Vertices;
                                batchLen++;
                            }
                            if (batchLen >= 2)
                            {
                                EmitRendererListInstancedBatch(in item, item.Material, matHandle, GfxStream.TaggedPasses,
                                    models.AsSpan(0, batchLen), ReadOnlySpan<Vector4>.Empty, tpData.AsSpan(0, batchLen),
                                    totalTris, totalVerts, lightmaps: lightmaps, probes: probes, proxyVolumes: proxyVolumes,
                                    checkReflectionProbes: pinProbes, checkWindTrees: checkWindTrees,
                                    passes: drawnPasses, profileDraw: true, srpBatcherSetPass: srpBatcherSetPass, srpPassIndex: srpPassIndex, ref keywords);
                                si += batchLen - 1;
                                continue;
                            }
                        }
                        // Coalesce consecutive compatible fallback MeshRenderers (e.g. SpeedTree wind trees).
                        if (allowAutoInstancing && si + 1 < segCount
                            && CanAutoInstance(in item, item.Material, lightmaps: lightmaps, probes: probes, hasBakedProbes: hasBakedProbes,
                                checkWindTrees: checkWindTrees, hasOverride: false, passTags,
                                out var headMr, out bool headLightmapped, out var headWind, out bool headWindDrawn, out bool headWindMotion))
                        {
                            bool headMirrored = IsMirrored(in item.Model);
                            uint headRlm = headMr.renderingLayerMask;
                            int headLmIdx = headLightmapped ? headMr.lightmapIndex : -1;
                            int maxEnd = Math.Min(segCount, si + GfxStream.MaxGpuInstancesPerBatch);
                            int batchLen = 1;
                            for (int sj = si + 1; sj < maxEnd; sj++)
                            {
                                int nextFi = mixRes.SegmentsPtr[sj].FallbackIndex;
                                if (nextFi < 0 || scratch.MaterialHandles[nextFi] != matHandle) break;
                                ref readonly var next = ref emitItems[nextFi];
                                if (next.Mesh != item.Mesh || next.Submesh != item.Submesh) break;
                                if (!CanAutoInstance(in next, next.Material, lightmaps: lightmaps, probes: probes, hasBakedProbes: hasBakedProbes,
                                    checkWindTrees: checkWindTrees, hasOverride: false, passTags,
                                    out var nextMr, out bool nextLightmapped, out var nextWind, out bool nextWindDrawn, out bool nextWindMotion))
                                    break;
                                if (IsMirrored(in next.Model) != headMirrored || nextMr.renderingLayerMask != headRlm) break;
                                if (headLightmapped != nextLightmapped) break;
                                if (headLightmapped && nextMr.lightmapIndex != headLmIdx) break;
                                if (probes && !headLightmapped && nextMr.lightProbeUsage != headMr.lightProbeUsage) break;
                                if (checkWindTrees && (!ReferenceEquals(nextWind, headWind) || nextWindDrawn != headWindDrawn || nextWindMotion != headWindMotion)) break;
                                if (pinProbes && !ReflectionProbe.SameProbeBlend(headMr, nextMr, srp: true)) break;
                                if (!SameDrawProperties(item.Properties, next.Properties) || !ReferenceEquals(item.TypedProperties, next.TypedProperties)) break;
                                batchLen++;
                            }
                            if (batchLen >= 2)
                            {
                                var models = scratch.InstancedModels;
                                var lmSts = scratch.InstancedLightmapSts;
                                long totalTris = 0;
                                long totalVerts = 0;
                                bool markWind = headWind != null && SpeedTreeWindSystem.AnyWind;
                                for (int k = 0; k < batchLen; k++)
                                {
                                    ref readonly var member = ref emitItems[mixRes.SegmentsPtr[si + k].FallbackIndex];
                                    if (markWind) SpeedTreeWindSystem.MarkDrawnWithWind(member.Renderer);
                                    models[k] = member.Model;
                                    if (headLightmapped) lmSts[k] = member.Renderer.lightmapScaleOffset;
                                    totalTris += member.Triangles;
                                    totalVerts += member.Vertices;
                                }
                                EmitRendererListInstancedBatch(in item, item.Material, matHandle, GfxStream.TaggedPasses,
                                    models.AsSpan(0, batchLen),
                                    headLightmapped ? lmSts.AsSpan(0, batchLen) : ReadOnlySpan<Vector4>.Empty,
                                    ReadOnlySpan<Vector4>.Empty,
                                    totalTris, totalVerts, lightmaps: lightmaps, probes: probes, proxyVolumes: proxyVolumes,
                                    checkReflectionProbes: pinProbes, checkWindTrees: checkWindTrees,
                                    passes: drawnPasses, profileDraw: true, srpBatcherSetPass: srpBatcherSetPass, srpPassIndex: srpPassIndex, ref keywords);
                                si += batchLen - 1;
                                continue;
                            }
                        }
                        // Coalesce consecutive compatible fallback 2D SpriteRenderer / TilemapRenderer draws in native Rust.
                        if (drawnPasses == 1 && si + 1 < segCount
                            && TryEmitMixedSpriteBatch(emitItems, mixRes.SegmentsPtr, scratch.MaterialHandles, si, segCount,
                                lightmaps, probes, proxyVolumes, pinProbes, checkWindTrees, measureDotsCrossFade,
                                drawnPasses, srpBatcherSetPass, srpPassIndex, ref keywords, mixedDispatch, out int mixedSpriteConsumed))
                        {
                            si += mixedSpriteConsumed - 1;
                            continue;
                        }
                        EmitRendererListDraw(in item, item.Material, matHandle, GfxStream.TaggedPasses, lightmaps: lightmaps, probes: probes, proxyVolumes: proxyVolumes,
                            checkReflectionProbes: pinProbes, checkWindTrees: checkWindTrees, measureDotsCrossFade: measureDotsCrossFade,
                            passes: drawnPasses, profileDraw: true, srpBatcherSetPass: srpBatcherSetPass, srpPassIndex: srpPassIndex, ref keywords, mixedDispatch);
                    }
                }
                int usedSlots = (int)mixRes.UsedMatSlotsCount;
                for (int u = 0; u < usedSlots; u++)
                {
                    ref readonly var cm = ref table.Materials[mixRes.UsedMatSlotsPtr[u]];
                    if (cm.Material != null && cm.Material.m_Handle == cm.Handle)
                        cm.Material.MarkProfilerDrawEmitted();
                }
            }
            finally
            {
                if (anyFallback) keywords.RestoreGlobals();
                if (taggedBlock >= 0) GfxStream.StateOverride(null);
                if (anyFallback && pinProbes) probeSnapshot.Dispose();
            }
        }

        static unsafe bool TryDrawVisibleListNative(CullingData data, in DrawingSettings drawing, in FilteringSettings filtering,
            List<string> passTags, CameraContext context, CameraContext.RendererListScratch scratch, RendererLists.TaggedStates tagged = null)
        {
            if ((ComputeSrpDispatchContext(isShadows: false, isMotion: false, passTags, filtering.renderQueueRange) != RenderDispatchContext.NoSpriteMasking
                    && SpriteMasking.HasActiveMasks)
                || !RenderRegistry.Renderers.EnsureNativeSynced()) return false;
            int layerMask = filtering.layerMask;
            uint renderingLayerMask = filtering.renderingLayerMask;
            if ((data.Parameters.cullingMask & (uint)layerMask) == 0 || renderingLayerMask == 0) return true;

            var listItems = scratch.Items;
            var range = filtering.renderQueueRange;
            var layers = filtering.sortingLayerRange;
            bool allLayers = layers == SortingLayerRange.all;
            int rangeLow = range.lowerBound;
            int rangeHigh = range.upperBound;
            var sorting = drawing.sortingSettings;
            var criteria = sorting.criteria;
            bool useSortLayer = (criteria & SortingCriteria.SortingLayer) != 0;
            bool useQueue = (criteria & SortingCriteria.RenderQueue) != 0;
            bool backToFront = (criteria & SortingCriteria.BackToFront) != 0;
            bool useFrontToBack = !backToFront && (criteria & SortingCriteria.QuantizedFrontToBack) != 0;
            bool optimizeState = !backToFront && (criteria & SortingCriteria.OptimizeStateChanges) != 0;
            bool anyTextMesh = TextMesh.HasAnyLive;
            bool srpBatcherSetPass = GraphicsSettings.useScriptableRenderPipelineBatching
                && GraphicsSettings.currentRenderPipeline != null;
            bool allowAutoInstancing = drawing.enableInstancing;
            bool excludeMotionMeasured = Compat.RenderingMeasured && filtering.excludeMotionVectorObjects;
            bool excludeMotionUnmeasured = !Compat.RenderingMeasured && filtering.excludeMotionVectorObjects;

            var perObj = drawing.perObjectData;
            bool lightmaps = (perObj & PerObjectData.Lightmaps) != 0;
            bool probes = (perObj & (PerObjectData.LightProbe | PerObjectData.OcclusionProbe)) != 0;
            bool proxyVolumes = (perObj & PerObjectData.LightProbeProxyVolume) != 0;
            bool reflections = (perObj & (PerObjectData.ReflectionProbes | PerObjectData.ReflectionProbeData)) != 0 && ReflectionProbe.HasEnabledProbes;
            bool needPerObjLights = (perObj & (PerObjectData.LightData | PerObjectData.LightIndices)) != 0;
            uint lightingProfileMask = (lightmaps ? 1u : 0u) | (probes ? 2u : 0u) | (proxyVolumes ? 4u : 0u) | (reflections ? 8u : 0u);

            bool hasNonCanvasSources = false;
            bool hasActiveCanvasSources = false;
            for (int si = 0; si < Sources.Count; si++)
            {
                if (Sources[si] is CanvasSystem cs)
                {
                    if (cs.HasActiveCameraDraws(context, rangeLow, rangeHigh, layerMask))
                        hasActiveCanvasSources = true;
                }
                else
                {
                    hasNonCanvasSources = true;
                    break;
                }
            }

            // If only CanvasSystem sources reported potentially active camera draws (for example
            // when an unrelated overlay UI update invalidated draw summaries, or when WorldSpace /
            // Camera canvases draw only Transparent queue items or lack this pass's LightMode tag),
            // pre-collect and filter them against this pass before disabling native direct emit.
            bool preCollectedCanvas = false;
            var preCanvasItems = s_PreCollectedCanvasItems;
            preCanvasItems.Clear();
            try
            {
            bool hasActiveSources = hasNonCanvasSources;
            bool noQueuedOrBrg = data.QueuedVisible.Count == 0 && !BatchCulling.HasOutputsFor(data, false, -1);
            if (!hasNonCanvasSources && hasActiveCanvasSources && noQueuedOrBrg)
            {
                preCollectedCanvas = true;
                long seqBeforeCanvas = s_Sequence;
                for (int si = 0; si < Sources.Count; si++)
                {
                    if (Sources[si] is CanvasSystem cs)
                    {
                        try { cs.CollectCameraDraws(context, preCanvasItems, rangeLow, rangeHigh, layerMask); }
                        catch (Exception e) { Debug.LogException(e); }
                    }
                }
                s_Sequence = seqBeforeCanvas;
                int write = 0;
                var preSpan = CollectionsMarshal.AsSpan(preCanvasItems);
                for (int ci = 0; ci < preSpan.Length; ci++)
                {
                    ref readonly var it = ref preSpan[ci];
                    if (!LeftOutCore(in it, range, in drawing, motion: false, excludeMotion: excludeMotionMeasured, passTags, scratch))
                    {
                        if (write != ci) preCanvasItems[write] = it;
                        write++;
                    }
                }
                if (write < preCanvasItems.Count)
                    preCanvasItems.RemoveRange(write, preCanvasItems.Count - write);
                if (write > 0)
                    hasActiveSources = true;
            }
            else if (hasActiveCanvasSources)
            {
                hasActiveSources = true;
            }
            bool canDirectEmit = noQueuedOrBrg && !hasActiveSources;
            var table = AcquireNativeDrawTable(isShadows: false, RenderWorldNative.PassModeSrpTagged, useSortLayer, lightingProfileMask, passTags, tagged, excludeMotionMeasured);

            var prevCollecting = s_CollectingList;
            var prevShadows = s_CollectingShadows;
            s_CollectingList = range;
            s_CollectingShadows = false;
            s_ShadowSlotCacheDepth++;
            var probeSnapshot = reflections ? ReflectionProbe.PinSnapshot() : default;
            uint globalKwBits = (lightmaps || probes) ? DrawKeywordTracker.Capture().GlobalBits : 0u;
            try
            {
                Unbound.Runtime.Jobs.JobSystem.SyncTransformJobs();
                EnsureNativeSortingGroupsSynced();
                SyncNativeDrawStringIds(perObj, isBuiltinForward: false);
                if (needPerObjLights)
                    SyncNativePerObjectLights(data, drawing.mainLightIndex, lightmaps);

                uint stamp = BeginNativeDrawTablePass(table, isShadows: false, RenderWorldNative.PassModeSrpTagged, useSortLayer, lightingProfileMask, anyTextMesh, passTags, tagged, excludeMotionMeasured);
                int frameCount = Time.frameCount;
                uint rlmStrId = GfxStream.TryGetInternedPropertyId(s_RenderingLayerId);
                byte axisMode = context.Metric == DistanceMetric.Perspective ? (byte)0 : (byte)1;
                Vector3 camAxis = context.Metric == DistanceMetric.CustomAxis ? context.Axis : context.Forward;
                bool inlineDirectSubmit = canDirectEmit && GfxStream.CanDirectSubmitNative
                    && GfxStream.HasSamePassTags(passTags) && !GfxStream.Pending;
                bool hasScissor = GfxStream.TryGetScissor(out var activeScissor);
                var vp = new NativeVisibleEmitParams
                {
                    SequenceStart = s_Sequence,
                    Stamp = stamp,
                    LayerMask = (uint)layerMask,
                    RenderingLayerMask = renderingLayerMask,
                    RangeLow = rangeLow,
                    RangeHigh = rangeHigh,
                    SortingCriteria = (uint)criteria,
                    PerObjectData = (uint)perObj,
                    GlobalKeywordBits = globalKwBits,
                    DefaultRenderingLayerMask = DefaultRenderingLayerMask,
                    RenderingLayerStrId = rlmStrId,
                    CamPos = context.Position,
                    CamAxis = camAxis,
                    SortingLayerMin = layers.lowerBound,
                    SortingLayerMax = layers.upperBound,
                    AllSortingLayers = allLayers ? (byte)1 : (byte)0,
                    ExcludeMotionObject = excludeMotionUnmeasured ? (byte)1 : (byte)0,
                    UseQueue = useQueue ? (byte)1 : (byte)0,
                    UseFrontToBack = useFrontToBack ? (byte)1 : (byte)0,
                    OptimizeState = optimizeState ? (byte)1 : (byte)0,
                    AllowAutoInstancing = allowAutoInstancing ? (byte)1 : (byte)0,
                    SrpBatcherSetPass = srpBatcherSetPass ? (byte)1 : (byte)0,
                    CanDirectEmit = canDirectEmit ? (byte)1 : (byte)0,
                    AxisMode = axisMode,
                    TransformMeasured = Compat.TransformLocalPoseMatrixMeasured ? (byte)1 : (byte)0,
                    BoundsMeasured = Compat.BoundsTransformMeasured ? (byte)1 : (byte)0,
                    PassMode = RenderWorldNative.PassModeSrpTagged,
                    DirectSubmit = inlineDirectSubmit ? (byte)1 : (byte)0,
                    StripSlotBits = 0,
                    HasScissor = hasScissor ? (byte)1 : (byte)0,
                    Scissor = activeScissor,
                };

                long seqBase = s_Sequence;
                const long SlotSeqStride = 1L << 16;
                RenderWorldNative.DrawTableCollectAndEmitVisible(table.TableId, data.VisibleSlots, data.VisibleSlotCount, in vp, out var res);
                s_Sequence = res.NextSequence;

                if (res.EmittedDirect != 0)
                {
                    EmitNativeDirectResult(table, passTags, in res);
                    return true;
                }

                if (res.NeedsRlmStringId != 0)
                {
                    GfxStream.PassTags(passTags);
                    var retryEp = new NativeShadowEmitParams
                    {
                        SequenceStart = s_Sequence,
                        Stamp = stamp,
                        RangeLow = rangeLow,
                        RangeHigh = rangeHigh,
                        SortingCriteria = (uint)criteria,
                        PerObjectData = (uint)perObj,
                        GlobalKeywordBits = globalKwBits,
                        DefaultRenderingLayerMask = DefaultRenderingLayerMask,
                        RenderingLayerStrId = GfxStream.InternPropertyIdForNative(s_RenderingLayerId),
                        UseQueue = useQueue ? (byte)1 : (byte)0,
                        OptimizeState = optimizeState ? (byte)1 : (byte)0,
                        AllowAutoInstancing = allowAutoInstancing ? (byte)1 : (byte)0,
                        SrpBatcherSetPass = srpBatcherSetPass ? (byte)1 : (byte)0,
                        CanDirectEmit = 1,
                        PassMode = RenderWorldNative.PassModeSrpTagged,
                        DirectSubmit = 0,
                        AllSortingLayers = allLayers ? (byte)1 : (byte)0,
                        SortingLayerMin = layers.lowerBound,
                        SortingLayerMax = layers.upperBound,
                        IsShadows = 0,
                        HasScissor = hasScissor ? (byte)1 : (byte)0,
                        Scissor = activeScissor,
                    };
                    RenderWorldNative.DrawTableSortAndEmitMixed(table.TableId, in retryEp, ReadOnlySpan<NativeSortKey>.Empty, out res);
                    EmitNativeDirectResult(table, passTags, in res);
                    return true;
                }

                if (res.VisCount == 0 && canDirectEmit)
                    return true;

                int uncachedCount = (int)res.UncachedCount;
                int fallbackCount = (int)res.FallbackCount;
                if (uncachedCount > s_UncachedSlotsScratch.Length)
                    s_UncachedSlotsScratch = new uint[Math.Max(uncachedCount, s_UncachedSlotsScratch.Length * 2)];
                if (fallbackCount > s_FallbackSlotsScratch.Length)
                    s_FallbackSlotsScratch = new uint[Math.Max(fallbackCount, s_FallbackSlotsScratch.Length * 2)];
                if (uncachedCount > 0)
                {
                    fixed (uint* dst = s_UncachedSlotsScratch)
                        Buffer.MemoryCopy(res.UncachedPtr, dst, (long)uncachedCount * sizeof(uint), (long)uncachedCount * sizeof(uint));
                    BatchSkinSlotArray(s_UncachedSlotsScratch, uncachedCount);
                }
                if (fallbackCount > 0)
                {
                    fixed (uint* dst = s_FallbackSlotsScratch)
                        Buffer.MemoryCopy(res.FallbackPtr, dst, (long)fallbackCount * sizeof(uint), (long)fallbackCount * sizeof(uint));
                }

                bool hasWindTrees = SpeedTreeWindSystem.HasWindTrees;
                int visScan = 0;
                for (int i = 0; i < uncachedCount; i++)
                {
                    uint rawSlot = s_UncachedSlotsScratch[i];
                    while (visScan < data.VisibleSlotCount && data.VisibleSlots[visScan] != rawSlot) visScan++;
                    if (visScan < data.VisibleSlotCount) s_Sequence = seqBase + (long)visScan * SlotSeqStride;
                    int slot = (int)rawSlot;
                    var r = RenderRegistry.Renderers.SlotAt(slot);
                    if (r is null || r.m_Destroyed)
                    {
                        table.ClearMeshSlot(slot);
                        RenderWorldNative.DrawTableSetSlot(table.TableId, (uint)slot, stamp, RenderWorldNative.DrawSlotSkip, null, 0, 0,
                            ReadOnlySpan<NativeDrawEntry>.Empty, false, rangeLow, rangeHigh, useQueue, ZeroDistKey, ref s_Sequence);
                        continue;
                    }
                    PopulateNativeDrawTableSlot(table, slot, r, stamp, frameCount, isShadows: false, RenderWorldNative.PassModeSrpTagged,
                        passTags, rangeLow, rangeHigh, useSortLayer, useQueue, useFrontToBack, backToFront, lightmaps, probes, proxyVolumes, reflections,
                        anyTextMesh, hasWindTrees, context, listItems, tagged, excludeMotionMeasured);
                }

                if (fallbackCount > 0)
                    ParticleSystemRenderer.PrepareBatchNative(context, s_FallbackSlotsScratch, fallbackCount);

                visScan = 0;
                for (int i = 0; i < fallbackCount; i++)
                {
                    uint rawSlot = s_FallbackSlotsScratch[i];
                    while (visScan < data.VisibleSlotCount && data.VisibleSlots[visScan] != rawSlot) visScan++;
                    if (visScan < data.VisibleSlotCount) s_Sequence = seqBase + (long)visScan * SlotSeqStride;
                    var fb = RenderRegistry.Renderers.SlotAt((int)rawSlot);
                    if (fb is null || fb.m_Destroyed) continue;
                    try { fb.CollectDraws(context, listItems); }
                    catch (Exception e) { Debug.LogException(e, fb); }
                }
                s_Sequence = Math.Max(s_Sequence, res.NextSequence);
            }
            finally
            {
                if (reflections) probeSnapshot.Dispose();
                s_CollectingList = prevCollecting;
                s_CollectingShadows = prevShadows;
                s_ShadowSlotCacheDepth--;
            }

            bool defaultSortingLayer = allLayers || (layers.lowerBound <= 0 && layers.upperBound >= 0);
            if (defaultSortingLayer)
            {
                var queuedList = data.QueuedVisible;
                for (int qIdx = 0; qIdx < queuedList.Count; qIdx++)
                {
                    var q = queuedList[qIdx];
                    if (q.Lighting.Cast == ShadowCastingMode.ShadowsOnly) continue;
                    if ((layerMask & (1 << q.Layer)) == 0) continue;
                    if ((renderingLayerMask & q.RenderingLayerMask) == 0) continue;
                    if (ProceduralMeshes.IsIndirectQuads(q))
                    {
                        if (q.Material != null && !OutsideList(q.Material, q.Material.QueueForDraw(), range, passTags)) ProceduralMeshes.RefusesIndirect(MeshTopology.Quads);
                        continue;
                    }
                    var queuedItem = QueuedItem(context, q);
                    queuedItem.QueuedVisibleSlot = qIdx + 1;
                    listItems.Add(queuedItem);
                }
                BatchCulling.Collect(context, data, filtering, drawing.mainLightIndex, passTags, listItems, ref s_Sequence);
            }
            if (preCollectedCanvas)
            {
                for (int ci = 0; ci < preCanvasItems.Count; ci++)
                {
                    var item = preCanvasItems[ci];
                    item.Sequence = NextSequence();
                    item.PreFiltered = true;
                    listItems.Add(item);
                }
                preCanvasItems.Clear();
            }
            else
            {
                for (int sIdx = 0; sIdx < Sources.Count; sIdx++)
                {
                    try
                    {
                        if (Sources[sIdx] is CanvasSystem cs)
                            cs.CollectCameraDraws(context, listItems, rangeLow, rangeHigh, layerMask);
                        else
                            Sources[sIdx].CollectCameraDraws(context, listItems);
                    }
                    catch (Exception e) { Debug.LogException(e); }
                }
            }

            ReplayNativeMixedList(table, data, in drawing, range, passTags, listItems, scratch,
                isShadows: false, criteria, useSortLayer, useQueue, useFrontToBack, optimizeState, allowAutoInstancing, srpBatcherSetPass,
                perObj, globalKwBits, tagged, excludeMotionMeasured);
            return true;
            }
            finally
            {
                preCanvasItems.Clear();
            }
        }

        static unsafe bool TryDrawShadowListNative(CullingData data, in DrawingSettings drawing, in FilteringSettings filtering,
            in ShadowCasterCulling.SplitCullContext splitCull, List<string> passTags, ShadowObjectsFilter shadowFilter,
            int shadowLight, int shadowSplit, CameraContext context, CameraContext.RendererListScratch scratch)
        {
            uint combinedMask = data.Parameters.cullingMask & (uint)filtering.layerMask;
            uint renderingLayerMask = filtering.renderingLayerMask;
            if (combinedMask == 0 || renderingLayerMask == 0) return true;

            var listItems = scratch.Items;
            var range = filtering.renderQueueRange;
            var layers = filtering.sortingLayerRange;
            bool allLayers = layers == SortingLayerRange.all;
            int rangeLow = range.lowerBound;
            int rangeHigh = range.upperBound;
            var sorting = drawing.sortingSettings;
            var criteria = sorting.criteria;
            bool useSortLayer = (criteria & SortingCriteria.SortingLayer) != 0;
            bool useQueue = (criteria & SortingCriteria.RenderQueue) != 0;
            bool backToFront = (criteria & SortingCriteria.BackToFront) != 0;
            bool optimizeState = !backToFront && (criteria & SortingCriteria.OptimizeStateChanges) != 0;
            bool anyTextMesh = TextMesh.HasAnyLive;
            bool srpBatcherSetPass = GraphicsSettings.useScriptableRenderPipelineBatching
                && GraphicsSettings.currentRenderPipeline != null;
            bool allowAutoInstancing = drawing.enableInstancing;
            bool excludeMotionMeasured = Compat.RenderingMeasured && filtering.excludeMotionVectorObjects;

            bool hasNonCanvasSources = false;
            for (int si = 0; si < Sources.Count; si++)
            {
                if (Sources[si] is not CanvasSystem) { hasNonCanvasSources = true; break; }
            }
            bool canDirectEmit = data.Queued.Count == 0 && !BatchCulling.HasOutputsFor(data, true, shadowLight) && !hasNonCanvasSources;
            var table = AcquireNativeDrawTable(isShadows: true, RenderWorldNative.PassModeSrpTagged, useSortLayer, 0u, passTags, null, excludeMotionMeasured);

            var prevCollecting = s_CollectingList;
            var prevShadows = s_CollectingShadows;
            s_CollectingList = range;
            s_CollectingShadows = true;
            s_ShadowSlotCacheDepth++;
            try
            {
                Unbound.Runtime.Jobs.JobSystem.SyncTransformJobs();
                EnsureNativeSortingGroupsSynced();
                SyncNativeDrawStringIds(PerObjectData.None, isBuiltinForward: false);
                RenderWorldNative.SyncDynamicRenderers(combinedMask, useCullingBounds: true, prepare: true);
                uint stamp = BeginNativeDrawTablePass(table, isShadows: true, RenderWorldNative.PassModeSrpTagged, useSortLayer, 0u, anyTextMesh, passTags, null, excludeMotionMeasured);
                int frameCount = Time.frameCount;
                bool excludeMotionUnmeasured = !Compat.RenderingMeasured && filtering.excludeMotionVectorObjects;
                var np = new NativeShadowSplitCullParams
                {
                    CameraCullingMask = data.Parameters.cullingMask,
                    FilterLayerMask = (uint)filtering.layerMask,
                    FilterRenderingLayerMask = renderingLayerMask,
                    SortingLayerMin = layers.lowerBound,
                    SortingLayerMax = layers.upperBound,
                    AllSortingLayers = 1,
                    ExcludeMotionObject = excludeMotionUnmeasured ? 1 : 0,
                    Lod = NativeLodParams.From(data.HasCamera, in data.LodParams),
                    FrameCount = frameCount,
                    MarkVisible = allLayers ? 1 : 0,
                    TransformMeasured = Compat.TransformLocalPoseMatrixMeasured ? 1 : 0,
                    BoundsMeasured = Compat.BoundsTransformMeasured ? 1 : 0,
                    ForceBruteForce = 0,
                    SceneCullingMask = data.Camera != null ? data.Camera.EffectiveSceneCullingMask : SceneConstants.GameViewObjects,
                };
                splitCull.FillNativeParams(ref np);

                uint rlmStrId = GfxStream.TryGetInternedPropertyId(s_RenderingLayerId);
                bool inlineDirectSubmit = canDirectEmit && GfxStream.CanDirectSubmitNative
                    && GfxStream.HasSamePassTags(passTags) && !GfxStream.Pending;
                bool hasScissor = GfxStream.TryGetScissor(out var activeScissor);
                var ep = new NativeShadowEmitParams
                {
                    SequenceStart = s_Sequence,
                    Stamp = stamp,
                    RangeLow = rangeLow,
                    RangeHigh = rangeHigh,
                    SortingCriteria = (uint)criteria,
                    PerObjectData = 0u,
                    GlobalKeywordBits = 0u,
                    DefaultRenderingLayerMask = DefaultRenderingLayerMask,
                    RenderingLayerStrId = rlmStrId,
                    UseQueue = useQueue ? (byte)1 : (byte)0,
                    OptimizeState = optimizeState ? (byte)1 : (byte)0,
                    AllowAutoInstancing = allowAutoInstancing ? (byte)1 : (byte)0,
                    SrpBatcherSetPass = srpBatcherSetPass ? (byte)1 : (byte)0,
                    CanDirectEmit = canDirectEmit ? (byte)1 : (byte)0,
                    PassMode = RenderWorldNative.PassModeSrpTagged,
                    DirectSubmit = inlineDirectSubmit ? (byte)1 : (byte)0,
                    AllSortingLayers = allLayers ? (byte)1 : (byte)0,
                    SortingLayerMin = layers.lowerBound,
                    SortingLayerMax = layers.upperBound,
                    IsShadows = 1,
                    HasScissor = hasScissor ? (byte)1 : (byte)0,
                    Scissor = activeScissor,
                };

                long seqBase = s_Sequence;
                const long SlotSeqStride = 1L << 16;
                RenderWorldNative.DrawTableCullAndEmitShadowSplit(table.TableId, in np, in ep, out var res);
                s_Sequence = res.NextSequence;

                if (res.NewlyVisibleCount == 0 && res.VisCount > 0)
                {
                    int visCountForStamp = (int)res.VisCount;
                    for (int i = 0; i < visCountForStamp; i++)
                    {
                        var r = RenderRegistry.Renderers.SlotAt((int)res.VisPtr[i]);
                        if (r != null) r.m_RenderedFrame = frameCount;
                    }
                }

                if (res.EmittedDirect != 0)
                {
                    EmitNativeDirectResult(table, passTags, in res);
                    return true;
                }

                if (res.NeedsRlmStringId != 0)
                {
                    GfxStream.PassTags(passTags);
                    ep.RenderingLayerStrId = GfxStream.InternPropertyIdForNative(s_RenderingLayerId);
                    ep.SequenceStart = s_Sequence;
                    ep.DirectSubmit = 0;
                    RenderWorldNative.DrawTableSortAndEmitMixed(table.TableId, in ep, ReadOnlySpan<NativeSortKey>.Empty, out res);
                    EmitNativeDirectResult(table, passTags, in res);
                    return true;
                }

                if (res.VisCount == 0 && canDirectEmit)
                    return true;

                if (res.NewlyVisibleCount > 0)
                {
                    int visCount = (int)res.VisCount;
                    int newCount = (int)res.NewlyVisibleCount;
                    var snapVis = RenderWorldNative.RentRendererList();
                    var snapNew = RenderWorldNative.RentRendererList();
                    try
                    {
                        for (int i = 0; i < visCount; i++)
                        {
                            var r = RenderRegistry.Renderers.SlotAt((int)res.VisPtr[i]);
                            if (r) snapVis.Add(r);
                        }
                        for (int i = 0; i < newCount; i++)
                        {
                            var r = RenderRegistry.Renderers.SlotAt((int)res.NewlyVisiblePtr[i]);
                            if (r) snapNew.Add(r);
                        }
                        using (SuspendListFilter())
                        {
                            RenderWorldNative.InvalidateDynamicSync();
                            for (int i = 0; i < snapNew.Count; i++)
                            {
                                var r = snapNew[i];
                                if (r) r.DeliverVisibleFromNative(frameCount);
                            }
                        }
                        Unbound.Runtime.Jobs.JobSystem.SyncTransformJobs();
                        for (int i = 0; i < snapVis.Count; i++)
                        {
                            var r = snapVis[i];
                            if (r is null || r.m_Destroyed) continue;
                            r.m_RenderedFrame = frameCount;
                            try { r.CollectDraws(context, listItems); }
                            catch (Exception e) { Debug.LogException(e, r); }
                        }
                    }
                    finally
                    {
                        RenderWorldNative.ReturnRendererList(snapNew);
                        RenderWorldNative.ReturnRendererList(snapVis);
                    }
                }
                else
                {
                    int uncachedCount = (int)res.UncachedCount;
                    int fallbackCount = (int)res.FallbackCount;
                    if (uncachedCount > s_UncachedSlotsScratch.Length)
                        s_UncachedSlotsScratch = new uint[Math.Max(uncachedCount, s_UncachedSlotsScratch.Length * 2)];
                    if (fallbackCount > s_FallbackSlotsScratch.Length)
                        s_FallbackSlotsScratch = new uint[Math.Max(fallbackCount, s_FallbackSlotsScratch.Length * 2)];
                    if (uncachedCount > 0)
                    {
                        fixed (uint* dst = s_UncachedSlotsScratch)
                            Buffer.MemoryCopy(res.UncachedPtr, dst, (long)uncachedCount * sizeof(uint), (long)uncachedCount * sizeof(uint));
                    }
                    if (fallbackCount > 0)
                    {
                        fixed (uint* dst = s_FallbackSlotsScratch)
                            Buffer.MemoryCopy(res.FallbackPtr, dst, (long)fallbackCount * sizeof(uint), (long)fallbackCount * sizeof(uint));
                    }

                    var skinBatch = scratch.PendingShadowSkinBatch;
                    bool canSkinBatch = SkinningNative.HasBatch;
                    bool hasWindTrees = SpeedTreeWindSystem.HasWindTrees;
                    int visCountShadow = (int)res.VisCount;
                    int visScan = 0;
                    for (int i = 0; i < uncachedCount; i++)
                    {
                        uint rawSlot = s_UncachedSlotsScratch[i];
                        while (visScan < visCountShadow && res.VisPtr[visScan] != rawSlot) visScan++;
                        if (visScan < visCountShadow) s_Sequence = seqBase + (long)visScan * SlotSeqStride;
                        int slot = (int)rawSlot;
                        var r = RenderRegistry.Renderers.SlotAt(slot);
                        if (r is null || r.m_Destroyed)
                        {
                            table.ClearMeshSlot(slot);
                            RenderWorldNative.DrawTableSetSlot(table.TableId, (uint)slot, stamp, RenderWorldNative.DrawSlotSkip, null, 0, 0,
                                ReadOnlySpan<NativeDrawEntry>.Empty, false, rangeLow, rangeHigh, useQueue, ZeroDistKey, ref s_Sequence);
                            continue;
                        }
                        if (canSkinBatch && r is SkinnedMeshRenderer smr && smr.NeedsSkinForCurrentPass)
                        {
                            r.m_RenderedFrame = frameCount;
                            skinBatch.Add(smr);
                            continue;
                        }
                        PopulateNativeDrawTableSlot(table, slot, r, stamp, frameCount, isShadows: true, RenderWorldNative.PassModeSrpTagged,
                            passTags, rangeLow, rangeHigh, useSortLayer, useQueue, useFrontToBack: false, backToFront: false,
                            lightmaps: false, probes: false, proxyVolumes: false, reflections: false,
                            anyTextMesh, hasWindTrees, context, listItems, null, excludeMotionMeasured);
                    }

                    if (fallbackCount > 0)
                        ParticleSystemRenderer.PrepareBatchNative(context, s_FallbackSlotsScratch, fallbackCount);

                    visScan = 0;
                    for (int i = 0; i < fallbackCount; i++)
                    {
                        uint rawSlot = s_FallbackSlotsScratch[i];
                        while (visScan < visCountShadow && res.VisPtr[visScan] != rawSlot) visScan++;
                        if (visScan < visCountShadow) s_Sequence = seqBase + (long)visScan * SlotSeqStride;
                        var fb = RenderRegistry.Renderers.SlotAt((int)rawSlot);
                        if (fb is null || fb.m_Destroyed) continue;
                        fb.m_RenderedFrame = frameCount;
                        if (canSkinBatch && fb is SkinnedMeshRenderer fbSmr && fbSmr.NeedsSkinForCurrentPass)
                        {
                            skinBatch.Add(fbSmr);
                            continue;
                        }
                        try { fb.CollectDraws(context, listItems); }
                        catch (Exception e) { Debug.LogException(e, fb); }
                    }
                    s_Sequence = Math.Max(s_Sequence, res.NextSequence);

                    if (skinBatch.Count > 0)
                    {
                        try
                        {
                            if (skinBatch.Count >= 2)
                                SkinnedMeshRenderer.SkinBatch(CollectionsMarshal.AsSpan(skinBatch));
                            else
                                skinBatch[0].DrawGeometry(out _);
                            for (int i = 0; i < skinBatch.Count; i++)
                            {
                                var smr = skinBatch[i];
                                int smrSlot = smr.m_NativeRenderSlot;
                                if (smrSlot >= 0)
                                {
                                    // Preserve original visible-slot Sequence order for batched skins.
                                    for (int vk = 0; vk < visCountShadow; vk++)
                                    {
                                        if (res.VisPtr[vk] == (uint)smrSlot)
                                        {
                                            s_Sequence = seqBase + (long)vk * SlotSeqStride;
                                            break;
                                        }
                                    }
                                }
                                if (smrSlot >= 0 && TryPopulateSkinnedNativeDrawTableSlot(table, smrSlot, smr, stamp,
                                    isShadows: true, RenderWorldNative.PassModeSrpTagged, passTags, rangeLow, rangeHigh,
                                    useSortLayer, useQueue, useFrontToBack: false, backToFront: false,
                                    lightmaps: false, probes: false, proxyVolumes: false, reflections: false, context, null, excludeMotionMeasured))
                                    continue;
                                if (smrSlot >= 0)
                                {
                                    table.RemoveSkinnedSlot(smrSlot);
                                    RenderWorldNative.DrawTableSetSlot(table.TableId, (uint)smrSlot, stamp, RenderWorldNative.DrawSlotFallback, null, 0, 0,
                                        ReadOnlySpan<NativeDrawEntry>.Empty, false, rangeLow, rangeHigh, useQueue, ZeroDistKey, ref s_Sequence);
                                    table.Populated = true;
                                }
                                try { smr.CollectDraws(context, listItems); }
                                catch (Exception e) { Debug.LogException(e, smr); }
                            }
                            s_Sequence = Math.Max(s_Sequence, res.NextSequence);
                        }
                        finally
                        {
                            skinBatch.Clear();
                        }
                    }
                }
            }
            finally
            {
                s_CollectingList = prevCollecting;
                s_CollectingShadows = prevShadows;
                s_ShadowSlotCacheDepth--;
            }

            bool defaultSortingLayer = allLayers || (layers.lowerBound <= 0 && layers.upperBound >= 0);
            if (defaultSortingLayer)
            {
                var queuedList = data.Queued;
                for (int qIdx = 0; qIdx < queuedList.Count; qIdx++)
                {
                    var q = queuedList[qIdx];
                    if (q.Lighting.Cast == ShadowCastingMode.Off) continue;
                    if ((filtering.layerMask & (1 << q.Layer)) == 0) continue;
                    var qBounds = q.WorldBounds ?? WorldBounds(q.Mesh.bounds, q.Matrix);
                    if (!splitCull.Sees(in qBounds, q.Layer, true)) continue;
                    if ((filtering.renderingLayerMask & q.RenderingLayerMask) == 0) continue;
                    if (ProceduralMeshes.IsIndirectQuads(q))
                    {
                        if (q.Material != null && !OutsideList(q.Material, q.Material.QueueForDraw(), range, passTags)) ProceduralMeshes.RefusesIndirect(MeshTopology.Quads);
                        continue;
                    }
                    listItems.Add(QueuedItem(context, q));
                }
            }
            BatchCulling.CollectShadows(data, filtering, shadowLight, shadowSplit, passTags, listItems, ref s_Sequence, shadowFilter);
            for (int sIdx = 0; sIdx < Sources.Count; sIdx++)
            {
                var source = Sources[sIdx];
                if (source is CanvasSystem) continue;
                try { source.CollectCameraDraws(context, listItems); }
                catch (Exception e) { Debug.LogException(e); }
            }

            ReplayNativeMixedList(table, data, in drawing, range, passTags, listItems, scratch,
                isShadows: true, criteria, useSortLayer, useQueue, useFrontToBack: false, optimizeState, allowAutoInstancing, srpBatcherSetPass,
                PerObjectData.None, 0u, null, excludeMotionMeasured);
            return true;
        }
    }
}
