#nullable enable
using System;
using System.Collections.Generic;
using Unbound.Runtime;
using UnityEngine;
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
    }
}
