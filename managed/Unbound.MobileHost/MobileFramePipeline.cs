using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using Unbound.Runtime;
using UnityEngine;
using UnityEngine.Rendering;

namespace Unbound.MobileHost
{
    /// <summary>Shared zero-allocation mobile multi-pass frame pipeline used by both
    /// `Unbound.AndroidHost` and `Unbound.IosHost`. Collects active cameras, renderers, canvases,
    /// lighting, and sorting keys in reusable scratch buffers, delegates draw partitioning/sorting
    /// and shadow/light packing to native `unbound-mobile-runtime` (Rust), and dispatches draws
    /// through <see cref="IMobileRenderBackend"/>.</summary>
    internal static unsafe class MobileFramePipeline
    {
        enum DrawEntryKind : byte
        {
            Sprite,
            MeshSubmesh,
            ParticleGeometry,
            LineStrip,
            Canvas,
        }

        struct DrawEntry
        {
            public DrawEntryKind Kind;
            public SpriteRenderer? Sprite;
            public Mesh? Mesh;
            public int Submesh;
            public bool IsDynamic;
            public bool CastShadows;
            public bool ReceiveShadows;
            public ParticleSystemRenderer.Geometry ParticleGeom;
            public LineStrip Strip;
            public Canvas? Canvas;
            public Material? Material;
            public Texture? OverrideTexture;
            public Matrix4x4 Model;
            public Color Color;
            public int Queue;
        }

        // Zero-alloc reusable frame scratch buffers.
        static Camera[] s_CameraArrayScratch = new Camera[16];
        static readonly List<Camera> s_OffscreenCameras = new(4);
        static readonly List<Camera> s_DisplayCameras = new(8);
        static readonly List<Renderer> s_ActiveRenderers = new(256);
        static readonly List<SkinnedMeshRenderer> s_SkinnedBatch = new(32);
        static readonly List<SortingGroup> s_GroupWalkScratch = new(8);
        static readonly List<Canvas> s_OverlayCanvases = new(16);

        static DrawEntry[] s_Entries = new DrawEntry[256];
        static MobileDrawSortKey[] s_SortKeys = new MobileDrawSortKey[256];
        static uint[] s_OpaqueIndices = new uint[256];
        static uint[] s_TransparentIndices = new uint[256];
        static MobileRawSceneLight[] s_LightScratch = new MobileRawSceneLight[32];

        static readonly Comparison<Camera> s_CompareCameras = CompareCameras;
        static readonly Comparison<Canvas> s_CompareOverlayCanvases = CompareOverlayCanvases;

        // Shared dynamic vertex/index scratch buffers for platforms that pack vertices into float/uint arrays.
        static float[] s_VertexScratch = new float[2048 * MobileDrawState.VertexFloats];
        static uint[] s_IndexScratch = new uint[4096];

        public static float[] VertexScratch => s_VertexScratch;
        public static uint[] IndexScratch => s_IndexScratch;

        public static void EnsureVertexScratch(int vertCount)
        {
            int needed = vertCount * MobileDrawState.VertexFloats;
            if (needed > s_VertexScratch.Length)
                s_VertexScratch = new float[Math.Max(needed, s_VertexScratch.Length * 2)];
        }

        public static void EnsureIndexScratch(int indexCount)
        {
            if (indexCount > s_IndexScratch.Length)
                s_IndexScratch = new uint[Math.Max(indexCount, s_IndexScratch.Length * 2)];
        }

        /// <summary>Executes a complete multi-pass mobile frame (offscreen RTs -> display cameras ->
        /// ScreenSpaceOverlay canvases) with zero managed heap allocations in steady state.</summary>
        public static void SubmitFrame(IMobileRenderBackend backend, int width, int height)
        {
            int w = Math.Max(1, width);
            int h = Math.Max(1, height);
            float aspect = (float)w / h;

            backend.BeginFrame(w, h);

            // 1. Gather and depth-sort offscreen RenderTexture cameras and display cameras.
            s_OffscreenCameras.Clear();
            s_DisplayCameras.Clear();
            int camCount = Camera.allCamerasCount;
            if (camCount > s_CameraArrayScratch.Length)
                s_CameraArrayScratch = new Camera[Math.Max(camCount, s_CameraArrayScratch.Length * 2)];
            int filled = Camera.GetAllCameras(s_CameraArrayScratch);
            for (int i = 0; i < filled; i++)
            {
                var c = s_CameraArrayScratch[i];
                if (c == null || !c.enabled || !c.gameObject.activeInHierarchy) continue;
                var rt = c.targetTexture;
                if (rt != null)
                {
                    if (!rt.m_Destroyed)
                        s_OffscreenCameras.Add(c);
                }
                else
                {
                    s_DisplayCameras.Add(c);
                }
                s_CameraArrayScratch[i] = null!;
            }
            if (s_OffscreenCameras.Count > 1) s_OffscreenCameras.Sort(s_CompareCameras);
            if (s_DisplayCameras.Count > 1) s_DisplayCameras.Sort(s_CompareCameras);

            // 2. Gather active renderers once per frame (zero allocations).
            s_ActiveRenderers.Clear();
            var renderers = RenderRegistry.Renderers;
            int slotCap = renderers.SlotCapacity;
            for (int i = 0; i < slotCap; i++)
            {
                var r = renderers.SlotAt(i);
                if (r == null || !r.enabled || r.m_Destroyed) continue;
                var go = r.m_GameObject;
                if (go == null || !go.activeInHierarchy) continue;
                if (r is MeshRenderer or SkinnedMeshRenderer or SpriteRenderer or ParticleSystemRenderer or LineRenderer or TrailRenderer)
                    s_ActiveRenderers.Add(r);
            }

            float* vpBuf = stackalloc float[16];
            int worldDraws = 0;
            int lastOpaqueCount = 0;
            int lastTransparentCount = 0;

            // 3. Offscreen RenderTexture camera passes (flipped Y projection so sampled UV V=0 is bottom).
            for (int ci = 0; ci < s_OffscreenCameras.Count; ci++)
            {
                var cam = s_OffscreenCameras[ci];
                var rt = cam.targetTexture;
                if (rt == null || rt.m_Destroyed) continue;
                ulong rtId = backend.EnsureRenderTarget(rt);
                if (rtId == 0) continue;
                int rtW = Math.Max(1, rt.width);
                int rtH = Math.Max(1, rt.height);
                float rtAspect = (float)rtW / rtH;
                uint clearFlags = ResolveClearFlags(cam.clearFlags);
                Color bg = ResolveCameraClearColor(cam, backend.UseUberLitPacking);
                Matrix4x4 vp = MobileMath.BuildViewProj(cam, rtAspect, flipY: true);
                MobileMath.WriteMatrixColumnMajor(in vp, vpBuf);

                backend.BeginPass(rtId, (uint)rtW, (uint)rtH, isOverlay: false, clearFlags, bg, vpBuf, cam.transform.position);
                worldDraws += SubmitCameraPass(backend, cam, in vp, rtW, rtH, out lastOpaqueCount, out lastTransparentCount);
                backend.EndPass();
            }

            // 4. Main display camera passes.
            if (s_DisplayCameras.Count == 0)
            {
                Matrix4x4 vp;
                Color bg;
                Vector3 pos;
                if (backend.UseUberLitPacking)
                {
                    vp = Matrix4x4.identity;
                    bg = new Color(0.192f, 0.302f, 0.475f, 1f);
                    pos = new Vector3(0f, 0f, -10f);
                }
                else
                {
                    Matrix4x4 proj = MobileMath.BuildWgpuPerspective(60f * Mathf.Deg2Rad, aspect, 0.1f, 1000f);
                    Matrix4x4 view = Matrix4x4.TRS(new Vector3(0f, 0f, -5f), Quaternion.identity, Vector3.one).inverse;
                    view.m20 = -view.m20; view.m21 = -view.m21; view.m22 = -view.m22; view.m23 = -view.m23;
                    vp = proj * view;
                    bg = new Color(0f, 0f, 0f, 1f);
                    pos = new Vector3(0f, 0f, -5f);
                }
                MobileMath.WriteMatrixColumnMajor(in vp, vpBuf);
                backend.BeginPass(0, 0, 0, isOverlay: false, MobileDrawState.ClearColorAndDepth, bg, vpBuf, pos);
                backend.EndPass();
            }
            else
            {
                for (int ci = 0; ci < s_DisplayCameras.Count; ci++)
                {
                    var cam = s_DisplayCameras[ci];
                    uint clearFlags = ResolveClearFlags(cam.clearFlags);
                    if (ci == 0 && (clearFlags == MobileDrawState.ClearNone || (backend.UseUberLitPacking && clearFlags == MobileDrawState.ClearDepthOnly)))
                        clearFlags = MobileDrawState.ClearColorAndDepth;
                    Color bg = ResolveCameraClearColor(cam, backend.UseUberLitPacking);
                    Matrix4x4 vp = MobileMath.BuildViewProj(cam, aspect, flipY: false);
                    MobileMath.WriteMatrixColumnMajor(in vp, vpBuf);

                    backend.BeginPass(0, 0, 0, isOverlay: false, clearFlags, bg, vpBuf, cam.transform.position);
                    worldDraws += SubmitCameraPass(backend, cam, in vp, w, h, out lastOpaqueCount, out lastTransparentCount);
                    backend.EndPass();
                }
            }

            // 5. ScreenSpaceOverlay canvases (and ScreenSpaceCamera canvases with null camera).
            int overlayDraws = SubmitOverlayCanvases(backend, w, h, vpBuf);

            int displayCameraCount = s_DisplayCameras.Count;
            int activeRendererCount = s_ActiveRenderers.Count;
            s_OffscreenCameras.Clear();
            s_DisplayCameras.Clear();
            s_ActiveRenderers.Clear();
            s_OverlayCanvases.Clear();

            backend.FinishFrame(displayCameraCount, activeRendererCount, lastOpaqueCount, lastTransparentCount, worldDraws, overlayDraws);
        }

        /// <summary>Collects active enabled lights into a reusable blittable buffer for native Rust light packing.</summary>
        public static int CollectRawLights(int cullingMask, bool filterByMaskAndBaked, out MobileRawSceneLight[] buffer)
        {
            int count = 0;
            var sun = RenderSettings.sun;
            var enabledLights = Light.s_Enabled;
            for (int i = 0; i < enabledLights.Count; i++)
            {
                var l = enabledLights[i];
                if (l == null || !l.isActiveAndEnabled) continue;
                if (filterByMaskAndBaked)
                {
                    if (l.IsFullyBaked || l.intensity <= 0.0001f) continue;
                    if ((l.cullingMask & cullingMask) == 0) continue;
                }
                if (count >= s_LightScratch.Length)
                    Array.Resize(ref s_LightScratch, s_LightScratch.Length * 2);

                var tr = l.transform;
                var pos = tr.position;
                var fwd = tr.forward;
                var col = filterByMaskAndBaked ? l.FinalColor(linear: true) : (l.color.linear * l.intensity);
                s_LightScratch[count++] = new MobileRawSceneLight
                {
                    LightType = l.type == LightType.Directional ? 0 : (l.type == LightType.Spot ? 2 : 1),
                    IsSun = ReferenceEquals(l, sun) ? 1 : 0,
                    CastsShadows = l.shadows != LightShadows.None ? 1 : 0,
                    PosX = pos.x,
                    PosY = pos.y,
                    PosZ = pos.z,
                    Range = l.range,
                    FwdX = fwd.x,
                    FwdY = fwd.y,
                    FwdZ = fwd.z,
                    Intensity = l.intensity,
                    ColR = col.r,
                    ColG = col.g,
                    ColB = col.b,
                    SpotAngleDeg = l.spotAngle,
                    InnerSpotAngleDeg = l.innerSpotAngle,
                    ShadowStrength = l.shadowStrength,
                    ShadowBias = l.shadowBias,
                    ShadowNormalBias = l.shadowNormalBias,
                };
            }
            buffer = s_LightScratch;
            return count;
        }

        static uint ResolveClearFlags(CameraClearFlags flags) => flags switch
        {
            CameraClearFlags.Nothing => MobileDrawState.ClearNone,
            CameraClearFlags.Depth => MobileDrawState.ClearDepthOnly,
            _ => MobileDrawState.ClearColorAndDepth,
        };

        static Color ResolveCameraClearColor(Camera cam, bool useBackgroundDirectly)
        {
            if (!useBackgroundDirectly && cam.clearFlags == CameraClearFlags.Skybox)
            {
                var sky = Skybox.Of(cam);
                if (sky != null)
                {
                    if (sky.HasProperty("_SkyTint")) return sky.GetColor("_SkyTint");
                    if (sky.HasProperty("_Tint")) return sky.GetColor("_Tint");
                    if (sky.HasProperty("_Color")) return sky.GetColor("_Color");
                }
            }
            return cam.backgroundColor;
        }

        static int CompareCameras(Camera a, Camera b) => a.depth.CompareTo(b.depth);

        static int CompareOverlayCanvases(Canvas a, Canvas b)
        {
            int c = a.sortingOrder.CompareTo(b.sortingOrder);
            return c != 0 ? c : a.GetInstanceID().CompareTo(b.GetInstanceID());
        }

        static void EnsureEntryCapacity(int needed)
        {
            if (needed <= s_Entries.Length) return;
            int next = Math.Max(needed, s_Entries.Length * 2);
            Array.Resize(ref s_Entries, next);
            Array.Resize(ref s_SortKeys, next);
            Array.Resize(ref s_OpaqueIndices, next);
            Array.Resize(ref s_TransparentIndices, next);
        }

        static void PopulateSortingGroups(
            Renderer renderer,
            Camera cam,
            Vector3 camPos,
            Vector3 camForward,
            TransparencySortMode sortMode,
            Vector3 sortAxis,
            ref MobileDrawSortKey key)
        {
            key.GroupDepth = 0;
            if (!SortingGroup.HasAnyLive) return;
            var enclosing = SortingGroup.Enclosing(renderer);
            if (enclosing == null) return;

            s_GroupWalkScratch.Clear();
            for (var g = enclosing; g != null; g = SortingGroup.NearestFrom(g.transform.m_Parent))
                s_GroupWalkScratch.Add(g);

            int count = s_GroupWalkScratch.Count;
            for (int i = count - 1; i >= 0 && key.GroupDepth < 2; i--)
            {
                var g = s_GroupWalkScratch[i];
                var lvl = new MobileSortGroupLevel
                {
                    Id = g.GetInstanceID(),
                    SortingLayer = SortingLayer.GetLayerValueFromID(g.m_SortingLayerID),
                    SortingOrder = g.m_SortingOrder,
                    Distance = MobileMath.ComputeCameraDistance(cam, camPos, camForward, sortMode, sortAxis, g.transform.position),
                };
                if (key.GroupDepth == 0) key.Group0 = lvl;
                else key.Group1 = lvl;
                key.GroupDepth++;
            }
        }

        static void AddEntry(in DrawEntry entry, in MobileDrawSortKey key, ref int entryCount)
        {
            EnsureEntryCapacity(entryCount + 1);
            s_Entries[entryCount] = entry;
            s_SortKeys[entryCount] = key;
            s_SortKeys[entryCount].EntryIndex = (uint)entryCount;
            entryCount++;
        }

        static int SubmitCameraPass(
            IMobileRenderBackend backend,
            Camera cam,
            in Matrix4x4 camViewProj,
            int screenWidth,
            int screenHeight,
            out int opaqueCount,
            out int transparentCount)
        {
            int mask = cam.cullingMask;
            var camPos = cam.transform.position;
            var camForward = cam.transform.forward;
            var sortMode = cam.transparencySortMode != TransparencySortMode.Default
                ? cam.transparencySortMode
                : GraphicsSettings.transparencySortMode;
            var sortAxis = cam.transparencySortMode == TransparencySortMode.CustomAxis
                ? cam.transparencySortAxis
                : GraphicsSettings.transparencySortAxis;

            int entryCount = 0;
            s_SkinnedBatch.Clear();

            // Pre-pass: hydrate deferred .umdl meshes and batch-skin visible SkinnedMeshRenderers.
            for (int ri = 0; ri < s_ActiveRenderers.Count; ri++)
            {
                var r = s_ActiveRenderers[ri];
                if (r is not SkinnedMeshRenderer smr) continue;
                if ((mask & (1 << smr.m_GameObject.m_Layer)) == 0) continue;
                var mesh = smr.sharedMesh;
                if (mesh == null) continue;
                backend.PrepareMeshForCpu(mesh);
                if (mesh.m_DeferredModel) mesh.EnsureModelLoaded();
                if (smr.NeedsSkinForCurrentPass)
                    s_SkinnedBatch.Add(smr);
            }
            if (s_SkinnedBatch.Count > 0)
                SkinnedMeshRenderer.SkinBatch(CollectionsMarshal.AsSpan(s_SkinnedBatch));

            bool trackShadows = backend.SupportsPassLightingAndShadows;
            bool hasShadowBounds = false;
            Vector3 shadowMin = new Vector3(float.PositiveInfinity, float.PositiveInfinity, float.PositiveInfinity);
            Vector3 shadowMax = new Vector3(float.NegativeInfinity, float.NegativeInfinity, float.NegativeInfinity);
            float maxShadowDist = QualitySettings.shadowDistance > 1f ? QualitySettings.shadowDistance : 60f;

            for (int ri = 0; ri < s_ActiveRenderers.Count; ri++)
            {
                var r = s_ActiveRenderers[ri];
                if ((mask & (1 << r.m_GameObject.m_Layer)) == 0) continue;

                int sortingLayer = SortingLayer.GetLayerValueFromID(r.m_SortingLayerID);
                int sortingOrder = r.m_SortingOrder;

                if (r is SpriteRenderer sr)
                {
                    var sp = sr.sprite;
                    if (sp == null || sr.color.a <= 0.001f) continue;
                    if (backend.UseUberLitPacking && sp.texture == null) continue;
                    var mat = sr.sharedMaterial;
                    int queue = mat != null ? mat.renderQueue : 3000;
                    var entry = new DrawEntry
                    {
                        Kind = DrawEntryKind.Sprite,
                        Sprite = sr,
                        Material = mat,
                        Color = sr.color,
                        Queue = queue,
                    };
                    var key = new MobileDrawSortKey
                    {
                        Queue = queue,
                        SortingLayer = sortingLayer,
                        SortingOrder = sortingOrder,
                        Distance = MobileMath.ComputeCameraDistance(cam, camPos, camForward, sortMode, sortAxis, sr.transform.position),
                        Sequence = entryCount,
                    };
                    PopulateSortingGroups(sr, cam, camPos, camForward, sortMode, sortAxis, ref key);
                    AddEntry(in entry, in key, ref entryCount);
                }
                else if (r is MeshRenderer mr)
                {
                    var mf = mr.m_GameObject.GetComponent<MeshFilter>();
                    var mesh = mf?.sharedMesh;
                    if (mesh == null) continue;
                    if (mesh.m_DeferredModel) mesh.EnsureModelLoaded();
                    bool isPacked = backend.IsPackedMesh(mesh);
                    if (!isPacked && (mesh.m_Vertices == null || mesh.m_Vertices.Length == 0)) continue;
                    bool castShadows = trackShadows && mr.m_CastShadows != ShadowCastingMode.Off;
                    mr.ResolveStaticBatchDraw(mesh, out var drawModel, out int localSubCount, out bool usesCombined);
                    if (EnqueueMeshDraws(
                        mr, mesh, drawModel, localSubCount, usesCombined, isPacked, isDynamic: false,
                        castShadows, mr.m_ReceiveShadows, mr.m_Materials, mr.GetSharedMaterial(),
                        cam, camPos, camForward, sortMode, sortAxis, sortingLayer, sortingOrder, ref entryCount)
                        && trackShadows)
                    {
                        MobileMath.AccumulateShadowCasterBounds(mr.bounds, camPos, maxShadowDist, ref hasShadowBounds, ref shadowMin, ref shadowMax);
                    }
                }
                else if (r is SkinnedMeshRenderer smr)
                {
                    var srcMesh = smr.sharedMesh;
                    if (srcMesh == null) continue;
                    if (srcMesh.m_DeferredModel) srcMesh.EnsureModelLoaded();
                    var drawMesh = smr.DrawGeometry(out var drawModel);
                    if (drawMesh == null) continue;
                    if (drawMesh.m_NativeSkinReadbackPending) drawMesh.EnsureNativeSkinReadback();
                    bool isPacked = backend.IsPackedMesh(drawMesh);
                    if (!isPacked && (drawMesh.m_Vertices == null || drawMesh.m_Vertices.Length == 0)) continue;
                    bool isDeformed = !ReferenceEquals(drawMesh, srcMesh);
                    bool castShadows = trackShadows && smr.m_CastShadows != ShadowCastingMode.Off;
                    if (EnqueueMeshDraws(
                        smr, drawMesh, drawModel, Math.Max(1, drawMesh.m_SubMeshes.Count), usesCombined: false, isPacked, isDynamic: isDeformed,
                        castShadows, smr.m_ReceiveShadows, smr.m_Materials, smr.GetSharedMaterial(),
                        cam, camPos, camForward, sortMode, sortAxis, sortingLayer, sortingOrder, ref entryCount)
                        && trackShadows)
                    {
                        MobileMath.AccumulateShadowCasterBounds(smr.bounds, camPos, maxShadowDist, ref hasShadowBounds, ref shadowMin, ref shadowMax);
                    }
                }
                else if (r is ParticleSystemRenderer psr)
                {
                    var mat = psr.GetSharedMaterial();
                    if (psr.BuildDirectGeometry(cam, out var geom))
                    {
                        int queue = mat != null ? mat.renderQueue : 3000;
                        float dist = MobileMath.ComputeCameraDistance(cam, camPos, camForward, sortMode, sortAxis, geom.Center);
                        if (psr.sortingFudge != 0f)
                            dist += cam.orthographic ? psr.sortingFudge : psr.sortingFudge * psr.sortingFudge;
                        var entry = new DrawEntry
                        {
                            Kind = DrawEntryKind.ParticleGeometry,
                            ParticleGeom = geom,
                            Material = mat,
                            OverrideTexture = geom.Texture,
                            Model = Matrix4x4.identity,
                            Color = Color.white,
                            Queue = queue,
                        };
                        var key = new MobileDrawSortKey
                        {
                            Queue = queue,
                            SortingLayer = sortingLayer,
                            SortingOrder = sortingOrder,
                            Distance = dist,
                            Sequence = entryCount,
                        };
                        PopulateSortingGroups(psr, cam, camPos, camForward, sortMode, sortAxis, ref key);
                        AddEntry(in entry, in key, ref entryCount);
                    }
                    var trailMat = psr.trailMaterial ?? mat;
                    if (psr.BuildDirectTrailsGeometry(cam, out var trailGeom))
                    {
                        int queue = trailMat != null ? trailMat.renderQueue : 3000;
                        var entry = new DrawEntry
                        {
                            Kind = DrawEntryKind.ParticleGeometry,
                            ParticleGeom = trailGeom,
                            Material = trailMat,
                            Model = Matrix4x4.identity,
                            Color = Color.white,
                            Queue = queue,
                        };
                        var key = new MobileDrawSortKey
                        {
                            Queue = queue,
                            SortingLayer = sortingLayer,
                            SortingOrder = sortingOrder,
                            Distance = MobileMath.ComputeCameraDistance(cam, camPos, camForward, sortMode, sortAxis, trailGeom.Center),
                            Sequence = entryCount,
                        };
                        PopulateSortingGroups(psr, cam, camPos, camForward, sortMode, sortAxis, ref key);
                        AddEntry(in entry, in key, ref entryCount);
                    }
                }
                else if (r is LineRenderer lr)
                {
                    if (lr.BuildDirectStrip(cam, out var strip))
                    {
                        var mat = lr.GetSharedMaterial();
                        int queue = mat != null ? mat.renderQueue : 3000;
                        var entry = new DrawEntry
                        {
                            Kind = DrawEntryKind.LineStrip,
                            Strip = strip,
                            Material = mat,
                            Model = Matrix4x4.identity,
                            Color = Color.white,
                            Queue = queue,
                        };
                        var key = new MobileDrawSortKey
                        {
                            Queue = queue,
                            SortingLayer = sortingLayer,
                            SortingOrder = sortingOrder,
                            Distance = MobileMath.ComputeCameraDistance(cam, camPos, camForward, sortMode, sortAxis, lr.transform.position),
                            Sequence = entryCount,
                        };
                        PopulateSortingGroups(lr, cam, camPos, camForward, sortMode, sortAxis, ref key);
                        AddEntry(in entry, in key, ref entryCount);
                    }
                }
                else if (r is TrailRenderer tr)
                {
                    if (tr.StepAndBuildDirectStrip(cam, out var strip))
                    {
                        var mat = tr.GetSharedMaterial();
                        int queue = mat != null ? mat.renderQueue : 3000;
                        var entry = new DrawEntry
                        {
                            Kind = DrawEntryKind.LineStrip,
                            Strip = strip,
                            Material = mat,
                            Model = Matrix4x4.identity,
                            Color = Color.white,
                            Queue = queue,
                        };
                        var key = new MobileDrawSortKey
                        {
                            Queue = queue,
                            SortingLayer = sortingLayer,
                            SortingOrder = sortingOrder,
                            Distance = MobileMath.ComputeCameraDistance(cam, camPos, camForward, sortMode, sortAxis, tr.transform.position),
                            Sequence = entryCount,
                        };
                        PopulateSortingGroups(tr, cam, camPos, camForward, sortMode, sortAxis, ref key);
                        AddEntry(in entry, in key, ref entryCount);
                    }
                }
            }

            // WorldSpace and ScreenSpaceCamera canvases belonging to this camera.
            var allCanvases = CanvasSystem.AllCanvases;
            for (int i = 0; i < allCanvases.Count; i++)
            {
                var c = allCanvases[i];
                if (c == null || c.m_Destroyed || !c.isActiveAndEnabled) continue;
                if (!c.isRootCanvas && !c.m_OverrideSorting) continue;
                var root = c.rootCanvas ?? c;
                if (root.m_RenderMode == RenderMode.ScreenSpaceOverlay) continue;
                if (root.m_RenderMode == RenderMode.ScreenSpaceCamera && root.m_Camera != cam) continue;
                if ((mask & (1 << c.m_GameObject.m_Layer)) == 0) continue;
                if (IsUnderDisabledCanvas(c)) continue;

                var entry = new DrawEntry
                {
                    Kind = DrawEntryKind.Canvas,
                    Canvas = c,
                    Queue = 3000,
                };
                var key = new MobileDrawSortKey
                {
                    Queue = 3000,
                    SortingLayer = c.cachedSortingLayerValue,
                    SortingOrder = c.sortingOrder,
                    Distance = MobileMath.ComputeCameraDistance(cam, camPos, camForward, sortMode, sortAxis, c.transform.position),
                    Sequence = entryCount,
                };
                AddEntry(in entry, in key, ref entryCount);
            }

            // Native Rust partitioning & sorting (zero C# sorting allocations).
            opaqueCount = 0;
            transparentCount = 0;
            if (entryCount > 0)
            {
                fixed (MobileDrawSortKey* kPtr = s_SortKeys)
                fixed (uint* opqPtr = s_OpaqueIndices)
                fixed (uint* trnPtr = s_TransparentIndices)
                    backend.SortDrawKeys(kPtr, entryCount, opqPtr, out opaqueCount, trnPtr, out transparentCount);
            }

            // Optional per-pass lighting + directional shadow frustum computed in Rust (Android).
            if (trackShadows)
                SubmitCameraLighting(backend, cam, mask, hasShadowBounds, shadowMin, shadowMax);

            int drawCount = 0;
            for (int i = 0; i < opaqueCount; i++)
                drawCount += ExecuteDrawEntry(backend, in s_Entries[s_OpaqueIndices[i]], in camViewProj, screenWidth, screenHeight);

            if (cam.clearFlags == CameraClearFlags.Skybox && ShaderLab.TryResolveMobileSkybox(cam, out var sky))
                drawCount += backend.EmitSkybox(in sky);

            for (int i = 0; i < transparentCount; i++)
                drawCount += ExecuteDrawEntry(backend, in s_Entries[s_TransparentIndices[i]], in camViewProj, screenWidth, screenHeight);

            // Release references from this pass so GC does not retain destroyed objects across scene loads.
            for (int i = 0; i < entryCount; i++)
                s_Entries[i] = default;

            return drawCount;
        }

        static void SubmitCameraLighting(
            IMobileRenderBackend backend,
            Camera cam,
            int mask,
            bool hasShadowBounds,
            Vector3 shadowMin,
            Vector3 shadowMax)
        {
            Vector3 camPos = cam.transform.position;
            Vector3 camFwd = cam.transform.forward;
            Color skyLin = RenderSettings.ambientSkyColor.linear;
            Color eqLin = RenderSettings.ambientEquatorColor.linear;
            Color gndLin = RenderSettings.ambientGroundColor.linear;
            Color fogLin = RenderSettings.fog ? RenderSettings.fogColor.linear : Color.clear;
            int fogMode = !RenderSettings.fog ? 0 : RenderSettings.fogMode switch
            {
                FogMode.Linear => 1,
                FogMode.Exponential => 2,
                _ => 3,
            };

            var input = new MobileSceneLightingInput
            {
                CamX = camPos.x,
                CamY = camPos.y,
                CamZ = camPos.z,
                HasShadowBounds = hasShadowBounds ? 1 : 0,
                CamFwdX = camFwd.x,
                CamFwdY = camFwd.y,
                CamFwdZ = camFwd.z,
                AmbientMode = (int)RenderSettings.ambientMode,
                AmbSkyR = skyLin.r,
                AmbSkyG = skyLin.g,
                AmbSkyB = skyLin.b,
                AmbientIntensity = RenderSettings.ambientIntensity,
                AmbEqR = eqLin.r,
                AmbEqG = eqLin.g,
                AmbEqB = eqLin.b,
                FogMode = fogMode,
                AmbGndR = gndLin.r,
                AmbGndG = gndLin.g,
                AmbGndB = gndLin.b,
                FogStart = RenderSettings.fogStartDistance,
                FogR = fogLin.r,
                FogG = fogLin.g,
                FogB = fogLin.b,
                FogEnd = RenderSettings.fogEndDistance,
                ShadowMinX = shadowMin.x,
                ShadowMinY = shadowMin.y,
                ShadowMinZ = shadowMin.z,
                FogDensity = RenderSettings.fogDensity,
                ShadowMaxX = shadowMax.x,
                ShadowMaxY = shadowMax.y,
                ShadowMaxZ = shadowMax.z,
            };

            int lightCount = CollectRawLights(mask, filterByMaskAndBaked: true, out var lights);
            fixed (MobileRawSceneLight* lPtr = lights)
                backend.SubmitPassLighting(in input, lPtr, lightCount);
        }

        static bool EnqueueMeshDraws(
            Renderer renderer,
            Mesh mesh,
            Matrix4x4 model,
            int localSubCount,
            bool usesCombined,
            bool isPacked,
            bool isDynamic,
            bool castShadows,
            bool receiveShadows,
            Material[]? mats,
            Material? fallbackMat,
            Camera cam,
            Vector3 camPos,
            Vector3 camForward,
            TransparencySortMode sortMode,
            Vector3 sortAxis,
            int sortingLayer,
            int sortingOrder,
            ref int entryCount)
        {
            float dist = MobileMath.ComputeCameraDistance(cam, camPos, camForward, sortMode, sortAxis, renderer.transform.position);
            int subCount = isPacked ? 1 : Math.Max(1, localSubCount);
            int matLen = mats != null ? mats.Length : 0;
            bool anyShadowCaster = false;

            for (int localSub = 0; localSub < subCount; localSub++)
            {
                int sub = isPacked ? 0 : renderer.ResolveSubmeshIndex(mesh, localSub, usesCombined);
                if (!isPacked)
                {
                    if (sub >= mesh.m_SubMeshes.Count) continue;
                    var indices = mesh.m_SubMeshes[sub]?.Indices;
                    if (indices == null || indices.Length < 3) continue;
                }
                Material? mat = (matLen > 0 && localSub < matLen && mats![localSub] != null)
                    ? mats[localSub]
                    : (matLen > 0 && mats![matLen - 1] != null ? mats[matLen - 1] : fallbackMat);
                int queue = mat != null ? mat.renderQueue : 2000;
                bool subCastShadows = castShadows && MobileMaterialResolver.CanMaterialCastShadows(mat, queue);
                if (subCastShadows) anyShadowCaster = true;

                var entry = new DrawEntry
                {
                    Kind = DrawEntryKind.MeshSubmesh,
                    Mesh = mesh,
                    Submesh = sub,
                    IsDynamic = isDynamic,
                    CastShadows = subCastShadows,
                    ReceiveShadows = receiveShadows,
                    Material = mat,
                    Model = model,
                    Color = Color.white,
                    Queue = queue,
                };
                var key = new MobileDrawSortKey
                {
                    Queue = queue,
                    SortingLayer = sortingLayer,
                    SortingOrder = sortingOrder,
                    Distance = dist,
                    Sequence = entryCount,
                };
                PopulateSortingGroups(renderer, cam, camPos, camForward, sortMode, sortAxis, ref key);
                AddEntry(in entry, in key, ref entryCount);
            }
            return anyShadowCaster;
        }

        static int ExecuteDrawEntry(
            IMobileRenderBackend backend,
            in DrawEntry entry,
            in Matrix4x4 camViewProj,
            int screenWidth,
            int screenHeight)
        {
            switch (entry.Kind)
            {
                case DrawEntryKind.Sprite:
                {
                    var sr = entry.Sprite!;
                    var sp = sr.sprite;
                    if (sp == null) return 0;
                    MobileMaterialResolver.Resolve(
                        entry.Material,
                        sp.texture,
                        sr.color,
                        isOverlay: false,
                        isCanvas: false,
                        defaultQueue: 3000,
                        allowLit3D: false,
                        isParticleOrTrail: false,
                        backend.GetPackedMaterialMeta(entry.Material),
                        backend.UseUberLitPacking,
                        out var resolved);
                    return backend.EmitSprite(sr, entry.Material, in resolved);
                }
                case DrawEntryKind.MeshSubmesh:
                {
                    MobileMaterialResolver.Resolve(
                        entry.Material,
                        entry.OverrideTexture,
                        entry.Color,
                        isOverlay: false,
                        isCanvas: false,
                        defaultQueue: 2000,
                        allowLit3D: true,
                        isParticleOrTrail: false,
                        backend.GetPackedMaterialMeta(entry.Material),
                        backend.UseUberLitPacking,
                        out var resolved);
                    return backend.EmitMeshSubmesh(
                        entry.Mesh!,
                        entry.Submesh,
                        entry.Material,
                        entry.OverrideTexture,
                        entry.Color,
                        in entry.Model,
                        entry.Queue,
                        entry.IsDynamic,
                        entry.CastShadows,
                        entry.ReceiveShadows,
                        in resolved);
                }
                case DrawEntryKind.ParticleGeometry:
                {
                    MobileMaterialResolver.Resolve(
                        entry.Material,
                        entry.OverrideTexture ?? entry.ParticleGeom.Texture,
                        entry.Color,
                        isOverlay: false,
                        isCanvas: false,
                        defaultQueue: 3000,
                        allowLit3D: false,
                        isParticleOrTrail: true,
                        backend.GetPackedMaterialMeta(entry.Material),
                        backend.UseUberLitPacking,
                        out var resolved);
                    return backend.EmitParticleGeometry(entry.ParticleGeom, entry.Material, in resolved);
                }
                case DrawEntryKind.LineStrip:
                {
                    MobileMaterialResolver.Resolve(
                        entry.Material,
                        overrideTex: null,
                        entry.Color,
                        isOverlay: false,
                        isCanvas: false,
                        defaultQueue: 3000,
                        allowLit3D: false,
                        isParticleOrTrail: true,
                        backend.GetPackedMaterialMeta(entry.Material),
                        backend.UseUberLitPacking,
                        out var resolved);
                    return backend.EmitLineStrip(entry.Strip, entry.Material, in resolved);
                }
                case DrawEntryKind.Canvas:
                    return CollectCanvasDraws(backend, entry.Canvas!, isOverlay: false, in camViewProj, screenWidth, screenHeight);
                default:
                    return 0;
            }
        }

        static int SubmitOverlayCanvases(IMobileRenderBackend backend, int width, int height, float* vpBuf)
        {
            s_OverlayCanvases.Clear();
            var allCanvases = CanvasSystem.AllCanvases;
            for (int i = 0; i < allCanvases.Count; i++)
            {
                var c = allCanvases[i];
                if (c == null || c.m_Destroyed || !c.isActiveAndEnabled) continue;
                if (!c.isRootCanvas && !c.m_OverrideSorting) continue;
                var root = c.rootCanvas ?? c;
                if (root.m_TargetDisplay != 0) continue;
                bool isOverlayMode = root.m_RenderMode == RenderMode.ScreenSpaceOverlay
                    || (root.m_RenderMode == RenderMode.ScreenSpaceCamera && root.m_Camera == null);
                if (!isOverlayMode) continue;
                if (IsUnderDisabledCanvas(c)) continue;
                s_OverlayCanvases.Add(c);
            }
            if (s_OverlayCanvases.Count == 0)
                return 0;

            if (s_OverlayCanvases.Count > 1)
                s_OverlayCanvases.Sort(s_CompareOverlayCanvases);

            float w = Math.Max(1f, width);
            float h = Math.Max(1f, height);
            Matrix4x4 ortho = default;
            ortho.m00 = 2f / w;
            ortho.m03 = -1f;
            ortho.m11 = 2f / h;
            ortho.m13 = -1f;
            ortho.m22 = 0f;
            ortho.m23 = 0.5f;
            ortho.m33 = 1f;
            MobileMath.WriteMatrixColumnMajor(in ortho, vpBuf);

            backend.BeginPass(
                0, 0, 0,
                isOverlay: true,
                MobileDrawState.ClearDepthOnly,
                Color.clear,
                vpBuf,
                new Vector3(w * 0.5f, h * 0.5f, -10f));

            int draws = 0;
            for (int i = 0; i < s_OverlayCanvases.Count; i++)
                draws += CollectCanvasDraws(backend, s_OverlayCanvases[i], isOverlay: true, in ortho, width, height);

            backend.EndPass();
            return draws;
        }

        static bool IsUnderDisabledCanvas(Canvas canvas)
        {
            for (var p = canvas.transform.m_Parent; p != null; p = p.m_Parent)
            {
                var comps = p.m_GameObject.m_Components;
                for (int i = 0; i < comps.Count; i++)
                {
                    if (comps[i] is Canvas parentCanvas && !parentCanvas.m_Destroyed && !parentCanvas.m_Enabled)
                        return true;
                }
            }
            return false;
        }

        static float InheritedCanvasGroupAlpha(Transform? parent)
        {
            float alpha = 1f;
            for (var p = parent; p != null; p = p.m_Parent)
            {
                var comps = p.m_GameObject.m_Components;
                for (int i = 0; i < comps.Count; i++)
                {
                    if (comps[i] is CanvasGroup cg && cg.m_Enabled && !cg.m_Destroyed)
                    {
                        alpha *= cg.alpha;
                        if (cg.ignoreParentGroups) return alpha;
                    }
                }
            }
            return alpha;
        }

        static int CollectCanvasDraws(
            IMobileRenderBackend backend,
            Canvas canvas,
            bool isOverlay,
            in Matrix4x4 viewProj,
            int screenWidth,
            int screenHeight)
        {
            var root = canvas.rootCanvas ?? canvas;
            var rootMat = root.transform.localToWorldMatrix;
            float parentAlpha = InheritedCanvasGroupAlpha(canvas.transform.m_Parent);
            int draws = 0;
            WalkCanvasHierarchy(
                backend,
                canvas.transform,
                canvas,
                in rootMat,
                isCanvasRoot: true,
                isOverlay,
                in viewProj,
                screenWidth,
                screenHeight,
                parentAlpha,
                ref draws);
            return draws;
        }

        static void WalkCanvasHierarchy(
            IMobileRenderBackend backend,
            Transform t,
            Canvas ownerCanvas,
            in Matrix4x4 rootCanvasMatrix,
            bool isCanvasRoot,
            bool isOverlay,
            in Matrix4x4 viewProj,
            int screenWidth,
            int screenHeight,
            float parentAlpha,
            ref int draws)
        {
            var go = t.m_GameObject;
            if (!go.activeSelf) return;

            CanvasRenderer? cr = null;
            float localAlpha = 1f;
            bool ignoreParent = false;
            var comps = go.m_Components;
            for (int i = 0; i < comps.Count; i++)
            {
                var comp = comps[i];
                if (comp is Canvas subCanvas && !subCanvas.m_Destroyed)
                {
                    if (!isCanvasRoot)
                    {
                        if (!subCanvas.m_Enabled) return;
                        if (subCanvas.m_OverrideSorting) return;
                    }
                }
                else if (comp is CanvasGroup cg && cg.m_Enabled && !cg.m_Destroyed)
                {
                    localAlpha *= cg.alpha;
                    if (cg.ignoreParentGroups) ignoreParent = true;
                }
                else if (comp is CanvasRenderer c && !c.m_Destroyed)
                {
                    cr = c;
                }
            }

            float groupAlpha = ignoreParent ? localAlpha : parentAlpha * localAlpha;
            bool hasMesh = cr != null && !cr.m_Cull && cr.m_Mesh != null;
            bool emittedPush = false;
            if (hasMesh && (cr!.m_Color.a * groupAlpha) > 0.001f && cr.m_MaterialCount > 0)
            {
                int pushDraws = EmitCanvasRenderer(
                    backend, cr, t, isOverlay, in rootCanvasMatrix, in viewProj,
                    screenWidth, screenHeight, groupAlpha, usePopMaterials: false);
                draws += pushDraws;
                emittedPush = pushDraws > 0;
            }

            var children = t.m_Children;
            for (int i = 0; i < children.Count; i++)
            {
                WalkCanvasHierarchy(
                    backend, children[i], ownerCanvas, in rootCanvasMatrix, isCanvasRoot: false,
                    isOverlay, in viewProj, screenWidth, screenHeight, groupAlpha, ref draws);
            }

            if (emittedPush && cr!.m_PopMaterialCount > 0)
            {
                draws += EmitCanvasRenderer(
                    backend, cr, t, isOverlay, in rootCanvasMatrix, in viewProj,
                    screenWidth, screenHeight, groupAlpha, usePopMaterials: true);
            }
        }

        static int EmitCanvasRenderer(
            IMobileRenderBackend backend,
            CanvasRenderer cr,
            Transform t,
            bool isOverlay,
            in Matrix4x4 rootCanvasMatrix,
            in Matrix4x4 viewProj,
            int screenWidth,
            int screenHeight,
            float groupAlpha,
            bool usePopMaterials)
        {
            var mesh = cr.m_Mesh;
            if (mesh == null || mesh.m_Vertices == null || mesh.m_Vertices.Length == 0) return 0;

            float alpha = cr.m_Color.a * groupAlpha;
            if (!usePopMaterials)
            {
                if (alpha <= 0.0001f) return 0;
                if (cr.m_CullTransparentMesh && cr.IsMeshAllTransparent()) return 0;
            }

            bool hasClip = cr.m_HasRectClipping;
            float clipMinX = -1e9f, clipMinY = -1e9f, clipMaxX = 1e9f, clipMaxY = 1e9f;
            if (hasClip)
            {
                var r = cr.m_ClipRect;
                if (isOverlay)
                {
                    var p0 = rootCanvasMatrix.MultiplyPoint3x4(new Vector3(r.xMin, r.yMin, 0f));
                    var p1 = rootCanvasMatrix.MultiplyPoint3x4(new Vector3(r.xMax, r.yMax, 0f));
                    clipMinX = Math.Min(p0.x, p1.x);
                    clipMinY = Math.Min(p0.y, p1.y);
                    clipMaxX = Math.Max(p0.x, p1.x);
                    clipMaxY = Math.Max(p0.y, p1.y);
                }
                else
                {
                    var mvp = viewProj * rootCanvasMatrix;
                    MobileMath.ProjectClipCorner(in mvp, r.xMin, r.yMin, screenWidth, screenHeight, out float sx0, out float sy0);
                    MobileMath.ProjectClipCorner(in mvp, r.xMax, r.yMin, screenWidth, screenHeight, out float sx1, out float sy1);
                    MobileMath.ProjectClipCorner(in mvp, r.xMax, r.yMax, screenWidth, screenHeight, out float sx2, out float sy2);
                    MobileMath.ProjectClipCorner(in mvp, r.xMin, r.yMax, screenWidth, screenHeight, out float sx3, out float sy3);
                    clipMinX = Math.Min(Math.Min(sx0, sx1), Math.Min(sx2, sx3));
                    clipMinY = Math.Min(Math.Min(sy0, sy1), Math.Min(sy2, sy3));
                    clipMaxX = Math.Max(Math.Max(sx0, sx1), Math.Max(sx2, sx3));
                    clipMaxY = Math.Max(Math.Max(sy0, sy1), Math.Max(sy2, sy3));
                }
            }

            Color baseCol = new Color(cr.m_Color.r, cr.m_Color.g, cr.m_Color.b, alpha);
            var matArray = usePopMaterials ? cr.m_PopMaterials : cr.m_Materials;
            int matCount = usePopMaterials ? cr.m_PopMaterialCount : cr.m_MaterialCount;
            var model = t.localToWorldMatrix;

            int draws = 0;
            int loopCount = backend.UseUberLitPacking ? matCount : Math.Min(mesh.m_SubMeshes.Count, Math.Max(1, matCount));
            for (int sub = 0; sub < loopCount; sub++)
            {
                int[]? indices = sub < mesh.m_SubMeshes.Count ? mesh.m_SubMeshes[sub]?.Indices : null;
                if (!backend.UseUberLitPacking && (indices == null || indices.Length < 3)) continue;

                var held = (matArray != null && sub < matArray.Length) ? matArray[sub] : null;
                if (usePopMaterials && held == null) continue;
                if (backend.UseUberLitPacking && !ReferenceEquals(held, null) && held == null) continue;
                var mat = held ?? (matArray != null && matArray.Length > 0 ? matArray[0] : null) ?? CanvasSystem.DefaultMaterial;

                MobileMaterialResolver.Resolve(
                    mat,
                    cr.m_Texture,
                    baseCol,
                    isOverlay,
                    isCanvas: true,
                    defaultQueue: 3000,
                    allowLit3D: false,
                    isParticleOrTrail: false,
                    backend.GetPackedMaterialMeta(mat),
                    backend.UseUberLitPacking,
                    out var resolved);

                draws += backend.EmitCanvasSubmesh(
                    cr,
                    mesh,
                    sub,
                    indices ?? Array.Empty<int>(),
                    in model,
                    in resolved,
                    hasClip,
                    clipMinX,
                    clipMinY,
                    clipMaxX,
                    clipMaxY);
            }
            return draws;
        }

        // ---------------------------------------------------------------------
        // Shared dynamic vertex packing helpers (interleaved 12-float format)
        // ---------------------------------------------------------------------

        public static void PackMeshVertices(Mesh mesh, int subMeshIndex, int[] indices, out uint vertCount, out uint idxCount)
        {
            var verts = mesh.m_Vertices;
            var normals = mesh.m_Normals;
            var uvs = mesh.m_UVs[0];
            var colors = mesh.m_Colors;

            int iLen = indices.Length;
            Renderer.ComputeSubmeshVertexSlice(mesh, subMeshIndex, verts.Length, iLen, out int firstV, out int sliceV, out int idxOffset);
            EnsureVertexScratch(sliceV);
            for (int i = 0; i < sliceV; i++)
            {
                int vi = firstV + i;
                int o = i * MobileDrawState.VertexFloats;
                var v = verts[vi];
                s_VertexScratch[o] = v.x;
                s_VertexScratch[o + 1] = v.y;
                s_VertexScratch[o + 2] = v.z;
                if (normals != null && vi < normals.Length)
                {
                    var n = normals[vi];
                    s_VertexScratch[o + 3] = n.x;
                    s_VertexScratch[o + 4] = n.y;
                    s_VertexScratch[o + 5] = n.z;
                }
                else
                {
                    s_VertexScratch[o + 3] = 0f;
                    s_VertexScratch[o + 4] = 0f;
                    s_VertexScratch[o + 5] = 1f;
                }
                if (uvs != null && vi < uvs.Length)
                {
                    var uv = uvs[vi];
                    s_VertexScratch[o + 6] = uv.x;
                    s_VertexScratch[o + 7] = uv.y;
                }
                else
                {
                    s_VertexScratch[o + 6] = 0f;
                    s_VertexScratch[o + 7] = 0f;
                }
                if (colors != null && vi < colors.Length)
                {
                    var c = colors[vi];
                    s_VertexScratch[o + 8] = c.r * (1f / 255f);
                    s_VertexScratch[o + 9] = c.g * (1f / 255f);
                    s_VertexScratch[o + 10] = c.b * (1f / 255f);
                    s_VertexScratch[o + 11] = c.a * (1f / 255f);
                }
                else
                {
                    s_VertexScratch[o + 8] = 1f;
                    s_VertexScratch[o + 9] = 1f;
                    s_VertexScratch[o + 10] = 1f;
                    s_VertexScratch[o + 11] = 1f;
                }
            }

            EnsureIndexScratch(iLen);
            for (int i = 0; i < iLen; i++)
            {
                int idx = indices[i] + idxOffset;
                s_IndexScratch[i] = (uint)((uint)idx < (uint)sliceV ? idx : 0);
            }
            vertCount = (uint)sliceV;
            idxCount = (uint)iLen;
        }

        public static void PackParticleGeometry(ParticleSystemRenderer.Geometry geom, out uint vertCount, out uint idxCount)
        {
            int vLen = geom.VertexCount;
            int iLen = geom.IndexCount;
            var pos = geom.Positions;
            var normals = geom.Normals;
            var uvs = geom.Uvs;
            var cols = geom.Colors;
            var idxs = geom.Indices;

            EnsureVertexScratch(vLen);
            for (int i = 0; i < vLen; i++)
            {
                int o = i * MobileDrawState.VertexFloats;
                var p = pos[i];
                s_VertexScratch[o] = p.x;
                s_VertexScratch[o + 1] = p.y;
                s_VertexScratch[o + 2] = p.z;
                if (normals != null && i < normals.Length)
                {
                    var n = normals[i];
                    s_VertexScratch[o + 3] = n.x;
                    s_VertexScratch[o + 4] = n.y;
                    s_VertexScratch[o + 5] = n.z;
                }
                else
                {
                    s_VertexScratch[o + 3] = 0f;
                    s_VertexScratch[o + 4] = 0f;
                    s_VertexScratch[o + 5] = 1f;
                }
                var uv = uvs[i];
                s_VertexScratch[o + 6] = uv.x;
                s_VertexScratch[o + 7] = uv.y;
                var c = cols[i];
                s_VertexScratch[o + 8] = c.r * (1f / 255f);
                s_VertexScratch[o + 9] = c.g * (1f / 255f);
                s_VertexScratch[o + 10] = c.b * (1f / 255f);
                s_VertexScratch[o + 11] = c.a * (1f / 255f);
            }

            EnsureIndexScratch(iLen);
            for (int i = 0; i < iLen; i++)
                s_IndexScratch[i] = (uint)idxs[i];

            vertCount = (uint)vLen;
            idxCount = (uint)iLen;
        }

        public static void PackLineStrip(LineStrip strip, out uint vertCount, out uint idxCount)
        {
            int vLen = strip.VertexCount;
            int iLen = strip.IndexCount;
            var pos = strip.Positions;
            var normals = strip.Normals;
            var uvs = strip.Uvs;
            var cols = strip.Colors;
            var idxs = strip.Indices;

            EnsureVertexScratch(vLen);
            for (int i = 0; i < vLen; i++)
            {
                int o = i * MobileDrawState.VertexFloats;
                var p = pos[i];
                s_VertexScratch[o] = p.x;
                s_VertexScratch[o + 1] = p.y;
                s_VertexScratch[o + 2] = p.z;
                if (strip.Lighting && normals != null && i < normals.Length)
                {
                    var n = normals[i];
                    s_VertexScratch[o + 3] = n.x;
                    s_VertexScratch[o + 4] = n.y;
                    s_VertexScratch[o + 5] = n.z;
                }
                else
                {
                    s_VertexScratch[o + 3] = 0f;
                    s_VertexScratch[o + 4] = 0f;
                    s_VertexScratch[o + 5] = 1f;
                }
                var uv = uvs[i];
                s_VertexScratch[o + 6] = uv.x;
                s_VertexScratch[o + 7] = uv.y;
                var c = cols[i];
                s_VertexScratch[o + 8] = c.r * (1f / 255f);
                s_VertexScratch[o + 9] = c.g * (1f / 255f);
                s_VertexScratch[o + 10] = c.b * (1f / 255f);
                s_VertexScratch[o + 11] = c.a * (1f / 255f);
            }

            EnsureIndexScratch(iLen);
            for (int i = 0; i < iLen; i++)
                s_IndexScratch[i] = (uint)idxs[i];

            vertCount = (uint)vLen;
            idxCount = (uint)iLen;
        }

        public static void WriteQuadVertex(int index, float x, float y, float z, float u, float v)
        {
            int o = index * MobileDrawState.VertexFloats;
            s_VertexScratch[o] = x;
            s_VertexScratch[o + 1] = y;
            s_VertexScratch[o + 2] = z;
            s_VertexScratch[o + 3] = 0f;
            s_VertexScratch[o + 4] = 0f;
            s_VertexScratch[o + 5] = 1f;
            s_VertexScratch[o + 6] = u;
            s_VertexScratch[o + 7] = v;
            s_VertexScratch[o + 8] = 1f;
            s_VertexScratch[o + 9] = 1f;
            s_VertexScratch[o + 10] = 1f;
            s_VertexScratch[o + 11] = 1f;
        }
    }
}
