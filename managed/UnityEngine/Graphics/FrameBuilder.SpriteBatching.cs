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
        static bool SameColorBits(in Color a, in Color b) =>
            BitConverter.SingleToInt32Bits(a.r) == BitConverter.SingleToInt32Bits(b.r)
            && BitConverter.SingleToInt32Bits(a.g) == BitConverter.SingleToInt32Bits(b.g)
            && BitConverter.SingleToInt32Bits(a.b) == BitConverter.SingleToInt32Bits(b.b)
            && BitConverter.SingleToInt32Bits(a.a) == BitConverter.SingleToInt32Bits(b.a);

        static bool SameMatrixBits(in Matrix4x4 a, in Matrix4x4 b) =>
            FloatBits.Same(a.m00, b.m00) && FloatBits.Same(a.m01, b.m01) && FloatBits.Same(a.m02, b.m02) && FloatBits.Same(a.m03, b.m03)
            && FloatBits.Same(a.m10, b.m10) && FloatBits.Same(a.m11, b.m11) && FloatBits.Same(a.m12, b.m12) && FloatBits.Same(a.m13, b.m13)
            && FloatBits.Same(a.m20, b.m20) && FloatBits.Same(a.m21, b.m21) && FloatBits.Same(a.m22, b.m22) && FloatBits.Same(a.m23, b.m23)
            && FloatBits.Same(a.m30, b.m30) && FloatBits.Same(a.m31, b.m31) && FloatBits.Same(a.m32, b.m32) && FloatBits.Same(a.m33, b.m33);

        static bool IsBatchableSpriteItem(in DrawItem item)
        {
            if (item.Dots.HasValue || item.Setup.HasValue || item.Submesh != 0 || item.StaticBatchIndexCount != 0 || item.Mesh == 0 || IsLit(in item))
                return false;
            if (item.CanvasDraw)
                return item.Tint == DrawTint.None && item.Renderer == null && item.Masked == null && SameColorBits(in item.Color, Color.white);
            return item.Tint == DrawTint.Vertices
                && (item.Renderer is SpriteRenderer || (item.Renderer == null && item.Masked is UnityEngine.Tilemaps.TilemapRenderer));
        }

        static int BuiltinActiveForwardPassCount(Material mat, ShaderPassInfo info)
        {
            if (info == null || !info.Found) return 1;
            var passes = info.ForwardPasses;
            if (!mat.HasDisabledPasses) return passes.Count;
            int active = 0;
            for (int k = 0; k < passes.Count; k++)
                if (!mat.PassDisabled(info.BuiltinLightMode(passes[k]))) active++;
            return active;
        }

        static bool CanStartSpriteBatch(in DrawItem head, Material effectiveMat, bool isSrp, bool hasOverride,
            out bool bakeColor, out bool mirrored, out Renderer masked, out SpriteMaskInteraction maskInteraction, out uint rlm)
        {
            bakeColor = false;
            mirrored = false;
            masked = null;
            maskInteraction = SpriteMaskInteraction.None;
            rlm = DefaultRenderingLayerMask;
            if (!Native.HasBuildAndUploadSpriteBatch || !IsBatchableSpriteItem(in head))
                return false;
            if (effectiveMat == null || effectiveMat.m_Destroyed) return false;
            var shader = effectiveMat.shader;
            if (shader == null || shader.IsLodHidden) return false;
            var info = ShaderPassInfo.Of(shader);
            if (info == null || info.DisablesBatching || info.HasGrabPass) return false;
            if (!isSrp && BuiltinActiveForwardPassCount(effectiveMat, info) != 1) return false;
            if (hasOverride && head.Renderer != null && !head.Renderer.HasNoPropertyBlocks)
                return false;
            if (head.CanvasDraw)
            {
                bakeColor = false;
                mirrored = false;
                masked = null;
                maskInteraction = SpriteMaskInteraction.None;
                rlm = head.RenderingLayerMask ?? DefaultRenderingLayerMask;
                return true;
            }
            bool usesSpriteColor = GraphicsSettings.currentRenderPipeline != null || (info != null && info.UsesSpriteColor);
            bakeColor = !usesSpriteColor;
            mirrored = IsMirrored(in head.Model);
            masked = head.Masked ?? head.Renderer;
            maskInteraction = masked != null ? masked.MaskInteraction : SpriteMaskInteraction.None;
            rlm = head.Renderer != null ? head.Renderer.renderingLayerMask : (head.RenderingLayerMask ?? DefaultRenderingLayerMask);
            return true;
        }

        static bool CanJoinSpriteBatch(in DrawItem head, ulong headMatHandle, bool headBakeColor, bool headMirrored,
            Renderer headMasked, SpriteMaskInteraction headMaskInteraction, uint headRlm,
            in DrawItem next, ulong nextMatHandle, bool hasOverride)
        {
            if (nextMatHandle != headMatHandle) return false;
            if (next.MainTexture != head.MainTexture) return false;
            if (next.CanvasDraw != head.CanvasDraw) return false;
            if (!IsBatchableSpriteItem(in next)) return false;
            if (next.GammaImgui != head.GammaImgui) return false;
            if (next.ClipEnabled != head.ClipEnabled || (head.ClipEnabled && next.Clip != head.Clip)) return false;
            if (head.CanvasDraw)
            {
                if (!SameMatrixBits(in head.Model, in next.Model)) return false;
            }
            else
            {
                if (IsMirrored(in next.Model) != headMirrored) return false;
                if (!headBakeColor && !SameColorBits(in head.Color, in next.Color)) return false;
                if (hasOverride && next.Renderer != null && !next.Renderer.HasNoPropertyBlocks) return false;
            }
            uint nextRlm = next.Renderer != null ? next.Renderer.renderingLayerMask : (next.RenderingLayerMask ?? DefaultRenderingLayerMask);
            if (nextRlm != headRlm) return false;
            var nextMasked = next.Masked ?? next.Renderer;
            var nextMaskInteraction = nextMasked != null ? nextMasked.MaskInteraction : SpriteMaskInteraction.None;
            if (nextMaskInteraction != headMaskInteraction) return false;
            if (!head.CanvasDraw
                && (headMaskInteraction != SpriteMaskInteraction.None || SpriteMasking.HasActiveMasks)
                && !SpriteMasking.HasSameCoveringMasks(in head, headMasked, in next, nextMasked))
                return false;
            if (!SameDrawProperties(head.Properties, next.Properties) || !ReferenceEquals(head.TypedProperties, next.TypedProperties))
                return false;
            return true;
        }

        static void EnsureSpriteBatchScratch(int runLen)
        {
            if (s_SpriteBatchItems.Length < runLen)
                s_SpriteBatchItems = new Native.NativeSpriteBatchItem[Math.Max(runLen, s_SpriteBatchItems.Length * 2)];
            if (s_SpriteBatchChunks.Length < runLen)
                s_SpriteBatchChunks = new Native.NativeSpriteBatchChunk[Math.Max(runLen, s_SpriteBatchChunks.Length * 2)];
        }

        [System.Runtime.CompilerServices.MethodImpl(System.Runtime.CompilerServices.MethodImplOptions.AggressiveInlining)]
        static void FillSpriteBatchItem(int slot, in DrawItem src, bool isCanvas, byte bakeByte, byte mirrorByte)
        {
            s_SpriteBatchItems[slot] = new Native.NativeSpriteBatchItem
            {
                MeshHandle = src.Mesh,
                Model = isCanvas ? s_IdentityMatrix : src.Model,
                Color = src.Color,
                BakeColor = bakeByte,
                Mirrored = mirrorByte,
            };
        }

        static int UploadSpriteBatchScratch(int runLen)
        {
            long t0 = StageProfile.BeginTimestamp();
            int n = Native.BuildAndUploadSpriteBatch(
                s_SpriteBatchItems.AsSpan(0, runLen),
                s_SpriteBatchChunks.AsSpan(0, runLen));
            if (t0 != 0L) StageProfile.AddOverlaySpriteBatchTicks(System.Diagnostics.Stopwatch.GetTimestamp() - t0);
            return n;
        }

        static DrawItem MakeMergedSpriteDrawItem(in DrawItem head, in Native.NativeSpriteBatchChunk chunk, bool bakeColor, bool mirrored)
        {
            var merged = head;
            merged.Mesh = chunk.MeshHandle;
            merged.Submesh = 0;
            merged.Triangles = chunk.Triangles;
            merged.Vertices = chunk.Vertices;
            if (!head.CanvasDraw)
            {
                merged.Model = mirrored ? s_MirrorXMatrix : s_IdentityMatrix;
                if (bakeColor)
                {
                    merged.Color = Color.white;
                    merged.Tint = DrawTint.None;
                }
            }
            return merged;
        }

        static bool TryEmitBuiltinSpriteBatch(ReadOnlySpan<DrawItem> items, int start, int end,
            RenderDispatchContext dispatch, out int consumed)
        {
            consumed = 0;
            ref readonly var head = ref items[start];
            if (!CanStartSpriteBatch(in head, head.Material, isSrp: false, hasOverride: false,
                out bool bakeColor, out bool mirrored, out var headMasked, out var headMaskInteraction, out uint headRlm))
                return false;
            ulong headMatHandle = s_MaterialHandles[start];
            int runLen = 1;
            for (int j = start + 1; j < end; j++)
            {
                if (!CanJoinSpriteBatch(in head, headMatHandle, bakeColor, mirrored, headMasked, headMaskInteraction, headRlm,
                    in items[j], s_MaterialHandles[j], hasOverride: false))
                    break;
                runLen++;
            }
            if (runLen < 2) return false;

            EnsureSpriteBatchScratch(runLen);
            byte bakeByte = bakeColor ? (byte)1 : (byte)0;
            byte mirrorByte = mirrored ? (byte)1 : (byte)0;
            bool isCanvas = head.CanvasDraw;
            for (int k = 0; k < runLen; k++)
                FillSpriteBatchItem(k, in items[start + k], isCanvas, bakeByte, mirrorByte);
            int chunkCount = UploadSpriteBatchScratch(runLen);
            if (chunkCount <= 0) return false;

            for (int c = 0; c < chunkCount; c++)
            {
                ref readonly var chunk = ref s_SpriteBatchChunks[c];
                int first = start + (int)chunk.FirstItem;
                if (chunk.MeshHandle == 0)
                {
                    int chunkEnd = first + (int)chunk.ItemCount;
                    for (int k = first; k < chunkEnd; k++)
                        EmitItem(in items[k], k, dispatch);
                }
                else
                {
                    var merged = MakeMergedSpriteDrawItem(in items[first], in chunk, bakeColor, mirrored);
                    EmitItem(in merged, first, dispatch);
                }
            }
            consumed = runLen;
            return true;
        }

        static bool TryEmitSrpSpriteBatch(ReadOnlySpan<DrawItem> emitItems, ReadOnlySpan<int> order, ReadOnlySpan<ulong> materialHandles,
            int start, int end, Material effectiveDrawMat, int pass, bool hasOverride,
            bool lightmaps, bool probes, bool proxyVolumes, bool checkReflectionProbes, bool checkWindTrees,
            bool measureDotsCrossFade, int drawnPasses, bool profileDraw, bool srpBatcherSetPass, int srpPassIndex,
            ref DrawKeywordTracker keywords, RenderDispatchContext dispatch, out int consumed)
        {
            consumed = 0;
            ref readonly var head = ref emitItems[order[start]];
            if (!CanStartSpriteBatch(in head, effectiveDrawMat, isSrp: true, hasOverride: hasOverride,
                out bool bakeColor, out bool mirrored, out var headMasked, out var headMaskInteraction, out uint headRlm))
                return false;
            ulong headMatHandle = materialHandles[start];
            int runLen = 1;
            for (int j = start + 1; j < end; j++)
            {
                if (!CanJoinSpriteBatch(in head, headMatHandle, bakeColor, mirrored, headMasked, headMaskInteraction, headRlm,
                    in emitItems[order[j]], materialHandles[j], hasOverride: hasOverride))
                    break;
                runLen++;
            }
            if (runLen < 2) return false;

            EnsureSpriteBatchScratch(runLen);
            byte bakeByte = bakeColor ? (byte)1 : (byte)0;
            byte mirrorByte = mirrored ? (byte)1 : (byte)0;
            bool isCanvas = head.CanvasDraw;
            for (int k = 0; k < runLen; k++)
                FillSpriteBatchItem(k, in emitItems[order[start + k]], isCanvas, bakeByte, mirrorByte);
            int chunkCount = UploadSpriteBatchScratch(runLen);
            if (chunkCount <= 0) return false;

            for (int c = 0; c < chunkCount; c++)
            {
                ref readonly var chunk = ref s_SpriteBatchChunks[c];
                int first = start + (int)chunk.FirstItem;
                if (chunk.MeshHandle == 0)
                {
                    int chunkEnd = first + (int)chunk.ItemCount;
                    for (int k = first; k < chunkEnd; k++)
                    {
                        EmitRendererListDraw(in emitItems[order[k]], effectiveDrawMat, materialHandles[k], pass,
                            lightmaps, probes, proxyVolumes, checkReflectionProbes, checkWindTrees,
                            measureDotsCrossFade, drawnPasses, profileDraw, srpBatcherSetPass, srpPassIndex, ref keywords, dispatch);
                    }
                }
                else
                {
                    var merged = MakeMergedSpriteDrawItem(in emitItems[order[first]], in chunk, bakeColor, mirrored);
                    EmitRendererListDraw(in merged, effectiveDrawMat, materialHandles[first], pass,
                        lightmaps, probes, proxyVolumes, checkReflectionProbes, checkWindTrees,
                        measureDotsCrossFade, drawnPasses, profileDraw, srpBatcherSetPass, srpPassIndex, ref keywords, dispatch);
                }
            }
            consumed = runLen;
            return true;
        }

        static unsafe bool TryEmitMixedSpriteBatch(ReadOnlySpan<DrawItem> emitItems, NativeEmitSegment* segmentsPtr,
            ReadOnlySpan<ulong> materialHandles, int startSeg, int segCount,
            bool lightmaps, bool probes, bool proxyVolumes, bool checkReflectionProbes, bool checkWindTrees,
            bool measureDotsCrossFade, int drawnPasses, bool srpBatcherSetPass, int srpPassIndex,
            ref DrawKeywordTracker keywords, RenderDispatchContext dispatch, out int consumed)
        {
            consumed = 0;
            int headFi = segmentsPtr[startSeg].FallbackIndex;
            if (headFi < 0) return false;
            ref readonly var head = ref emitItems[headFi];
            if (!CanStartSpriteBatch(in head, head.Material, isSrp: true, hasOverride: false,
                out bool bakeColor, out bool mirrored, out var headMasked, out var headMaskInteraction, out uint headRlm))
                return false;
            ulong headMatHandle = materialHandles[headFi];
            int runLen = 1;
            for (int sj = startSeg + 1; sj < segCount; sj++)
            {
                int nextFi = segmentsPtr[sj].FallbackIndex;
                if (nextFi < 0) break;
                if (!CanJoinSpriteBatch(in head, headMatHandle, bakeColor, mirrored, headMasked, headMaskInteraction, headRlm,
                    in emitItems[nextFi], materialHandles[nextFi], hasOverride: false))
                    break;
                runLen++;
            }
            if (runLen < 2) return false;

            EnsureSpriteBatchScratch(runLen);
            byte bakeByte = bakeColor ? (byte)1 : (byte)0;
            byte mirrorByte = mirrored ? (byte)1 : (byte)0;
            bool isCanvas = head.CanvasDraw;
            for (int k = 0; k < runLen; k++)
                FillSpriteBatchItem(k, in emitItems[segmentsPtr[startSeg + k].FallbackIndex], isCanvas, bakeByte, mirrorByte);
            int chunkCount = UploadSpriteBatchScratch(runLen);
            if (chunkCount <= 0) return false;

            for (int c = 0; c < chunkCount; c++)
            {
                ref readonly var chunk = ref s_SpriteBatchChunks[c];
                int firstSeg = startSeg + (int)chunk.FirstItem;
                int firstFi = segmentsPtr[firstSeg].FallbackIndex;
                if (chunk.MeshHandle == 0)
                {
                    int endSeg = firstSeg + (int)chunk.ItemCount;
                    for (int k = firstSeg; k < endSeg; k++)
                    {
                        int fi = segmentsPtr[k].FallbackIndex;
                        EmitRendererListDraw(in emitItems[fi], emitItems[fi].Material, materialHandles[fi], GfxStream.TaggedPasses,
                            lightmaps, probes, proxyVolumes, checkReflectionProbes, checkWindTrees,
                            measureDotsCrossFade, drawnPasses, profileDraw: true, srpBatcherSetPass, srpPassIndex, ref keywords, dispatch);
                    }
                }
                else
                {
                    var merged = MakeMergedSpriteDrawItem(in emitItems[firstFi], in chunk, bakeColor, mirrored);
                    EmitRendererListDraw(in merged, merged.Material, materialHandles[firstFi], GfxStream.TaggedPasses,
                        lightmaps, probes, proxyVolumes, checkReflectionProbes, checkWindTrees,
                        measureDotsCrossFade, drawnPasses, profileDraw: true, srpBatcherSetPass, srpPassIndex, ref keywords, dispatch);
                }
            }
            consumed = runLen;
            return true;
        }

        static unsafe bool TryEmitBuiltinMixedSpriteBatch(ReadOnlySpan<DrawItem> emitItems, NativeEmitSegment* segmentsPtr,
            ReadOnlySpan<ulong> materialHandles, int startSeg, int segCount, RenderDispatchContext dispatch, out int consumed)
        {
            consumed = 0;
            int headFi = segmentsPtr[startSeg].FallbackIndex;
            if (headFi < 0) return false;
            ref readonly var head = ref emitItems[headFi];
            if (!CanStartSpriteBatch(in head, head.Material, isSrp: false, hasOverride: false,
                out bool bakeColor, out bool mirrored, out var headMasked, out var headMaskInteraction, out uint headRlm))
                return false;
            ulong headMatHandle = materialHandles[headFi];
            int runLen = 1;
            for (int sj = startSeg + 1; sj < segCount; sj++)
            {
                int nextFi = segmentsPtr[sj].FallbackIndex;
                if (nextFi < 0) break;
                if (!CanJoinSpriteBatch(in head, headMatHandle, bakeColor, mirrored, headMasked, headMaskInteraction, headRlm,
                    in emitItems[nextFi], materialHandles[nextFi], hasOverride: false))
                    break;
                runLen++;
            }
            if (runLen < 2) return false;

            EnsureSpriteBatchScratch(runLen);
            byte bakeByte = bakeColor ? (byte)1 : (byte)0;
            byte mirrorByte = mirrored ? (byte)1 : (byte)0;
            bool isCanvas = head.CanvasDraw;
            for (int k = 0; k < runLen; k++)
                FillSpriteBatchItem(k, in emitItems[segmentsPtr[startSeg + k].FallbackIndex], isCanvas, bakeByte, mirrorByte);
            int chunkCount = UploadSpriteBatchScratch(runLen);
            if (chunkCount <= 0) return false;

            for (int c = 0; c < chunkCount; c++)
            {
                ref readonly var chunk = ref s_SpriteBatchChunks[c];
                int firstSeg = startSeg + (int)chunk.FirstItem;
                int firstFi = segmentsPtr[firstSeg].FallbackIndex;
                if (chunk.MeshHandle == 0)
                {
                    int endSeg = firstSeg + (int)chunk.ItemCount;
                    for (int k = firstSeg; k < endSeg; k++)
                    {
                        int fi = segmentsPtr[k].FallbackIndex;
                        EmitItemWithHandle(in emitItems[fi], materialHandles[fi], dispatch);
                    }
                }
                else
                {
                    var merged = MakeMergedSpriteDrawItem(in emitItems[firstFi], in chunk, bakeColor, mirrored);
                    EmitItemWithHandle(in merged, materialHandles[firstFi], dispatch);
                }
            }
            consumed = runLen;
            return true;
        }

        [System.Runtime.CompilerServices.MethodImpl(System.Runtime.CompilerServices.MethodImplOptions.AggressiveInlining)]
        static ulong MixSrpSetPassKey(ulong variantKey, bool windingFlip, uint drawMode)
        {
            if (variantKey == 0UL) return 0UL;
            ulong h = (variantKey ^ ((drawMode << 1) | (windingFlip ? 1u : 0u))) * 1099511628211UL;
            return h == 0UL ? 1UL : h;
        }
    }
}
