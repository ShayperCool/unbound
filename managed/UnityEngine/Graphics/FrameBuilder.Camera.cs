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
        static void FillContext(CameraContext context, Camera camera)
        {
            var t = camera.transform;
            context.Camera = camera;
            context.Position = t.position;
            context.Forward = t.forward;
            context.View = camera.worldToCameraMatrix;
            context.StripShadowPass = false;
            context.StripShadowSrp = false;
            context.StripShadowLight = null;
            context.StripShadowView = Matrix4x4.identity;
            context.Projection = camera.projectionMatrix;
            context.Viewport = camera.pixelRect;
            context.Orthographic = camera.orthographic;
            context.NearClip = camera.nearClipPlane;
            context.FarClip = camera.farClipPlane;
            context.FieldOfView = camera.fieldOfView;
            context.CameraToWorld = camera.cameraToWorldMatrix;
            context.HasClipPlanes = !camera.HasCustomProjection;
            context.HasExactCullingClips = !camera.HasCustomProjection && !camera.HasCustomWorldToCamera;
            context.CanvasCopies = 1;
            context.SnapshotCulling(camera);
            ComputeFarPlaneRays(camera, context.Projection, out context.FarRay0, out context.FarRay1, out context.FarRay2, out context.FarRay3);
            context.SortLike(camera);
        }

        internal static CameraContext ContextOf(Camera camera)
        {
            var context = new CameraContext();
            FillContext(context, camera);
            return context;
        }

        /// <summary>
        /// Renders a camera with the built-in forward pipeline, as Unity orders it: OnPreCull, culling,
        /// OnPreRender, the clear, command buffers at each camera event around the opaque and the
        /// transparent draws, OnPostRender, OnRenderObject, then the image effects (OnRenderImage) and
        /// the last events. Used each frame and by Camera.Render.
        /// </summary>
        internal static void RenderCamera(Camera camera, bool automatic = false, bool restoreActive = true)
        {
            Destruction.ImmediateForbiddenDepth++;
            try { RenderCameraCore(camera, automatic, restoreActive); }
            finally { Destruction.ImmediateForbiddenDepth--; }
        }

        static void RenderCameraCore(Camera camera, bool automatic, bool restoreActive)
        {
            Unbound.Runtime.Profiling.RenderStats.BeginRender();
            var temporaries = new CameraTemporaries();
            var previousCamera = Camera.current;
            var previousActive = RenderTexture.SaveActive();
            var previousStandIn = RenderTexture.ScreenStandIn;
            var previousProjection = Immediate.Projection;
            var previousModelView = Immediate.ModelView;
            Camera.Internal_SetCurrent(camera);
            camera.UpdateVelocity();
            RenderTexture screenStandIn = null;
            uint displayFlag = 0;
            bool previousDisplayFlag = false;
            bool scriptSrgbWrite = GL.sRGBWrite;
            ulong prevCamLightMask = LightingGlobals.ActiveSceneCullingMask;
            bool swappedCamLightMask = false;
            if (!s_PinLightingSceneMask && camera != null)
            {
                ulong camLightMask = camera.EffectiveSceneCullingMask;
                if (camLightMask != prevCamLightMask)
                {
                    LightingGlobals.ActiveSceneCullingMask = camLightMask;
                    EmitLightingGlobals();
                    swappedCamLightMask = true;
                }
            }
            // The engine's own capture of the sky is not a camera the game renders: scripts get
            // no messages or events for it.
            bool messages = !camera.m_EnvironmentCapture;
            var effects = s_EmptyImageEffects;
            var opaqueEffects = s_EmptyImageEffects;
            var savedShadowState = PushShadowCameraState();
            bool prevDeferredPending = s_DeferredBuiltinItemsPending;
            var prevDeferredContext = s_DeferredBuiltinItemsContext;
            var prevDeferredCamera = s_DeferredBuiltinItemsCamera;
            try
            {
                // From the camera's first callback to its last.
                BeginCameraRendering();
                GfxStream.SyncDefaultRenderingLayer();
                // The camera's own message first, then the static event (measured:
                // tests/projects/cullinggroup; also before and after rendering).
                if (messages)
                {
                    SendToCamera(camera, m => m.OnPreCull);
                    Camera.onPreCull?.Invoke(camera);
                    // Visibility callbacks see this camera but keep the GL matrices set in pre-cull.
                    if (Compat.CameraSetupCurrentMeasured) Camera.Internal_SetCurrent(camera);
                }
                if (!camera.m_EnvironmentCapture && camera.cullingMask != 0)
                    StaticBatchingUtility.CombineSceneStaticIfNeeded();
                using var contextScope = RentContext();
                var context = CullCamera(camera, contextScope.Context);
                var path = camera.actualRenderingPath;
                bool deferred = path == RenderingPath.DeferredShading;
                bool vertexLit = path == RenderingPath.VertexLit;
                bool skipParticles = EditModeView.IsRenderingEditorCamera(camera) && !EditModeView.ShowParticles;
                bool onlyCanvasSources = true;
                for (int si = 0; si < Sources.Count; si++)
                {
                    if (Sources[si] is not CanvasSystem) { onlyCanvasSources = false; break; }
                }
                var preMode = camera.depthTextureMode;
                bool canDeferBuiltinItems = !deferred && !vertexLit && !skipParticles && onlyCanvasSources
                    && (preMode & (DepthTextureMode.DepthNormals | DepthTextureMode.MotionVectors)) == 0
                    && RenderWorldNative.HasDrawTable
                    && s_ShadowSlotCacheDepth == 0
                    && s_Queued.Count == 0
                    && Immediate.Queued.Count == 0
                    && Projector.s_Enabled.Count == 0
                    && camera.m_ReplacementShader == null
                    && !Trace.RenderDetailOn
                    && !SpriteMasking.HasActiveMasks
                    && EnsureBuiltinVisibleSlots(context);
                if (canDeferBuiltinItems)
                {
                    s_Items.Clear();
                    s_Visible.Clear();
                    s_DeferredBuiltinItemsContext = context;
                    s_DeferredBuiltinItemsCamera = camera;
                    s_DeferredBuiltinItemsPending = true;
                }
                else
                {
                    s_DeferredBuiltinItemsPending = false;
                    s_DeferredBuiltinItemsContext = null;
                    s_DeferredBuiltinItemsCamera = null;
                    CollectAndSortBuiltinItems(camera, context, vertexLit);
                }
                ForwardLights.BeginCamera(camera);
                s_CameraView = context.View;
                if (messages)
                {
                    bool preRenderRan = SendToCamera(camera, m => m.OnPreRender);
                    var onPreRender = Camera.onPreRender;
                    if (onPreRender != null)
                    {
                        onPreRender.Invoke(camera);
                        preRenderRan = true;
                    }
                    if (preRenderRan) s_CameraRenderEpoch++;
                    // A camera's render, not the engine's own captures of the environment.
                    Unbound.Runtime.NativePlugins.QueryStereoOverride(3);
                }

                // Image effects render the scene into a temporary, then each effect into the next;
                // [ImageEffectOpaque] ones run on it after the opaque objects.
                bool allowImageEffects = !EditModeView.IsRenderingEditorCamera(camera)
                    || (EditModeView.ShowPostProcessing && EditModeView.ShadingMode != 1);
                if (allowImageEffects)
                    CollectImageEffects(camera, out effects, out opaqueEffects);
                // Target buffers set from script stand for the target texture (several colors:
                // bound after the camera's setup).
                var buffers = camera.targetTexture == null ? camera.TargetBufferHandles() : null;
                var cameraTarget = camera.targetTexture ?? camera.BufferTarget;
                bool screenCamera = cameraTarget == null && buffers == null;
                // The built-in screen camera configures its display encoding while leaving the
                // script's GL.sRGBWrite value alone (tests/projects/textureformats).
                if (screenCamera && Compat.RenderingMeasured &&
                    SystemInfo.graphicsDeviceType == GraphicsDeviceType.OpenGLCore)
                {
                    displayFlag = QualitySettings.activeColorSpace == ColorSpace.Linear
                        ? GfxStream.CameraNoSrgbWrite : GfxStream.CameraGammaFramebufferSrgb;
                    scriptSrgbWrite = GL.sRGBWrite;
                    previousDisplayFlag = GfxStream.SetGlFlag(displayFlag, false);
                }
                var displayViewport = screenCamera ? ScreenDisplayViewport(camera) : context.Viewport;
                context.Viewport = displayViewport;
                int cameraPixelWidth = displayFlag != 0 ? (int)displayViewport.width : camera.scaledPixelWidth;
                int cameraPixelHeight = displayFlag != 0 ? (int)displayViewport.height : camera.scaledPixelHeight;
                if (screenCamera && ScalableBufferManager.Scaling && camera.allowDynamicResolution)
                    Unbound.Runtime.Stubs.Ignored("Camera.allowDynamicResolution", "a camera drawing to the screen renders at full size while ScalableBufferManager scales (unmeasured)");
                // Measured in cameramsaa: an explicit target supplies its samples, including HDR
                // float targets. Quality AA belongs to the screen or to the camera's HDR
                // intermediate when converting into an LDR target. Buffer bindings bypass that
                // intermediate. This also explains graphics' quality-AA single-sample LDR target.
                bool effectiveHdr = EffectiveAllowHDR(camera);
                bool hdrIntermediate = buffers == null && effectiveHdr &&
                    (cameraTarget == null || !GraphicsFormatUtility.IsHDRFormat(cameraTarget.graphicsFormat));
                bool qualitySamples = buffers == null && (cameraTarget == null || hdrIntermediate);
                int cameraSamples = qualitySamples
                    ? (camera.allowMSAA ? Math.Max(1, QualitySettings.antiAliasing) : 1)
                    : cameraTarget?.antiAliasing ?? 1;
                // A screen camera whose command buffers may read or draw into CameraTarget draws
                // into a texture that stands for the screen, copied onto the screen at the end: a
                // Blit from CameraTarget copies the camera's image (measured: tests/projects/rtdepth
                // target.screen.*). Only full-screen cameras that clear their color take it;
                // image effects keep their null destination.
                if (cameraTarget == null && buffers == null && !deferred && !camera.forceIntoRenderTexture && camera.commandBufferCount > 0
                    && effects.Count == 0 && opaqueEffects.Count == 0 && camera.rect == new Rect(0f, 0f, 1f, 1f)
                    && camera.clearFlags is CameraClearFlags.Skybox or CameraClearFlags.SolidColor)
                {
                    // Stored as the screen is, as native plugins drawing in its command buffers
                    // see it (tests/projects/nativegfx plugin.state.color0.screencamera). In a
                    // standalone player an LDR MSAA screen camera uses a multisampled screen
                    // backbuffer directly, so carry cameraSamples on the screen-ordered stand-in.
                    int standInSamples = ProjectInfo.IsStandalonePlayer && !hdrIntermediate && cameraSamples > 1
                        ? cameraSamples : 1;
                    screenStandIn = temporaries.Own(RenderTexture.GetTemporary(RenderTexture.TemporaryDescriptor(Math.Max(1, cameraPixelWidth),
                        Math.Max(1, cameraPixelHeight), 24, RenderTextureFormat.Default, RenderTextureReadWrite.Default, standInSamples), screenOrder: true));
                    cameraTarget = screenStandIn;
                    RenderTexture.ScreenStandIn = screenStandIn;
                }
                RenderTexture sceneTarget = cameraTarget;
                var viewport = displayViewport;
                if (effects.Count > 0 || opaqueEffects.Count > 0)
                {
                    // Native keeps an explicit target's precision and encoding in the effect
                    // source. Only an HDR-to-LDR camera changes its format before the effects.
                    var format = hdrIntermediate ? RenderTextureFormat.DefaultHDR
                        : cameraTarget != null ? cameraTarget.format
                        : effectiveHdr ? RenderTextureFormat.DefaultHDR : RenderTextureFormat.Default;
                    var readWrite = hdrIntermediate ? RenderTextureReadWrite.Linear
                        : cameraTarget != null ? (cameraTarget.sRGB ? RenderTextureReadWrite.sRGB : RenderTextureReadWrite.Linear)
                        : RenderTextureReadWrite.Default;
                    sceneTarget = temporaries.Own(RenderTexture.GetTemporary(Math.Max(1, cameraPixelWidth), Math.Max(1, cameraPixelHeight), 24,
                        format, readWrite, cameraSamples));
                    viewport = new Rect(0, 0, sceneTarget.width, sceneTarget.height);
                }
                // Resolve the selected camera samples before image effects. Their temporary
                // texture must not replace an explicit target's sample policy with quality AA.
                RenderTexture msaaTarget = null, resolveTarget = sceneTarget;
                bool msaaIsScreenBackbuffer = false;
                // A screen camera keeps its intermediate for the full-screen cameras after it
                // that keep the color (Depth only, Don't Clear): they render into it, with its
                // depth and samples, HDR when either camera is (measured in the Editor:
                // tests/projects/camerastack *.full.*). Any other drawing on the screen ends it.
                bool onScreen = sceneTarget == null && buffers == null;
                bool fullScreen = camera.rect == new Rect(0f, 0f, 1f, 1f);
                bool keepsColor = camera.clearFlags is CameraClearFlags.Depth or CameraClearFlags.Nothing;
                // Only the frame's own rendering stacks; Camera.Render() from a script keeps its
                // intermediate to itself, as a nested render must not end the outer camera's.
                var stack = JoinableScreenStack(automatic);
                bool joins = onScreen && fullScreen && keepsColor && !deferred && stack != null;
                // Where a Don't Clear camera's intermediate takes its depth: the camera's before it.
                ulong depthSource = stack != null ? TextureHandles.Of(stack) : 0;
                // A deferred camera takes its depth into the G-buffer's (below) before it ends it.
                bool deferredSeed = deferred && onScreen && fullScreen && camera.clearFlags == CameraClearFlags.Nothing;
                if (automatic && screenCamera && !joins && !deferredSeed) EndScreenStack();
                // The stack's first camera takes what any camera of the stack asks for.
                var needs = (Hdr: hdrIntermediate, Samples: cameraSamples);
                bool stackForceRt = camera.forceIntoRenderTexture;
                if (automatic && onScreen && fullScreen && !joins && !deferred && s_StackNeeds.TryGetValue(camera, out var group))
                {
                    needs = (hdrIntermediate || group.Hdr,
                        s_SingleSampleStacks.Contains(camera) ? 1 : Math.Max(cameraSamples, group.Samples));
                    stackForceRt |= s_ForceRtStacks.Contains(camera);
                }
                bool needStackUpgrade = joins
                    && ((hdrIntermediate && !GraphicsFormatUtility.IsHDRFormat(stack.graphicsFormat))
                        || (camera.forceIntoRenderTexture && stack.IsScreenOrder));
                if (joins && !needStackUpgrade)
                {
                    msaaTarget = stack;
                    sceneTarget = msaaTarget;
                    viewport = new Rect(0, 0, stack.width, stack.height);
                    if (stack.IsScreenOrder)
                    {
                        msaaIsScreenBackbuffer = true;
                        RenderTexture.ScreenStandIn = msaaTarget;
                    }
                }
                else if (joins)
                {
                    bool upgradeHdr = hdrIntermediate || GraphicsFormatUtility.IsHDRFormat(stack.graphicsFormat);
                    msaaTarget = RenderTexture.GetTemporary(stack.width, stack.height, 24,
                        upgradeHdr ? RenderTextureFormat.DefaultHDR : RenderTextureFormat.Default,
                        upgradeHdr ? RenderTextureReadWrite.Linear : RenderTextureReadWrite.sRGB,
                        stack.antiAliasing);
                    if (camera.clearFlags == CameraClearFlags.Nothing)
                    {
                        if (stack.IsScreenOrder) RenderTexture.ScreenStandIn = stack;
                        GfxStream.CopyDepth(depthSource, TextureHandles.Of(msaaTarget));
                        if (stack.IsScreenOrder) RenderTexture.ScreenStandIn = previousStandIn;
                    }
                    // A fallback: the plan makes a stack HDR (or non-stand-in for forceIntoRenderTexture)
                    // when any of its cameras asks, so this runs only when allowHDR or
                    // forceIntoRenderTexture changed since. The stack's own colors, not the 8-bit screen's.
                    bool wireframe = GL.wireframe;
                    if (wireframe) GfxStream.SetGlFlag(GfxStream.CameraWireframe, false);
                    if (stack.IsScreenOrder && Unbound.Runtime.GraphicsDeviceProfile.Current.ScreenTopDown)
                        Graphics.Blit(stack, msaaTarget, new Vector2(1f, -1f), new Vector2(0f, 1f));
                    else
                        Graphics.Blit(stack, msaaTarget);
                    if (wireframe) GfxStream.SetGlFlag(GfxStream.CameraWireframe, true);
                    EndScreenStack();
                    KeepScreenStack(msaaTarget);
                    sceneTarget = msaaTarget;
                    viewport = new Rect(0, 0, stack.width, stack.height);
                }
                else if (deferred)
                {
                    // Deferred: the intermediate (no MSAA, half float for an HDR camera, the
                    // default format for an LDR one) is copied to the target where the MSAA one
                    // is resolved.
                    // A partial screen camera's light buffer has its pixel size, as a forward
                    // intermediate has (measured: tests/projects/camerastack *.part.*.def.persp).
                    bool pixelSize = onScreen && !fullScreen;
                    int w = pixelSize ? Math.Max(1, cameraPixelWidth) : sceneTarget != null ? sceneTarget.ScaledWidth : Math.Max(1, Screen.width);
                    int h = pixelSize ? Math.Max(1, cameraPixelHeight) : sceneTarget != null ? sceneTarget.ScaledHeight : Math.Max(1, Screen.height);
                    msaaTarget = temporaries.Own(effectiveHdr
                        ? RenderTexture.GetTemporary(w, h, 0, RenderTextureFormat.ARGBHalf, RenderTextureReadWrite.Linear)
                        : RenderTexture.GetTemporary(w, h, 0, RenderTextureFormat.Default, RenderTextureReadWrite.Default));
                    sceneTarget = msaaTarget;
                    viewport = new Rect(0, 0, w, h);
                }
                else if (buffers == null
                    && ((needs.Hdr && (sceneTarget == null || !GraphicsFormatUtility.IsHDRFormat(sceneTarget.graphicsFormat)))
                        || (needs.Samples > 1 && (fullScreen || onScreen)
                            && (sceneTarget == null || sceneTarget.antiAliasing != needs.Samples))
                        || (camera.forceIntoRenderTexture && sceneTarget == null)))
                {
                    // Native renders HDR at the camera's pixel size, even for a partial rect,
                    // then stretches the resolve across an explicit target. Buffer bindings
                    // bypass this path. The intermediate is needed at one sample too: LDR
                    // blending would clamp each HDR layer before it reaches the next layer.
                    // A partial screen camera's samples too (its edges are antialiased in the Editor).
                    bool pixelSize = needs.Hdr || (onScreen && !fullScreen);
                    int w = pixelSize ? Math.Max(1, cameraPixelWidth) : sceneTarget != null ? sceneTarget.ScaledWidth : Math.Max(1, Screen.width);
                    int h = pixelSize ? Math.Max(1, cameraPixelHeight) : sceneTarget != null ? sceneTarget.ScaledHeight : Math.Max(1, Screen.height);
                    // The HDR intermediate can also reduce explicit target samples to one when
                    // quality AA or allowMSAA is off. Resolve before LDR quantization, including
                    // alpha; quantizing each sample first loses a byte at partial coverage.
                    var format = needs.Hdr ? RenderTextureFormat.DefaultHDR : sceneTarget != null ? sceneTarget.format : RenderTextureFormat.Default;
                    var readWrite = !needs.Hdr && (sceneTarget == null || sceneTarget.sRGB) ? RenderTextureReadWrite.sRGB : RenderTextureReadWrite.Linear;
                    // In a standalone player, a full-screen forward LDR screen camera with quality
                    // MSAA renders directly to a multisampled swapchain backbuffer (not a flipped
                    // RenderTexture): _ProjectionParams.x stays +1 and RenderTexture.active stays
                    // null, matching Unity 6000.0.71f1 macOS Metal standalone players (Editor Game
                    // View / batchmode stays a regular intermediate RT as measured in
                    // tests/projects/cameramsaa). Partial-rect cameras keep a regular intermediate
                    // RT so RenderTexture.ScreenStandIn always preserves its full-screen invariant.
                    bool screenBackbufferMsaa = ProjectInfo.IsStandalonePlayer
                        && onScreen && fullScreen && !needs.Hdr && !stackForceRt
                        && needs.Samples > 1 && screenStandIn == null;
                    msaaTarget = screenBackbufferMsaa
                        ? RenderTexture.GetTemporary(RenderTexture.TemporaryDescriptor(w, h, 24, format, readWrite, needs.Samples), screenOrder: true)
                        : RenderTexture.GetTemporary(w, h, 24, format, readWrite, needs.Samples);
                    if (screenBackbufferMsaa)
                    {
                        msaaIsScreenBackbuffer = true;
                        RenderTexture.ScreenStandIn = msaaTarget;
                    }
                    // A full-screen one is the screen's stack (above) until another camera draws.
                    if (automatic && onScreen && fullScreen) KeepScreenStack(msaaTarget);
                    else temporaries.Own(msaaTarget);
                    sceneTarget = msaaTarget;
                    viewport = new Rect(0, 0, w, h);
                    // Don't Clear: a full-screen screen intermediate starts with the depth of the
                    // screen or of the stack before it; every other one starts with cleared depth,
                    // never a pooled temporary's (measured: a partial screen camera, and explicit
                    // full-rect HDR-to-byte targets, tests/projects/cameraexplicitdepth, whose
                    // resolve keeps the owned target's depth). Explicit targets with image effects
                    // follow the same rule unmeasured (docs/COMPATIBILITY_GAPS.md).
                    if (camera.clearFlags == CameraClearFlags.Nothing && onScreen && fullScreen)
                        GfxStream.CopyDepth(depthSource, TextureHandles.Of(msaaTarget));
                    else if (camera.clearFlags == CameraClearFlags.Nothing)
                    {
                        GfxStream.SetTarget(TextureHandles.Of(msaaTarget));
                        GfxStream.Viewport(viewport);
                        GfxStream.Clear((byte)(GfxStream.ClearDepth | GfxStream.ClearStencil), Color.black);
                    }
                }
                // With no color clear, Native seeds the HDR intermediate from the existing
                // explicit target before blending. A pooled temporary's old color is unrelated.
                if (!deferred && hdrIntermediate && sceneTarget != cameraTarget && cameraTarget != null
                    && camera.clearFlags is CameraClearFlags.Depth or CameraClearFlags.Nothing)
                    SeedFromTarget(cameraTarget, sceneTarget);
                // On the screen the intermediate starts as the screen under the camera's rect:
                // Depth only and Don't Clear keep the color earlier cameras drew there.
                else if (!deferred && msaaTarget != null && !joins && resolveTarget == null && keepsColor)
                    SeedFromScreen(msaaTarget, displayViewport, !fullScreen, msaaIsScreenBackbuffer ? previousStandIn : RenderTexture.ScreenStandIn);
                int width = (int)viewport.width, height = (int)viewport.height;
                // The camera's textures, as the camera asks and as directional shadows need
                // (measured: tests/projects/builtinrp events.*): depth, then depth and normals.
                var mode = camera.depthTextureMode;
                bool motion = (mode & DepthTextureMode.MotionVectors) != 0;
                // Deferred shading takes its depth texture from the G-buffer and draws the shadows
                // after it; the Vertex Lit path has no shadows.
                if (!deferred && ((mode & (DepthTextureMode.Depth | DepthTextureMode.MotionVectors)) != 0 || (!vertexLit && NeedsShadowDepth(context))))
                    CameraDepth(context, width, height, camera);
                if ((mode & DepthTextureMode.DepthNormals) != 0)
                {
                    EnsureBuiltinItemsMaterialized();
                    RenderDepthNormals(camera, context, width, height);
                }
                if (!deferred && !vertexLit) RenderShadows(camera, context, width, height);
                ulong target = sceneTarget != null ? TextureHandles.Of(sceneTarget) : 0;
                RenderTexture.SetActiveQuietly(sceneTarget);
                camera.m_Rendering = true;
                camera.m_RenderingInto = sceneTarget;
                Immediate.Projection = context.Projection;
                Immediate.ModelView = context.View;
                SetupCamera(target, viewport, deferred ? CameraClearFlags.Nothing : camera.clearFlags, camera.backgroundColor, context.View, context.Projection, Camera.CubeFaceInvertFlag(camera, context.View), clipContext: context);
                if (buffers is { } b && sceneTarget == cameraTarget && (b.Colors.Length > 1 || b.Depth != 0))
                {
                    GfxStream.SetTargets(b.Colors, b.Depth);
                    GfxStream.Viewport(viewport);
                    if (camera.clearFlags is CameraClearFlags.Skybox or CameraClearFlags.SolidColor)
                        GfxStream.Clear((byte)(GfxStream.ClearColor | GfxStream.ClearDepth | GfxStream.ClearStencil),
                            QualitySettings.activeColorSpace == ColorSpace.Linear ? camera.backgroundColor.linear : camera.backgroundColor);
                    else if (camera.clearFlags == CameraClearFlags.Depth)
                        GfxStream.Clear((byte)(GfxStream.ClearDepth | GfxStream.ClearStencil), Color.black);
                }
                int transparent = 0;
                if (!s_DeferredBuiltinItemsPending)
                {
                    while (transparent < s_Items.Count && s_Items[transparent].Queue <= 2500) transparent++;
                }
                int forwardOpaque = 0;
                bool ownTargetDepth = false;
                ulong depthAttachment = 0;
                if (deferred)
                {
                    // An LDR camera drawing into a target with a depth buffer draws its G-buffer
                    // with the target's own depth and stencil, as Unity's does; the passes sample
                    // a copy (measured: tests/projects/builtinfx deferredDontClear.*: an LDR
                    // camera that clears nothing finds the marks of the target's last render,
                    // whatever another camera renders into another target between). Unmeasured, the
                    // G-buffer's own depth instead: image effects (an intermediate of their own),
                    // target buffers set from script, a target depth without stencil (16-bit) or
                    // with samples (the G-buffer has one).
                    ownTargetDepth = !onScreen && buffers == null && effects.Count == 0 && opaqueEffects.Count == 0
                        && DrawsWithTargetDepth(effectiveHdr, cameraTarget, width, height);
                    var gbufferDepth = Temporary(new RenderTextureDescriptor(width, height, GraphicsFormat.None, GraphicsFormat.D24_UNorm_S8_UInt));
                    depthAttachment = TextureHandles.Of(ownTargetDepth ? cameraTarget : gbufferDepth);
                    // Don't Clear on the screen: the G-buffer's depth as an intermediate's (above),
                    // over a cleared stencil (a pooled buffer may hold another camera's G-buffer
                    // marks, which the lights test).
                    if (deferredSeed)
                    {
                        GfxStream.SetTarget(TextureHandles.Of(gbufferDepth));
                        GfxStream.Viewport(viewport);
                        GfxStream.Clear((byte)(GfxStream.ClearDepth | GfxStream.ClearStencil), Color.black);
                        bool stackScreenOrder = stack != null && stack.IsScreenOrder;
                        if (stackScreenOrder) RenderTexture.ScreenStandIn = stack;
                        GfxStream.CopyDepth(depthSource, TextureHandles.Of(gbufferDepth));
                        if (stackScreenOrder) RenderTexture.ScreenStandIn = previousStandIn;
                    }
                    // Don't Clear: an HDR camera's G-buffer depth starts without marks (measured:
                    // tests/projects/builtinfx deferredDontClear.hdr), as does one without a target
                    // depth of its own; an LDR one keeps its target's.
                    else if (!ownTargetDepth && camera.clearFlags == CameraClearFlags.Nothing)
                    {
                        GfxStream.SetTarget(TextureHandles.Of(gbufferDepth));
                        GfxStream.Viewport(viewport);
                        GfxStream.Clear((byte)(GfxStream.ClearDepth | GfxStream.ClearStencil), Color.black);
                    }
                    if (deferredSeed && automatic) EndScreenStack();
                    // Depth only and Don't Clear: the light buffer starts as what is under the
                    // camera, as a forward intermediate does (measured on the screen: a perspective
                    // deferred camera in a stack, tests/projects/camerastack *.def.persp).
                    if (keepsColor) SeedLightBuffer(camera, onScreen, cameraTarget, sceneTarget, !fullScreen);
                    forwardOpaque = RenderDeferredOpaque(camera, context, sceneTarget, gbufferDepth, depthAttachment, viewport, transparent);
                }
                // The forward opaque objects (in deferred, those without a Deferred pass; their
                // events only when there are some).
                if (!deferred || forwardOpaque < transparent)
                {
                    RunEvent(camera, CameraEvent.BeforeForwardOpaque, sceneTarget);
                    if (!(!deferred && !vertexLit && context.BuiltinVisibleCount >= 0
                        && TryDrawBuiltinForwardRangeNative(camera, context, context.BuiltinVisibleSlots, context.BuiltinVisibleCount, int.MinValue, 2500, s_ScreenShadows)))
                    {
                        if (s_DeferredBuiltinItemsPending)
                        {
                            EnsureBuiltinItemsMaterialized();
                            transparent = 0;
                            while (transparent < s_Items.Count && s_Items[transparent].Queue <= 2500) transparent++;
                        }
                        EmitItems(forwardOpaque, transparent, !deferred && !vertexLit
                            ? RenderDispatchContext.BuiltinForwardOpaque : RenderDispatchContext.Unknown);
                    }
                    RunEvent(camera, CameraEvent.AfterForwardOpaque, sceneTarget);
                }
                // The sky's events come with the sky alone (measured: none with a solid color or
                // without a skybox material).
                bool sky = camera.clearFlags == CameraClearFlags.Skybox && Skybox.Of(camera) != null;
                if (sky) RunEvent(camera, CameraEvent.BeforeSkybox, sceneTarget);
                if (sky) DrawSkybox(camera);
                CameraPlanes?.Invoke(camera, false);
                if (sky) RunEvent(camera, CameraEvent.AfterSkybox, sceneTarget);
                // Motion vectors after the sky, before the opaque image effects (measured).
                if (motion)
                {
                    if (s_DeferredBuiltinItemsPending)
                    {
                        EnsureBuiltinItemsMaterialized();
                        transparent = 0;
                        while (transparent < s_Items.Count && s_Items[transparent].Queue <= 2500) transparent++;
                    }
                    RenderMotionVectors(camera, context, width, height, transparent, automatic);
                }
                RunEvent(camera, CameraEvent.BeforeImageEffectsOpaque, sceneTarget);
                if (opaqueEffects.Count > 0) RunOpaqueImageEffects(opaqueEffects, sceneTarget, ref temporaries);
                RunEvent(camera, CameraEvent.AfterImageEffectsOpaque, sceneTarget);
                bool unjitterTransparent = !camera.useJitteredProjectionMatrixForTransparentRendering && !camera.m_CubeFaceCamera;
                Matrix4x4 transparentProj = unjitterTransparent ? camera.nonJitteredProjectionMatrix : context.Projection;
                bool swapTransparentProj = unjitterTransparent && transparentProj != context.Projection;
                uint transparentCamFlags = swapTransparentProj ? Camera.CubeFaceInvertFlag(camera, context.View) : 0u;
                if (swapTransparentProj)
                {
                    Immediate.Projection = transparentProj;
                    GfxStream.Camera(context.View, transparentProj, transparentCamFlags | GfxStream.CameraProperties,
                        context.HasClipPlanes ? context.NearClip : 0f, context.HasClipPlanes ? context.FarClip : 0f, context.HasClipPlanes);
                }
                try
                {
                    RunEvent(camera, CameraEvent.BeforeForwardAlpha, sceneTarget);
                    // Built-in Forward RP does not support transparent-queue renderers (> GeometryLast)
                    // receiving real-time shadows; they do not populate _CameraDepthTexture.
                    if (!(!deferred && !vertexLit && context.BuiltinVisibleCount >= 0
                        && TryDrawBuiltinForwardRangeNative(camera, context, context.BuiltinVisibleSlots, context.BuiltinVisibleCount, (int)RenderQueue.GeometryLast + 1, int.MaxValue, false)))
                    {
                        if (s_DeferredBuiltinItemsPending)
                        {
                            EnsureBuiltinItemsMaterialized();
                            transparent = 0;
                            while (transparent < s_Items.Count && s_Items[transparent].Queue <= 2500) transparent++;
                        }
                        EmitItems(transparent, s_Items.Count);
                    }
                    CameraPlanes?.Invoke(camera, true);
                    RunEvent(camera, CameraEvent.AfterForwardAlpha, sceneTarget);
                }
                finally
                {
                    if (swapTransparentProj)
                    {
                        Immediate.Projection = context.Projection;
                        GfxStream.Camera(context.View, context.Projection, transparentCamFlags | GfxStream.CameraProperties,
                            context.HasClipPlanes ? context.NearClip : 0f, context.HasClipPlanes ? context.FarClip : 0f, context.HasClipPlanes);
                    }
                }
                // OnPostRender (the message, then Camera.onPostRender), the halos and lens flares
                // between their events, then OnRenderObject (measured: tests/projects/builtinrp
                // events.*.orderWithMessages, tests/projects/flares o.*).
                if (messages)
                {
                    Unbound.Runtime.NativePlugins.QueryStereoOverride(1);
                    SendToCamera(camera, m => m.OnPostRender);
                    Camera.onPostRender?.Invoke(camera);
                    Unbound.Runtime.NativePlugins.QueryStereoOverride(1);
                }
                RunEvent(camera, CameraEvent.BeforeHaloAndLensFlares, sceneTarget);
                if (!EditModeView.IsRenderingEditorCamera(camera) || EditModeView.ShowFlares)
                {
                    ulong haloTarget = sceneTarget != null ? TextureHandles.Of(sceneTarget) : 0;
                    if (GfxStream.Current.Color != haloTarget)
                    {
                        GfxStream.SetTarget(haloTarget);
                        GfxStream.Viewport(viewport);
                    }
                    Halos.Render(camera, context.View, context.Projection, viewport);
                }
                RunEvent(camera, CameraEvent.AfterHaloAndLensFlares, sceneTarget);
                if (messages) SendToAll(m => m.OnRenderObject);
                void ResolveIntermediate()
                {
                    if (msaaTarget == null) return;
                    bool wasScreenBackbuffer = msaaIsScreenBackbuffer;
                    if (wasScreenBackbuffer)
                    {
                        RenderTexture.ScreenStandIn = previousStandIn;
                        msaaIsScreenBackbuffer = false;
                    }
                    // The resolve is the device's, not a draw: GL.wireframe leaves it alone.
                    bool wireframe = GL.wireframe;
                    if (wireframe) GfxStream.SetGlFlag(GfxStream.CameraWireframe, false);
                    bool partial = camera.rect != new Rect(0f, 0f, 1f, 1f);
                    // A full-screen camera can become partial in OnPostRender. Draw to the
                    // display so the earlier color outside the new viewport is preserved.
                    if (partial && displayFlag != 0 && screenStandIn != null && resolveTarget == screenStandIn)
                    {
                        RenderTexture.ScreenStandIn = null;
                        cameraTarget = resolveTarget = null;
                    }
                    bool topDownResolve = wasScreenBackbuffer && Unbound.Runtime.GraphicsDeviceProfile.Current.ScreenTopDown;
                    // An explicit target takes the stretched resolve (above); on the screen a
                    // partial camera only covers its presentation rect (tests/projects/textureformats).
                    if (resolveTarget == null && partial)
                    {
                        var presentation = displayFlag != 0 ? ScreenDisplayViewport(camera) : displayViewport;
                        if (presentation.width > 0f && presentation.height > 0f)
                            Immediate.BlitInto(msaaTarget, null, presentation,
                                topDownResolve ? new Vector2(1f, -1f) : Vector2.one,
                                topDownResolve ? new Vector2(0f, 1f) : Vector2.zero);
                    }
                    else if (topDownResolve)
                        Graphics.Blit(msaaTarget, resolveTarget, new Vector2(1f, -1f), new Vector2(0f, 1f));
                    else
                        Graphics.Blit(msaaTarget, resolveTarget);
                    if (resolveTarget == null && fullScreen && (displayFlag == 0 || !partial))
                    {
                        // The full-screen resolve leaves the screen without depth: a later camera
                        // that draws on the screen itself sees none (measured, the Editor).
                        GfxStream.SetTarget(0);
                        GfxStream.Viewport(new Rect(0, 0, Math.Max(1, Screen.width), Math.Max(1, Screen.height)));
                        GfxStream.Clear((byte)(GfxStream.ClearDepth | GfxStream.ClearStencil), Color.black);
                        // What draws on the screen after this ends the stack.
                        if (msaaTarget == s_ScreenStack) MarkScreenStackResolved();
                    }
                    if (wireframe) GfxStream.SetGlFlag(GfxStream.CameraWireframe, true);
                    if (msaaTarget != s_ScreenStack) RenderTexture.ReleaseTemporary(msaaTarget);
                    sceneTarget = resolveTarget;
                    msaaTarget = null;
                }
                // Without image effects the late events still draw into the scene's MSAA buffer,
                // with its depth intact. Resolve only after those draws (resources commands probe).
                if (deferred || effects.Count > 0 || opaqueEffects.Count > 0) ResolveIntermediate();
                RunEvent(camera, CameraEvent.BeforeImageEffects, sceneTarget);
                if (effects.Count > 0) RunImageEffects(effects, sceneTarget, cameraTarget, hdrIntermediate, ref temporaries);
                else if (opaqueEffects.Count > 0)
                {
                    // Only opaque effects: the scene goes to the camera's target as it is.
                    Graphics.Blit(sceneTarget, cameraTarget);
                    RenderTexture.ReleaseTemporary(sceneTarget);
                }
                // A single-sample HDR intermediate is resolved before the late events: they see
                // the camera's target (measured: tests/projects/rtdepth target.*.hdr.AfterEverything).
                if (hdrIntermediate && (cameraSamples == 1 || msaaTarget?.antiAliasing == 1)) ResolveIntermediate();
                var lateTarget = msaaTarget != null ? sceneTarget : cameraTarget;
                RunEvent(camera, CameraEvent.AfterImageEffects, lateTarget);
                RunEvent(camera, CameraEvent.AfterEverything, lateTarget);
                if ((automatic && onScreen && Gizmos.GameViewEnabled) || (EditModeView.IsRenderingEditorCamera(camera) && !s_SuppressEditOverlay))
                {
                    var savedGizmoState = GfxStream.Current;
                    GfxStream.SetTarget(lateTarget != null ? TextureHandles.Of(lateTarget) : 0);
                    GfxStream.Camera(context.View, context.Projection, Camera.CubeFaceInvertFlag(camera, context.View));
                    GfxStream.Viewport(viewport);
                    if (EditModeView.IsRenderingEditorCamera(camera))
                    {
                        bool prevOverlayWire = GL.wireframe;
                        GL.wireframe = false;
                        try { EditModeView.DrawOverlay(camera); }
                        finally { GL.wireframe = prevOverlayWire; }
                    }
                    else
                        Gizmos.Render(camera);
                    GfxStream.Restore(savedGizmoState);
                }
                ResolveIntermediate();
                if (screenStandIn != null && cameraTarget == screenStandIn)
                {
                    // Presenting the stand-in is a copy, not a draw: GL.wireframe leaves it alone.
                    RenderTexture.ScreenStandIn = previousStandIn;
                    bool wireframe = GL.wireframe;
                    if (wireframe) GfxStream.SetGlFlag(GfxStream.CameraWireframe, false);
                    // Stored as the screen is, it is presented row for row (sampled from its
                    // bottom up where both are stored top-down).
                    bool topDown = Unbound.Runtime.GraphicsDeviceProfile.Current.ScreenTopDown;
                    Graphics.Blit(screenStandIn, (RenderTexture)null, new Vector2(1f, topDown ? -1f : 1f), new Vector2(0f, topDown ? 1f : 0f));
                    if (wireframe) GfxStream.SetGlFlag(GfxStream.CameraWireframe, true);
                }
                // What the player loop rendered is the next render's previous view (measured:
                // Camera.Render leaves it).
                if (automatic)
                {
                    camera.KeepViewProjection();
                    if (motion) s_MotionRendered = true;
                }
            }
            finally
            {
                ReturnImageEffectList(effects);
                ReturnImageEffectList(opaqueEffects);
                if (displayFlag != 0 && scriptSrgbWrite == GL.sRGBWrite)
                {
                    bool beforeRestore = GfxStream.SetGlFlag(displayFlag, previousDisplayFlag);
                    if (beforeRestore != previousDisplayFlag) GfxStream.RebindTarget();
                }
                if (swappedCamLightMask)
                {
                    LightingGlobals.ActiveSceneCullingMask = prevCamLightMask;
                    EmitLightingGlobals();
                }
                EndCameraRendering();
                camera.m_Rendering = false;
                camera.m_RenderingInto = null;
                RenderTexture.ScreenStandIn = previousStandIn;
                if (screenStandIn != null) RenderTexture.ReleaseTemporary(screenStandIn);
                ReleaseShadowTemporaries();
                PopShadowCameraState(savedShadowState);
                s_DeferredBuiltinItemsPending = prevDeferredPending;
                s_DeferredBuiltinItemsContext = prevDeferredContext;
                s_DeferredBuiltinItemsCamera = prevDeferredCamera;
                CommandBuffer.ReleaseNamedTemporaries();
                Camera.Internal_SetCurrent(previousCamera);
                // RenderDontRestore leaves the camera's target active (measured).
                if (restoreActive) RenderTexture.RestoreActive(previousActive);
                else RenderTexture.SetActiveQuietly(camera.targetTexture ?? camera.BufferTarget);
                // Camera.Render gives GL's matrices back; the frame's own camera rendering leaves
                // its last camera's until the frame ends, so end-of-frame callbacks draw with them
                // (Unity 6000.0.71f1 windowed Editor, OpenGL Core and Vulkan:
                // tests/projects/framestate matrices.aftercamera, matrices.endofframe).
                if (!automatic)
                {
                    Immediate.Projection = previousProjection;
                    Immediate.ModelView = previousModelView;
                }
                temporaries.Dispose();
            }
        }

        static readonly Stack<List<(MonoBehaviour Script, ScriptMessages Messages)>> s_ImageEffectListPool =
            new Stack<List<(MonoBehaviour Script, ScriptMessages Messages)>>(4);

        static List<(MonoBehaviour Script, ScriptMessages Messages)> RentImageEffectList() =>
            s_ImageEffectListPool.Count > 0
                ? s_ImageEffectListPool.Pop()
                : new List<(MonoBehaviour Script, ScriptMessages Messages)>(4);

        static void ReturnImageEffectList(List<(MonoBehaviour Script, ScriptMessages Messages)> list)
        {
            if (list == null || ReferenceEquals(list, s_EmptyImageEffects)) return;
            list.Clear();
            if (s_ImageEffectListPool.Count < 8)
                s_ImageEffectListPool.Push(list);
        }

        static bool HasAnyImageEffect(Camera camera)
        {
            var components = camera.m_GameObject.m_Components;
            for (int i = 0; i < components.Count; i++)
            {
                if (components[i] is MonoBehaviour script && script.IsActiveAndEnabledNoThrow
                    && ScriptMessages.For(script.GetType()).OnRenderImage != null)
                    return true;
            }
            return false;
        }

        /// <summary>The camera's OnRenderImage scripts, in component order, split into normal and
        /// [ImageEffectOpaque] lists without allocating when none are attached.</summary>
        static void CollectImageEffects(Camera camera,
            out List<(MonoBehaviour Script, ScriptMessages Messages)> effects,
            out List<(MonoBehaviour Script, ScriptMessages Messages)> opaqueEffects)
        {
            effects = s_EmptyImageEffects;
            opaqueEffects = s_EmptyImageEffects;
            var components = camera.m_GameObject.m_Components;
            for (int i = 0; i < components.Count; i++)
            {
                if (components[i] is MonoBehaviour script && script.IsActiveAndEnabledNoThrow)
                {
                    var messages = ScriptMessages.For(script.GetType());
                    if (messages.OnRenderImage == null) continue;
                    if (messages.OpaqueImageEffect)
                    {
                        if (ReferenceEquals(opaqueEffects, s_EmptyImageEffects))
                            opaqueEffects = RentImageEffectList();
                        opaqueEffects.Add((script, messages));
                    }
                    else
                    {
                        if (ReferenceEquals(effects, s_EmptyImageEffects))
                            effects = RentImageEffectList();
                        effects.Add((script, messages));
                    }
                }
            }
        }

        /// <summary>[ImageEffectOpaque] effects: the opaque image is copied out, goes through the
        /// effects, and the last one writes it back into the scene's target, whose depth the
        /// transparent objects then test against (measured: tests/projects/builtinrp
        /// effect_opaque, the transparent sphere drawn over the inverted image).</summary>
        static void RunOpaqueImageEffects(List<(MonoBehaviour Script, ScriptMessages Messages)> effects, RenderTexture scene, ref CameraTemporaries temporaries)
        {
            var saved = GfxStream.Current;
            var descriptor = scene.descriptor;
            descriptor.depthBufferBits = 0;
            descriptor.msaaSamples = 1;
            var source = temporaries.Own(RenderTexture.GetTemporary(descriptor));
            Graphics.Blit(scene, source);
            for (int i = 0; i < effects.Count; i++)
            {
                bool last = i == effects.Count - 1;
                var destination = last ? scene : temporaries.Own(RenderTexture.GetTemporary(descriptor));
                RenderTexture.active = destination;
                try { effects[i].Messages.OnRenderImage(effects[i].Script, source, destination); }
                catch (Exception e) { Debug.LogException(e, effects[i].Script); }
                RenderTexture.ReleaseTemporary(source);
                source = destination;
            }
            GfxStream.Restore(saved);
            RenderTexture.SetActiveQuietly(scene);
        }

        static void RunImageEffects(List<(MonoBehaviour Script, ScriptMessages Messages)> effects, RenderTexture scene, RenderTexture cameraTarget, bool hdrIntermediate, ref CameraTemporaries temporaries)
        {
            var source = scene;
            for (int i = 0; i < effects.Count; i++)
            {
                bool last = i == effects.Count - 1;
                // Native's first effect uses a default-format temporary unless the camera
                // already converts HDR to LDR. Once an effect has supplied that temporary,
                // the last effect in a chain writes directly to the camera target.
                bool direct = last && (i > 0 || cameraTarget == null || hdrIntermediate);
                var destination = direct ? cameraTarget : temporaries.Own(RenderTexture.GetTemporary(source.width, source.height, 0,
                    GraphicsFormatUtility.IsHDRFormat(source.graphicsFormat)
                        ? RenderTextureFormat.DefaultHDR : RenderTextureFormat.Default));
                if (destination != null) destination.Create();
                RenderTexture.active = source;
                try { effects[i].Messages.OnRenderImage(effects[i].Script, source, destination); }
                catch (Exception e) { Debug.LogException(e, effects[i].Script); }
                RenderTexture.ReleaseTemporary(source);
                source = destination;
                if (last && !direct)
                {
                    Graphics.Blit(destination, cameraTarget);
                    RenderTexture.ReleaseTemporary(destination);
                }
            }
        }

        static bool SendToCamera(Camera camera, Func<ScriptMessages, Action<MonoBehaviour>> message)
        {
            // Rendering callbacks cannot remove components immediately. Additions participate
            // in this same message pass (destroyphases' manual-camera addition control).
            bool invoked = false;
            var components = camera.m_GameObject.m_Components;
            for (int i = 0; i < components.Count; i++)
                if (components[i] is MonoBehaviour script && SendMessage(script, message))
                    invoked = true;
            return invoked;
        }

        /// <summary>A message every active script with it receives (OnRenderObject).</summary>
        static void SendToAll(Func<ScriptMessages, Action<MonoBehaviour>> message)
        {
            var components = Lifecycle.RenderObjectBehaviours;
            int count = components.Count;
            if (count == 0) return;
            var scripts = ArrayPool<MonoBehaviour>.Shared.Rent(count);
            int length = 0;
            for (int i = 0; i < count; i++)
                if (components[i] is MonoBehaviour script && script.IsActiveAndEnabledNoThrow)
                    scripts[length++] = script;
            try
            {
                for (int i = 0; i < length; i++)
                {
                    var script = scripts[i];
                    SendMessage(script, message);
                }
            }
            finally
            {
                Array.Clear(scripts, 0, length);
                ArrayPool<MonoBehaviour>.Shared.Return(scripts);
            }
        }

        static bool SendMessage(MonoBehaviour script, Func<ScriptMessages, Action<MonoBehaviour>> message)
        {
            if (!script.IsActiveAndEnabledNoThrow) return false;
            var action = message(ScriptMessages.For(script.GetType()));
            if (action == null) return false;
            try { action(script); }
            catch (Exception e) { Debug.LogException(e, script); }
            return true;
        }

        /// <summary>The command buffers at a camera event; the camera's target and matrices are set
        /// again after them.</summary>
        static void RunEvent(Camera camera, CameraEvent evt, RenderTexture target)
        {
            var buffers = camera.CommandBuffersAt(evt);
            if (buffers == null || buffers.Count == 0) return;
            var saved = GfxStream.Current;
            // An earlier blit can leave another destination active. Event commands start on
            // this event's camera target.
            ulong handle = target != null ? TextureHandles.Of(target) : 0;
            if (saved.Color != handle) GfxStream.SetTarget(handle);
            int count = buffers.Count;
            var snapshot = ArrayPool<CommandBuffer>.Shared.Rent(count);
            for (int i = 0; i < count; i++) snapshot[i] = buffers[i];
            try
            {
                for (int i = 0; i < count; i++)
                {
                    var buffer = snapshot[i];
                    var context = CommandBuffer.Context.Rent(
                        camera, target,
                        screen: camera.targetTexture == null && camera.BufferTarget == null,
                        depth: s_CameraDepth,
                        depthNormals: s_CameraDepthNormals,
                        resolvedDepth: s_CameraResolvedDepth,
                        reflections: s_CameraReflections,
                        motionVectors: s_CameraMotionVectors,
                        gbuffer0: s_GBuffer0,
                        gbuffer1: s_GBuffer1,
                        gbuffer2: s_GBuffer2,
                        gbuffer3: s_GBuffer3,
                        gbuffer4: s_GBuffer4);
                    try { buffer.ExecuteIn(context); }
                    catch (Exception e) { Debug.LogException(e); }
                    finally { CommandBuffer.Context.Return(context); }
                }
            }
            finally
            {
                Array.Clear(snapshot, 0, count);
                ArrayPool<CommandBuffer>.Shared.Return(snapshot);
            }
            GfxStream.Restore(saved);
            RenderTexture.SetActiveQuietly(target);
        }

        /// <summary>Meshes queued with Graphics.DrawMesh that the camera draws: lit and shadowed as
        /// their settings say (ShadowsOnly ones only cast). A RenderParams draw with world bounds
        /// is culled by them, with the renderers' frustum test, and sorted by their centre; it
        /// still casts shadows as other queued draws do.</summary>
        static void CollectQueued(CameraContext camera, List<DrawItem> into)
        {
            int mask = camera.CullingMask;
            var culling = camera.Projection * camera.View;
            s_Queued.Clear();
            foreach (var q in Immediate.Queued)
            {
                if (q.Camera != null && q.Camera != camera.Camera) continue;
                if ((mask & (1 << q.Layer)) == 0) continue;
                bool seen = q.WorldBounds is not Bounds world || InFrustum(culling, world, allowEmpty: !q.StrictWorldBounds);
                if (ProceduralMeshes.IsIndirectQuads(q))
                {
                    if (seen && q.Lighting.Cast != ShadowCastingMode.ShadowsOnly) ProceduralMeshes.RefusesIndirect(MeshTopology.Quads);
                    continue;
                }
                var item = QueuedItem(camera, q);
                s_Queued.Add(item);
                if (seen && item.Lighting.Cast != ShadowCastingMode.ShadowsOnly) into.Add(item);
            }
            // A mesh queued for one camera is drawn by its next render only (measured:
            // tests/projects/graphics, a second Camera.Render the same frame draws none).
            Immediate.TakeCameraDraws(camera.Camera);
        }

        /// <summary>A Graphics.DrawMesh / RenderMesh draw as a camera draws it: sorted by the
        /// centre of its world bounds (set ones, else its mesh's through its matrix).</summary>
        internal static DrawItem QueuedItem(CameraContext camera, in Immediate.QueuedMesh q)
        {
            var bounds = WorldBounds(q.Mesh.bounds, q.Matrix);
            int submesh = Math.Min(q.Submesh, Math.Max(0, q.Mesh.subMeshCount - 1));
            Unbound.Runtime.Profiling.RenderStats.MeasureMesh(q.Mesh, submesh, q.Setup, out long tris, out long verts);
            return new DrawItem
            {
                Mesh = q.Mesh.Sync(),
                Submesh = submesh,
                Triangles = tris,
                Vertices = verts,
                Material = q.Material,
                Model = q.Matrix,
                Color = Color.white,
                Queue = q.Material.QueueForDraw(),
                Distance = Distance(camera, (q.WorldBounds ?? bounds).center),
                Sequence = s_Sequence++,
                Properties = q.Properties,
                Setup = q.Setup,
                Lighting = q.Lighting ?? ImmediateLighting.Default,
                Bounds = bounds,
                CullBounds = q.WorldBounds ?? bounds,
                Layer = q.Layer,
                RenderingLayerMask = q.RenderingLayerMask,
                RendererPriority = q.RendererPriority,
                MotionVectorMode = q.MotionVectorMode,
                PrevObjectToWorld = q.PrevObjectToWorld,
            };
        }

        /// <summary>Local bounds through a matrix, as world-aligned bounds.</summary>
        internal static Bounds WorldBounds(Bounds local, Matrix4x4 m)
        {
            var center = m.MultiplyPoint(local.center);
            var e = local.extents;
            var x = new Vector3(Mathf.Abs(m.m00), Mathf.Abs(m.m10), Mathf.Abs(m.m20)) * e.x;
            var y = new Vector3(Mathf.Abs(m.m01), Mathf.Abs(m.m11), Mathf.Abs(m.m21)) * e.y;
            var z = new Vector3(Mathf.Abs(m.m02), Mathf.Abs(m.m12), Mathf.Abs(m.m22)) * e.z;
            return new Bounds(center, 2f * (x + y + z));
        }

        /// <summary>The stack a full-screen camera that keeps the color renders into: the kept one,
        /// for the frame's rendering (<paramref name="automatic"/>), when nothing drew on the screen
        /// since its resolve.</summary>
        internal static RenderTexture JoinableScreenStack(bool automatic) =>
            automatic && GfxStream.ScreenWrites == s_StackScreenMark ? s_ScreenStack : null;

        /// <summary>The kept stack was resolved onto the screen just now.</summary>
        internal static void MarkScreenStackResolved() => s_StackScreenMark = GfxStream.ScreenWrites;

        internal static void KeepScreenStack(RenderTexture texture)
        {
            s_ScreenStack = texture;
            s_ScreenStackLease = texture.m_PoolLease;
            s_StackScreenMark = -1;
        }

        /// <summary>The screen's stacks: a full-screen camera, then the full-screen ones right after
        /// it that keep the color.</summary>
        internal static void PlanScreenStacks(List<Camera> cameras)
        {
            s_StackNeeds.Clear();
            s_SingleSampleStacks.Clear();
            s_ForceRtStacks.Clear();
            Camera first = null;
            bool hdr = false;
            int samples = 1;
            foreach (var c in cameras)
            {
                // A full-screen deferred camera that keeps the color continues the stack, which
                // then renders without MSAA as the deferred path does (measured: camerastack
                // q4.*.full.*.def.persp, identical to q0).
                if (first != null && ContinuesStackDeferred(c))
                {
                    samples = 1;
                    s_SingleSampleStacks.Add(first);
                }
                bool member = StacksOnScreen(c);
                if (first == null || !member || c.clearFlags is not (CameraClearFlags.Depth or CameraClearFlags.Nothing))
                {
                    if (first != null) s_StackNeeds[first] = (hdr, samples);
                    first = member ? c : null;
                    hdr = false;
                    samples = 1;
                }
                if (first == null) continue;
                hdr |= EffectiveAllowHDR(c);
                if (c.forceIntoRenderTexture) s_ForceRtStacks.Add(first);
                samples = Math.Max(samples, c.allowMSAA ? Math.Max(1, QualitySettings.antiAliasing) : 1);
            }
            if (first != null) s_StackNeeds[first] = (hdr, samples);
        }

        /// <summary>Effective Built-in RP HDR state for <paramref name="camera"/>: requires both
        /// <see cref="Camera.allowHDR"/> and the active graphics tier's <c>useHDR</c> setting.</summary>
        internal static bool EffectiveAllowHDR(Camera camera) =>
            camera != null && camera.allowHDR && GraphicsSettings.ActiveTierUseHDR;

        static bool ContinuesStackDeferred(Camera c) =>
            c.targetTexture == null && c.BufferTarget == null && c.rect == new Rect(0f, 0f, 1f, 1f)
            && c.actualRenderingPath == RenderingPath.DeferredShading
            && c.clearFlags is CameraClearFlags.Depth or CameraClearFlags.Nothing;

        /// <summary>Whether a camera renders on the whole screen with nothing between it and the
        /// screen (RenderCamera's own intermediate aside): no target, image effects, deferred path
        /// or command-buffer stand-in.</summary>
        static bool StacksOnScreen(Camera c) =>
            c.targetTexture == null && c.BufferTarget == null && c.rect == new Rect(0f, 0f, 1f, 1f)
            && c.actualRenderingPath != RenderingPath.DeferredShading
            && !HasAnyImageEffect(c)
            && !(c.commandBufferCount > 0 && c.clearFlags is CameraClearFlags.Skybox or CameraClearFlags.SolidColor);

        internal static void EndScreenStack()
        {
            var texture = s_ScreenStack;
            if (texture != null && !texture.m_PooledFree && texture.m_PoolLease == s_ScreenStackLease)
                RenderTexture.ReleaseTemporary(texture);
            s_ScreenStack = null;
            s_StackScreenMark = -1;
        }

        /// <summary>A deferred camera's light buffer seeded with the color under the camera, as a
        /// forward intermediate is: the screen's under its rect, else its whole explicit target
        /// (the buffer goes back onto the whole target).</summary>
        static void SeedLightBuffer(Camera camera, bool onScreen, RenderTexture cameraTarget, RenderTexture light, bool partial)
        {
            if (onScreen) SeedFromScreen(light, ScreenDisplayViewport(camera), partial, RenderTexture.ScreenStandIn);
            else if (cameraTarget != null && cameraTarget != light) SeedFromTarget(cameraTarget, light);
        }

        /// <summary>An intermediate seeded with its explicit target's color (a copy, not a draw:
        /// GL.wireframe leaves it alone).</summary>
        static void SeedFromTarget(RenderTexture target, RenderTexture intermediate)
        {
            bool wireframe = GL.wireframe;
            if (wireframe) GfxStream.SetGlFlag(GfxStream.CameraWireframe, false);
            Graphics.Blit(target, intermediate);
            if (wireframe) GfxStream.SetGlFlag(GfxStream.CameraWireframe, true);
        }

        /// <summary>The displayed pixel rectangle of a built-in screen camera. Round each
        /// endpoint before deriving its extent (tests/projects/textureformats).</summary>
        internal static Rect ScreenDisplayViewport(Camera camera)
        {
            var rect = camera.pixelRect;
            if (!Compat.RenderingMeasured || SystemInfo.graphicsDeviceType != GraphicsDeviceType.OpenGLCore)
                return rect;
            return Rect.MinMaxRect(
                Mathf.FloorToInt(rect.xMin + .5f), Mathf.FloorToInt(rect.yMin + .5f),
                Mathf.FloorToInt(rect.xMax + .5f), Mathf.FloorToInt(rect.yMax + .5f));
        }

        /// <summary>The screen's pixels under <paramref name="pixelRect"/>, stretched over the
        /// whole of a screen camera's intermediate (its pixel size). The screen is copied as the
        /// bytes it stores into an 8-bit texture of the same encoding (sRGB in Linear color
        /// space), so sampling reads the colors the screen shows.</summary>
        static void SeedFromScreen(RenderTexture intermediate, Rect pixelRect, bool partial, RenderTexture screenSource = null)
        {
            int width = Math.Max(1, Screen.width), height = Math.Max(1, Screen.height);
            // A device whose partial (camera rect not the whole screen) HDR intermediates read the
            // screen's bytes as linear values (GraphicsDeviceProfile.PartialScreenSeedUndecoded):
            // the copy is not sRGB there.
            bool undecoded = partial && Unbound.Runtime.GraphicsDeviceProfile.Current.PartialScreenSeedUndecoded
                && GraphicsFormatUtility.IsHDRFormat(intermediate.graphicsFormat);
            var screen = RenderTexture.GetTemporary(width, height, 0, RenderTextureFormat.ARGB32,
                undecoded ? RenderTextureReadWrite.Linear : RenderTextureReadWrite.Default);
            screen.filterMode = FilterMode.Point;
            GfxStream.CopyTexture(screenSource?.EnsureCreated() ?? 0, 0, 0, new RectInt(0, 0, width, height),
                screen.EnsureCreated(), 0, 0, 0, 0);
            // A copy, not a draw: GL.wireframe leaves it alone.
            bool wireframe = GL.wireframe;
            if (wireframe) GfxStream.SetGlFlag(GfxStream.CameraWireframe, false);
            // The screen's own rows top-down (copied as stored; its stand-in's too) are read
            // upside down.
            bool topDown = Unbound.Runtime.GraphicsDeviceProfile.Current.ScreenTopDown;
            float scaleY = pixelRect.height / height, offsetY = pixelRect.y / height;
            Graphics.Blit(screen, intermediate, new Vector2(pixelRect.width / width, topDown ? -scaleY : scaleY),
                new Vector2(pixelRect.x / width, topDown ? 1f - offsetY : offsetY));
            if (wireframe) GfxStream.SetGlFlag(GfxStream.CameraWireframe, true);
            RenderTexture.ReleaseTemporary(screen);
        }

        /// <summary>A camera's target, viewport, clear and matrices.</summary>
        static void SetupCamera(ulong target, Rect viewport, CameraClearFlags clearFlags, Color background,
            in Matrix4x4 view, in Matrix4x4 projection, uint flags, int slice = 0, CameraContext clipContext = null)
        {
            s_CameraCount++;
            if (Trace.RenderDetailOn && Time.frameCount % 60 == 1)
                s_DrawDescriptions.Add($"  camera viewport {viewport} clear {clearFlags} {background} draws {s_Items.Count} target {target}\n    view {view.ToString().Replace("\n", " | ")}\n    proj {projection.ToString().Replace("\n", " | ")}");
            GfxStream.SetTarget(target, 0, 0, slice);
            GfxStream.Viewport(viewport);
            byte clear = clearFlags switch
            {
                CameraClearFlags.Skybox or CameraClearFlags.SolidColor => (byte)(GfxStream.ClearColor | GfxStream.ClearDepth | GfxStream.ClearStencil),
                CameraClearFlags.Depth => (byte)(GfxStream.ClearDepth | GfxStream.ClearStencil),
                _ => 0,
            };
            // The background is an sRGB color: a linear project clears with its linear value (a
            // scriptable pipeline converts it itself, CoreUtils.ConvertSRGBToActiveColorSpace).
            if (QualitySettings.activeColorSpace == ColorSpace.Linear) background = background.linear;
            if (clear != 0) GfxStream.Clear(clear, background);
            bool hasClip = clipContext != null && clipContext.HasClipPlanes;
            GfxStream.Camera(view, projection, flags | GfxStream.CameraBegin | GfxStream.CameraProperties,
                hasClip ? clipContext.NearClip : 0f, hasClip ? clipContext.FarClip : 0f, hasClip);
        }
    }
}
