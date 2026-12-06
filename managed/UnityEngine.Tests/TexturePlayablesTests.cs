using System;
using UnityEngine.Experimental.Playables;
using UnityEngine.Playables;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>The experimental texture playables' answers (tests/projects/texplayables,
    /// tests/projects/texplayablesdraw).</summary>
    [Collection("Frames")]
    public sealed class TexturePlayablesTests
    {
        [Fact]
        public void ThePlayablesKeepWhatTheyAreGivenWithTheirInputs()
        {
            var graph = PlayableGraph.Create("Texture");
            try
            {
                var camera = new GameObject("Camera").AddComponent<Camera>();
                var cam = CameraPlayable.Create(graph, camera);
                Assert.Same(camera, cam.GetCamera());
                Assert.Equal(0, ((Playable)cam).GetInputCount());
                Assert.Equal(typeof(CameraPlayable), ((Playable)cam).GetPlayableType());
                cam.SetCamera(null);
                Assert.Null(cam.GetCamera());
                var effect = MaterialEffectPlayable.Create(graph, null);
                Assert.Equal(-1, effect.GetPass());
                effect.SetPass(5);
                Assert.Equal(5, effect.GetPass());
                Assert.Equal(2, ((Playable)TextureMixerPlayable.Create(graph)).GetInputCount());
                var ex = Assert.Throws<InvalidCastException>(() => (MaterialEffectPlayable)(Playable)cam);
                Assert.Equal("Can't set handle: the playable is not an MaterialEffectPlayable.", ex.Message);
                Object.DestroyImmediate(camera.gameObject);
            }
            finally { graph.Destroy(); }
        }

        static int Hits(string member) => System.Linq.Enumerable.FirstOrDefault(Unbound.Runtime.Stubs.HitReport(), h => h.Key == member).Value;

        static byte[] RectBytes(Rect r)
        {
            var bytes = new byte[16];
            BitConverter.TryWriteBytes(bytes.AsSpan(0, 4), r.x);
            BitConverter.TryWriteBytes(bytes.AsSpan(4, 4), r.y);
            BitConverter.TryWriteBytes(bytes.AsSpan(8, 4), r.width);
            BitConverter.TryWriteBytes(bytes.AsSpan(12, 4), r.height);
            return bytes;
        }

        static bool ContainsBytes(ReadOnlySpan<byte> haystack, ReadOnlySpan<byte> needle) =>
            haystack.IndexOf(needle) >= 0;

        [Fact]
        public void EvaluatingATextureOutputWithASourceSaysItDoesNotDrawOnUnmeasuredRelease()
        {
            using var release = TestRelease.Pin(TestRelease.Unmeasured);
            var prevDevice = Unbound.Runtime.GraphicsDeviceProfile.Current;
            var graph = PlayableGraph.Create("Texture");
            try
            {
                var key = Unbound.Runtime.Playables.TextureOutputs.DrawingKey;
                Unbound.Runtime.Stubs.Forget(key);
                // A director's binding gives the output no target: it still says so on unmeasured releases.
                var output = TexturePlayableOutput.Create(graph, "Out", null);
                graph.Evaluate();
                Assert.Equal(0, Hits(key));
                ((PlayableOutput)output).SetSourcePlayable(CameraPlayable.Create(graph, null));
                graph.Evaluate();
                Assert.Equal(1, Hits(key));

                // Metal also keeps the unmeasured-release notice outside Unity 6000.0.
                Unbound.Runtime.Stubs.Forget(key);
                Unbound.Runtime.GraphicsDeviceProfile.Select("Metal");
                graph.Evaluate();
                Assert.Equal(1, Hits(key));
            }
            finally
            {
                Unbound.Runtime.GraphicsDeviceProfile.Select(prevDevice.Type.ToString());
                graph.Destroy();
            }
        }

        [Fact]
        public void MeasuredTextureOutputDrawingPreservesAndUpdatesActiveTargetAndReleasesTemporaries()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            var prevDevice = Unbound.Runtime.GraphicsDeviceProfile.Current;
            var key = Unbound.Runtime.Playables.TextureOutputs.DrawingKey;
            const string nonLdrKey = "CameraPlayable non-LDR targetTexture format";
            const string nonMainTexKey = "MaterialEffectPlayable non-_MainTex first texture property";
            const string delayKey = "TexturePlayableOutput node delay";
            const string unmeasuredDeviceKey = "TexturePlayableOutput unmeasured device";
            Unbound.Runtime.Stubs.Forget(key);
            Unbound.Runtime.Stubs.Forget(nonLdrKey);
            Unbound.Runtime.Stubs.Forget(nonMainTexKey);
            Unbound.Runtime.Stubs.Forget(delayKey);
            Unbound.Runtime.Stubs.Forget(unmeasuredDeviceKey);

            var rtCam = new RenderTexture(8, 8, 0);
            var rtArgbCam = new RenderTexture(8, 8, 0, RenderTextureFormat.ARGB32);
            var rtHdr = new RenderTexture(8, 8, 0, RenderTextureFormat.ARGBHalf);
            var rtOut8 = new RenderTexture(8, 8, 0);
            var rtOut16 = new RenderTexture(16, 16, 0);
            var rtSentinel = new RenderTexture(4, 4, 0);
            var rtStandIn = new RenderTexture(4, 4, 0);
            rtCam.Create();
            rtArgbCam.Create();
            rtHdr.Create();
            rtOut8.Create();
            rtOut16.Create();
            rtSentinel.Create();
            rtStandIn.Create();

            var camGo = new GameObject("TexPlayableTestCam");
            var cam = camGo.AddComponent<Camera>();
            cam.enabled = false;
            cam.targetTexture = rtCam;

            var argbCamGo = new GameObject("TexPlayableArgbCam");
            var argbCam = argbCamGo.AddComponent<Camera>();
            argbCam.enabled = false;
            argbCam.targetTexture = rtArgbCam;

            var hdrCamGo = new GameObject("TexPlayableHdrCam");
            var hdrCam = hdrCamGo.AddComponent<Camera>();
            hdrCam.enabled = false;
            hdrCam.targetTexture = rtHdr;

            var mat = new Material(Shader.Find("Hidden/BlitCopy"));
            var nonMainShader = Shader.Create("UnboundTest/NonMainFirstTex", 2000);
            nonMainShader.m_Properties.Clear();
            nonMainShader.m_Properties.Add(new ShaderPropertyInfo
            {
                Name = "_AltTex",
                Type = Rendering.ShaderPropertyType.Texture,
            });
            var nonMainMat = new Material(nonMainShader);
            var standaloneGt = new Rendering.GraphicsTexture(new Rendering.GraphicsTextureDescriptor(
                4, 4, 1, 0, Experimental.Rendering.GraphicsFormat.R8G8B8A8_UNorm, Rendering.TextureDimension.Tex2D,
                1, 1, Rendering.GraphicsTextureDescriptorFlags.RenderTarget));
            var graph = PlayableGraph.Create("TextureDraw");
            var prevStandIn = RenderTexture.ScreenStandIn;
            try
            {
                // Unmeasured backends (e.g. Vulkan) on Unity 6000.0 use the portable path with a loud Stubs.Ignored notice.
                Unbound.Runtime.GraphicsDeviceProfile.Select("Vulkan");
                var cp = CameraPlayable.Create(graph, cam);
                var cpEff = CameraPlayable.Create(graph, cam);
                var eff = MaterialEffectPlayable.Create(graph, mat, 0);
                eff.SetInputCount(1);
                graph.Connect(cpEff, 0, eff, 0);
                var mixer = TextureMixerPlayable.Create(graph);
                graph.Connect(cp, 0, mixer, 0);
                mixer.SetInputWeight(0, 0.5f);

                var output = TexturePlayableOutput.Create(graph, "Out", rtOut8);
                output.SetSourcePlayable(cp);
                graph.Evaluate();
                Assert.Equal(0, Hits(key));
                Assert.Equal(1, Hits(unmeasuredDeviceKey));

                // Metal measured path runs drawing without either notice and accepts both Default (BGRA) and ARGB32 (RGBA) LDR camera targets.
                Unbound.Runtime.Stubs.Forget(unmeasuredDeviceKey);
                Unbound.Runtime.Stubs.Forget(nonLdrKey);
                Unbound.Runtime.GraphicsDeviceProfile.Select("Metal");
                var cpMetalArgb = CameraPlayable.Create(graph, argbCam);
                output.SetSourcePlayable(cpMetalArgb);
                graph.Evaluate();
                Assert.Equal(0, Hits(key));
                Assert.Equal(0, Hits(unmeasuredDeviceKey));
                Assert.Equal(0, Hits(nonLdrKey));
                var cpMetalDefault = CameraPlayable.Create(graph, cam);
                var rtMetalDefault = new RenderTexture(8, 8, 0, RenderTextureFormat.Default);
                rtMetalDefault.Create();
                try
                {
                    cam.targetTexture = rtMetalDefault;
                    output.SetSourcePlayable(cpMetalDefault);
                    graph.Evaluate();
                    Assert.Equal(0, Hits(unmeasuredDeviceKey));
                    Assert.Equal(0, Hits(nonLdrKey));
                }
                finally
                {
                    cam.targetTexture = rtCam;
                    Object.DestroyImmediate(rtMetalDefault);
                }
                // Non-LDR camera target on Metal still emits the loud non-LDR notice.
                var cpMetalHdr = CameraPlayable.Create(graph, hdrCam);
                output.SetSourcePlayable(cpMetalHdr);
                graph.Evaluate();
                Assert.Equal(1, Hits(nonLdrKey));
                Unbound.Runtime.Stubs.Forget(nonLdrKey);

                // OpenGLCore measured path runs drawing without either notice.
                Unbound.Runtime.Stubs.Forget(unmeasuredDeviceKey);
                Unbound.Runtime.GraphicsDeviceProfile.Select("OpenGLCore");
                output.SetSourcePlayable(cp);

                // Same-size copy preserves RenderTexture.active and emits neither notice.
                RenderTexture.active = rtSentinel;
                graph.Evaluate();
                Assert.Equal(0, Hits(key));
                Assert.Equal(0, Hits(unmeasuredDeviceKey));
                Assert.Same(rtSentinel, RenderTexture.active);

                // Different-size blit sets RenderTexture.active = target, clears scissor for the blit, and restores scissor.
                var scissor = new Rect(1, 2, 3, 4);
                var scissorBytes = RectBytes(scissor);
                var customViewport = new Rect(2, 3, 4, 5);
                output.SetTarget(rtOut16);
                RenderTexture.active = rtSentinel;
                Unbound.Runtime.GfxStream.Scissor(scissor);
                Unbound.Runtime.GfxStream.Flush();
                graph.Evaluate();
                var diffBlitRecorded = Unbound.Runtime.GfxStream.Recorded.ToArray();
                Assert.True(diffBlitRecorded.Length > 0);
                Assert.False(ContainsBytes(diffBlitRecorded, scissorBytes));
                Assert.Same(rtOut16, RenderTexture.active);
                Assert.Equal(scissor, Unbound.Runtime.GfxStream.Current.Scissor);

                // Fresh null camera clears target unclipped while preserving ActiveTarget == null (even with ScreenStandIn set), custom viewport, and scissor.
                var cpNull = CameraPlayable.Create(graph, null);
                output.SetTarget(rtOut8);
                output.SetSourcePlayable(cpNull);
                RenderTexture.ScreenStandIn = rtStandIn;
                RenderTexture.SetActiveQuietly(null);
                Unbound.Runtime.GfxStream.Viewport(customViewport);
                Unbound.Runtime.GfxStream.Scissor(scissor);
                Unbound.Runtime.GfxStream.Flush();
                graph.Evaluate();
                var clearRecorded = Unbound.Runtime.GfxStream.Recorded.ToArray();
                Assert.True(clearRecorded.Length > 0);
                Assert.False(ContainsBytes(clearRecorded, scissorBytes));
                Assert.Null(RenderTexture.ActiveTarget);
                Assert.Equal(customViewport, Unbound.Runtime.GfxStream.Current.Viewport);
                Assert.Equal(scissor, Unbound.Runtime.GfxStream.Current.Scissor);

                // MaterialEffectPlayable runs unclipped and preserves ActiveTarget == null (with ScreenStandIn), viewport, and scissor.
                output.SetSourcePlayable(eff);
                Unbound.Runtime.GfxStream.Flush();
                graph.Evaluate();
                var effRecorded = Unbound.Runtime.GfxStream.Recorded.ToArray();
                Assert.True(effRecorded.Length > 0);
                Assert.False(ContainsBytes(effRecorded, scissorBytes));
                var effNode = Unbound.Runtime.Playables.PlayableGraphData.Get(eff.GetHandle());
                var effKind = Assert.IsType<Unbound.Runtime.Playables.MaterialEffectKind>(effNode.Kind);
                Assert.NotNull(effKind.GetTexture());
                Assert.Null(RenderTexture.ActiveTarget);
                Assert.Equal(customViewport, Unbound.Runtime.GfxStream.Current.Viewport);
                Assert.Equal(scissor, Unbound.Runtime.GfxStream.Current.Scissor);

                // TextureMixerPlayable runs unclipped and preserves ActiveTarget == null (with ScreenStandIn), viewport, and scissor.
                output.SetSourcePlayable(mixer);
                Unbound.Runtime.GfxStream.Flush();
                graph.Evaluate();
                var mixRecorded = Unbound.Runtime.GfxStream.Recorded.ToArray();
                Assert.True(mixRecorded.Length > 0);
                Assert.False(ContainsBytes(mixRecorded, scissorBytes));
                Assert.Null(RenderTexture.ActiveTarget);
                Assert.Equal(customViewport, Unbound.Runtime.GfxStream.Current.Viewport);
                Assert.Equal(scissor, Unbound.Runtime.GfxStream.Current.Scissor);

                // Standalone GraphicsTexture.active is preserved across ClearTarget, MaterialEffectPlayable, and TextureMixerPlayable.
                Unbound.Runtime.GfxStream.Scissor(null);
                RenderTexture.ScreenStandIn = prevStandIn;
                Rendering.GraphicsTexture.active = standaloneGt;
                output.SetSourcePlayable(cpNull);
                graph.Evaluate();
                Assert.Same(standaloneGt, Rendering.GraphicsTexture.active);
                output.SetSourcePlayable(eff);
                graph.Evaluate();
                Assert.Same(standaloneGt, Rendering.GraphicsTexture.active);
                output.SetSourcePlayable(mixer);
                graph.Evaluate();
                Assert.Same(standaloneGt, Rendering.GraphicsTexture.active);
                RenderTexture.active = rtSentinel;

                // Paused parent skips descendant CameraPlayable processing.
                var cpUnderPaused = CameraPlayable.Create(graph, cam);
                var pausedEff = MaterialEffectPlayable.Create(graph, mat, 0);
                pausedEff.SetInputCount(1);
                graph.Connect(cpUnderPaused, 0, pausedEff, 0);
                pausedEff.Pause();
                output.SetSourcePlayable(pausedEff);
                graph.Evaluate();
                var cpUnderPausedKind = Assert.IsType<Unbound.Runtime.Playables.CameraPlayableKind>(
                    Unbound.Runtime.Playables.PlayableGraphData.Get(cpUnderPaused.GetHandle()).Kind);
                Assert.Null(cpUnderPausedKind.GetTexture());

                // Passthrough out-of-range port traverses nothing (matches sibling PlayableEngine traversals).
                var cpPass = CameraPlayable.Create(graph, cam);
                var passEff = MaterialEffectPlayable.Create(graph, mat, 0);
                passEff.SetInputCount(1);
                passEff.SetTraversalMode(PlayableTraversalMode.Passthrough);
                graph.Connect(cpPass, 0, passEff, 0);
                output.SetSourcePlayable(passEff, 1);
                graph.Evaluate();
                var cpPassKind = Assert.IsType<Unbound.Runtime.Playables.CameraPlayableKind>(
                    Unbound.Runtime.Playables.PlayableGraphData.Get(cpPass.GetHandle()).Kind);
                Assert.Null(cpPassKind.GetTexture());

                // Unmeasured cases emit loud Stubs.Ignored notices: non-zero Delay (including negative under a delayed parent), non-LDR CameraPlayable, non-_MainTex first prop.
                var cpDelayed = CameraPlayable.Create(graph, cam);
                cpDelayed.SetDelay(5.0);
                output.SetSourcePlayable(cpDelayed);
                graph.Evaluate();
                Assert.Equal(1, Hits(delayKey));
                var cpDelayedKind = Assert.IsType<Unbound.Runtime.Playables.CameraPlayableKind>(
                    Unbound.Runtime.Playables.PlayableGraphData.Get(cpDelayed.GetHandle()).Kind);
                Assert.Null(cpDelayedKind.GetTexture());

                var cpNegDelay = CameraPlayable.Create(graph, cam);
                cpNegDelay.SetDelay(-5.0);
                var delayedParent = MaterialEffectPlayable.Create(graph, mat, 0);
                delayedParent.SetInputCount(1);
                delayedParent.SetDelay(2.0);
                graph.Connect(cpNegDelay, 0, delayedParent, 0);
                output.SetSourcePlayable(delayedParent);
                graph.Evaluate();
                var cpNegDelayKind = Assert.IsType<Unbound.Runtime.Playables.CameraPlayableKind>(
                    Unbound.Runtime.Playables.PlayableGraphData.Get(cpNegDelay.GetHandle()).Kind);
                Assert.Null(cpNegDelayKind.GetTexture());

                var cpHdr = CameraPlayable.Create(graph, hdrCam);
                output.SetSourcePlayable(cpHdr);
                graph.Evaluate();
                Assert.Equal(1, Hits(nonLdrKey));

                var nonMainEff = MaterialEffectPlayable.Create(graph, nonMainMat, 0);
                nonMainEff.SetInputCount(1);
                var cpAlt = CameraPlayable.Create(graph, cam);
                graph.Connect(cpAlt, 0, nonMainEff, 0);
                output.SetSourcePlayable(nonMainEff);
                graph.Evaluate();
                Assert.Equal(1, Hits(nonMainTexKey));

                // Cached temporary RTs are released when nodes are destroyed or domain-reloaded.
                var cpNode = Unbound.Runtime.Playables.PlayableGraphData.Get(cp.GetHandle());
                var cpKind = Assert.IsType<Unbound.Runtime.Playables.CameraPlayableKind>(cpNode.Kind);
                Assert.NotNull(cpKind.GetTexture());
                graph.DestroyPlayable(cp);
                Assert.Null(cpKind.GetTexture());

                var mixerNode = Unbound.Runtime.Playables.PlayableGraphData.Get(mixer.GetHandle());
                var mixerKind = Assert.IsType<Unbound.Runtime.Playables.TextureMixerKind>(mixerNode.Kind);
                Assert.NotNull(mixerKind.GetTexture());
                Assert.NotNull(Shader.Find("Hidden/Compositing"));
                // Domain-reload cleanup via ForgetAll() releases remaining node temporary RTs.
                Unbound.Runtime.Playables.PlayableGraphData.ForgetAll();
                Assert.Null(mixerKind.GetTexture());
                Assert.Null(effKind.GetTexture());
                Assert.Equal(0, Hits(key));
            }
            finally
            {
                Unbound.Runtime.GfxStream.Scissor(null);
                RenderTexture.ScreenStandIn = prevStandIn;
                RenderTexture.active = null;
                Unbound.Runtime.GraphicsDeviceProfile.Select(prevDevice.Type.ToString());
                Unbound.Runtime.Stubs.Forget(key);
                Unbound.Runtime.Stubs.Forget(nonLdrKey);
                Unbound.Runtime.Stubs.Forget(nonMainTexKey);
                Unbound.Runtime.Stubs.Forget(delayKey);
                Unbound.Runtime.Stubs.Forget(unmeasuredDeviceKey);
                if (graph.IsValid()) graph.Destroy();
                standaloneGt.Dispose();
                Object.DestroyImmediate(camGo);
                Object.DestroyImmediate(argbCamGo);
                Object.DestroyImmediate(hdrCamGo);
                Object.DestroyImmediate(mat);
                Object.DestroyImmediate(nonMainMat);
                Object.DestroyImmediate(nonMainShader);
                Object.DestroyImmediate(rtCam);
                Object.DestroyImmediate(rtArgbCam);
                Object.DestroyImmediate(rtHdr);
                Object.DestroyImmediate(rtOut8);
                Object.DestroyImmediate(rtOut16);
                Object.DestroyImmediate(rtSentinel);
                Object.DestroyImmediate(rtStandIn);
            }
        }

        [Fact]
        public void TheTextureOutputHoldsItsTargetAndAnInvalidGraphThrows()
        {
            var graph = PlayableGraph.Create("Texture");
            try
            {
                var target = new RenderTexture(4, 4, 0);
                var output = TexturePlayableOutput.Create(graph, "Out", target);
                Assert.True(output.IsOutputValid());
                Assert.Same(target, output.GetTarget());
                Assert.Equal(1, graph.GetOutputCountByType<TexturePlayableOutput>());
                Assert.Equal(typeof(RenderTexture), TexturePlayableBinding.Create("s", null).outputTargetType);
                var ex = Assert.Throws<NullReferenceException>(() => TexturePlayableOutput.Create(default, "x", target));
                Assert.Equal("The PlayableGraph is null.", ex.Message);
                Assert.Throws<NullReferenceException>(() => CameraPlayable.Create(default, null));
                Object.DestroyImmediate(target);
            }
            finally { graph.Destroy(); }
        }
    }
}
