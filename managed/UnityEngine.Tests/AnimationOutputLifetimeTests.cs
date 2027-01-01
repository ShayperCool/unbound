using System;
using System.Runtime.CompilerServices;
using Unbound.Runtime.Playables;
using UnityEngine.Animations;
using UnityEngine.Playables;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("Frames")]
    public sealed class AnimationOutputLifetimeTests
    {
        sealed class Receiver : INotificationReceiver
        {
            public void OnNotify(Playable origin, INotification notification, object context) { }
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        static (WeakReference graph, WeakReference payload) DestroyBoth(bool animatorFirst)
        {
            var owner = new GameObject();
            var animator = owner.AddComponent<Animator>();
            var graph = PlayableGraph.Create();
            var output = AnimationPlayableOutput.Create(graph, "motion", animator);
            var receiver = new Receiver();
            output.AddNotificationReceiver(receiver);
            var data = new WeakReference(PlayableGraphData.Get(graph));
            var payload = new WeakReference(receiver);
            Assert.Single(AnimationOutputs.Of(animator));
            if (animatorFirst) Object.DestroyImmediate(animator);
            graph.Destroy();
            PlayableGraphData.FlushDestroyed();
            if (!animatorFirst) Object.DestroyImmediate(animator);
            Object.DestroyImmediate(owner);
            Assert.Null(AnimationOutputs.Of(animator));
            return (data, payload);
        }

        [Theory]
        [InlineData(true)]
        [InlineData(false)]
        public void BothOrdersReleaseGraphAndReceiver(bool animatorFirst)
        {
            var (graph, payload) = DestroyBoth(animatorFirst);
            GC.Collect();
            GC.WaitForPendingFinalizers();
            GC.Collect();
            Assert.False(graph.IsAlive);
            Assert.False(payload.IsAlive);
        }

        [Fact]
        public void RetargetDestroyedAnimatorAndDisposeTwice()
        {
            var owner = new GameObject();
            var other = new GameObject();
            var old = owner.AddComponent<Animator>();
            var target = other.AddComponent<Animator>();
            var graph = PlayableGraph.Create();
            try
            {
                var first = AnimationPlayableOutput.Create(graph, "first", old);
                var second = AnimationPlayableOutput.Create(graph, "second", old);
                Assert.Equal(2, AnimationOutputs.Of(old).Count);
                Object.DestroyImmediate(old);
                first.SetTarget(null);
                Assert.Single(AnimationOutputs.Of(old));
                second.SetTarget(target);
                Assert.Null(AnimationOutputs.Of(old));
                Assert.Single(AnimationOutputs.Of(target));
                first.SetTarget(old);
                Assert.Null(AnimationOutputs.Of(old));
                Object.DestroyImmediate(target);
                var state = second.State;
                state.Dispose();
                state.Dispose();
                Assert.Null(AnimationOutputs.Of(target));
            }
            finally
            {
                graph.Destroy();
                PlayableGraphData.FlushDestroyed();
                Object.DestroyImmediate(owner);
                Object.DestroyImmediate(other);
            }
        }
    }
}
