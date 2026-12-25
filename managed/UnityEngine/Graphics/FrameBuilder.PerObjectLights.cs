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
        const int MaxPerObjectLights = 8;

        /// <summary>
        /// The per-object lights of a renderer list's draws, added to their properties: a
        /// renderer's at its bounds, a Graphics.DrawMesh draw's at the bounds it is culled by,
        /// never lightmapped. A draw's own block wins over them where it sets the same constants
        /// (unity_LightData zero in a block leaves a renderer and a Graphics.RenderMesh draw
        /// unlit: Unity 6000.0.71f1, tests/projects/urp light_data_block; URP's decals rely on it;
        /// unity_LightIndices, set with it, is taken to follow the same rule, unmeasured).
        /// The draws of one renderer or one call that share their block (and, queued, their
        /// bounds) share one answer.
        /// </summary>
        internal static void ApplyPerObjectLights(CullingData data, List<DrawItem> items, int mainLight, bool lightmaps)
        {
            var all = new int[items.Count];
            for (int i = 0; i < all.Length; i++) all[i] = i;
            ApplyPerObjectLights(data, items, all, mainLight, lightmaps);
        }

        /// <summary>The same for the draws at <paramref name="order"/>'s places, in that order.</summary>
        internal static void ApplyPerObjectLights(CullingData data, List<DrawItem> items, ReadOnlySpan<int> order, int mainLight, bool lightmaps) =>
            ApplyPerObjectLightsCore(data, items, order, mainLight, lightmaps, s_RendererPlainLights, s_RendererBaseLights, s_RendererLights, s_QueuedLights);

        static float MainLightWeightHoisted(int mainCullingMask, bool mainInLightmap, int layer, bool lightmapped) =>
            mainCullingMask != 0 && (mainCullingMask & (1 << layer)) != 0 && !(lightmapped && mainInLightmap) ? 1f : 0f;

        static void ApplyPerObjectLightsCore(CullingData data, List<DrawItem> items, ReadOnlySpan<int> order, int mainLight, bool lightmaps,
            Dictionary<Renderer, Dictionary<int, object>> rendererPlainLights,
            Dictionary<(Renderer Renderer, MaterialPropertyBlock Block), Dictionary<int, object>> rendererBaseLights,
            Dictionary<(Renderer Renderer, Dictionary<int, object> Own, MaterialPropertyBlock Block), Dictionary<int, object>> rendererLights,
            Dictionary<(Dictionary<int, object> Own, Bounds Bounds, int Layer, int Offset, int Count), Dictionary<int, object>> queuedLights)
        {
            if (order.Length == 0) return;
            rendererPlainLights.Clear();
            rendererBaseLights.Clear();
            rendererLights.Clear();
            queuedLights.Clear();
            try
            {
                bool measuredIndices = Compat.CullingIndexListsMeasured;
                int resolvedMain = Culling.ResolveMainLightIndex(data, mainLight);
                Light mainLightObj = resolvedMain >= 0 ? data.Lights[resolvedMain].light : null;
                int mainCullingMask = mainLightObj != null ? mainLightObj.cullingMask : 0;
                bool mainInLightmap = mainLightObj != null && InLightmap(mainLightObj);
                var span = CollectionsMarshal.AsSpan(items);
                for (int idx = 0; idx < order.Length; idx++)
                {
                    ref var item = ref span[order[idx]];
                    var r = item.Renderer;
                    if (r != null)
                    {
                        // The renderer's block is in the material it draws with (Renderer.DrawnMaterial).
                        var block = r.BlockOfDrawn(item.Material);
                        var own = item.Properties;
                        if (block == null && (own == null || own.Count == 0))
                        {
                            if (!rendererPlainLights.TryGetValue(r, out var plain))
                            {
                                bool lightmapped = lightmaps && r.lightmapIndex >= 0 && r.lightmapIndex < 0xFFFE;
                                int layer = r.m_GameObject.m_Layer;
                                float mainLit = MainLightWeightHoisted(mainCullingMask, mainInLightmap, layer, lightmapped);
                                if (measuredIndices && Culling.TryGetRendererLights(data, r, out int offset, out int count))
                                    plain = (lightmapped && data.HasSubtractiveLight)
                                        ? PerObjectLightsFromSliceFilteredFast(data, mainLit, offset, count, allowShared: true)
                                        : PerObjectLightsFromSliceFast(data, mainLit, offset, count, allowShared: true);
                                else
                                    plain = PerObjectLightsFast(data, r.BoundsFast, layer, lightmapped, mainLit,
                                        measuredIndices ? Culling.RendererLightOffset(data, r) : 0, allowShared: true);
                                rendererPlainLights[r] = plain;
                            }
                            item.Properties = plain;
                            continue;
                        }
                        var key = (r, own, block);
                        if (!rendererLights.TryGetValue(key, out var merged))
                        {
                            var baseKey = (r, block);
                            if (!rendererBaseLights.TryGetValue(baseKey, out var baseLights))
                            {
                                bool lightmapped = lightmaps && r.lightmapIndex >= 0 && r.lightmapIndex < 0xFFFE;
                                int layer = r.m_GameObject.m_Layer;
                                float mainLit = MainLightWeightHoisted(mainCullingMask, mainInLightmap, layer, lightmapped);
                                bool needMutable = block != null;
                                if (measuredIndices && Culling.TryGetRendererLights(data, r, out int offset, out int count))
                                    baseLights = (lightmapped && data.HasSubtractiveLight)
                                        ? PerObjectLightsFromSliceFilteredFast(data, mainLit, offset, count, allowShared: !needMutable)
                                        : PerObjectLightsFromSliceFast(data, mainLit, offset, count, allowShared: !needMutable);
                                else
                                    baseLights = PerObjectLightsFast(data, r.BoundsFast, layer, lightmapped, mainLit,
                                        measuredIndices ? Culling.RendererLightOffset(data, r) : 0, allowShared: !needMutable);
                                if (block != null)
                                    foreach (int id in s_PerObjectLightIds)
                                        if (block.TryGetBoxedValue(id, out var value)) baseLights[id] = value;
                                rendererBaseLights[baseKey] = baseLights;
                            }
                            if (own == null || own.Count == 0)
                                merged = baseLights;
                            else
                            {
                                merged = DrawPropertyPool.Copy(baseLights);
                                foreach (var p in own) merged[p.Key] = p.Value;
                                if (block != null)
                                    foreach (int id in s_PerObjectLightIds)
                                        if (block.TryGetBoxedValue(id, out var value)) merged[id] = value;
                            }
                            rendererLights[key] = merged;
                        }
                        item.Properties = merged;
                    }
                    else if (item.Lighting != null && !item.Dots.HasValue)
                    {
                        // (A BatchRendererGroup draw's lights are in its header.)
                        int qOffset = 0, qCount = 0;
                        bool hasSlice = measuredIndices && item.QueuedVisibleSlot > 0 && Culling.TryGetQueuedLights(data, item.QueuedVisibleSlot - 1, out qOffset, out qCount);
                        var key = (item.Properties, item.CullBounds, item.Layer, hasSlice ? qOffset : -1, hasSlice ? qCount : -1);
                        if (!queuedLights.TryGetValue(key, out var merged))
                        {
                            float mainLit = MainLightWeightHoisted(mainCullingMask, mainInLightmap, item.Layer, lightmapped: false);
                            bool hasOwn = item.Properties != null && item.Properties.Count > 0;
                            var perObject = hasSlice
                                ? PerObjectLightsFromSliceFast(data, mainLit, qOffset, qCount, allowShared: !hasOwn)
                                : PerObjectLightsFast(data, item.CullBounds, item.Layer, false, mainLit, 0, allowShared: !hasOwn);
                            merged = hasOwn ? OverOwnValues(perObject, item.Properties) : perObject;
                            queuedLights[key] = merged;
                        }
                        item.Properties = merged;
                    }
                }
            }
            finally
            {
                rendererPlainLights.Clear();
                rendererBaseLights.Clear();
                rendererLights.Clear();
                queuedLights.Clear();
            }
        }

        /// <summary>A draw's own (block) values written over its per-object lights.</summary>
        static Dictionary<int, object> OverOwnValues(Dictionary<int, object> perObject, Dictionary<int, object> own)
        {
            if (own != null)
                foreach (var p in own) perObject[p.Key] = p.Value;
            return perObject;
        }

        internal static void CollectLightCandidates(CullingData data, Bounds bounds, int layer, bool lightmapped, List<LightImportance.Candidate> candidates)
        {
            var prepared = Culling.EnsurePreparedLights(data, out _);
            CollectLightCandidatesPrepared(prepared, in bounds, layer, lightmapped, candidates);
        }

        internal static void CollectLightCandidatesPrepared(ReadOnlySpan<LightImportance.PreparedLight> prepared, in Bounds bounds, int layer, bool lightmapped, List<LightImportance.Candidate> candidates)
        {
            candidates.Clear();
            int layerBit = 1 << layer;
            var center = bounds.center;
            for (int i = 0; i < prepared.Length; i++)
            {
                ref readonly var p = ref prepared[i];
                if ((p.CullingMask & layerBit) == 0) continue;
                if (lightmapped && p.InLightmap) continue;
                if (!LightImportance.ReachesPrepared(in p, in bounds)) continue;
                candidates.Add(new LightImportance.Candidate(p.Index, LightImportance.ImportancePrepared(in p, center), candidates.Count));
            }
            LightImportance.Sort(candidates);
        }

        static float MainLightWeight(CullingData data, int layer, bool lightmapped, int mainLight)
        {
            int resolvedMain = Culling.ResolveMainLightIndex(data, mainLight);
            if (resolvedMain >= 0)
            {
                var main = data.Lights[resolvedMain].light;
                if (main != null && (main.cullingMask & (1 << layer)) != 0 && !(lightmapped && InLightmap(main))) return 1f;
            }
            return 0f;
        }

        static Dictionary<int, object> PerObjectLightsFromSliceFilteredFast(CullingData data, float mainLit, int offset, int count, bool allowShared)
        {
            Span<float> indices = stackalloc float[MaxPerObjectLights];
            var list = data.LightIndices;
            var inLm = data.LightInLightmap;
            int kept = 0;
            for (int k = 0; k < count; k++)
            {
                int idx = offset + k;
                if (inLm[idx] != 0) continue;
                if (kept < MaxPerObjectLights) indices[kept] = list[idx];
                kept++;
            }
            if (allowShared && kept == 0 && offset == 0)
                return mainLit != 0f ? s_ZeroLightsMainLit : s_ZeroLightsUnlit;
            var lights = DrawPropertyPool.Copy(null);
            lights[s_LightDataId] = DrawPropertyPool.Vector4Box(new Vector4(offset, kept, mainLit, 0f));
            lights[s_LightIndicesId] = DrawPropertyPool.Vector4Pair(
                new Vector4(indices[0], indices[1], indices[2], indices[3]),
                new Vector4(indices[4], indices[5], indices[6], indices[7]));
            return lights;
        }

        static Dictionary<int, object> PerObjectLightsFromSliceFast(CullingData data, float mainLit, int offset, int count, bool allowShared)
        {
            if (allowShared && count == 0 && offset == 0)
                return mainLit != 0f ? s_ZeroLightsMainLit : s_ZeroLightsUnlit;
            Span<float> indices = stackalloc float[MaxPerObjectLights];
            int copy = Math.Min(count, MaxPerObjectLights);
            var list = data.LightIndices;
            for (int k = 0; k < copy; k++) indices[k] = list[offset + k];
            var lights = DrawPropertyPool.Copy(null);
            lights[s_LightDataId] = DrawPropertyPool.Vector4Box(new Vector4(offset, count, mainLit, 0f));
            lights[s_LightIndicesId] = DrawPropertyPool.Vector4Pair(
                new Vector4(indices[0], indices[1], indices[2], indices[3]),
                new Vector4(indices[4], indices[5], indices[6], indices[7]));
            return lights;
        }

        internal static Dictionary<int, object> PerObjectLights(CullingData data, Bounds bounds, int layer, bool lightmapped, int mainLight, int lightOffset = 0) =>
            PerObjectLightsFast(data, bounds, layer, lightmapped, MainLightWeight(data, layer, lightmapped, mainLight), lightOffset, allowShared: false);

        static Dictionary<int, object> PerObjectLightsFast(CullingData data, Bounds bounds, int layer, bool lightmapped, float mainLit, int lightOffset, bool allowShared)
        {
            var candidates = s_LightCandidates;
            CollectLightCandidates(data, bounds, layer, lightmapped, candidates);
            Span<float> indices = stackalloc float[MaxPerObjectLights];
            int count = 0;
            for (int c = 0; c < candidates.Count; c++)
            {
                // The index map (the pipeline's) drops lights after the choice.
                int index = data.MapLightIndex(candidates[c].Index);
                if (index < 0) continue;
                if (count < MaxPerObjectLights) indices[count] = index;
                count++;
            }
            if (allowShared && count == 0 && lightOffset == 0)
                return mainLit != 0f ? s_ZeroLightsMainLit : s_ZeroLightsUnlit;
            var lights = DrawPropertyPool.Copy(null);
            lights[s_LightDataId] = DrawPropertyPool.Vector4Box(new Vector4(lightOffset, count, mainLit, 0f));
            lights[s_LightIndicesId] = DrawPropertyPool.Vector4Pair(
                new Vector4(indices[0], indices[1], indices[2], indices[3]),
                new Vector4(indices[4], indices[5], indices[6], indices[7]));
            return lights;
        }

        /// <summary>
        /// Whether a light's direct light is in the lightmaps, so lightmapped renderers get none
        /// of it at run time (unity_LightData.z 0 for the main light, left out of the per-object
        /// lights): a baked or mixed light of a Subtractive bake. Measured: tests/projects/urp
        /// per-object-constants.jsonl (Subtractive: the lightmapped renderers get neither the
        /// mixed sun nor the baked point light, the dynamic ones both; Shadowmask: every renderer
        /// gets both).
        /// </summary>
        internal static bool InLightmap(Light light)
        {
            if (light == null) return false;
            var baking = light.bakingOutput;
            return baking.isBaked && baking.lightmapBakeType != LightmapBakeType.Realtime
                && baking.mixedLightingMode == MixedLightingMode.Subtractive;
        }
    }
}
