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

        [Fact]
        public void EvaluatingATextureOutputWithASourceSaysItDoesNotDrawOnUnmeasuredRelease()
        {
            using var release = TestRelease.Pin(TestRelease.Unmeasured);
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
            }
            finally { graph.Destroy(); }
        }

        [Fact]
        public void MeasuredTextureOutputDrawingPreservesAndUpdatesActiveTargetAndReleasesTemporaries()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            var key = Unbound.Runtime.Playables.TextureOutputs.DrawingKey;
            Unbound.Runtime.Stubs.Forget(key);

            var rtCam = new RenderTexture(8, 8, 0);
            var rtOut8 = new RenderTexture(8, 8, 0);
            var rtOut16 = new RenderTexture(16, 16, 0);
            var rtSentinel = new RenderTexture(4, 4, 0);
            rtCam.Create();
            rtOut8.Create();
            rtOut16.Create();
            rtSentinel.Create();

            var camGo = new GameObject("TexPlayableTestCam");
            var cam = camGo.AddComponent<Camera>();
            cam.enabled = false;
            cam.targetTexture = rtCam;

            var mat = new Material(Shader.Find("Hidden/BlitCopy"));
            var graph = PlayableGraph.Create("TextureDraw");
            try
            {
                var cp = CameraPlayable.Create(graph, cam);
                var eff = MaterialEffectPlayable.Create(graph, mat, 0);
                eff.SetInputCount(1);
                graph.Connect(cp, 0, eff, 0);
                var mixer = TextureMixerPlayable.Create(graph);
                graph.Connect(cp, 0, mixer, 0);
                mixer.SetInputWeight(0, 0.5f);

                var output = TexturePlayableOutput.Create(graph, "Out", rtOut8);
                output.SetSourcePlayable(cp);

                // Same-size copy preserves RenderTexture.active and does not hit Stubs.NotImplemented.
                RenderTexture.active = rtSentinel;
                graph.Evaluate();
                Assert.Equal(0, Hits(key));
                Assert.Same(rtSentinel, RenderTexture.active);

                // Different-size blit sets RenderTexture.active = target (matches cam.diffSizePreservesActive = false).
                output.SetTarget(rtOut16);
                RenderTexture.active = rtSentinel;
                graph.Evaluate();
                Assert.Same(rtOut16, RenderTexture.active);

                // Fresh null camera clears target while preserving RenderTexture.active.
                var cpNull = CameraPlayable.Create(graph, null);
                output.SetTarget(rtOut8);
                output.SetSourcePlayable(cpNull);
                RenderTexture.active = rtSentinel;
                graph.Evaluate();
                Assert.Same(rtSentinel, RenderTexture.active);

                // MaterialEffectPlayable and TextureMixerPlayable preserve RenderTexture.active on same-size copy.
                output.SetSourcePlayable(eff);
                RenderTexture.active = rtSentinel;
                graph.Evaluate();
                Assert.Same(rtSentinel, RenderTexture.active);

                output.SetSourcePlayable(mixer);
                RenderTexture.active = rtSentinel;
                graph.Evaluate();
                Assert.Same(rtSentinel, RenderTexture.active);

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
                Assert.Equal(0, Hits(key));
            }
            finally
            {
                RenderTexture.active = null;
                if (graph.IsValid()) graph.Destroy();
                Object.DestroyImmediate(camGo);
                Object.DestroyImmediate(mat);
                Object.DestroyImmediate(rtCam);
                Object.DestroyImmediate(rtOut8);
                Object.DestroyImmediate(rtOut16);
                Object.DestroyImmediate(rtSentinel);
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
