using System;
using System.Reflection;
using Unbound.Runtime;
using UnityEngine.SceneManagement;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("Frames")]
    public sealed class AsyncSessionTests : IDisposable
    {
        readonly Func<string, bool, System.Collections.Generic.List<(string, string)>> m_Finder = Resources.PackedFinder;

        public AsyncSessionTests()
        {
            SceneManagerInternal.ResetPending();
            Resources.PackedFinder = (_, _) => new();
        }

        public void Dispose()
        {
            Resources.PackedFinder = m_Finder;
            SceneManagerInternal.ResetPending();
        }

        static void Tick() => typeof(AsyncOperations).GetMethod("Run", BindingFlags.NonPublic | BindingFlags.Static).Invoke(null, null);

        [Fact]
        public void OnlyCurrentPlayCompletes()
        {
            int old = 0, current = 0;
            var stale = Resources.LoadAsync("before-stop");
            stale.completed += _ => old++;
            SceneRegistry.ClearPlayModeScenes();
            var next = Resources.LoadAsync("after-start");
            next.completed += _ => current++;
            Assert.Null(next.asset);
            Assert.False(next.isDone);
            Assert.Equal(0, current);
            SceneRegistry.EnsureActive();
            var other = SceneManager.CreateScene("another");
            SceneManager.SetActiveScene(other);
            try
            {
                Tick();
                Tick();
                Assert.False(stale.isDone);
                Assert.True(next.isDone);
                Assert.Equal((0, 1), (old, current));
                next.completed += _ => current++;
                Assert.Equal(2, current);
            }
            finally { SceneRegistry.ResetToUntitled(); }
        }

        [Fact]
        public void CompletedRequestStillAcceptsLateSubscribersAcrossReset()
        {
            int calls = 0;
            var request = Resources.LoadAsync("completed");
            request.completed += _ => calls++;
            Tick();
            SceneManagerInternal.ResetPending();
            Assert.True(request.isDone);
            request.completed += _ => calls++;
            Assert.Equal(2, calls);
        }

        static void PreloadFrame()
        {
            Time.s_FrameCount++;
            SceneManagerInternal.PreparePending();
            foreach (var action in PlayerLoopDriver.Registered(typeof(PlayerLoop.EarlyUpdate.UpdatePreloading))) action();
        }

        [Fact]
        public void ResourceStartedBySceneQueueResetWaitsForNextPreloadingPass()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            var saved = (EditorSession.IsPlaying, Time.s_FrameCount);
            try
            {
                EditorSession.IsPlaying = true;
                int calls = 0;
                ResourceRequest next = null;
                var first = Resources.UnloadUnusedAssets();
                first.completed += _ =>
                {
                    SceneManagerInternal.ResetPending();
                    next = Resources.LoadAsync("next");
                    next.completed += _ => calls++;
                };
                PreloadFrame();
                Assert.True(first.isDone);
                Assert.NotNull(next);
                Assert.False(next.isDone);
                Assert.Equal(0, calls);
                PreloadFrame();
                Assert.True(next.isDone);
                Assert.Equal(1, calls);
            }
            finally { (EditorSession.IsPlaying, Time.s_FrameCount) = saved; }
        }

        [Fact]
        public void ResetDuringDeliveryDiscardsRemainingWork()
        {
            int stale = 0, discarded = 0, current = 0;
            var first = Resources.LoadAsync("first");
            first.completed += _ =>
            {
                SceneRegistry.ClearPlayModeScenes();
                Resources.LoadAsync("next").completed += _ => current++;
                Tick();
            };
            first.completed += _ => stale++;
            var pending = Resources.LoadAsync("pending");
            pending.RequireState().OnDiscard = () => discarded++;
            pending.completed += _ => stale++;
            Tick();
            Assert.Equal((0, 1, 0), (stale, discarded, current));
            Tick();
            Assert.Equal((0, 1, 1), (stale, discarded, current));
        }

        [Fact]
        public void ResetDiscardsDeferredBundleOnce()
        {
            int discarded = 0, completed = 0;
            var request = AsyncOperation.BindState(new AssetBundleRequest(), new AssetBundleRequestState
            {
                IsReadyToComplete = () => false,
                OnDiscard = () => discarded++
            });
            request.completed += _ => completed++;
            AsyncOperations.CompleteNextFrame(request);
            Tick();
            Assert.False(request.isDone);
            SceneManagerInternal.ResetPending();
            SceneManagerInternal.ResetPending();
            Assert.Equal(1, discarded);
            Assert.Null(request.asset);
            Assert.False(request.isDone);
            Assert.Equal(0, completed);
        }

        [Theory]
        [InlineData(true)]
        [InlineData(false)]
        public void ResetWhileCompletingCannotRequeueOrForceAnOldResult(bool duringReadiness)
        {
            int discarded = 0, completed = 0, prepared = 0;
            var state = new AssetBundleCreateRequestState
            {
                IsReadyToComplete = () =>
                {
                    if (duringReadiness) SceneManagerInternal.ResetPending();
                    return !duringReadiness;
                },
                BeforeComplete = () => { prepared++; SceneManagerInternal.ResetPending(); },
                OnDiscard = () => discarded++
            };
            var op = AsyncOperation.BindState(new AssetBundleCreateRequest(), state);
            op.completed += _ => completed++;
            AsyncOperations.CompleteNextFrame(op);
            Tick();
            Assert.Equal(1, discarded);
            Tick();
            Assert.Null(op.assetBundle);
            Assert.False(op.isDone);
            Assert.Equal((1, 0, duringReadiness ? 0 : 1), (discarded, completed, prepared));
        }

        [Fact]
        public void SceneResetDuringCompletionKeepsOnlyNewRequests()
        {
            var queue = new SceneOperationQueue();
            int old = 0, current = 0;
            var first = new AsyncOperation();
            var next = new AsyncOperation();
            queue.Enqueue(first, null, () => { }, SceneOperationQueue.Kind.Load, async: false, frame: 0);
            first.completed += _ =>
            {
                queue.Clear();
                queue.Enqueue(next, null, () => { }, SceneOperationQueue.Kind.Load, async: false, frame: 1);
                next.completed += _ => current++;
            };
            first.completed += _ => old++;
            queue.Process(1);
            Assert.Equal((0, 0), (old, current));
            queue.Process(2);
            Assert.Equal((0, 1), (old, current));
        }

        [Fact]
        public void SceneResetDuringIntegrationSkipsCompletion()
        {
            int discarded = 0, completed = 0;
            var queue = new SceneOperationQueue();
            var op = new AsyncOperation();
            queue.Enqueue(op, null, queue.Clear, SceneOperationQueue.Kind.Load, async: false, frame: 0);
            op.RequireState().OnDiscard = () => discarded++;
            op.completed += _ => completed++;
            queue.Process(1);
            Assert.Equal((1, 0), (discarded, completed));
            Assert.False(op.isDone);
        }
    }
}
