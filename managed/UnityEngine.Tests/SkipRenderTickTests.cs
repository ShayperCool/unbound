using System;
using System.Collections;
using System.Reflection;
using Unbound.Runtime;
using UnityEngine.Animations;
using UnityEngine.Playables;
using UnityEngine.Rendering;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("Frames")]
    public class SkipRenderTickTests
    {
        const BindingFlags StaticPrivate = BindingFlags.Static | BindingFlags.NonPublic;

        sealed class SimProbeBehaviour : MonoBehaviour
        {
            public int FixedCount;
            public int UpdateCount;
            public int LateCount;
            public int EndOfFrameCount;
            public Vector3 LastScreenPoint;

            void Start() => StartCoroutine(TrackEndOfFrame());

            IEnumerator TrackEndOfFrame()
            {
                while (true)
                {
                    yield return new WaitForEndOfFrame();
                    EndOfFrameCount++;
                }
            }

            void FixedUpdate() => FixedCount++;

            void Update() => UpdateCount++;

            void LateUpdate()
            {
                var cam = Camera.main;
                if (cam != null)
                    LastScreenPoint = cam.WorldToScreenPoint(transform.position);
                LateCount++;
            }
        }

        [Fact]
        public void SkippedSpriteBoundsCoalesceUntilQueryOrCullAndRespectOverrides()
        {
            var skip = typeof(PlayerLoopDriver).GetField("s_SkipRenderThisFrame", StaticPrivate);
            var previous = skip.GetValue(null);
            var a = new GameObject("deformed").AddComponent<SpriteRenderer>();
            var b = new GameObject("disabled").AddComponent<SpriteRenderer>();
            var c = new GameObject("overridden").AddComponent<SpriteRenderer>();
            try
            {
                Assert.True(RenderRegistry.Renderers.EnsureNativeSynced());
                skip.SetValue(null, true);
                var latest = new Bounds(Vector3.right, Vector3.one);
                a.SetDeformedLocalAABB(default);
                b.SetDeformedLocalAABB(default);
                c.SetDeformedLocalAABB(default);
                a.SetDeformedLocalAABB(latest);
                Assert.True(a.HasPendingBounds);
                Assert.Equal(latest, a.bounds);
                Assert.True(a.HasPendingBounds);
                b.enabled = false;
                Assert.False(b.HasPendingBounds);
                c.localBounds = latest;
                Assert.True(RenderWorldNative.TryGetRendererWorldBounds(a, out var queried));
                Assert.Equal(latest, queried);
                Assert.False(a.HasPendingBounds);
                Assert.True(c.HasPendingBounds);

                var next = new Bounds(Vector3.up, Vector3.one * 2);
                a.SetDeformedLocalAABB(next);
                RenderWorldNative.SyncDynamicRenderers(uint.MaxValue, true, true);
                Assert.False(a.HasPendingBounds);
                Assert.False(c.HasPendingBounds);
                Assert.True(RenderWorldNative.TryGetRendererWorldBounds(a, out queried));
                Assert.Equal(next, queried);
                Assert.True(RenderWorldNative.TryGetRendererWorldBounds(c, out queried));
                Assert.Equal(latest, queried);
                a.SetDeformedLocalAABB(default);
                skip.SetValue(null, false);
                a.SetDeformedLocalAABB(latest);
                Assert.False(a.HasPendingBounds);
                Assert.True(RenderWorldNative.TryGetRendererWorldBounds(a, out queried));
                Assert.Equal(latest, queried);
            }
            finally
            {
                skip.SetValue(null, previous);
                Object.DestroyImmediate(a.gameObject);
                Object.DestroyImmediate(b.gameObject);
                Object.DestroyImmediate(c.gameObject);
            }
        }

        [Fact]
        public void SkippedFramesKeepScriptMeshesCurrentWithoutPreparingDrawGeometry()
        {
            var root = new GameObject("rig");
            var bone = new GameObject("bone").transform;
            bone.SetParent(root.transform, false);
            var weight = new BoneWeight { weight0 = 1f };
            var source = new Mesh
            {
                vertices = new[] { Vector3.zero, Vector3.up, Vector3.right },
                triangles = new[] { 0, 1, 2 },
                boneWeights = new[] { weight, weight, weight },
                bindposes = new[] { Matrix4x4.identity },
            };
            var baked = new Mesh();
            var skin = root.AddComponent<SkinnedMeshRenderer>();
            skin.sharedMesh = source;
            skin.bones = new[] { bone };
            var image = new GameObject("image", typeof(RectTransform)).AddComponent<CanvasRenderer>();
            int frame = Time.s_FrameCount;
            try
            {
                image.SetMesh(source);
                var draw = image.PrepareCanvasMesh(Color.white, false, Matrix4x4.identity);
                for (int i = 1; i <= 3; i++)
                {
                    Time.s_FrameCount++;
                    bone.localPosition = Vector3.up * i;
                    SkinnedMeshRenderer.SkinningPass();
                    skin.BakeMesh(baked);
                    image.SetMesh(baked);
                    FrameBuilder.SkipRenderFrame();
                    Assert.Null(skin.m_Skinned);
                    Assert.Equal(bone.localPosition, image.GetMesh().vertices[0]);
                    Assert.Equal(Vector3.zero, draw.vertices[0]);
                }
                Assert.Same(draw, image.PrepareCanvasMesh(Color.white, false, Matrix4x4.identity));
                var drawnSkin = skin.DrawGeometry(out _);
                drawnSkin.EnsureNativeSkinReadback();
                Assert.Equal(bone.localPosition, draw.vertices[0]);
                Assert.Equal(bone.localPosition, drawnSkin.vertices[0]);
            }
            finally
            {
                Time.s_FrameCount = frame;
                Object.DestroyImmediate(image.gameObject);
                Object.DestroyImmediate(root);
                Object.DestroyImmediate(source);
                Object.DestroyImmediate(baked);
            }
        }

        [Fact]
        public unsafe void SkipRenderTickPreservesLifecycleEndOfFrameCameraAndCanvasWithoutGpuDraw()
        {
            var bootedField = typeof(PlayerLoopDriver).GetField("s_Booted", StaticPrivate);
            var prevBooted = bootedField.GetValue(null);
            var prevLoop = PlayerLoopDriver.CurrentLoop;
            bool prevPlaying = EditorSession.IsPlaying;
            GameObject camGo = null;
            GameObject probeGo = null;
            GameObject canvasGo = null;
            try
            {
                FrameBuilder.EnsureRegistered();
                CanvasSystem.EnsureRegistered();
                PlayerLoopDriver.CurrentLoop = PlayerLoopDriver.DefaultLoop();

                bootedField.SetValue(null, true);
                EditorSession.IsPlaying = true;

                camGo = new GameObject("Main Camera") { tag = "MainCamera" };
                var cam = camGo.AddComponent<Camera>();
                cam.transform.position = new Vector3(0f, 0f, -10f);
                cam.transform.rotation = Quaternion.identity;

                probeGo = new GameObject("Probe");
                probeGo.transform.position = new Vector3(1.5f, 0.5f, 0f);
                var probe = probeGo.AddComponent<SimProbeBehaviour>();

                canvasGo = new GameObject("Canvas");
                var canvas = canvasGo.AddComponent<Canvas>();
                canvas.renderMode = RenderMode.ScreenSpaceOverlay;
                var panelGo = new GameObject("Panel");
                panelGo.transform.SetParent(canvasGo.transform, false);
                var rt = panelGo.AddComponent<RectTransform>();
                rt.anchorMin = new Vector2(0f, 0f);
                rt.anchorMax = new Vector2(1f, 1f);
                rt.offsetMin = Vector2.zero;
                rt.offsetMax = Vector2.zero;

                long flushesBefore = GfxStream.FlushCount;
                int renderedBefore = Time.renderedFrameCount;

                var keys = new byte[64];
                fixed (byte* pKeys = keys)
                {
                    for (int i = 0; i < 10; i++)
                    {
                        var input = new FrameInput
                        {
                            RealDeltaTime = 1.0 / 60.0,
                            ScreenWidth = 640,
                            ScreenHeight = 360,
                            Focused = 1,
                            Keys = pKeys,
                            FixedStep = 1.0 / 60.0,
                            EditorFlags = FrameInput.EditorFlagSkipRender,
                        };
                        PlayerLoopDriver.Tick(&input);
                    }
                }

                Assert.Equal(10, probe.UpdateCount);
                Assert.Equal(10, probe.LateCount);
                Assert.True(probe.FixedCount > 0, $"Expected FixedUpdate ticks > 0, got {probe.FixedCount}");
                Assert.True(probe.EndOfFrameCount >= 9, $"Expected WaitForEndOfFrame resumptions >= 9, got {probe.EndOfFrameCount}");
                Assert.True(Time.renderedFrameCount >= renderedBefore + 10);
                Assert.Equal(flushesBefore, GfxStream.FlushCount);
                Assert.True(PlayerLoopDriver.LastFrameSkippedRender);
                Assert.False(PlayerLoopDriver.SkipRenderThisFrame);
                // Camera.WorldToScreenPoint must project non-origin target accurately on CPU.
                Assert.True(probe.LastScreenPoint.x > 320f && probe.LastScreenPoint.y > 180f && probe.LastScreenPoint.z > 0f,
                    $"Unexpected WorldToScreenPoint: {probe.LastScreenPoint}");
                // Canvas RectTransform layout must update to the 640x360 viewport on CPU.
                Assert.Equal(640f, rt.rect.width, 1);
                Assert.Equal(360f, rt.rect.height, 1);

                // Control: a single normal frame (EditorFlagSkipRender = 0) flushes the GPU stream
                // and clears LastFrameSkippedRender.
                fixed (byte* pKeys = keys)
                {
                    var normalInput = new FrameInput
                    {
                        RealDeltaTime = 1.0 / 60.0,
                        ScreenWidth = 640,
                        ScreenHeight = 360,
                        Focused = 1,
                        Keys = pKeys,
                        FixedStep = 1.0 / 60.0,
                        EditorFlags = 0,
                    };
                    PlayerLoopDriver.Tick(&normalInput);
                }
                Assert.True(GfxStream.FlushCount > flushesBefore, "Control frame without EditorFlagSkipRender must flush GfxStream");
                Assert.False(PlayerLoopDriver.LastFrameSkippedRender);
            }
            finally
            {
                if (canvasGo != null) Object.DestroyImmediate(canvasGo);
                if (probeGo != null) Object.DestroyImmediate(probeGo);
                if (camGo != null) Object.DestroyImmediate(camGo);
                EditorSession.IsPlaying = prevPlaying;
                bootedField.SetValue(null, prevBooted);
                PlayerLoopDriver.CurrentLoop = prevLoop;
            }
        }

        [Fact]
        public unsafe void SkipRenderFrameDrainsTransientStateInEditModeAndResetsFlagAfterLoopFault()
        {
            var prevLoop = PlayerLoopDriver.CurrentLoop;
            bool prevPlaying = EditorSession.IsPlaying;
            bool prevInteractive = EditorSession.InteractiveEditMode;
            var bootedField = typeof(PlayerLoopDriver).GetField("s_Booted", BindingFlags.Static | BindingFlags.NonPublic);
            Assert.NotNull(bootedField);
            bool prevBooted = (bool)bootedField.GetValue(null);

            try
            {
                EditorSession.IsPlaying = true;
                bootedField.SetValue(null, true);
                bool observedInsideCallback = false;
                PlayerLoopDriver.CurrentLoop = new UnityEngine.LowLevel.PlayerLoopSystem
                {
                    type = typeof(UnityEngine.LowLevel.PlayerLoopSystem),
                    subSystemList = new[]
                    {
                        new UnityEngine.LowLevel.PlayerLoopSystem
                        {
                            type = typeof(UnityEngine.PlayerLoop.Update),
                            updateDelegate = () =>
                            {
                                observedInsideCallback = PlayerLoopDriver.SkipRenderThisFrame;
                                throw new InvalidOperationException("synthetic loop fault");
                            },
                        },
                    },
                };

                byte[] keys = new byte[64];
                fixed (byte* pKeys = keys)
                {
                    var input = new FrameInput
                    {
                        RealDeltaTime = 1.0 / 60.0,
                        ScreenWidth = 320,
                        ScreenHeight = 240,
                        Focused = 1,
                        Keys = pKeys,
                        FixedStep = 1.0 / 60.0,
                        EditorFlags = FrameInput.EditorFlagSkipRender,
                    };
                    PlayerLoopDriver.Tick(&input);
                }

                Assert.True(observedInsideCallback, "SkipRenderThisFrame must be true while inside a skipped tick");
                Assert.False(PlayerLoopDriver.SkipRenderThisFrame, "SkipRenderThisFrame must reset after a faulting loop callback");

                // EditModeFrame with EditorFlagSkipRender must drain Immediate.Queued via
                // FrameBuilder.SkipRenderFrame() without opening a GPU stream.
                EditorSession.IsPlaying = false;
                EditorSession.InteractiveEditMode = true;
                Immediate.Queued.Add(default(Immediate.QueuedMesh));
                long flushesBefore = GfxStream.FlushCount;
                fixed (byte* pKeys = keys)
                {
                    var editInput = new FrameInput
                    {
                        RealDeltaTime = 1.0 / 60.0,
                        ScreenWidth = 320,
                        ScreenHeight = 240,
                        Focused = 1,
                        Keys = pKeys,
                        FixedStep = 1.0 / 60.0,
                        EditorFlags = FrameInput.EditorFlagSkipRender,
                    };
                    PlayerLoopDriver.Tick(&editInput);
                }
                Assert.Empty(Immediate.Queued);
                Assert.Equal(flushesBefore, GfxStream.FlushCount);
                Assert.True(PlayerLoopDriver.LastFrameSkippedRender);
                Assert.False(PlayerLoopDriver.SkipRenderThisFrame);
            }
            finally
            {
                Immediate.Queued.Clear();
                EditorSession.InteractiveEditMode = prevInteractive;
                EditorSession.IsPlaying = prevPlaying;
                bootedField.SetValue(null, prevBooted);
                PlayerLoopDriver.CurrentLoop = prevLoop;
            }
        }

        sealed class VisibilityCallbackTracker : MonoBehaviour
        {
            public int BecameVisibleCount;
            public int BecameInvisibleCount;

            void OnBecameVisible() => BecameVisibleCount++;
            void OnBecameInvisible() => BecameInvisibleCount++;
        }

        sealed class CountingRenderPipeline : RenderPipeline
        {
            public int RenderCalls;
            protected override void Render(ScriptableRenderContext context, Camera[] cameras) => RenderCalls++;
        }

        sealed class CountingPipelineAsset : RenderPipelineAsset
        {
            public CountingRenderPipeline Pipeline;
            public float shadowDistance { get; set; } = 30f;
            public bool supportsMainLightShadows { get; set; } = true;
            public bool supportsAdditionalLightShadows { get; set; } = true;
            protected override RenderPipeline CreatePipeline() => Pipeline = new CountingRenderPipeline();
        }

        static Mesh CreateUnitCubeMesh()
        {
            var mesh = new Mesh
            {
                vertices = new[]
                {
                    new Vector3(-0.5f, -0.5f, -0.5f),
                    new Vector3(0.5f, -0.5f, -0.5f),
                    new Vector3(0.5f, 0.5f, -0.5f),
                    new Vector3(-0.5f, 0.5f, -0.5f),
                    new Vector3(-0.5f, -0.5f, 0.5f),
                    new Vector3(0.5f, -0.5f, 0.5f),
                    new Vector3(0.5f, 0.5f, 0.5f),
                    new Vector3(-0.5f, 0.5f, 0.5f),
                },
                triangles = new[] { 0, 2, 1, 0, 3, 2, 4, 5, 6, 4, 6, 7 },
            };
            mesh.RecalculateBounds();
            return mesh;
        }

        static AnimationClip CreateBoneSlideClip()
        {
            var clip = new AnimationClip();
            clip.SetCurve("Bone", typeof(Transform), "localPosition.x", AnimationCurve.Linear(0f, 0f, 1f, 2f));
            clip.wrapMode = WrapMode.Loop;
            return clip;
        }

        static unsafe void StepSkippedFrames(byte[] keys, int count)
        {
            fixed (byte* pKeys = keys)
            {
                for (int i = 0; i < count; i++)
                {
                    var input = new FrameInput
                    {
                        RealDeltaTime = 1.0 / 60.0,
                        ScreenWidth = 640,
                        ScreenHeight = 360,
                        Focused = 1,
                        Keys = pKeys,
                        FixedStep = 1.0 / 60.0,
                        EditorFlags = FrameInput.EditorFlagSkipRender,
                    };
                    PlayerLoopDriver.Tick(&input);
                }
            }
        }

        [Fact]
        public void SkipRenderTickUpdatesVisibilityAnimatorsParticlesAndCullingGroupsWithoutGpuDraw()
        {
            var bootedField = typeof(PlayerLoopDriver).GetField("s_Booted", StaticPrivate);
            var prevBooted = bootedField.GetValue(null);
            var prevLoop = PlayerLoopDriver.CurrentLoop;
            bool prevPlaying = EditorSession.IsPlaying;
            var prevPipeline = GraphicsSettings.defaultRenderPipeline;
            var prevQualityPipeline = QualitySettings.renderPipeline;
            GameObject camGo = null;
            GameObject visGo = null;
            GameObject animInGo = null;
            GameObject animOutGo = null;
            GameObject psInGo = null;
            GameObject psOutGo = null;
            Mesh cube = null;
            AnimationClip clip = null;
            PlayableGraph graphIn = default;
            PlayableGraph graphOut = default;
            CullingGroup group = null;
            try
            {
                QualitySettings.renderPipeline = null;
                GraphicsSettings.defaultRenderPipeline = null;
                FrameBuilder.EnsureRegistered();
                CanvasSystem.EnsureRegistered();
                PlayerLoopDriver.CurrentLoop = PlayerLoopDriver.DefaultLoop();
                bootedField.SetValue(null, true);
                EditorSession.IsPlaying = true;

                camGo = new GameObject("Main Camera") { tag = "MainCamera" };
                var cam = camGo.AddComponent<Camera>();
                cam.transform.position = new Vector3(0f, 0f, -10f);
                cam.transform.rotation = Quaternion.identity;
                cam.nearClipPlane = 0.3f;
                cam.farClipPlane = 100f;
                cam.fieldOfView = 60f;

                cube = CreateUnitCubeMesh();

                visGo = new GameObject("VisibilitySubject");
                visGo.transform.position = Vector3.zero;
                visGo.AddComponent<MeshFilter>().sharedMesh = cube;
                var visRenderer = visGo.AddComponent<MeshRenderer>();
                var tracker = visGo.AddComponent<VisibilityCallbackTracker>();

                // CullingGroup with sphere 0 inside frustum and sphere 1 behind camera.
                group = new CullingGroup();
                group.targetCamera = cam;
                var spheres = new[]
                {
                    new BoundingSphere(Vector3.zero, 1f),
                    new BoundingSphere(new Vector3(0f, 0f, -50f), 1f),
                };
                group.SetBoundingSpheres(spheres);
                group.SetBoundingSphereCount(spheres.Length);

                // In-view and out-of-view Animators using CullUpdateTransforms.
                clip = CreateBoneSlideClip();
                animInGo = new GameObject("AnimInView");
                animInGo.transform.position = Vector3.zero;
                var boneIn = new GameObject("Bone").transform;
                boneIn.SetParent(animInGo.transform, false);
                var meshInGo = new GameObject("Mesh");
                meshInGo.transform.SetParent(animInGo.transform, false);
                meshInGo.AddComponent<MeshFilter>().sharedMesh = cube;
                meshInGo.AddComponent<MeshRenderer>();
                var animatorIn = animInGo.AddComponent<Animator>();
                animatorIn.cullingMode = AnimatorCullingMode.CullUpdateTransforms;
                graphIn = PlayableGraph.Create("skip-in");
                graphIn.SetTimeUpdateMode(DirectorUpdateMode.GameTime);
                AnimationPlayableOutput.Create(graphIn, "anim", animatorIn)
                    .SetSourcePlayable(AnimationClipPlayable.Create(graphIn, clip));
                graphIn.Play();

                animOutGo = new GameObject("AnimOutOfView");
                animOutGo.transform.position = new Vector3(0f, 0f, -50f);
                var boneOut = new GameObject("Bone").transform;
                boneOut.SetParent(animOutGo.transform, false);
                var meshOutGo = new GameObject("Mesh");
                meshOutGo.transform.SetParent(animOutGo.transform, false);
                meshOutGo.AddComponent<MeshFilter>().sharedMesh = cube;
                meshOutGo.AddComponent<MeshRenderer>();
                var animatorOut = animOutGo.AddComponent<Animator>();
                animatorOut.cullingMode = AnimatorCullingMode.CullUpdateTransforms;
                graphOut = PlayableGraph.Create("skip-out");
                graphOut.SetTimeUpdateMode(DirectorUpdateMode.GameTime);
                AnimationPlayableOutput.Create(graphOut, "anim", animatorOut)
                    .SetSourcePlayable(AnimationClipPlayable.Create(graphOut, clip));
                graphOut.Play();

                // In-view and out-of-view ParticleSystems using PauseAndCatchup.
                psInGo = new GameObject("PsInView");
                psInGo.transform.position = Vector3.zero;
                var psIn = psInGo.AddComponent<ParticleSystem>();
                var mainIn = psIn.main;
                mainIn.cullingMode = ParticleSystemCullingMode.PauseAndCatchup;
                mainIn.startSpeed = 0f;
                var emIn = psIn.emission;
                emIn.rateOverTime = 120f;
                psIn.Play();

                psOutGo = new GameObject("PsOutOfView");
                psOutGo.transform.position = new Vector3(0f, 0f, -50f);
                var psOut = psOutGo.AddComponent<ParticleSystem>();
                var mainOut = psOut.main;
                mainOut.cullingMode = ParticleSystemCullingMode.PauseAndCatchup;
                mainOut.startSpeed = 0f;
                var emOut = psOut.emission;
                emOut.rateOverTime = 120f;
                psOut.Play();

                long flushesBefore = GfxStream.FlushCount;
                var keys = new byte[64];
                StepSkippedFrames(keys, 5);
                int outParticlesAt5 = psOut.particleCount;
                int inParticlesAt5 = psIn.particleCount;
                StepSkippedFrames(keys, 15);

                Assert.Equal(flushesBefore, GfxStream.FlushCount);
                Assert.True(visRenderer.isVisible, "In-view renderer must be visible during skipped ticks");
                Assert.Equal(1, tracker.BecameVisibleCount);
                Assert.Equal(0, tracker.BecameInvisibleCount);
                Assert.True(group.IsVisible(0), "In-view CullingGroup sphere must be visible during skipped ticks");
                Assert.False(group.IsVisible(1), "Out-of-view CullingGroup sphere must remain invisible");
                Assert.True(boneIn.localPosition.x > 0.1f, $"In-view CullUpdateTransforms bone must advance, got x={boneIn.localPosition.x}");
                Assert.Equal(0f, boneOut.localPosition.x, 4);
                Assert.True(psIn.particleCount > inParticlesAt5 + 10, $"In-view PauseAndCatchup ParticleSystem must keep emitting, got {inParticlesAt5} -> {psIn.particleCount}");
                Assert.Equal(outParticlesAt5, psOut.particleCount);

                // Control: moving subject and sphere 0 behind the camera must trigger OnBecameInvisible
                // and clear isVisible during subsequent skipped ticks (not stay stale).
                visGo.transform.position = new Vector3(0f, 0f, -50f);
                spheres[0].position = new Vector3(0f, 0f, -50f);
                StepSkippedFrames(keys, 2);

                Assert.Equal(flushesBefore, GfxStream.FlushCount);
                Assert.False(visRenderer.isVisible, "Renderer moved out of frustum must become invisible during skipped ticks");
                Assert.Equal(1, tracker.BecameInvisibleCount);
                Assert.False(group.IsVisible(0), "CullingGroup sphere moved out of frustum must become invisible");

                // Moving back into view must fire OnBecameVisible again.
                visGo.transform.position = Vector3.zero;
                StepSkippedFrames(keys, 1);
                Assert.True(visRenderer.isVisible);
                Assert.Equal(2, tracker.BecameVisibleCount);
                Assert.Equal(flushesBefore, GfxStream.FlushCount);
            }
            finally
            {
                group?.Dispose();
                if (graphIn.IsValid()) graphIn.Destroy();
                if (graphOut.IsValid()) graphOut.Destroy();
                if (psOutGo != null) Object.DestroyImmediate(psOutGo);
                if (psInGo != null) Object.DestroyImmediate(psInGo);
                if (animOutGo != null) Object.DestroyImmediate(animOutGo);
                if (animInGo != null) Object.DestroyImmediate(animInGo);
                if (visGo != null) Object.DestroyImmediate(visGo);
                if (camGo != null) Object.DestroyImmediate(camGo);
                if (cube != null) Object.DestroyImmediate(cube);
                if (clip != null) Object.DestroyImmediate(clip);
                GraphicsSettings.defaultRenderPipeline = prevPipeline;
                QualitySettings.renderPipeline = prevQualityPipeline;
                EditorSession.IsPlaying = prevPlaying;
                bootedField.SetValue(null, prevBooted);
                PlayerLoopDriver.CurrentLoop = prevLoop;
            }
        }

        [Fact]
        public void SkipRenderTickUpdatesSrpVisibilityWithoutInvokingRenderPipeline()
        {
            var bootedField = typeof(PlayerLoopDriver).GetField("s_Booted", StaticPrivate);
            var prevBooted = bootedField.GetValue(null);
            var prevLoop = PlayerLoopDriver.CurrentLoop;
            bool prevPlaying = EditorSession.IsPlaying;
            var prevPipeline = GraphicsSettings.defaultRenderPipeline;
            var prevQualityPipeline = QualitySettings.renderPipeline;
            CountingPipelineAsset asset = null;
            GameObject camGo = null;
            GameObject inGo = null;
            GameObject outGo = null;
            GameObject psGo = null;
            Mesh cube = null;
            try
            {
                QualitySettings.renderPipeline = null;
                asset = ScriptableObject.CreateInstance<CountingPipelineAsset>();
                GraphicsSettings.defaultRenderPipeline = asset;
                FrameBuilder.EnsureRegistered();
                CanvasSystem.EnsureRegistered();
                PlayerLoopDriver.CurrentLoop = PlayerLoopDriver.DefaultLoop();
                bootedField.SetValue(null, true);
                EditorSession.IsPlaying = true;

                camGo = new GameObject("Main Camera") { tag = "MainCamera" };
                var cam = camGo.AddComponent<Camera>();
                cam.transform.position = new Vector3(0f, 0f, -10f);
                cam.transform.rotation = Quaternion.identity;
                cam.nearClipPlane = 0.3f;
                cam.farClipPlane = 100f;
                cam.fieldOfView = 60f;

                cube = CreateUnitCubeMesh();
                inGo = new GameObject("SrpInView");
                inGo.transform.position = Vector3.zero;
                inGo.AddComponent<MeshFilter>().sharedMesh = cube;
                var rIn = inGo.AddComponent<MeshRenderer>();
                var tracker = inGo.AddComponent<VisibilityCallbackTracker>();

                outGo = new GameObject("SrpOutOfView");
                outGo.transform.position = new Vector3(0f, 0f, -50f);
                outGo.AddComponent<MeshFilter>().sharedMesh = cube;
                var rOut = outGo.AddComponent<MeshRenderer>();

                psGo = new GameObject("SrpPsInView");
                psGo.transform.position = Vector3.zero;
                var ps = psGo.AddComponent<ParticleSystem>();
                var main = ps.main;
                main.cullingMode = ParticleSystemCullingMode.PauseAndCatchup;
                main.startSpeed = 0f;
                var em = ps.emission;
                em.rateOverTime = 120f;
                ps.Play();

                long flushesBefore = GfxStream.FlushCount;
                var keys = new byte[64];
                StepSkippedFrames(keys, 15);

                Assert.Equal(flushesBefore, GfxStream.FlushCount);
                Assert.Equal(0, asset.Pipeline?.RenderCalls ?? 0);
                Assert.True(rIn.isVisible, "In-view SRP renderer must be visible during skipped ticks");
                Assert.False(rOut.isVisible, "Out-of-view SRP renderer must stay invisible");
                Assert.Equal(1, tracker.BecameVisibleCount);
                Assert.True(ps.particleCount > 0, $"In-view SRP PauseAndCatchup ParticleSystem must emit, got {ps.particleCount}");

                // Move out of frustum and verify OnBecameInvisible triggers under SRP skip-render.
                inGo.transform.position = new Vector3(0f, 0f, -50f);
                StepSkippedFrames(keys, 2);
                Assert.False(rIn.isVisible);
                Assert.Equal(1, tracker.BecameInvisibleCount);
                Assert.Equal(flushesBefore, GfxStream.FlushCount);
                Assert.Equal(0, asset.Pipeline?.RenderCalls ?? 0);
            }
            finally
            {
                if (psGo != null) Object.DestroyImmediate(psGo);
                if (outGo != null) Object.DestroyImmediate(outGo);
                if (inGo != null) Object.DestroyImmediate(inGo);
                if (camGo != null) Object.DestroyImmediate(camGo);
                if (cube != null) Object.DestroyImmediate(cube);
                GraphicsSettings.defaultRenderPipeline = prevPipeline;
                QualitySettings.renderPipeline = prevQualityPipeline;
                RenderPipelineManager.CleanupRenderPipeline();
                if (asset != null) Object.DestroyImmediate(asset);
                EditorSession.IsPlaying = prevPlaying;
                bootedField.SetValue(null, prevBooted);
                PlayerLoopDriver.CurrentLoop = prevLoop;
            }
        }

        [Theory]
        [InlineData(false)]
        [InlineData(true)]
        public void SkipRenderTickUpdatesOffCameraShadowCasterVisibilityAndAnimators(bool useSrp)
        {
            var bootedField = typeof(PlayerLoopDriver).GetField("s_Booted", StaticPrivate);
            var prevBooted = bootedField.GetValue(null);
            var prevLoop = PlayerLoopDriver.CurrentLoop;
            bool prevPlaying = EditorSession.IsPlaying;
            var prevPipeline = GraphicsSettings.defaultRenderPipeline;
            var prevQualityPipeline = QualitySettings.renderPipeline;
            var prevShadows = QualitySettings.shadows;
            float prevShadowDist = QualitySettings.shadowDistance;
            CountingPipelineAsset asset = null;
            GameObject camGo = null;
            GameObject lightGo = null;
            GameObject casterGo = null;
            GameObject noCastGo = null;
            Mesh cube = null;
            AnimationClip clip = null;
            PlayableGraph casterGraph = default;
            PlayableGraph noCastGraph = default;
            try
            {
                QualitySettings.renderPipeline = null;
                QualitySettings.shadows = ShadowQuality.All;
                QualitySettings.shadowDistance = 30f;
                if (useSrp)
                {
                    asset = ScriptableObject.CreateInstance<CountingPipelineAsset>();
                    asset.shadowDistance = 30f;
                    asset.supportsMainLightShadows = true;
                    GraphicsSettings.defaultRenderPipeline = asset;
                }
                else
                {
                    GraphicsSettings.defaultRenderPipeline = null;
                }

                FrameBuilder.EnsureRegistered();
                CanvasSystem.EnsureRegistered();
                PlayerLoopDriver.CurrentLoop = PlayerLoopDriver.DefaultLoop();
                bootedField.SetValue(null, true);
                EditorSession.IsPlaying = true;

                camGo = new GameObject("Main Camera") { tag = "MainCamera" };
                var cam = camGo.AddComponent<Camera>();
                cam.transform.position = new Vector3(0f, 0f, -10f);
                cam.transform.rotation = Quaternion.identity;
                cam.nearClipPlane = 0.3f;
                cam.farClipPlane = 100f;
                cam.fieldOfView = 60f;

                // Overhead directional light casting shadows straight down into the camera's view.
                lightGo = new GameObject("Sun");
                lightGo.transform.rotation = Quaternion.Euler(90f, 0f, 0f);
                var sun = lightGo.AddComponent<Light>();
                sun.type = LightType.Directional;
                sun.intensity = 1f;
                sun.shadows = LightShadows.Soft;

                cube = CreateUnitCubeMesh();
                clip = CreateBoneSlideClip();

                // Positioned directly above the view frustum (y=12, z=0 -> outside 60 deg FOV at distance 10,
                // where frustum half-height is ~5.77), so it is ONLY visible as a directional shadow caster.
                casterGo = new GameObject("OffCameraShadowCaster");
                casterGo.transform.position = new Vector3(0f, 12f, 0f);
                casterGo.AddComponent<MeshFilter>().sharedMesh = cube;
                var casterRenderer = casterGo.AddComponent<MeshRenderer>();
                casterRenderer.shadowCastingMode = ShadowCastingMode.On;
                var casterBone = new GameObject("Bone").transform;
                casterBone.SetParent(casterGo.transform, false);
                var casterAnim = casterGo.AddComponent<Animator>();
                casterAnim.cullingMode = AnimatorCullingMode.CullUpdateTransforms;
                casterGraph = PlayableGraph.Create("SkipShadowCasterAnim");
                casterGraph.SetTimeUpdateMode(DirectorUpdateMode.GameTime);
                AnimationPlayableOutput.Create(casterGraph, "Anim", casterAnim)
                    .SetSourcePlayable(AnimationClipPlayable.Create(casterGraph, clip));
                casterGraph.Play();

                // Control at the exact same off-camera position with ShadowCastingMode.Off.
                noCastGo = new GameObject("OffCameraNonCaster");
                noCastGo.transform.position = new Vector3(0f, 12f, 0f);
                noCastGo.AddComponent<MeshFilter>().sharedMesh = cube;
                var noCastRenderer = noCastGo.AddComponent<MeshRenderer>();
                noCastRenderer.shadowCastingMode = ShadowCastingMode.Off;
                var noCastBone = new GameObject("Bone").transform;
                noCastBone.SetParent(noCastGo.transform, false);
                var noCastAnim = noCastGo.AddComponent<Animator>();
                noCastAnim.cullingMode = AnimatorCullingMode.CullUpdateTransforms;
                noCastGraph = PlayableGraph.Create("SkipNonCasterAnim");
                noCastGraph.SetTimeUpdateMode(DirectorUpdateMode.GameTime);
                AnimationPlayableOutput.Create(noCastGraph, "Anim", noCastAnim)
                    .SetSourcePlayable(AnimationClipPlayable.Create(noCastGraph, clip));
                noCastGraph.Play();

                long flushesBefore = GfxStream.FlushCount;
                var keys = new byte[64];
                StepSkippedFrames(keys, 15);

                Assert.Equal(flushesBefore, GfxStream.FlushCount);
                if (useSrp) Assert.Equal(0, asset.Pipeline?.RenderCalls ?? 0);
                Assert.True(casterRenderer.isVisible, "Off-camera shadow caster must be visible during skipped ticks");
                Assert.True(casterBone.localPosition.x > 0.2f,
                    $"Off-camera shadow caster CullUpdateTransforms bone must advance, got {casterBone.localPosition.x}");
                Assert.False(noCastRenderer.isVisible, "Off-camera ShadowCastingMode.Off control must stay invisible");
                Assert.Equal(0f, noCastBone.localPosition.x, 4);

                // Control: disabling shadows makes the off-camera caster invisible.
                if (useSrp) asset.supportsMainLightShadows = false;
                else QualitySettings.shadows = ShadowQuality.Disable;
                StepSkippedFrames(keys, 2);
                Assert.False(casterRenderer.isVisible, "Off-camera caster must become invisible when shadows are disabled");
                Assert.Equal(flushesBefore, GfxStream.FlushCount);
            }
            finally
            {
                if (casterGraph.IsValid()) casterGraph.Destroy();
                if (noCastGraph.IsValid()) noCastGraph.Destroy();
                if (noCastGo != null) Object.DestroyImmediate(noCastGo);
                if (casterGo != null) Object.DestroyImmediate(casterGo);
                if (lightGo != null) Object.DestroyImmediate(lightGo);
                if (camGo != null) Object.DestroyImmediate(camGo);
                if (clip != null) Object.DestroyImmediate(clip);
                if (cube != null) Object.DestroyImmediate(cube);
                QualitySettings.shadows = prevShadows;
                QualitySettings.shadowDistance = prevShadowDist;
                GraphicsSettings.defaultRenderPipeline = prevPipeline;
                QualitySettings.renderPipeline = prevQualityPipeline;
                RenderPipelineManager.CleanupRenderPipeline();
                if (asset != null) Object.DestroyImmediate(asset);
                EditorSession.IsPlaying = prevPlaying;
                bootedField.SetValue(null, prevBooted);
                PlayerLoopDriver.CurrentLoop = prevLoop;
            }
        }

        sealed class LightMutatingVisibilityCallback : MonoBehaviour
        {
            public Camera ObservedCamera;
            public int VisibleCount;
            public GameObject SpawnedLightGo;
            public Camera CameraToDisable;
            public bool SpawnLight;

            void OnBecameVisible()
            {
                VisibleCount++;
                ObservedCamera = Camera.current;
                if (SpawnLight && SpawnedLightGo == null)
                {
                    SpawnedLightGo = new GameObject("CallbackSpawnedLight");
                    var l = SpawnedLightGo.AddComponent<Light>();
                    l.type = LightType.Directional;
                    l.shadows = LightShadows.Hard;
                }
                if (CameraToDisable != null)
                    CameraToDisable.enabled = false;
            }
        }

        [Fact]
        public void SkipRenderTickHardensCallbacksVertexLitAndPipelineSwitch()
        {
            var bootedField = typeof(PlayerLoopDriver).GetField("s_Booted", StaticPrivate);
            var prevBooted = bootedField.GetValue(null);
            var prevLoop = PlayerLoopDriver.CurrentLoop;
            bool prevPlaying = EditorSession.IsPlaying;
            var prevPipeline = GraphicsSettings.defaultRenderPipeline;
            var prevQualityPipeline = QualitySettings.renderPipeline;
            var prevShadows = QualitySettings.shadows;
            float prevShadowDist = QualitySettings.shadowDistance;
            CountingPipelineAsset asset = null;
            GameObject camGo = null;
            GameObject lightGo = null;
            GameObject casterGo = null;
            GameObject inViewGo = null;
            LightMutatingVisibilityCallback casterCb = null;
            Mesh cube = null;
            try
            {
                QualitySettings.renderPipeline = null;
                QualitySettings.shadows = ShadowQuality.All;
                QualitySettings.shadowDistance = 30f;
                // Simulate switching back from SRP to Built-In without invoking RenderPipelineManager.Render().
                asset = ScriptableObject.CreateInstance<CountingPipelineAsset>();
                GraphicsSettings.defaultRenderPipeline = asset;
                Assert.True(RenderPipelineManager.TryPrepareRenderPipeline(asset));
                GraphicsSettings.defaultRenderPipeline = null;
                Assert.NotNull(RenderPipelineManager.currentPipeline);

                FrameBuilder.EnsureRegistered();
                CanvasSystem.EnsureRegistered();
                PlayerLoopDriver.CurrentLoop = PlayerLoopDriver.DefaultLoop();
                bootedField.SetValue(null, true);
                EditorSession.IsPlaying = true;

                camGo = new GameObject("Main Camera") { tag = "MainCamera" };
                var cam = camGo.AddComponent<Camera>();
                cam.transform.position = new Vector3(0f, 0f, -10f);
                cam.transform.rotation = Quaternion.identity;
                cam.nearClipPlane = 0.3f;
                cam.farClipPlane = 100f;
                cam.fieldOfView = 60f;

                lightGo = new GameObject("Sun");
                lightGo.transform.rotation = Quaternion.Euler(90f, 0f, 0f);
                var sun = lightGo.AddComponent<Light>();
                sun.type = LightType.Directional;
                sun.intensity = 1f;
                sun.shadows = LightShadows.Soft;

                cube = CreateUnitCubeMesh();
                casterGo = new GameObject("CallbackShadowCaster");
                casterGo.transform.position = new Vector3(0f, 12f, 0f);
                casterGo.AddComponent<MeshFilter>().sharedMesh = cube;
                var casterRenderer = casterGo.AddComponent<MeshRenderer>();
                casterCb = casterGo.AddComponent<LightMutatingVisibilityCallback>();
                casterCb.SpawnLight = true;

                // VertexLit cameras skip shadows in Built-In RP, so off-camera caster must stay invisible.
                cam.renderingPath = RenderingPath.VertexLit;
                var keys = new byte[64];
                StepSkippedFrames(keys, 2);
                Assert.False(casterRenderer.isVisible, "VertexLit camera must not mark off-camera shadow casters visible");
                Assert.Equal(0, casterCb.VisibleCount);

                // Switching to Forward enables Built-In shadow culling; spawning a Light inside
                // OnBecameVisible must not throw InvalidOperationException, and Camera.current must be bound.
                cam.renderingPath = RenderingPath.Forward;
                StepSkippedFrames(keys, 2);
                Assert.True(casterRenderer.isVisible, "Forward camera must mark off-camera shadow caster visible after SRP->Built-In switch");
                Assert.Equal(1, casterCb.VisibleCount);
                Assert.Same(cam, casterCb.ObservedCamera);
                Assert.NotNull(casterCb.SpawnedLightGo);
                Assert.Null(Camera.current);

                // Disabling the camera inside OnBecameVisible during camera culling must not throw
                // when transitioning into the shadow pass.
                inViewGo = new GameObject("DisablingCameraInCallback");
                inViewGo.transform.position = Vector3.zero;
                inViewGo.AddComponent<MeshFilter>().sharedMesh = cube;
                inViewGo.AddComponent<MeshRenderer>();
                var disableCb = inViewGo.AddComponent<LightMutatingVisibilityCallback>();
                disableCb.CameraToDisable = cam;
                StepSkippedFrames(keys, 1);
                Assert.Equal(1, disableCb.VisibleCount);
                Assert.Same(cam, disableCb.ObservedCamera);
                Assert.False(cam.enabled);
                Assert.Null(Camera.current);
            }
            finally
            {
                if (casterCb?.SpawnedLightGo != null) Object.DestroyImmediate(casterCb.SpawnedLightGo);
                if (inViewGo != null) Object.DestroyImmediate(inViewGo);
                if (casterGo != null) Object.DestroyImmediate(casterGo);
                if (lightGo != null) Object.DestroyImmediate(lightGo);
                if (camGo != null) Object.DestroyImmediate(camGo);
                if (cube != null) Object.DestroyImmediate(cube);
                QualitySettings.shadows = prevShadows;
                QualitySettings.shadowDistance = prevShadowDist;
                GraphicsSettings.defaultRenderPipeline = prevPipeline;
                QualitySettings.renderPipeline = prevQualityPipeline;
                RenderPipelineManager.CleanupRenderPipeline();
                if (asset != null) Object.DestroyImmediate(asset);
                EditorSession.IsPlaying = prevPlaying;
                bootedField.SetValue(null, prevBooted);
                PlayerLoopDriver.CurrentLoop = prevLoop;
            }
        }
    }
}
