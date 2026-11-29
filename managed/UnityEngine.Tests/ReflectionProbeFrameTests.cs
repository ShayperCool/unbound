using System.Collections.Generic;
using UnityEngine.Rendering;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>Forward draws take a reflection probe's changes from the next frame on, while
    /// Renderer.GetClosestReflectionProbes answers with them at once (tests/projects/reflectionprobes
    /// lag.*, forward_lag_same, forward_lag_next).</summary>
    [Collection("RenderSettings state")]
    public class ReflectionProbeFrameTests
    {
        static ReflectionProbe Probe(string name, Vector3 position, List<GameObject> made)
        {
            var go = new GameObject(name);
            go.transform.position = position;
            made.Add(go);
            var probe = go.AddComponent<ReflectionProbe>();
            probe.mode = ReflectionProbeMode.Realtime;
            probe.refreshMode = ReflectionProbeRefreshMode.ViaScripting;
            probe.size = new Vector3(4f, 4f, 4f);
            return probe;
        }

        [Fact]
        public void ForwardDrawsSeeAProbeChangeFromTheNextFrame()
        {
            var made = new List<GameObject>();
            try
            {
                var a = Probe("A", Vector3.zero, made);
                var b = Probe("B", new Vector3(2f, 0f, 0f), made);
                // A holds more of the bounds: first while the importances are equal.
                var bounds = new Bounds(new Vector3(0.9f, 0f, 0f), Vector3.one);
                var live = new List<ReflectionProbeBlendInfo>();
                var drawn = new List<ReflectionProbeBlendInfo>();
                ReflectionProbe.BeginFrame();
                b.importance = 2;
                ReflectionProbe.Closest(bounds, ReflectionProbeUsage.BlendProbes, live, drawn: false);
                ReflectionProbe.Closest(bounds, ReflectionProbeUsage.BlendProbes, drawn, drawn: true);
                Assert.Same(b, live[0].probe);
                Assert.Same(a, drawn[0].probe);
                ReflectionProbe.BeginFrame();
                ReflectionProbe.Closest(bounds, ReflectionProbeUsage.BlendProbes, drawn, drawn: true);
                Assert.Same(b, drawn[0].probe);
                // A probe enabled during the frame counts with its live placement.
                var c = Probe("C", new Vector3(1f, 0f, 0f), made);
                c.importance = 3;
                ReflectionProbe.Closest(bounds, ReflectionProbeUsage.BlendProbes, drawn, drawn: true);
                Assert.Same(c, drawn[0].probe);
                // Moved during the frame: rendering keeps the box it began with.
                var start = b.Drawn.Bounds;
                b.transform.position += new Vector3(5f, 0f, 0f);
                Assert.Equal(start, b.Drawn.Bounds);
                Assert.NotEqual(start, b.bounds);
                // A render pipeline's culled probe data keeps it too.
                var visible = new VisibleReflectionProbe(b);
                Assert.Equal(start, visible.bounds);
                Assert.Equal(start.center - b.center, (Vector3)visible.localToWorldMatrix.GetColumn(3));
                // Disabled and enabled again during the frame: its live placement.
                b.enabled = false;
                b.enabled = true;
                Assert.Equal(b.bounds, b.Drawn.Bounds);
            }
            finally
            {
                foreach (var go in made) Object.DestroyImmediate(go);
            }
        }

        sealed class CallbackPipeline : RenderPipeline
        {
            readonly System.Action<ScriptableRenderContext, List<Camera>> m_OnRender;
            readonly System.Action<ScriptableRenderContext, Camera, object> m_OnRequest;
            internal CallbackPipeline(System.Action<ScriptableRenderContext, List<Camera>> onRender,
                System.Action<ScriptableRenderContext, Camera, object> onRequest)
            {
                m_OnRender = onRender;
                m_OnRequest = onRequest;
            }
            protected override void Render(ScriptableRenderContext context, Camera[] cameras) => m_OnRender?.Invoke(context, new List<Camera>(cameras));
            protected override void Render(ScriptableRenderContext context, List<Camera> cameras) => m_OnRender?.Invoke(context, cameras);
            protected internal override bool IsRenderRequestSupported<RequestData>(Camera camera, RequestData data) => m_OnRequest != null;
            protected override void ProcessRenderRequests<RequestData>(ScriptableRenderContext context, Camera camera, RequestData data) =>
                m_OnRequest?.Invoke(context, camera, data);
        }

        sealed class CallbackPipelineAsset : RenderPipelineAsset<CallbackPipeline>
        {
            internal System.Action<ScriptableRenderContext, List<Camera>> OnRender;
            internal System.Action<ScriptableRenderContext, Camera, object> OnRequest;
            protected override RenderPipeline CreatePipeline() => new CallbackPipeline(
                (ctx, cams) => OnRender?.Invoke(ctx, cams),
                (ctx, cam, data) => OnRequest?.Invoke(ctx, cam, data));
        }

        [Fact]
        public void CurrentlyRenderingProbeReflectsBlackDuringCaptureWithoutAffectingScriptQueries()
        {
            var made = new List<GameObject>();
            var prevRendering = ReflectionProbe.s_Rendering;
            RenderTexture rt = null;
            try
            {
                var a = Probe("Solo", Vector3.zero, made);
                var bounds = new Bounds(Vector3.zero, Vector3.one);
                var meshGo = new GameObject("Box");
                made.Add(meshGo);
                using (new BuiltinPathTable().Default(10202, "Cube.fbx", "Cube", 43))
                    meshGo.AddComponent<MeshFilter>().sharedMesh = Resources.GetBuiltinResource<Mesh>("Cube.fbx");
                var renderer = meshGo.AddComponent<MeshRenderer>();
                renderer.reflectionProbeUsage = ReflectionProbeUsage.BlendProbes;

                var camGo = new GameObject("Cam");
                made.Add(camGo);
                camGo.transform.position = new Vector3(0f, 0f, -5f);
                var cam = camGo.AddComponent<Camera>();
                cam.pixelRect = new Rect(0f, 0f, 64f, 64f);
                Assert.True(cam.TryGetCullingParameters(out var cullParams));

                int specCube0 = Shader.PropertyToID("unity_SpecCube0");
                ReflectionProbe.BeginFrame();

                var ctx = ScriptableRenderContext.Begin(new List<Camera> { cam });
                try
                {
                    // Before the first capture finishes (realtimeTexture == null), SRP culling
                    // reports texture == null (never UnityBlackCube, which would poison Forward+ caches).
                    ReflectionProbe.s_Rendering = a;
                    var firstCaptureCull = ctx.Cull(ref cullParams);
                    Assert.Equal(1, firstCaptureCull.visibleReflectionProbes.Length);
                    Assert.Null(firstCaptureCull.visibleReflectionProbes[0].texture);
                    Assert.Same(ReflectionProbe.Black, ReflectionProbe.TextureForDraw(a));
                    ReflectionProbe.s_Rendering = null;

                    rt = new RenderTexture(16, 16, 0, RenderTextureFormat.ARGB32) { dimension = TextureDimension.Cube };
                    a.realtimeTexture = rt;

                    var beforeProps = ReflectionProbe.Apply(renderer, null, srp: true);
                    Assert.NotNull(beforeProps);
                    Assert.Same(rt, beforeProps[specCube0]);
                    Assert.Same(rt, ReflectionProbe.TextureForDraw(a));
                    var beforeCull = ctx.Cull(ref cullParams);
                    Assert.Equal(1, beforeCull.visibleReflectionProbes.Length);
                    Assert.Same(rt, beforeCull.visibleReflectionProbes[0].texture);

                    // During subsequent captures (EveryFrame), forward and deferred draws bind
                    // ReflectionProbe.Black via TextureForDraw while keeping the probe in selection
                    // (no fallback to skybox), whereas SRP VisibleReflectionProbe exposes probe.texture
                    // (measured: tests/projects/urprealtimeprobe every_frame_cull_second).
                    ReflectionProbe.s_Rendering = a;
                    Assert.Same(rt, a.texture);
                    Assert.Same(ReflectionProbe.Black, ReflectionProbe.TextureForDraw(a));
                    var duringBounds = ReflectionProbe.Apply(bounds, ReflectionProbeUsage.BlendProbes, null, srp: true);
                    Assert.NotNull(duringBounds);
                    Assert.Same(ReflectionProbe.Black, duringBounds[specCube0]);
                    var duringRenderer = ReflectionProbe.Apply(renderer, null, srp: true);
                    Assert.NotNull(duringRenderer);
                    Assert.Same(ReflectionProbe.Black, duringRenderer[specCube0]);
                    var duringCull = ctx.Cull(ref cullParams);
                    Assert.Equal(1, duringCull.visibleReflectionProbes.Length);
                    Assert.Same(rt, duringCull.visibleReflectionProbes[0].texture);

                    ReflectionProbe.s_Rendering = null;
                    Assert.Same(rt, ReflectionProbe.TextureForDraw(a));
                    var afterRenderer = ReflectionProbe.Apply(renderer, null, srp: true);
                    Assert.NotNull(afterRenderer);
                    Assert.Same(rt, afterRenderer[specCube0]);
                    var afterCull = ctx.Cull(ref cullParams);
                    Assert.Equal(1, afterCull.visibleReflectionProbes.Length);
                    Assert.Same(rt, afterCull.visibleReflectionProbes[0].texture);
                }
                finally
                {
                    Unbound.Runtime.Culling.EndRender();
                }
            }
            finally
            {
                ReflectionProbe.s_Rendering = prevRendering;
                if (rt != null) Object.DestroyImmediate(rt);
                foreach (var go in made) Object.DestroyImmediate(go);
            }
        }

        [Fact]
        public void RealtimeProbeRecreatesTextureWhenHdrFormatChangesAndDefersFirstPublication()
        {
            var made = new List<GameObject>();
            var prevPipeline = GraphicsSettings.defaultRenderPipeline;
            var prevQuality = QualitySettings.realtimeReflectionProbes;
            var asset = ScriptableObject.CreateInstance<CallbackPipelineAsset>();
            try
            {
                QualitySettings.realtimeReflectionProbes = true;
                var probe = Probe("HdrToggleProbe", Vector3.zero, made);
                probe.resolution = 16;
                probe.hdr = false;
                var observedDuringFirstCapture = new List<Texture>();
                asset.OnRender = (ctx, cams) =>
                {
                    if (cams.Count == 1 && cams[0].cameraType == CameraType.Reflection && cams[0].TryGetCullingParameters(out var cp))
                    {
                        var cull = ctx.Cull(ref cp);
                        for (int i = 0; i < cull.visibleReflectionProbes.Length; i++)
                            if (cull.visibleReflectionProbes[i].reflectionProbe == probe)
                                observedDuringFirstCapture.Add(cull.visibleReflectionProbes[i].texture);
                    }
                };
                GraphicsSettings.defaultRenderPipeline = asset;

                probe.RenderProbe();
                ReflectionProbe.UpdateRealtime();
                Assert.Equal(6, observedDuringFirstCapture.Count);
                Assert.All(observedDuringFirstCapture, t => Assert.Null(t));
                var ldrRt = probe.realtimeTexture;
                Assert.NotNull(ldrRt);
                Assert.Equal(RenderTextureFormat.ARGB32, ldrRt.format);
                Assert.Equal(FilterMode.Trilinear, ldrRt.filterMode);
                Assert.Equal("HdrToggleProbe", ldrRt.name);

                probe.hdr = true;
                probe.RenderProbe();
                ReflectionProbe.UpdateRealtime();
                var hdrRt = probe.realtimeTexture;
                Assert.NotNull(hdrRt);
                Assert.NotSame(ldrRt, hdrRt);
                Assert.Equal(RenderTextureFormat.ARGBHalf, hdrRt.format);
                Assert.Equal(FilterMode.Trilinear, hdrRt.filterMode);
                Assert.Equal("HdrToggleProbe", hdrRt.name);

                probe.hdr = false;
                probe.RenderProbe();
                ReflectionProbe.UpdateRealtime();
                var ldrRt2 = probe.realtimeTexture;
                Assert.NotNull(ldrRt2);
                Assert.NotSame(hdrRt, ldrRt2);
                Assert.Equal(RenderTextureFormat.ARGB32, ldrRt2.format);
            }
            finally
            {
                GraphicsSettings.defaultRenderPipeline = prevPipeline;
                RenderPipelineManager.CleanupRenderPipeline();
                QualitySettings.realtimeReflectionProbes = prevQuality;
                Object.DestroyImmediate(asset);
                foreach (var go in made) Object.DestroyImmediate(go);
            }
        }

        [Fact]
        public void RenderCubeFacesResetsAndRestoresCameraCurrentAndCullingState()
        {
            var made = new List<GameObject>();
            var prevPipeline = GraphicsSettings.defaultRenderPipeline;
            var prevCurrent = Camera.current;
            var asset = ScriptableObject.CreateInstance<CallbackPipelineAsset>();
            RenderTexture cubeRt = null;
            try
            {
                var otherGo = new GameObject("OtherCam");
                made.Add(otherGo);
                var otherCam = otherGo.AddComponent<Camera>();
                Camera.Internal_SetCurrent(otherCam);

                var cubeGo = new GameObject("CubeCam");
                made.Add(cubeGo);
                var cubeCam = cubeGo.AddComponent<Camera>();
                cubeCam.usePhysicalProperties = true;
                cubeCam.sensorSize = new Vector2(36f, 24f);
                cubeCam.focalLength = 50f;
                float savedFocal = cubeCam.focalLength;
                float savedFov = cubeCam.fieldOfView;
                cubeCam.orthographic = true;
                var customCull = Matrix4x4.Scale(new Vector3(2f, 3f, 4f));
                cubeCam.cullingMatrix = customCull;

                bool sawRender = false;
                bool sawOrtho = true;
                float sawFov = -1f;
                Matrix4x4 sawCullMatrix = default;
                asset.OnRender = (ctx, cams) =>
                {
                    sawRender = true;
                    var c = cams[0];
                    ctx.SetupCameraProperties(c);
                    Assert.True(c.TryGetCullingParameters(out var cp));
                    sawOrtho = cp.lodParameters.isOrthographic;
                    sawFov = cp.lodParameters.fieldOfView;
                    sawCullMatrix = cp.cullingMatrix;
                };
                GraphicsSettings.defaultRenderPipeline = asset;

                cubeRt = new RenderTexture(16, 16, 0, RenderTextureFormat.ARGB32) { dimension = TextureDimension.Cube };
                Assert.True(cubeCam.RenderToCubemap(cubeRt, 1));

                Assert.True(sawRender);
                Assert.False(sawOrtho);
                Assert.Equal(90f, sawFov);
                Assert.NotEqual(customCull, sawCullMatrix);

                Assert.Same(otherCam, Camera.current);
                Assert.True(cubeCam.orthographic);
                Assert.Equal(savedFov, cubeCam.fieldOfView);
                Assert.Equal(savedFocal, cubeCam.focalLength);
                Assert.Equal(customCull, cubeCam.cullingMatrix);
            }
            finally
            {
                Camera.Internal_SetCurrent(prevCurrent);
                GraphicsSettings.defaultRenderPipeline = prevPipeline;
                RenderPipelineManager.CleanupRenderPipeline();
                if (cubeRt != null) Object.DestroyImmediate(cubeRt);
                Object.DestroyImmediate(asset);
                foreach (var go in made) Object.DestroyImmediate(go);
            }
        }

        [Fact]
        public void NestedRenderPipelineRenderPreservesOuterContextAndEmittedUI()
        {
            var made = new List<GameObject>();
            var prevPipeline = GraphicsSettings.defaultRenderPipeline;
            var prevCurrent = Camera.current;
            var asset = ScriptableObject.CreateInstance<CallbackPipelineAsset>();
            RenderTexture cubeRt = null;
            try
            {
                var outerGo = new GameObject("OuterCam");
                made.Add(outerGo);
                var outerCam = outerGo.AddComponent<Camera>();
                var innerGo = new GameObject("InnerCubeCam");
                made.Add(innerGo);
                var innerCam = innerGo.AddComponent<Camera>();
                cubeRt = new RenderTexture(16, 16, 0, RenderTextureFormat.ARGB32) { dimension = TextureDimension.Cube };

                bool ranOuter = false;
                bool ranInner = false;
                asset.OnRender = (ctx, cams) =>
                {
                    if (cams.Count == 1 && cams[0] == outerCam)
                    {
                        ranOuter = true;
                        ctx.SetupCameraProperties(outerCam);
                        ScriptableRenderContext.EmitGeometryForCamera(outerCam);
                        Assert.Equal(1, outerCam.m_EmittedUI);

                        Assert.True(innerCam.RenderToCubemap(cubeRt, 1));

                        Assert.Same(outerCam, ScriptableRenderContext.CurrentCamera);
                        Assert.Same(outerCam, Camera.current);
                        var afterList = new List<Camera>();
                        ctx.GetCameras(afterList);
                        Assert.Single(afterList);
                        Assert.Same(outerCam, afterList[0]);
                        Assert.Equal(1, outerCam.m_EmittedUI);
                    }
                    else
                    {
                        ranInner = true;
                        ctx.SetupCameraProperties(cams[0]);
                        ScriptableRenderContext.EmitGeometryForCamera(cams[0]);
                        Assert.Same(innerCam, ScriptableRenderContext.CurrentCamera);
                        Assert.Equal(0, outerCam.m_EmittedUI);
                    }
                };
                GraphicsSettings.defaultRenderPipeline = asset;

                Assert.True(RenderPipelineManager.Render(new List<Camera> { outerCam }));
                Assert.True(ranOuter);
                Assert.True(ranInner);
                Assert.Equal(0, outerCam.m_EmittedUI);
                Assert.Equal(0, innerCam.m_EmittedUI);
            }
            finally
            {
                Camera.Internal_SetCurrent(prevCurrent);
                GraphicsSettings.defaultRenderPipeline = prevPipeline;
                RenderPipelineManager.CleanupRenderPipeline();
                if (cubeRt != null) Object.DestroyImmediate(cubeRt);
                Object.DestroyImmediate(asset);
                foreach (var go in made) Object.DestroyImmediate(go);
            }
        }

        [Fact]
        public void RenderCubeFacesScopesInvertCullingToCubeFaceCameraAndHandlesNesting()
        {
            var made = new List<GameObject>();
            var prevPipeline = GraphicsSettings.defaultRenderPipeline;
            var prevCurrent = Camera.current;
            bool prevInvert = GL.invertCulling;
            var asset = ScriptableObject.CreateInstance<CallbackPipelineAsset>();
            RenderTexture rt1 = null, rt2 = null;
            try
            {
                var outerGo = new GameObject("OuterCubeCam");
                made.Add(outerGo);
                var outerCam = outerGo.AddComponent<Camera>();
                var innerGo = new GameObject("InnerCubeCam");
                made.Add(innerGo);
                var innerCam = innerGo.AddComponent<Camera>();
                rt1 = new RenderTexture(16, 16, 0, RenderTextureFormat.ARGB32) { dimension = TextureDimension.Cube };
                rt2 = new RenderTexture(16, 16, 0, RenderTextureFormat.ARGB32) { dimension = TextureDimension.Cube };

                bool ranOuter = false, ranInner = false;
                var lightView = Matrix4x4.TRS(new Vector3(0f, 5f, 0f), Quaternion.Euler(45f, 0f, 0f), new Vector3(1f, 1f, -1f)).inverse;
                var lightProj = Matrix4x4.Ortho(-5f, 5f, -5f, 5f, 0.1f, 20f);
                asset.OnRender = (ctx, cams) =>
                {
                    var cam = cams[0];
                    // Global GL.invertCulling is cleared during cube-face renders even when caller had it true.
                    Assert.False(GL.invertCulling);
                    // URP RenderGraph pattern: SetupCameraProperties and SetViewProjectionMatrices in
                    // the same CommandBuffer while ScriptableRenderContext.CurrentCamera starts null.
                    var rgCmd = new CommandBuffer();
                    rgCmd.SetupCameraProperties(cam);
                    rgCmd.SetViewProjectionMatrices(cam.worldToCameraMatrix, cam.projectionMatrix);
                    ctx.ExecuteCommandBuffer(rgCmd);
                    rgCmd.Release();
                    Assert.NotEqual(0u, Unbound.Runtime.GfxStream.Current.Flags & Unbound.Runtime.GfxStream.CameraInvertCulling);

                    // A shadow pass setting its own light matrices must not inherit cube-face culling inversion.
                    var cmd = new CommandBuffer();
                    cmd.SetViewProjectionMatrices(lightView, lightProj);
                    ctx.ExecuteCommandBuffer(cmd);
                    Assert.Equal(0u, Unbound.Runtime.GfxStream.Current.Flags & Unbound.Runtime.GfxStream.CameraInvertCulling);

                    // Restoring the cube camera's view matrix re-enables cube-face culling inversion.
                    cmd.Clear();
                    cmd.SetViewProjectionMatrices(cam.worldToCameraMatrix, cam.projectionMatrix);
                    ctx.ExecuteCommandBuffer(cmd);
                    Assert.NotEqual(0u, Unbound.Runtime.GfxStream.Current.Flags & Unbound.Runtime.GfxStream.CameraInvertCulling);
                    cmd.Release();

                    if (cam == outerCam)
                    {
                        ranOuter = true;
                        Assert.True(innerCam.RenderToCubemap(rt2, 1));
                        Assert.True(outerCam.m_CubeFaceCamera);
                        Assert.False(innerCam.m_CubeFaceCamera);
                    }
                    else
                    {
                        ranInner = true;
                    }
                };
                GraphicsSettings.defaultRenderPipeline = asset;

                // Baseline stream state with non-default target/depth/mip/slice/viewport and normal flags.
                var prevStream = Unbound.Runtime.GfxStream.Current;
                var prevActive = RenderTexture.ActiveTarget;
                var activeRt = new RenderTexture(16, 16, 0);
                var baseViewport = new Rect(3f, 4f, 50f, 60f);
                var baseView = Matrix4x4.Translate(new Vector3(1f, 2f, 3f));
                var baseProj = Matrix4x4.Ortho(-1f, 1f, -1f, 1f, 0.1f, 10f);
                try
                {
                    RenderTexture.SetActiveQuietly(activeRt);
                    Unbound.Runtime.GfxStream.SetTarget(101ul, 202ul, mip: 1, slice: 2, layers: 1);
                    Unbound.Runtime.GfxStream.Viewport(baseViewport);
                    Unbound.Runtime.GfxStream.Camera(baseView, baseProj, 0u);

                    // Caller GL.invertCulling == false: RenderToCubemap must restore full GfxStream state and active target.
                    GL.invertCulling = false;
                    Assert.True(outerCam.RenderToCubemap(rt1, 1));
                    Assert.True(ranOuter);
                    Assert.True(ranInner);
                    Assert.False(GL.invertCulling);
                    Assert.False(outerCam.m_CubeFaceCamera);
                    Assert.Same(activeRt, RenderTexture.ActiveTarget);
                    Assert.Same(activeRt, RenderTexture.active);
                    Assert.Equal(101ul, Unbound.Runtime.GfxStream.Current.Color);
                    Assert.Equal(202ul, Unbound.Runtime.GfxStream.Current.Depth);
                    Assert.Equal(1, Unbound.Runtime.GfxStream.Current.Mip);
                    Assert.Equal(2, Unbound.Runtime.GfxStream.Current.Slice);
                    Assert.Equal(1, Unbound.Runtime.GfxStream.Current.Layers);
                    Assert.Equal(baseViewport, Unbound.Runtime.GfxStream.Current.Viewport);
                    Assert.Equal(0u, Unbound.Runtime.GfxStream.Current.Flags & Unbound.Runtime.GfxStream.CameraInvertCulling);
                    Assert.Equal(baseView, Unbound.Runtime.GfxStream.Current.View);
                    Assert.Equal(baseProj, Unbound.Runtime.GfxStream.Current.Projection);

                    // Caller GL.invertCulling == true: stream state, flags, and GL.invertCulling all restored cleanly.
                    ranOuter = false;
                    ranInner = false;
                    GL.invertCulling = true;
                    Assert.True(outerCam.RenderToCubemap(rt1, 1));
                    Assert.True(ranOuter);
                    Assert.True(ranInner);
                    Assert.True(GL.invertCulling);
                    Assert.False(outerCam.m_CubeFaceCamera);
                    Assert.Same(activeRt, RenderTexture.ActiveTarget);
                    Assert.Equal(101ul, Unbound.Runtime.GfxStream.Current.Color);
                    Assert.Equal(202ul, Unbound.Runtime.GfxStream.Current.Depth);
                    Assert.Equal(1, Unbound.Runtime.GfxStream.Current.Mip);
                    Assert.Equal(2, Unbound.Runtime.GfxStream.Current.Slice);
                    Assert.Equal(baseViewport, Unbound.Runtime.GfxStream.Current.Viewport);
                    Assert.Equal(0u, Unbound.Runtime.GfxStream.Current.Flags & Unbound.Runtime.GfxStream.CameraInvertCulling);
                    Assert.Equal(baseView, Unbound.Runtime.GfxStream.Current.View);
                    Assert.Equal(baseProj, Unbound.Runtime.GfxStream.Current.Projection);

                    // Non-cube-face CommandBuffer matrix updates (e.g. built-in point-light shadow cube
                    // LightEvent.BeforeShadowMapPass) must preserve existing CameraInvertCulling on GfxStream.
                    GL.invertCulling = false;
                    Unbound.Runtime.GfxStream.Camera(baseView, baseProj, Unbound.Runtime.GfxStream.CameraInvertCulling);
                    var shadowCmd = new CommandBuffer();
                    shadowCmd.SetViewProjectionMatrices(lightView, lightProj);
                    shadowCmd.Execute(new CommandBuffer.Context { Camera = outerCam });
                    shadowCmd.Release();
                    Assert.NotEqual(0u, Unbound.Runtime.GfxStream.Current.Flags & Unbound.Runtime.GfxStream.CameraInvertCulling);
                }
                finally
                {
                    Unbound.Runtime.GfxStream.Restore(prevStream);
                    RenderTexture.SetActiveQuietly(prevActive);
                    Object.DestroyImmediate(activeRt);
                }
            }
            finally
            {
                GL.invertCulling = prevInvert;
                Camera.Internal_SetCurrent(prevCurrent);
                GraphicsSettings.defaultRenderPipeline = prevPipeline;
                RenderPipelineManager.CleanupRenderPipeline();
                if (rt1 != null) Object.DestroyImmediate(rt1);
                if (rt2 != null) Object.DestroyImmediate(rt2);
                Object.DestroyImmediate(asset);
                foreach (var go in made) Object.DestroyImmediate(go);
            }
        }

        [Fact]
        public void NestedSubmitRenderRequestPreservesOuterContextAndEmittedUI()
        {
            var made = new List<GameObject>();
            var prevPipeline = GraphicsSettings.defaultRenderPipeline;
            var prevCurrent = Camera.current;
            var asset = ScriptableObject.CreateInstance<CallbackPipelineAsset>();
            try
            {
                var outerGo = new GameObject("OuterReqCam");
                made.Add(outerGo);
                var outerCam = outerGo.AddComponent<Camera>();
                var reqGo = new GameObject("InnerReqCam");
                made.Add(reqGo);
                var reqCam = reqGo.AddComponent<Camera>();

                bool ranOuter = false, ranRequest = false;
                asset.OnRequest = (ctx, cam, _) =>
                {
                    ranRequest = true;
                    ctx.SetupCameraProperties(cam);
                    ScriptableRenderContext.EmitGeometryForCamera(cam);
                    Assert.Same(reqCam, ScriptableRenderContext.CurrentCamera);
                    Assert.Equal(0, outerCam.m_EmittedUI);
                };
                asset.OnRender = (ctx, cams) =>
                {
                    ranOuter = true;
                    ctx.SetupCameraProperties(outerCam);
                    ScriptableRenderContext.EmitGeometryForCamera(outerCam);
                    Assert.Equal(1, outerCam.m_EmittedUI);

                    reqCam.SubmitRenderRequest(new RenderPipeline.StandardRequest());

                    Assert.Same(outerCam, ScriptableRenderContext.CurrentCamera);
                    var afterList = new List<Camera>();
                    ctx.GetCameras(afterList);
                    Assert.Single(afterList);
                    Assert.Same(outerCam, afterList[0]);
                    Assert.Equal(1, outerCam.m_EmittedUI);
                };
                GraphicsSettings.defaultRenderPipeline = asset;

                Assert.True(RenderPipelineManager.Render(new List<Camera> { outerCam }));
                Assert.True(ranOuter);
                Assert.True(ranRequest);
                Assert.Equal(0, outerCam.m_EmittedUI);
                Assert.Equal(0, reqCam.m_EmittedUI);
            }
            finally
            {
                Camera.Internal_SetCurrent(prevCurrent);
                GraphicsSettings.defaultRenderPipeline = prevPipeline;
                RenderPipelineManager.CleanupRenderPipeline();
                Object.DestroyImmediate(asset);
                foreach (var go in made) Object.DestroyImmediate(go);
            }
        }
    }
}
