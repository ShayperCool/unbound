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
        internal static bool CameraRendering => s_CameraRenderings > 0;
        internal static void BeginCameraRendering()
        {
            s_CameraRenderings++;
            s_CameraRenderEpoch++;
        }
        internal static void EndCameraRendering() => s_CameraRenderings--;

        static RenderTexture EnsureSrpSceneViewTarget(int width, int height)
        {
            width = Math.Max(1, width);
            height = Math.Max(1, height);
            if (s_SrpSceneViewRT != null && !s_SrpSceneViewRT.m_Destroyed
                && s_SrpSceneViewRT.width == width && s_SrpSceneViewRT.height == height)
                return s_SrpSceneViewRT;
            if (s_SrpSceneViewRT != null && !s_SrpSceneViewRT.m_Destroyed)
            {
                s_SrpSceneViewRT.Release();
                UnityEngine.Object.DestroyImmediate(s_SrpSceneViewRT);
            }
            s_SrpSceneViewRT = new RenderTexture(width, height, 24, RenderTextureFormat.ARGB32, RenderTextureReadWrite.sRGB)
            {
                name = "__UnboundSceneViewRT",
                hideFlags = HideFlags.HideAndDontSave,
            };
            s_SrpSceneViewRT.Create();
            return s_SrpSceneViewRT;
        }

        internal static void ReleaseSrpSceneViewTarget()
        {
            if (s_SrpSceneViewRT != null && !s_SrpSceneViewRT.m_Destroyed)
            {
                s_SrpSceneViewRT.Release();
                UnityEngine.Object.DestroyImmediate(s_SrpSceneViewRT);
            }
            s_SrpSceneViewRT = null;
        }

        internal static bool LastScreenWasSceneView
        {
            get => s_LastScreenWasSceneView;
            set => s_LastScreenWasSceneView = value;
        }

        /// <summary>Clears the screen target when transitioning from a Scene View screen frame to
        /// a Game View screen frame so the GPU's previous-screen seed never carries Scene View
        /// grid lines or skybox into Game cameras that keep color (Depth/Nothing clear flags),
        /// use partial viewport rects, or render only offscreen. Consecutive Game View frames and
        /// headless runs are completely unaffected.</summary>
        internal static bool ClearScreenIfLastWasSceneView()
        {
            if (!s_LastScreenWasSceneView) return false;
            s_LastScreenWasSceneView = false;
            var saved = GfxStream.Current;
            GfxStream.SetTarget(0);
            GfxStream.Viewport(new Rect(0f, 0f, Math.Max(1, Screen.width), Math.Max(1, Screen.height)));
            GfxStream.Scissor(null);
            GfxStream.Clear((byte)(GfxStream.ClearColor | GfxStream.ClearDepth | GfxStream.ClearStencil), Color.clear);
            GfxStream.Restore(saved);
            return true;
        }

        /// <summary>Renders a single Edit-mode frame to the live screen using the Editor Scene Camera
        /// (plus optional world-space grid and gizmos), without running Play-mode gameplay loops.</summary>
        internal static void RenderEditView(Camera editCamera)
        {
            if (editCamera == null) return;
            RenderWorldNative.InvalidateDynamicSync();
            InDrawingFrame = true;
            Camera.Internal_SetCurrent(null);
            s_DrawDescriptions.Clear();
            ClearTraceMeshCache();
            s_CameraCount = s_DrawCount = 0;
            Screen.BeginRendering();
            GfxStream.BeginFrame(Screen.width, Screen.height, QualitySettings.activeColorSpace, isSceneView: true);
            s_LastScreenWasSceneView = true;
            bool prevWireframe = GL.wireframe;
            RenderTexture prevTarget = editCamera.targetTexture;
            CameraClearFlags prevClearFlags = editCamera.clearFlags;
            ulong prevOverrideMask = editCamera.overrideSceneCullingMask;
            ulong prevLightSceneMask = LightingGlobals.ActiveSceneCullingMask;
            bool prevIsoLight = LightingGlobals.UsePrefabIsolationEnvironment;
            bool prevHeadlight = LightingGlobals.UseSceneHeadlight;
            Vector3 prevHeadlightDir = LightingGlobals.SceneHeadlightDirection;
            bool prevSuppressFog = LightingGlobals.SuppressFog;
            bool prevSuppressOverlay = s_SuppressEditOverlay;
            RenderTexture srpTarget = null;
            try
            {
                GfxStream.SyncDefaultRenderingLayer();
                DynamicGI.FlushPendingEnvironmentUpdate();
                RenderSettings.ResolvePendingAutoSkyboxProbe();
                ulong contextMask = 0UL, stageMask = 0UL;
                bool wantsGreyedInContext = EditorHooks.IsEditorLoaded
                    && EditorHooks.Current.IsPrefabStageInContextGreyedOut(out contextMask, out stageMask);
                // Two-pass depth-preserving greyed context runs on Built-in RP. Under SRP/URP,
                // base cameras clear internal attachments and overwrite targetTexture on FinalBlit,
                // so keep the combined InContext mask in a single pass instead of erasing context.
                bool greyedInContext = wantsGreyedInContext && GraphicsSettings.currentRenderPipeline == null;
                if (wantsGreyedInContext && !greyedInContext)
                    Unbound.Runtime.Stubs.Ignored("PrefabStage.InContext.GreyedOut.SRP", "SRP/URP renders In-Context Prefab Stage with combined scene mask instead of two-pass greyed desaturation");
                LightingGlobals.ActiveSceneCullingMask = greyedInContext ? contextMask : editCamera.EffectiveSceneCullingMask;
                LightingGlobals.UsePrefabIsolationEnvironment = !greyedInContext
                    && EditorHooks.IsEditorLoaded && EditorHooks.Current.UsePrefabStageIsolationLighting;
                LightingGlobals.UseSceneHeadlight = !EditModeView.SceneLighting;
                LightingGlobals.SceneHeadlightDirection = -editCamera.transform.forward;
                LightingGlobals.SuppressFog = !EditModeView.ShowFog;
                EmitLightingGlobals();
                EmitFrameGlobals();
                if (!EditModeView.ShowAnimatedMaterials)
                {
                    GfxStream.GlobalVector("_Time", Vector4.zero);
                    GfxStream.GlobalVector("_SinTime", Vector4.zero);
                    GfxStream.GlobalVector("_CosTime", Vector4.one);
                }
                ReflectionProbe.UpdateRealtime();

                if (EditModeView.ShadingMode == 1)
                    GL.wireframe = true;

                // In Edit mode, lay out root Canvas RectTransforms and uGUI meshes before Scene View
                // renders using the Game View's resolution when known (matching the Unity Editor so
                // Scene View shows Canvases at Game View proportions). In Play mode, the Play loop
                // already laid out Canvases at Game View resolution; never re-drive them at Scene
                // View's size.
                if (!Application.isPlaying)
                {
                    int gvW = EditModeView.GameViewportWidth;
                    int gvH = EditModeView.GameViewportHeight;
                    bool pushGameSize = gvW >= 64 && gvH >= 64 && (gvW != Screen.width || gvH != Screen.height);
                    var prevCanvasScreen = pushGameSize ? Screen.PushTemporarySize(gvW, gvH) : default;
                    try
                    {
                        CanvasSystem.DriveRootRects();
                        Canvas.ForceUpdateCanvases();
                        CanvasSystem.UpdateDepths();
                    }
                    finally
                    {
                        if (pushGameSize) Screen.PopTemporarySize(prevCanvasScreen);
                    }
                }

                if (greyedInContext)
                {
                    // Two-pass In-Context GreyedOut render:
                    // 1) Context pass -> color + depth into single-sample intermediate RT.
                    // 2) Native GPU desaturate/dim pass (color-only; depth preserved).
                    // 3) Active Prefab Stage pass (clearFlags = Nothing) + Scene View overlay -> blit to screen.
                    var ctxTarget = EnsureSrpSceneViewTarget(Screen.width, Screen.height);
                    RenderGreyedInContextIntoTarget(editCamera, ctxTarget, contextMask, stageMask, automatic: true);
                    editCamera.targetTexture = prevTarget;
                    GfxStream.SetGlFlag(GfxStream.CameraWireframe, false);
                    Graphics.Blit(ctxTarget, (RenderTexture)null);
                }
                else
                {
                    // URP/HDRP SceneView cameras (CameraType.SceneView) expect a non-null targetTexture
                    // (mirroring the Unity Editor's offscreen SceneView RenderTexture).
                    if (GraphicsSettings.currentRenderPipeline != null)
                    {
                        srpTarget = EnsureSrpSceneViewTarget(Screen.width, Screen.height);
                        editCamera.targetTexture = srpTarget;
                    }

                    s_EditSingleCamera.Clear();
                    s_EditSingleCamera.Add(editCamera);
                    bool srp = RenderPipelineCameras(s_EditSingleCamera);
                    if (srp)
                    {
                        s_CameraCount += 1;
                        GL.wireframe = prevWireframe;
                        // Draw Editor Scene View grid, selection highlights, collider wireframes, and
                        // interactive transform gizmos directly onto the SRP SceneView target so they
                        // depth-test cleanly against URP geometry before blitting to screen.
                        var savedGizmoState = GfxStream.Current;
                        GfxStream.SetTarget(srpTarget != null ? TextureHandles.Of(srpTarget) : 0);
                        GfxStream.Camera(editCamera.worldToCameraMatrix, editCamera.projectionMatrix, Camera.CubeFaceInvertFlag(editCamera, editCamera.worldToCameraMatrix));
                        GfxStream.Viewport(new Rect(0f, 0f, srpTarget != null ? srpTarget.width : Screen.width, srpTarget != null ? srpTarget.height : Screen.height));
                        EditModeView.DrawOverlay(editCamera);
                        GfxStream.Restore(savedGizmoState);
                        if (srpTarget != null)
                        {
                            editCamera.targetTexture = prevTarget;
                            GfxStream.SetGlFlag(GfxStream.CameraWireframe, false);
                            Graphics.Blit(srpTarget, (RenderTexture)null);
                        }
                    }
                    else
                    {
                        if (srpTarget != null)
                            editCamera.targetTexture = prevTarget;
                        PlanScreenStacks(s_EditSingleCamera);
                        RenderCamera(editCamera, true);
                        s_StackNeeds.Clear();
                        s_SingleSampleStacks.Clear();
                        s_ForceRtStacks.Clear();
                    }
                }
                s_EditSingleCamera.Clear();
                EndScreenStack();
                EndFrameMotion();
                GraphicsFences.MarkSubmitted(synchronous: false);
            }
            finally
            {
                s_SuppressEditOverlay = prevSuppressOverlay;
                LightingGlobals.ActiveSceneCullingMask = prevLightSceneMask;
                LightingGlobals.UsePrefabIsolationEnvironment = prevIsoLight;
                LightingGlobals.UseSceneHeadlight = prevHeadlight;
                LightingGlobals.SceneHeadlightDirection = prevHeadlightDir;
                LightingGlobals.SuppressFog = prevSuppressFog;
                editCamera.targetTexture = prevTarget;
                editCamera.clearFlags = prevClearFlags;
                editCamera.overrideSceneCullingMask = prevOverrideMask;
                GL.wireframe = prevWireframe;
                GfxStream.EndFrame();
                Immediate.Queued.Clear();
                Culling.EndFrame();
                RenderTexture.CollectTemporaries();
                GpuHandleLease.DrainPendingReleases();
                InDrawingFrame = false;
            }
        }

        /// <summary>Renders the active scene Game camera(s) and Screen Space Overlay canvases
        /// directly to the live viewport while in Edit mode (when the Game tab is active).</summary>
        internal static void RenderEditGameView()
        {
            RenderWorldNative.InvalidateDynamicSync();
            InDrawingFrame = true;
            Camera.Internal_SetCurrent(null);
            s_DrawDescriptions.Clear();
            ClearTraceMeshCache();
            s_CameraCount = s_DrawCount = 0;
            Screen.BeginRendering();
            GfxStream.BeginFrame(Screen.width, Screen.height, QualitySettings.activeColorSpace);
            ClearScreenIfLastWasSceneView();
            try
            {
                GfxStream.SyncDefaultRenderingLayer();
                DynamicGI.FlushPendingEnvironmentUpdate();
                RenderSettings.ResolvePendingAutoSkyboxProbe();
                EmitLightingGlobals();
                EmitFrameGlobals();
                ReflectionProbe.UpdateRealtime();

                int targetDisplay = EditModeView.GameViewDisplay;
                var cameras = Camera.CollectActive();
                bool hasOnScreenCamera = false;
                for (int i = cameras.Count - 1; i >= 0; i--)
                {
                    var c = cameras[i];
                    if (c == null || (!c.RendersOffscreen && c.targetDisplay != targetDisplay))
                        cameras.RemoveAt(i);
                    else if (!c.RendersOffscreen)
                        hasOnScreenCamera = true;
                }
                cameras.Sort(s_CompareGameCameras);

                CanvasSystem.DriveRootRects();
                Canvas.ForceUpdateCanvases();
                CanvasSystem.UpdateDepths();
                OverlayPanels?.SyncScreenLayout();
                if (cameras.Count == 0)
                {
                    GL.Clear(true, true, new Color(0.14f, 0.16f, 0.20f, 1f));
                }
                else
                {
                    bool srp = RenderPipelineCameras(cameras);
                    if (srp) s_CameraCount += cameras.Count;
                    else
                    {
                        PlanScreenStacks(cameras);
                        for (int i = 0; i < cameras.Count; i++)
                            RenderCamera(cameras[i], true);
                        s_StackNeeds.Clear();
                        s_SingleSampleStacks.Clear();
                        s_ForceRtStacks.Clear();
                    }
                    EndScreenStack();
                    if (!hasOnScreenCamera)
                    {
                        var saved = GfxStream.Current;
                        GfxStream.SetTarget(0);
                        GfxStream.Viewport(new Rect(0f, 0f, Math.Max(1, Screen.width), Math.Max(1, Screen.height)));
                        GfxStream.Scissor(null);
                        GfxStream.Clear((byte)(GfxStream.ClearColor | GfxStream.ClearDepth | GfxStream.ClearStencil), new Color(0.14f, 0.16f, 0.20f, 1f));
                        GfxStream.Restore(saved);
                    }
                    if (!srp || !SupportedRenderingFeatures.active.rendersUIOverlay || s_CameraCount == 0)
                        DrawOverlayCanvases(null);
                }
                if (cameras.Count == 0)
                    DrawOverlayCanvases(null);

                EndFrameMotion();
                GraphicsFences.MarkSubmitted(synchronous: false);
            }
            finally
            {
                GfxStream.EndFrame();
                Immediate.Queued.Clear();
                Culling.EndFrame();
                RenderTexture.CollectTemporaries();
                GpuHandleLease.DrainPendingReleases();
                InDrawingFrame = false;
            }
        }

        /// <summary>Renders a list of cameras into an explicit offscreen <see cref="RenderTexture"/>
        /// for on-demand MCP screenshot captures (works in both windowed and headless GPU modes).</summary>
        static void RenderGreyedInContextIntoTarget(
            Camera editCamera,
            RenderTexture target,
            ulong contextMask,
            ulong stageMask,
            bool automatic)
        {
            bool prevAllowHdr = editCamera.allowHDR;
            bool prevAllowMsaa = editCamera.allowMSAA;
            bool prevPinLightMask = s_PinLightingSceneMask;
            try
            {
                // Render both context and stage passes directly into `target` (bypassing any
                // HDR/MSAA intermediate whose resolve blits color-only and clears depth on Pass 2)
                // so hardware depth occlusion from context geometry in front of the prefab stays intact.
                if (!GraphicsFormatUtility.IsHDRFormat(target.graphicsFormat))
                    editCamera.allowHDR = false;
                if (target.antiAliasing <= 1)
                    editCamera.allowMSAA = false;

                editCamera.targetTexture = target;
                editCamera.overrideSceneCullingMask = contextMask;
                s_SuppressEditOverlay = true;
                s_PinLightingSceneMask = true;
                RenderCamera(editCamera, automatic, restoreActive: !automatic);

                GfxStream.DesaturateTarget(TextureHandles.Of(target), 0.14f, 0.56f, new Color(0.16f, 0.19f, 0.24f, 0.22f));

                editCamera.overrideSceneCullingMask = stageMask;
                editCamera.clearFlags = CameraClearFlags.Nothing;
                LightingGlobals.ActiveSceneCullingMask = contextMask | stageMask;
                EmitLightingGlobals();
                s_SuppressEditOverlay = false;
                RenderCamera(editCamera, automatic, restoreActive: !automatic);
            }
            finally
            {
                editCamera.allowHDR = prevAllowHdr;
                editCamera.allowMSAA = prevAllowMsaa;
                s_PinLightingSceneMask = prevPinLightMask;
            }
        }

        internal static void RenderCamerasToTarget(List<Camera> cameras, RenderTexture target, bool drawOverlayCanvases)
        {
            if (target == null) return;
            RenderWorldNative.InvalidateDynamicSync();
            bool prevInDrawing = InDrawingFrame;
            var prevActive = RenderTexture.SaveActive();
            var prevCamera = Camera.current;
            var prevStream = GfxStream.Current;
            ulong prevLightSceneMask = LightingGlobals.ActiveSceneCullingMask;
            bool prevIsoLight = LightingGlobals.UsePrefabIsolationEnvironment;
            bool prevHeadlight = LightingGlobals.UseSceneHeadlight;
            Vector3 prevHeadlightDir = LightingGlobals.SceneHeadlightDirection;
            bool prevSuppressFog = LightingGlobals.SuppressFog;
            bool prevWireframe = GL.wireframe;
            bool prevSuppressOverlay = s_SuppressEditOverlay;
            InDrawingFrame = true;
            try
            {
                GfxStream.BeginOffscreenFrame(QualitySettings.activeColorSpace);
                GfxStream.SyncDefaultRenderingLayer();
                DynamicGI.FlushPendingEnvironmentUpdate();
                RenderSettings.ResolvePendingAutoSkyboxProbe();

                bool isSingleEditorCam = cameras.Count == 1 && EditModeView.IsRenderingEditorCamera(cameras[0]);
                ulong contextMask = 0UL, stageMask = 0UL;
                bool wantsGreyedInContext = isSingleEditorCam
                    && EditorHooks.IsEditorLoaded
                    && EditorHooks.Current.IsPrefabStageInContextGreyedOut(out contextMask, out stageMask);
                bool greyedInContext = wantsGreyedInContext && GraphicsSettings.currentRenderPipeline == null;
                if (wantsGreyedInContext && !greyedInContext)
                    Unbound.Runtime.Stubs.Ignored("PrefabStage.InContext.GreyedOut.SRP", "SRP/URP renders In-Context Prefab Stage with combined scene mask instead of two-pass greyed desaturation");
                if (isSingleEditorCam)
                {
                    LightingGlobals.ActiveSceneCullingMask = greyedInContext ? contextMask : cameras[0].EffectiveSceneCullingMask;
                    LightingGlobals.UsePrefabIsolationEnvironment = !greyedInContext
                        && EditorHooks.IsEditorLoaded && EditorHooks.Current.UsePrefabStageIsolationLighting;
                    LightingGlobals.UseSceneHeadlight = !EditModeView.SceneLighting;
                    LightingGlobals.SceneHeadlightDirection = -cameras[0].transform.forward;
                    LightingGlobals.SuppressFog = !EditModeView.ShowFog;
                    if (EditModeView.ShadingMode == 1)
                        GL.wireframe = true;
                }
                EmitLightingGlobals();
                EmitFrameGlobals();
                if (isSingleEditorCam && !EditModeView.ShowAnimatedMaterials)
                {
                    GfxStream.GlobalVector("_Time", Vector4.zero);
                    GfxStream.GlobalVector("_SinTime", Vector4.zero);
                    GfxStream.GlobalVector("_CosTime", Vector4.one);
                }
                if (!isSingleEditorCam && PlayerLoopDriver.LastFrameSkippedRender && !s_FlushingDeferredOffscreen)
                {
                    // Flush offscreen render passes (custom render textures, realtime reflection
                    // probes, offscreen UI Toolkit panels, and offscreen RT cameras) that were
                    // deferred during fast-sim ticks so both game_view and explicit camera
                    // on-demand captures match RenderMode.Always.
                    s_FlushingDeferredOffscreen = true;
                    try
                    {
                        CustomRenderTextureManager.FlushPendingForOnDemand();
                        ReflectionProbe.UpdateRealtime();
                        OverlayPanels?.RenderOffscreenPanels();
                        var allActive = Camera.CollectActive();
                        List<Camera> offscreenCams = null;
                        for (int i = 0; i < allActive.Count; i++)
                        {
                            var c = allActive[i];
                            if (c != null && c.RendersOffscreen)
                            {
                                offscreenCams ??= new List<Camera>();
                                offscreenCams.Add(c);
                            }
                        }
                        if (offscreenCams != null && offscreenCams.Count > 0)
                        {
                            offscreenCams.Sort((a, b) => a.depth.CompareTo(b.depth));
                            bool srpOff = RenderPipelineCameras(offscreenCams);
                            if (!srpOff)
                            {
                                for (int i = 0; i < offscreenCams.Count; i++)
                                    RenderCamera(offscreenCams[i], automatic: true);
                            }
                        }
                    }
                    finally
                    {
                        s_FlushingDeferredOffscreen = false;
                    }
                }

                var savedTargets = new RenderTexture[cameras.Count];
                for (int i = 0; i < cameras.Count; i++)
                {
                    savedTargets[i] = cameras[i].targetTexture;
                    cameras[i].targetTexture = target;
                }
                CameraClearFlags savedEditClear = isSingleEditorCam ? cameras[0].clearFlags : default;
                ulong savedEditMask = isSingleEditorCam ? cameras[0].overrideSceneCullingMask : 0UL;
                bool resizedScreen = drawOverlayCanvases && (target.width != Screen.width || target.height != Screen.height);
                var prevScreenSize = resizedScreen ? Screen.PushTemporarySize(target.width, target.height) : default;
                bool driveCanvases = drawOverlayCanvases || (isSingleEditorCam && !Application.isPlaying)
                    || (!isSingleEditorCam && cameras.Count > 0);
                try
                {
                    if (driveCanvases)
                    {
                        CanvasSystem.DriveRootRects();
                        Canvas.ForceUpdateCanvases();
                        CanvasSystem.UpdateDepths();
                    }
                    if (drawOverlayCanvases)
                        OverlayPanels?.SyncScreenLayout();
                    if (cameras.Count == 0)
                    {
                        RenderTexture.active = target;
                        GL.Clear(true, true, new Color(0.14f, 0.16f, 0.20f, 1f));
                    }
                    else if (greyedInContext)
                    {
                        RenderTexture.active = target;
                        GL.Clear(true, true, Color.clear);
                        RenderGreyedInContextIntoTarget(cameras[0], target, contextMask, stageMask, automatic: false);
                    }
                    else
                    {
                        // Clear pooled offscreen screenshot targets before camera rendering so a
                        // camera with Depth/Nothing clear flags or a partial rect never inherits
                        // stale pixels (e.g. from a prior Scene View capture).
                        RenderTexture.active = target;
                        GL.Clear(true, true, Color.clear);
                        bool srp = RenderPipelineCameras(cameras);
                        if (srp)
                        {
                            if (isSingleEditorCam)
                            {
                                GL.wireframe = prevWireframe;
                                var editCam = cameras[0];
                                var savedGizmoState = GfxStream.Current;
                                GfxStream.SetTarget(TextureHandles.Of(target));
                                GfxStream.Camera(editCam.worldToCameraMatrix, editCam.projectionMatrix, Camera.CubeFaceInvertFlag(editCam, editCam.worldToCameraMatrix));
                                GfxStream.Viewport(new Rect(0f, 0f, target.width, target.height));
                                EditModeView.DrawOverlay(editCam);
                                GfxStream.Restore(savedGizmoState);
                            }
                        }
                        else
                        {
                            for (int i = 0; i < cameras.Count; i++)
                                RenderCamera(cameras[i], automatic: false, restoreActive: true);
                        }
                    }
                    if (drawOverlayCanvases)
                    {
                        RenderTexture.active = target;
                        DrawOverlayCanvases(null, UISubset.All, target);
                    }
                }
                finally
                {
                    if (isSingleEditorCam)
                    {
                        cameras[0].clearFlags = savedEditClear;
                        cameras[0].overrideSceneCullingMask = savedEditMask;
                    }
                    s_SuppressEditOverlay = prevSuppressOverlay;
                    LightingGlobals.ActiveSceneCullingMask = prevLightSceneMask;
                    LightingGlobals.UsePrefabIsolationEnvironment = prevIsoLight;
                    LightingGlobals.UseSceneHeadlight = prevHeadlight;
                    LightingGlobals.SceneHeadlightDirection = prevHeadlightDir;
                    LightingGlobals.SuppressFog = prevSuppressFog;
                    GL.wireframe = prevWireframe;
                    for (int i = 0; i < cameras.Count; i++)
                        cameras[i].targetTexture = savedTargets[i];
                    if (resizedScreen)
                        Screen.PopTemporarySize(prevScreenSize);
                    if (driveCanvases && !isSingleEditorCam)
                    {
                        CanvasSystem.DriveRootRects();
                        Canvas.ForceUpdateCanvases();
                        CanvasSystem.UpdateDepths();
                    }
                    if (resizedScreen)
                        OverlayPanels?.SyncScreenLayout();
                }
                GfxStream.Flush();
                Native.SpriteBatchEndFrame();
                Immediate.Queued.Clear();
                Culling.EndFrame();
            }
            finally
            {
                Camera.Internal_SetCurrent(prevCamera);
                RenderTexture.RestoreActive(prevActive);
                GfxStream.Restore(prevStream);
                InDrawingFrame = prevInDrawing;
            }
        }

        static readonly Stack<List<Camera>> s_CameraListPool = new Stack<List<Camera>>(4);

        /// <summary>Stably partitions offscreen cameras (<see cref="Camera.RendersOffscreen"/>)
        /// ahead of screen cameras while preserving the depth-and-enabling order returned by
        /// <see cref="Camera.CollectActiveInto"/>, with zero managed allocations.</summary>
        static void PartitionOffscreenCamerasFirst(List<Camera> cameras)
        {
            int count = cameras.Count;
            if (count <= 1) return;
            int insertAt = 0;
            for (int i = 0; i < count; i++)
            {
                var c = cameras[i];
                if (!c.RendersOffscreen) continue;
                if (i != insertAt)
                {
                    for (int j = i; j > insertAt; j--)
                        cameras[j] = cameras[j - 1];
                    cameras[insertAt] = c;
                }
                insertAt++;
            }
        }

        static List<Camera> RentCameraList() =>
            s_CameraListPool.Count > 0 ? s_CameraListPool.Pop() : new List<Camera>(8);

        static void ReturnCameraList(List<Camera> list)
        {
            if (list == null) return;
            list.Clear();
            if (s_CameraListPool.Count < 8)
                s_CameraListPool.Push(list);
        }

        static void Render()
        {
            RenderWorldNative.InvalidateDynamicSync();
            InDrawingFrame = true;
            Camera.Internal_SetCurrent(null);
            s_DrawDescriptions.Clear();
            ClearTraceMeshCache();
            s_CameraCount = s_DrawCount = 0;
            // A frame OnDemandRendering does not render (the interval latched when the frame
            // began) draws nothing on the screen and presents nothing: no screen camera, overlay
            // canvas or OnGUI. The cameras that render into textures still render, with their
            // callbacks (measured: tests/projects/coreapis).
            bool screen = UnityEngine.Rendering.OnDemandRendering.RendersThisFrame;
            Screen.BeginRendering();
            if (screen)
            {
                GfxStream.BeginFrame(Screen.width, Screen.height, QualitySettings.activeColorSpace);
                ClearScreenIfLastWasSceneView();
            }
            else GfxStream.BeginOffscreenFrame(QualitySettings.activeColorSpace);
            GfxStream.SyncDefaultRenderingLayer();
            DynamicGI.FlushPendingEnvironmentUpdate();
            RenderSettings.ResolvePendingAutoSkyboxProbe();
            if (GraphicsSettings.currentRenderPipeline == null) EmitLightingGlobals();
            EmitFrameGlobals();
            ReflectionProbe.UpdateRealtime();

            int gameDisplay = EditorSession.InteractiveEditMode ? EditModeView.GameViewDisplay : 0;
            var cameras = RentCameraList();
            bool srp;
            bool anyCameras;
            try
            {
                Camera.CollectActiveInto(cameras);
                // The Editor's Game view shows Display 1 (or the selected Game View display): screen
                // cameras of other displays do not render at all (measured: tests/projects/display, no OnPreRender either).
                for (int i = cameras.Count - 1; i >= 0; i--)
                {
                    var c = cameras[i];
                    if ((!c.RendersOffscreen && c.targetDisplay != gameDisplay) || (!screen && !c.RendersOffscreen))
                        cameras.RemoveAt(i);
                }
                if (!screen && GraphicsSettings.currentRenderPipeline != null)
                    WarnOnDemandPipelineOnce();
                PartitionOffscreenCamerasFirst(cameras);
                anyCameras = cameras.Count > 0;
                // A scriptable pipeline renders the cameras itself; else the built-in one does.
                long tPipe = StageProfile.BeginTimestamp();
                srp = RenderPipelineCameras(cameras);
                if (srp) s_CameraCount += cameras.Count;
                else
                {
                    PlanScreenStacks(cameras);
                    for (int i = 0; i < cameras.Count; i++) RenderCamera(cameras[i], true);
                    s_StackNeeds.Clear();
                    s_SingleSampleStacks.Clear();
                    s_ForceRtStacks.Clear();
                }
                if (tPipe != 0L) StageProfile.AddRenderPipelineTicks(System.Diagnostics.Stopwatch.GetTimestamp() - tPipe, srp);
            }
            finally
            {
                ReturnCameraList(cameras);
            }

            // Overlay canvases: a pixel-space camera over the whole screen, drawn last (unless the
            // pipeline draws them).
            EndScreenStack();
            if (screen && (!srp || !SupportedRenderingFeatures.active.rendersUIOverlay || s_CameraCount == 0))
                DrawOverlayCanvases(null);
            TraceFrame();
            EndFrameMotion();
            if (anyCameras) GraphicsFences.MarkSubmitted(synchronous: false);
            if (screen) GfxStream.EndFrame();
            else
            {
                GfxStream.Flush();
                Native.SpriteBatchEndFrame();
            }
            Immediate.Queued.Clear();
            Culling.EndFrame();
            RenderTexture.CollectTemporaries();
            GpuHandleLease.DrainPendingReleases();
        }

        /// <summary>The player loop's cameras (sorted, offscreen ones first) through the active
        /// render pipeline; false when there is none. As the engine does, the cameras that render
        /// into textures go to the pipeline in a call of their own before the ones on the screen
        /// (URP draws overlay UI in the last base camera of a call: in one list with an offscreen
        /// camera after it, the UI would be lost). Their renderer lists' per-object motion
        /// vectors keep the renderers' matrices at the frame's end (<see cref="s_PlayerLoopPipeline"/>).</summary>
        internal static bool RenderPipelineCameras(List<Camera> cameras)
        {
            GfxStream.SyncDefaultRenderingLayer();
            int offscreen = 0;
            for (int i = 0; i < cameras.Count; i++) if (cameras[i].RendersOffscreen) offscreen++;
            s_PlayerLoopPipeline = true;
            try
            {
                if (offscreen > 0 && offscreen < cameras.Count)
                {
                    var offscreenList = RentCameraList();
                    var screenList = RentCameraList();
                    try
                    {
                        for (int i = 0; i < offscreen; i++) offscreenList.Add(cameras[i]);
                        for (int i = offscreen; i < cameras.Count; i++) screenList.Add(cameras[i]);
                        bool srp = RenderPipelineManager.Render(offscreenList);
                        if (srp) RenderPipelineManager.Render(screenList);
                        return srp;
                    }
                    finally
                    {
                        ReturnCameraList(offscreenList);
                        ReturnCameraList(screenList);
                    }
                }
                return RenderPipelineManager.Render(cameras);
            }
            finally
            {
                s_PlayerLoopPipeline = false;
            }
        }

        static void WarnForcedMotionVectorsOnce()
        {
            if (s_WarnedForcedMotionVectors) return;
            s_WarnedForcedMotionVectors = true;
            Debug.LogWarning("Unbound: FilteringSettings.forceAllMotionVectorObjects is not measured; such a renderer list draws every " +
                             "object it matches, without the engine's previous matrices (unity_MatrixPreviousM is the material's or global value).");
        }

        /// <summary>The measurement covers the built-in pipeline only.</summary>
        static void WarnOnDemandPipelineOnce()
        {
            if (s_WarnedOnDemandPipeline) return;
            s_WarnedOnDemandPipeline = true;
            Debug.LogWarning("Unbound: OnDemandRendering with a scriptable render pipeline is not measured; on frames that do not render, " +
                             "only the cameras that render into textures go to the pipeline.");
        }

        /// <summary>What the frame sets once for its cameras (measured: tests/projects/builtinfx
        /// quality.globals.*, a change from script shows the next frame): unity_ShadowColor (the
        /// subtractive shadow color, linear in a linear project) and the billboard keyword of
        /// the quality level.</summary>
        static void EmitFrameGlobals()
        {
            var shadow = RenderSettings.subtractiveShadowColor;
            if (QualitySettings.activeColorSpace == ColorSpace.Linear) shadow = shadow.linear;
            Shader.SetGlobalVector("unity_ShadowColor", shadow);
            if (QualitySettings.billboardsFaceCameraPosition) Shader.EnableKeyword("BILLBOARD_FACE_CAMERA_POS");
            else Shader.DisableKeyword("BILLBOARD_FACE_CAMERA_POS");
        }

        /// <summary>The lighting environment's built-in variables (ambient probe, fog, main
        /// light) and fog keywords, for what renders next. <paramref name="srp"/>: for a render
        /// pipeline's draws, whose renderers without a reflection probe get the default reflection
        /// over an unbounded box in both slots (measured: tests/projects/urp
        /// per-object-constants.jsonl).</summary>
        internal static void EmitLightingGlobals(bool srp = false)
        {
            s_Lighting.Clear();
            s_FrameKeywords.Clear();
            LightingGlobals.Collect(s_Lighting, s_FrameKeywords);
            foreach (var (name, value) in s_Lighting) GfxStream.GlobalVector(name, value);
            foreach (var fog in s_FogKeywords) GfxStream.Keyword(fog, s_FrameKeywords.Contains(fog));
            // Renderers outside every reflection probe reflect the default reflection (a black
            // cube when the scene has none).
            ulong handle = TextureHandles.Of(ReflectionProbe.defaultTexture);
            // The lighting settings' reflection intensity scales what it gives.
            var decode = ReflectionProbe.defaultTextureHDRDecodeValues;
            GfxStream.GlobalTexture("unity_SpecCube0", handle);
            GfxStream.GlobalTexture("unity_SpecCube1", handle);
            GfxStream.GlobalVector("unity_SpecCube0_HDR", decode);
            GfxStream.GlobalVector("unity_SpecCube1_HDR", decode);
            if (srp)
            {
                GfxStream.GlobalVector("unity_SpecCube0_BoxMin", s_UnboundedMin);
                GfxStream.GlobalVector("unity_SpecCube0_BoxMax", s_UnboundedMax);
                GfxStream.GlobalVector("unity_SpecCube0_ProbePosition", Vector4.zero);
                GfxStream.GlobalVector("unity_SpecCube1_BoxMin", s_UnboundedMin);
                GfxStream.GlobalVector("unity_SpecCube1_BoxMax", s_UnboundedMax);
                GfxStream.GlobalVector("unity_SpecCube1_ProbePosition", Vector4.zero);
            }
            // Weight 1: the built-in shaders' probe blending keeps the first cubemap alone.
            else GfxStream.GlobalVector("unity_SpecCube0_BoxMin", new Vector4(0f, 0f, 0f, 1f));
            // A renderer without a lightmap keeps its lightmapScaleOffset's default.
            GfxStream.GlobalVector("unity_LightmapST", s_IdentityScaleOffset);
        }

        /// <summary>Screen-space overlay canvases over the screen (with no camera at all, the
        /// screen keeps the previous frame or starts transparent black). A pipeline draws them into
        /// its own target (<paramref name="camera"/> set), one <see cref="UISubset"/> at a time:
        /// uGUI's canvases with UI Toolkit's panels, and IMGUI (Unity 6000.0 UISubset:
        /// UIToolkit_UGUI "includes UI Toolkit and uGUI", LowLevel "includes IMGUI"; URP 17 draws
        /// the two in separate passes, so a list draws only its subset). In the built-in pipeline
        /// (<paramref name="camera"/> null), canvases and UI Toolkit panels emit first, then the
        /// full-screen target and viewport are bound before <c>OnGUI</c> runs so immediate draws
        /// (<c>GL</c>, <c>Graphics.DrawTexture</c>, <c>Graphics.DrawMeshNow</c>) paint over overlay
        /// UI and interleave with <c>GUI.*</c> (matches the Unity 6000.0.71f1 Editor,
        /// tests/projects/onguiimmediate).</summary>
        internal static void DrawOverlayCanvases(Camera camera, UISubset subset = UISubset.All, RenderTexture target = null)
        {
            bool ui = (subset & UISubset.UIToolkit_UGUI) != 0, lowLevel = (subset & UISubset.LowLevel) != 0;
            bool resizedScreen = target != null && (target.width != Screen.width || target.height != Screen.height);
            var prevScreenSize = resizedScreen ? Screen.PushTemporarySize(target.width, target.height) : default;
            try
            {
                if (target != null && ui)
                {
                    if (resizedScreen)
                        CanvasSystem.DriveRootRects();
                    Canvas.ForceUpdateCanvases();
                    if (resizedScreen)
                        OverlayPanels?.SyncScreenLayout();
                }

                int rtW = target != null ? target.width : Screen.width;
                int rtH = target != null ? target.height : Screen.height;
                ulong rtHandle = target != null ? TextureHandles.Of(target) : 0;
                bool intoTarget = camera != null || target != null;
                var fullScreen = new Rect(0, 0, rtW, rtH);
                var ortho = Matrix4x4.Ortho(0, rtW, 0, rtH, -100000f, 100000f);

                if (ui)
                {
                    long tOv = StageProfile.BeginTimestamp();
                    s_Items.Clear();
                    foreach (var source in Sources)
                    {
                        if (source is not CanvasSystem) continue;
                        try { source.CollectOverlayDraws(s_Items); }
                        catch (Exception e) { Debug.LogException(e); }
                    }
                    if (tOv != 0L) StageProfile.AddOverlayCollectTicks(System.Diagnostics.Stopwatch.GetTimestamp() - tOv);
                    var panels = OverlayPanels;
                    if (Unbound.Runtime.Trace.RenderOn && Time.frameCount % 60 == 1)
                        Unbound.Runtime.Trace.Render($"overlay canvases for {(camera != null ? camera.name : "the screen")} ({subset}): {s_Items.Count} draws");
                    if (s_Items.Count > 0 || (panels != null && panels.Any))
                    {
                        if (camera != null)
                        {
                            var saved = GfxStream.Current;
                            GfxStream.Viewport(fullScreen);
                            if (SpriteMasking.HasStencilOnCurrentTarget())
                                GfxStream.Clear(GfxStream.ClearStencil, Color.black);
                            GfxStream.Camera(Matrix4x4.identity, ortho, GfxStream.CameraOverlay);
                            EmitOverlayItems(panels, true, in ortho);
                            GfxStream.Restore(saved);
                        }
                        else
                        {
                            SetupCamera(rtHandle, fullScreen, CameraClearFlags.Nothing, Color.clear,
                                Matrix4x4.identity, ortho, GfxStream.CameraOverlay);
                            if (SpriteMasking.HasStencilOnCurrentTarget())
                                GfxStream.Clear(GfxStream.ClearStencil, Color.black);
                            EmitOverlayItems(panels, intoTarget, in ortho);
                        }
                    }
                    if (tOv != 0L) StageProfile.AddOverlayTicks(System.Diagnostics.Stopwatch.GetTimestamp() - tOv);
                }

                if (lowLevel && GuiDispatch.HasBehaviours)
                {
                    long tGui = StageProfile.BeginTimestamp();
                    if (camera != null)
                    {
                        var saved = GfxStream.Current;
                        GfxStream.Viewport(fullScreen);
                        GfxStream.Camera(Matrix4x4.identity, ortho, GfxStream.CameraOverlay);
                        try { GuiDispatch.RunAndEmit(); }
                        catch (Exception e) { Debug.LogException(e); }
                        GfxStream.Restore(saved);
                    }
                    else
                    {
                        SetupCamera(rtHandle, fullScreen, CameraClearFlags.Nothing, Color.clear,
                            Matrix4x4.identity, ortho, GfxStream.CameraOverlay);
                        try { GuiDispatch.RunAndEmit(); }
                        catch (Exception e) { Debug.LogException(e); }
                    }
                    if (tGui != 0L) StageProfile.AddImguiTicks(System.Diagnostics.Stopwatch.GetTimestamp() - tGui);
                }
                else if (lowLevel)
                {
                    // When the last OnGUI behaviour is disabled or destroyed without changing
                    // GUIUtility.keyboardControl, clear GUIUtility.textFieldInput on Linux 6000.0.
                    Input.BeginImguiRepaint();
                    Input.EndImguiRepaint();
                }
            }
            finally
            {
                if (resizedScreen)
                {
                    Screen.PopTemporarySize(prevScreenSize);
                    if (ui)
                    {
                        CanvasSystem.DriveRootRects();
                        Canvas.ForceUpdateCanvases();
                        OverlayPanels?.SyncScreenLayout();
                    }
                }
            }
        }

        /// <summary>UI Toolkit's screen panels, drawn among the overlay canvases by sorting order (a
        /// panel before the first canvas of a higher order, after canvases of its order).</summary>
        internal interface IOverlayPanels
        {
            bool Any { get; }
            void Begin();
            /// <summary>Draws the panels not drawn yet whose sorting order is below
            /// <paramref name="maxPriority"/>, into the current target or the screen.</summary>
            void RenderBefore(float maxPriority, bool intoCurrentTarget);
            /// <summary>Re-applies PanelSettings and validates layout for screen-space runtime
            /// panels so their scale and root rect match the current <see cref="Screen.width"/>
            /// and <see cref="Screen.height"/>.</summary>
            void SyncScreenLayout();
            /// <summary>Renders runtime panels targeting offscreen RenderTextures (used during
            /// lazy on-demand capture after zero-render simulation ticks).</summary>
            void RenderOffscreenPanels() { }
        }

        /// <summary>The collected overlay canvas draws with UI Toolkit panels (null: none) sorted
        /// among them.</summary>
        static void EmitOverlayItems(IOverlayPanels panels, bool intoCurrentTarget, in Matrix4x4 ortho)
        {
            if (panels == null)
            {
                EmitOverlaySlice(0, s_Items.Count, in ortho);
                return;
            }
            panels.Begin();
            int from = 0;
            for (int i = 0; i < s_Items.Count; i++)
            {
                if (i > 0 && s_Items[i].SortingOrder == s_Items[i - 1].SortingOrder) continue;
                EmitOverlaySlice(from, i, in ortho);
                from = i;
                panels.RenderBefore(s_Items[i].SortingOrder, intoCurrentTarget);
            }
            EmitOverlaySlice(from, s_Items.Count, in ortho);
            panels.RenderBefore(float.MaxValue, intoCurrentTarget);
        }

        /// <summary>Emits ScreenSpaceOverlay canvas draws in [<paramref name="from"/>..<paramref name="to"/>)
        /// with <c>unity_ObjectToWorld</c> set to identity and <c>UNITY_MATRIX_P</c> set to
        /// <c>ortho * rootCanvas.localToWorldMatrix</c> (matching Unity 6000.0.71f1), so shaders
        /// that transform canvas-local vertices by <c>unity_ObjectToWorld</c> and a canvas-to-world
        /// matrix (or derive pixel scale from <c>UNITY_MATRIX_P</c>) match Unity.</summary>
        static void EmitOverlaySlice(int from, int to, in Matrix4x4 ortho)
        {
            if (from >= to) return;
            var items = CollectionsMarshal.AsSpan(s_Items);
            int runStart = from;
            while (runStart < to)
            {
                var canvasToWorld = items[runStart].Model;
                int runEnd = runStart + 1;
                while (runEnd < to && items[runEnd].Model.Equals(canvasToWorld))
                    runEnd++;
                for (int j = runStart; j < runEnd; j++)
                    items[j].Model = Matrix4x4.identity;
                GfxStream.Camera(Matrix4x4.identity, ortho * canvasToWorld, GfxStream.CameraOverlay);
                EmitItems(runStart, runEnd);
                runStart = runEnd;
            }
        }

        /// <summary>OnRenderObject on every script with it.</summary>
        internal static void InvokeOnRenderObject() => SendToAll(m => m.OnRenderObject);
    }
}
