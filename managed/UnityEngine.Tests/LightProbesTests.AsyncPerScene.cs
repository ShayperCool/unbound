using System;
using System.Collections.Generic;
using System.Linq;
using Unbound.Runtime;
using Unity.Collections;
using UnityEngine;
using UnityEngine.Rendering;
using UnityEngine.SceneManagement;
using UnityEngine.Tests;
using Xunit;

namespace Unbound.Tests
{
    /// <summary>
    /// Runtime light-probe semantics measured on Unity 6000.0.71f1 (tests/projects/lightprobes
    /// Reference async-perscene.jsonl and creation-ownership.jsonl): TetrahedralizeAsync
    /// call-time snapshotting and EarlyUpdate.ExecuteMainThreadJobs completion, per-scene
    /// GetInstantiatedLightProbesForScene cloning and SetPositionsSelf isolation, active-scene
    /// LightmapSettings.lightProbes lookup with global render-probe queries, and runtime
    /// duplicate-probe deduplication (&lt; 0.05 m).
    /// </summary>
    public partial class LightProbesTests
    {
        static Vector3[] Shifted(Vector3[] src, Vector3 delta)
        {
            var dst = new Vector3[src.Length];
            for (int i = 0; i < src.Length; i++) dst[i] = src[i] + delta;
            return dst;
        }

        [Fact]
        public void ActiveEmptySceneNullsLightmapSettingsWhileQueriesKeepGlobalRenderProbes()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            using var scenes = new Scenes();
            var events = new List<string>();
            Action need = () => events.Add("need"), updated = () => events.Add("updated");
            LightProbes.needsRetetrahedralization += need;
            LightProbes.lightProbesUpdated += updated;
            try
            {
                LightmapSettings.Reset();
                var mainScene = scenes.Loaded("Main", UniqueScenePath());
                var main = Tetrahedralized(MainBox, 3f);
                LightProbes.SceneLoaded(mainScene.Handle.Value, NewLightingData(), main);

                var inside = new Vector3(1f, 1.2f, 0.1f);
                LightProbes.GetInterpolatedProbe(inside, null, out var baseline);
                Assert.Equal(3f, baseline[0, 0], 4);

                var empty = scenes.Loaded("EmptyActive");
                Assert.Null(LightProbes.GetSharedLightProbesForScene(new Scene(empty.Handle)));
                Assert.Null(LightProbes.GetInstantiatedLightProbesForScene(new Scene(empty.Handle)));
                Assert.Null(LightProbes.GetSharedLightProbesForScene(default));
                Assert.Null(LightProbes.GetInstantiatedLightProbesForScene(default));

                // Activating the empty scene makes LightmapSettings.lightProbes null with no events,
                // while global queries still read the render probes.
                SceneManager.SetActiveScene(new Scene(empty.Handle));
                Assert.Null(LightmapSettings.lightProbes);
                Assert.Empty(events);

                LightProbes.GetInterpolatedProbe(inside, null, out var whileEmpty);
                Assert.Equal(3f, whileEmpty[0, 0], 4);

                var calcSh = new SphericalHarmonicsL2[1];
                var calcOcc = new Vector4[1];
                LightProbes.CalculateInterpolatedLightAndOcclusionProbes(new[] { inside }, calcSh, calcOcc);
                Assert.Equal(3f, calcSh[0][0, 0], 4);
                Assert.Equal(Vector4.one, calcOcc[0]);

                var listSh = new List<SphericalHarmonicsL2>();
                var listOcc = new List<Vector4>();
                LightProbes.CalculateInterpolatedLightAndOcclusionProbes(new List<Vector3> { inside }, listSh, listOcc);
                Assert.Single(listSh);
                Assert.Equal(3f, listSh[0][0, 0], 4);

                using (var query = new LightProbesQuery(Allocator.Temp))
                {
                    int hint = -1;
                    query.CalculateInterpolatedLightAndOcclusionProbe(inside, ref hint, out var qSh, out _);
                    Assert.True(hint >= 0);
                    Assert.Equal(3f, qSh[0, 0], 4);
                }

                // Reactivating Main restores LightmapSettings.lightProbes to Main's shared object.
                SceneManager.SetActiveScene(new Scene(mainScene.Handle));
                Assert.Same(main, LightmapSettings.lightProbes);
                Assert.Empty(events);
            }
            finally
            {
                LightProbes.needsRetetrahedralization -= need;
                LightProbes.lightProbesUpdated -= updated;
                LightmapSettings.Reset();
            }
        }

        [Fact]
        public void ActiveSceneSwitchChangesLightmapSettingsObjectWhilePreservingCombinedCounts()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            using var scenes = new Scenes();
            try
            {
                LightmapSettings.Reset();
                var mainScene = scenes.Loaded("Main", UniqueScenePath());
                var extraScene = scenes.Loaded("Extra", UniqueScenePath());
                var main = Tetrahedralized(MainBox, 1f);
                var extra = Tetrahedralized(Box, 2f);
                LightProbes.SceneLoaded(mainScene.Handle.Value, NewLightingData(), main);
                LightProbes.SceneLoaded(extraScene.Handle.Value, NewLightingData(), extra);
                LightProbes.Tetrahedralize();

                Assert.Same(main, LightmapSettings.lightProbes);
                Assert.Equal(16, main.count);
                Assert.Equal(8, main.countSelf);
                Assert.Equal(8, extra.count);

                SceneManager.SetActiveScene(new Scene(extraScene.Handle));
                Assert.Same(extra, LightmapSettings.lightProbes);
                Assert.Equal(16, extra.count);
                Assert.Equal(8, extra.countSelf);
                Assert.Equal(main.cellCountSelf, main.cellCount);
                Assert.Equal(8, main.count);

                SceneManager.SetActiveScene(new Scene(mainScene.Handle));
                Assert.Same(main, LightmapSettings.lightProbes);
                Assert.Equal(16, main.count);
            }
            finally
            {
                LightmapSettings.Reset();
            }
        }

        [Fact]
        public void InstantiatedProbesCloneSilentlyAndIsolateSetPositionsSelf()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            using var scenes = new Scenes();
            int needs = 0, updated = 0;
            Action onNeeds = () => needs++, onUpdated = () => updated++;
            LightProbes.needsRetetrahedralization += onNeeds;
            LightProbes.lightProbesUpdated += onUpdated;
            try
            {
                LightmapSettings.Reset();
                var mainScene = scenes.Loaded("Main", UniqueScenePath());
                var shared = Tetrahedralized(MainBox, 1f);
                LightProbes.SceneLoaded(mainScene.Handle.Value, NewLightingData(), shared);
                var scene = new Scene(mainScene.Handle);

                var inst1 = LightProbes.GetInstantiatedLightProbesForScene(scene);
                Assert.NotNull(inst1);
                Assert.NotSame(shared, inst1);
                Assert.Same(shared, LightProbes.GetSharedLightProbesForScene(scene));
                Assert.Same(shared, LightmapSettings.lightProbes);
                Assert.Equal(0, needs);
                Assert.Equal(0, updated);

                var inst2 = LightProbes.GetInstantiatedLightProbesForScene(scene);
                Assert.Same(inst1, inst2);
                Assert.Equal(0, needs);

                // SetPositionsSelf on the clone isolates from shared and raises needsRetetrahedralization.
                float origX0 = shared.GetPositionsSelf()[0].x;
                Assert.True(inst1.SetPositionsSelf(Shifted(MainBox, new Vector3(10f, 0f, 0f)), true));
                Assert.Equal(1, needs);
                Assert.Equal(origX0, shared.GetPositionsSelf()[0].x);
                Assert.Equal(origX0 + 10f, inst1.GetPositionsSelf()[0].x, 4);
                Assert.Equal(origX0, LightmapSettings.lightProbes.positions[0].x);

                LightProbes.Tetrahedralize();
                Assert.Equal(origX0 + 10f, LightmapSettings.lightProbes.positions[0].x, 4);

                // Reject wrong length and duplicates when checkForDuplicatePositions is true.
                needs = 0;
                Assert.False(inst1.SetPositionsSelf(new[] { Vector3.zero }, false));
                Assert.Equal(0, needs);

                var dup = (Vector3[])MainBox.Clone();
                dup[1] = dup[0] + new Vector3(0.01f, 0f, 0f);
                Assert.False(inst1.SetPositionsSelf(dup, true));
                Assert.Equal(0, needs);
                Assert.True(inst1.SetPositionsSelf(dup, false));
                Assert.Equal(1, needs);
            }
            finally
            {
                LightProbes.needsRetetrahedralization -= onNeeds;
                LightProbes.lightProbesUpdated -= onUpdated;
                LightmapSettings.Reset();
            }
        }

        [Fact]
        public void TetrahedralizeAsyncSnapshotsAtCallTimeAndCompletesInExecuteMainThreadJobs()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            using var scenes = new Scenes();
            int done = 0;
            bool reenter = false;
            Action onDone = () =>
            {
                done++;
                if (reenter)
                {
                    reenter = false;
                    LightProbes.TetrahedralizeAsync();
                }
            };
            LightProbes.tetrahedralizationCompleted += onDone;
            try
            {
                LightmapSettings.Reset();
                var mainScene = scenes.Loaded("Main", UniqueScenePath());
                var extraScene = scenes.Loaded("Extra", UniqueScenePath());
                var main = Tetrahedralized(MainBox, 1f);
                var extra = Tetrahedralized(Box, 2f);
                LightProbes.SceneLoaded(mainScene.Handle.Value, NewLightingData(), main);
                LightProbes.SceneLoaded(extraScene.Handle.Value, NewLightingData(), extra);

                var extraInst = LightProbes.GetInstantiatedLightProbesForScene(new Scene(extraScene.Handle));
                float origExtraX0 = Box[0].x;
                Assert.True(extraInst.SetPositionsSelf(Shifted(Box, new Vector3(20f, 0f, 0f)), true));

                // Call TetrahedralizeAsync: must NOT complete immediately or mutate render probes.
                LightProbes.TetrahedralizeAsync();
                Assert.Equal(0, done);
                Assert.Equal(8, LightmapSettings.lightProbes.count);

                // Mutate extraInst immediately after calling TetrahedralizeAsync, before completion.
                Assert.True(extraInst.SetPositionsSelf(Shifted(Box, new Vector3(50f, 0f, 0f)), true));
                Assert.Equal(0, done);

                // ExecuteMainThreadJobs delivers the call-time (+20) snapshot.
                reenter = true;
                LightProbes.ExecuteMainThreadJobs();
                Assert.Equal(1, done);
                Assert.Equal(16, LightmapSettings.lightProbes.count);
                Assert.Equal(origExtraX0 + 20f, LightmapSettings.lightProbes.positions[8].x, 4);

                // Re-entrant TetrahedralizeAsync queued inside callback waits for the next pass and
                // now captures the +50 mutation.
                LightProbes.ExecuteMainThreadJobs();
                Assert.Equal(2, done);
                Assert.Equal(origExtraX0 + 50f, LightmapSettings.lightProbes.positions[8].x, 4);
            }
            finally
            {
                LightProbes.tetrahedralizationCompleted -= onDone;
                LightmapSettings.Reset();
            }
        }

        [Fact]
        public void UnmeasuredFamilyRetainsLegacyFallbackBehavior()
        {
            using var release = TestRelease.Pin(TestRelease.Unmeasured);
            using var scenes = new Scenes();
            try
            {
                LightmapSettings.Reset();
                var mainScene = scenes.Loaded("Main", UniqueScenePath());
                var main = Tetrahedralized(MainBox, 1f);
                LightProbes.SceneLoaded(mainScene.Handle.Value, NewLightingData(), main);

                var empty = scenes.Loaded("EmptyUnmeasured");
                Assert.Same(main, LightProbes.GetSharedLightProbesForScene(new Scene(empty.Handle)));
                Assert.Same(main, LightProbes.GetInstantiatedLightProbesForScene(new Scene(mainScene.Handle)));

                SceneManager.SetActiveScene(new Scene(empty.Handle));
                Assert.Same(main, LightmapSettings.lightProbes);
            }
            finally
            {
                LightmapSettings.Reset();
            }
        }
    }
}
