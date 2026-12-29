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
        sealed class SrpShadowConfigAccessors
        {
            internal Func<RenderPipelineAsset, float> ShadowDistance;
            internal Func<RenderPipelineAsset, bool> MainShadows;
            internal Func<RenderPipelineAsset, bool> MainLightEnabled;
            internal Func<RenderPipelineAsset, bool> AdditionalShadows;
            internal Func<RenderPipelineAsset, bool> AdditionalLightsEnabled;
            internal bool SingleMainDirectional;
        }

        static System.Reflection.PropertyInfo FindPublicInstanceProperty(Type assetType, string propertyName)
        {
            const System.Reflection.BindingFlags Flags =
                System.Reflection.BindingFlags.Public | System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.DeclaredOnly;
            for (var t = assetType; t != null && typeof(RenderPipelineAsset).IsAssignableFrom(t); t = t.BaseType)
            {
                var prop = t.GetProperty(propertyName, Flags);
                if (prop != null) return prop;
            }
            return null;
        }

        static Func<RenderPipelineAsset, TVal> WrapPipelineGetter<TAsset, TVal>(System.Reflection.MethodInfo m)
            where TAsset : RenderPipelineAsset
        {
            var d = (Func<TAsset, TVal>)Delegate.CreateDelegate(typeof(Func<TAsset, TVal>), m);
            return asset => d((TAsset)asset);
        }

        static Func<RenderPipelineAsset, bool> WrapPipelineNonZeroEnumGetter<TAsset, TEnum>(System.Reflection.MethodInfo m)
            where TAsset : RenderPipelineAsset
            where TEnum : struct, Enum
        {
            var d = (Func<TAsset, TEnum>)Delegate.CreateDelegate(typeof(Func<TAsset, TEnum>), m);
            return asset => !EqualityComparer<TEnum>.Default.Equals(d((TAsset)asset), default);
        }

        static Func<RenderPipelineAsset, TVal> CreatePipelineGetter<TVal>(Type assetType, string propertyName)
        {
            var prop = FindPublicInstanceProperty(assetType, propertyName);
            var m = prop?.GetGetMethod(false);
            if (m == null || m.ReturnType != typeof(TVal) || m.DeclaringType == null
                || !typeof(RenderPipelineAsset).IsAssignableFrom(m.DeclaringType)) return null;
            if (!System.Runtime.CompilerServices.RuntimeFeature.IsDynamicCodeSupported)
                return asset => (TVal)m.Invoke(asset, null);
            var helper = typeof(FrameBuilder).GetMethod(nameof(WrapPipelineGetter), System.Reflection.BindingFlags.Static | System.Reflection.BindingFlags.NonPublic)
                ?.MakeGenericMethod(m.DeclaringType, typeof(TVal));
            return (Func<RenderPipelineAsset, TVal>)helper?.Invoke(null, new object[] { m });
        }

        static Func<RenderPipelineAsset, bool> CreatePipelineNonZeroEnumGetter(Type assetType, string propertyName)
        {
            var prop = FindPublicInstanceProperty(assetType, propertyName);
            var m = prop?.GetGetMethod(false);
            if (m == null || !m.ReturnType.IsEnum || m.DeclaringType == null
                || !typeof(RenderPipelineAsset).IsAssignableFrom(m.DeclaringType)) return null;
            if (!System.Runtime.CompilerServices.RuntimeFeature.IsDynamicCodeSupported)
                return asset => Convert.ToInt64(m.Invoke(asset, null)) != 0L;
            var helper = typeof(FrameBuilder).GetMethod(nameof(WrapPipelineNonZeroEnumGetter), System.Reflection.BindingFlags.Static | System.Reflection.BindingFlags.NonPublic)
                ?.MakeGenericMethod(m.DeclaringType, m.ReturnType);
            return (Func<RenderPipelineAsset, bool>)helper?.Invoke(null, new object[] { m });
        }

        /// <summary>Dispatches <c>OnBecameVisible</c> for newly visible renderers collected from a
        /// native cull and invalidates the dynamic sync cache afterward so subsequent culls pick up
        /// any mutations made by user visibility callbacks.</summary>
        internal static bool DeliverNewlyVisibleFromNative(List<Renderer> snapNew, int frameCount)
        {
            bool anyDelivered = false;
            try
            {
                for (int i = 0; i < snapNew.Count; i++)
                {
                    var r = snapNew[i];
                    if (r && r.DeliverVisibleFromNative(frameCount))
                        anyDelivered = true;
                }
            }
            finally
            {
                RenderWorldNative.InvalidateDynamicSync();
            }
            return anyDelivered;
        }

        static void GetSrpShadowConfig(
            RenderPipelineAsset asset,
            out float shadowDistance,
            out bool mainShadows,
            out bool additionalShadows,
            out bool singleMainDirectional)
        {
            if (asset == null)
            {
                bool enabled = QualitySettings.shadows != ShadowQuality.Disable;
                shadowDistance = QualitySettings.shadowDistance;
                mainShadows = enabled;
                additionalShadows = enabled;
                singleMainDirectional = false;
                return;
            }
            var type = asset.GetType();
            if (!ReferenceEquals(type, s_CachedSrpAssetType))
            {
                var acc = new SrpShadowConfigAccessors
                {
                    ShadowDistance = CreatePipelineGetter<float>(type, "shadowDistance"),
                    MainShadows = CreatePipelineGetter<bool>(type, "supportsMainLightShadows"),
                    MainLightEnabled = CreatePipelineNonZeroEnumGetter(type, "mainLightRenderingMode"),
                    AdditionalShadows = CreatePipelineGetter<bool>(type, "supportsAdditionalLightShadows"),
                    AdditionalLightsEnabled = CreatePipelineNonZeroEnumGetter(type, "additionalLightsRenderingMode"),
                };
                acc.SingleMainDirectional = acc.MainShadows != null || acc.MainLightEnabled != null;
                s_CachedSrpShadowAccessors = acc;
                s_CachedSrpAssetType = type;
            }
            var a = s_CachedSrpShadowAccessors;
            shadowDistance = a.ShadowDistance != null ? a.ShadowDistance(asset) : QualitySettings.shadowDistance;
            bool fallback = QualitySettings.shadows != ShadowQuality.Disable;
            mainShadows = (a.MainShadows != null ? a.MainShadows(asset) : fallback)
                && (a.MainLightEnabled == null || a.MainLightEnabled(asset));
            additionalShadows = (a.AdditionalShadows != null ? a.AdditionalShadows(asset) : fallback)
                && (a.AdditionalLightsEnabled == null || a.AdditionalLightsEnabled(asset));
            singleMainDirectional = a.SingleMainDirectional;
        }

        /// <summary>Zero-render fast-sim frame book-keeping: applies pending screen resolution
        /// updates, runs pure-CPU camera visibility culling (updating <see cref="Renderer.isVisible"/>,
        /// <c>OnBecameVisible</c>/<c>OnBecameInvisible</c>, and <see cref="CullingGroup"/> without
        /// preparing draw geometry or opening a GPU stream), and clears per-frame transient
        /// queues/temporaries.</summary>
        internal static void SkipRenderFrame()
        {
            RenderWorldNative.InvalidateDynamicSync();
            Screen.BeginRendering();
            if (Application.IsPlayingRuntime)
                CullVisibilityForSkipRender();
            Immediate.Queued.Clear();
            Culling.EndFrame();
            RenderTexture.CollectTemporaries();
            GpuHandleLease.DrainPendingReleases();
        }

        static void CullVisibilityForSkipRender()
        {
            if (s_InSkipRenderCull) return;
            s_InSkipRenderCull = true;
            s_SkipRenderCameras.Clear();
            try
            {
                Camera.CollectActiveInto(s_SkipRenderCameras);
                if (s_SkipRenderCameras.Count == 0) return;

                bool screen = UnityEngine.Rendering.OnDemandRendering.RendersThisFrame;
                int gameDisplay = EditorSession.InteractiveEditMode ? EditModeView.GameViewDisplay : 0;
                for (int i = s_SkipRenderCameras.Count - 1; i >= 0; i--)
                {
                    var c = s_SkipRenderCameras[i];
                    if ((!c.RendersOffscreen && c.targetDisplay != gameDisplay) || (!screen && !c.RendersOffscreen))
                        s_SkipRenderCameras.RemoveAt(i);
                }
                int camCount = s_SkipRenderCameras.Count;
                if (camCount == 0) return;

                // Match Render() camera ordering (offscreen cameras first, each group stably sorted by depth).
                PartitionOffscreenCamerasFirst(s_SkipRenderCameras);

                bool isSrp = GraphicsSettings.currentRenderPipeline != null;
                var previousCamera = Camera.current;
                Destruction.ImmediateForbiddenDepth++;
                try
                {
                    for (int i = 0; i < camCount; i++)
                    {
                        var camera = s_SkipRenderCameras[i];
                        if (!camera || !camera.isActiveAndEnabled) continue;
                        Camera.Internal_SetCurrent(camera);
                        camera.UpdateVelocity();
                        if (Compat.TerrainAutoConnectMeasured && !camera.m_EnvironmentCapture) Terrain.ConnectTiles();
                        CullingGroup.EvaluateForCamera(camera);
                        if (!camera || !camera.isActiveAndEnabled) continue;
                        if (isSrp)
                        {
                            CullSrpCameraVisibility(camera);
                        }
                        else
                        {
                            using var scope = RentContext(camera);
                            var context = scope.Context;
                            CullBuiltinCameraVisibility(context, camera, context.CullingMask);
                            if (camera && camera.isActiveAndEnabled)
                                CullBuiltinShadowVisibilityForSkipRender(context);
                        }
                    }
                }
                finally
                {
                    Camera.Internal_SetCurrent(previousCamera);
                    Destruction.ImmediateForbiddenDepth--;
                }
            }
            finally
            {
                s_SkipRenderCameras.Clear();
                s_InSkipRenderCull = false;
            }
        }

        static void CullSrpCameraVisibility(Camera camera)
        {
            if (!camera.TryGetCullingParameters(out var cp)) return;
            uint mask = cp.cullingMask;
            int planeCount = Math.Clamp(cp.cullingPlaneCount, 0, 10);
            if (planeCount == 0) return;
            var lodParams = LODGroup.CameraLodParams.For(camera);
            ulong cameraSceneMask = camera.EffectiveSceneCullingMask;

            if (RenderRegistry.Renderers.EnsureNativeSynced())
            {
                int frameCount = Time.frameCount;
                RenderWorldNative.SyncDynamicRenderers(mask, useCullingBounds: false, prepare: true);
                var cullParams = new NativeSrpCullParams
                {
                    CullingMask = mask,
                    PlaneCount = (uint)planeCount,
                    Lod = NativeLodParams.From(true, in lodParams),
                    FrameCount = frameCount,
                    MarkVisible = 1,
                    TransformMeasured = Compat.TransformLocalPoseMatrixMeasured ? 1 : 0,
                    BoundsMeasured = Compat.BoundsTransformMeasured ? 1 : 0,
                    ForceBruteForce = 0,
                    SceneCullingMask = cameraSceneMask,
                };
                for (int i = 0; i < planeCount; i++)
                {
                    var p = cp.GetCullingPlane(i);
                    cullParams.Planes[i] = NativePlane.From(in p);
                }
                var counts = RenderWorldNative.CullCameraSrp(
                    in cullParams,
                    out var visBuf,
                    out var newVisBuf,
                    out var gpuNewBuf,
                    out _);

                int visCount = (int)counts.VisibleCount;
                for (int i = 0; i < visCount; i++)
                {
                    var r = RenderRegistry.Renderers.SlotAt((int)visBuf[i]);
                    if (r && r.shadowCastingMode != ShadowCastingMode.ShadowsOnly)
                        r.m_RenderedFrame = frameCount;
                }
                RenderWorldNative.StampGpuDrivenRenderedFrame(frameCount);

                int gpuNewCount = (int)counts.GpuDrivenNewlyVisibleCount;
                int newCount = (int)counts.NewlyVisibleCount;
                if (gpuNewCount > 0 || newCount > 0)
                {
                    var snapNew = RenderWorldNative.RentRendererList();
                    try
                    {
                        for (int i = 0; i < gpuNewCount; i++)
                        {
                            var r = RenderRegistry.Renderers.SlotAt((int)gpuNewBuf[i]);
                            if (r) snapNew.Add(r);
                        }
                        for (int i = 0; i < newCount; i++)
                        {
                            var r = RenderRegistry.Renderers.SlotAt((int)newVisBuf[i]);
                            if (r) snapNew.Add(r);
                        }
                        if (DeliverNewlyVisibleFromNative(snapNew, frameCount) && camera && camera.isActiveAndEnabled)
                            lodParams = LODGroup.CameraLodParams.For(camera);
                    }
                    finally
                    {
                        RenderWorldNative.ReturnRendererList(snapNew);
                    }
                }
            }
            else
            {
                Span<Plane> planes = stackalloc Plane[planeCount];
                for (int i = 0; i < planeCount; i++) planes[i] = cp.GetCullingPlane(i);
                int lodPass = LODGroup.NextCullPass();
                foreach (var renderer in RenderRegistry.Renderers)
                {
                    if (!renderer || renderer.forceRenderingOff || !renderer.m_Enabled) continue;
                    var go = renderer.m_GameObject;
                    if (!go.ActiveInHierarchyNoThrow) continue;
                    if ((go.EffectiveSceneCullingMask & cameraSceneMask) == 0UL) continue;
                    if (renderer.m_GpuDriven)
                    {
                        if (renderer.MarkRendered())
                        {
                            if (!camera || !camera.isActiveAndEnabled) return;
                            lodParams = LODGroup.CameraLodParams.For(camera);
                            lodPass = LODGroup.NextCullPass();
                        }
                        continue;
                    }
                    if ((mask & (1u << go.m_Layer)) == 0) continue;
                    if (renderer.shadowCastingMode == ShadowCastingMode.ShadowsOnly) continue;
                    if (renderer.m_LODGroup is { } lodGroup && lodGroup && !lodGroup.Draws(renderer, in lodParams, lodPass)) continue;
                    renderer.PrepareCullingBounds();
                    var b = renderer.bounds;
                    var c = b.center;
                    var e = b.extents;
                    bool inView = true;
                    for (int i = 0; i < planeCount; i++)
                    {
                        var n = planes[i].normal;
                        float rProj = e.x * MathF.Abs(n.x) + e.y * MathF.Abs(n.y) + e.z * MathF.Abs(n.z);
                        if (Vector3.Dot(n, c) + planes[i].distance + rProj < 0f)
                        {
                            inView = false;
                            break;
                        }
                    }
                    if (inView && renderer.MarkRendered())
                    {
                        if (!camera || !camera.isActiveAndEnabled) return;
                        lodParams = LODGroup.CameraLodParams.For(camera);
                        lodPass = LODGroup.NextCullPass();
                    }
                }
            }

            if (!camera || !camera.isActiveAndEnabled) return;
            CullSrpShadowVisibility(camera, in cp, in lodParams, cameraSceneMask);
        }

        static void CullSrpShadowVisibility(
            Camera camera,
            in ScriptableCullingParameters cp,
            in LODGroup.CameraLodParams lodParams,
            ulong cameraSceneMask)
        {
            GetSrpShadowConfig(GraphicsSettings.currentRenderPipeline,
                out float assetShadowDist, out bool mainShadows, out bool additionalShadows, out bool singleMainDirectional);
            if (!mainShadows && !additionalShadows) return;

            Span<Vector3> shadowCorners = stackalloc Vector3[8];
            Span<Plane> shadowFaces = stackalloc Plane[6];
            if (!ShadowCasterCulling.TryBuildShadowFrustum(camera, in cp, assetShadowDist, shadowCorners, shadowFaces, out var frustumCenter))
                return;

            s_SkipRenderLights.Clear();
            Light bestDir = null;
            float bestDirScore = -1f;
            Span<Vector3> spotPts = stackalloc Vector3[5];
            foreach (var l in Light.s_Enabled)
            {
                if (!l || !l.isActiveAndEnabled || l.IsFullyBaked || l.shadows == LightShadows.None
                    || l.intensity < LightImportance.MinimumVisibleIntensity)
                    continue;
                if (l.m_GameObject != null && (l.m_GameObject.EffectiveStageSceneCullingMask & cameraSceneMask) == 0UL)
                    continue;
                if ((l.cullingMask & (int)cp.cullingMask) == 0) continue;

                var type = l.type;
                if (type == LightType.Directional)
                {
                    if (!mainShadows) continue;
                    if (singleMainDirectional)
                    {
                        float score = l.intensity * l.color.grayscale;
                        if (bestDir == null || score > bestDirScore)
                        {
                            bestDir = l;
                            bestDirScore = score;
                        }
                    }
                    else
                    {
                        s_SkipRenderLights.Add(l);
                    }
                }
                else if (type == LightType.Point)
                {
                    if (!additionalShadows) continue;
                    if (!l.useViewFrustumForShadowCasterCull || !ShadowCasterCulling.SphereOutside(shadowFaces, l.transform.position, l.range))
                        s_SkipRenderLights.Add(l);
                }
                else if (type == LightType.Spot)
                {
                    if (!additionalShadows) continue;
                    ShadowCasterCulling.FillSpotPoints(l, spotPts);
                    if (!l.useViewFrustumForShadowCasterCull || !ShadowCasterCulling.PointsOutside(shadowFaces, spotPts))
                        s_SkipRenderLights.Add(l);
                }
            }
            if (bestDir != null) s_SkipRenderLights.Add(bestDir);
            if (s_SkipRenderLights.Count == 0) return;

            bool nativeSynced = RenderRegistry.Renderers.EnsureNativeSynced();
            int frameCount = Time.frameCount;
            bool renderingMeasured = Compat.RenderingMeasured;
            bool hasAnyLightmap = LightmapSettings.HasAnyLightmap;
            var camLayerDists = renderingMeasured ? camera.layerCullDistances : null;
            bool spherical = renderingMeasured && camera.layerCullSpherical;
            Vector3 camPos = cp.origin;
            Vector3 camFwd = cp.cullingPlaneCount >= 6 && (-cp.GetCullingPlane(5).normal).sqrMagnitude > 1e-6f
                ? -cp.GetCullingPlane(5).normal
                : camera.transform.forward;

            Span<Plane> volumeBuf = stackalloc Plane[5];
            Span<Plane> hullBuf = stackalloc Plane[18];
            try
            {
                for (int li = 0; li < s_SkipRenderLights.Count; li++)
                {
                    var light = s_SkipRenderLights[li];
                    if (!light || !light.isActiveAndEnabled) continue;
                    var ltype = light.type;
                    bool isPoint = ltype == LightType.Point;
                    bool isSpot = ltype == LightType.Spot;
                    Vector3 lightPos = light.transform.position;
                    float rangeSq = light.range * light.range;

                    int volumeCount = 0;
                    if (renderingMeasured && isSpot)
                    {
                        ShadowCasterCulling.FillSpotPoints(light, spotPts);
                        volumeCount = ShadowCasterCulling.FillPyramidPlanes(spotPts, volumeBuf);
                    }
                    int hullCount = 0;
                    if (renderingMeasured && light.useViewFrustumForShadowCasterCull)
                    {
                        hullCount = ltype == LightType.Directional
                            ? ShadowCasterCulling.SweepTowardLight(shadowFaces, shadowCorners, ShadowCasterCulling.Edges, frustumCenter, light.transform.forward, positional: false, hullBuf)
                            : ShadowCasterCulling.SweepTowardLight(shadowFaces, shadowCorners, ShadowCasterCulling.Edges, frustumCenter, lightPos, positional: true, hullBuf);
                    }
                    bool excludeLightmapped = renderingMeasured && BakedLighting.ExcludesLightmappedShadowCasters(light) && hasAnyLightmap;
                    uint combinedMask = cp.cullingMask & (uint)light.cullingMask;
                    if (combinedMask == 0) continue;

                    if (nativeSynced)
                    {
                        RenderWorldNative.SyncDynamicRenderers(combinedMask, useCullingBounds: true, prepare: true);
                        var np = new NativeShadowSplitCullParams
                        {
                            CameraCullingMask = cp.cullingMask,
                            FilterLayerMask = (uint)light.cullingMask,
                            FilterRenderingLayerMask = uint.MaxValue,
                            AllSortingLayers = 1,
                            Lod = NativeLodParams.From(true, in lodParams),
                            RenderingMeasured = renderingMeasured ? 1 : 0,
                            PlaneCount = (uint)volumeCount,
                            HullPlaneCount = (uint)hullCount,
                            IsPoint = isPoint ? 1 : 0,
                            IsSpot = isSpot ? 1 : 0,
                            LightPos = lightPos,
                            RangeSq = rangeSq,
                            ExcludeLightmapped = excludeLightmapped ? 1 : 0,
                            LayerCullSpherical = spherical ? 1 : 0,
                            CamPos = camPos,
                            CamForward = camFwd,
                            FrameCount = frameCount,
                            MarkVisible = 1,
                            TransformMeasured = Compat.TransformLocalPoseMatrixMeasured ? 1 : 0,
                            BoundsMeasured = Compat.BoundsTransformMeasured ? 1 : 0,
                            ForceBruteForce = 0,
                            SceneCullingMask = cameraSceneMask,
                        };
                        for (int pi = 0; pi < volumeCount; pi++) np.Planes[pi] = NativePlane.From(in volumeBuf[pi]);
                        for (int hi = 0; hi < hullCount; hi++) np.HullPlanes[hi] = NativePlane.From(in hullBuf[hi]);
                        if (renderingMeasured)
                        {
                            bool hasLightDists = ltype == LightType.Directional && light.m_LayerShadowCullDistances != null;
                            if (camLayerDists != null || hasLightDists)
                            {
                                var camSpan = camLayerDists != null ? camLayerDists.AsSpan() : ReadOnlySpan<float>.Empty;
                                bool anyDist = false;
                                for (int layer = 0; layer < 32; layer++)
                                {
                                    float d = ShadowCasterCulling.EffectiveLayerDistance(camSpan, light, layer);
                                    np.EffectiveLayerDistances[layer] = d;
                                    if (d != 0f) anyDist = true;
                                }
                                np.HasLayerDistances = anyDist ? 1 : 0;
                            }
                        }

                        var counts = RenderWorldNative.CullShadowSplit(in np, out var visBuf, out var newVisBuf);
                        int visCount = (int)counts.VisibleCount;
                        for (int i = 0; i < visCount; i++)
                        {
                            var r = RenderRegistry.Renderers.SlotAt((int)visBuf[i]);
                            if (r) r.m_RenderedFrame = frameCount;
                        }
                        int newCount = (int)counts.NewlyVisibleCount;
                        if (newCount > 0)
                        {
                            var snapNew = RenderWorldNative.RentRendererList();
                            try
                            {
                                for (int i = 0; i < newCount; i++)
                                {
                                    var r = RenderRegistry.Renderers.SlotAt((int)newVisBuf[i]);
                                    if (r) snapNew.Add(r);
                                }
                                DeliverNewlyVisibleFromNative(snapNew, frameCount);
                            }
                            finally
                            {
                                RenderWorldNative.ReturnRendererList(snapNew);
                            }
                        }
                    }
                    else
                    {
                        var volume = volumeBuf.Slice(0, volumeCount);
                        var hull = hullBuf.Slice(0, hullCount);
                        int lodPass = LODGroup.NextCullPass();
                        var camSpan = camLayerDists != null ? camLayerDists.AsSpan() : ReadOnlySpan<float>.Empty;
                        foreach (var renderer in RenderRegistry.Renderers)
                        {
                            if (!renderer || renderer.forceRenderingOff || !renderer.m_Enabled) continue;
                            if (renderer.shadowCastingMode == ShadowCastingMode.Off) continue;
                            if (excludeLightmapped && BakedLighting.IsLightmapIndex(renderer.lightmapIndex)) continue;
                            var go = renderer.m_GameObject;
                            if (!go.ActiveInHierarchyNoThrow) continue;
                            if ((go.EffectiveSceneCullingMask & cameraSceneMask) == 0UL) continue;
                            int layer = go.m_Layer;
                            if ((combinedMask & (1u << layer)) == 0) continue;
                            if (renderer.m_LODGroup is { } lodGroup && lodGroup && !lodGroup.Draws(renderer, in lodParams, lodPass)) continue;
                            if (renderingMeasured)
                            {
                                renderer.PrepareCullingBounds();
                                var b = renderer.bounds;
                                if (!ShadowCasterCulling.WithinLayerDistance(camSpan, spherical, light, layer, in b, camPos, camFwd)) continue;
                                if (isPoint && b.SqrDistanceUnchecked(lightPos) > rangeSq) continue;
                                if (volumeCount > 0 && ShadowCasterCulling.BoxOutside(volume, b)) continue;
                                if (hullCount > 0 && ShadowCasterCulling.BoxOutside(hull, b)) continue;
                            }
                            renderer.MarkRendered();
                        }
                    }
                }
            }
            finally
            {
                s_SkipRenderLights.Clear();
            }
        }

        internal static long NextSequence() => s_Sequence++;

        internal static bool HasActiveListFilter => s_CollectingList.HasValue && s_ActiveListScratch != null;

        internal static bool TryMatchActiveListMaterial(Material material, out CameraContext.MaterialListMatch match)
        {
            var scratch = s_ActiveListScratch;
            if (!s_CollectingList.HasValue || scratch == null)
            {
                match = default;
                return false;
            }
            match = MatchMaterialForActiveList(material, s_CollectingList.Value, scratch);
            return true;
        }

        internal static CameraContext.MaterialListMatch MatchMaterialForActiveList(Material material, RenderQueueRange range, CameraContext.RendererListScratch scratch)
        {
            if (ReferenceEquals(material, scratch.LastMatchMaterial))
                return scratch.LastMatchResult;
            if (!scratch.MaterialMatch.TryGetValue(material, out var match))
            {
                int queue = material.QueueForDraw();
                bool outside = queue < range.lowerBound || queue > range.upperBound;
                int firstPass = -1;
                int passCount = 1;
                if (!outside)
                {
                    var shader = material.shader;
                    if (shader != null && shader.IsLodHidden)
                    {
                        outside = true;
                    }
                    else
                    {
                        var info = ShaderPassInfo.Of(shader);
                        if (info != null)
                        {
                            var passMatch = MatchListPasses(info, scratch);
                            outside = !passMatch.HasAny;
                            firstPass = passMatch.FirstPass;
                            passCount = passMatch.Count;
                        }
                    }
                }
                match = new CameraContext.MaterialListMatch
                {
                    Outside = outside,
                    Queue = queue,
                    FirstPass = firstPass,
                    PassCount = passCount,
                    HasDisabledPasses = HasDisabledTagPass(material, scratch.PassTags),
                };
                scratch.MaterialMatch[material] = match;
            }
            scratch.LastMatchMaterial = material;
            scratch.LastMatchResult = match;
            return match;
        }

        /// <summary>Reserves one zero-initialized slot at the end of <paramref name="into"/> so
        /// callers can populate <see cref="DrawItem"/> fields in place without a 350-byte stack copy.</summary>
        internal static ref DrawItem ReserveDrawItem(List<DrawItem> into)
        {
            int idx = into.Count;
            CollectionsMarshal.SetCount(into, idx + 1);
            return ref CollectionsMarshal.AsSpan(into)[idx];
        }

        /// <summary>Adds one draw per submesh/material pair of a mesh renderer.</summary>
        internal static void AddMeshDraws(Renderer renderer, Mesh mesh, Matrix4x4 model, Color color, CameraContext camera, List<DrawItem> into, Texture mainTexture = null,
            Dictionary<int, object> properties = null, int firstMaterial = 0, int materialCount = -1, DrawTint tint = DrawTint.None, bool fallbackSingleMaterial = false,
            DrawSetup? setup = null, int submeshOffset = 0, int submeshLimit = -1, bool staticBatched = false, int[] staticBatchSubmeshes = null,
            DrawPropertyBuffer typedProperties = null)
        {
            var materials = renderer.m_Materials;
            int end = materialCount < 0 ? materials.Length : Math.Min(materials.Length, firstMaterial + materialCount);
            if (end <= firstMaterial)
            {
                if (!fallbackSingleMaterial || firstMaterial != 0) return;
                end = 1;
            }
            int submeshes = Math.Max(1, mesh.subMeshCount);
            var activeScratch = s_ActiveListScratch;
            bool filterList = s_CollectingList.HasValue && activeScratch != null;
            var filterRange = filterList ? s_CollectingList.Value : default;
            bool checkWind = SpeedTreeWindSystem.HasWindTrees;
            bool windPrepared = !checkWind;
            bool plainMeshRenderer = renderer is MeshRenderer && renderer.HasNoPropertyBlocks;
            bool prepared = false;
            ulong meshHandle = 0;
            ulong texture = 0;
            float distance = 0f;
            SortLevel[] groups = null;
            int sortingLayer = 0;
            int sortingOrder = 0;
            for (int i = firstMaterial; i < end; i++)
            {
                var rawMaterial = i < materials.Length ? materials[i] : null;
                bool rawLive = rawMaterial is not null && !rawMaterial.m_Destroyed;
                CameraContext.MaterialListMatch rawMatch = default;
                if (filterList && rawLive)
                {
                    rawMatch = MatchMaterialForActiveList(rawMaterial, filterRange, activeScratch);
                    if (rawMatch.Outside) continue;
                }
                // PrepareSimpleWind updates the renderer's root property block before DrawnMaterial
                // builds or refreshes the per-block material copy for the first kept submesh.
                if (!windPrepared)
                {
                    windPrepared = true;
                    SpeedTreeWindSystem.PrepareSimpleWind(renderer);
                    if (plainMeshRenderer && renderer.m_PropertyBlock != null) plainMeshRenderer = false;
                }
                // A slot without a material, or whose material was destroyed, draws with the error
                // material, a slot beyond the sub-meshes too (measured for mesh, skinned mesh, sprite
                // and line renderers and a TextMesh's text: tests/projects/missingmaterial).
                Material material;
                int queue;
                bool preFiltered = false;
                if (plainMeshRenderer && rawLive)
                {
                    material = rawMaterial;
                    if (filterList)
                    {
                        queue = rawMatch.Queue;
                        preFiltered = !rawMatch.HasDisabledPasses;
                    }
                    else
                    {
                        material.ValidateDeferredEditorForDraw();
                        queue = material.renderQueue;
                    }
                }
                else
                {
                    material = renderer.DrawnMaterial(i, rawMaterial);
                    if (material == null) material = Material.Error;
                    if (filterList)
                    {
                        if (!rawLive)
                        {
                            var fallbackMatch = MatchMaterialForActiveList(material, filterRange, activeScratch);
                            if (fallbackMatch.Outside) continue;
                            queue = fallbackMatch.Queue;
                            preFiltered = !fallbackMatch.HasDisabledPasses;
                        }
                        else
                        {
                            queue = ReferenceEquals(material, rawMaterial) ? rawMatch.Queue : material.renderQueue;
                            preFiltered = ReferenceEquals(material, rawMaterial) && !rawMatch.HasDisabledPasses;
                        }
                    }
                    else
                    {
                        queue = material.renderQueue;
                    }
                }
                if (!prepared)
                {
                    prepared = true;
                    meshHandle = mesh.SyncFast();
                    texture = mainTexture != null ? TextureHandles.Of(mainTexture) : 0;
                    if (!s_CollectingShadows)
                    {
                        // A sprite sorts at its bounds' centre or, by its sort point, at its pivot (measured).
                        var center = renderer is SpriteRenderer sprite && sprite.m_SpriteSortPoint == SpriteSortPoint.Pivot
                            ? sprite.transform.position : renderer.BoundsFast.center;
                        distance = Distance(camera, center);
                    }
                    groups = GroupsOf(renderer, camera);
                    sortingLayer = renderer.m_SortingLayerID == 0 ? 0 : SortingLayer.GetLayerValueFromID(renderer.m_SortingLayerID);
                    sortingOrder = renderer.m_SortingOrder;
                }
                int localSubCount = submeshLimit > 0 ? submeshLimit : submeshes;
                int localSub = Math.Min(i - firstMaterial, localSubCount - 1);
                int submesh = staticBatchSubmeshes != null && localSub < staticBatchSubmeshes.Length
                    ? Math.Min(staticBatchSubmeshes[localSub], submeshes - 1)
                    : Math.Min(submeshOffset + localSub, submeshes - 1);
                Unbound.Runtime.Profiling.RenderStats.MeasureMesh(mesh, submesh, setup, out long tris, out long verts);
                uint sbIndexStart = 0;
                uint sbIndexCount = 0;
                if (staticBatched)
                {
                    var (idxStart, idxCount, baseV) = mesh.UploadedIndexRange(submesh);
                    if (baseV == 0 && idxCount > 0)
                    {
                        sbIndexStart = idxStart;
                        sbIndexCount = idxCount;
                    }
                }
                ref var dst = ref ReserveDrawItem(into);
                dst.Mesh = meshHandle;
                dst.Submesh = submesh;
                dst.StaticBatchIndexStart = sbIndexStart;
                dst.StaticBatchIndexCount = sbIndexCount;
                dst.Triangles = tris;
                dst.Vertices = verts;
                dst.Material = material;
                dst.Model = model;
                dst.Color = color;
                dst.Tint = tint;
                dst.MainTexture = texture;
                dst.Queue = queue;
                dst.SortingLayer = sortingLayer;
                dst.SortingOrder = sortingOrder;
                dst.Distance = distance;
                dst.Sequence = s_Sequence++;
                dst.Groups = groups;
                dst.Renderer = renderer;
                dst.Properties = properties;
                dst.TypedProperties = typedProperties;
                dst.Setup = setup;
                dst.PreFiltered = preFiltered;
            }
        }

        /// <summary>A renderer's draw without a mesh of its own: the stand-in vertices a vertex
        /// program tells apart by their id, counted and indexed by <paramref name="setup"/>,
        /// with one material and the draw's own values (an effect's output), as triangles, or
        /// points or lines.</summary>
        internal static void AddProceduralDraw(Renderer renderer, Material material, Matrix4x4 model, DrawSetup setup, Dictionary<int, object> properties,
            CameraContext camera, List<DrawItem> into, MeshTopology topology = MeshTopology.Triangles) =>
            AddRendererDraw(renderer, IndexedDraws.StandIn(topology), 0, material, model, setup, properties, camera, into);

        /// <summary>A renderer's draw of <paramref name="instances"/> instances of a submesh
        /// of a mesh that is not the renderer's own, with one material and the draw's own values:
        /// the vertex program tells the instances apart by their number (an effect's output of
        /// meshes).</summary>
        internal static void AddInstancedDraw(Renderer renderer, Mesh mesh, int subMesh, Material material, Matrix4x4 model, uint instances,
            Dictionary<int, object> properties, CameraContext camera, List<DrawItem> into) =>
            AddRendererDraw(renderer, mesh, subMesh, material, model, new DrawSetup { Instances = instances }, properties, camera, into);

        /// <summary>A renderer's draw of instances of a submesh of a mesh that is not the
        /// renderer's own, its counts read on the GPU from arguments at <paramref name="offset"/>
        /// bytes of buffer <paramref name="args"/> (DrawMeshInstancedIndirect's layout), with one
        /// material and the draw's own values (an effect's output of meshes through an indirect
        /// buffer).</summary>
        internal static void AddIndirectInstancedDraw(Renderer renderer, Mesh mesh, int subMesh, Material material, Matrix4x4 model, ulong args, int offset,
            Dictionary<int, object> properties, CameraContext camera, List<DrawItem> into) =>
            AddRendererDraw(renderer, mesh, subMesh, material, model, new DrawSetup { Instances = 1, Args = args, Offset = (uint)offset, Indexed = true }, properties, camera, into);

        static void AddRendererDraw(Renderer renderer, Mesh mesh, int subMesh, Material material, Matrix4x4 model, DrawSetup setup,
            Dictionary<int, object> properties, CameraContext camera, List<DrawItem> into)
        {
            Unbound.Runtime.Profiling.RenderStats.MeasureMesh(mesh, subMesh, setup, out long tris, out long verts);
            into.Add(new DrawItem
            {
                Mesh = mesh.Sync(),
                Submesh = subMesh,
                Triangles = tris,
                Vertices = verts,
                Material = material,
                Model = model,
                Color = Color.white,
                Queue = material.QueueForDraw(),
                SortingLayer = SortingLayer.GetLayerValueFromID(renderer.m_SortingLayerID),
                SortingOrder = renderer.m_SortingOrder,
                Distance = Distance(camera, renderer.bounds.center),
                Sequence = s_Sequence++,
                Groups = GroupsOf(renderer, camera),
                Renderer = renderer,
                Properties = properties,
                Setup = setup,
            });
        }

        /// <summary>Whether world bounds are at least partly inside the frustum of a view-projection
        /// matrix (OpenGL clip space). When <paramref name="allowEmpty"/> is true (the default for
        /// renderers that may not know their bounds), zero-extent bounds count as inside.</summary>
        internal static bool InFrustum(Matrix4x4 viewProjection, Bounds bounds, bool allowEmpty = true)
        {
            var e = bounds.extents;
            if (allowEmpty && e.x <= 0f && e.y <= 0f && e.z <= 0f) return true;
            var c = bounds.center;
            var m = viewProjection;
            for (int i = 0; i < 6; i++)
            {
                // Gribb-Hartmann planes: row 3 plus or minus rows 0, 1, 2.
                int row = i / 2;
                float sign = (i & 1) == 0 ? 1f : -1f;
                float a = m.m30 + sign * m[row, 0];
                float b = m.m31 + sign * m[row, 1];
                float d = m.m32 + sign * m[row, 2];
                float w = m.m33 + sign * m[row, 3];
                float distance = a * c.x + b * c.y + d * c.z + w;
                float radius = Mathf.Abs(a) * e.x + Mathf.Abs(b) * e.y + Mathf.Abs(d) * e.z;
                if (distance + radius < 0f) return false;
            }
            return true;
        }

        /// <summary>A camera's culling, as Unity's: a renderer is seen when its bounds touch the
        /// culling frustum (<c>Camera.cullingMatrix</c>) and lie within its layer's cull distance
        /// (<c>layerCullDistances</c>, along the view or, with <c>layerCullSpherical</c>, from the
        /// camera). Shadow casters are culled against the camera's frustum swept away from the light.</summary>
        internal readonly ref struct Culler
        {
            readonly Matrix4x4 m_Matrix;
            readonly Vector3 m_Position, m_Forward;
            readonly ReadOnlySpan<float> m_Distances;
            readonly bool m_Spherical;

            Culler(Matrix4x4 matrix, Vector3 position, Vector3 forward, ReadOnlySpan<float> distances, bool spherical)
            {
                m_Matrix = matrix;
                m_Position = position;
                m_Forward = forward;
                m_Distances = distances;
                m_Spherical = spherical;
            }

            /// <summary>The camera's culling: its view-projection (a culling matrix set from script
            /// does not cull the built-in pipeline's renders, measured: tests/projects/builtinfx
            /// culling_matrix).</summary>
            internal static Culler ForCamera(Camera camera, Vector3 position, Vector3 forward) =>
                new Culler(camera.projectionMatrix * camera.worldToCameraMatrix, position, forward, camera.layerCullDistances, camera.layerCullSpherical);

            internal static Culler ForContext(CameraContext context) =>
                new Culler(context.Projection * context.View, context.Position, context.Forward, context.LayerCullDistanceSpan, context.LayerCullSpherical);

            /// <summary>Renderers whose bounds are those Unity culls with (mesh, sprite and line
            /// renderers, tests/projects/animatorapi bounds.line.*, and an effect's renderer: its
            /// bounds are the ones its graph gives its systems, whatever its particles do) or cover
            /// everything they draw (particle renderers that can bound their draw); others are
            /// drawn whether culled or not (a trail's draw also expires its points and destroys it,
            /// so it is drawn even when culled). Animation culling reads the same visibility.</summary>
            internal static bool TrustsBounds(Renderer renderer) =>
                renderer.GetType() == typeof(MeshRenderer) || renderer is SpriteRenderer || renderer is UnityEngine.VFX.VFXRenderer ||
                renderer is LineRenderer ||
                renderer is SkinnedMeshRenderer skin && skin.HasMeasuredCullingBounds ||
                renderer is ParticleSystemRenderer particles && (particles.NothingToDraw || particles.CullingBoundsCoverDraw);

            /// <summary>Non-mutating variant of <see cref="TrustsBounds"/> used when registering
            /// renderers before any camera has reached them.</summary>
            internal static bool TrustsBoundsFast(Renderer renderer) =>
                renderer.GetType() == typeof(MeshRenderer) || renderer is SpriteRenderer || renderer is UnityEngine.VFX.VFXRenderer ||
                renderer is LineRenderer ||
                renderer is SkinnedMeshRenderer skin && skin.CachedHasMeasuredCullingBounds ||
                renderer is ParticleSystemRenderer particles && (particles.NothingToDraw || particles.CachedCullingBoundsCoverDraw);

            internal bool Sees(Renderer renderer)
            {
                if (renderer.NothingToDraw) return false;
                renderer.PrepareCullingBounds();
                var bounds = renderer.CullingBounds;
                return InFrustum(m_Matrix, bounds) && WithinLayerDistance(renderer, bounds);
            }

            bool WithinLayerDistance(Renderer renderer, Bounds bounds)
            {
                int layer = renderer.m_GameObject.m_Layer;
                float limit = layer < m_Distances.Length ? m_Distances[layer] : 0f;
                if (Compat.RenderingMeasured)
                {
                    if (limit == 0f) return true;
                    if (m_Spherical)
                    {
                        // Measured on Unity 6000.0.71f1 (tests/projects/lightlayershadowcull builtin.vis.*):
                        // spherical camera culling tests bounds.center against limit^2 when limit > 0
                        // and leaves casters/renderers unculled when limit <= 0 or NaN.
                        if (!(limit > 0f)) return true;
                        var diff = bounds.center - m_Position;
                        return !(diff.sqrMagnitude > limit * limit);
                    }
                    var e2 = bounds.extents;
                    var f2 = m_Forward;
                    float r2 = Mathf.Abs(f2.x) * e2.x + Mathf.Abs(f2.y) * e2.y + Mathf.Abs(f2.z) * e2.z;
                    return !(Vector3.Dot(bounds.center - m_Position, f2) - r2 > limit);
                }
                if (!(limit > 0f)) return true;
                var e = bounds.extents;
                if (m_Spherical) return (bounds.center - m_Position).magnitude - e.magnitude <= limit;
                var f = m_Forward;
                float radius = Mathf.Abs(f.x) * e.x + Mathf.Abs(f.y) * e.y + Mathf.Abs(f.z) * e.z;
                return Vector3.Dot(bounds.center - m_Position, f) - radius <= limit;
            }

            /// <summary>Whether a shadow caster can shade what the camera sees under a light: for a
            /// directional light, its bounds against the frustum planes the light does not cross
            /// inwards (the frustum swept towards the light); for a point or spot light, against
            /// the light's range. Per-layer shadow cull distances apply too.</summary>
            internal bool SeesCaster(Renderer renderer, Light light)
            {
                if (renderer.NothingToDraw) return false;
                renderer.PrepareCullingBounds();
                var bounds = renderer.CullingBounds;
                if (Compat.RenderingMeasured)
                {
                    if (!ShadowCasterCulling.WithinLayerDistance(m_Distances, m_Spherical, light, renderer.m_GameObject.m_Layer, bounds, m_Position, m_Forward))
                        return false;
                }
                else if (!WithinLayerDistance(renderer, bounds))
                {
                    return false;
                }
                var e = bounds.extents;
                if (e.x <= 0f && e.y <= 0f && e.z <= 0f) return true;
                if (light.type != LightType.Directional)
                {
                    float range = light.range;
                    return bounds.SqrDistanceUnchecked(light.transform.position) <= range * range;
                }
                var d = light.transform.forward;
                var c = bounds.center;
                var m = m_Matrix;
                for (int i = 0; i < 6; i++)
                {
                    int row = i / 2;
                    float sign = (i & 1) == 0 ? 1f : -1f;
                    var n = new Vector3(m.m30 + sign * m[row, 0], m.m31 + sign * m[row, 1], m.m32 + sign * m[row, 2]);
                    float w = m.m33 + sign * m[row, 3];
                    // The light carries a caster's shadow inwards across this plane: it cannot cull.
                    if (Vector3.Dot(n, d) > 0f) continue;
                    float radius = Mathf.Abs(n.x) * e.x + Mathf.Abs(n.y) * e.y + Mathf.Abs(n.z) * e.z;
                    if (Vector3.Dot(n, c) + w + radius < 0f) return false;
                }
                return true;
            }
        }

        /// <summary>A point's sort distance: squared from the camera, along its view, or along the
        /// custom axis (larger: drawn earlier among transparents).</summary>
        internal static float Distance(CameraContext camera, Vector3 point) => camera.Metric switch
        {
            DistanceMetric.Orthographic => Vector3.Dot(point - camera.Position, camera.Forward),
            DistanceMetric.CustomAxis => Vector3.Dot(point - camera.Position, camera.Axis),
            _ => (point - camera.Position).sqrMagnitude,
        };

        /// <summary>Culling-group callbacks can change renderer visibility. Read the camera and
        /// renderers afterwards, notify newly visible renderers, then send OnWillRenderObject
        /// before gathering draws (measured: tests/projects/cullinggroup).</summary>
        internal static CameraContext CullCamera(Camera camera, CameraContext reuse = null)
        {
            Destruction.ImmediateForbiddenDepth++;
            try { return CullCameraCore(camera, reuse); }
            finally { Destruction.ImmediateForbiddenDepth--; }
        }

        static NativeBuiltinCullParams BuildBuiltinCullParams(CameraContext context, int mask, int frameCount, bool markVisible, bool includeUntrusted)
        {
            var np = new NativeBuiltinCullParams
            {
                VpMatrix = context.Projection * context.View,
                CullingMask = (uint)mask,
                CamPos = context.Position,
                CamForward = context.Forward,
                LayerCullSpherical = context.LayerCullSpherical ? 1 : 0,
                RenderingMeasured = Compat.RenderingMeasured ? 1 : 0,
                Lod = NativeLodParams.From(context.Camera != null, in context.LodParams),
                FrameCount = frameCount,
                MarkVisible = markVisible ? 1 : 0,
                IncludeUntrusted = includeUntrusted ? 1 : 0,
                TransformMeasured = Compat.TransformLocalPoseMatrixMeasured ? 1 : 0,
                BoundsMeasured = Compat.BoundsTransformMeasured ? 1 : 0,
                ForceBruteForce = 0,
                SceneCullingMask = context.Camera != null ? context.Camera.EffectiveSceneCullingMask : SceneConstants.GameViewObjects,
            };
            var dists = context.LayerCullDistanceSpan;
            bool anyDist = false;
            int n = Math.Min(32, dists.Length);
            for (int i = 0; i < n; i++)
            {
                float d = dists[i];
                np.LayerDistances[i] = d;
                if (d != 0f) anyDist = true;
            }
            np.HasLayerDistances = anyDist ? 1 : 0;
            return np;
        }

        static void CullBuiltinCameraVisibility(CameraContext context, Camera camera, int mask)
        {
            context.BuiltinVisibleCount = -1;
            context.BuiltinVisibleValid = false;
            if (RenderRegistry.Renderers.EnsureNativeSynced())
            {
                int frameCount = Time.frameCount;
                RenderWorldNative.SyncDynamicRenderers((uint)mask, useCullingBounds: true, prepare: true);
                var np = BuildBuiltinCullParams(context, mask, frameCount, markVisible: true, includeUntrusted: true);
                var counts = RenderWorldNative.CullCameraBuiltin(in np, out var visBuf, out var newVisBuf);
                int visCount = (int)counts.VisibleCount;
                for (int i = 0; i < visCount; i++)
                {
                    uint entry = visBuf[i];
                    if ((entry & RenderWorldNative.BuiltinInViewBit) == 0) continue;
                    var r = RenderRegistry.Renderers.SlotAt((int)(entry & RenderWorldNative.SlotMask));
                    if (r)
                    {
                        r.m_RenderedFrame = frameCount;
                        if (r is SpriteRenderer || r is SpriteMask) Sprite.RetainVisibleGeometry(r);
                    }
                }
                int newCount = (int)counts.NewlyVisibleCount;
                if (newCount > 0)
                {
                    var snap = RenderWorldNative.RentRendererList();
                    try
                    {
                        for (int i = 0; i < newCount; i++)
                        {
                            var r = RenderRegistry.Renderers.SlotAt((int)newVisBuf[i]);
                            if (r) snap.Add(r);
                        }
                        DeliverNewlyVisibleFromNative(snap, frameCount);
                    }
                    finally
                    {
                        RenderWorldNative.ReturnRendererList(snap);
                    }
                }
                else
                {
                    if (context.BuiltinVisibleSlots == null || context.BuiltinVisibleSlots.Length < visCount)
                        context.BuiltinVisibleSlots = new uint[Math.Max(visCount, 64)];
                    if (visCount > 0)
                        visBuf.AsSpan(0, visCount).CopyTo(context.BuiltinVisibleSlots);
                    context.BuiltinVisibleCount = visCount;
                    context.BuiltinVisibleLayoutEpoch = RenderRegistry.Renderers.SlotLayoutEpoch;
                    context.BuiltinVisibleValid = true;
                }
            }
            else
            {
                var culling = Culler.ForContext(context);
                ulong camSceneMask = camera != null ? camera.EffectiveSceneCullingMask : SceneConstants.GameViewObjects;
                foreach (var renderer in RenderRegistry.Renderers)
                {
                    if (!renderer || renderer.forceRenderingOff) continue;
                    if ((renderer.m_GameObject.EffectiveSceneCullingMask & camSceneMask) == 0UL) continue;
                    if ((mask & (1 << renderer.m_GameObject.m_Layer)) == 0) continue;
                    if (!LODGroup.Drawn(renderer, in context.LodParams)) continue;
                    if (renderer.shadowCastingMode == ShadowCastingMode.ShadowsOnly) continue;
                    if (culling.Sees(renderer)) renderer.MarkRendered();
                }
            }
        }

        static CameraContext CullCameraCore(Camera camera, CameraContext reuse)
        {
            if (Compat.TerrainAutoConnectMeasured && !camera.m_EnvironmentCapture) Terrain.ConnectTiles();
            CullingGroup.EvaluateForCamera(camera);
            CameraContext context;
            if (reuse != null) { FillContext(reuse, camera); context = reuse; }
            else context = ContextOf(camera);
            SpriteMasking.Begin(camera, context);
            int mask = context.CullingMask;
            CullBuiltinCameraVisibility(context, camera, mask);
            bool anyWillRenderScripts = Renderer.s_WillRenderScriptCount > 0;
            Renderer.SendWillRenderObject(context.Projection * context.View, mask);
            if (anyWillRenderScripts)
            {
                // OnWillRenderObject scripts may have mutated transforms, bounds, or active state.
                context.BuiltinVisibleValid = false;
                context.BuiltinVisibleCount = -1;
            }
            return context;
        }

        /// <summary>Populates <see cref="CameraContext.BuiltinVisibleSlots"/> via a single native
        /// Built-in cull when not already captured cleanly during <see cref="CullCamera"/>.</summary>
        static bool EnsureBuiltinVisibleSlots(CameraContext context)
        {
            if (context.BuiltinVisibleValid
                && context.BuiltinVisibleCount >= 0
                && context.BuiltinVisibleLayoutEpoch == RenderRegistry.Renderers.SlotLayoutEpoch
                && RenderRegistry.Renderers.EnsureNativeSynced())
                return true;
            if (!RenderRegistry.Renderers.EnsureNativeSynced())
            {
                context.BuiltinVisibleCount = -1;
                context.BuiltinVisibleValid = false;
                return false;
            }
            int mask = context.CullingMask;
            RenderWorldNative.SyncDynamicRenderers((uint)mask, useCullingBounds: true, prepare: true);
            var np = BuildBuiltinCullParams(context, mask, Time.frameCount, markVisible: false, includeUntrusted: true);
            var counts = RenderWorldNative.CullCameraBuiltin(in np, out var visBuf, out _);
            int visCount = (int)counts.VisibleCount;
            if (context.BuiltinVisibleSlots == null || context.BuiltinVisibleSlots.Length < visCount)
                context.BuiltinVisibleSlots = new uint[Math.Max(visCount, 64)];
            if (visCount > 0)
                visBuf.AsSpan(0, visCount).CopyTo(context.BuiltinVisibleSlots);
            context.BuiltinVisibleCount = visCount;
            context.BuiltinVisibleLayoutEpoch = RenderRegistry.Renderers.SlotLayoutEpoch;
            context.BuiltinVisibleValid = true;
            for (int i = 0; i < visCount; i++)
            {
                uint entry = visBuf[i];
                if ((entry & RenderWorldNative.BuiltinInViewBit) == 0) continue;
                var r = RenderRegistry.Renderers.SlotAt((int)(entry & RenderWorldNative.SlotMask));
                if (r is SpriteRenderer || r is SpriteMask) Sprite.RetainVisibleGeometry(r);
            }
            return true;
        }

        static void FlushBuiltinSkinBatch()
        {
            try
            {
                if (s_BuiltinSkinBatch.Count >= 2)
                    SkinnedMeshRenderer.SkinBatch(CollectionsMarshal.AsSpan(s_BuiltinSkinBatch));
            }
            finally
            {
                s_BuiltinSkinBatch.Clear();
            }
        }

        internal static void CollectCameraItems(CameraContext context)
        {
            using var suspendFilter = SuspendListFilter();
            s_Items.Clear();
            int mask = context.CullingMask;
            s_Visible.Clear();
            bool skipParticles = EditModeView.IsRenderingEditorCamera(context.Camera) && !EditModeView.ShowParticles;
            if (EnsureBuiltinVisibleSlots(context))
            {
                int visCount = context.BuiltinVisibleCount;
                var visSlots = context.BuiltinVisibleSlots;
                bool skippedAnyParticle = false;
                if (!skipParticles && visCount > 0)
                    ParticleSystemRenderer.PrepareBatchNative(context, visSlots, visCount);
                if (SkinningNative.HasBatch && visCount >= 2)
                {
                    s_BuiltinSkinBatch.Clear();
                    for (int i = 0; i < visCount; i++)
                    {
                        var r = RenderRegistry.Renderers.SlotAt((int)(visSlots[i] & RenderWorldNative.SlotMask));
                        if (r is SkinnedMeshRenderer smr && !smr.m_Destroyed && smr.NeedsSkinForCurrentPass)
                            s_BuiltinSkinBatch.Add(smr);
                    }
                    FlushBuiltinSkinBatch();
                }
                for (int i = 0; i < visCount; i++)
                {
                    uint entry = visSlots[i];
                    var renderer = RenderRegistry.Renderers.SlotAt((int)(entry & RenderWorldNative.SlotMask));
                    if (!renderer) continue;
                    if (skipParticles && renderer is ParticleSystemRenderer)
                    {
                        skippedAnyParticle = true;
                        continue;
                    }
                    bool inView = (entry & RenderWorldNative.BuiltinInViewBit) != 0;
                    try
                    {
                        if (inView) Sprite.RetainVisibleGeometry(renderer);
                        renderer.CollectDraws(context, s_Items);
                        s_Visible.Add(renderer);
                    }
                    catch (Exception e)
                    {
                        Debug.LogException(e, renderer);
                    }
                }
                if (skippedAnyParticle)
                {
                    context.BuiltinVisibleCount = -1;
                    context.BuiltinVisibleValid = false;
                }
                return;
            }
            context.BuiltinVisibleCount = -1;
            context.BuiltinVisibleValid = false;
            var culling = Culler.ForContext(context);
            ulong camSceneMask = context.Camera != null ? context.Camera.EffectiveSceneCullingMask : SceneConstants.GameViewObjects;
            foreach (var renderer in RenderRegistry.Renderers)
            {
                if (!renderer || renderer.forceRenderingOff) continue;
                if (skipParticles && renderer is ParticleSystemRenderer) continue;
                var go = renderer.m_GameObject;
                if ((go.EffectiveSceneCullingMask & camSceneMask) == 0UL) continue;
                if ((mask & (1 << go.m_Layer)) == 0) continue;
                if (!LODGroup.Drawn(renderer, in context.LodParams)) continue;
                // Culled renderers are not visible (isVisible, OnBecameVisible during the
                // camera's culling: measured, tests/projects/messages); ShadowsOnly ones are
                // only shadow casters. Renderers whose bounds Unbound only approximates are
                // drawn anyway (the draw of an off-screen one shows nothing).
                bool inView = culling.Sees(renderer);
                if (renderer.shadowCastingMode == ShadowCastingMode.ShadowsOnly) continue;
                if (!inView && Culler.TrustsBounds(renderer)) continue;
                try
                {
                    if (inView) Sprite.RetainVisibleGeometry(renderer);
                    renderer.CollectDraws(context, s_Items);
                    s_Visible.Add(renderer);
                }
                catch (Exception e)
                {
                    Debug.LogException(e, renderer);
                }
            }
        }

        static void EnsureBuiltinItemsMaterialized()
        {
            if (!s_DeferredBuiltinItemsPending) return;
            s_DeferredBuiltinItemsPending = false;
            var ctx = s_DeferredBuiltinItemsContext;
            var cam = s_DeferredBuiltinItemsCamera;
            if (ctx == null || cam == null) return;
            CollectAndSortBuiltinItems(cam, ctx, cam.actualRenderingPath == RenderingPath.VertexLit);
        }

        static void CollectAndSortBuiltinItems(Camera camera, CameraContext context, bool vertexLit)
        {
            CollectCameraItems(context);
            CollectProjectorDraws(context, s_Visible, s_Items);
            foreach (var source in Sources)
            {
                try { source.CollectCameraDraws(context, s_Items); }
                catch (Exception e) { Debug.LogException(e); }
            }
            CollectQueued(context, s_Items);
            ReplaceShaders(camera, s_Items);
            if (vertexLit) VertexLitShaders(s_Items);
            SortForCamera(s_Items, camera.opaqueSortMode);
        }

        internal static List<DrawItem> CollectedItemsForTests
        {
            get
            {
                EnsureBuiltinItemsMaterialized();
                return s_Items;
            }
        }
    }
}
