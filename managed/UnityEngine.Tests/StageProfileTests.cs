using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using Unbound.Runtime;
using UnityEngine;
using UnityEngine.SceneManagement;
using UnityEngine.Tests;
using Xunit;

namespace Unbound.Tests
{
    [Collection("Frames")]
    public sealed class StageProfileTests
    {
        [Theory]
        [InlineData("1", true)]
        [InlineData("true", true)]
        [InlineData("TRUE", true)]
        [InlineData("yes", true)]
        [InlineData(" on ", true)]
        [InlineData("", false)]
        [InlineData(null, false)]
        [InlineData("0", false)]
        [InlineData("false", false)]
        [InlineData("no", false)]
        [InlineData("off", false)]
        [InlineData("2", false)]
        public void ParseFlagValueMatchesExpectedRules(string input, bool expected)
        {
            Assert.Equal(expected, StageProfile.ParseFlagValue(input));
        }

        [Fact]
        public void DisabledModeIsNoOpAndEmitsNothing()
        {
            var lines = new List<string>();
            int rpcCalls = 0;
            var prevOverride = Native.CallOverride;
            Native.CallOverride = (method, req) =>
            {
                rpcCalls++;
                return null;
            };
            try
            {
                using (StageProfile.OverrideForTests(enabled: false, lines.Add))
                {
                    Assert.False(StageProfile.IsEnabled);
                    Assert.Equal(0L, StageProfile.BeginTimestamp());

                    StageProfile.EmitPhase("runtime_init", 12.5);
                    StageProfile.EmitFirstSceneLoad("MainMenu", 34.2);
                    var sub = StageProfile.SnapshotSceneSubphases();
                    StageProfile.AddScenePrefetchTicks(1000);
                    StageProfile.AddSceneReadDocsTicks(1000);
                    StageProfile.EmitSceneLoad("Level01", LoadSceneMode.Single, async: true, durMs: 55.0, default, sub);
                    StageProfile.EmitAssetBundleLoad("/tmp/assets/shared.bundle", async: false, durMs: 8.5);
                    StageProfile.EmitPrefabHydrate("Assets/Prefabs/Stage.prefab", 12.5);
                    StageProfile.EmitInstantiate("StageRoot", 8.25);

                    // Calling real AssetBundle APIs while disabled must not emit any stage telemetry.
                    Assert.Null(AssetBundle.LoadFromMemory(new byte[] { 1, 2, 3, 4 }));
                }
            }
            finally
            {
                Native.CallOverride = prevOverride;
            }

            Assert.Empty(lines);
            Assert.Equal(0, rpcCalls);
        }

        [Fact]
        public void EnabledModeEmitsStructuredSceneLoadWithNativeCounterDeltas()
        {
            var lines = new List<string>();
            var rpcRequests = new List<(string Method, string Req)>();
            int callIndex = 0;

            var prevOverride = Native.CallOverride;
            Native.CallOverride = (method, req) =>
            {
                rpcRequests.Add((method, req));
                if (method == "stage-profile-counters")
                {
                    callIndex++;
                    if (callIndex == 1)
                        return "enabled=1 t_ms=100.25 pso_count=10 pso_us=50000 tex_count=4 tex_us=20000 mesh_count=2 mesh_us=5000 udoc_reads=10 udoc_hits=8 udoc_misses=2 udoc_uncached=0 udoc_decompress_us=1200 udoc_bytes=524288";
                    return "enabled=1 t_ms=245.75 pso_count=15 pso_us=87500 tex_count=7 tex_us=35250 mesh_count=3 mesh_us=8000 udoc_reads=16 udoc_hits=12 udoc_misses=4 udoc_uncached=0 udoc_decompress_us=3700 udoc_bytes=1048576";
                }
                return null;
            };

            try
            {
                using (StageProfile.OverrideForTests(enabled: true, lines.Add))
                {
                    Assert.True(StageProfile.IsEnabled);
                    Assert.NotEqual(0L, StageProfile.BeginTimestamp());

                    var before = StageProfile.SnapshotCounters(syncWatermark: false);
                    StageProfile.EmitSceneLoad("Game Arena", LoadSceneMode.Additive, async: true, durMs: 145.5, before);
                }
            }
            finally
            {
                Native.CallOverride = prevOverride;
            }

            Assert.Single(lines);
            Assert.Equal(
                "[UNBOUND_STAGE] phase=scene_load t_ms=245.75 dur_ms=145.50 scene=Game_Arena mode=Additive async=1 pso_delta_count=5 pso_delta_ms=37.50 tex_delta_ms=15.25 pso_total_count=15 pso_total_ms=87.50 tex_total_ms=35.25 mesh_total_ms=8.00 prefetch_ms=0.00 read_docs_ms=0.00 ybin_decode_ms=0.00 graph_build_ms=0.00 activate_ms=0.00 udoc_decompress_ms=2.50 udoc_misses=2 udoc_bytes=524288",
                lines[0]);
            Assert.Equal(2, rpcRequests.Count);
            Assert.Equal(("stage-profile-counters", ""), rpcRequests[0]);
            Assert.Equal(("stage-profile-counters", ""), rpcRequests[1]);
        }

        [Fact]
        public void EnabledModeEmitsAssetBundleLoadForSyncAndAsyncEntryPoints()
        {
            var lines = new List<string>();
            var prevOverride = Native.CallOverride;
            Native.CallOverride = (method, req) =>
                method == "stage-profile-counters"
                    ? "enabled=1 t_ms=312.50 pso_count=0 pso_us=0 tex_count=0 tex_us=0 mesh_count=0 mesh_us=0"
                    : null;

            try
            {
                using (StageProfile.OverrideForTests(enabled: true, lines.Add))
                {
                    AssetBundle.LoadFromFile("/nonexistent/path/catalog_core.bundle");
                    AssetBundle.LoadFromFileAsync("/nonexistent/path/level_01.bundle");
                    AssetBundle.LoadFromMemory(new byte[] { 0x00, 0x01, 0x02, 0x03 });
                    using var stream = new MemoryStream(new byte[] { 0x00, 0x01, 0x02, 0x03 });
                    AssetBundle.LoadFromStreamAsync(stream);
                }
            }
            finally
            {
                Native.CallOverride = prevOverride;
            }

            Assert.Equal(4, lines.Count);
            Assert.Contains("phase=assetbundle_load t_ms=312.50 ", lines[0]);
            Assert.Contains("bundle=catalog_core.bundle async=0", lines[0]);
            Assert.Contains("phase=assetbundle_load t_ms=312.50 ", lines[1]);
            Assert.Contains("bundle=level_01.bundle async=1", lines[1]);
            Assert.Contains("phase=assetbundle_load t_ms=312.50 ", lines[2]);
            Assert.Contains("bundle=Memory async=0", lines[2]);
            Assert.Contains("phase=assetbundle_load t_ms=312.50 ", lines[3]);
            Assert.Contains("bundle=IO.Stream async=1", lines[3]);
        }

        [Fact]
        public void EnabledModeEmitsSceneLoadFromSceneManagerLoadScene()
        {
            var lines = new List<string>();
            int counterCalls = 0;
            var prevOverride = Native.CallOverride;
            Native.CallOverride = (method, req) =>
            {
                if (method != "stage-profile-counters") return null;
                counterCalls++;
                return counterCalls == 1
                    ? "enabled=1 t_ms=420.00 pso_count=3 pso_us=9000 tex_count=2 tex_us=4000 mesh_count=1 mesh_us=1000"
                    : "enabled=1 t_ms=500.00 pso_count=5 pso_us=19000 tex_count=3 tex_us=7500 mesh_count=1 mesh_us=1000";
            };

            var savedBuildScenes = ProjectInfo.BuildScenes.ToList();
            var originalReader = SceneLoader.DocumentReader;
            int savedFrameCount = Time.s_FrameCount;
            Scene loadedScene = default;

            try
            {
                ProjectInfo.BuildScenes.Clear();
                ProjectInfo.BuildScenes.Add(("Assets/Scenes/StageTestScene.unity", "11111111111111111111111111111111"));
                SceneLoader.DocumentReader = _ => new List<YDocument>();

                using (StageProfile.OverrideForTests(enabled: true, lines.Add))
                {
                    var op = SceneManager.LoadSceneAsync("StageTestScene", LoadSceneMode.Additive);
                    Assert.NotNull(op);
                    for (int step = 0; step < 8 && !op.isDone; step++)
                    {
                        Time.s_FrameCount++;
                        SceneManagerInternal.PreparePending();
                        SceneManagerInternal.ProcessPending();
                    }
                    Assert.True(op.isDone, "async scene load should complete");
                    loadedScene = SceneManager.GetSceneByName("StageTestScene");
                }
            }
            finally
            {
                if (loadedScene.IsValid() && loadedScene.isLoaded)
                {
                    var unload = SceneManager.UnloadSceneAsync(loadedScene);
                    for (int step = 0; step < 8 && unload != null && !unload.isDone; step++)
                    {
                        Time.s_FrameCount++;
                        SceneManagerInternal.PreparePending();
                        SceneManagerInternal.ProcessPending();
                    }
                }
                Time.s_FrameCount = savedFrameCount;
                SceneLoader.DocumentReader = originalReader;
                ProjectInfo.BuildScenes.Clear();
                ProjectInfo.BuildScenes.AddRange(savedBuildScenes);
                Native.CallOverride = prevOverride;
            }

            Assert.Single(lines);
            Assert.StartsWith("[UNBOUND_STAGE] phase=scene_load t_ms=500.00 dur_ms=", lines[0]);
            Assert.Contains(" scene=StageTestScene mode=Additive async=1 pso_delta_count=2 pso_delta_ms=10.00 tex_delta_ms=3.50 pso_total_count=5 pso_total_ms=19.00 tex_total_ms=7.50 mesh_total_ms=1.00", lines[0]);
        }

        [Fact]
        public void SanitizeAndBasenameHandleUrlsWhitespaceAndEmptyInputs()
        {
            Assert.Equal("unknown", StageProfile.SanitizeToken(""));
            Assert.Equal("Main_Menu_01", StageProfile.SanitizeToken("Main Menu\t01"));
            Assert.Equal("shared_assets.bundle", StageProfile.BundleBasename("https://cdn.example.test/v1/shared assets.bundle?sig=abc"));
            Assert.Equal("unknown", StageProfile.BundleBasename(null));
        }

        [Fact]
        public void EnabledModeEmitsNonZeroSceneSubphaseDeltas()
        {
            var lines = new List<string>();
            var prevOverride = Native.CallOverride;
            Native.CallOverride = (method, req) =>
                method == "stage-profile-counters"
                    ? "enabled=1 t_ms=750.00 pso_count=0 pso_us=0 tex_count=0 tex_us=0 mesh_count=0 mesh_us=0 udoc_reads=4 udoc_hits=3 udoc_misses=1 udoc_uncached=0 udoc_decompress_us=500 udoc_bytes=65536"
                    : null;

            try
            {
                using (StageProfile.OverrideForTests(enabled: true, lines.Add))
                {
                    var before = StageProfile.SnapshotCounters(syncWatermark: false);
                    var subBefore = StageProfile.SnapshotSceneSubphases();
                    long freq = System.Diagnostics.Stopwatch.Frequency;
                    StageProfile.AddScenePrefetchTicks((long)(freq * 0.010));
                    StageProfile.AddSceneReadDocsTicks((long)(freq * 0.020));
                    StageProfile.AddYBinDecodeTicks((long)(freq * 0.030));
                    StageProfile.AddSceneGraphBuildTicks((long)(freq * 0.040));
                    StageProfile.AddSceneActivateTicks((long)(freq * 0.050));

                    StageProfile.EmitSceneLoad("StageSubphase", LoadSceneMode.Single, async: false, durMs: 150.0, before, subBefore);
                }
            }
            finally
            {
                Native.CallOverride = prevOverride;
            }

            Assert.Single(lines);
            Assert.Contains("prefetch_ms=10.00 ", lines[0]);
            Assert.Contains("read_docs_ms=20.00 ", lines[0]);
            Assert.Contains("ybin_decode_ms=30.00 ", lines[0]);
            Assert.Contains("graph_build_ms=40.00 ", lines[0]);
            Assert.Contains("activate_ms=50.00 ", lines[0]);
        }

        [Fact]
        public void PrefabHydrateAndInstantiateEmitOnlyWhenEnabledAndAtLeastOneMs()
        {
            var lines = new List<string>();
            int rpcCallsWhileDisabled = 0;
            bool inDisabledPhase = true;
            var prevOverride = Native.CallOverride;
            Native.CallOverride = (method, req) =>
            {
                if (inDisabledPhase) rpcCallsWhileDisabled++;
                return method == "stage-profile-counters"
                    ? "enabled=1 t_ms=600.00 pso_count=0 pso_us=0 tex_count=0 tex_us=0 mesh_count=0 mesh_us=0"
                    : null;
            };
            try
            {
                using (StageProfile.OverrideForTests(enabled: false, lines.Add))
                {
                    StageProfile.EmitPrefabHydrate("Assets/Prefabs/Stage.prefab", 12.5);
                    StageProfile.EmitInstantiate("StageRoot", 8.25);
                }
                Assert.Empty(lines);
                Assert.Equal(0, rpcCallsWhileDisabled);

                inDisabledPhase = false;
                using (StageProfile.OverrideForTests(enabled: true, lines.Add))
                {
                    // Sub-1ms events are suppressed to avoid log noise.
                    StageProfile.EmitPrefabHydrate("Assets/Prefabs/Tiny.prefab", 0.4);
                    StageProfile.EmitInstantiate("TinyObj", 0.99);
                    Assert.Empty(lines);

                    StageProfile.EmitPrefabHydrate("Assets/Prefabs/Stage 01.prefab", 4.5);
                    StageProfile.EmitInstantiate("Stage Root", 2.75);
                }
            }
            finally
            {
                Native.CallOverride = prevOverride;
            }

            Assert.Equal(2, lines.Count);
            Assert.Equal("[UNBOUND_STAGE] phase=prefab_hydrate t_ms=600.00 dur_ms=4.50 prefab=Stage_01.prefab", lines[0]);
            Assert.Equal("[UNBOUND_STAGE] phase=instantiate t_ms=600.00 dur_ms=2.75 name=Stage_Root", lines[1]);
        }

        [Fact]
        public void SlowSceneLoadTelemetryRespectsThresholdAndReportsSubphasesWithZeroOutsideCost()
        {
            Assert.Equal(400.0, SceneLoadTelemetry.DefaultThresholdMs);
            Assert.False(SceneLoadTelemetry.IsActive);
            Assert.Equal(0L, SceneLoadTelemetry.BeginTimestamp());

            var emitted = new List<string>();
            long freq = System.Diagnostics.Stopwatch.Frequency;

            // Control 1: fast scene load strictly below threshold emits nothing.
            using (SceneLoadTelemetry.OverrideForTests(thresholdMs: 5000.0, emitted.Add))
            {
                var scope = SceneLoadTelemetry.Enter();
                Assert.True(SceneLoadTelemetry.IsActive);
                SceneLoadTelemetry.AddDocsTicks((long)(freq * 0.012));
                SceneLoadTelemetry.Exit("FastLevel", isBoot: false, scope);
            }
            Assert.False(SceneLoadTelemetry.IsActive);
            Assert.Empty(emitted);

            // Control 2: slow scene load >= threshold emits ONE concise summary with all 6 sub-phases.
            using (SceneLoadTelemetry.OverrideForTests(thresholdMs: 10.0, emitted.Add))
            {
                var scope = SceneLoadTelemetry.Enter();
                SceneLoadTelemetry.AddDocsTicks((long)(freq * 0.025));
                SceneLoadTelemetry.AddGraphTicks((long)(freq * 0.035));
                SceneLoadTelemetry.AddUploadTicks((long)(freq * 0.045));
                SceneLoadTelemetry.AddActivateTicks((long)(freq * 0.055));
                SceneLoadTelemetry.AddPhysicsCookTicks((long)(freq * 0.015));
                SceneLoadTelemetry.AddAudioTicks((long)(freq * 0.005));
                SceneLoadTelemetry.Exit("HeavyLevel", isBoot: true, scope, extraDocsTicks: (long)(freq * 0.020));
            }
            Assert.False(SceneLoadTelemetry.IsActive);
            Assert.Single(emitted);
            Assert.Contains("Unbound: slow scene load 'HeavyLevel' (boot)", emitted[0]);
            Assert.Contains("docs=45ms", emitted[0]);
            Assert.Contains("graph=35ms", emitted[0]);
            Assert.Contains("upload=45ms", emitted[0]);
            Assert.Contains("activate=55ms", emitted[0]);
            Assert.Contains("physics_cook=15ms", emitted[0]);
            Assert.Contains("audio=5ms", emitted[0]);
        }
    }
}
