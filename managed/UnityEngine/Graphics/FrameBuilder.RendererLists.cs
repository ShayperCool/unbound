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
        static string[] PassTagArrayFor(List<string> tags)
        {
            if (tags.Count == 1)
            {
                string key = tags[0] ?? "";
                if (!s_SinglePassTagArrays.TryGetValue(key, out var single))
                    s_SinglePassTagArrays[key] = single = new[] { key };
                return single;
            }
            if (s_MultiPassTagScratch.Length != tags.Count)
                s_MultiPassTagScratch = new string[tags.Count];
            for (int i = 0; i < tags.Count; i++) s_MultiPassTagScratch[i] = tags[i];
            return s_MultiPassTagScratch;
        }

        static (bool HasAny, int FirstPass, int Count) MatchListPasses(ShaderPassInfo info, CameraContext.RendererListScratch scratch)
        {
            if (scratch.PassMatch.TryGetValue(info, out var cached)) return cached;
            int first = -1;
            int count = 0;
            var taggedScratch = scratch.TaggedScratch;
            taggedScratch.Clear();
            var passTags = scratch.PassTags;
            for (int m = 0; m < passTags.Count; m++)
            {
                var mode = passTags[m];
                for (int p = 0; p < info.Passes.Count; p++)
                {
                    if (!info.CanDraw(p) || info.LightMode(p) != mode) continue;
                    if (!taggedScratch.Contains(p))
                    {
                        taggedScratch.Add(p);
                        if (first < 0) first = p;
                        count++;
                    }
                    break;
                }
            }
            var result = (count > 0, first, count);
            scratch.PassMatch[info] = result;
            return result;
        }

        /// <summary>Whether a renderer list leaves out a draw of this material and queue: the queue
        /// is outside its range, the shader is hidden by its LOD, or none of the shader's passes has
        /// one of the list's LightModes.</summary>
        internal static bool OutsideList(Material material, int queue, RenderQueueRange range, List<string> lightModes)
        {
            if (queue < range.lowerBound || queue > range.upperBound) return true;
            var shader = material.shader;
            if (shader != null && shader.IsLodHidden) return true;
            var info = ShaderPassInfo.Of(shader);
            if (info == null) return false;
            var active = s_ActiveListScratch;
            if (active != null && ReferenceEquals(lightModes, active.PassTags))
                return !MatchListPasses(info, active).HasAny;
            return !info.HasPassFor(lightModes);
        }

        /// <summary>Returns true when every material in <paramref name="materials"/> is live and
        /// excluded by the active renderer list's queue range, shader LOD, or LightMode pass tags,
        /// allowing plain <see cref="MeshRenderer"/>s to skip matrix/mesh setup before
        /// <see cref="AddMeshDraws"/>.</summary>
        internal static bool ActiveListDropsAll(Material[] materials)
        {
            var scratch = s_ActiveListScratch;
            if (!s_CollectingList.HasValue || scratch == null) return false;
            var range = s_CollectingList.Value;
            for (int i = 0; i < materials.Length; i++)
            {
                var mat = materials[i];
                if (mat is null || mat.m_Destroyed) return false;
                if (!MatchMaterialForActiveList(mat, range, scratch).Outside) return false;
            }
            return true;
        }

        /// <summary>While a renderer list collects draws: whether it leaves out a draw of this
        /// material at the material's queue, so a renderer can skip building its geometry for a
        /// draw the list discards.</summary>
        internal static bool CollectingListDrops(Material material) =>
            s_CollectingList is RenderQueueRange range && material != null && s_ActiveListScratch != null
            && MatchMaterialForActiveList(material, range, s_ActiveListScratch).Outside;

        /// <summary>Like <see cref="CollectingListDrops"/>, also reporting whether a non-dropped
        /// draw has already been verified against the active list's queue, LOD, pass-tag, and
        /// disabled-pass checks (so <see cref="DrawItem.PreFiltered"/> can be set).</summary>
        internal static bool CollectingListDrops(Material material, out bool preFiltered)
        {
            if (s_CollectingList is RenderQueueRange range && material != null && s_ActiveListScratch != null)
            {
                if (MatchMaterialForActiveList(material, range, s_ActiveListScratch).Outside)
                {
                    preFiltered = false;
                    return true;
                }
                preFiltered = s_ShadowSlotCacheDepth > 0;
                return false;
            }
            preFiltered = false;
            return false;
        }

        /// <summary>
        /// A renderer list: the culled renderers' draws whose queue, layer, rendering layer and
        /// sorting layer pass the filter, sorted by the criteria, each drawing its passes whose
        /// LightMode is one of the list's (or the override material's pass).
        /// </summary>
        /// <param name="shadows">A shadow caster list: renderers that cast shadows (with
        /// ShadowsOnly ones), else renderers drawn normally (without ShadowsOnly ones).</param>
        internal static void DrawRendererList(CullingData data, DrawingSettings drawing, FilteringSettings filtering, List<ShaderTagId> passNames, ShadowObjectsFilter? shadows = null,
            RendererLists.TaggedStates tagged = null, int shadowLight = -1, int shadowSplit = -1, ShadowSplitData shadowCulling = default)
        {
            if (data.Camera == null || (!data.Camera.m_EnvironmentCapture && data.Camera.cullingMask != 0))
                StaticBatchingUtility.CombineSceneStaticIfNeeded();
            // The draws' merged properties live until the list is written.
            using var pooled = DrawPropertyPool.Begin();
            var sorting = drawing.sortingSettings;
            using var contextScope = RentContextForRendererList(data.Camera, in sorting, data.CanvasCopies);
            var context = contextScope.Context;
            var stripLight = shadows.HasValue && shadowLight >= 0 && shadowLight < data.Lights.Length
                ? data.Lights[shadowLight].light : null;
            ShadowCasterCulling.SplitCullContext splitCull = default;
            if (shadows.HasValue)
            {
                splitCull = ShadowCasterCulling.SplitCullContext.Create(data, shadowLight, shadowSplit, in shadowCulling,
                    stripLight, data.LayerCullDistancesSnapshot, data.CameraLayerCullSpherical,
                    data.Parameters.origin, ShadowCasterCulling.CameraForward(data));
            }
            using var stripShadows = new StripShadowScope(context, shadows.HasValue, stripLight, srp: true);
            SpriteMasking.Begin(data.Camera, context);

            var scratch = RentListScratch();
            var prevScratch = s_ActiveListScratch;
            var prevCollecting = s_CollectingList;
            var prevShadows = s_CollectingShadows;
            s_ActiveListScratch = scratch;
            try
            {
                var listItems = scratch.Items;
                var passTags = scratch.PassTags;
                var range = filtering.renderQueueRange;
                var layers = filtering.sortingLayerRange;
                bool allLayers = layers == SortingLayerRange.all;
                // All non-BRG renderers (MeshRenderer, Terrain, SkinnedMeshRenderer, queued draws,
                // canvases) belong to default batch layer 0 (mask bit 1 << 0). Lists with bit 0
                // cleared (for example URP GPU occlusion culling's second pass using
                // BatchLayer.InstanceCullingIndirectMask) draw only matching BRG batches.
                bool includeDefaultBatchLayer = !Compat.RenderingMeasured || (filtering.batchLayerMask & 1u) != 0;
                // Only draws whose material has a pass with one of the list's LightModes (the override
                // material then draws them instead).
                for (int i = 0; i < passNames.Count; i++) passTags.Add(passNames[i].name);

                const PerObjectData UnsupportedNativePerObject = PerObjectData.MotionVectors;
                bool isShadowsFastCandidate = shadows.HasValue && data.UsedNativeCull
                    && RenderWorldNative.HasDrawTable && s_ShadowSlotCacheDepth == 0 && !GfxStream.HasPendingDrawState
                    && drawing.overrideMaterial == null && drawing.overrideShader == null && tagged == null
                    && !splitCull.Excluded && allLayers && includeDefaultBatchLayer
                    && (sorting.criteria & (SortingCriteria.BackToFront | SortingCriteria.RendererPriority)) == 0
                    && (drawing.perObjectData & (PerObjectData.LightData | PerObjectData.LightIndices | PerObjectData.Lightmaps | PerObjectData.LightProbe | PerObjectData.LightProbeProxyVolume | PerObjectData.ReflectionProbes | PerObjectData.ReflectionProbeData | PerObjectData.MotionVectors)) == 0
                    && !Trace.RenderDetailOn
                    && passTags.Count > 0
                    && s_ShadowmaskLight == null;
                if (isShadowsFastCandidate
                    && RenderRegistry.Renderers.EnsureNativeSynced()
                    && TryDrawShadowListNative(data, in drawing, in filtering, in splitCull, passTags, shadows.Value, shadowLight, shadowSplit, context, scratch))
                    return;

                bool isVisibleFastCandidate = !shadows.HasValue && data.UsedNativeCull && data.VisibleSlotCount > 0
                    && data.VisibleSlotsLayoutEpoch == RenderRegistry.Renderers.SlotLayoutEpoch
                    && RenderWorldNative.HasDrawTable && s_ShadowSlotCacheDepth == 0 && !GfxStream.HasPendingDrawState
                    && drawing.overrideMaterial == null && drawing.overrideShader == null
                    && includeDefaultBatchLayer
                    && (drawing.perObjectData & UnsupportedNativePerObject) == 0
                    && !Trace.RenderDetailOn
                    && passTags.Count > 0
                    && s_ShadowmaskLight == null
                    && SrpCameraPlanes == null;
                if (isVisibleFastCandidate
                    && TryDrawVisibleListNative(data, in drawing, in filtering, passTags, context, scratch, tagged))
                    return;

                s_CollectingList = range;
                s_CollectingShadows = shadows.HasValue;
                try
                {
                    if (includeDefaultBatchLayer && (!shadows.HasValue || !splitCull.Excluded))
                    {
                        bool excludeMotionUnmeasured = !Compat.RenderingMeasured && filtering.excludeMotionVectorObjects;
                        int layerMask = filtering.layerMask;
                        uint renderingLayerMask = filtering.renderingLayerMask;
                        bool isShadows = shadows.HasValue;
                        if (isShadows && data.UsedNativeCull && RenderRegistry.Renderers.EnsureNativeSynced())
                        {
                            uint combinedMask = data.Parameters.cullingMask & (uint)layerMask;
                            if (combinedMask != 0 && renderingLayerMask != 0)
                            {
                                RenderWorldNative.SyncDynamicRenderers(combinedMask, useCullingBounds: true, prepare: true);
                                int frameCount = Time.frameCount;
                                var np = new NativeShadowSplitCullParams
                                {
                                    CameraCullingMask = data.Parameters.cullingMask,
                                    FilterLayerMask = (uint)layerMask,
                                    FilterRenderingLayerMask = renderingLayerMask,
                                    SortingLayerMin = layers.lowerBound,
                                    SortingLayerMax = layers.upperBound,
                                    // When sorting-layer filtering is active, filter in managed code
                                    // (to honour ancestor SortingGroups) and mark visibility only on
                                    // surviving casters so rejected renderers never desync native state.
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
                                var counts = RenderWorldNative.CullShadowSplit(in np, out var visBuf, out var newVisBuf);
                                int visCount = (int)counts.VisibleCount;
                                int newCount = (int)counts.NewlyVisibleCount;
                                if (!allLayers)
                                {
                                    var snapVis = RenderWorldNative.RentRendererList();
                                    try
                                    {
                                        for (int i = 0; i < visCount; i++)
                                        {
                                            var r = RenderRegistry.Renderers.SlotAt((int)visBuf[i]);
                                            if (!r) continue;
                                            int value = SortingLayer.GetLayerValueFromID(FilteredLayerId(r));
                                            if (value < layers.lowerBound || value > layers.upperBound) continue;
                                            snapVis.Add(r);
                                        }
                                        using (SuspendListFilter())
                                        {
                                            for (int i = 0; i < snapVis.Count; i++)
                                            {
                                                var r = snapVis[i];
                                                if (r) r.MarkRendered();
                                            }
                                        }
                                        for (int i = 0; i < snapVis.Count; i++)
                                        {
                                            var r = snapVis[i];
                                            if (!r) continue;
                                            try { r.CollectDraws(context, listItems); }
                                            catch (Exception e) { Debug.LogException(e, r); }
                                        }
                                    }
                                    finally
                                    {
                                        RenderWorldNative.ReturnRendererList(snapVis);
                                    }
                                }
                                else if (newCount > 0)
                                {
                                    // Snapshot surviving slots into re-entrant pooled lists before
                                    // delivering OnBecameVisible, which may trigger nested rendering.
                                    var snapVis = RenderWorldNative.RentRendererList();
                                    var snapNew = RenderWorldNative.RentRendererList();
                                    try
                                    {
                                        for (int i = 0; i < visCount; i++)
                                        {
                                            var r = RenderRegistry.Renderers.SlotAt((int)visBuf[i]);
                                            if (r) snapVis.Add(r);
                                        }
                                        for (int i = 0; i < newCount; i++)
                                        {
                                            var r = RenderRegistry.Renderers.SlotAt((int)newVisBuf[i]);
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
                                        for (int i = 0; i < snapVis.Count; i++)
                                        {
                                            var r = snapVis[i];
                                            if (!r) continue;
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
                                    if (visCount > 0)
                                        ParticleSystemRenderer.PrepareBatchNative(context, visBuf, visCount);
                                    for (int i = 0; i < visCount; i++)
                                    {
                                        var r = RenderRegistry.Renderers.SlotAt((int)visBuf[i]);
                                        if (r is null || r.m_Destroyed) continue;
                                        r.m_RenderedFrame = frameCount;
                                        try { r.CollectDraws(context, listItems); }
                                        catch (Exception e) { Debug.LogException(e, r); }
                                    }
                                }
                            }
                        }
                        else
                        {
                            var renderers = isShadows ? data.Renderers : data.Visible;
                            bool preFilterMotion = !isShadows
                                && (drawing.perObjectData & PerObjectData.MotionVectors) != 0
                                && !filtering.forceAllMotionVectorObjects;
                            bool fastSkipStillMotion = preFilterMotion
                                && drawing.overrideMaterial == null && drawing.overrideShader == null
                                && passTags.Count == 1;
                            string motionTag = fastSkipStillMotion ? passTags[0] : null;
                            int motionFrame = fastSkipStillMotion ? Time.frameCount : 0;
                            if (fastSkipStillMotion) Unbound.Runtime.Jobs.JobSystem.SyncTransformJobs();
                            for (int rIdx = 0; rIdx < renderers.Count; rIdx++)
                            {
                                var renderer = renderers[rIdx];
                                if (!renderer) continue;
                                var casting = renderer.shadowCastingMode;
                                if (isShadows ? casting == ShadowCastingMode.Off : casting == ShadowCastingMode.ShadowsOnly) continue;
                                if (preFilterMotion && (renderer.motionVectorGenerationMode == MotionVectorGenerationMode.Camera
                                    || (renderer is not MeshRenderer && renderer is not SkinnedMeshRenderer && renderer is not UnityEngine.VFX.VFXRenderer)))
                                    continue;
                                int goLayer = renderer.m_GameObject.m_Layer;
                                if ((layerMask & (1 << goLayer)) == 0) continue;
                                if ((renderingLayerMask & renderer.renderingLayerMask) == 0) continue;
                                if (excludeMotionUnmeasured && renderer.motionVectorGenerationMode == MotionVectorGenerationMode.Object) continue;
                                if (!allLayers)
                                {
                                    int value = SortingLayer.GetLayerValueFromID(FilteredLayerId(renderer));
                                    if (value < layers.lowerBound || value > layers.upperBound) continue;
                                }
                                if (fastSkipStillMotion && renderer is MeshRenderer motionMr
                                    && motionMr.motionVectorGenerationMode == MotionVectorGenerationMode.Object
                                    && motionMr.HasNoPropertyBlocks
                                    && motionMr.m_HasPreviousModel
                                    && motionMr.m_FirstDrawnFrame != motionFrame)
                                {
                                    bool still = !motionMr.m_StaticBatched
                                        ? (motionMr.m_GameObject.m_Transform is { } mt
                                            && motionMr.m_PreviousModelVersion == mt.m_Version
                                            && ReferenceEquals(motionMr.m_PreviousModelTransform, mt))
                                        : (motionMr.m_StaticBatchRoot == null
                                            && motionMr.UsesCombinedStaticMesh(out _)
                                            && motionMr.m_PreviousModel == s_IdentityMatrix);
                                    if (still)
                                    {
                                        var mats = motionMr.m_Materials;
                                        bool allSkipped = true;
                                        for (int mi = 0; mi < mats.Length; mi++)
                                        {
                                            var m = mats[mi];
                                            if (m is null || m.m_Destroyed) { allSkipped = false; break; }
                                            if (m.HasEnabledSingleTagPass(motionTag)) { allSkipped = false; break; }
                                        }
                                        if (allSkipped) continue;
                                    }
                                }
                                if (isShadows)
                                {
                                    renderer.PrepareCullingBounds();
                                    // Unknown coarse bounds cannot reject posed geometry. Retain split exclusions
                                    // while keeping measured strip face selection and trusted mesh bounds.
                                    bool trusted = Culler.TrustsBounds(renderer) || renderer is LineRenderer || renderer is TrailRenderer;
                                    var bounds = trusted ? renderer.CullingBounds : default;
                                    if (!splitCull.Sees(in bounds, goLayer, trusted)) continue;
                                    // Suspend outer list filtering across MarkRendered so OnBecameVisible
                                    // callbacks that trigger nested built-in Camera.Render or DrawRenderer
                                    // do not inherit this shadow list's queue range or pass tags.
                                    using (SuspendListFilter()) renderer.MarkRendered();
                                }
                                try { renderer.CollectDraws(context, listItems); }
                                catch (Exception e) { Debug.LogException(e, renderer); }
                            }
                        }
                    }
                }
                finally
                {
                    s_CollectingList = prevCollecting;
                    s_CollectingShadows = prevShadows;
                }
                // Graphics.DrawMesh draws (default sorting layer), filtered as renderers are.
                bool defaultSortingLayer = allLayers || (layers.lowerBound <= 0 && layers.upperBound >= 0);
                if (includeDefaultBatchLayer && defaultSortingLayer && (!shadows.HasValue || !splitCull.Excluded))
                {
                    var queuedList = shadows.HasValue ? data.Queued : data.QueuedVisible;
                    for (int qIdx = 0; qIdx < queuedList.Count; qIdx++)
                    {
                        var q = queuedList[qIdx];
                        var casting = q.Lighting.Cast;
                        if (shadows.HasValue ? casting == ShadowCastingMode.Off : casting == ShadowCastingMode.ShadowsOnly) continue;
                        if ((filtering.layerMask & (1 << q.Layer)) == 0) continue;
                        if (shadows.HasValue)
                        {
                            var qBounds = q.WorldBounds ?? WorldBounds(q.Mesh.bounds, q.Matrix);
                            if (!splitCull.Sees(in qBounds, q.Layer, true)) continue;
                        }
                        if ((filtering.renderingLayerMask & q.RenderingLayerMask) == 0) continue;
                        if (ProceduralMeshes.IsIndirectQuads(q))
                        {
                            // Refused (with the Editor's error) by a list that would draw it.
                            if (q.Material != null && !OutsideList(q.Material, q.Material.QueueForDraw(), range, passTags)) ProceduralMeshes.RefusesIndirect(MeshTopology.Quads);
                            continue;
                        }
                        var queuedItem = QueuedItem(context, q);
                        if (!shadows.HasValue) queuedItem.QueuedVisibleSlot = qIdx + 1;
                        listItems.Add(queuedItem);
                    }
                }
                // BatchRendererGroup draw commands (default sorting layer): a shadow caster list takes
                // its light culling's.
                // The list's LightModes pick the passes a command's material draws (none with an
                // override material or shader, which draws instead).
                var commandPasses = drawing.overrideMaterial == null && drawing.overrideShader == null ? passTags : null;
                bool motionOnlyBrg = !shadows.HasValue && (drawing.perObjectData & PerObjectData.MotionVectors) != 0 && !filtering.forceAllMotionVectorObjects;
                if (shadows.HasValue) BatchCulling.CollectShadows(data, filtering, shadowLight, shadowSplit, commandPasses, listItems, ref s_Sequence, shadows.Value);
                else if (defaultSortingLayer) BatchCulling.Collect(context, data, filtering, drawing.mainLightIndex, commandPasses, listItems, ref s_Sequence, motionOnly: motionOnlyBrg);
                if (includeDefaultBatchLayer)
                {
                    foreach (var source in Sources)
                    {
                        if (shadows.HasValue && source is CanvasSystem) continue;
                        try { source.CollectCameraDraws(context, listItems); }
                        catch (Exception e) { Debug.LogException(e); }
                    }
                    if (!shadows.HasValue && defaultSortingLayer)
                        SrpCameraPlanes?.Invoke(context, data.Parameters.cullingMask, filtering, listItems);
                }
                // Per-object motion vectors: the objects with object motion alone. A list that forces
                // every object's motion vectors is unmeasured: it draws what it matches, with a warning.
                bool motion = !shadows.HasValue && (drawing.perObjectData & PerObjectData.MotionVectors) != 0;
                if (motion && filtering.forceAllMotionVectorObjects)
                {
                    WarnForcedMotionVectorsOnce();
                    motion = false;
                }
                if (motion)
                {
                    KeepObjectMotion(listItems);
                    if (s_PlayerLoopPipeline) s_MotionRendered = true;
                }
                var srpDispatch = ComputeSrpDispatchContext(shadows.HasValue, motion, passTags, range);
                // The list's draws by their places in listItems (the draws stay where they were
                // collected): those it keeps, in collection order, then sorted.
                var items = CollectionsMarshal.AsSpan(listItems);
                if (scratch.Order.Length < items.Length) scratch.Order = new int[Math.Max(items.Length, scratch.Order.Length * 2)];
                int count = 0;
                bool excludeMotion = Compat.RenderingMeasured && filtering.excludeMotionVectorObjects;
                bool anyGroups = false;
                bool anyLayerOrder = false;
                bool seqMonotonic = true;
                long prevSeq = long.MinValue;
                for (int i = 0; i < items.Length; i++)
                {
                    ref readonly var it = ref items[i];
                    if (it.PreFiltered)
                    {
                        if (excludeMotion && ExcludedByMotion(in it)) continue;
                    }
                    else if (LeftOutCore(in it, range, in drawing, motion, excludeMotion, passTags, scratch))
                        continue;
                    scratch.Order[count++] = i;
                    if (it.Groups != null) anyGroups = true;
                    if (it.SortingLayer != 0 || it.SortingOrder != 0) anyLayerOrder = true;
                    if (it.Sequence <= prevSeq) seqMonotonic = false;
                    prevSeq = it.Sequence;
                }
                var overrideMaterial = drawing.overrideMaterial;
                if (overrideMaterial != null && drawing.overrideShader != null)
                    Debug.LogError("overrideMaterial and overrideShader can't both be used in the same DrawRenderers call.");
                if (overrideMaterial != null) ScriptableRenderContext.ObserveQueuedProfilerMaterial(overrideMaterial);
                if (count == 0) return;
                var order = scratch.Order.AsSpan(0, count);
                var overrideShader = overrideMaterial == null ? drawing.overrideShader : null;
                int pass = GfxStream.TaggedPasses;
                if (overrideMaterial != null) pass = drawing.overrideMaterialPassIndex;
                // Unlike an immediate DrawMesh, the Editor treats -1 as the first override pass.
                else if (overrideShader != null) pass = Math.Max(0, drawing.overrideShaderPassIndex);
                SortRendererListNative(listItems, order, sorting.criteria, scratch,
                    isShadows: shadows.HasValue, explicitPass: overrideMaterial != null ? pass : -1, overrideMaterial: overrideMaterial);
                if (overrideMaterial == null && overrideShader == null)
                    GfxStream.PassTags(PassTagArrayFor(passTags));
                // Per-object lights: the additional lights reaching each renderer, as the pipeline's
                // light index map numbers them.
                if ((drawing.perObjectData & (PerObjectData.LightData | PerObjectData.LightIndices)) != 0)
                    ApplyPerObjectLightsCore(data, listItems, order, drawing.mainLightIndex, (drawing.perObjectData & PerObjectData.Lightmaps) != 0,
                        scratch.RendererPlainLights, scratch.RendererBaseLights, scratch.RendererLights, scratch.QueuedLights);
                if (scratch.MaterialHandles.Length < count) Array.Resize(ref scratch.MaterialHandles, Math.Max(count, scratch.MaterialHandles.Length * 2));
                var materialHandles = scratch.MaterialHandles;
                ulong overrideHandle = overrideMaterial != null ? overrideMaterial.Sync(profileDraw: false) : 0;
                Material lastSyncedMat = null;
                ulong lastSyncedHandle = 0;
                var syncItems = CollectionsMarshal.AsSpan(listItems);
                for (int i = 0; i < count; i++)
                {
                    if (overrideMaterial != null)
                    {
                        materialHandles[i] = overrideHandle;
                        continue;
                    }
                    var mat = syncItems[order[i]].Material;
                    if (overrideShader != null)
                        materialHandles[i] = ReplacementMaterial(mat, overrideShader).Sync(profileDraw: false);
                    else if (ReferenceEquals(mat, lastSyncedMat))
                        materialHandles[i] = lastSyncedHandle;
                    else
                    {
                        lastSyncedMat = mat;
                        materialHandles[i] = lastSyncedHandle = mat.Sync(profileDraw: false);
                    }
                }
                bool lightmaps = (drawing.perObjectData & PerObjectData.Lightmaps) != 0;
                bool probes = (drawing.perObjectData & PerObjectData.LightProbe) != 0;
                bool proxyVolumes = (drawing.perObjectData & PerObjectData.LightProbeProxyVolume) != 0;
                bool reflectionProbes = (drawing.perObjectData & (PerObjectData.ReflectionProbes | PerObjectData.ReflectionProbeData)) != 0;
                // The probe state for the draws, taken after the collection: scripts run while it
                // collects (OnBecameVisible of the shadow casters), none while it draws.
                bool pinProbes = reflectionProbes && ReflectionProbe.HasEnabledProbes;
                var probeSnapshot = pinProbes ? ReflectionProbe.PinSnapshot() : default;
                var keywords = DrawKeywordTracker.Capture();
                // Per-tag state blocks: switched between draws as their materials' tags change.
                int block = -1;
                Material lastPassCountMat = null;
                int lastPassCount = 1;
                int lastSrpPassIndex = -1;
                bool lastHasDisabledTagPass = false;
                Material lastDotsKeyMat = null;
                int lastDotsKeyPass = int.MinValue;
                bool lastDotsKeyFlip = false;
                ulong lastDotsSrpKey = 0;
                bool traceDetail = Trace.RenderDetailOn;
                bool hasOverride = overrideMaterial != null || overrideShader != null;
                bool profileDraw = overrideMaterial == null;
                bool isTaggedPass = pass == GfxStream.TaggedPasses;
                bool hasTagged = tagged != null;
                bool checkReflectionProbes = pinProbes;
                bool checkWindTrees = SpeedTreeWindSystem.HasWindTrees;
                bool measureDotsCrossFade = Compat.RenderingMeasured;
                bool allowCoalescing = !motion && overrideShader == null;
                bool allowAutoInstancing = overrideShader == null && drawing.enableInstancing;
                bool hasBakedProbes = probes && LightProbes.CurrentRenderSet.Positions.Length > 0;
                bool srpBatcherSetPass = GraphicsSettings.useScriptableRenderPipelineBatching
                    && GraphicsSettings.currentRenderPipeline != null
                    && overrideShader == null;
                try
                {
                    var emitItems = CollectionsMarshal.AsSpan(listItems);
                    for (int i = 0; i < count; i++)
                    {
                        ref readonly var item = ref emitItems[order[i]];
                        var effectiveDrawMat = overrideMaterial ?? item.Material;
                        int drawnPasses;
                        int srpPassIndex;
                        bool hasDisabledTagPass;
                        if (isTaggedPass)
                        {
                            if (ReferenceEquals(item.Material, lastPassCountMat))
                            {
                                drawnPasses = lastPassCount;
                                srpPassIndex = lastSrpPassIndex;
                                hasDisabledTagPass = lastHasDisabledTagPass;
                            }
                            else
                            {
                                lastPassCountMat = item.Material;
                                hasDisabledTagPass = lastHasDisabledTagPass = !hasOverride && HasDisabledTagPass(item.Material, passTags);
                                if (item.Material.shader?.PassInfo is { Found: true } listed)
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
                        }
                        else
                        {
                            drawnPasses = 1;
                            srpPassIndex = pass >= 0 ? pass : -1;
                            hasDisabledTagPass = !hasOverride && HasDisabledTagPass(item.Material, passTags);
                        }
                        if (hasDisabledTagPass && ShaderPassInfo.Of(item.Material.shader) is ShaderPassInfo info)
                        {
                            bool moving = motion && MovingObject(item);
                            foreach (var p in TaggedPasses(item.Material, info, passTags, includeDisabled: moving))
                            {
                                if (hasTagged) SelectTaggedState(tagged, item.Material, p, ref block);
                                if (motion) NextDrawMotion(item);
                                EmitRendererListDraw(in item, effectiveDrawMat, materialHandles[i], p, lightmaps, probes, proxyVolumes, checkReflectionProbes, checkWindTrees,
                                    measureDotsCrossFade, 1, profileDraw: true, srpBatcherSetPass, srpPassIndex: p, ref keywords, srpDispatch);
                            }
                            continue;
                        }
                        if (hasTagged)
                        {
                            // A pass tag is the drawn pass's: the list's first LightMode the material has
                            // where the renderer picks it (several drawn passes share the first's block).
                            int drawnPass = pass;
                            if (tagged.PassTag && pass < 0)
                            {
                                // An override material's pass is its own (a negative index: no pass tag).
                                drawnPass = -1;
                                if (overrideMaterial == null && ShaderPassInfo.Of(item.Material.shader) is ShaderPassInfo tags)
                                {
                                    var match = MatchListPasses(tags, scratch);
                                    if (match.Count > 0) drawnPass = match.FirstPass;
                                    if (match.Count > 1) WarnSharedPassTagOnce();
                                }
                            }
                            var drawn = overrideMaterial ?? (overrideShader != null ? null : item.Material);
                            SelectTaggedState(tagged, drawn ?? ReplacementMaterial(item.Material, overrideShader), drawnPass, ref block);
                        }
                        // Path 1: Coalesce consecutive static-batched draws with contiguous index ranges
                        // in the combined mesh into a single DrawIndexRange + Draw call.
                        bool notDots = !item.Dots.HasValue;
                        if (!notDots && !motion && !traceDetail && item.Renderer == null
                            && (item.Lighting == null
                                || ((!lightmaps || item.Lighting.LightmapIndex < 0)
                                    && (!probes || item.Lighting.Probes != LightProbeUsage.BlendProbes)
                                    && (!checkReflectionProbes || item.Lighting.Reflections == ReflectionProbeUsage.Off)))
                            && item.Masked == null && !item.CanvasDraw && !item.Setup.HasValue
                            && (item.TypedProperties == null || item.TypedProperties.Count == 0)
                            && (!item.RenderingLayerMask.HasValue || item.RenderingLayerMask.Value == DefaultRenderingLayerMask))
                        {
                            var dots = item.Dots.Value;
                            uint targetBits = keywords.GlobalBits;
                            if (measureDotsCrossFade)
                            {
                                if (dots.LodCrossFadeKeyword) targetBits |= BakedLighting.KeywordLodFadeCrossFade;
                                else targetBits &= ~BakedLighting.KeywordLodFadeCrossFade;
                            }
                            keywords.Apply(targetBits);
                            s_DrawCount++;
                            ulong dotsSrpKey = 0UL;
                            if (srpBatcherSetPass)
                            {
                                bool flip = (dots.Header.Flags & 1u) != 0;
                                if (ReferenceEquals(effectiveDrawMat, lastDotsKeyMat) && srpPassIndex == lastDotsKeyPass && flip == lastDotsKeyFlip)
                                {
                                    dotsSrpKey = lastDotsSrpKey;
                                }
                                else
                                {
                                    lastDotsKeyMat = effectiveDrawMat;
                                    lastDotsKeyPass = srpPassIndex;
                                    lastDotsKeyFlip = flip;
                                    dotsSrpKey = lastDotsSrpKey = ComputeSrpSetPassKey(effectiveDrawMat, srpPassIndex, flip, drawMode: 2u);
                                }
                            }
                            Unbound.Runtime.BatchCulling.Draw(in item, dots, materialHandles[i], pass, item.Properties, drawnPasses,
                                manageCrossFadeKeyword: false, srpSetPassKey: dotsSrpKey);
                            if (profileDraw && drawnPasses > 0 && item.Material != null && item.Material.m_Handle == materialHandles[i])
                                item.Material.MarkProfilerDrawEmitted();
                            continue;
                        }
                        if (notDots && allowCoalescing && item.StaticBatchIndexCount > 0 && i + 1 < count
                            && CanCoalesceStaticBatch(in item, lightmaps, probes, hasBakedProbes, checkWindTrees, hasOverride, passTags,
                                out var headSbMr, out bool headSbLm, out var headSbWind, out bool headSbWindDrawn, out bool headSbWindMotion))
                        {
                            ulong headMatHandle = materialHandles[i];
                            var headRoot = headSbMr.m_StaticBatchRoot;
                            uint headRlm = headSbMr.renderingLayerMask;
                            int headLmIdx = headSbLm ? headSbMr.lightmapIndex : -1;
                            uint batchIndexStart = item.StaticBatchIndexStart;
                            uint batchIndexCount = item.StaticBatchIndexCount;
                            int batchLen = 1;
                            for (int j = i + 1; j < count; j++)
                            {
                                if (materialHandles[j] != headMatHandle) break;
                                ref readonly var next = ref emitItems[order[j]];
                                if (next.Mesh != item.Mesh || next.StaticBatchIndexCount == 0) break;
                                if (next.StaticBatchIndexStart != batchIndexStart + batchIndexCount) break;
                                if (!CanCoalesceStaticBatch(in next, lightmaps, probes, hasBakedProbes, checkWindTrees, hasOverride, passTags,
                                    out var nextSbMr, out bool nextSbLm, out var nextSbWind, out bool nextSbWindDrawn, out bool nextSbWindMotion))
                                    break;
                                if (!ReferenceEquals(nextSbMr.m_StaticBatchRoot, headRoot)) break;
                                if (nextSbMr.renderingLayerMask != headRlm) break;
                                if (headSbLm != nextSbLm) break;
                                if (headSbLm && nextSbMr.lightmapIndex != headLmIdx) break;
                                if (probes && !headSbLm && nextSbMr.lightProbeUsage != headSbMr.lightProbeUsage) break;
                                if (checkWindTrees && (!ReferenceEquals(nextSbWind, headSbWind) || nextSbWindDrawn != headSbWindDrawn || nextSbWindMotion != headSbWindMotion)) break;
                                if (checkReflectionProbes && !ReflectionProbe.SameProbeBlend(headSbMr, nextSbMr, srp: true)) break;
                                if (!SameDrawProperties(item.Properties, next.Properties) || !ReferenceEquals(item.TypedProperties, next.TypedProperties)) break;
                                batchIndexCount += next.StaticBatchIndexCount;
                                batchLen++;
                            }
                            if (batchLen >= 2)
                            {
                                long totalTris = 0;
                                long totalVerts = 0;
                                bool markWind = headSbWind != null && SpeedTreeWindSystem.AnyWind;
                                for (int k = 0; k < batchLen; k++)
                                {
                                    ref readonly var member = ref emitItems[order[i + k]];
                                    if (markWind) SpeedTreeWindSystem.MarkDrawnWithWind(member.Renderer);
                                    totalTris += member.Triangles;
                                    totalVerts += member.Vertices;
                                }
                                EmitRendererListStaticBatch(in item, effectiveDrawMat, headMatHandle, pass, batchIndexStart, batchIndexCount,
                                    totalTris, totalVerts, lightmaps, probes, proxyVolumes, checkReflectionProbes, checkWindTrees,
                                    drawnPasses, profileDraw, srpBatcherSetPass, srpPassIndex, ref keywords);
                                i += batchLen - 1;
                                continue;
                            }
                        }
                        // Path 2: Coalesce consecutive instanced Terrain patches sharing the same
                        // edge-fold mesh, terrain renderer, and material into one GPU instanced batch.
                        if (notDots && allowCoalescing && item.Setup.HasValue && i + 1 < count
                            && IsInstancedTerrainPatch(in item, effectiveDrawMat, hasOverride, passTags, out var headTr, out var headTp))
                        {
                            ulong headMatHandle = materialHandles[i];
                            int maxEnd = Math.Min(count, i + GfxStream.MaxGpuInstancesPerBatch);
                            var models = scratch.InstancedModels;
                            var tpData = scratch.InstancedTerrainPatchData;
                            models[0] = item.Model;
                            tpData[0] = headTp;
                            long totalTris = item.Triangles;
                            long totalVerts = item.Vertices;
                            int batchLen = 1;
                            for (int j = i + 1; j < maxEnd; j++)
                            {
                                if (materialHandles[j] != headMatHandle) break;
                                ref readonly var next = ref emitItems[order[j]];
                                if (next.Mesh != item.Mesh || next.Submesh != item.Submesh) break;
                                if (!ReferenceEquals(next.Renderer, headTr)) break;
                                if (!IsInstancedTerrainPatch(in next, overrideMaterial ?? next.Material, hasOverride, passTags, out _, out var nextTp))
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
                                EmitRendererListInstancedBatch(in item, effectiveDrawMat, headMatHandle, pass,
                                    models.AsSpan(0, batchLen), ReadOnlySpan<Vector4>.Empty, tpData.AsSpan(0, batchLen),
                                    totalTris, totalVerts, lightmaps, probes, proxyVolumes, checkReflectionProbes, checkWindTrees,
                                    drawnPasses, profileDraw, srpBatcherSetPass, srpPassIndex, ref keywords);
                                i += batchLen - 1;
                                continue;
                            }
                        }
                        // Path 3: Coalesce consecutive compatible MeshRenderer draws into one hardware GPU instanced batch.
                        // In per-object motion vector passes (`motion == true`), still MeshRenderers
                        // (m_PreviousModel == item.Model, or ForceNoMotion) can share one GPU-instanced
                        // batch because UNITY_PREV_MATRIX_M resolves to unity_PrevObjectToWorldArray
                        // (= each instance's current model matrix) under INSTANCING_ON.
                        if (notDots && allowAutoInstancing && i + 1 < count)
                        {
                            var effectiveMat = effectiveDrawMat;
                            if (CanAutoInstance(in item, effectiveMat, lightmaps, probes, hasBakedProbes, checkWindTrees, hasOverride, passTags,
                                out var headMr, out bool headLightmapped, out var headWind, out bool headWindDrawn, out bool headWindMotion))
                            {
                                var headMotionMode = headMr.motionVectorGenerationMode;
                                bool headMotionOk = !motion
                                    || headMotionMode == MotionVectorGenerationMode.ForceNoMotion
                                    || (headMotionMode == MotionVectorGenerationMode.Object
                                        && headMr.m_HasPreviousModel && headMr.m_PreviousModel == item.Model);
                                if (headMotionOk)
                                {
                                    bool headMirrored = IsMirrored(in item.Model);
                                    uint headRlm = headMr.renderingLayerMask;
                                    int headLmIdx = headLightmapped ? headMr.lightmapIndex : -1;
                                    ulong headMatHandle = materialHandles[i];
                                    int maxEnd = Math.Min(count, i + GfxStream.MaxGpuInstancesPerBatch);
                                    int batchLen = 1;
                                    for (int j = i + 1; j < maxEnd; j++)
                                    {
                                        if (materialHandles[j] != headMatHandle) break;
                                        ref readonly var next = ref emitItems[order[j]];
                                        if (next.Mesh != item.Mesh || next.Submesh != item.Submesh) break;
                                        if (!CanAutoInstance(in next, overrideMaterial ?? next.Material, lightmaps, probes, hasBakedProbes, checkWindTrees, hasOverride, passTags,
                                            out var nextMr, out bool nextLightmapped, out var nextWind, out bool nextWindDrawn, out bool nextWindMotion))
                                            break;
                                        if (motion)
                                        {
                                            var nextMotionMode = nextMr.motionVectorGenerationMode;
                                            if (nextMotionMode != headMotionMode) break;
                                            if (nextMotionMode == MotionVectorGenerationMode.Object
                                                && (!nextMr.m_HasPreviousModel || nextMr.m_PreviousModel != next.Model))
                                                break;
                                        }
                                        if (IsMirrored(in next.Model) != headMirrored) break;
                                        if (nextMr.renderingLayerMask != headRlm) break;
                                        if (headLightmapped != nextLightmapped) break;
                                        if (headLightmapped && nextMr.lightmapIndex != headLmIdx) break;
                                        if (probes && !headLightmapped && nextMr.lightProbeUsage != headMr.lightProbeUsage) break;
                                        if (checkWindTrees && (!ReferenceEquals(nextWind, headWind) || nextWindDrawn != headWindDrawn || nextWindMotion != headWindMotion)) break;
                                        if (checkReflectionProbes && !ReflectionProbe.SameProbeBlend(headMr, nextMr, srp: true)) break;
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
                                        bool seedForceNoMotion = motion && headMotionMode == MotionVectorGenerationMode.ForceNoMotion;
                                        int frameCount = seedForceNoMotion ? Time.frameCount : 0;
                                        for (int k = 0; k < batchLen; k++)
                                        {
                                            ref readonly var member = ref emitItems[order[i + k]];
                                            if (markWind) SpeedTreeWindSystem.MarkDrawnWithWind(member.Renderer);
                                            if (seedForceNoMotion)
                                            {
                                                var r = member.Renderer;
                                                if (!r.m_HasPreviousModel || r.m_FirstDrawnFrame == frameCount)
                                                {
                                                    r.m_PreviousModel = member.Model;
                                                    r.m_PreviousModelVersion = null;
                                                    r.m_HasPreviousModel = true;
                                                    r.m_FirstDrawnFrame = frameCount;
                                                    MarkMotionRendererPending(r);
                                                }
                                            }
                                            models[k] = member.Model;
                                            if (headLightmapped) lmSts[k] = member.Renderer.lightmapScaleOffset;
                                            totalTris += member.Triangles;
                                            totalVerts += member.Vertices;
                                        }
                                        if (motion)
                                            GfxStream.NextDrawMotion(item.Model, new Vector4(0f, headMotionMode == MotionVectorGenerationMode.ForceNoMotion ? 0f : 1f, 0f, 0f));
                                        EmitRendererListInstancedBatch(in item, effectiveMat, headMatHandle, pass,
                                            models.AsSpan(0, batchLen),
                                            headLightmapped ? lmSts.AsSpan(0, batchLen) : ReadOnlySpan<Vector4>.Empty,
                                            ReadOnlySpan<Vector4>.Empty,
                                            totalTris, totalVerts,
                                            lightmaps, probes, proxyVolumes, checkReflectionProbes, checkWindTrees,
                                            drawnPasses, profileDraw, srpBatcherSetPass, srpPassIndex, ref keywords,
                                            stillMotion: motion);
                                        i += batchLen - 1;
                                        continue;
                                    }
                                }
                            }
                        }
                        // Path 4: Coalesce consecutive compatible 2D SpriteRenderer / TilemapRenderer draws in native Rust.
                        if (notDots && allowCoalescing && drawnPasses == 1 && i + 1 < count
                            && TryEmitSrpSpriteBatch(emitItems, order, materialHandles, i, count, effectiveDrawMat, pass,
                                hasOverride, lightmaps, probes, proxyVolumes, checkReflectionProbes, checkWindTrees,
                                measureDotsCrossFade, drawnPasses, profileDraw, srpBatcherSetPass, srpPassIndex, ref keywords, srpDispatch, out int spriteConsumed))
                        {
                            i += spriteConsumed - 1;
                            continue;
                        }
                        if (motion) NextDrawMotion(item);
                        EmitRendererListDraw(in item, effectiveDrawMat, materialHandles[i], pass, lightmaps, probes, proxyVolumes, checkReflectionProbes, checkWindTrees,
                            measureDotsCrossFade, drawnPasses, profileDraw, srpBatcherSetPass, srpPassIndex, ref keywords, srpDispatch);
                    }
                }
                finally
                {
                    keywords.RestoreGlobals();
                    if (block >= 0) GfxStream.StateOverride(null);
                    if (pinProbes) probeSnapshot.Dispose();
                }
            }
            finally
            {
                s_ActiveListScratch = prevScratch;
                s_CollectingList = prevCollecting;
                s_CollectingShadows = prevShadows;
                ReturnListScratch(scratch);
            }
        }
    }
}
