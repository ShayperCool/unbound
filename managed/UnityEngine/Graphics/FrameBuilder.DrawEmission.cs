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
        /// <summary>Several passes of one material drawn by a pass-tag list take its first pass's
        /// state block (they are drawn together).</summary>
        static void WarnSharedPassTagOnce()
        {
            if (s_WarnedSharedPassTag) return;
            s_WarnedSharedPassTag = true;
            Debug.LogWarning("Unbound: a renderer list with per-pass-tag state blocks draws several passes of a material: they all take the first pass's block.");
        }

        /// <summary>Switches a renderer list's per-tag state block when the next draw's differs.</summary>
        static void SelectTaggedState(RendererLists.TaggedStates tagged, Material material, int pass, ref int block)
        {
            int next = tagged.IndexFor(material, pass);
            if (next == block) return;
            GfxStream.StateOverride(tagged.Block(next));
            block = next;
        }

        /// <summary>Whether a renderer list leaves a collected draw out: outside its queues or
        /// LightModes, excluded by <see cref="FilteringSettings.excludeMotionVectorObjects"/>
        /// (for ordinary renderers, mode != Camera with an enabled MotionVectors pass, measured on
        /// Unity 6000.0.71f1, tests/projects/renderparams; for BatchRendererGroup commands on
        /// Unity 6000.0, a SubShader MotionVectors pass with either HasMotion or the pass enabled on
        /// the material, tests/projects/brgcrossfade), or with every matching pass disabled by the
        /// material (an override draws the eligible object even so, and so does an object that moved
        /// its motion vector pass).</summary>
        internal static bool LeftOut(in DrawItem item, RenderQueueRange range, in DrawingSettings drawing, bool motion, bool excludeMotion = false) =>
            LeftOutCore(in item, range, in drawing, motion, excludeMotion, s_PassTagScratch, null);

        static bool ExcludedByMotion(in DrawItem item)
        {
            if (item.Dots.HasValue && Compat.RenderingMeasured)
                return HasMotionVectorsPass(item.Material) && (item.Dots.Value.HasMotion || !item.Material.PassDisabled("MotionVectors"));
            var mode = item.Renderer != null ? item.Renderer.motionVectorGenerationMode : item.MotionVectorMode;
            return mode != MotionVectorGenerationMode.Camera && HasEnabledMotionVectorsPass(item.Material);
        }

        static bool LeftOutCore(in DrawItem item, RenderQueueRange range, in DrawingSettings drawing, bool motion, bool excludeMotion,
            List<string> passTags, CameraContext.RendererListScratch scratch)
        {
            if (excludeMotion && ExcludedByMotion(in item)) return true;
            if (item.Queue < range.lowerBound || item.Queue > range.upperBound) return true;
            var shader = item.Material.shader;
            if (shader != null && shader.IsLodHidden) return true;
            var info = ShaderPassInfo.Of(shader);
            if (info == null) return false;
            bool hasPass = scratch != null ? MatchListPasses(info, scratch).HasAny : info.HasPassFor(passTags);
            if (!hasPass) return true;
            return drawing.overrideMaterial == null && drawing.overrideShader == null && item.Material.HasDisabledPasses
                && TaggedPasses(item.Material, info, passTags).Count == 0 && !(motion && MovingObject(item));
        }

        /// <summary>Whether <paramref name="material"/> has an enabled MotionVectors pass in its
        /// active SubShader (measured on Unity 6000.0.71f1, tests/projects/renderparams
        /// <c>srp.exclMv.*</c>: both a disabled MotionVectors pass and a shader without a
        /// MotionVectors pass are not excluded by <see cref="FilteringSettings.excludeMotionVectorObjects"/>).</summary>
        static bool HasEnabledMotionVectorsPass(Material material)
        {
            if (material == null) return true;
            if (material.PassDisabled("MotionVectors")) return false;
            return HasMotionVectorsPass(material);
        }

        /// <summary>Whether <paramref name="material"/>'s active SubShader declares a drawable
        /// MotionVectors pass.</summary>
        static bool HasMotionVectorsPass(Material material)
        {
            if (material == null) return true;
            var info = ShaderPassInfo.Of(material.shader);
            if (info == null) return true;
            for (int p = 0; p < info.Passes.Count; p++)
                if (info.CanDraw(p) && info.LightMode(p) == "MotionVectors") return true;
            return false;
        }

        /// <summary>The passes a renderer list draws of a material: per LightMode of the list in
        /// order, the first pass with it, unless the material disables that LightMode (and
        /// <paramref name="includeDisabled"/> is false).</summary>
        internal static List<int> TaggedPasses(Material material, ShaderPassInfo info, List<string> lightModes, bool includeDisabled = false)
        {
            s_TaggedScratch.Clear();
            foreach (var mode in lightModes)
            {
                if (!includeDisabled && material.PassDisabled(mode)) continue;
                for (int p = 0; p < info.Passes.Count; p++)
                {
                    if (!info.CanDraw(p) || info.LightMode(p) != mode) continue;
                    if (!s_TaggedScratch.Contains(p)) s_TaggedScratch.Add(p);
                    break;
                }
            }
            return s_TaggedScratch;
        }

        /// <summary>A renderer's built-in forward passes: all of them at once, or one by one
        /// leaving out the LightModes its material disables.</summary>
        static void EmitForward(in DrawItem item, ulong material, bool lightmaps = true, bool probes = true,
            DrawPropertyBuffer extra = null, string extraKeyword = null, string extraKeyword2 = null,
            RenderDispatchContext dispatch = RenderDispatchContext.Unknown)
        {
            var info = item.Material.HasDisabledPasses ? ShaderPassInfo.Of(item.Material.shader) : null;
            if (info == null)
            {
                EmitDraw(item, material, GfxStream.ForwardPasses, lightmaps, probes, extra, extraKeyword, extraKeyword2, dispatch: dispatch,
                    passes: item.Material.shader?.PassInfo is { Found: true } drawn ? drawn.ForwardPasses.Count : 1);
                return;
            }
            foreach (var p in info.ForwardPasses)
                if (!item.Material.PassDisabled(info.BuiltinLightMode(p)))
                    EmitDraw(item, material, p, lightmaps, probes, extra, extraKeyword, extraKeyword2, dispatch: dispatch);
        }

        /// <summary>Renderers drawn as meshes are: lit by the forward lights, with baked lighting and
        /// shadows (mesh, skinned mesh and terrain renderers).</summary>
        internal static bool IsMeshLike(Renderer renderer) => renderer is MeshRenderer || renderer is SkinnedMeshRenderer || renderer is TerrainRenderer || renderer is TreeRenderer
            || renderer is BillboardRenderer;

        /// <summary>The renderingLayerMask the renderer's draws get without one of their own: the
        /// native draw's unity_RenderingLayer default.</summary>
        const uint DefaultRenderingLayerMask = 1u;

        static Dictionary<int, object> SingleRenderingLayerProps(uint mask)
        {
            if (!s_RenderingLayerSingleProps.TryGetValue(mask, out var dict))
            {
                if (!s_RenderingLayerValues.TryGetValue(mask, out var value))
                    s_RenderingLayerValues[mask] = value = new Vector4(BitConverter.Int32BitsToSingle((int)mask), 0f, 0f, 0f);
                dict = new Dictionary<int, object>(1) { [s_RenderingLayerId] = value };
                s_RenderingLayerSingleProps[mask] = dict;
            }
            return dict;
        }

        /// <summary>A draw's properties with its rendering layer mask (a renderer's, or a
        /// Graphics.RenderMesh draw's RenderParams.renderingLayerMask) as unity_RenderingLayer.x,
        /// the mask's bits as a float, as URP's shaders read it with asuint: URP's light layers
        /// light a renderer by it (Unity 6000.0.71f1, tests/projects/urp paths-opengl
        /// light_layers). In Built-in RP (<paramref name="srp"/> == false) on measured releases,
        /// per-renderer masks are not attached; <see cref="GfxStream.SyncDefaultRenderingLayer"/>
        /// emits <c>DefaultRenderingLayer(0)</c> for the pipeline-level default
        /// <c>unity_RenderingLayer = 0</c> across all Built-in draw paths (measured:
        /// tests/projects/renderparams <c>builtin.rlm.*</c>). A mask equal to the native default, or
        /// no mask (an engine-made draw), keeps the properties as they are. The draw's own value of
        /// the constant wins (Unbound's choice, as for unity_LightData in a block; unmeasured for
        /// this constant).</summary>
        internal static bool TryGetRenderingLayerValue(uint renderingLayerMask, bool srp, out int propertyId, out Vector4 value)
        {
            if ((!srp && Compat.RenderingMeasured) || renderingLayerMask == DefaultRenderingLayerMask)
            {
                propertyId = 0;
                value = default;
                return false;
            }
            propertyId = s_RenderingLayerId;
            value = new Vector4(BitConverter.Int32BitsToSingle((int)renderingLayerMask), 0f, 0f, 0f);
            return true;
        }

        internal static Dictionary<int, object> WithRenderingLayer(uint? renderingLayerMask, Dictionary<int, object> properties, bool srp = true)
        {
            bool owned = false;
            return WithRenderingLayer(renderingLayerMask, properties, ref owned, srp);
        }

        internal static Dictionary<int, object> WithRenderingLayer(uint? renderingLayerMask, Dictionary<int, object> properties, ref bool owned, bool srp = true)
        {
            if ((!srp && Compat.RenderingMeasured) || renderingLayerMask is not uint mask) return properties;
            if (mask == DefaultRenderingLayerMask || (properties != null && properties.ContainsKey(s_RenderingLayerId))) return properties;
            if (!s_RenderingLayerValues.TryGetValue(mask, out var value))
                s_RenderingLayerValues[mask] = value = new Vector4(BitConverter.Int32BitsToSingle((int)mask), 0f, 0f, 0f);
            var merged = DrawPropertyPool.EnsureMutable(properties, ref owned);
            merged[s_RenderingLayerId] = value;
            return merged;
        }

        /// <summary>Applies per-renderer baked lighting, probes, and wind to a draw's properties
        /// (shared by mesh-like renderers and <see cref="UnityEngine.VFX.VFXRenderer"/>).</summary>
        internal static Dictionary<int, object> ApplyRendererLighting(Renderer renderer, Material material,
            Dictionary<int, object> properties, List<string> keywords, bool lightmaps, bool probes, bool proxyVolumes, bool srp,
            bool reflectionProbes = true)
        {
            bool owned = false;
            uint bits = 0;
            DrawPropertyBuffer typed = null;
            try
            {
                properties = ApplyRendererLightingCore(renderer, material, properties, ref typed, ref owned, ref bits, lightmaps, probes, proxyVolumes, srp,
                    reflectionProbes && ReflectionProbe.HasEnabledProbes, SpeedTreeWindSystem.HasWindTrees);
                if (typed != null && typed.Count > 0)
                {
                    properties = DrawPropertyPool.EnsureMutable(properties, ref owned);
                    typed.CopyTo(properties);
                }
                BakedLighting.AppendKeywordBits(bits, keywords);
                return properties;
            }
            finally
            {
                s_WindProperties.Clear();
            }
        }

        static Dictionary<int, object> ApplyRendererLightingCore(Renderer renderer, Material material,
            Dictionary<int, object> properties, ref DrawPropertyBuffer typedProperties, ref bool owned, ref uint keywordBits,
            bool lightmaps, bool probes, bool proxyVolumes, bool srp, bool checkReflectionProbes, bool checkWindTrees)
        {
            if (IsMeshLike(renderer))
            {
                if (lightmaps || probes)
                    properties = BakedLighting.Apply(renderer, properties, ref owned, ref keywordBits, lightmaps, probes, proxyVolumes);
                if (s_ShadowmaskLight != null)
                    properties = BakedLighting.ApplyShadowmask(renderer, s_ShadowmaskLight, lightmaps, properties, ref owned, ref keywordBits, s_ShadowmaskLightScreenShadows);
                if (checkReflectionProbes)
                    properties = ReflectionProbe.Apply(renderer, properties, ref owned, srp);
                if (checkWindTrees || renderer is TreeRenderer)
                    typedProperties = SpeedTreeWindSystem.ApplyToBuffer(renderer, material, typedProperties, s_WindProperties);
            }
            else if (probes && renderer is UnityEngine.VFX.VFXRenderer && Compat.RenderingMeasured)
            {
                properties = BakedLighting.Apply(renderer, properties, ref owned, ref keywordBits, lightmaps: false, probes, proxyVolumes);
            }
            return properties;
        }

        /// <summary>Tracks draw-scoped keyword overrides across consecutive draws in a renderer list
        /// so identical consecutive draws emit zero <see cref="GfxStream.Keyword"/> commands.</summary>
        internal struct DrawKeywordTracker
        {
            readonly uint m_GlobalBits;
            uint m_CurrentBits;

            DrawKeywordTracker(uint globalBits)
            {
                m_GlobalBits = globalBits;
                m_CurrentBits = globalBits;
            }

            internal static DrawKeywordTracker Capture()
            {
                uint bits = 0;
                var globals = Shader.s_GlobalKeywords;
                if (globals.Count > 0)
                {
                    var names = BakedLighting.DrawKeywordNames;
                    for (int i = 0; i < BakedLighting.DrawKeywordCount; i++)
                        if (globals.Contains(names[i])) bits |= 1u << i;
                }
                return new DrawKeywordTracker(bits);
            }

            internal uint GlobalBits => m_GlobalBits;

            internal void Apply(uint targetBits)
            {
                uint diff = m_CurrentBits ^ targetBits;
                if (diff == 0) return;
                EmitDiff(diff, targetBits);
                m_CurrentBits = targetBits;
            }

            internal void RestoreGlobals()
            {
                uint diff = m_CurrentBits ^ m_GlobalBits;
                if (diff == 0) return;
                EmitDiff(diff, m_GlobalBits);
                m_CurrentBits = m_GlobalBits;
            }

            static void EmitDiff(uint diff, uint target)
            {
                var names = BakedLighting.DrawKeywordNames;
                while (diff != 0)
                {
                    int bit = System.Numerics.BitOperations.TrailingZeroCount(diff);
                    GfxStream.Keyword(names[bit], (target & (1u << bit)) != 0);
                    diff &= diff - 1;
                }
            }
        }

        /// <summary>Computes the SRP Batcher SetPass grouping key for a draw when SRP Batcher is
        /// active: combines the material's pass-specific shader/keyword/render-state variant key
        /// with effective winding flip and instancing mode so materials sharing the exact same
        /// shader pipeline share one SetPass call.</summary>
        static ulong ComputeSrpSetPassKey(Material effectiveMat, int srpPassIndex, bool windingFlip, uint drawMode)
        {
            if (effectiveMat == null) return 0;
            ulong vk = effectiveMat.SrpVariantKeyForPass(srpPassIndex, out _);
            if (vk == 0) return 0;
            ulong h = (vk ^ ((drawMode << 1) | (windingFlip ? 1u : 0u))) * 1099511628211UL;
            return h == 0 ? 1UL : h;
        }

        static bool IsNonColorLightMode(string tag)
        {
            if (string.IsNullOrEmpty(tag)) return false;
            return tag.Equals("ShadowCaster", StringComparison.OrdinalIgnoreCase)
                || tag.Equals("DepthOnly", StringComparison.OrdinalIgnoreCase)
                || tag.Equals("DepthNormals", StringComparison.OrdinalIgnoreCase)
                || tag.Equals("DepthNormalsOnly", StringComparison.OrdinalIgnoreCase)
                || tag.Equals("MotionVectors", StringComparison.OrdinalIgnoreCase)
                || tag.Equals("Meta", StringComparison.OrdinalIgnoreCase)
                || tag.Equals("UniversalGBuffer", StringComparison.OrdinalIgnoreCase)
                || tag.Equals("GBuffer", StringComparison.OrdinalIgnoreCase)
                || tag.Equals("Deferred", StringComparison.OrdinalIgnoreCase)
                || tag.Equals("SceneSelectionPass", StringComparison.OrdinalIgnoreCase)
                || tag.Equals("Picking", StringComparison.OrdinalIgnoreCase);
        }

        internal static RenderDispatchContext ComputeSrpDispatchContext(bool isShadows, bool isMotion, List<string> passTags, RenderQueueRange range)
        {
            if (isShadows || isMotion) return RenderDispatchContext.NoSpriteMasking;
            if (passTags != null && passTags.Count > 0)
            {
                bool allNonColor = true;
                for (int i = 0; i < passTags.Count; i++)
                {
                    if (!IsNonColorLightMode(passTags[i]))
                    {
                        allNonColor = false;
                        break;
                    }
                }
                if (allNonColor) return RenderDispatchContext.NoSpriteMasking;
            }
            return range.upperBound <= (int)RenderQueue.GeometryLast
                ? RenderDispatchContext.SrpOpaque
                : RenderDispatchContext.Unknown;
        }

        /// <summary>Emits a single draw inside <see cref="DrawRendererList"/> with single-copy
        /// property assembly and coalesced draw-scoped keywords.</summary>
        static void EmitRendererListDraw(in DrawItem item, Material effectiveMat, ulong material, int pass, bool lightmaps, bool probes,
            bool proxyVolumes, bool checkReflectionProbes, bool checkWindTrees, bool measureDotsCrossFade,
            int passes, bool profileDraw, bool srpBatcherSetPass, int srpPassIndex, ref DrawKeywordTracker keywords,
            RenderDispatchContext dispatch = RenderDispatchContext.Unknown)
        {
            bool needLighting = lightmaps || probes || checkReflectionProbes || checkWindTrees || s_ShadowmaskLight != null;
            var renderer = item.Renderer;
            uint rlm = renderer != null ? renderer.renderingLayerMask : (item.RenderingLayerMask ?? DefaultRenderingLayerMask);
            bool needPool;
            if (renderer != null)
            {
                needPool = needLighting || rlm != DefaultRenderingLayerMask || renderer is TreeRenderer;
            }
            else
            {
                var lighting = item.Lighting;
                needPool = rlm != DefaultRenderingLayerMask
                    || (lighting != null
                        && ((lightmaps && lighting.LightmapIndex >= 0)
                            || (probes && lighting.Probes == LightProbeUsage.BlendProbes)
                            || (checkReflectionProbes && lighting.Reflections != ReflectionProbeUsage.Off)));
            }
            var pooled = needPool ? DrawPropertyPool.Begin() : default;
            try
            {
                Describe(item);
                s_DrawCount++;
                var properties = item.Properties;
                var typedProperties = item.TypedProperties;
                bool owned = false;
                uint targetBits = keywords.GlobalBits;
                if (renderer != null)
                {
                    if (needLighting || renderer is TreeRenderer)
                        properties = ApplyRendererLightingCore(renderer, item.Material, properties, ref typedProperties, ref owned, ref targetBits,
                            lightmaps, probes, proxyVolumes, srp: true, checkReflectionProbes, checkWindTrees);
                    if (rlm != DefaultRenderingLayerMask)
                        properties = WithRenderingLayer(rlm, properties, ref owned, srp: true);
                }
                else
                {
                    if (item.Lighting != null)
                    {
                        var lighting = item.Lighting;
                        if (lightmaps && lighting.LightmapIndex >= 0)
                            properties = BakedLighting.ApplyLightmap(lighting.LightmapIndex, properties, ref owned, ref targetBits);
                        else if (probes && lighting.Probes == LightProbeUsage.BlendProbes)
                            properties = BakedLighting.ApplyProbes(lighting.Anchor != null ? lighting.Anchor.position : lighting.ProbePosition ?? item.Bounds.center, properties, ref owned);
                        if (checkReflectionProbes && lighting.Reflections != ReflectionProbeUsage.Off)
                            properties = ReflectionProbe.Apply(item.Bounds, lighting.Reflections, properties, ref owned, srp: true);
                    }
                    if (item.RenderingLayerMask is uint qRlm && qRlm != DefaultRenderingLayerMask)
                        properties = WithRenderingLayer(qRlm, properties, ref owned, srp: true);
                }
                if (item.CanvasDraw)
                    targetBits &= ~BakedLighting.KeywordUiClipRect;
                bool hasDots = item.Dots.HasValue;
                if (hasDots && measureDotsCrossFade)
                {
                    if (item.Dots.Value.LodCrossFadeKeyword) targetBits |= BakedLighting.KeywordLodFadeCrossFade;
                    else targetBits &= ~BakedLighting.KeywordLodFadeCrossFade;
                }
                var masked = item.Masked ?? renderer;
                bool allowSpriteMasks = dispatch != RenderDispatchContext.NoSpriteMasking;
                bool hasMaskInteraction = allowSpriteMasks && masked != null && masked.MaskInteraction != SpriteMaskInteraction.None;
                bool syncMasks = hasMaskInteraction || (allowSpriteMasks && !item.CanvasDraw && masked != null && SpriteMasking.NeedsSync(in item, masked, dispatch));
                RenderStateBlock? previousState = null;
                if (syncMasks)
                {
                    keywords.RestoreGlobals();
                    previousState = SpriteMasking.Before(item, masked, dispatch);
                }
                keywords.Apply(targetBits);
                if (item.Setup.HasValue) GfxStream.DrawSetup(item.Setup.Value);
                // (The pass count for the render counters, set just before each of the item's draws.)
                if (hasDots)
                {
                    if (typedProperties != null && typedProperties.Count > 0)
                    {
                        var merged = DrawPropertyPool.EnsureMutable(properties, ref owned);
                        typedProperties.CopyTo(merged);
                        properties = merged;
                    }
                    ulong dotsSrpKey = srpBatcherSetPass && !syncMasks
                        ? ComputeSrpSetPassKey(effectiveMat, srpPassIndex, (item.Dots.Value.Header.Flags & 1u) != 0, drawMode: 2u) : 0UL;
                    BatchCulling.Draw(item, item.Dots.Value, material, pass, properties, passes, manageCrossFadeKeyword: false, srpSetPassKey: dotsSrpKey);
                }
                else
                {
                    Unbound.Runtime.Profiling.RenderStats.NextDrawPasses(passes);
                    Unbound.Runtime.Profiling.RenderStats.NextDrawGeometry(item.Triangles, item.Vertices);
                    bool flipWinding = renderer is SkinnedMeshRenderer smr && smr.DrawFlipWinding(item.Model);
                    if (srpBatcherSetPass && !syncMasks && !item.Setup.HasValue)
                    {
                        bool mirrored = item.StaticBatchIndexCount > 0 && renderer is MeshRenderer sbMr && sbMr.m_StaticBatchRoot == null
                            ? false : IsMirrored(in item.Model);
                        bool effectiveFlip = mirrored != flipWinding;
                        Unbound.Runtime.Profiling.RenderStats.NextDrawSrpKey(ComputeSrpSetPassKey(effectiveMat, srpPassIndex, effectiveFlip, drawMode: 0u));
                    }
                    GfxStream.Draw(item.Mesh, item.Submesh, material, pass, item.Model, item.Color, item.MainTexture,
                        item.ClipEnabled ? item.Clip : (Rect?)null, properties, flipWinding: flipWinding, tint: item.Tint,
                        immutableProperties: !owned, typedProperties: typedProperties);
                }
                if (profileDraw && passes > 0 && item.Material != null && item.Material.m_Handle == material)
                    item.Material.MarkProfilerDrawEmitted();
                if (hasMaskInteraction)
                {
                    keywords.RestoreGlobals();
                    SpriteMasking.After(previousState);
                }
            }
            finally
            {
                if (needPool) pooled.Dispose();
            }
        }

        static bool IsMirrored(in Matrix4x4 m)
        {
            float det = m.m00 * (m.m11 * m.m22 - m.m12 * m.m21)
                      - m.m01 * (m.m10 * m.m22 - m.m12 * m.m20)
                      + m.m02 * (m.m10 * m.m21 - m.m11 * m.m20);
            return det < 0f;
        }

        static bool SameDrawProperties(Dictionary<int, object> a, Dictionary<int, object> b)
        {
            if (ReferenceEquals(a, b)) return true;
            int ac = a?.Count ?? 0;
            int bc = b?.Count ?? 0;
            if (ac != bc) return false;
            if (ac == 0) return true;
            if (ac > 8) return false;
            foreach (var kv in a)
            {
                if (!b.TryGetValue(kv.Key, out var bv)) return false;
                if (ReferenceEquals(kv.Value, bv)) continue;
                if (kv.Value is Vector4 va && bv is Vector4 vb)
                {
                    if (!FloatBits.Same(va, vb)) return false;
                    continue;
                }
                if (kv.Value is float fa && bv is float fb)
                {
                    if (BitConverter.SingleToInt32Bits(fa) != BitConverter.SingleToInt32Bits(fb)) return false;
                    continue;
                }
                if (!Equals(kv.Value, bv)) return false;
            }
            return true;
        }

        static bool IsBakedLightmapped(Renderer r)
        {
            int idx = r.lightmapIndex;
            if (idx < 0 || idx >= 0xFFFE) return false;
            var map = LightmapSettings.Of(idx);
            return map != null && map.m_Light != null;
        }

        static bool HasDisabledTagPass(Material mat, List<string> passTags)
        {
            if (mat == null || !mat.HasDisabledPasses) return false;
            for (int k = 0; k < passTags.Count; k++)
                if (mat.PassDisabled(passTags[k])) return true;
            return false;
        }

        static bool CanAutoInstance(in DrawItem item, Material effectiveMat, bool lightmaps, bool probes,
            bool hasBakedProbes, bool checkWindTrees, bool hasOverride, List<string> passTags,
            out MeshRenderer mr, out bool lightmapped, out SpeedTreeWindAsset windAsset, out bool windDrawn, out bool windMotion)
        {
            lightmapped = false;
            windAsset = null;
            windDrawn = false;
            windMotion = false;
            mr = item.Renderer as MeshRenderer;
            if (mr == null || mr.m_StaticBatched || !mr.HasNoPropertyBlocks || mr.MaskInteraction != SpriteMaskInteraction.None || SpriteMasking.HasActiveMasks)
                return false;
            if (item.Masked != null || item.Dots.HasValue || item.Setup.HasValue || item.CanvasDraw
                || item.ClipEnabled || item.MainTexture != 0 || item.Tint != DrawTint.None)
                return false;
            if (effectiveMat == null || !effectiveMat.enableInstancing) return false;
            if (!hasOverride && HasDisabledTagPass(effectiveMat, passTags)) return false;
            if (effectiveMat.shader == null || !effectiveMat.shader.SupportsInstancingFast()) return false;
            if (checkWindTrees && !SpeedTreeWindSystem.TryGetBatchWindKey(mr, out windAsset, out windDrawn, out windMotion))
                return false;
            if (s_ShadowmaskLight != null) return false;
            if (lightmaps && mr.realtimeLightmapIndex >= 0 && mr.realtimeLightmapIndex < 0xFFFE) return false;
            lightmapped = lightmaps && IsBakedLightmapped(mr);
            if (probes && !lightmapped)
            {
                var pu = mr.lightProbeUsage;
                if (pu == LightProbeUsage.CustomProvided || pu == LightProbeUsage.UseProxyVolume) return false;
                if (pu == LightProbeUsage.BlendProbes && hasBakedProbes) return false;
            }
            return true;
        }

        static bool CanCoalesceStaticBatch(in DrawItem item, bool lightmaps, bool probes,
            bool hasBakedProbes, bool checkWindTrees, bool hasOverride, List<string> passTags,
            out MeshRenderer mr, out bool lightmapped, out SpeedTreeWindAsset windAsset, out bool windDrawn, out bool windMotion)
        {
            lightmapped = false;
            windAsset = null;
            windDrawn = false;
            windMotion = false;
            mr = item.Renderer as MeshRenderer;
            if (mr == null || !mr.m_StaticBatched || !mr.HasNoPropertyBlocks || mr.MaskInteraction != SpriteMaskInteraction.None || SpriteMasking.HasActiveMasks)
                return false;
            if (item.Masked != null || item.Dots.HasValue || item.Setup.HasValue || item.CanvasDraw
                || item.ClipEnabled || item.MainTexture != 0 || item.Tint != DrawTint.None)
                return false;
            if (!hasOverride && HasDisabledTagPass(item.Material, passTags)) return false;
            if (checkWindTrees && !SpeedTreeWindSystem.TryGetBatchWindKey(mr, out windAsset, out windDrawn, out windMotion))
                return false;
            if (s_ShadowmaskLight != null) return false;
            if (lightmaps && mr.realtimeLightmapIndex >= 0 && mr.realtimeLightmapIndex < 0xFFFE) return false;
            lightmapped = lightmaps && IsBakedLightmapped(mr);
            // If lightmapped without baked lightmap UVs (e.g. missing UV channel), each renderer
            // needs its own unity_LightmapST and cannot share one DrawIndexRange call.
            if (lightmapped && !mr.m_StaticBatchBakedLightmapST) return false;
            if (probes && !lightmapped)
            {
                var pu = mr.lightProbeUsage;
                if (pu == LightProbeUsage.CustomProvided || pu == LightProbeUsage.UseProxyVolume) return false;
                if (pu == LightProbeUsage.BlendProbes && hasBakedProbes) return false;
            }
            return true;
        }

        static bool IsInstancedTerrainPatch(in DrawItem item, Material effectiveMat, bool hasOverride, List<string> passTags,
            out TerrainRenderer tr, out Vector4 patchData)
        {
            patchData = default;
            tr = item.Renderer as TerrainRenderer;
            if (tr == null || !item.Setup.HasValue || item.Dots.HasValue || item.Masked != null
                || item.CanvasDraw || item.ClipEnabled || item.MainTexture != 0 || item.Tint != DrawTint.None
                || tr.MaskInteraction != SpriteMaskInteraction.None || SpriteMasking.HasActiveMasks)
                return false;
            var setup = item.Setup.Value;
            if (setup.Instances != 1 || setup.MeshInstance != 0 || setup.MeshInstanceCount != 1 || setup.Args != 0)
                return false;
            if (effectiveMat == null || effectiveMat.shader == null || !effectiveMat.shader.SupportsInstancingFast())
                return false;
            if (!hasOverride && HasDisabledTagPass(effectiveMat, passTags)) return false;
            if (item.Properties == null || !item.Properties.TryGetValue(s_TerrainPatchInstanceDataId, out var raw) || raw is not Vector4 tp)
                return false;
            patchData = tp;
            return true;
        }

        static void EmitRendererListStaticBatch(in DrawItem head, Material effectiveMat, ulong material, int pass,
            uint firstIndex, uint indexCount, long totalTris, long totalVerts,
            bool lightmaps, bool probes, bool proxyVolumes, bool checkReflectionProbes, bool checkWindTrees,
            int passes, bool profileDraw, bool srpBatcherSetPass, int srpPassIndex, ref DrawKeywordTracker keywords)
        {
            var renderer = head.Renderer;
            bool needLighting = lightmaps || probes || checkReflectionProbes || checkWindTrees || s_ShadowmaskLight != null;
            uint rlm = renderer.renderingLayerMask;
            bool needPool = needLighting || rlm != DefaultRenderingLayerMask;
            var pooled = needPool ? DrawPropertyPool.Begin() : default;
            try
            {
                Describe(head);
                s_DrawCount++;
                var properties = head.Properties;
                var typedProperties = head.TypedProperties;
                bool owned = false;
                uint targetBits = keywords.GlobalBits;
                if (needLighting)
                    properties = ApplyRendererLightingCore(renderer, head.Material, properties, ref typedProperties, ref owned, ref targetBits,
                        lightmaps, probes, proxyVolumes, srp: true, checkReflectionProbes, checkWindTrees);
                if (rlm != DefaultRenderingLayerMask)
                    properties = WithRenderingLayer(rlm, properties, ref owned, srp: true);
                keywords.Apply(targetBits);
                Unbound.Runtime.Profiling.RenderStats.NextDrawPasses(passes);
                Unbound.Runtime.Profiling.RenderStats.NextDrawGeometry(totalTris, totalVerts);
                if (srpBatcherSetPass)
                {
                    bool mirrored = renderer is MeshRenderer sbMr && sbMr.m_StaticBatchRoot == null ? false : IsMirrored(in head.Model);
                    Unbound.Runtime.Profiling.RenderStats.NextDrawSrpKey(ComputeSrpSetPassKey(effectiveMat, srpPassIndex, mirrored, drawMode: 0u));
                }
                GfxStream.DrawIndexRange(firstIndex, indexCount, 0);
                GfxStream.Draw(head.Mesh, head.Submesh, material, pass, head.Model, head.Color, head.MainTexture,
                    null, properties, flipWinding: false, tint: DrawTint.None, immutableProperties: !owned, typedProperties: typedProperties);
                if (profileDraw && passes > 0 && head.Material != null && head.Material.m_Handle == material)
                    head.Material.MarkProfilerDrawEmitted();
            }
            finally
            {
                if (needPool) pooled.Dispose();
            }
        }

        static void EmitRendererListInstancedBatch(in DrawItem head, Material effectiveMat, ulong material, int pass,
            ReadOnlySpan<Matrix4x4> models, ReadOnlySpan<Vector4> lightmapSts, ReadOnlySpan<Vector4> terrainPatchData,
            long totalTris, long totalVerts,
            bool lightmaps, bool probes, bool proxyVolumes, bool checkReflectionProbes, bool checkWindTrees,
            int passes, bool profileDraw, bool srpBatcherSetPass, int srpPassIndex, ref DrawKeywordTracker keywords,
            bool stillMotion = false)
        {
            using var pooled = DrawPropertyPool.Begin();
            Describe(head);
            s_DrawCount++;
            var properties = head.Properties;
            var typedProperties = head.TypedProperties;
            bool owned = false;
            uint targetBits = keywords.GlobalBits;
            var renderer = head.Renderer;
            if (lightmaps || probes || checkReflectionProbes || checkWindTrees || s_ShadowmaskLight != null)
                properties = ApplyRendererLightingCore(renderer, head.Material, properties, ref typedProperties, ref owned, ref targetBits,
                    lightmaps, probes, proxyVolumes, srp: true, checkReflectionProbes, checkWindTrees);
            uint rlm = renderer.renderingLayerMask;
            if (rlm != DefaultRenderingLayerMask)
                properties = WithRenderingLayer(rlm, properties, ref owned, srp: true);
            keywords.Apply(targetBits);
            Unbound.Runtime.Profiling.RenderStats.NextDrawPasses(passes);
            Unbound.Runtime.Profiling.RenderStats.NextDrawGeometry(totalTris, totalVerts);
            if (srpBatcherSetPass)
                Unbound.Runtime.Profiling.RenderStats.NextDrawSrpKey(ComputeSrpSetPassKey(effectiveMat, srpPassIndex, IsMirrored(in head.Model), drawMode: 1u));
            GfxStream.InstancedBatch(models, lightmapSts, ReadOnlySpan<Vector2>.Empty, terrainPatchData, stillMotion: stillMotion);
            GfxStream.Draw(head.Mesh, head.Submesh, material, pass, head.Model, head.Color, head.MainTexture,
                null, properties, flipWinding: false, tint: DrawTint.None, immutableProperties: !owned, typedProperties: typedProperties);
            if (profileDraw && passes > 0 && head.Material != null && head.Material.m_Handle == material)
                head.Material.MarkProfilerDrawEmitted();
        }

        /// <summary>A draw, with what the baked lighting gives its renderer (lightmap or light
        /// probes, <see cref="BakedLighting.Apply"/>): its keywords are on for the draw alone.</summary>
        static void EmitDraw(in DrawItem item, ulong material, int pass, bool lightmaps = true, bool probes = true,
            DrawPropertyBuffer extra = null, string extraKeyword = null, string extraKeyword2 = null, string extraKeyword3 = null,
            RenderDispatchContext dispatch = RenderDispatchContext.Unknown, bool srp = false, bool proxyVolumes = true,
            int passes = 1, bool profileDraw = true, bool reflectionProbes = true)
        {
            using var pooled = DrawPropertyPool.Begin();
            Describe(item);
            s_DrawCount++;
            s_DrawKeywords.Clear();
            var properties = item.Properties;
            var typedProperties = item.TypedProperties;
            bool owned = false;
            uint keywordBits = 0;
            var renderer = item.Renderer;
            bool checkProbes = reflectionProbes && ReflectionProbe.HasEnabledProbes;
            bool checkWindTrees = SpeedTreeWindSystem.HasWindTrees;
            if (renderer != null)
            {
                if (lightmaps || probes || checkProbes || checkWindTrees || renderer is TreeRenderer || s_ShadowmaskLight != null)
                    properties = ApplyRendererLightingCore(renderer, item.Material, properties, ref typedProperties, ref owned, ref keywordBits,
                        lightmaps, probes, proxyVolumes, srp, checkProbes, checkWindTrees);
            }
            else if (item.Lighting != null)
            {
                var lighting = item.Lighting;
                if (lightmaps && lighting.LightmapIndex >= 0)
                    properties = BakedLighting.ApplyLightmap(lighting.LightmapIndex, properties, ref owned, ref keywordBits);
                else if (probes && lighting.Probes == LightProbeUsage.BlendProbes)
                    properties = BakedLighting.ApplyProbes(lighting.Anchor != null ? lighting.Anchor.position : lighting.ProbePosition ?? item.Bounds.center, properties, ref owned);
                if (checkProbes && lighting.Reflections != ReflectionProbeUsage.Off)
                    properties = ReflectionProbe.Apply(item.Bounds, lighting.Reflections, properties, ref owned, srp);
            }
            var rlm = renderer != null ? renderer.renderingLayerMask : item.RenderingLayerMask;
            properties = WithRenderingLayer(rlm, properties, ref owned, srp);
            if (keywordBits != 0) BakedLighting.AppendKeywordBits(keywordBits, s_DrawKeywords);
            if (extraKeyword != null) s_DrawKeywords.Add(extraKeyword);
            if (extraKeyword2 != null) s_DrawKeywords.Add(extraKeyword2);
            if (extraKeyword3 != null) s_DrawKeywords.Add(extraKeyword3);
            for (int k = 0; k < s_DrawKeywords.Count; k++)
                if (!Shader.s_GlobalKeywords.Contains(s_DrawKeywords[k])) GfxStream.Keyword(s_DrawKeywords[k], true);
            var masked = item.Masked ?? renderer;
            bool allowSpriteMasks = dispatch != RenderDispatchContext.NoSpriteMasking;
            bool hasMaskInteraction = allowSpriteMasks && masked != null && masked.MaskInteraction != SpriteMaskInteraction.None;
            bool syncMasks = hasMaskInteraction || (allowSpriteMasks && !item.CanvasDraw && masked != null && SpriteMasking.NeedsSync(in item, masked, dispatch));
            var previousState = syncMasks ? SpriteMasking.Before(item, masked, dispatch) : null;
            if (item.Setup.HasValue) GfxStream.DrawSetup(item.Setup.Value);
            bool restoreCanvasClip = item.CanvasDraw && Shader.s_GlobalKeywords.Contains("UNITY_UI_CLIP_RECT");
            if (restoreCanvasClip) GfxStream.Keyword("UNITY_UI_CLIP_RECT", false);
            // (The pass count for the render counters, set just before each of the item's draws.)
            if (item.Dots.HasValue)
            {
                if ((typedProperties != null && typedProperties.Count > 0) || (extra != null && extra.Count > 0))
                {
                    var merged = DrawPropertyPool.EnsureMutable(properties, ref owned);
                    typedProperties?.CopyTo(merged);
                    extra?.CopyTo(merged);
                    properties = merged;
                }
                BatchCulling.Draw(item, item.Dots.Value, material, pass, properties, passes);
            }
            else
            {
                Unbound.Runtime.Profiling.RenderStats.NextDrawPasses(passes);
                Unbound.Runtime.Profiling.RenderStats.NextDrawGeometry(item.Triangles, item.Vertices);
                bool flipWinding = renderer is SkinnedMeshRenderer smr && smr.DrawFlipWinding(item.Model);
                GfxStream.Draw(item.Mesh, item.Submesh, material, pass, item.Model, item.Color, item.MainTexture,
                    item.ClipEnabled ? item.Clip : (Rect?)null, properties, flipWinding: flipWinding, tint: item.Tint,
                    typedProperties: typedProperties, extraProperties: extra);
            }
            if (profileDraw && passes > 0 && item.Material != null && item.Material.m_Handle == material) item.Material.MarkProfilerDrawEmitted();
            if (restoreCanvasClip) GfxStream.Keyword("UNITY_UI_CLIP_RECT", true);
            if (hasMaskInteraction) SpriteMasking.After(previousState);
            for (int k = 0; k < s_DrawKeywords.Count; k++)
                if (!Shader.s_GlobalKeywords.Contains(s_DrawKeywords[k])) GfxStream.Keyword(s_DrawKeywords[k], false);
        }

        internal enum VertexLitKind { None, OnlyVertexLit, MixedLitAlways }

        static bool IsLitAlwaysPass(ShaderPassInfo info, int pass) =>
            string.Equals(info.BuiltinLightMode(pass), "Always", StringComparison.OrdinalIgnoreCase)
            && pass < info.Lighting.Count && info.Lighting[pass];

        /// <summary>Classifies whether a shader's built-in forward draw needs the 8-light fixed-function
        /// vertex-lit properties exclusively (<see cref="VertexLitKind.OnlyVertexLit"/>) or on
        /// <c>Always</c> passes with <c>Lighting On</c> alongside <c>ForwardBase</c>/<c>ForwardAdd</c>
        /// passes (<see cref="VertexLitKind.MixedLitAlways"/>).</summary>
        internal static VertexLitKind ClassifyVertexLit(Shader shader)
        {
            if (shader == null) return VertexLitKind.None;
            if (s_VertexLit.TryGetValue(shader.DrawnName, out var kind)) return kind;
            kind = ClassifyVertexLit(ShaderPassInfo.Of(shader));
            s_VertexLit[shader.DrawnName] = kind;
            return kind;
        }

        internal static VertexLitKind ClassifyVertexLit(ShaderPassInfo info)
        {
            if (info == null) return VertexLitKind.None;
            bool forward = false, vertex = false, litAlways = false;
            for (int i = 0; i < info.Passes.Count; i++)
            {
                var mode = info.BuiltinLightMode(i);
                forward |= string.Equals(mode, "ForwardBase", StringComparison.OrdinalIgnoreCase)
                    || string.Equals(mode, "ForwardAdd", StringComparison.OrdinalIgnoreCase);
                bool alwaysLit = IsLitAlwaysPass(info, i);
                litAlways |= alwaysLit;
                // An Always pass (untagged) that turns lighting on gets the vertex lights too
                // (the Soft Occlusion tree shaders' mesh passes, tests/projects/treebillboards,
                // and tests/projects/lighting vertexlit_always).
                vertex |= string.Equals(mode, "Vertex", StringComparison.OrdinalIgnoreCase) || alwaysLit;
            }
            if (!forward) return vertex ? VertexLitKind.OnlyVertexLit : VertexLitKind.None;
            return litAlways ? VertexLitKind.MixedLitAlways : VertexLitKind.None;
        }

        /// <summary>Whether the built-in renderer draws only the shader's Vertex/Always-lit passes
        /// (it has no forward passes).</summary>
        static bool IsVertexLit(Shader shader) => ClassifyVertexLit(shader) == VertexLitKind.OnlyVertexLit;

        /// <summary>The shader's ForwardAdd pass (-1 when it has none).</summary>
        static int ForwardAddPass(Shader shader)
        {
            if (shader == null) return -1;
            if (s_ForwardAddPass.TryGetValue(shader.DrawnName, out int pass)) return pass;
            pass = -1;
            var info = ShaderPassInfo.Of(shader);
            if (info != null)
                for (int i = 0; i < info.Passes.Count; i++)
                    if (string.Equals(info.BuiltinLightMode(i), "ForwardAdd", StringComparison.OrdinalIgnoreCase)) { pass = i; break; }
            s_ForwardAddPass[shader.DrawnName] = pass;
            return pass;
        }

        internal static void ResetShaderPassCachesForTests()
        {
            s_VertexLit.Clear();
            s_ForwardAddPass.Clear();
        }

        internal static void EmitItemsForTests(DrawItem item, Matrix4x4 cameraView)
        {
            s_Items.Clear();
            s_Items.Add(item);
            s_CameraView = cameraView;
            EmitItems(0, s_Items.Count);
            s_Items.Clear();
        }

        /// <summary><see cref="s_Items"/>[from..to] as draws (sorted). A lit renderer's draw is its
        /// base passes (with its vertex and SH lights), then its ForwardAdd pass once per pixel
        /// light (<see cref="ForwardLights"/>).</summary>
        static void EmitItems(int from, int to, RenderDispatchContext dispatch = RenderDispatchContext.Unknown)
        {
            // Materials upload their changes first: an upload hands over what was recorded before it.
            if (s_MaterialHandles.Length < s_Items.Count) Array.Resize(ref s_MaterialHandles, Math.Max(s_Items.Count, s_MaterialHandles.Length * 2));
            var items = CollectionsMarshal.AsSpan(s_Items);
            for (int i = from; i < to; i++) s_MaterialHandles[i] = items[i].Material.Sync(profileDraw: false);
            bool pinProbes = ReflectionProbe.HasEnabledProbes;
            var probeSnapshot = pinProbes ? ReflectionProbe.PinSnapshot() : default;
            try
            {
                for (int i = from; i < to; i++)
                {
                    if (i + 1 < to && TryEmitBuiltinSpriteBatch(items, i, to, dispatch, out int spriteConsumed))
                    {
                        i += spriteConsumed - 1;
                        continue;
                    }
                    EmitItem(in items[i], i, dispatch);
                }
            }
            finally
            {
                GammaImgui(false);
                if (pinProbes) probeSnapshot.Dispose();
            }
        }

        /// <summary>Emits a batch of IMGUI draws immediately during an active <c>OnGUI</c> pass,
        /// preserving the caller's <see cref="GammaImgui"/> state for subsequent immediate draws
        /// in the same pass.</summary>
        internal static void EmitGuiItems(List<DrawItem> items)
        {
            if (items.Count == 0) return;
            bool previousGamma = s_GammaImgui;
            if (s_MaterialHandles.Length < items.Count) Array.Resize(ref s_MaterialHandles, Math.Max(items.Count, s_MaterialHandles.Length * 2));
            for (int i = 0; i < items.Count; i++) s_MaterialHandles[i] = items[i].Material.Sync(profileDraw: false);
            try
            {
                for (int i = 0; i < items.Count; i++)
                {
                    var item = items[i];
                    GammaImgui(item.GammaImgui);
                    if (item.Material.shader != null && item.Material.shader.IsLodHidden) continue;
                    EmitForward(item, s_MaterialHandles[i], true, true, null, null, dispatch: RenderDispatchContext.Unknown);
                }
            }
            finally { GammaImgui(previousGamma); }
        }

        /// <summary>Turns the storing of IMGUI's draws unconverted on or off around them
        /// (<see cref="DrawItem.GammaImgui"/>): GL.sRGBWrite's flag, with the target bound again;
        /// off gives back the scripts' GL.sRGBWrite.</summary>
        internal static void GammaImgui(bool on)
        {
            if (on == s_GammaImgui) return;
            s_GammaImgui = on;
            GfxStream.SetGlFlag(GfxStream.CameraNoSrgbWrite, on || !GL.sRGBWrite);
            GfxStream.RebindTarget();
        }

        static void EmitItem(in DrawItem item, int i, RenderDispatchContext dispatch) =>
            EmitItemWithHandle(in item, s_MaterialHandles[i], dispatch);

        static void EmitItemWithHandle(in DrawItem item, ulong matHandle, RenderDispatchContext dispatch)
        {
            GammaImgui(item.GammaImgui);
            // A maximum LOD that leaves the shader no SubShader hides it (measured).
            if (item.Material.shader != null && item.Material.shader.IsLodHidden) return;
            bool meshLike = IsLit(item);
            int layer = meshLike ? LayerOf(item) : 0;
            // The object's base pass light: the main one, unless its culling mask leaves the
            // object out.
            var main = ForwardLights.Main;
            bool otherBase = meshLike && main != null && (main.cullingMask & (1 << layer)) == 0;
            var vertexKind = ClassifyVertexLit(item.Material.shader);
            bool lit = meshLike && (ForwardLights.Any || vertexKind != VertexLitKind.None || otherBase);
            // The main light's screen-space shadows reach opaque-queue renderers (<= GeometryLast)
            // that receive shadows. Built-in Forward RP does not apply real-time shadows to
            // transparent-queue renderers (> GeometryLast), which do not populate _CameraDepthTexture.
            string shadowKeyword = s_ScreenShadows && item.Queue <= (int)RenderQueue.GeometryLast && !otherBase && meshLike && ReceivesShadows(item) ? "SHADOWS_SCREEN" : null;
            if (!lit)
            {
                bool mixedMain = meshLike && !otherBase && (BakedLighting.MixesShadowmask(main) || BakedLighting.MixesSubtractive(main));
                if (mixedMain)
                {
                    s_ShadowmaskLight = main;
                    s_ShadowmaskLightScreenShadows = shadowKeyword != null;
                }
                try { EmitForward(item, matHandle, true, true, null, shadowKeyword, dispatch: dispatch); }
                finally
                {
                    if (mixedMain)
                    {
                        s_ShadowmaskLight = null;
                        s_ShadowmaskLightScreenShadows = false;
                    }
                }
                return;
            }
            var bounds = BoundsOf(item);
            if (vertexKind == VertexLitKind.OnlyVertexLit)
            {
                s_VertexLitProperties.Clear();
                ForwardLights.VertexLitProperties(bounds, layer, s_CameraView, s_VertexLitProperties);
                try { EmitForward(item, matHandle, true, true, s_VertexLitProperties, dispatch: dispatch); }
                finally { s_VertexLitProperties.Clear(); }
                return;
            }
            var baseLight = otherBase ? ForwardLights.BaseLightFor(layer) : main;
            bool itemLightmapped = BakedLighting.IsLightmapped(item.Renderer);
            ForwardLights.Classify(bounds, layer, s_ObjectLights, baseLight, skipSubtractive: itemLightmapped);
            DrawPropertyBuffer extra = null;
            string keyword = null;
            if (otherBase)
            {
                extra = s_ForwardBaseExtra;
                extra.Clear();
                extra.SetVector(s_OcclusionMaskSelectorId, ForwardLights.OcclusionMaskSelectorVector(baseLight));
                if (baseLight != null)
                {
                    var forward = baseLight.transform.forward;
                    extra.SetVector(s_WorldSpaceLightPos0Id, new Vector4(-forward.x, -forward.y, -forward.z, 0f));
                    extra.SetVector(s_LightColor0Id,
                        itemLightmapped && BakedLighting.MixesSubtractive(baseLight)
                            ? Vector4.zero
                            : (Vector4)baseLight.FinalColor(QualitySettings.activeColorSpace == ColorSpace.Linear) * BakedLighting.ProbeOcclusion(item.Renderer, baseLight));
                }
                else
                {
                    extra.SetVector(s_WorldSpaceLightPos0Id, Vector4.zero);
                    extra.SetVector(s_LightColor0Id, Vector4.zero);
                }
            }
            if (s_ObjectLights.Vertex.Count > 0)
            {
                if (extra == null)
                {
                    extra = s_ForwardBaseExtra;
                    extra.Clear();
                }
                ForwardLights.VertexLightProperties(s_ObjectLights, extra);
                keyword = "VERTEXLIGHT_ON";
            }
            if (s_ObjectLights.Spherical.Count > 0)
            {
                if (extra == null)
                {
                    extra = s_ForwardBaseExtra;
                    extra.Clear();
                }
                var sh = ForwardLights.WithSphericalLights(RenderSettings.ambientProbe, s_ObjectLights, bounds.center);
                sh.ShaderConstants(out var ar, out var ag, out var ab, out var br, out var bg, out var bb, out var c);
                extra.SetVector(s_SHArId, ar);
                extra.SetVector(s_SHAgId, ag);
                extra.SetVector(s_SHAbId, ab);
                extra.SetVector(s_SHBrId, br);
                extra.SetVector(s_SHBgId, bg);
                extra.SetVector(s_SHBbId, bb);
                extra.SetVector(s_SHCId, c);
            }
            s_ShadowmaskLight = baseLight;
            s_ShadowmaskLightScreenShadows = shadowKeyword != null;
            try
            {
                if (vertexKind == VertexLitKind.MixedLitAlways && ShaderPassInfo.Of(item.Material.shader) is { } mixedInfo)
                {
                    s_VertexLitProperties.Clear();
                    ForwardLights.VertexLitProperties(bounds, layer, s_CameraView, s_VertexLitProperties);
                    try
                    {
                        foreach (var p in mixedInfo.ForwardPasses)
                        {
                            if (item.Material.PassDisabled(mixedInfo.BuiltinLightMode(p))) continue;
                            if (IsLitAlwaysPass(mixedInfo, p))
                                EmitDraw(item, matHandle, p, true, true, s_VertexLitProperties, dispatch: dispatch);
                            else
                                EmitDraw(item, matHandle, p, true, true, extra, keyword, shadowKeyword, dispatch: dispatch);
                        }
                    }
                    finally { s_VertexLitProperties.Clear(); }
                }
                else
                {
                    EmitForward(item, matHandle, true, true, extra, keyword, shadowKeyword, dispatch);
                }
            }
            finally
            {
                s_ShadowmaskLight = null;
                s_ShadowmaskLightScreenShadows = false;
                extra?.Clear();
            }
            if (s_ObjectLights.Pixel.Count == 0) return;
            int addPass = ForwardAddPass(item.Material.shader);
            if (addPass < 0 || item.Material.PassDisabled("ForwardAdd")) return;
            bool receives = item.Queue <= (int)RenderQueue.GeometryLast && ReceivesShadows(item);
            var addProperties = s_ForwardAddExtra;
            for (int p = 0; p < s_ObjectLights.Pixel.Count; p++)
            {
                var light = s_ObjectLights.Pixel[p];
                addProperties.Clear();
                string lightKeyword = ForwardLights.AddPassProperties(light, s_ObjectLights.PixelScale(p), addProperties);
                AddPassShadow(light, receives, addProperties, out var shadowDepth, out var shadowSoft);
                float occlusion = BakedLighting.ProbeOcclusion(item.Renderer, light);
                if (occlusion != 1f) addProperties.ScaleVector(s_LightColor0Id, occlusion);
                Unbound.Runtime.Profiling.RenderStats.NextDrawLight(light);
                s_ShadowmaskLight = light;
                s_ShadowmaskLightScreenShadows = false;
                try { EmitDraw(item, matHandle, addPass, false, false, addProperties, lightKeyword, shadowDepth, shadowSoft, dispatch); }
                finally
                {
                    s_ShadowmaskLight = null;
                    s_ShadowmaskLightScreenShadows = false;
                    addProperties.Clear();
                }
            }
        }
    }
}
