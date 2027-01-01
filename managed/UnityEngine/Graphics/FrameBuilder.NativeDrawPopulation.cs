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
        /// <summary>Attempts to emit a Built-in RP forward range (opaque `0..2500` or transparent
        /// `2501..5000`) directly through `unbound-world::draw_table` (ForwardBase + ForwardAdd +
        /// lightmaps/probes/reflections + direct Rust-to-Rust submission), interleaving any
        /// unsupported renderers (particles, sprites, trails, MPBs, canvases) via native mixed
        /// sorting and replay. Returns false if any camera-wide unsupported Built-in feature
        /// (shadowed additional lights, shadowmask/subtractive mixing, projectors, replacement
        /// shader, queued draws, or non-canvas custom draw sources) requires the full item-by-item
        /// path.</summary>
        static unsafe bool TryDrawBuiltinForwardRangeNative(
            Camera camera,
            CameraContext context,
            uint[] visibleSlots,
            int visibleCount,
            int rangeLow,
            int rangeHigh,
            bool screenShadows)
        {
            if (s_Queued.Count > 0 || Immediate.Queued.Count > 0 || Projector.s_Enabled.Count > 0) return false;
            if (!RenderWorldNative.HasDrawTable || s_ShadowSlotCacheDepth != 0 || GfxStream.HasPendingDrawState)
                return false;
            if (context.BuiltinVisibleLayoutEpoch != RenderRegistry.Renderers.SlotLayoutEpoch
                || !RenderRegistry.Renderers.EnsureNativeSynced())
                return false;
            if (camera.m_ReplacementShader != null || Trace.RenderDetailOn || s_ShadowmaskLight != null || SpriteMasking.HasActiveMasks)
                return false;
            bool hasActiveCanvasDraws = false;
            for (int si = 0; si < Sources.Count; si++)
            {
                if (Sources[si] is CanvasSystem cs)
                {
                    if (cs.HasActiveCameraDraws(context, rangeLow, rangeHigh, context.CullingMask))
                        hasActiveCanvasDraws = true;
                }
                else
                {
                    return false;
                }
            }
            if ((visibleCount <= 0 || visibleSlots == null) && !hasActiveCanvasDraws)
                return true;

            // Check Built-in ForwardLights eligibility (non-shadowed additional lights, no shadowmask/subtractive mixing).
            var main = ForwardLights.Main;
            if (BakedLighting.MixesShadowmask(main) || BakedLighting.MixesSubtractive(main)) return false;
            bool synthHeadlight = LightingGlobals.UseSceneHeadlight;
            bool synthStudioMain = !synthHeadlight && main == null && LightingGlobals.UsePrefabIsolationEnvironment;
            var extraLights = ForwardLights.Lights;
            int totalLights = ((main != null || synthHeadlight || synthStudioMain) ? 1 : 0) + extraLights.Count;
            if (s_NativeBuiltinLightsScratch.Length < totalLights)
                s_NativeBuiltinLightsScratch = new NativeBuiltinLight[Math.Max(totalLights, s_NativeBuiltinLightsScratch.Length * 2)];
            bool linear = QualitySettings.activeColorSpace == ColorSpace.Linear;
            int builtCount = 0;
            if (synthHeadlight)
            {
                s_NativeBuiltinLightsScratch[builtCount++] = BuildSyntheticDirectionalLight(
                    LightingGlobals.SceneHeadlightLightPos,
                    LightingGlobals.SceneHeadlightColor(linear),
                    linear);
            }
            else if (main != null)
            {
                // If main light has a restricted culling mask or probe occlusion channel, fallback handles per-layer/per-object scaling.
                if (main.cullingMask != -1 || main.bakingOutput.occlusionMaskChannel >= 0) return false;
                s_NativeBuiltinLightsScratch[builtCount++] = BuildNativeBuiltinLight(main, isMain: true, linear);
            }
            else if (synthStudioMain)
            {
                s_NativeBuiltinLightsScratch[builtCount++] = BuildSyntheticDirectionalLight(
                    LightingGlobals.PrefabIsolationStudioLightPos,
                    LightingGlobals.PrefabIsolationStudioLightColor(linear),
                    linear);
            }
            for (int i = 0; i < extraLights.Count; i++)
            {
                var l = extraLights[i];
                if (l == null) continue;
                if (l.shadows != LightShadows.None || BakedLighting.MixesShadowmask(l) || BakedLighting.MixesSubtractive(l) || l.bakingOutput.occlusionMaskChannel >= 0) return false;
                s_NativeBuiltinLightsScratch[builtCount++] = BuildNativeBuiltinLight(l, isMain: false, linear);
            }

            // Pre-collect active camera canvases only after Built-in eligibility succeeds so early
            // fallback returns cannot leave DrawItems retained in s_PreCollectedCanvasItems.
            bool preCollectedCanvas = false;
            var preCanvasItems = s_PreCollectedCanvasItems;
            preCanvasItems.Clear();
            if (hasActiveCanvasDraws)
            {
                preCollectedCanvas = true;
                long seqBeforeCanvas = s_Sequence;
                for (int si = 0; si < Sources.Count; si++)
                {
                    if (Sources[si] is CanvasSystem cs)
                    {
                        try { cs.CollectCameraDraws(context, preCanvasItems, rangeLow, rangeHigh, context.CullingMask); }
                        catch (Exception e) { Debug.LogException(e); }
                    }
                }
                s_Sequence = seqBeforeCanvas;
                int write = 0;
                var preSpan = CollectionsMarshal.AsSpan(preCanvasItems);
                for (int ci = 0; ci < preSpan.Length; ci++)
                {
                    ref readonly var it = ref preSpan[ci];
                    if (it.Queue >= rangeLow && it.Queue <= rangeHigh)
                    {
                        if (write != ci) preCanvasItems[write] = it;
                        write++;
                    }
                }
                if (write < preCanvasItems.Count)
                    preCanvasItems.RemoveRange(write, preCanvasItems.Count - write);
                hasActiveCanvasDraws = write > 0;
            }
            if ((visibleCount <= 0 || visibleSlots == null) && !hasActiveCanvasDraws)
            {
                preCanvasItems.Clear();
                return true;
            }
            if (s_GammaImgui) GammaImgui(false);

            bool reflections = ReflectionProbe.HasEnabledProbes;
            uint lightingProfileMask = 1u | 2u | 4u | (reflections ? 8u : 0u);
            var table = AcquireNativeDrawTable(isShadows: false, RenderWorldNative.PassModeBuiltinForward, useSortLayer: true, lightingProfileMask, null);

            s_ShadowSlotCacheDepth++;
            var probeSnapshot = reflections ? ReflectionProbe.PinSnapshot() : default;
            uint globalKwBits = DrawKeywordTracker.Capture().GlobalBits;
            var globalKws = Shader.s_GlobalKeywords;
            if (globalKws.Count > 0)
            {
                if (globalKws.Contains("SHADOWS_SCREEN")) globalKwBits |= 1u << 7;
                if (globalKws.Contains("VERTEXLIGHT_ON")) globalKwBits |= 1u << 8;
                if (globalKws.Contains("POINT")) globalKwBits |= 1u << 16;
                if (globalKws.Contains("SPOT")) globalKwBits |= 1u << 17;
                if (globalKws.Contains("DIRECTIONAL")) globalKwBits |= 1u << 18;
                if (globalKws.Contains("POINT_COOKIE")) globalKwBits |= 1u << 19;
                if (globalKws.Contains("DIRECTIONAL_COOKIE")) globalKwBits |= 1u << 20;
            }
            var dispatch = rangeHigh <= 2500 ? RenderDispatchContext.BuiltinForwardOpaque : RenderDispatchContext.Unknown;
            try
            {
                Unbound.Runtime.Jobs.JobSystem.SyncTransformJobs();
                EnsureNativeSortingGroupsSynced();
                SyncNativeDrawStringIds(PerObjectData.Lightmaps | PerObjectData.LightProbe | PerObjectData.OcclusionProbe | PerObjectData.ReflectionProbes, isBuiltinForward: true);

                var ambientProbe = synthHeadlight
                    ? LightingGlobals.SceneHeadlightAmbientProbe
                    : LightingGlobals.UsePrefabIsolationEnvironment
                        ? LightingGlobals.PrefabIsolationAmbientProbe
                        : RenderSettings.ambientProbe;
                ambientProbe.ShaderConstants(
                    out s_AmbientShScratch[0], out s_AmbientShScratch[1], out s_AmbientShScratch[2],
                    out s_AmbientShScratch[3], out s_AmbientShScratch[4], out s_AmbientShScratch[5],
                    out s_AmbientShScratch[6]);
                RenderWorldNative.DrawTableSetBuiltinLights(
                    QualitySettings.pixelLightCount,
                    screenShadows,
                    s_AmbientShScratch,
                    s_NativeBuiltinLightsScratch.AsSpan(0, builtCount));

                bool anyTextMesh = TextMesh.HasAnyLive;
                uint stamp = BeginNativeDrawTablePass(table, isShadows: false, RenderWorldNative.PassModeBuiltinForward,
                    useSortLayer: true, lightingProfileMask, anyTextMesh, null);
                byte axisMode = context.Metric == DistanceMetric.Perspective ? (byte)0 : (byte)1;
                Vector3 camAxis = context.Metric == DistanceMetric.CustomAxis ? context.Axis : context.Forward;
                bool canDirectEmit = !hasActiveCanvasDraws;
                bool inlineDirectSubmit = canDirectEmit && GfxStream.CanDirectSubmitNative && !GfxStream.Pending;

                uint builtinSortCriteria = BuiltinCameraSortCriteria(camera.opaqueSortMode);
                bool hasScissor = GfxStream.TryGetScissor(out var activeScissor);
                var vp = new NativeVisibleEmitParams
                {
                    SequenceStart = s_Sequence,
                    Stamp = stamp,
                    LayerMask = (uint)context.CullingMask,
                    RenderingLayerMask = uint.MaxValue,
                    RangeLow = rangeLow,
                    RangeHigh = rangeHigh,
                    SortingCriteria = builtinSortCriteria,
                    PerObjectData = (uint)(PerObjectData.Lightmaps | PerObjectData.LightProbe | PerObjectData.OcclusionProbe | PerObjectData.ReflectionProbes),
                    GlobalKeywordBits = globalKwBits,
                    DefaultRenderingLayerMask = 0u,
                    RenderingLayerStrId = 0u,
                    CamPos = context.Position,
                    CamAxis = camAxis,
                    SortingLayerMin = short.MinValue,
                    SortingLayerMax = short.MaxValue,
                    AllSortingLayers = 1,
                    ExcludeMotionObject = 0,
                    UseQueue = 1,
                    UseFrontToBack = 0,
                    OptimizeState = 0,
                    AllowAutoInstancing = 0,
                    SrpBatcherSetPass = 0,
                    CanDirectEmit = canDirectEmit ? (byte)1 : (byte)0,
                    AxisMode = axisMode,
                    TransformMeasured = Compat.TransformLocalPoseMatrixMeasured ? (byte)1 : (byte)0,
                    BoundsMeasured = Compat.BoundsTransformMeasured ? (byte)1 : (byte)0,
                    PassMode = RenderWorldNative.PassModeBuiltinForward,
                    DirectSubmit = inlineDirectSubmit ? (byte)1 : (byte)0,
                    StripSlotBits = 1,
                    HasScissor = hasScissor ? (byte)1 : (byte)0,
                    Scissor = activeScissor,
                };

                long seqBase = s_Sequence;
                const long SlotSeqStride = 1L << 16;
                RenderWorldNative.DrawTableCollectAndEmitVisible(table.TableId, visibleSlots ?? Array.Empty<uint>(), Math.Max(0, visibleCount), in vp, out var res);
                s_Sequence = res.NextSequence;
                if (res.EmittedDirect != 0)
                {
                    EmitNativeDirectResult(table, null, in res, setPassTags: false);
                    return true;
                }

                int uncachedCount = (int)res.UncachedCount;
                int fallbackCount = (int)res.FallbackCount;
                if (uncachedCount == 0 && fallbackCount == 0 && !hasActiveCanvasDraws && res.NativeKeyCount == 0)
                    return true;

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

                // Batch-skin any uncached SkinnedMeshRenderers needing skinning before populating native slots.
                if (uncachedCount > 0)
                    BatchSkinSlotArray(s_UncachedSlotsScratch, uncachedCount);

                bool hasWindTrees = SpeedTreeWindSystem.HasWindTrees;
                int extraFbCount = 0;
                int visScan = 0;
                for (int i = 0; i < uncachedCount; i++)
                {
                    uint rawSlot = s_UncachedSlotsScratch[i];
                    while (visScan < visibleCount && (visibleSlots[visScan] & RenderWorldNative.SlotMask) != rawSlot) visScan++;
                    if (visScan < visibleCount) s_Sequence = seqBase + (long)visScan * SlotSeqStride;
                    int slot = (int)rawSlot;
                    var r = RenderRegistry.Renderers.SlotAt(slot);
                    if (r is null || r.m_Destroyed)
                    {
                        table.ClearMeshSlot(slot);
                        RenderWorldNative.DrawTableSetSlot(table.TableId, (uint)slot, stamp, RenderWorldNative.DrawSlotSkip, null, 0, 0,
                            ReadOnlySpan<NativeDrawEntry>.Empty, false, rangeLow, rangeHigh, true, ZeroDistKey, ref s_Sequence);
                        continue;
                    }
                    if (!TryPopulateBuiltinNativeSlot(table, slot, r, stamp, rangeLow, rangeHigh, reflections, anyTextMesh, hasWindTrees, context))
                    {
                        table.ClearMeshSlot(slot);
                        uint fbMinEnc = 0u;
                        int fbMaxEnc = 0;
                        if (TryGetFallbackQueueRange(table, r, RenderWorldNative.PassModeBuiltinForward, null, out int fbMinQ, out int fbMaxQ, out bool fbSkip))
                        {
                            if (fbSkip)
                            {
                                RenderWorldNative.DrawTableSetSlot(table.TableId, (uint)slot, stamp, RenderWorldNative.DrawSlotSkip, null, 0, 0,
                                    ReadOnlySpan<NativeDrawEntry>.Empty, false, rangeLow, rangeHigh, true, ZeroDistKey, ref s_Sequence);
                                table.Populated = true;
                                continue;
                            }
                            fbMinEnc = (uint)(fbMinQ + 1);
                            fbMaxEnc = fbMaxQ + 1;
                        }
                        RenderWorldNative.DrawTableSetSlot(table.TableId, (uint)slot, stamp, RenderWorldNative.DrawSlotFallback, null, fbMinEnc, fbMaxEnc,
                            ReadOnlySpan<NativeDrawEntry>.Empty, false, rangeLow, rangeHigh, true, ZeroDistKey, ref s_Sequence);
                        table.Populated = true;
                        if (fbMaxEnc == 0 || (fbMinQ <= rangeHigh && fbMaxQ >= rangeLow))
                        {
                            if (extraFbCount >= s_BuiltinExtraFallbackSlots.Length)
                                Array.Resize(ref s_BuiltinExtraFallbackSlots, Math.Max(extraFbCount + 1, s_BuiltinExtraFallbackSlots.Length * 2));
                            s_BuiltinExtraFallbackSlots[extraFbCount++] = rawSlot;
                        }
                    }
                }

                s_BuiltinFallbackItems.Clear();
                if (fallbackCount > 0 || extraFbCount > 0)
                {
                    if (fallbackCount > 0)
                        ParticleSystemRenderer.PrepareBatchNative(context, s_FallbackSlotsScratch, fallbackCount);
                    if (extraFbCount > 0)
                        ParticleSystemRenderer.PrepareBatchNative(context, s_BuiltinExtraFallbackSlots, extraFbCount);
                    if (fallbackCount > 0)
                    {
                        visScan = 0;
                        for (int i = 0; i < fallbackCount; i++)
                        {
                            uint rawSlot = s_FallbackSlotsScratch[i];
                            while (visScan < visibleCount && (visibleSlots[visScan] & RenderWorldNative.SlotMask) != rawSlot) visScan++;
                            if (visScan < visibleCount) s_Sequence = seqBase + (long)visScan * SlotSeqStride;
                            var fb = RenderRegistry.Renderers.SlotAt((int)rawSlot);
                            if (fb is null || fb.m_Destroyed) continue;
                            try { fb.CollectDraws(context, s_BuiltinFallbackItems); }
                            catch (Exception e) { Debug.LogException(e, fb); }
                        }
                    }
                    if (extraFbCount > 0)
                    {
                        visScan = 0;
                        for (int i = 0; i < extraFbCount; i++)
                        {
                            uint rawSlot = s_BuiltinExtraFallbackSlots[i];
                            while (visScan < visibleCount && (visibleSlots[visScan] & RenderWorldNative.SlotMask) != rawSlot) visScan++;
                            if (visScan < visibleCount) s_Sequence = seqBase + (long)visScan * SlotSeqStride;
                            var fb = RenderRegistry.Renderers.SlotAt((int)rawSlot);
                            if (fb is null || fb.m_Destroyed) continue;
                            try { fb.CollectDraws(context, s_BuiltinFallbackItems); }
                            catch (Exception e) { Debug.LogException(e, fb); }
                        }
                    }
                }

                s_Sequence = Math.Max(s_Sequence, res.NextSequence);
                if (hasActiveCanvasDraws)
                {
                    if (preCollectedCanvas)
                    {
                        for (int ci = 0; ci < preCanvasItems.Count; ci++)
                        {
                            var item = preCanvasItems[ci];
                            item.Sequence = NextSequence();
                            s_BuiltinFallbackItems.Add(item);
                        }
                        preCanvasItems.Clear();
                    }
                    else
                    {
                        for (int si = 0; si < Sources.Count; si++)
                        {
                            if (Sources[si] is CanvasSystem cs)
                            {
                                try { cs.CollectCameraDraws(context, s_BuiltinFallbackItems, rangeLow, rangeHigh, context.CullingMask); }
                                catch (Exception e) { Debug.LogException(e); }
                            }
                        }
                    }
                }

                // Build NativeSortKeys for in-range fallback items and pre-sync their materials before replay.
                int fbKeyCount = 0;
                int fbLevelCount = 0;
                var fbSpan = CollectionsMarshal.AsSpan(s_BuiltinFallbackItems);
                if (fbSpan.Length > 0)
                {
                    if (s_FallbackKeysScratch.Length < fbSpan.Length)
                        s_FallbackKeysScratch = new NativeSortKey[Math.Max(fbSpan.Length, s_FallbackKeysScratch.Length * 2)];
                    if (s_BuiltinFallbackMatHandles.Length < fbSpan.Length)
                        Array.Resize(ref s_BuiltinFallbackMatHandles, Math.Max(fbSpan.Length, s_BuiltinFallbackMatHandles.Length * 2));
                    for (int i = 0; i < fbSpan.Length; i++)
                    {
                        ref readonly var it = ref fbSpan[i];
                        if (it.Queue < rangeLow || it.Queue > rangeHigh) continue;
                        s_BuiltinFallbackMatHandles[i] = it.Material.Sync(profileDraw: false);
                        uint glStart = 0u;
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
                        int shaderId = it.Material?.shader != null ? it.Material.shader.GetInstanceID() : 0;
                        int matId = it.Material != null ? it.Material.GetInstanceID() : 0;
                        ushort sortFlags = HasGrabPassForSort(it.Material) ? RenderWorldNative.SortKeyFlagGrabPass : (ushort)0;
                        s_FallbackKeysScratch[fbKeyCount++] = new NativeSortKey
                        {
                            StateMat = (uint)matId ^ 0x80000000u,
                            Mesh = it.Mesh,
                            Sequence = it.Sequence,
                            ShaderId = (uint)shaderId ^ 0x80000000u,
                            SubmeshOrIndexStart = it.StaticBatchIndexCount > 0 ? it.StaticBatchIndexStart : (uint)it.Submesh,
                            Index = ~i,
                            SortingLayer = it.SortingLayer,
                            SortingOrder = it.SortingOrder,
                            Queue = it.Queue,
                            Distance = it.Distance,
                            GroupLevelStart = glStart,
                            GroupLevelCount = glCount,
                            SortFlags = sortFlags,
                            MaterialInstanceId = TransparentTieBreakId(in it),
                        };
                    }
                }

                SyncNativeDrawStringIds(PerObjectData.Lightmaps | PerObjectData.LightProbe | PerObjectData.OcclusionProbe | PerObjectData.ReflectionProbes, isBuiltinForward: true);
                uint mixStreamEpoch = GfxStream.CurrentStreamEpoch;
                var ep = new NativeShadowEmitParams
                {
                    SequenceStart = s_Sequence,
                    Stamp = stamp,
                    RangeLow = rangeLow,
                    RangeHigh = rangeHigh,
                    SortingCriteria = builtinSortCriteria,
                    PerObjectData = vp.PerObjectData,
                    GlobalKeywordBits = globalKwBits,
                    UseQueue = 1,
                    CanDirectEmit = 1,
                    PassMode = RenderWorldNative.PassModeBuiltinForward,
                    DirectSubmit = (fbKeyCount == 0 && GfxStream.CanDirectSubmitNative && !GfxStream.Pending) ? (byte)1 : (byte)0,
                    AllSortingLayers = 1,
                    IsShadows = 0,
                    HasScissor = hasScissor ? (byte)1 : (byte)0,
                    Scissor = activeScissor,
                };
                RenderWorldNative.DrawTableSortAndEmitMixed(
                    table.TableId,
                    in ep,
                    s_FallbackKeysScratch.AsSpan(0, fbKeyCount),
                    out res,
                    s_FallbackGroupLevelsScratch.AsSpan(0, fbLevelCount));
                if (res.SegmentCount == 0) return true;
                if (fbKeyCount == 0 && res.SegmentCount == 1 && res.SegmentsPtr[0].FallbackIndex < 0)
                {
                    EmitNativeDirectResult(table, null, in res, setPassTags: false);
                    return true;
                }

                long attachedFlushCount = -1;
                bool canDirectSubmit = GfxStream.CanDirectSubmitNative;
                int segCount = (int)res.SegmentCount;
                for (int si = 0; si < segCount; si++)
                {
                    ref readonly var seg = ref res.SegmentsPtr[si];
                    if (seg.FallbackIndex < 0)
                    {
                        if (s_GammaImgui) GammaImgui(false);
                        if (GfxStream.CurrentStreamEpoch != mixStreamEpoch)
                        {
                            mixStreamEpoch = GfxStream.CurrentStreamEpoch;
                            attachedFlushCount = -1;
                            SyncNativeDrawStringIds(PerObjectData.Lightmaps | PerObjectData.LightProbe | PerObjectData.OcclusionProbe | PerObjectData.ReflectionProbes, isBuiltinForward: true);
                            ep.SortingCriteria = builtinSortCriteria | RenderWorldNative.SortFlagSkipSort;
                            ep.DirectSubmit = 0;
                            RenderWorldNative.DrawTableSortAndEmitMixed(table.TableId, in ep, ReadOnlySpan<NativeSortKey>.Empty, out res);
                            seg = ref res.SegmentsPtr[si];
                        }
                        if (ShouldDirectSubmitSegment(canDirectSubmit, GfxStream.Pending, seg.ByteLen))
                        {
                            GfxStream.Flush();
                            if (RenderWorldNative.DrawTableSubmitSegment(table.TableId, (uint)si))
                                GfxStream.RecordDirectNativeDraws((int)seg.DrawCommands);
                            else
                            {
                                bool attachHandles = attachedFlushCount != GfxStream.FlushCount;
                                GfxStream.AppendNativeDrawBytes(
                                    res.StreamBytesPtr + seg.ByteOffset, (int)seg.ByteLen, (int)seg.DrawCommands,
                                    attachHandles ? res.UsedMaterialsPtr : null, attachHandles ? (int)res.UsedMaterialsCount : 0,
                                    attachHandles ? res.UsedMeshesPtr : null, attachHandles ? (int)res.UsedMeshesCount : 0);
                                attachedFlushCount = GfxStream.FlushCount;
                            }
                        }
                        else
                        {
                            bool attachHandles = attachedFlushCount != GfxStream.FlushCount;
                            GfxStream.AppendNativeDrawBytes(
                                res.StreamBytesPtr + seg.ByteOffset, (int)seg.ByteLen, (int)seg.DrawCommands,
                                attachHandles ? res.UsedMaterialsPtr : null, attachHandles ? (int)res.UsedMaterialsCount : 0,
                                attachHandles ? res.UsedMeshesPtr : null, attachHandles ? (int)res.UsedMeshesCount : 0);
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
                        if (si + 1 < segCount
                            && TryEmitBuiltinMixedSpriteBatch(fbSpan, res.SegmentsPtr, s_BuiltinFallbackMatHandles, si, segCount, dispatch, out int spriteConsumed))
                        {
                            si += spriteConsumed - 1;
                            continue;
                        }
                        int fi = seg.FallbackIndex;
                        EmitItemWithHandle(in fbSpan[fi], s_BuiltinFallbackMatHandles[fi], dispatch);
                    }
                }
                int usedSlots = (int)res.UsedMatSlotsCount;
                for (int u = 0; u < usedSlots; u++)
                {
                    ref readonly var cm = ref table.Materials[res.UsedMatSlotsPtr[u]];
                    var dm = cm.DrawnMaterial ?? cm.Material;
                    if (dm != null && dm.m_Handle == cm.Handle)
                        dm.MarkProfilerDrawEmitted();
                }
                return true;
            }
            finally
            {
                if (s_GammaImgui) GammaImgui(false);
                s_BuiltinFallbackItems.Clear();
                preCanvasItems.Clear();
                if (reflections) probeSnapshot.Dispose();
                s_ShadowSlotCacheDepth--;
            }
        }

        static void BatchSkinSlotArray(uint[] slots, int count)
        {
            s_BuiltinSkinBatch.Clear();
            for (int i = 0; i < count; i++)
            {
                var r = RenderRegistry.Renderers.SlotAt((int)(slots[i] & RenderWorldNative.SlotMask));
                if (r is SkinnedMeshRenderer smr && !smr.m_Destroyed && smr.NeedsSkinForCurrentPass)
                    s_BuiltinSkinBatch.Add(smr);
            }
            if (s_BuiltinSkinBatch.Count == 0) return;
            try
            {
                if (SkinningNative.HasBatch && s_BuiltinSkinBatch.Count >= 2)
                    SkinnedMeshRenderer.SkinBatch(CollectionsMarshal.AsSpan(s_BuiltinSkinBatch));
                else
                {
                    for (int i = 0; i < s_BuiltinSkinBatch.Count; i++)
                        s_BuiltinSkinBatch[i].DrawGeometry(out _);
                }
            }
            finally
            {
                s_BuiltinSkinBatch.Clear();
            }
        }

        /// <summary>Attempts to emit Built-in RP <c>CameraDepth</c> (opaque lit <c>ShadowCaster</c>
        /// passes) directly through <c>unbound-world::draw_table</c> using <see cref="RenderWorldNative.PassModeExplicit"/>.</summary>
        static unsafe bool TryDrawBuiltinCameraDepthNative(Camera camera, CameraContext context)
        {
            if (s_Queued.Count > 0 || Immediate.Queued.Count > 0 || Projector.s_Enabled.Count > 0) return false;
            if (!RenderWorldNative.HasDrawTable || s_ShadowSlotCacheDepth != 0 || GfxStream.HasPendingDrawState)
                return false;
            if (camera.m_ReplacementShader != null || Trace.RenderDetailOn) return false;
            if (context.BuiltinVisibleCount < 0 || context.BuiltinVisibleLayoutEpoch != RenderRegistry.Renderers.SlotLayoutEpoch
                || !RenderRegistry.Renderers.EnsureNativeSynced())
                return false;
            for (int si = 0; si < Sources.Count; si++)
            {
                if (Sources[si] is not CanvasSystem) return false;
            }
            if (context.BuiltinVisibleCount == 0 || context.BuiltinVisibleSlots == null)
                return true;

            var table = AcquireNativeDrawTable(isShadows: false, RenderWorldNative.PassModeExplicit, useSortLayer: true, 0u, null);
            s_ShadowSlotCacheDepth++;
            try
            {
                Unbound.Runtime.Jobs.JobSystem.SyncTransformJobs();
                EnsureNativeSortingGroupsSynced();
                SyncNativeDrawStringIds(PerObjectData.None, isBuiltinForward: false);

                bool anyTextMesh = TextMesh.HasAnyLive;
                uint stamp = BeginNativeDrawTablePass(table, isShadows: false, RenderWorldNative.PassModeExplicit,
                    useSortLayer: true, 0u, anyTextMesh, null);
                byte axisMode = context.Metric == DistanceMetric.Perspective ? (byte)0 : (byte)1;
                Vector3 camAxis = context.Metric == DistanceMetric.CustomAxis ? context.Axis : context.Forward;
                uint builtinSortCriteria = BuiltinCameraSortCriteria(camera.opaqueSortMode);
                bool hasScissor = GfxStream.TryGetScissor(out var activeScissor);
                bool inlineDirectSubmit = GfxStream.CanDirectSubmitNative && !GfxStream.Pending;
                var vp = new NativeVisibleEmitParams
                {
                    SequenceStart = s_Sequence,
                    Stamp = stamp,
                    LayerMask = (uint)context.CullingMask,
                    RenderingLayerMask = uint.MaxValue,
                    RangeLow = int.MinValue,
                    RangeHigh = 2500,
                    SortingCriteria = builtinSortCriteria,
                    PerObjectData = 0u,
                    GlobalKeywordBits = 0u,
                    DefaultRenderingLayerMask = 0u,
                    RenderingLayerStrId = 0u,
                    CamPos = context.Position,
                    CamAxis = camAxis,
                    SortingLayerMin = short.MinValue,
                    SortingLayerMax = short.MaxValue,
                    AllSortingLayers = 1,
                    ExcludeMotionObject = 0,
                    UseQueue = 1,
                    UseFrontToBack = 0,
                    OptimizeState = 0,
                    AllowAutoInstancing = 0,
                    SrpBatcherSetPass = 0,
                    CanDirectEmit = 1,
                    AxisMode = axisMode,
                    TransformMeasured = Compat.TransformLocalPoseMatrixMeasured ? (byte)1 : (byte)0,
                    BoundsMeasured = Compat.BoundsTransformMeasured ? (byte)1 : (byte)0,
                    PassMode = RenderWorldNative.PassModeExplicit,
                    DirectSubmit = inlineDirectSubmit ? (byte)1 : (byte)0,
                    StripSlotBits = 1,
                    HasScissor = hasScissor ? (byte)1 : (byte)0,
                    Scissor = activeScissor,
                };

                long seqBase = s_Sequence;
                const long SlotSeqStride = 1L << 16;
                int visibleCount = context.BuiltinVisibleCount;
                var visibleSlots = context.BuiltinVisibleSlots;
                RenderWorldNative.DrawTableCollectAndEmitVisible(table.TableId, visibleSlots, visibleCount, in vp, out var res);
                s_Sequence = res.NextSequence;
                if (res.EmittedDirect != 0)
                {
                    EmitNativeDirectResult(table, null, in res, setPassTags: false);
                    return true;
                }

                int uncachedCount = (int)res.UncachedCount;
                int fallbackCount = (int)res.FallbackCount;
                if (uncachedCount == 0 && fallbackCount == 0 && res.NativeKeyCount == 0)
                    return true;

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
                int extraFbCount = 0;
                int visScan = 0;
                for (int i = 0; i < uncachedCount; i++)
                {
                    uint rawSlot = s_UncachedSlotsScratch[i];
                    while (visScan < visibleCount && (visibleSlots[visScan] & RenderWorldNative.SlotMask) != rawSlot) visScan++;
                    if (visScan < visibleCount) s_Sequence = seqBase + (long)visScan * SlotSeqStride;
                    int slot = (int)rawSlot;
                    var r = RenderRegistry.Renderers.SlotAt(slot);
                    if (r is null || r.m_Destroyed)
                    {
                        table.ClearMeshSlot(slot);
                        RenderWorldNative.DrawTableSetSlot(table.TableId, (uint)slot, stamp, RenderWorldNative.DrawSlotSkip, null, 0, 0,
                            ReadOnlySpan<NativeDrawEntry>.Empty, false, int.MinValue, 2500, true, ZeroDistKey, ref s_Sequence);
                        continue;
                    }
                    if (!TryPopulateBuiltinShadowNativeSlot(table, slot, r, stamp, isShadows: false, int.MinValue, 2500, anyTextMesh, hasWindTrees, context))
                    {
                        table.ClearMeshSlot(slot);
                        uint fbMinEnc = 0u;
                        int fbMaxEnc = 0;
                        if (TryGetFallbackQueueRange(table, r, RenderWorldNative.PassModeExplicit, null, out int fbMinQ, out int fbMaxQ, out bool fbSkip))
                        {
                            if (fbSkip)
                            {
                                RenderWorldNative.DrawTableSetSlot(table.TableId, (uint)slot, stamp, RenderWorldNative.DrawSlotSkip, null, 0, 0,
                                    ReadOnlySpan<NativeDrawEntry>.Empty, false, int.MinValue, 2500, true, ZeroDistKey, ref s_Sequence);
                                table.Populated = true;
                                continue;
                            }
                            fbMinEnc = (uint)(fbMinQ + 1);
                            fbMaxEnc = fbMaxQ + 1;
                        }
                        RenderWorldNative.DrawTableSetSlot(table.TableId, (uint)slot, stamp, RenderWorldNative.DrawSlotFallback, null, fbMinEnc, fbMaxEnc,
                            ReadOnlySpan<NativeDrawEntry>.Empty, false, int.MinValue, 2500, true, ZeroDistKey, ref s_Sequence);
                        table.Populated = true;
                        if (fbMaxEnc == 0 || (fbMinQ <= 2500 && fbMaxQ >= int.MinValue))
                        {
                            if (extraFbCount >= s_BuiltinExtraFallbackSlots.Length)
                                Array.Resize(ref s_BuiltinExtraFallbackSlots, Math.Max(extraFbCount + 1, s_BuiltinExtraFallbackSlots.Length * 2));
                            s_BuiltinExtraFallbackSlots[extraFbCount++] = rawSlot;
                        }
                    }
                }
                s_Sequence = Math.Max(s_Sequence, res.NextSequence);

                // Emit native depth draws first, then any rare fallback opaque lit renderers (Terrain/MPB).
                var ep = new NativeShadowEmitParams
                {
                    SequenceStart = s_Sequence,
                    Stamp = stamp,
                    RangeLow = int.MinValue,
                    RangeHigh = 2500,
                    SortingCriteria = builtinSortCriteria,
                    PerObjectData = 0u,
                    GlobalKeywordBits = 0u,
                    DefaultRenderingLayerMask = 0u,
                    RenderingLayerStrId = 0u,
                    UseQueue = 1,
                    CanDirectEmit = 1,
                    PassMode = RenderWorldNative.PassModeExplicit,
                    DirectSubmit = (fallbackCount == 0 && extraFbCount == 0 && GfxStream.CanDirectSubmitNative && !GfxStream.Pending) ? (byte)1 : (byte)0,
                    AllSortingLayers = 1,
                    IsShadows = 0,
                    HasScissor = hasScissor ? (byte)1 : (byte)0,
                    Scissor = activeScissor,
                };
                RenderWorldNative.DrawTableSortAndEmitMixed(table.TableId, in ep, ReadOnlySpan<NativeSortKey>.Empty, out res);
                EmitNativeDirectResult(table, null, in res, setPassTags: false);

                if (fallbackCount > 0 || extraFbCount > 0)
                {
                    s_BuiltinFallbackItems.Clear();
                    for (int i = 0; i < fallbackCount; i++)
                    {
                        var fb = RenderRegistry.Renderers.SlotAt((int)s_FallbackSlotsScratch[i]);
                        if (fb is null || fb.m_Destroyed) continue;
                        try { fb.CollectDraws(context, s_BuiltinFallbackItems); }
                        catch (Exception e) { Debug.LogException(e, fb); }
                    }
                    for (int i = 0; i < extraFbCount; i++)
                    {
                        var fb = RenderRegistry.Renderers.SlotAt((int)s_BuiltinExtraFallbackSlots[i]);
                        if (fb is null || fb.m_Destroyed) continue;
                        try { fb.CollectDraws(context, s_BuiltinFallbackItems); }
                        catch (Exception e) { Debug.LogException(e, fb); }
                    }
                    EmitBuiltinDepthFallbackItems(s_BuiltinFallbackItems);
                    s_BuiltinFallbackItems.Clear();
                }
                return true;
            }
            finally
            {
                s_BuiltinFallbackItems.Clear();
                s_ShadowSlotCacheDepth--;
            }
        }

        static void EmitBuiltinDepthFallbackItems(List<DrawItem> list)
        {
            var items = CollectionsMarshal.AsSpan(list);
            Material lastSourceMat = null;
            Material lastDrawnMat = null;
            ulong lastDrawnHandle = 0;
            int lastPass = -1;
            bool lastHasPass = false;
            for (int i = 0; i < items.Length; i++)
            {
                ref readonly var item = ref items[i];
                if (item.Queue > 2500 || !IsLit(item)) continue;
                var srcMat = item.Material;
                Material material;
                ulong matHandle;
                int pass;
                if (ReferenceEquals(srcMat, lastSourceMat))
                {
                    if (!lastHasPass) continue;
                    material = lastDrawnMat;
                    matHandle = lastDrawnHandle;
                    pass = lastPass;
                }
                else
                {
                    lastSourceMat = srcMat;
                    lastHasPass = ShadowCaster(srcMat, out material, out pass);
                    if (!lastHasPass)
                    {
                        lastDrawnMat = null;
                        lastDrawnHandle = 0;
                        lastPass = -1;
                        continue;
                    }
                    lastDrawnMat = material;
                    lastDrawnHandle = matHandle = material.Sync();
                    lastPass = pass;
                }
                if (ReferenceEquals(material, srcMat))
                    EmitDraw(in item, matHandle, pass, false, false, dispatch: RenderDispatchContext.NoSpriteMasking, reflectionProbes: false);
                else
                {
                    var draw = item;
                    draw.Material = material;
                    EmitDraw(in draw, matHandle, pass, false, false, dispatch: RenderDispatchContext.NoSpriteMasking, reflectionProbes: false);
                }
            }
        }

        /// <summary>Attempts to emit Built-in RP shadow casters (<see cref="DrawCasters"/>) for a
        /// directional cascade, spot light, or point cube face directly through
        /// <c>unbound-world::draw_table</c> using <see cref="RenderWorldNative.PassModeExplicit"/>.</summary>
        static unsafe bool TryDrawBuiltinCastersNative(
            CameraContext context,
            uint[] casterSlots,
            int casterCount,
            int casterLayoutEpoch,
            in ShadowSplitData split)
        {
            if (casterCount <= 0 || casterSlots == null) return true;
            if (!RenderWorldNative.HasDrawTable || s_ShadowSlotCacheDepth != 0 || GfxStream.HasPendingDrawState || Trace.RenderDetailOn)
                return false;
            if (casterLayoutEpoch != RenderRegistry.Renderers.SlotLayoutEpoch
                || !RenderRegistry.Renderers.EnsureNativeSynced())
                return false;

            var table = AcquireNativeDrawTable(isShadows: true, RenderWorldNative.PassModeExplicit, useSortLayer: false, 0u, null);
            s_ShadowSlotCacheDepth++;
            try
            {
                Unbound.Runtime.Jobs.JobSystem.SyncTransformJobs();
                SyncNativeDrawStringIds(PerObjectData.None, isBuiltinForward: false);

                bool anyTextMesh = TextMesh.HasAnyLive;
                uint stamp = BeginNativeDrawTablePass(table, isShadows: true, RenderWorldNative.PassModeExplicit,
                    useSortLayer: false, 0u, anyTextMesh, null);

                int planeCount = Math.Min(split.cullingPlaneCount, 10);
                NativePlane* planeBuf = stackalloc NativePlane[10];
                for (int p = 0; p < planeCount; p++)
                {
                    var pl = split.GetCullingPlane(p);
                    planeBuf[p] = new NativePlane { Nx = pl.normal.x, Ny = pl.normal.y, Nz = pl.normal.z, Distance = pl.distance };
                }

                bool hasScissor = GfxStream.TryGetScissor(out var activeScissor);
                bool inlineDirectSubmit = GfxStream.CanDirectSubmitNative && !GfxStream.Pending;
                var vp = new NativeVisibleEmitParams
                {
                    SequenceStart = s_Sequence,
                    Stamp = stamp,
                    LayerMask = uint.MaxValue,
                    RenderingLayerMask = uint.MaxValue,
                    RangeLow = int.MinValue,
                    RangeHigh = int.MaxValue,
                    SortingCriteria = 0u, // SORT_CRITERIA_NONE: preserve caster order
                    PerObjectData = 0u,
                    GlobalKeywordBits = 0u,
                    DefaultRenderingLayerMask = 0u,
                    RenderingLayerStrId = 0u,
                    SortingLayerMin = short.MinValue,
                    SortingLayerMax = short.MaxValue,
                    AllSortingLayers = 1,
                    ExcludeMotionObject = 0,
                    UseQueue = 0,
                    UseFrontToBack = 0,
                    OptimizeState = 0,
                    AllowAutoInstancing = 0,
                    SrpBatcherSetPass = 0,
                    CanDirectEmit = 1,
                    AxisMode = 0,
                    TransformMeasured = Compat.TransformLocalPoseMatrixMeasured ? (byte)1 : (byte)0,
                    BoundsMeasured = Compat.BoundsTransformMeasured ? (byte)1 : (byte)0,
                    PassMode = RenderWorldNative.PassModeExplicit,
                    DirectSubmit = inlineDirectSubmit ? (byte)1 : (byte)0,
                    StripSlotBits = 1,
                    HasScissor = hasScissor ? (byte)1 : (byte)0,
                    IncludeShadowsOnly = 1,
                    CullPlaneCount = (byte)planeCount,
                    Scissor = activeScissor,
                    CullPlanes = planeCount > 0 ? planeBuf : null,
                };

                long seqBase = s_Sequence;
                const long SlotSeqStride = 1L << 16;
                RenderWorldNative.DrawTableCollectAndEmitVisible(table.TableId, casterSlots, casterCount, in vp, out var res);
                s_Sequence = res.NextSequence;
                if (res.EmittedDirect != 0)
                {
                    EmitNativeDirectResult(table, null, in res, setPassTags: false);
                    return true;
                }

                int uncachedCount = (int)res.UncachedCount;
                int fallbackCount = (int)res.FallbackCount;
                if (uncachedCount == 0 && fallbackCount == 0 && res.NativeKeyCount == 0)
                    return true;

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
                int extraFbCount = 0;
                int visScan = 0;
                for (int i = 0; i < uncachedCount; i++)
                {
                    uint rawSlot = s_UncachedSlotsScratch[i];
                    while (visScan < casterCount && (casterSlots[visScan] & RenderWorldNative.SlotMask) != rawSlot) visScan++;
                    if (visScan < casterCount) s_Sequence = seqBase + (long)visScan * SlotSeqStride;
                    int slot = (int)rawSlot;
                    var r = RenderRegistry.Renderers.SlotAt(slot);
                    if (r is null || r.m_Destroyed)
                    {
                        table.ClearMeshSlot(slot);
                        RenderWorldNative.DrawTableSetSlot(table.TableId, (uint)slot, stamp, RenderWorldNative.DrawSlotSkip, null, 0, 0,
                            ReadOnlySpan<NativeDrawEntry>.Empty, false, int.MinValue, int.MaxValue, false, ZeroDistKey, ref s_Sequence);
                        continue;
                    }
                    if (!TryPopulateBuiltinShadowNativeSlot(table, slot, r, stamp, isShadows: true, int.MinValue, int.MaxValue, anyTextMesh, hasWindTrees, context))
                    {
                        table.ClearMeshSlot(slot);
                        RenderWorldNative.DrawTableSetSlot(table.TableId, (uint)slot, stamp, RenderWorldNative.DrawSlotFallback, null, 0u, 0,
                            ReadOnlySpan<NativeDrawEntry>.Empty, false, int.MinValue, int.MaxValue, false, ZeroDistKey, ref s_Sequence);
                        table.Populated = true;
                        if (extraFbCount >= s_BuiltinExtraFallbackSlots.Length)
                            Array.Resize(ref s_BuiltinExtraFallbackSlots, Math.Max(extraFbCount + 1, s_BuiltinExtraFallbackSlots.Length * 2));
                        s_BuiltinExtraFallbackSlots[extraFbCount++] = rawSlot;
                    }
                }
                s_Sequence = Math.Max(s_Sequence, res.NextSequence);

                var ep = new NativeShadowEmitParams
                {
                    SequenceStart = s_Sequence,
                    Stamp = stamp,
                    RangeLow = int.MinValue,
                    RangeHigh = int.MaxValue,
                    SortingCriteria = 0u,
                    PerObjectData = 0u,
                    GlobalKeywordBits = 0u,
                    DefaultRenderingLayerMask = 0u,
                    RenderingLayerStrId = 0u,
                    UseQueue = 0,
                    CanDirectEmit = 1,
                    PassMode = RenderWorldNative.PassModeExplicit,
                    DirectSubmit = (fallbackCount == 0 && extraFbCount == 0 && GfxStream.CanDirectSubmitNative && !GfxStream.Pending) ? (byte)1 : (byte)0,
                    AllSortingLayers = 1,
                    IsShadows = 1,
                    HasScissor = hasScissor ? (byte)1 : (byte)0,
                    Scissor = activeScissor,
                };
                RenderWorldNative.DrawTableSortAndEmitMixed(table.TableId, in ep, ReadOnlySpan<NativeSortKey>.Empty, out res);
                EmitNativeDirectResult(table, null, in res, setPassTags: false);

                if (fallbackCount > 0 || extraFbCount > 0)
                {
                    s_BuiltinFallbackItems.Clear();
                    for (int i = 0; i < fallbackCount; i++)
                    {
                        var fb = RenderRegistry.Renderers.SlotAt((int)s_FallbackSlotsScratch[i]);
                        if (fb is null || fb.m_Destroyed) continue;
                        try { fb.CollectDraws(context, s_BuiltinFallbackItems); }
                        catch (Exception e) { Debug.LogException(e, fb); }
                    }
                    for (int i = 0; i < extraFbCount; i++)
                    {
                        var fb = RenderRegistry.Renderers.SlotAt((int)s_BuiltinExtraFallbackSlots[i]);
                        if (fb is null || fb.m_Destroyed) continue;
                        try { fb.CollectDraws(context, s_BuiltinFallbackItems); }
                        catch (Exception e) { Debug.LogException(e, fb); }
                    }
                    EmitBuiltinShadowFallbackItems(s_BuiltinFallbackItems);
                    s_BuiltinFallbackItems.Clear();
                }
                return true;
            }
            finally
            {
                s_BuiltinFallbackItems.Clear();
                s_ShadowSlotCacheDepth--;
            }
        }

        static void EmitBuiltinShadowFallbackItems(List<DrawItem> list)
        {
            bool twoSided = false;
            var casters = CollectionsMarshal.AsSpan(list);
            for (int i = 0; i < casters.Length; i++)
            {
                ref readonly var source = ref casters[i];
                source.Material.Sync(profileDraw: false);
                if (!ShadowCaster(source.Material, out var material, out int pass)) continue;
                bool both = CastingOf(in source) == ShadowCastingMode.TwoSided;
                if (both != twoSided)
                {
                    twoSided = both;
                    GfxStream.CullOverride(both ? CullMode.Off : (CullMode?)null);
                }
                if (ReferenceEquals(material, source.Material))
                    EmitDraw(in source, material.Sync(profileDraw: false), pass, false, false, dispatch: RenderDispatchContext.NoSpriteMasking, reflectionProbes: false);
                else
                {
                    var item = source;
                    item.Material = material;
                    EmitDraw(in item, material.Sync(profileDraw: false), pass, false, false, dispatch: RenderDispatchContext.NoSpriteMasking, reflectionProbes: false);
                }
            }
            if (twoSided) GfxStream.CullOverride(null);
        }

        static NativeBuiltinLight BuildSyntheticDirectionalLight(Vector4 lightDir, Color color, bool linear)
        {
            var fwd = new Vector3(-lightDir.x, -lightDir.y, -lightDir.z);
            return new NativeBuiltinLight
            {
                Tex0 = 0UL,
                TexB0 = 0UL,
                Prepared = new NativePreparedLight
                {
                    MappedIndex = 0,
                    LightType = (int)LightType.Directional,
                    CullingMask = -1,
                    InLightmap = 0u,
                    Position = Vector3.zero,
                    RangeSq = 0f,
                    FalloffFactor = 0f,
                    Brightness = 1f,
                    DirectionalImportance = 1f,
                    RenderModeBias = 0,
                },
                WorldToLight = Matrix4x4.identity,
                Color = (Vector4)color,
                OcclusionSelector = ForwardLights.OcclusionMaskSelectorVector(null),
                Forward = fwd,
                Range = 10f,
                RenderMode = (int)LightRenderMode.ForcePixel,
                KwKind = 2, // DIRECTIONAL
                IsMain = 1,
                ColorIsGamma = linear ? (byte)0 : (byte)1,
            };
        }

        static NativeBuiltinLight BuildNativeBuiltinLight(Light l, bool isMain, bool linear)
        {
            var t = l.transform;
            var pos = t.position;
            var fwd = t.forward;
            float range = Mathf.Max(l.range, 1e-4f);
            var finalCol = (Vector4)l.FinalColor(linear);
            var vl = new VisibleLight(l, default, linear, l.type != LightType.Directional, false);
            var prep = default(NativePreparedLight);
            if (LightImportance.Prepare(0, in vl, false, out var sp))
            {
                prep = new NativePreparedLight
                {
                    MappedIndex = 0,
                    LightType = (int)sp.Type,
                    CullingMask = sp.CullingMask,
                    InLightmap = 0u,
                    Position = sp.Position,
                    RangeSq = sp.RangeSq,
                    FalloffFactor = sp.FalloffFactor,
                    Brightness = sp.Brightness,
                    DirectionalImportance = sp.DirectionalImportance,
                    RenderModeBias = sp.RenderModeBiasValue,
                };
                if (sp.Type == LightType.Spot)
                {
                    prep.PlaneN[0] = sp.P0N; prep.PlaneAbsN[0] = sp.P0A; prep.PlaneD[0] = sp.P0D;
                    prep.PlaneN[1] = sp.P1N; prep.PlaneAbsN[1] = sp.P1A; prep.PlaneD[1] = sp.P1D;
                    prep.PlaneN[2] = sp.P2N; prep.PlaneAbsN[2] = sp.P2A; prep.PlaneD[2] = sp.P2D;
                    prep.PlaneN[3] = sp.P3N; prep.PlaneAbsN[3] = sp.P3A; prep.PlaneD[3] = sp.P3D;
                    prep.PlaneN[4] = sp.P4N; prep.PlaneAbsN[4] = sp.P4A; prep.PlaneD[4] = sp.P4D;
                    prep.PlaneN[5] = sp.P5N; prep.PlaneAbsN[5] = sp.P5A; prep.PlaneD[5] = sp.P5D;
                }
            }
            var cookie = l.cookie;
            Matrix4x4 w2l;
            ulong tex0 = 0UL, texB0 = 0UL;
            byte kwKind;
            if (l.type == LightType.Directional)
            {
                if (cookie != null)
                {
                    float size = Mathf.Max(l.cookieSize, 1e-4f);
                    w2l = Matrix4x4.TRS(new Vector3(0.5f, 0.5f, 0f), Quaternion.identity, new Vector3(1f / size, 1f / size, 1f)) * l.WorldToLocalNoScale;
                    tex0 = TextureHandles.Of(cookie);
                    kwKind = 4; // DIRECTIONAL_COOKIE
                }
                else
                {
                    w2l = l.WorldToLocalNoScale;
                    kwKind = 2; // DIRECTIONAL
                }
            }
            else if (l.type == LightType.Spot)
            {
                float spread = 2f * Mathf.Tan(l.spotAngle * 0.5f * Mathf.Deg2Rad) / range;
                var projection = new Matrix4x4(
                    new Vector4(1f / range, 0f, 0f, 0f),
                    new Vector4(0f, 1f / range, 0f, 0f),
                    new Vector4(0f, 0f, 1f / range, spread),
                    new Vector4(0f, 0f, 0f, 0f));
                w2l = projection * l.WorldToLocalNoScale;
                tex0 = TextureHandles.Of(cookie != null ? cookie : ForwardLights.SpotCookie);
                texB0 = TextureHandles.Of(ForwardLights.Attenuation);
                kwKind = 1; // SPOT
            }
            else
            {
                w2l = Matrix4x4.TRS(pos, t.rotation, new Vector3(range, range, range)).inverseDoublePrecision;
                if (cookie != null)
                {
                    tex0 = TextureHandles.Of(cookie);
                    texB0 = TextureHandles.Of(ForwardLights.Attenuation);
                    kwKind = 3; // POINT_COOKIE
                }
                else
                {
                    tex0 = TextureHandles.Of(ForwardLights.Attenuation);
                    kwKind = 0; // POINT
                }
            }
            return new NativeBuiltinLight
            {
                Tex0 = tex0,
                TexB0 = texB0,
                Prepared = prep,
                WorldToLight = w2l,
                Color = finalCol,
                OcclusionSelector = ForwardLights.OcclusionMaskSelectorVector(l),
                Forward = fwd,
                Range = range,
                RenderMode = (int)l.renderMode,
                KwKind = kwKind,
                IsMain = isMain ? (byte)1 : (byte)0,
                ColorIsGamma = linear ? (byte)0 : (byte)1,
            };
        }

        static unsafe bool TryPopulateBuiltinNativeSlot(NativeDrawTableState table, int slot, Renderer r, uint stamp,
            int rangeLow, int rangeHigh, bool reflections, bool anyTextMesh, bool hasWindTrees, CameraContext context)
        {
            if (r is SkinnedMeshRenderer smr)
            {
                table.ClearMeshSlot(slot);
                if (TryPopulateBuiltinSkinnedNativeSlot(table, slot, smr, stamp, rangeLow, rangeHigh, reflections, context))
                    return true;
                table.RemoveSkinnedSlot(slot);
                return false;
            }
            if (r is not MeshRenderer mr
                || !mr.HasNoPropertyBlocks
                || !mr.HasNoVertexStreams
                || mr.MaskInteraction != SpriteMaskInteraction.None
                || (anyTextMesh && TextMesh.Of(mr.m_GameObject) != null))
                return false;

            uint windProfileId = 0u;
            Tree pendingWindMarkTree = null;
            if (hasWindTrees && !SpeedTreeWindSystem.TryGetNativeWindProfile(mr, out windProfileId, out pendingWindMarkTree))
                return false;

            var materials = mr.m_Materials;
            int matCount = materials.Length;
            if (matCount == 0)
            {
                table.ClearMeshSlot(slot);
                RenderWorldNative.DrawTableSetSlot(table.TableId, (uint)slot, stamp, RenderWorldNative.DrawSlotSkip, null, 0, 0,
                    ReadOnlySpan<NativeDrawEntry>.Empty, false, rangeLow, rangeHigh, true, ZeroDistKey, ref s_Sequence);
                table.Populated = true;
                return true;
            }
            for (int mi = 0; mi < matCount; mi++)
            {
                var m = materials[mi];
                if (m is null || m.m_Destroyed || m.HasDisabledPasses) return false;
                if (ClassifyVertexLit(m.shader) != VertexLitKind.None) return false;
            }

            bool usesCombined = mr.UsesCombinedStaticMesh(out var combined);
            bool isStaticBatched = usesCombined && mr.m_StaticBatchSubMeshCount > 0;
            Mesh mesh = usesCombined ? combined : mr.CachedFilterMesh();
            if (mesh == null)
            {
                table.ClearMeshSlot(slot);
                RenderWorldNative.DrawTableSetSlot(table.TableId, (uint)slot, stamp, RenderWorldNative.DrawSlotSkip, null, 0, 0,
                    ReadOnlySpan<NativeDrawEntry>.Empty, false, rangeLow, rangeHigh, true, ZeroDistKey, ref s_Sequence);
                table.Populated = true;
                return true;
            }
            if (mesh.HasGraphicsBufferSync) return false;

            NativeSlotLighting slotLighting = default;
            if (!BakedLighting.TryFillNativeSlotLighting(mr, lightmaps: true, probes: true, proxyVolumes: true, isSrp: false, ref slotLighting))
                return false;
            if (reflections && !ReflectionProbe.FillNativeSlotReflection(mr, srp: false, ref slotLighting))
                return false;
            slotLighting.WindProfileId = windProfileId;

            TransformHierarchyHeader* modelHeader = null;
            uint modelSlot = 0;
            int modelVersion = 0;
            bool rootlessStatic = false;
            bool hasModel = false;
            Matrix4x4 model = default;
            if (usesCombined)
            {
                var sbRoot = mr.m_StaticBatchRoot;
                if (sbRoot == null) { rootlessStatic = true; hasModel = false; }
                else
                {
                    hasModel = true;
                    if (!sbRoot.TryGetNativeTransformHandle(out modelHeader, out modelSlot, out modelVersion)) return false;
                    model = sbRoot.LocalToWorldFast;
                }
            }
            else
            {
                if (mr.m_StaticBatched && mr.m_StaticBatchRoot != null) return false;
                hasModel = true;
                var mt = mr.m_StaticBatched ? null : mr.transform;
                if (mt != null)
                {
                    if (!mt.TryGetNativeTransformHandle(out modelHeader, out modelSlot, out modelVersion)) return false;
                }
                model = mr.RenderMatrixFast;
            }

            if (s_PopulateEntriesScratch.Length < matCount)
                s_PopulateEntriesScratch = new NativeDrawEntry[Math.Max(matCount, s_PopulateEntriesScratch.Length * 2)];
            int submeshOffset = isStaticBatched ? mr.m_StaticBatchFirstSubMesh : 0;
            int submeshLimit = isStaticBatched ? mr.m_StaticBatchSubMeshCount : -1;
            int[] staticBatchSubmeshes = isStaticBatched ? mr.m_StaticBatchSubMeshes : null;
            int submeshes = Math.Max(1, mesh.subMeshCount);
            ulong meshHandle = mesh.SyncFast();
            int sortLayerVal = mr.m_SortingLayerID == 0 ? 0 : SortingLayer.GetLayerValueFromID(mr.m_SortingLayerID);
            int sortOrder = mr.m_SortingOrder;
            uint baseFlags = (hasModel ? RenderWorldNative.DrawEntryFlagHasModel : 0u)
                | (mr.m_StaticBatched ? RenderWorldNative.DrawEntryFlagIsStaticBatched : 0u)
                | (rootlessStatic ? RenderWorldNative.DrawEntryFlagRootlessStatic : 0u)
                | RenderWorldNative.DrawEntryFlagIsLit
                | (mr.receiveShadows ? RenderWorldNative.DrawEntryFlagReceivesShadows : 0u);
            int addedCount = 0;
            bool anyInRange = false;
            for (int mi = 0; mi < matCount; mi++)
            {
                var mat = materials[mi];
                if (mat.shader != null && mat.shader.IsLodHidden) continue;
                uint matSlot = GetOrRegisterDrawTableMaterial(table, mat, RenderWorldNative.PassModeBuiltinForward, null);
                ref readonly var cm = ref table.Materials[matSlot];
                if (!cm.HasPass || cm.HasDisabled) continue;
                if (cm.Queue >= rangeLow && cm.Queue <= rangeHigh) anyInRange = true;
                int localSubCount = submeshLimit > 0 ? submeshLimit : submeshes;
                int localSub = Math.Min(mi, localSubCount - 1);
                int submesh = staticBatchSubmeshes != null && localSub < staticBatchSubmeshes.Length
                    ? Math.Min(staticBatchSubmeshes[localSub], submeshes - 1)
                    : Math.Min(submeshOffset + localSub, submeshes - 1);
                Unbound.Runtime.Profiling.RenderStats.MeasureMesh(mesh, submesh, 1, out long tris, out long verts);
                int addPass = mat.PassDisabled("ForwardAdd") ? -1 : ForwardAddPass(mat.shader);
                s_PopulateEntriesScratch[addedCount++] = new NativeDrawEntry
                {
                    MeshHandle = meshHandle,
                    MaterialHandle = cm.Handle,
                    VariantKey = 0UL,
                    HighKey = ((ulong)((uint)sortLayerVal ^ 0x80000000u) << 32) | ((uint)sortOrder ^ 0x80000000u),
                    StateMat = (uint)mat.GetInstanceID() ^ 0x80000000u,
                    Triangles = tris,
                    Vertices = verts,
                    QueueKey = (uint)cm.Queue ^ 0x80000000u,
                    ShaderIdKey = (uint)cm.ShaderId ^ 0x80000000u,
                    SubmeshOrIndexStart = (uint)submesh,
                    Submesh = submesh,
                    SbIndexStart = 0,
                    SbIndexCount = 0,
                    StaticBatchRootId = 0,
                    RenderingLayerMask = 0u,
                    Queue = cm.Queue,
                    PassCount = cm.PassCount,
                    Flags = baseFlags | (cm.HasGrabPass ? RenderWorldNative.DrawEntryFlagHasGrabPass : 0u),
                    MaterialSlot = matSlot,
                    RendererSlot = (uint)slot,
                    ExplicitPass = -1,
                    ForwardAddPass = addPass,
                    SortingLayer = sortLayerVal,
                    SortingOrder = sortOrder,
                    RendererPriority = mr.rendererPriority,
                    MaterialInstanceId = mat.SortMaterialInstanceId,
                    Model = hasModel ? model : default,
                };
            }
            if (pendingWindMarkTree != null)
            {
                if (addedCount > 0 && !anyInRange)
                    return true;
                if (anyInRange)
                    pendingWindMarkTree.m_DrawnWithWind = true;
            }
            float exactDist = addedCount > 0 ? Distance(context, mr.BoundsFast.center) : 0f;
            byte kind = addedCount == 0 ? RenderWorldNative.DrawSlotSkip : RenderWorldNative.DrawSlotNative;
            RenderWorldNative.DrawTableSetSlot(table.TableId, (uint)slot, stamp, kind, modelHeader, modelSlot, modelVersion,
                s_PopulateEntriesScratch.AsSpan(0, addedCount), appendKeys: addedCount > 0,
                rangeLow, rangeHigh, true, ZeroDistKey, ref s_Sequence,
                lighting: (slotLighting.Flags != 0 || slotLighting.WindProfileId != 0) ? &slotLighting : null, exactDistance: exactDist);
            if (addedCount > 0)
                table.RecordMeshSlot(slot, GetOrRegisterDrawTableMesh(table, mesh, meshHandle, isStaticBatched));
            else
                table.ClearMeshSlot(slot);
            table.EntryCount += addedCount;
            table.Populated = true;
            return true;
        }

        static unsafe bool TryPopulateBuiltinSkinnedNativeSlot(NativeDrawTableState table, int slot, SkinnedMeshRenderer smr, uint stamp,
            int rangeLow, int rangeHigh, bool reflections, CameraContext context)
        {
            if (!smr.TryGetCurrentPassSkinnedMesh(out var mesh, out var skinRoot))
                return false;
            var fullModel = skinRoot.LocalToWorldFast;
            bool unscaledModel = SkinnedMeshRenderer.UseUnscaledRigidRoot;
            var model = unscaledModel ? SkinnedMeshRenderer.SkinRootRigidMatrix(skinRoot) : fullModel;
            if (!skinRoot.TryGetNativeTransformHandle(out var modelHeader, out var modelSlot, out var modelVersion))
                return false;
            bool mirrored = IsMirrored(in fullModel);
            var materials = smr.m_Materials;
            int matCount = materials.Length;
            if (matCount == 0)
            {
                RenderWorldNative.DrawTableSetSlot(table.TableId, (uint)slot, stamp, RenderWorldNative.DrawSlotSkip, null, 0, 0,
                    ReadOnlySpan<NativeDrawEntry>.Empty, false, rangeLow, rangeHigh, true, ZeroDistKey, ref s_Sequence);
                table.RecordSkinnedSlot(new CachedSkinnedSlot
                {
                    Slot = slot,
                    Renderer = smr,
                    SourceMesh = smr.m_Mesh,
                    SkinnedMesh = mesh,
                    MeshHandle = 0UL,
                    SubMeshCount = mesh.subMeshCount,
                    IndicesVersion = mesh.m_IndicesVersion,
                    VertexCount = mesh.vertexCount,
                    SkinRoot = skinRoot,
                    UnscaledModel = unscaledModel,
                    IsSkip = true,
                });
                table.SkinPass = SkinnedMeshRenderer.SkinPass;
                table.Populated = true;
                return true;
            }
            for (int mi = 0; mi < matCount; mi++)
            {
                var m = materials[mi];
                if (m is null || m.m_Destroyed || m.HasDisabledPasses) return false;
                if (ClassifyVertexLit(m.shader) != VertexLitKind.None) return false;
            }
            NativeSlotLighting slotLighting = default;
            if (!BakedLighting.TryFillNativeSlotLighting(smr, lightmaps: true, probes: true, proxyVolumes: true, isSrp: false, ref slotLighting))
                return false;
            if (reflections && !ReflectionProbe.FillNativeSlotReflection(smr, srp: false, ref slotLighting))
                return false;

            if (s_PopulateEntriesScratch.Length < matCount)
                s_PopulateEntriesScratch = new NativeDrawEntry[Math.Max(matCount, s_PopulateEntriesScratch.Length * 2)];
            int submeshes = Math.Max(1, mesh.subMeshCount);
            ulong meshHandle = mesh.SyncFast();
            int sortLayerVal = smr.m_SortingLayerID == 0 ? 0 : SortingLayer.GetLayerValueFromID(smr.m_SortingLayerID);
            int sortOrder = smr.m_SortingOrder;
            uint baseFlags = RenderWorldNative.DrawEntryFlagHasModel
                | (unscaledModel ? RenderWorldNative.DrawEntryFlagUnscaledModel : 0u)
                | RenderWorldNative.DrawEntryFlagIsLit
                | (smr.receiveShadows ? RenderWorldNative.DrawEntryFlagReceivesShadows : 0u);
            int addedCount = 0;
            for (int mi = 0; mi < matCount; mi++)
            {
                var mat = materials[mi];
                if (mat.shader != null && mat.shader.IsLodHidden) continue;
                uint matSlot = GetOrRegisterDrawTableMaterial(table, mat, RenderWorldNative.PassModeBuiltinForward, null);
                ref readonly var cm = ref table.Materials[matSlot];
                if (!cm.HasPass || cm.HasDisabled) continue;
                int submesh = Math.Min(mi, submeshes - 1);
                Unbound.Runtime.Profiling.RenderStats.MeasureMesh(mesh, submesh, 1, out long tris, out long verts);
                int addPass = mat.PassDisabled("ForwardAdd") ? -1 : ForwardAddPass(mat.shader);
                s_PopulateEntriesScratch[addedCount++] = new NativeDrawEntry
                {
                    MeshHandle = meshHandle,
                    MaterialHandle = cm.Handle,
                    VariantKey = 0UL,
                    HighKey = ((ulong)((uint)sortLayerVal ^ 0x80000000u) << 32) | ((uint)sortOrder ^ 0x80000000u),
                    StateMat = ((ulong)(mirrored ? 1u : 0u) << 32) | ((uint)mat.GetInstanceID() ^ 0x80000000u),
                    Triangles = tris,
                    Vertices = verts,
                    QueueKey = (uint)cm.Queue ^ 0x80000000u,
                    ShaderIdKey = (uint)cm.ShaderId ^ 0x80000000u,
                    SubmeshOrIndexStart = (uint)submesh,
                    Submesh = submesh,
                    SbIndexStart = 0,
                    SbIndexCount = 0,
                    StaticBatchRootId = 0,
                    RenderingLayerMask = 0u,
                    Queue = cm.Queue,
                    PassCount = cm.PassCount,
                    Flags = baseFlags | (cm.HasGrabPass ? RenderWorldNative.DrawEntryFlagHasGrabPass : 0u),
                    MaterialSlot = matSlot,
                    RendererSlot = (uint)slot,
                    ExplicitPass = -1,
                    ForwardAddPass = addPass,
                    SortingLayer = sortLayerVal,
                    SortingOrder = sortOrder,
                    RendererPriority = smr.rendererPriority,
                    MaterialInstanceId = mat.SortMaterialInstanceId,
                    Model = model,
                };
            }
            float exactDist = addedCount > 0 ? Distance(context, smr.BoundsFast.center) : 0f;
            byte kind = addedCount == 0 ? RenderWorldNative.DrawSlotSkip : RenderWorldNative.DrawSlotNative;
            RenderWorldNative.DrawTableSetSlot(table.TableId, (uint)slot, stamp, kind, modelHeader, modelSlot, modelVersion,
                s_PopulateEntriesScratch.AsSpan(0, addedCount), appendKeys: addedCount > 0,
                rangeLow, rangeHigh, true, ZeroDistKey, ref s_Sequence,
                lighting: slotLighting.Flags != 0 ? &slotLighting : null, exactDistance: exactDist);
            table.RecordSkinnedSlot(new CachedSkinnedSlot
            {
                Slot = slot,
                Renderer = smr,
                SourceMesh = smr.m_Mesh,
                SkinnedMesh = mesh,
                MeshHandle = meshHandle,
                SubMeshCount = mesh.subMeshCount,
                IndicesVersion = mesh.m_IndicesVersion,
                VertexCount = mesh.vertexCount,
                SkinRoot = skinRoot,
                UnscaledModel = unscaledModel,
                IsSkip = addedCount == 0,
            });
            table.SkinPass = SkinnedMeshRenderer.SkinPass;
            table.EntryCount += addedCount;
            table.Populated = true;
            return true;
        }

        static unsafe bool TryPopulateBuiltinShadowNativeSlot(NativeDrawTableState table, int slot, Renderer r, uint stamp,
            bool isShadows, int rangeLow, int rangeHigh, bool anyTextMesh, bool hasWindTrees, CameraContext context)
        {
            if (isShadows)
            {
                if (r.shadowCastingMode == ShadowCastingMode.Off)
                {
                    table.ClearMeshSlot(slot);
                    if (r is SkinnedMeshRenderer) table.RemoveSkinnedSlot(slot);
                    RenderWorldNative.DrawTableSetSlot(table.TableId, (uint)slot, stamp, RenderWorldNative.DrawSlotSkip, null, 0, 0,
                        ReadOnlySpan<NativeDrawEntry>.Empty, false, rangeLow, rangeHigh, false, ZeroDistKey, ref s_Sequence);
                    table.Populated = true;
                    return true;
                }
                if (r.shadowCastingMode == ShadowCastingMode.TwoSided)
                {
                    table.ClearMeshSlot(slot);
                    if (r is SkinnedMeshRenderer) table.RemoveSkinnedSlot(slot);
                    return false;
                }
            }
            else if (!IsMeshLike(r))
            {
                // CameraDepth only draws IsLit (mesh-like) renderers; skip particles/sprites/lines/trails natively.
                table.ClearMeshSlot(slot);
                RenderWorldNative.DrawTableSetSlot(table.TableId, (uint)slot, stamp, RenderWorldNative.DrawSlotSkip, null, 0, 0,
                    ReadOnlySpan<NativeDrawEntry>.Empty, false, rangeLow, rangeHigh, true, ZeroDistKey, ref s_Sequence);
                table.Populated = true;
                return true;
            }

            if (r is SkinnedMeshRenderer smr)
            {
                table.ClearMeshSlot(slot);
                if (!smr.TryGetCurrentPassSkinnedMesh(out var skinMesh, out var skinRoot))
                {
                    table.RemoveSkinnedSlot(slot);
                    return false;
                }
                var fullSkinModel = skinRoot.LocalToWorldFast;
                bool unscaledSkinModel = SkinnedMeshRenderer.UseUnscaledRigidRoot;
                var skinModel = unscaledSkinModel ? SkinnedMeshRenderer.SkinRootRigidMatrix(skinRoot) : fullSkinModel;
                if (!skinRoot.TryGetNativeTransformHandle(out var skinHeader, out var skinSlot, out var skinVersion))
                {
                    table.RemoveSkinnedSlot(slot);
                    return false;
                }
                var skinMats = smr.m_Materials;
                int skinMatCount = skinMats.Length;
                if (skinMatCount == 0)
                {
                    RenderWorldNative.DrawTableSetSlot(table.TableId, (uint)slot, stamp, RenderWorldNative.DrawSlotSkip, null, 0, 0,
                        ReadOnlySpan<NativeDrawEntry>.Empty, false, rangeLow, rangeHigh, !isShadows, ZeroDistKey, ref s_Sequence);
                    table.RecordSkinnedSlot(new CachedSkinnedSlot
                    {
                        Slot = slot,
                        Renderer = smr,
                        SourceMesh = smr.m_Mesh,
                        SkinnedMesh = skinMesh,
                        MeshHandle = 0UL,
                        SubMeshCount = skinMesh.subMeshCount,
                        IndicesVersion = skinMesh.m_IndicesVersion,
                        VertexCount = skinMesh.vertexCount,
                        SkinRoot = skinRoot,
                        UnscaledModel = unscaledSkinModel,
                        IsSkip = true,
                    });
                    table.SkinPass = SkinnedMeshRenderer.SkinPass;
                    table.Populated = true;
                    return true;
                }
                for (int mi = 0; mi < skinMatCount; mi++)
                {
                    var m = skinMats[mi];
                    if (m is null || m.m_Destroyed)
                    {
                        table.RemoveSkinnedSlot(slot);
                        return false;
                    }
                }
                if (s_PopulateEntriesScratch.Length < skinMatCount)
                    s_PopulateEntriesScratch = new NativeDrawEntry[Math.Max(skinMatCount, s_PopulateEntriesScratch.Length * 2)];
                int submeshes = Math.Max(1, skinMesh.subMeshCount);
                ulong meshHandle = 0UL;
                bool meshPrepared = false;
                int sortLayerVal = smr.m_SortingLayerID == 0 ? 0 : SortingLayer.GetLayerValueFromID(smr.m_SortingLayerID);
                int sortOrder = smr.m_SortingOrder;
                ulong highKey = !isShadows ? (((ulong)((uint)sortLayerVal ^ 0x80000000u) << 32) | ((uint)sortOrder ^ 0x80000000u)) : 0UL;
                bool mirrored = IsMirrored(in fullSkinModel);
                uint skinFlags = RenderWorldNative.DrawEntryFlagHasModel
                    | (unscaledSkinModel ? RenderWorldNative.DrawEntryFlagUnscaledModel : 0u);
                int addedCount = 0;
                for (int mi = 0; mi < skinMatCount; mi++)
                {
                    var mat = skinMats[mi];
                    uint matSlot = GetOrRegisterDrawTableMaterial(table, mat, RenderWorldNative.PassModeExplicit, null);
                    ref readonly var cm = ref table.Materials[matSlot];
                    if (!cm.HasPass) continue;
                    if (!meshPrepared)
                    {
                        meshPrepared = true;
                        meshHandle = skinMesh.SyncFast();
                    }
                    int submesh = Math.Min(mi, submeshes - 1);
                    Unbound.Runtime.Profiling.RenderStats.MeasureMesh(skinMesh, submesh, 1, out long tris, out long verts);
                    var dm = cm.DrawnMaterial ?? mat;
                    ulong stateMat = ((ulong)(mirrored ? 1u : 0u) << 32) | ((uint)dm.GetInstanceID() ^ 0x80000000u);
                    s_PopulateEntriesScratch[addedCount++] = new NativeDrawEntry
                    {
                        MeshHandle = meshHandle,
                        MaterialHandle = cm.Handle,
                        VariantKey = 0UL,
                        HighKey = highKey,
                        StateMat = stateMat,
                        Triangles = tris,
                        Vertices = verts,
                        QueueKey = (uint)cm.Queue ^ 0x80000000u,
                        ShaderIdKey = (uint)cm.ShaderId ^ 0x80000000u,
                        SubmeshOrIndexStart = (uint)submesh,
                        Submesh = submesh,
                        RenderingLayerMask = 0u,
                        Queue = cm.Queue,
                        PassCount = 1,
                        Flags = skinFlags,
                        MaterialSlot = matSlot,
                        RendererSlot = (uint)slot,
                        ExplicitPass = cm.ExplicitPass,
                        ForwardAddPass = -1,
                        SortingLayer = sortLayerVal,
                        SortingOrder = sortOrder,
                        RendererPriority = smr.rendererPriority,
                        MaterialInstanceId = dm.SortMaterialInstanceId,
                        Model = skinModel,
                    };
                }
                float exactDist = (!isShadows && addedCount > 0) ? Distance(context, smr.BoundsFast.center) : 0f;
                byte kind = addedCount == 0 ? RenderWorldNative.DrawSlotSkip : RenderWorldNative.DrawSlotNative;
                RenderWorldNative.DrawTableSetSlot(table.TableId, (uint)slot, stamp, kind, skinHeader, skinSlot, skinVersion,
                    s_PopulateEntriesScratch.AsSpan(0, addedCount), appendKeys: addedCount > 0,
                    rangeLow, rangeHigh, !isShadows, ZeroDistKey, ref s_Sequence, exactDistance: exactDist);
                table.RecordSkinnedSlot(new CachedSkinnedSlot
                {
                    Slot = slot,
                    Renderer = smr,
                    SourceMesh = smr.m_Mesh,
                    SkinnedMesh = skinMesh,
                    MeshHandle = meshHandle,
                    SubMeshCount = skinMesh.subMeshCount,
                    IndicesVersion = skinMesh.m_IndicesVersion,
                    VertexCount = skinMesh.vertexCount,
                    SkinRoot = skinRoot,
                    UnscaledModel = unscaledSkinModel,
                    IsSkip = addedCount == 0,
                });
                table.SkinPass = SkinnedMeshRenderer.SkinPass;
                table.EntryCount += addedCount;
                table.Populated = true;
                return true;
            }

            if (r is not MeshRenderer mr
                || !mr.HasNoPropertyBlocks
                || !mr.HasNoVertexStreams
                || mr.MaskInteraction != SpriteMaskInteraction.None
                || (anyTextMesh && TextMesh.Of(mr.m_GameObject) != null))
                return false;

            uint windProfileId = 0u;
            Tree pendingWindMarkTree = null;
            if (hasWindTrees && !SpeedTreeWindSystem.TryGetNativeWindProfile(mr, out windProfileId, out pendingWindMarkTree))
                return false;

            var materials = mr.m_Materials;
            int matCount = materials.Length;
            if (matCount == 0)
            {
                table.ClearMeshSlot(slot);
                RenderWorldNative.DrawTableSetSlot(table.TableId, (uint)slot, stamp, RenderWorldNative.DrawSlotSkip, null, 0, 0,
                    ReadOnlySpan<NativeDrawEntry>.Empty, false, rangeLow, rangeHigh, !isShadows, ZeroDistKey, ref s_Sequence);
                table.Populated = true;
                return true;
            }
            for (int mi = 0; mi < matCount; mi++)
            {
                var m = materials[mi];
                if (m is null || m.m_Destroyed) return false;
            }

            bool usesCombined = mr.UsesCombinedStaticMesh(out var combined);
            bool isStaticBatched = usesCombined && mr.m_StaticBatchSubMeshCount > 0;
            Mesh mesh = usesCombined ? combined : mr.CachedFilterMesh();
            if (mesh == null)
            {
                table.ClearMeshSlot(slot);
                RenderWorldNative.DrawTableSetSlot(table.TableId, (uint)slot, stamp, RenderWorldNative.DrawSlotSkip, null, 0, 0,
                    ReadOnlySpan<NativeDrawEntry>.Empty, false, rangeLow, rangeHigh, !isShadows, ZeroDistKey, ref s_Sequence);
                table.Populated = true;
                return true;
            }
            if (mesh.HasGraphicsBufferSync) return false;

            TransformHierarchyHeader* modelHeader = null;
            uint modelSlot = 0;
            int modelVersion = 0;
            bool rootlessStatic = false;
            bool hasModel = false;
            bool mirroredMr = false;
            Matrix4x4 model = default;
            if (usesCombined)
            {
                var sbRoot = mr.m_StaticBatchRoot;
                if (sbRoot == null) { rootlessStatic = true; hasModel = false; mirroredMr = false; }
                else
                {
                    hasModel = true;
                    if (!sbRoot.TryGetNativeTransformHandle(out modelHeader, out modelSlot, out modelVersion)) return false;
                    model = sbRoot.LocalToWorldFast;
                    mirroredMr = IsMirrored(in model);
                }
            }
            else
            {
                if (mr.m_StaticBatched && mr.m_StaticBatchRoot != null) return false;
                hasModel = true;
                var mt = mr.m_StaticBatched ? null : mr.transform;
                if (mt != null && !mt.TryGetNativeTransformHandle(out modelHeader, out modelSlot, out modelVersion))
                    return false;
                model = mr.RenderMatrixFast;
                mirroredMr = IsMirrored(in model);
            }

            if (s_PopulateEntriesScratch.Length < matCount)
                s_PopulateEntriesScratch = new NativeDrawEntry[Math.Max(matCount, s_PopulateEntriesScratch.Length * 2)];
            int submeshOffset = isStaticBatched ? mr.m_StaticBatchFirstSubMesh : 0;
            int submeshLimit = isStaticBatched ? mr.m_StaticBatchSubMeshCount : -1;
            int[] staticBatchSubmeshes = isStaticBatched ? mr.m_StaticBatchSubMeshes : null;
            int mrSubmeshes = Math.Max(1, mesh.subMeshCount);
            ulong mrMeshHandle = 0UL;
            bool mrMeshPrepared = false;
            int mrSortLayer = mr.m_SortingLayerID == 0 ? 0 : SortingLayer.GetLayerValueFromID(mr.m_SortingLayerID);
            int mrSortOrder = mr.m_SortingOrder;
            ulong mrHighKey = !isShadows ? (((ulong)((uint)mrSortLayer ^ 0x80000000u) << 32) | ((uint)mrSortOrder ^ 0x80000000u)) : 0UL;
            int sbRootId = usesCombined && mr.m_StaticBatchRoot != null ? mr.m_StaticBatchRoot.GetInstanceID() : 0;
            uint baseFlags = (hasModel ? RenderWorldNative.DrawEntryFlagHasModel : 0u)
                | (mr.m_StaticBatched ? RenderWorldNative.DrawEntryFlagIsStaticBatched : 0u)
                | (rootlessStatic ? RenderWorldNative.DrawEntryFlagRootlessStatic : 0u);
            int mrAdded = 0;
            bool anyInRange = false;
            for (int mi = 0; mi < matCount; mi++)
            {
                var mat = materials[mi];
                uint matSlot = GetOrRegisterDrawTableMaterial(table, mat, RenderWorldNative.PassModeExplicit, null);
                ref readonly var cm = ref table.Materials[matSlot];
                if (!cm.HasPass) continue;
                if (cm.Queue >= rangeLow && cm.Queue <= rangeHigh) anyInRange = true;
                if (!mrMeshPrepared)
                {
                    mrMeshPrepared = true;
                    mrMeshHandle = mesh.SyncFast();
                }
                int localSubCount = submeshLimit > 0 ? submeshLimit : mrSubmeshes;
                int localSub = Math.Min(mi, localSubCount - 1);
                int submesh = staticBatchSubmeshes != null && localSub < staticBatchSubmeshes.Length
                    ? Math.Min(staticBatchSubmeshes[localSub], mrSubmeshes - 1)
                    : Math.Min(submeshOffset + localSub, mrSubmeshes - 1);
                uint sbIndexStart = 0;
                uint sbIndexCount = 0;
                if (isStaticBatched)
                {
                    var (idxStart, idxCount, baseV) = mesh.UploadedIndexRange(submesh);
                    if (baseV == 0 && idxCount > 0)
                    {
                        sbIndexStart = idxStart;
                        sbIndexCount = idxCount;
                    }
                }
                Unbound.Runtime.Profiling.RenderStats.MeasureMesh(mesh, submesh, 1, out long tris, out long verts);
                bool keyMirrored = sbIndexCount > 0 && rootlessStatic ? false : mirroredMr;
                var dm = cm.DrawnMaterial ?? mat;
                ulong stateMat = ((ulong)(keyMirrored ? 1u : 0u) << 32) | ((uint)dm.GetInstanceID() ^ 0x80000000u);
                s_PopulateEntriesScratch[mrAdded++] = new NativeDrawEntry
                {
                    MeshHandle = mrMeshHandle,
                    MaterialHandle = cm.Handle,
                    VariantKey = 0UL,
                    HighKey = mrHighKey,
                    StateMat = stateMat,
                    Triangles = tris,
                    Vertices = verts,
                    QueueKey = (uint)cm.Queue ^ 0x80000000u,
                    ShaderIdKey = (uint)cm.ShaderId ^ 0x80000000u,
                    SubmeshOrIndexStart = sbIndexCount > 0 ? sbIndexStart : (uint)submesh,
                    Submesh = submesh,
                    SbIndexStart = sbIndexStart,
                    SbIndexCount = sbIndexCount,
                    StaticBatchRootId = sbRootId,
                    RenderingLayerMask = 0u,
                    Queue = cm.Queue,
                    PassCount = 1,
                    Flags = baseFlags,
                    MaterialSlot = matSlot,
                    RendererSlot = (uint)slot,
                    ExplicitPass = cm.ExplicitPass,
                    ForwardAddPass = -1,
                    SortingLayer = mrSortLayer,
                    SortingOrder = mrSortOrder,
                    RendererPriority = mr.rendererPriority,
                    MaterialInstanceId = dm.SortMaterialInstanceId,
                    Model = hasModel ? model : default,
                };
            }
            if (pendingWindMarkTree != null)
            {
                if (mrAdded > 0 && !anyInRange)
                    return true;
                if (anyInRange)
                    pendingWindMarkTree.m_DrawnWithWind = true;
            }
            NativeSlotLighting slotLighting = default;
            slotLighting.WindProfileId = windProfileId;
            float mrExactDist = (!isShadows && mrAdded > 0) ? Distance(context, mr.BoundsFast.center) : 0f;
            byte mrKind = mrAdded == 0 ? RenderWorldNative.DrawSlotSkip : RenderWorldNative.DrawSlotNative;
            RenderWorldNative.DrawTableSetSlot(table.TableId, (uint)slot, stamp, mrKind, modelHeader, modelSlot, modelVersion,
                s_PopulateEntriesScratch.AsSpan(0, mrAdded), appendKeys: mrAdded > 0,
                rangeLow, rangeHigh, !isShadows, ZeroDistKey, ref s_Sequence,
                lighting: windProfileId != 0 ? &slotLighting : null, exactDistance: mrExactDist);
            if (mrAdded > 0)
                table.RecordMeshSlot(slot, GetOrRegisterDrawTableMesh(table, mesh, mrMeshHandle, isStaticBatched));
            else
                table.ClearMeshSlot(slot);
            table.EntryCount += mrAdded;
            table.Populated = true;
            return true;
        }

        static unsafe void PopulateNativeDrawTableSlot(NativeDrawTableState table, int slot, Renderer r, uint stamp, int frameCount,
            bool isShadows, byte passMode, List<string> passTags, int rangeLow, int rangeHigh, bool useSortLayer, bool useQueue,
            bool useFrontToBack, bool backToFront, bool lightmaps, bool probes, bool proxyVolumes, bool reflections,
            bool anyTextMesh, bool hasWindTrees, CameraContext context, List<DrawItem> listItems, RendererLists.TaggedStates tagged = null,
            bool excludeMotion = false)
        {
            if (isShadows) r.m_RenderedFrame = frameCount;
            uint windProfileId = 0u;
            Tree pendingWindMarkTree = null;
            if (r is MeshRenderer mr
                && mr.HasNoPropertyBlocks
                && mr.HasNoVertexStreams
                && mr.MaskInteraction == SpriteMaskInteraction.None
                && (!anyTextMesh || TextMesh.Of(mr.m_GameObject) == null)
                && (!hasWindTrees || SpeedTreeWindSystem.TryGetNativeWindProfile(mr, out windProfileId, out pendingWindMarkTree)))
            {
                var materials = mr.m_Materials;
                int matCount = materials.Length;
                if (matCount == 0)
                {
                    table.ClearMeshSlot(slot);
                    RenderWorldNative.DrawTableSetSlot(table.TableId, (uint)slot, stamp, RenderWorldNative.DrawSlotSkip, null, 0, 0,
                        ReadOnlySpan<NativeDrawEntry>.Empty, false, rangeLow, rangeHigh, useQueue, ZeroDistKey, ref s_Sequence);
                    table.Populated = true;
                    return;
                }
                bool allValid = true;
                for (int mi = 0; mi < matCount; mi++)
                {
                    var m = materials[mi];
                    if (m is null || m.m_Destroyed) { allValid = false; break; }
                }
                if (allValid)
                {
                    NativeSlotLighting slotLighting = default;
                    bool lightingOk = isShadows || BakedLighting.TryFillNativeSlotLighting(mr, lightmaps, probes, proxyVolumes, isSrp: true, ref slotLighting);
                    if (lightingOk && !isShadows && reflections)
                        lightingOk = ReflectionProbe.FillNativeSlotReflection(mr, srp: true, ref slotLighting);
                    slotLighting.WindProfileId = windProfileId;

                    bool usesCombined = mr.UsesCombinedStaticMesh(out var combined);
                    bool isStaticBatched = usesCombined && mr.m_StaticBatchSubMeshCount > 0;
                    Mesh mesh = usesCombined ? combined : mr.CachedFilterMesh();
                    if (mesh == null)
                    {
                        table.ClearMeshSlot(slot);
                        RenderWorldNative.DrawTableSetSlot(table.TableId, (uint)slot, stamp, RenderWorldNative.DrawSlotSkip, null, 0, 0,
                            ReadOnlySpan<NativeDrawEntry>.Empty, false, rangeLow, rangeHigh, useQueue, ZeroDistKey, ref s_Sequence);
                        table.Populated = true;
                        return;
                    }
                    if (lightingOk && !mesh.HasGraphicsBufferSync)
                    {
                        TransformHierarchyHeader* modelHeader = null;
                        uint modelSlot = 0;
                        int modelVersion = 0;
                        bool rootlessStatic = false;
                        bool hasModel = false;
                        bool mirrored = false;
                        Matrix4x4 model = default;
                        bool nativeTransformOk = true;

                        if (usesCombined)
                        {
                            var sbRoot = mr.m_StaticBatchRoot;
                            if (sbRoot == null)
                            {
                                rootlessStatic = true;
                                hasModel = false;
                                mirrored = false;
                            }
                            else
                            {
                                hasModel = true;
                                nativeTransformOk = sbRoot.TryGetNativeTransformHandle(out modelHeader, out modelSlot, out modelVersion);
                                if (nativeTransformOk)
                                {
                                    model = sbRoot.LocalToWorldFast;
                                    mirrored = IsMirrored(in model);
                                }
                            }
                        }
                        else
                        {
                            hasModel = true;
                            if (mr.m_StaticBatched && mr.m_StaticBatchRoot != null)
                            {
                                nativeTransformOk = false;
                            }
                            else
                            {
                                var modelTransform = mr.m_StaticBatched ? null : mr.transform;
                                if (modelTransform != null)
                                {
                                    nativeTransformOk = modelTransform.TryGetNativeTransformHandle(out modelHeader, out modelSlot, out modelVersion);
                                    if (nativeTransformOk)
                                    {
                                        model = mr.RenderMatrixFast;
                                        mirrored = IsMirrored(in model);
                                    }
                                }
                                else
                                {
                                    model = mr.RenderMatrixFast;
                                    mirrored = IsMirrored(in model);
                                }
                            }
                        }

                        if (nativeTransformOk)
                        {
                            if (s_PopulateEntriesScratch.Length < matCount)
                                s_PopulateEntriesScratch = new NativeDrawEntry[Math.Max(matCount, s_PopulateEntriesScratch.Length * 2)];
                            int submeshOffset = isStaticBatched ? mr.m_StaticBatchFirstSubMesh : 0;
                            int submeshLimit = isStaticBatched ? mr.m_StaticBatchSubMeshCount : -1;
                            int[] staticBatchSubmeshes = isStaticBatched ? mr.m_StaticBatchSubMeshes : null;
                            int submeshes = Math.Max(1, mesh.subMeshCount);
                            ulong meshHandle = 0UL;
                            bool meshPrepared = false;
                            ulong highKey = 0UL;
                            int sortLayerVal = mr.m_SortingLayerID == 0 ? 0 : SortingLayer.GetLayerValueFromID(mr.m_SortingLayerID);
                            int sortOrder = mr.m_SortingOrder;
                            int priority = mr.rendererPriority;
                            int sbRootId = usesCombined && mr.m_StaticBatchRoot != null ? mr.m_StaticBatchRoot.GetInstanceID() : 0;
                            uint rlm = mr.renderingLayerMask;
                            int rawLm = isShadows ? -1 : mr.lightmapIndex;
                            int lm = (rawLm >= 0 && rawLm < 0xFFFE) ? rawLm : -1;
                            uint lmBits = isShadows ? 0u : ((uint)(ushort)(lm + 1) << 2);
                            uint baseFlags = (hasModel ? RenderWorldNative.DrawEntryFlagHasModel : 0u)
                                | (mr.m_StaticBatched ? RenderWorldNative.DrawEntryFlagIsStaticBatched : 0u)
                                | (rootlessStatic ? RenderWorldNative.DrawEntryFlagRootlessStatic : 0u);
                            int addedCount = 0;
                            bool anyInRange = false;

                            bool checkMotionExclude = excludeMotion && mr.motionVectorGenerationMode != MotionVectorGenerationMode.Camera;
                            for (int mi = 0; mi < matCount; mi++)
                            {
                                var mat = materials[mi];
                                uint matSlot = GetOrRegisterDrawTableMaterial(table, mat, passMode, passTags, tagged);
                                ref readonly var cm = ref table.Materials[matSlot];
                                if (!cm.HasPass || cm.HasDisabled || (checkMotionExclude && cm.HasEnabledMotionVectorsPass)) continue;
                                if (cm.Queue >= rangeLow && cm.Queue <= rangeHigh) anyInRange = true;
                                if (!meshPrepared)
                                {
                                    meshPrepared = true;
                                    meshHandle = mesh.SyncFast();
                                    if (useSortLayer)
                                        highKey = ((ulong)((uint)sortLayerVal ^ 0x80000000u) << 32) | ((uint)sortOrder ^ 0x80000000u);
                                }
                                int localSubCount = submeshLimit > 0 ? submeshLimit : submeshes;
                                int localSub = Math.Min(mi, localSubCount - 1);
                                int submesh = staticBatchSubmeshes != null && localSub < staticBatchSubmeshes.Length
                                    ? Math.Min(staticBatchSubmeshes[localSub], submeshes - 1)
                                    : Math.Min(submeshOffset + localSub, submeshes - 1);
                                uint sbIndexStart = 0;
                                uint sbIndexCount = 0;
                                if (isStaticBatched)
                                {
                                    var (idxStart, idxCount, baseV) = mesh.UploadedIndexRange(submesh);
                                    if (baseV == 0 && idxCount > 0)
                                    {
                                        sbIndexStart = idxStart;
                                        sbIndexCount = idxCount;
                                    }
                                }
                                Unbound.Runtime.Profiling.RenderStats.MeasureMesh(mesh, submesh, 1, out long tris, out long verts);
                                bool keyMirrored = sbIndexCount > 0 && rootlessStatic ? false : mirrored;
                                uint stateBits = (keyMirrored ? 1u : 0u) | lmBits;
                                ulong stateMat = ((ulong)stateBits << 32) | ((uint)mat.GetInstanceID() ^ 0x80000000u);
                                uint submeshOrIndexStart = sbIndexCount > 0 ? sbIndexStart : (uint)submesh;
                                uint entryFlags = baseFlags | (cm.SupportsInstancing ? RenderWorldNative.DrawEntryFlagAutoInstancing : 0u);

                                s_PopulateEntriesScratch[addedCount++] = new NativeDrawEntry
                                {
                                    MeshHandle = meshHandle,
                                    MaterialHandle = cm.Handle,
                                    VariantKey = cm.VariantKey,
                                    HighKey = highKey,
                                    StateMat = stateMat,
                                    Triangles = tris,
                                    Vertices = verts,
                                    QueueKey = (uint)cm.Queue ^ 0x80000000u,
                                    ShaderIdKey = (uint)cm.ShaderId ^ 0x80000000u,
                                    SubmeshOrIndexStart = submeshOrIndexStart,
                                    Submesh = submesh,
                                    SbIndexStart = sbIndexStart,
                                    SbIndexCount = sbIndexCount,
                                    StaticBatchRootId = sbRootId,
                                    RenderingLayerMask = rlm,
                                    Queue = cm.Queue,
                                    PassCount = cm.PassCount,
                                    Flags = entryFlags,
                                    MaterialSlot = matSlot,
                                    RendererSlot = (uint)slot,
                                    ExplicitPass = GfxStream.TaggedPasses,
                                    ForwardAddPass = -1,
                                    SortingLayer = sortLayerVal,
                                    SortingOrder = sortOrder,
                                    RendererPriority = priority,
                                    TaggedBlockIdx = cm.TaggedBlockIdx,
                                    MaterialInstanceId = mat.SortMaterialInstanceId,
                                    Model = hasModel ? model : default,
                                };
                            }

                            if (pendingWindMarkTree != null)
                            {
                                if (addedCount > 0 && !anyInRange)
                                    return;
                                if (anyInRange)
                                    pendingWindMarkTree.m_DrawnWithWind = true;
                            }
                            float exactDist = (!isShadows && (useFrontToBack || backToFront) && addedCount > 0)
                                ? Distance(context, mr.BoundsFast.center)
                                : 0f;
                            uint distKey = (!isShadows && useFrontToBack && addedCount > 0)
                                ? ((uint)QuantizeOpaqueDistance(exactDist) ^ 0x80000000u)
                                : ZeroDistKey;
                            byte kind = addedCount == 0 ? RenderWorldNative.DrawSlotSkip : RenderWorldNative.DrawSlotNative;
                            RenderWorldNative.DrawTableSetSlot(table.TableId, (uint)slot, stamp, kind, modelHeader, modelSlot, modelVersion,
                                s_PopulateEntriesScratch.AsSpan(0, addedCount), appendKeys: addedCount > 0,
                                rangeLow, rangeHigh, useQueue, distKey, ref s_Sequence,
                                lighting: (slotLighting.Flags != 0 || slotLighting.WindProfileId != 0) ? &slotLighting : null, exactDistance: exactDist);
                            if (addedCount > 0)
                                table.RecordMeshSlot(slot, GetOrRegisterDrawTableMesh(table, mesh, meshHandle, isStaticBatched));
                            else
                                table.ClearMeshSlot(slot);
                            table.EntryCount += addedCount;
                            table.Populated = true;
                            return;
                        }
                    }
                }
            }

            table.ClearMeshSlot(slot);
            if (r is SkinnedMeshRenderer skinned)
            {
                if (TryPopulateSkinnedNativeDrawTableSlot(table, slot, skinned, stamp, isShadows, passMode, passTags, rangeLow, rangeHigh,
                    useSortLayer, useQueue, useFrontToBack, backToFront, lightmaps, probes, proxyVolumes, reflections, context, tagged, excludeMotion))
                    return;
                table.RemoveSkinnedSlot(slot);
            }

            uint fbMinEnc = 0u;
            int fbMaxEnc = 0;
            if (TryGetFallbackQueueRange(table, r, passMode, passTags, out int fbMinQ, out int fbMaxQ, out bool fbSkip))
            {
                if (fbSkip)
                {
                    RenderWorldNative.DrawTableSetSlot(table.TableId, (uint)slot, stamp, RenderWorldNative.DrawSlotSkip, null, 0, 0,
                        ReadOnlySpan<NativeDrawEntry>.Empty, false, rangeLow, rangeHigh, useQueue, ZeroDistKey, ref s_Sequence);
                    table.Populated = true;
                    return;
                }
                fbMinEnc = (uint)(fbMinQ + 1);
                fbMaxEnc = fbMaxQ + 1;
            }

            RenderWorldNative.DrawTableSetSlot(table.TableId, (uint)slot, stamp, RenderWorldNative.DrawSlotFallback, null, fbMinEnc, fbMaxEnc,
                ReadOnlySpan<NativeDrawEntry>.Empty, false, rangeLow, rangeHigh, useQueue, ZeroDistKey, ref s_Sequence);
            table.Populated = true;
            if (fbMaxEnc == 0 || (fbMinQ <= rangeHigh && fbMaxQ >= rangeLow))
            {
                try { r.CollectDraws(context, listItems); }
                catch (Exception e) { Debug.LogException(e, r); }
            }
        }

        /// <summary>Reads and tracks a fallback material's render queue and pass-match status
        /// without triggering shader instancing queries or material GPU syncs.</summary>
        static bool TryGetFallbackMaterialQueue(NativeDrawTableState table, Material mat, byte passMode, List<string> passTags,
            out int queue)
        {
            if (table.MaterialMap.TryGetValue(mat, out uint matSlot))
            {
                ref readonly var cm = ref table.Materials[matSlot];
                queue = cm.Queue;
                return cm.HasPass;
            }
            if (table.FallbackMaterialMap.TryGetValue(mat, out int fbSlot))
            {
                ref readonly var fm = ref table.FallbackMaterials[fbSlot];
                queue = fm.Queue;
                return fm.HasPass;
            }
            mat.Inherit();
            bool hasPass;
            if (passMode == RenderWorldNative.PassModeBuiltinForward)
            {
                var sh = mat.shader;
                if (sh != null && sh.IsLodHidden)
                {
                    queue = 0;
                    hasPass = false;
                }
                else
                {
                    queue = mat.QueueForDraw();
                    hasPass = true;
                }
            }
            else if (passMode == RenderWorldNative.PassModeExplicit)
            {
                hasPass = ShadowCaster(mat, out _, out _);
                queue = hasPass ? mat.QueueForDraw() : 0;
            }
            else
            {
                mat.GetTagListDrawInfo(passTags, out queue, out _, out _, out _, out _, out _, out hasPass);
            }
            int idx = table.FallbackMaterialCount++;
            if (idx >= table.FallbackMaterials.Length)
                Array.Resize(ref table.FallbackMaterials, Math.Max(16, table.FallbackMaterials.Length * 2));
            table.FallbackMaterials[idx] = new CachedFallbackDrawTableMaterial
            {
                Material = mat,
                Version = mat.m_Version,
                Queue = queue,
                HasPass = hasPass,
            };
            table.FallbackMaterialMap[mat] = idx;
            return hasPass;
        }

        /// <summary>Resolves the render-queue envelope across a fallback renderer's materials so
        /// native <c>DrawTable</c> collection can skip out-of-range fallback renderers (e.g.
        /// transparent particles during opaque passes) or mark pass-less renderers as skipped.</summary>
        static bool TryGetFallbackQueueRange(NativeDrawTableState table, Renderer r, byte passMode, List<string> passTags,
            out int minQ, out int maxQ, out bool skip)
        {
            minQ = int.MaxValue;
            maxQ = int.MinValue;
            skip = false;
            if (r is ParticleSystemRenderer psr)
            {
                psr.RequestStreamsIfPresent();
                var mats = psr.m_Materials;
                var mainMat = (mats.Length > 0 && mats[0] != null && !mats[0].m_Destroyed) ? mats[0] : Material.Error;
                var trailMat = (mats.Length > 1 && mats[1] != null && !mats[1].m_Destroyed) ? mats[1] : null;
                if (mainMat != null && !mainMat.m_Destroyed
                    && TryGetFallbackMaterialQueue(table, mainMat, passMode, passTags, out int mq))
                {
                    if (mq < minQ) minQ = mq;
                    if (mq > maxQ) maxQ = mq;
                }
                if (trailMat != null
                    && TryGetFallbackMaterialQueue(table, trailMat, passMode, passTags, out int tq))
                {
                    if (tq < minQ) minQ = tq;
                    if (tq > maxQ) maxQ = tq;
                }
                else if (trailMat == null && psr.HasTrailsEnabled)
                {
                    // Trails with null material may substitute the error material.
                    if (TryGetFallbackMaterialQueue(table, Material.Error, passMode, passTags, out int eq))
                    {
                        if (eq < minQ) minQ = eq;
                        if (eq > maxQ) maxQ = eq;
                    }
                }
                if (minQ > maxQ)
                {
                    skip = true;
                    minQ = 0;
                    maxQ = 0;
                    return true;
                }
                return minQ >= 0 && maxQ >= minQ && maxQ < int.MaxValue;
            }
            if (r is MeshRenderer || r is SkinnedMeshRenderer || r is SpriteRenderer || r is LineRenderer || r is TrailRenderer)
            {
                var mats = r.m_Materials;
                if (mats == null || mats.Length == 0)
                {
                    skip = true;
                    minQ = 0;
                    maxQ = 0;
                    return true;
                }
                for (int i = 0; i < mats.Length; i++)
                {
                    var mat = mats[i];
                    if (mat == null || mat.m_Destroyed)
                    {
                        // Missing material may render with Material.Error; stay conservative.
                        minQ = 0;
                        maxQ = 0;
                        return false;
                    }
                    if (!TryGetFallbackMaterialQueue(table, mat, passMode, passTags, out int mq))
                        continue;
                    if (mq < minQ) minQ = mq;
                    if (mq > maxQ) maxQ = mq;
                }
                if (minQ > maxQ)
                {
                    skip = true;
                    minQ = 0;
                    maxQ = 0;
                    return true;
                }
                return minQ >= 0 && maxQ >= minQ && maxQ < int.MaxValue;
            }
            minQ = 0;
            maxQ = 0;
            return false;
        }

        static unsafe bool TryPopulateSkinnedNativeDrawTableSlot(NativeDrawTableState table, int slot, SkinnedMeshRenderer smr, uint stamp,
            bool isShadows, byte passMode, List<string> passTags, int rangeLow, int rangeHigh, bool useSortLayer, bool useQueue,
            bool useFrontToBack, bool backToFront, bool lightmaps, bool probes, bool proxyVolumes, bool reflections, CameraContext context,
            RendererLists.TaggedStates tagged = null, bool excludeMotion = false)
        {
            if (!smr.TryGetCurrentPassSkinnedMesh(out var mesh, out var skinRoot))
                return false;
            var fullModel = skinRoot.LocalToWorldFast;
            bool unscaledModel = SkinnedMeshRenderer.UseUnscaledRigidRoot;
            var model = unscaledModel ? SkinnedMeshRenderer.SkinRootRigidMatrix(skinRoot) : fullModel;
            if (!skinRoot.TryGetNativeTransformHandle(out var modelHeader, out var modelSlot, out var modelVersion))
                return false;
            bool mirrored = IsMirrored(in fullModel);
            var materials = smr.m_Materials;
            int matCount = materials.Length;
            if (matCount == 0)
            {
                RenderWorldNative.DrawTableSetSlot(table.TableId, (uint)slot, stamp, RenderWorldNative.DrawSlotSkip, null, 0, 0,
                    ReadOnlySpan<NativeDrawEntry>.Empty, false, rangeLow, rangeHigh, useQueue, ZeroDistKey, ref s_Sequence);
                table.RecordSkinnedSlot(new CachedSkinnedSlot
                {
                    Slot = slot,
                    Renderer = smr,
                    SourceMesh = smr.m_Mesh,
                    SkinnedMesh = mesh,
                    MeshHandle = 0UL,
                    SubMeshCount = mesh.subMeshCount,
                    IndicesVersion = mesh.m_IndicesVersion,
                    VertexCount = mesh.vertexCount,
                    SkinRoot = skinRoot,
                    UnscaledModel = unscaledModel,
                    IsSkip = true,
                });
                table.SkinPass = SkinnedMeshRenderer.SkinPass;
                table.Populated = true;
                return true;
            }
            for (int mi = 0; mi < matCount; mi++)
            {
                var m = materials[mi];
                if (m is null || m.m_Destroyed) return false;
            }
            NativeSlotLighting slotLighting = default;
            if (!isShadows)
            {
                if (!BakedLighting.TryFillNativeSlotLighting(smr, lightmaps, probes, proxyVolumes, isSrp: true, ref slotLighting))
                    return false;
                if (reflections && !ReflectionProbe.FillNativeSlotReflection(smr, srp: true, ref slotLighting))
                    return false;
            }
            if (s_PopulateEntriesScratch.Length < matCount)
                s_PopulateEntriesScratch = new NativeDrawEntry[Math.Max(matCount, s_PopulateEntriesScratch.Length * 2)];
            int submeshes = Math.Max(1, mesh.subMeshCount);
            ulong meshHandle = 0UL;
            bool meshPrepared = false;
            ulong highKey = 0UL;
            int sortLayerVal = smr.m_SortingLayerID == 0 ? 0 : SortingLayer.GetLayerValueFromID(smr.m_SortingLayerID);
            int sortOrder = smr.m_SortingOrder;
            int priority = smr.rendererPriority;
            uint rlm = smr.renderingLayerMask;
            int rawLm = isShadows ? -1 : smr.lightmapIndex;
            int lm = (rawLm >= 0 && rawLm < 0xFFFE) ? rawLm : -1;
            uint lmBits = isShadows ? 0u : ((uint)(ushort)(lm + 1) << 2);
            uint entryFlags = RenderWorldNative.DrawEntryFlagHasModel
                | (unscaledModel ? RenderWorldNative.DrawEntryFlagUnscaledModel : 0u);
            int addedCount = 0;
            bool checkMotionExclude = excludeMotion && smr.motionVectorGenerationMode != MotionVectorGenerationMode.Camera;
            for (int mi = 0; mi < matCount; mi++)
            {
                var mat = materials[mi];
                uint matSlot = GetOrRegisterDrawTableMaterial(table, mat, passMode, passTags, tagged);
                ref readonly var cm = ref table.Materials[matSlot];
                if (!cm.HasPass || cm.HasDisabled || (checkMotionExclude && cm.HasEnabledMotionVectorsPass)) continue;
                if (!meshPrepared)
                {
                    meshPrepared = true;
                    meshHandle = mesh.SyncFast();
                    if (useSortLayer)
                        highKey = ((ulong)((uint)sortLayerVal ^ 0x80000000u) << 32) | ((uint)sortOrder ^ 0x80000000u);
                }
                int submesh = Math.Min(mi, submeshes - 1);
                Unbound.Runtime.Profiling.RenderStats.MeasureMesh(mesh, submesh, 1, out long tris, out long verts);
                uint stateBits = (mirrored ? 1u : 0u) | lmBits;
                ulong stateMat = ((ulong)stateBits << 32) | ((uint)mat.GetInstanceID() ^ 0x80000000u);
                s_PopulateEntriesScratch[addedCount++] = new NativeDrawEntry
                {
                    MeshHandle = meshHandle,
                    MaterialHandle = cm.Handle,
                    VariantKey = cm.VariantKey,
                    HighKey = highKey,
                    StateMat = stateMat,
                    Triangles = tris,
                    Vertices = verts,
                    QueueKey = (uint)cm.Queue ^ 0x80000000u,
                    ShaderIdKey = (uint)cm.ShaderId ^ 0x80000000u,
                    SubmeshOrIndexStart = (uint)submesh,
                    Submesh = submesh,
                    SbIndexStart = 0,
                    SbIndexCount = 0,
                    StaticBatchRootId = 0,
                    RenderingLayerMask = rlm,
                    Queue = cm.Queue,
                    PassCount = cm.PassCount,
                    Flags = entryFlags,
                    MaterialSlot = matSlot,
                    RendererSlot = (uint)slot,
                    ExplicitPass = GfxStream.TaggedPasses,
                    ForwardAddPass = -1,
                    SortingLayer = sortLayerVal,
                    SortingOrder = sortOrder,
                    RendererPriority = priority,
                    TaggedBlockIdx = cm.TaggedBlockIdx,
                    MaterialInstanceId = mat.SortMaterialInstanceId,
                    Model = model,
                };
            }
            float exactDist = (!isShadows && (useFrontToBack || backToFront) && addedCount > 0)
                ? Distance(context, smr.BoundsFast.center)
                : 0f;
            uint distKey = (!isShadows && useFrontToBack && addedCount > 0)
                ? ((uint)QuantizeOpaqueDistance(exactDist) ^ 0x80000000u)
                : ZeroDistKey;
            byte kind = addedCount == 0 ? RenderWorldNative.DrawSlotSkip : RenderWorldNative.DrawSlotNative;
            RenderWorldNative.DrawTableSetSlot(table.TableId, (uint)slot, stamp, kind, modelHeader, modelSlot, modelVersion,
                s_PopulateEntriesScratch.AsSpan(0, addedCount), appendKeys: addedCount > 0,
                rangeLow, rangeHigh, useQueue, distKey, ref s_Sequence,
                lighting: slotLighting.Flags != 0 ? &slotLighting : null, exactDistance: exactDist);
            table.RecordSkinnedSlot(new CachedSkinnedSlot
            {
                Slot = slot,
                Renderer = smr,
                SourceMesh = smr.m_Mesh,
                SkinnedMesh = mesh,
                MeshHandle = meshHandle,
                SubMeshCount = mesh.subMeshCount,
                IndicesVersion = mesh.m_IndicesVersion,
                VertexCount = mesh.vertexCount,
                SkinRoot = skinRoot,
                UnscaledModel = unscaledModel,
                IsSkip = addedCount == 0,
            });
            table.SkinPass = SkinnedMeshRenderer.SkinPass;
            table.EntryCount += addedCount;
            table.Populated = true;
            return true;
        }
    }
}
