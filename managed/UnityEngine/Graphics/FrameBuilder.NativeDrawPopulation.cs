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
        /// lightmaps/probes/reflections + direct Rust-to-Rust submission). Returns false if any
        /// unsupported Built-in feature (cookies with shadows, shadowmask mixing, vertex-lit
        /// shaders, projectors, replacement shader, or mixed C# sources/queued draws) requires the
        /// item-by-item path.</summary>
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
            if (visibleCount <= 0 || visibleSlots == null) return s_Items.Count == 0;
            if (!RenderWorldNative.HasDrawTable || s_ShadowSlotCacheDepth != 0 || GfxStream.HasPendingDrawState)
                return false;
            if (context.BuiltinVisibleLayoutEpoch != RenderRegistry.Renderers.SlotLayoutEpoch
                || !RenderRegistry.Renderers.EnsureNativeSynced())
                return false;
            if (camera.m_ReplacementShader != null || Trace.RenderDetailOn || s_ShadowmaskLight != null || SpriteMasking.HasActiveMasks)
                return false;
            for (int si = 0; si < Sources.Count; si++)
            {
                if (Sources[si] is CanvasSystem cs)
                {
                    if (cs.HasActiveCameraDraws(context, rangeLow, rangeHigh, ~0)) return false;
                }
                else
                {
                    return false;
                }
            }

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
                if (globalKws.Contains("POINT")) globalKwBits |= 1u << 16;
                if (globalKws.Contains("SPOT")) globalKwBits |= 1u << 17;
                if (globalKws.Contains("DIRECTIONAL")) globalKwBits |= 1u << 18;
                if (globalKws.Contains("POINT_COOKIE")) globalKwBits |= 1u << 19;
                if (globalKws.Contains("DIRECTIONAL_COOKIE")) globalKwBits |= 1u << 20;
            }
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
                bool inlineDirectSubmit = GfxStream.CanDirectSubmitNative && !GfxStream.Pending;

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
                    CanDirectEmit = 1,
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
                RenderWorldNative.DrawTableCollectAndEmitVisible(table.TableId, visibleSlots, visibleCount, in vp, out var res);
                s_Sequence = res.NextSequence;
                if (res.EmittedDirect != 0)
                {
                    EmitNativeDirectResult(table, null, in res, setPassTags: false);
                    return true;
                }
                if (res.FallbackCount > 0) return false;

                int uncachedCount = (int)res.UncachedCount;
                if (uncachedCount == 0) return true;
                if (uncachedCount > s_UncachedSlotsScratch.Length)
                    s_UncachedSlotsScratch = new uint[Math.Max(uncachedCount, s_UncachedSlotsScratch.Length * 2)];
                fixed (uint* dst = s_UncachedSlotsScratch)
                    Buffer.MemoryCopy(res.UncachedPtr, dst, (long)uncachedCount * sizeof(uint), (long)uncachedCount * sizeof(uint));

                bool hasWindTrees = SpeedTreeWindSystem.HasWindTrees;
                int frameCount = Time.frameCount;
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
                        RenderWorldNative.DrawTableSetSlot(table.TableId, (uint)slot, stamp, RenderWorldNative.DrawSlotSkip, null, 0, 0,
                            ReadOnlySpan<NativeDrawEntry>.Empty, false, rangeLow, rangeHigh, true, ZeroDistKey, ref s_Sequence);
                        continue;
                    }
                    if (!TryPopulateBuiltinNativeSlot(table, slot, r, stamp, rangeLow, rangeHigh, reflections, anyTextMesh, hasWindTrees, context))
                    {
                        RenderWorldNative.DrawTableSetSlot(table.TableId, (uint)slot, stamp, RenderWorldNative.DrawSlotFallback, null, 0, 0,
                            ReadOnlySpan<NativeDrawEntry>.Empty, false, rangeLow, rangeHigh, true, ZeroDistKey, ref s_Sequence);
                        table.Populated = true;
                        return false;
                    }
                }
                s_Sequence = Math.Max(s_Sequence, res.NextSequence);
                SyncNativeDrawStringIds(PerObjectData.Lightmaps | PerObjectData.LightProbe | PerObjectData.OcclusionProbe | PerObjectData.ReflectionProbes, isBuiltinForward: true);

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
                    DirectSubmit = (GfxStream.CanDirectSubmitNative && !GfxStream.Pending) ? (byte)1 : (byte)0,
                    AllSortingLayers = 1,
                    IsShadows = 0,
                    HasScissor = hasScissor ? (byte)1 : (byte)0,
                    Scissor = activeScissor,
                };
                RenderWorldNative.DrawTableSortAndEmitMixed(table.TableId, in ep, ReadOnlySpan<NativeSortKey>.Empty, out res);
                EmitNativeDirectResult(table, null, in res, setPassTags: false);
                return true;
            }
            finally
            {
                if (reflections) probeSnapshot.Dispose();
                s_ShadowSlotCacheDepth--;
            }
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
                    RendererInstanceId = mr.GetInstanceID(),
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
            table.EntryCount += addedCount;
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
                                    RendererInstanceId = mr.GetInstanceID(),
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
                            table.EntryCount += addedCount;
                            table.Populated = true;
                            return;
                        }
                    }
                }
            }

            if (r is SkinnedMeshRenderer skinned
                && TryPopulateSkinnedNativeDrawTableSlot(table, slot, skinned, stamp, isShadows, passMode, passTags, rangeLow, rangeHigh,
                    useSortLayer, useQueue, useFrontToBack, backToFront, lightmaps, probes, proxyVolumes, reflections, context, tagged, excludeMotion))
                return;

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
            if (r is MeshRenderer || r is SkinnedMeshRenderer || r is SpriteRenderer)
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
            if (!skinRoot.TryGetNativeTransformHandle(out var modelHeader, out var modelSlot, out var modelVersion))
                return false;
            var model = skinRoot.LocalToWorldFast;
            bool mirrored = IsMirrored(in model);
            var materials = smr.m_Materials;
            int matCount = materials.Length;
            if (matCount == 0)
            {
                RenderWorldNative.DrawTableSetSlot(table.TableId, (uint)slot, stamp, RenderWorldNative.DrawSlotSkip, null, 0, 0,
                    ReadOnlySpan<NativeDrawEntry>.Empty, false, rangeLow, rangeHigh, useQueue, ZeroDistKey, ref s_Sequence);
                if (!table.SkinnedSlots.Contains(slot)) table.SkinnedSlots.Add(slot);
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
                    Flags = RenderWorldNative.DrawEntryFlagHasModel,
                    MaterialSlot = matSlot,
                    RendererSlot = (uint)slot,
                    ExplicitPass = GfxStream.TaggedPasses,
                    ForwardAddPass = -1,
                    SortingLayer = sortLayerVal,
                    SortingOrder = sortOrder,
                    RendererPriority = priority,
                    TaggedBlockIdx = cm.TaggedBlockIdx,
                    RendererInstanceId = smr.GetInstanceID(),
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
            if (!table.SkinnedSlots.Contains(slot)) table.SkinnedSlots.Add(slot);
            table.SkinPass = SkinnedMeshRenderer.SkinPass;
            table.EntryCount += addedCount;
            table.Populated = true;
            return true;
        }
    }
}
