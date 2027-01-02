#nullable enable
using System;
using System.Collections.Generic;
using Unbound.Runtime;
using UnityEngine;
using UnityEngine.SceneManagement;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("Serial")]
    public class BootPrefetchTests
    {
        [Fact]
        public void PreloadPlayerAssets_OverlapsFirstScenePrefetchAndPreservesGenerationOrder()
        {
            var prevCall = Native.CallOverride;
            var prevRefs = new List<(string Guid, long FileId)>(PreloadedAssets.Refs);
            var prevLoaded = PreloadedAssets.Loaded;
            bool prevAndroid = ProjectInfo.IsAndroidPlayer;
            bool prevDesktop = ProjectInfo.IsDesktopPlayer;
            bool prevIos = ProjectInfo.IsIosPlayer;
            var prevReader = SceneLoader.DocumentReader;

            try
            {
                ProjectInfo.IsAndroidPlayer = true;
                ProjectInfo.IsDesktopPlayer = false;
                ProjectInfo.IsIosPlayer = false;
                SceneLoader.DocumentReader = Native.LoadDocuments;
                SceneLoader.ClearBootScenePrefetch();

                var calls = new List<(string Method, string Request)>();
                ulong nextGen = 0;
                Native.CallOverride = (method, req) =>
                {
                    calls.Add((method, req));
                    if (method == "assets-prefetch")
                    {
                        nextGen++;
                        return $"{{\"generation\":{nextGen}}}";
                    }
                    if (method == "scene-prefetch")
                    {
                        nextGen++;
                        return $"{{\"generation\":{nextGen},\"guids\":[],\"warmPrefabs\":[]}}";
                    }
                    if (method == "scene-prefetch-clear")
                        return "true";
                    if (method == "asset-info")
                        throw new InvalidOperationException("native `asset-info` failed: missing");
                    throw new InvalidOperationException($"unexpected call: {method}");
                };

                AssetDatabaseRuntime.ClearInfoCache();
                PreloadedAssets.Refs.Clear();
                PreloadedAssets.Refs.Add(("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", 11400000));
                PreloadedAssets.Refs.Add(("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb", 11400000));
                PreloadedAssets.Refs.Add(("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA", 11400000)); // duplicate ignored

                PlayerLoopDriver.PreloadPlayerAssets(overlapFirstScene: "Assets/Scenes/Boot.unity");

                // 1) assets-prefetch runs first (gen=1), 2) scene-prefetch runs second (gen=2),
                // 3) PreloadPlayerAssets clears ONLY gen=1 so gen=2 stays warm for first-scene load.
                int idxAssets = calls.FindIndex(c => c.Method == "assets-prefetch");
                int idxScene = calls.FindIndex(c => c.Method == "scene-prefetch");
                int idxClear1 = calls.FindIndex(c => c.Method == "scene-prefetch-clear" && c.Request.Contains("\"generation\":1"));
                Assert.True(idxAssets >= 0, "expected assets-prefetch call");
                Assert.True(idxScene > idxAssets, "scene-prefetch must follow assets-prefetch so its generation survives preload clear");
                Assert.True(idxClear1 > idxScene, "preload clear must run after preloading finishes");
                Assert.DoesNotContain(calls, c => c.Method == "scene-prefetch-clear" && c.Request.Contains("\"generation\":2"));

                // SceneLoader.TryTakeBootScenePrefetch consumes gen=2 once (normalizing path slashes).
                Assert.True(SceneLoader.TryTakeBootScenePrefetch(@"Assets\Scenes\Boot.unity", out ulong takenGen));
                Assert.Equal(2UL, takenGen);
                Assert.False(SceneLoader.TryTakeBootScenePrefetch("Assets/Scenes/Boot.unity", out _));

                // Clearing after take must not emit an extra clear call.
                int countBefore = calls.Count;
                SceneLoader.ClearBootScenePrefetch();
                Assert.Equal(countBefore, calls.Count);

                // Control: unconsumed boot prefetch is cleaned up on ClearBootScenePrefetch().
                SceneLoader.BeginBootScenePrefetch("Assets/Scenes/Other.unity");
                SceneLoader.ClearBootScenePrefetch();
                Assert.Contains(calls, c => c.Method == "scene-prefetch-clear" && c.Request.Contains("\"generation\":3"));

                // Control: iOS player skips native scene-prefetch/assets-prefetch RPCs cleanly.
                ProjectInfo.IsAndroidPlayer = false;
                ProjectInfo.IsIosPlayer = true;
                int beforeIos = calls.Count;
                Assert.Equal(0UL, Native.PrefetchSceneAssets("Assets/Scenes/Boot.unity").Generation);
                Assert.Equal(0UL, Native.PrefetchAssets(new[] { "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa" }));
                Native.ClearScenePrefetch(0);
                Assert.Equal(beforeIos, calls.Count);
            }
            finally
            {
                SceneLoader.ClearBootScenePrefetch();
                SceneLoader.DocumentReader = prevReader;
                Native.CallOverride = prevCall;
                PreloadedAssets.Refs.Clear();
                PreloadedAssets.Refs.AddRange(prevRefs);
                PreloadedAssets.Loaded = prevLoaded;
                ProjectInfo.IsAndroidPlayer = prevAndroid;
                ProjectInfo.IsDesktopPlayer = prevDesktop;
                ProjectInfo.IsIosPlayer = prevIos;
                AssetDatabaseRuntime.ClearInfoCache();
            }
        }

        [Fact]
        public void SynchronousLoadScene_StartsBackgroundPrefetchAndHandsOffDocumentsWithoutMainThreadReload()
        {
            var prevCall = Native.CallOverride;
            var prevDocLoader = Native.DocumentLoaderOverride;
            var prevReader = SceneLoader.DocumentReader;
            var prevBuildScenes = new List<(string Path, string Guid)>(ProjectInfo.BuildScenes);
            string prevVersion = ProjectInfo.UnityVersion;
            bool prevAndroid = ProjectInfo.IsAndroidPlayer;
            bool prevDesktop = ProjectInfo.IsDesktopPlayer;
            bool prevIos = ProjectInfo.IsIosPlayer;

            try
            {
                ProjectInfo.UnityVersion = TestRelease.Measured;
                ProjectInfo.IsAndroidPlayer = true;
                ProjectInfo.IsDesktopPlayer = false;
                ProjectInfo.IsIosPlayer = false;
                SceneLoader.DocumentReader = Native.LoadDocuments;
                SceneManagerInternal.ResetPending();

                var prefetchStarted = new System.Threading.ManualResetEventSlim(false);
                var offMainCalled = new System.Threading.ManualResetEventSlim(false);
                int prefetchCalls = 0;
                int offMainCalls = 0;
                int mainThreadDocCalls = 0;
                int clearedGen42 = 0;
                int clearedGen43 = 0;
                int nextGen = 42;

                Native.CallOverride = (method, req) =>
                {
                    if (method == "scene-prefetch")
                    {
                        int gen = System.Threading.Interlocked.Increment(ref prefetchCalls) == 1 ? nextGen : nextGen + 1;
                        prefetchStarted.Set();
                        return $"{{\"generation\":{gen},\"guids\":[],\"warmPrefabs\":[]}}";
                    }
                    if (method == "scene-prefetch-clear")
                    {
                        if (req.Contains("42")) System.Threading.Interlocked.Increment(ref clearedGen42);
                        if (req.Contains("43")) System.Threading.Interlocked.Increment(ref clearedGen43);
                        return "true";
                    }
                    throw new InvalidOperationException($"unexpected call: {method}");
                };
                Native.DocumentLoaderOverride = key =>
                {
                    if (key.StartsWith("offmain:", StringComparison.Ordinal))
                    {
                        System.Threading.Interlocked.Increment(ref offMainCalls);
                        offMainCalled.Set();
                        return new List<YDocument>();
                    }
                    System.Threading.Interlocked.Increment(ref mainThreadDocCalls);
                    return new List<YDocument>();
                };

                ProjectInfo.BuildScenes.Clear();
                ProjectInfo.BuildScenes.Add(("Assets/Scenes/NextLevel.unity", "11111111111111111111111111111111"));

                // Calling synchronous LoadScene on frame N must kick off native scene-prefetch
                // and off-main document loading immediately, before frame N+1's preparation step.
                SceneManager.LoadScene("Assets/Scenes/NextLevel.unity", LoadSceneMode.Additive);

                Assert.True(prefetchStarted.Wait(TimeSpan.FromSeconds(2)),
                    "synchronous LoadScene must trigger scene-prefetch on frame N before frame N+1");
                Assert.True(offMainCalled.Wait(TimeSpan.FromSeconds(2)),
                    "synchronous LoadScene must trigger off-main document loading on frame N");

                // Advancing to frame N+1 and running PreparePending + ProcessPending must wait on
                // and consume the early off-main documents without triggering a redundant
                // main-thread LoadDocuments read, and clear generation 42 on completion.
                Time.BeginFrame(1.0 / 60.0);
                SceneManagerInternal.PreparePending();
                SceneManagerInternal.ProcessPending();
                Assert.Equal(1, System.Threading.Volatile.Read(ref prefetchCalls));
                Assert.Equal(1, System.Threading.Volatile.Read(ref offMainCalls));
                Assert.Equal(0, System.Threading.Volatile.Read(ref mainThreadDocCalls));
                Assert.True(System.Threading.Volatile.Read(ref clearedGen42) >= 1,
                    "completed synchronous LoadScene must clear prefetch generation 42");

                // Queue a second synchronous load and abort via ResetPending to confirm cleanup
                // releases generation 43 cleanly.
                prefetchStarted.Reset();
                offMainCalled.Reset();
                SceneManager.LoadScene("Assets/Scenes/NextLevel.unity", LoadSceneMode.Additive);
                Assert.True(prefetchStarted.Wait(TimeSpan.FromSeconds(2)));
                Assert.True(offMainCalled.Wait(TimeSpan.FromSeconds(2)));
                SceneManagerInternal.ResetPending();
                Assert.True(System.Threading.Volatile.Read(ref clearedGen43) >= 1,
                    "aborted synchronous LoadScene cleanup must clear prefetch generation 43");

                // Negative control: under an unmeasured release family (Compat.SceneAsyncPreparationMeasured == false),
                // synchronous LoadScene must NOT start early background prefetch or off-main doc loading on frame N.
                using (TestRelease.Pin(TestRelease.Unmeasured))
                {
                    Assert.False(Compat.SceneAsyncPreparationMeasured);
                    prefetchStarted.Reset();
                    offMainCalled.Reset();
                    int beforePrefetch = System.Threading.Volatile.Read(ref prefetchCalls);
                    int beforeOffMain = System.Threading.Volatile.Read(ref offMainCalls);
                    SceneManager.LoadScene("Assets/Scenes/NextLevel.unity", LoadSceneMode.Additive);
                    Assert.False(prefetchStarted.Wait(TimeSpan.FromMilliseconds(100)),
                        "unmeasured release must not start early sync scene-prefetch on frame N");
                    Assert.Equal(beforePrefetch, System.Threading.Volatile.Read(ref prefetchCalls));
                    Assert.Equal(beforeOffMain, System.Threading.Volatile.Read(ref offMainCalls));
                    SceneManagerInternal.ResetPending();
                }

                // Contract control: TryLoadDocumentsOffMain must never throw when DocumentLoaderOverride faults.
                Native.DocumentLoaderOverride = _ => throw new InvalidOperationException("simulated override fault");
                Assert.Null(Native.TryLoadDocumentsOffMain("Assets/Scenes/NextLevel.unity"));
            }
            finally
            {
                SceneManagerInternal.ResetPending();
                ProjectInfo.BuildScenes.Clear();
                ProjectInfo.BuildScenes.AddRange(prevBuildScenes);
                ProjectInfo.UnityVersion = prevVersion;
                SceneLoader.DocumentReader = prevReader;
                Native.DocumentLoaderOverride = prevDocLoader;
                Native.CallOverride = prevCall;
                ProjectInfo.IsAndroidPlayer = prevAndroid;
                ProjectInfo.IsDesktopPlayer = prevDesktop;
                ProjectInfo.IsIosPlayer = prevIos;
            }
        }

        [Fact]
        public void BeginBootScenePrefetch_DecodesDocumentsOffMainThreadAndHandsOffToReadDocuments()
        {
            var prevCall = Native.CallOverride;
            var prevDocLoader = Native.DocumentLoaderOverride;
            var prevReader = SceneLoader.DocumentReader;
            bool prevAndroid = ProjectInfo.IsAndroidPlayer;
            bool prevDesktop = ProjectInfo.IsDesktopPlayer;
            bool prevIos = ProjectInfo.IsIosPlayer;
            bool prevAllowOffMain = SceneLoader.AllowOffMainBootDocsInTests;

            try
            {
                ProjectInfo.IsAndroidPlayer = true;
                ProjectInfo.IsDesktopPlayer = false;
                ProjectInfo.IsIosPlayer = false;
                SceneLoader.DocumentReader = Native.LoadDocuments;
                SceneLoader.AllowOffMainBootDocsInTests = true;
                SceneLoader.ClearBootScenePrefetch();
                BuildSceneDocumentCache.Clear();

                int mainThreadId = Environment.CurrentManagedThreadId;
                int docLoadCalls = 0;
                int docLoadThreadId = 0;
                var loadedGate = new System.Threading.ManualResetEventSlim(false);
                var expectedDocs = new List<YDocument>();

                Native.CallOverride = (method, _) => method switch
                {
                    "scene-prefetch" => "{\"generation\":9,\"guids\":[],\"warmPrefabs\":[]}",
                    "scene-prefetch-clear" => "true",
                    _ => throw new InvalidOperationException($"unexpected call: {method}"),
                };
                Native.DocumentLoaderOverride = key =>
                {
                    Assert.Equal("offmain:Assets/Scenes/BootOffMain.unity", key);
                    System.Threading.Interlocked.Increment(ref docLoadCalls);
                    System.Threading.Volatile.Write(ref docLoadThreadId, Environment.CurrentManagedThreadId);
                    loadedGate.Set();
                    return expectedDocs;
                };

                SceneLoader.BeginBootScenePrefetch("Assets/Scenes/BootOffMain.unity");
                Assert.True(loadedGate.Wait(TimeSpan.FromSeconds(5)), "boot scene docs should decode off-main");
                Assert.NotEqual(mainThreadId, System.Threading.Volatile.Read(ref docLoadThreadId));
                Assert.Equal(1, System.Threading.Volatile.Read(ref docLoadCalls));

                // Consuming boot gen first (just like SceneLoader.LoadInto does) must still allow
                // ReadDocuments to claim the prefetched document list without re-reading synchronously.
                Assert.True(SceneLoader.TryTakeBootScenePrefetch("Assets/Scenes/BootOffMain.unity", out ulong gen));
                Assert.Equal(9UL, gen);

                var scene = new SceneData
                {
                    Name = "BootOffMain",
                    Path = "Assets/Scenes/BootOffMain.unity",
                };
                var docs = SceneLoader.ReadDocuments(scene);
                Assert.Same(expectedDocs, docs);
                Assert.Equal(1, System.Threading.Volatile.Read(ref docLoadCalls));
            }
            finally
            {
                SceneLoader.AllowOffMainBootDocsInTests = prevAllowOffMain;
                SceneLoader.ClearBootScenePrefetch();
                BuildSceneDocumentCache.Clear();
                SceneLoader.DocumentReader = prevReader;
                Native.DocumentLoaderOverride = prevDocLoader;
                Native.CallOverride = prevCall;
                ProjectInfo.IsAndroidPlayer = prevAndroid;
                ProjectInfo.IsDesktopPlayer = prevDesktop;
                ProjectInfo.IsIosPlayer = prevIos;
            }
        }
    }
}
