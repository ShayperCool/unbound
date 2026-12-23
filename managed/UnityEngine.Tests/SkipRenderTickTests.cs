using System;
using System.Collections;
using System.Reflection;
using Unbound.Runtime;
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
    }
}
