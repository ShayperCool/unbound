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

                // Synchronous Tetrahedralize completes immediately without cancelling an earlier
                // queued TetrahedralizeAsync job (matches Unity 6000.0.71f1,
                // tests/projects/lightprobes unload-geometry.jsonl).
                Assert.True(extraInst.SetPositionsSelf(Shifted(Box, new Vector3(10f, 0f, 0f)), true));
                LightProbes.TetrahedralizeAsync();
                Assert.True(extraInst.SetPositionsSelf(Shifted(Box, new Vector3(30f, 0f, 0f)), true));
                LightProbes.Tetrahedralize();
                Assert.Equal(3, done);
                Assert.Equal(origExtraX0 + 30f, LightmapSettings.lightProbes.positions[8].x, 4);
                LightProbes.ExecuteMainThreadJobs();
                Assert.Equal(4, done);
                Assert.Equal(origExtraX0 + 10f, LightmapSettings.lightProbes.positions[8].x, 4);

                // Two queued async jobs where the first completion calls synchronous Tetrahedralize
                // and queues a fresh async job: the second already-queued async job still runs in
                // the same ExecuteMainThreadJobs pass while the freshly queued +60 job waits for
                // the next pass.
                int reentrantDone = 0;
                Action onReentrant = null;
                onReentrant = () =>
                {
                    reentrantDone++;
                    if (reentrantDone == 1)
                    {
                        Assert.True(extraInst.SetPositionsSelf(Shifted(Box, new Vector3(40f, 0f, 0f)), true));
                        LightProbes.Tetrahedralize();
                        Assert.True(extraInst.SetPositionsSelf(Shifted(Box, new Vector3(60f, 0f, 0f)), true));
                        LightProbes.TetrahedralizeAsync();
                    }
                };
                LightProbes.tetrahedralizationCompleted += onReentrant;
                try
                {
                    Assert.True(extraInst.SetPositionsSelf(Shifted(Box, new Vector3(5f, 0f, 0f)), true));
                    LightProbes.TetrahedralizeAsync();
                    LightProbes.TetrahedralizeAsync();
                    LightProbes.ExecuteMainThreadJobs();
                    // First async (1) + sync Tetrahedralize inside callback (2) + second queued
                    // async (3); the new +60 async is deferred to the next frame.
                    Assert.Equal(3, reentrantDone);
                    Assert.Equal(origExtraX0 + 5f, LightmapSettings.lightProbes.positions[8].x, 4);

                    LightProbes.ExecuteMainThreadJobs();
                    Assert.Equal(4, reentrantDone);
                    Assert.Equal(origExtraX0 + 60f, LightmapSettings.lightProbes.positions[8].x, 4);
                }
                finally
                {
                    LightProbes.tetrahedralizationCompleted -= onReentrant;
                }
            }
            finally
            {
                LightProbes.tetrahedralizationCompleted -= onDone;
                LightmapSettings.Reset();
            }
        }

        [Fact]
        public void SetPositionsSelfPreservesCombinedRenderSetAcrossActiveSwitchesAndInactiveBakedProbes()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            using var scenes = new Scenes();
            try
            {
                LightmapSettings.Reset();
                var mainScene = scenes.Loaded("Main", UniqueScenePath());
                var extraScene = scenes.Loaded("Extra", UniqueScenePath());
                var emptyScene = scenes.Loaded("Empty");
                var main = Tetrahedralized(MainBox, 1f);
                var extra = Tetrahedralized(Box, 2f);
                LightProbes.SceneLoaded(mainScene.Handle.Value, NewLightingData(), main);
                LightProbes.SceneLoaded(extraScene.Handle.Value, NewLightingData(), extra);
                LightProbes.Tetrahedralize();
                Assert.Equal(16, LightmapSettings.lightProbes.count);

                // Scenario 1: SetPositionsSelf on active scene must not drop combined 16-probe render set.
                var shiftedMain = Shifted(MainBox, new Vector3(-10f, 0f, 0f));
                Assert.True(main.SetPositionsSelf(shiftedMain, true));
                Assert.Equal(16, LightmapSettings.lightProbes.count);
                Assert.Equal(MainBox[0].x, LightmapSettings.lightProbes.positions[0].x, 4);

                // Scenario 2 & 4: SetPositionsSelf + bakedProbes on inactive Extra must update Extra's
                // own SH and preserve combined 16-probe render set when Extra becomes active.
                var shiftedExtra = Shifted(Box, new Vector3(15f, 0f, 0f));
                Assert.True(extra.SetPositionsSelf(shiftedExtra, true));
                var extraBaked = new SphericalHarmonicsL2[Box.Length];
                for (int i = 0; i < extraBaked.Length; i++) extraBaked[i][0, 0] = 7f;
                extra.bakedProbes = extraBaked;
                LightProbes.Tetrahedralize();

                SceneManager.SetActiveScene(new Scene(extraScene.Handle));
                Assert.Same(extra, LightmapSettings.lightProbes);
                Assert.Equal(16, LightmapSettings.lightProbes.count);
                Assert.Equal(shiftedExtra[0].x, LightmapSettings.lightProbes.positions[8].x, 4);
                Assert.Equal(7f, LightmapSettings.lightProbes.bakedProbes[8][0, 0], 4);

                // Scenario 3: SetPositionsSelf on Main, activate empty scene, Tetrahedralize, reactivate Main.
                SceneManager.SetActiveScene(new Scene(mainScene.Handle));
                var shiftedMain2 = Shifted(MainBox, new Vector3(-20f, 0f, 0f));
                Assert.True(main.SetPositionsSelf(shiftedMain2, true));
                SceneManager.SetActiveScene(new Scene(emptyScene.Handle));
                Assert.Null(LightmapSettings.lightProbes);
                LightProbes.Tetrahedralize();
                SceneManager.SetActiveScene(new Scene(mainScene.Handle));
                Assert.Equal(16, LightmapSettings.lightProbes.count);
                Assert.Equal(shiftedMain2[0].x, LightmapSettings.lightProbes.positions[0].x, 4);
            }
            finally
            {
                LightmapSettings.Reset();
            }
        }

        [Fact]
        public void SetPositionsSelfDoesNotMutateActiveRenderSetBeforeTetrahedralizeAndSurvivesRepeatedBuilds()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            using var scenes = new Scenes();
            try
            {
                LightmapSettings.Reset();
                var mainScene = scenes.Loaded("Main", UniqueScenePath());
                var shared = Tetrahedralized(MainBox, 2f);
                LightProbes.SceneLoaded(mainScene.Handle.Value, NewLightingData(), shared);

                // Mutating shared directly must NOT alter the live render probes before Tetrahedralize().
                float origX0 = MainBox[0].x;
                var scaled = MainBox.Select(p => new Vector3(p.x * 2f + 10f, p.y, p.z)).ToArray();
                Assert.True(shared.SetPositionsSelf(scaled, true));
                Assert.Equal(origX0, LightmapSettings.lightProbes.positions[0].x);

                // First and second Tetrahedralize(), plus TetrahedralizeAsync(), must keep rebuilt cells valid.
                var insideScaled = new Vector3(12f, 1.2f, 0.1f);
                var outsideScaled = new Vector3(16f, 1.2f, 0.1f);
                for (int pass = 0; pass < 3; pass++)
                {
                    if (pass < 2) LightProbes.Tetrahedralize();
                    else { LightProbes.TetrahedralizeAsync(); LightProbes.ExecuteMainThreadJobs(); }

                    Assert.Equal(scaled[0].x, LightmapSettings.lightProbes.positions[0].x, 4);
                    LightProbes.GetInterpolatedProbe(insideScaled, null, out var shIn);
                    Assert.Equal(2f, shIn[0, 0], 4);
                    int cell = -1;
                    Assert.True(LightProbes.CurrentRenderSet.Interpolate(outsideScaled, ref cell, out var shOut));
                    Assert.True(LightProbes.CurrentRenderSet.IsOuterCell(cell));
                    Assert.Equal(2f, shOut[0, 0], 4);
                }
            }
            finally
            {
                LightmapSettings.Reset();
            }
        }

        [Fact]
        public void ProxyVolumeAutomaticRefreshSeesTetrahedralizeAndAsyncUpdates()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            using var scenes = new Scenes();
            var go = new GameObject("LPPV");
            try
            {
                LightmapSettings.Reset();
                var mainScene = scenes.Loaded("Main", UniqueScenePath());
                var extraScene = scenes.Loaded("Extra", UniqueScenePath());
                var main = Tetrahedralized(MainBox, 1f);
                var extra = Tetrahedralized(Box, 5f);
                LightProbes.SceneLoaded(mainScene.Handle.Value, NewLightingData(), main);

                go.transform.position = new Vector3(5f, 1.2f, 0.1f);
                var volume = go.AddComponent<LightProbeProxyVolume>();
                volume.boundingBoxMode = LightProbeProxyVolume.BoundingBoxMode.Custom;
                volume.sizeCustom = Vector3.one;
                volume.resolutionMode = LightProbeProxyVolume.ResolutionMode.Custom;
                volume.gridResolutionX = volume.gridResolutionY = volume.gridResolutionZ = 1;
                volume.refreshMode = LightProbeProxyVolume.RefreshMode.Automatic;

                // Before Extra is tetrahedralized, (5, 1.2, 0.1) is outside Main's bounds (ambient).
                volume.dataFormat = LightProbeProxyVolume.DataFormat.Float;
                LightProbeProxyVolume.RefreshAll();
                var props = new Dictionary<int, object>();
                volume.Apply(props);
                var texId = Shader.PropertyToID("unity_ProbeVolumeSH");
                var before = (Texture3D)props[texId];
                Assert.NotNull(before);
                float beforeDc = before.GetPixels()[0].a;

                // Activating an empty scene keeps CurrentRenderSet unchanged (no rebuild needed).
                var emptyScene = scenes.Loaded("EmptyLppv");
                SceneManager.SetActiveScene(new Scene(emptyScene.Handle));
                LightProbeProxyVolume.RefreshAll();
                Assert.Equal(beforeDc, before.GetPixels()[0].a);

                // Combining Extra via TetrahedralizeAsync updates CurrentRenderSet and refreshes Automatic LPPV.
                SceneManager.SetActiveScene(new Scene(mainScene.Handle));
                LightProbes.SceneLoaded(extraScene.Handle.Value, NewLightingData(), extra);
                LightProbes.TetrahedralizeAsync();
                LightProbes.ExecuteMainThreadJobs();
                LightProbeProxyVolume.RefreshAll();

                props.Clear();
                volume.Apply(props);
                var after = (Texture3D)props[texId];
                Assert.NotNull(after);
                float afterDc = after.GetPixels()[0].a;
                Assert.NotEqual(beforeDc, afterDc);
                Assert.Equal(5f, afterDc, 3);
            }
            finally
            {
                UnityEngine.Object.DestroyImmediate(go);
                LightmapSettings.Reset();
            }
        }

        [Fact]
        public void UnloadingAndForgettingBakedSceneDoesNotResurrectProbesOnActiveEmptyScene()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            using var scenes = new Scenes();
            try
            {
                LightmapSettings.Reset();
                var mainScene = scenes.Loaded("Main", UniqueScenePath());
                var main = Tetrahedralized(MainBox, 3f);
                LightProbes.SceneLoaded(mainScene.Handle.Value, NewLightingData(), main);

                var emptyScene = scenes.Loaded("EmptyActive");
                SceneManager.SetActiveScene(new Scene(emptyScene.Handle));
                Assert.Null(LightmapSettings.lightProbes);

                // Unload and forget Main while EmptyActive is active: LightmapSettings.lightProbes
                // must remain null (never resurrecting Main's probes).
                SceneManagerInternal.Unload(mainScene);
                Assert.Null(LightmapSettings.lightProbes);

                // Retetrahedralizing with no staged scenes clears the global render set instead of
                // restoring the unloaded Main probes.
                LightProbes.Tetrahedralize();
                Assert.Null(LightmapSettings.lightProbes);
                Assert.Empty(LightProbes.CurrentRenderSet.Positions);

                LightProbes.TetrahedralizeAsync();
                LightProbes.ExecuteMainThreadJobs();
                Assert.Null(LightmapSettings.lightProbes);
                Assert.Empty(LightProbes.CurrentRenderSet.Positions);
            }
            finally
            {
                LightmapSettings.Reset();
            }
        }

        [Fact]
        public void GetInstantiatedLightProbesForScenePreservesDirtyPositionsForRebuild()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            using var scenes = new Scenes();
            try
            {
                LightmapSettings.Reset();
                var mainScene = scenes.Loaded("Main", UniqueScenePath());
                var shared = Tetrahedralized(MainBox, 4f);
                LightProbes.SceneLoaded(mainScene.Handle.Value, NewLightingData(), shared);

                // Modify shared positions before instantiating the scene's LightProbes.
                var scaled = MainBox.Select(p => new Vector3(p.x * 2f + 12f, p.y, p.z)).ToArray();
                Assert.True(shared.SetPositionsSelf(scaled, true));

                var inst = LightProbes.GetInstantiatedLightProbesForScene(new Scene(mainScene.Handle));
                Assert.NotSame(shared, inst);

                var insideScaled = new Vector3(14f, 1.2f, 0.1f);
                var outsideScaled = new Vector3(18f, 1.2f, 0.1f);

                // Both sync Tetrahedralize and TetrahedralizeAsync must rebuild cells from the dirty
                // positions rather than skipping rebuild and publishing stale baked cell matrices.
                LightProbes.Tetrahedralize();
                Assert.Equal(scaled[0].x, LightmapSettings.lightProbes.positions[0].x, 4);
                LightProbes.GetInterpolatedProbe(insideScaled, null, out var shIn);
                Assert.Equal(4f, shIn[0, 0], 4);
                int cell = -1;
                Assert.True(LightProbes.CurrentRenderSet.Interpolate(outsideScaled, ref cell, out var shOut));
                Assert.True(LightProbes.CurrentRenderSet.IsOuterCell(cell));
                Assert.Equal(4f, shOut[0, 0], 4);

                LightProbes.TetrahedralizeAsync();
                LightProbes.ExecuteMainThreadJobs();
                cell = -1;
                Assert.True(LightProbes.CurrentRenderSet.Interpolate(outsideScaled, ref cell, out var shOutAsync));
                Assert.True(LightProbes.CurrentRenderSet.IsOuterCell(cell));
                Assert.Equal(4f, shOutAsync[0, 0], 4);
            }
            finally
            {
                LightmapSettings.Reset();
            }
        }

        [Fact]
        public void UnloadSceneAsyncMarksUnloadingSwitchesActiveGuardsDuplicatesAndKeepsSceneListedDuringCallbacks()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            using var scenes = new Scenes();
            var events = new List<string>();
            Action onNeeds = () => events.Add($"needs:cnt={SceneManager.sceneCount},loaded={SceneManager.loadedSceneCount}");
            UnityEngine.Events.UnityAction<Scene> onUnloaded = s =>
                events.Add($"unloaded:{s.name},cnt={SceneManager.sceneCount},loaded={SceneManager.loadedSceneCount},valid={s.IsValid()},isLoaded={s.isLoaded},shared={(LightProbes.GetSharedLightProbesForScene(s) != null)}");
            UnityEngine.Events.UnityAction<Scene, Scene> onActive = (a, b) =>
                events.Add($"active:{a.name}->{b.name},globalSelf={(LightmapSettings.lightProbes?.countSelf ?? -1)}");
            LightProbes.needsRetetrahedralization += onNeeds;
            SceneManager.sceneUnloaded += onUnloaded;
            SceneManager.activeSceneChanged += onActive;
            try
            {
                // Clear any pending scene operations left by earlier tests so ProcessPending()
                // only integrates this test's UnloadSceneAsync without hitting the frame budget
                // or emitting unrelated sceneUnloaded callbacks.
                SceneManagerInternal.ResetPending();
                LightmapSettings.Reset();
                var mainScene = scenes.Loaded("Main", UniqueScenePath());
                var extraScene = scenes.Loaded("Extra", UniqueScenePath());
                var mainProbes = Tetrahedralized(MainBox, 1f);
                var extraProbes = Tetrahedralized(Box, 2f);
                LightProbes.SceneLoaded(mainScene.Handle.Value, NewLightingData(), mainProbes);
                LightProbes.SceneLoaded(extraScene.Handle.Value, NewLightingData(), extraProbes);
                LightProbes.Tetrahedralize();

                var main = new Scene(mainScene.Handle);
                var extra = new Scene(extraScene.Handle);
                SceneManager.SetActiveScene(extra);
                Assert.Same(extraProbes, LightmapSettings.lightProbes);

                events.Clear();
                var op = SceneManager.UnloadSceneAsync(extra);
                Assert.NotNull(op);
                Assert.False(op.isDone);
                bool completedFired = false;
                op.completed += _ =>
                {
                    completedFired = true;
                    events.Add($"completed:cnt={SceneManager.sceneCount},loaded={SceneManager.loadedSceneCount},valid={extra.IsValid()},shared={(LightProbes.GetSharedLightProbesForScene(extra) != null)}");
                };

                // Immediately after UnloadSceneAsync: active scene switched, isLoaded false,
                // loadedSceneCount decremented, scene still valid/listed with shared probes.
                Assert.Equal(main, SceneManager.GetActiveScene());
                Assert.Same(mainProbes, LightmapSettings.lightProbes);
                Assert.Equal(2, SceneManager.sceneCount);
                Assert.Equal(1, SceneManager.loadedSceneCount);
                Assert.True(extra.IsValid());
                Assert.False(extra.isLoaded);
                Assert.Same(extraProbes, LightProbes.GetSharedLightProbesForScene(extra));

                // Guards: double unload returns null, last-loaded-scene unload returns null,
                // SetActiveScene on unloading scene throws ArgumentException.
                Assert.Null(SceneManager.UnloadSceneAsync(extra));
                Assert.Null(SceneManager.UnloadSceneAsync(main));
                Assert.Throws<ArgumentException>(() => SceneManager.SetActiveScene(extra));

                // Process pending async unload: needsRetetrahedralization & sceneUnloaded still
                // see sceneCount 2, loadedSceneCount 1, valid True, shared non-null; completed
                // sees sceneCount 1, valid False, shared null.
                SceneManagerInternal.ProcessPending();
                Assert.True(op.isDone);
                Assert.True(completedFired);
                Assert.Equal(new[]
                {
                    "active:Extra->Main,globalSelf=8",
                    "needs:cnt=2,loaded=1",
                    "unloaded:Extra,cnt=2,loaded=1,valid=True,isLoaded=False,shared=True",
                    "completed:cnt=1,loaded=1,valid=False,shared=False",
                }, events);
            }
            finally
            {
                LightProbes.needsRetetrahedralization -= onNeeds;
                SceneManager.sceneUnloaded -= onUnloaded;
                SceneManager.activeSceneChanged -= onActive;
                SceneManagerInternal.ResetPending();
                LightmapSettings.Reset();
            }
        }

        [Fact]
        public void UnloadSceneAsyncAndTetrahedralizeAsyncPreserveCallTimeSnapshotInBothOrders()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            using var scenes = new Scenes();
            int done = 0;
            Action onDone = () => done++;
            LightProbes.tetrahedralizationCompleted += onDone;
            try
            {
                // Clear any pending scene operations left by earlier tests so ProcessPending()
                // integrates op1/op2 within a single pass instead of exhausting the frame time
                // limit on stale queued unloads.
                SceneManagerInternal.ResetPending();
                LightmapSettings.Reset();
                var mainScene = scenes.Loaded("Main", UniqueScenePath());
                var extraScene = scenes.Loaded("Extra", UniqueScenePath());
                var mainProbes = Tetrahedralized(MainBox, 1f);
                var extraProbes = Tetrahedralized(Box, 2f);
                LightProbes.SceneLoaded(mainScene.Handle.Value, NewLightingData(), mainProbes);
                LightProbes.SceneLoaded(extraScene.Handle.Value, NewLightingData(), extraProbes);
                LightProbes.Tetrahedralize();
                Assert.Equal(16, LightmapSettings.lightProbes.count);

                // Order 1: UnloadSceneAsync followed immediately by TetrahedralizeAsync.
                // UnloadSceneAsync has not removed staged probes yet, so TetrahedralizeAsync
                // snapshots both scenes and completes even if ProcessPending runs before it.
                done = 0;
                var op1 = SceneManager.UnloadSceneAsync(new Scene(extraScene.Handle));
                Assert.NotNull(op1);
                LightProbes.TetrahedralizeAsync();
                SceneManagerInternal.ProcessPending();
                Assert.True(op1.isDone);
                LightProbes.ExecuteMainThreadJobs();
                Assert.Equal(1, done);
                Assert.Equal(16, LightmapSettings.lightProbes.count);

                // Explicit Tetrahedralize after unload drops back to Main alone (8 probes).
                LightProbes.Tetrahedralize();
                Assert.Equal(8, LightmapSettings.lightProbes.count);

                // Order 2: TetrahedralizeAsync followed immediately by UnloadSceneAsync.
                var extraScene2 = scenes.Loaded("Extra2", UniqueScenePath());
                var extraProbes2 = Tetrahedralized(Box, 3f);
                LightProbes.SceneLoaded(extraScene2.Handle.Value, NewLightingData(), extraProbes2);
                done = 0;
                LightProbes.TetrahedralizeAsync();
                var op2 = SceneManager.UnloadSceneAsync(new Scene(extraScene2.Handle));
                Assert.NotNull(op2);
                LightProbes.ExecuteMainThreadJobs();
                SceneManagerInternal.ProcessPending();
                Assert.True(op2.isDone);
                Assert.Equal(1, done);
                Assert.Equal(16, LightmapSettings.lightProbes.count);
            }
            finally
            {
                LightProbes.tetrahedralizationCompleted -= onDone;
                SceneManagerInternal.ResetPending();
                LightmapSettings.Reset();
            }
        }

        [Fact]
        public void UnloadSceneAsyncActiveSceneChangedCallbackGuardsReentrancy()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            using var scenes = new Scenes();
            bool callbackRan = false;
            AsyncOperation reentrantPrevUnload = null;
            AsyncOperation reentrantNextUnload = null;
            bool setActiveThrew = false;
            bool prevIsLoadedInCallback = true;
            int loadedCountInCallback = -1;
            UnityEngine.Events.UnityAction<Scene, Scene> onActive = (prev, next) =>
            {
                if (prev.name != "Extra") return;
                callbackRan = true;
                prevIsLoadedInCallback = prev.isLoaded;
                loadedCountInCallback = SceneManager.loadedSceneCount;
                reentrantPrevUnload = SceneManager.UnloadSceneAsync(prev);
                reentrantNextUnload = SceneManager.UnloadSceneAsync(next);
                try
                {
                    SceneManager.SetActiveScene(prev);
                }
                catch (ArgumentException)
                {
                    setActiveThrew = true;
                }
            };
            SceneManager.activeSceneChanged += onActive;
            try
            {
                SceneManagerInternal.ResetPending();
                LightmapSettings.Reset();
                var mainScene = scenes.Loaded("Main", UniqueScenePath());
                var extraScene = scenes.Loaded("Extra", UniqueScenePath());
                var extra = new Scene(extraScene.Handle);
                SceneManager.SetActiveScene(extra);

                var op = SceneManager.UnloadSceneAsync(extra);
                Assert.NotNull(op);
                Assert.True(callbackRan);
                Assert.False(prevIsLoadedInCallback);
                Assert.Equal(1, loadedCountInCallback);
                Assert.Null(reentrantPrevUnload);
                Assert.Null(reentrantNextUnload);
                Assert.True(setActiveThrew);
                Assert.Equal("Main", SceneManager.GetActiveScene().name);

                SceneManagerInternal.ProcessPending();
                Assert.True(op.isDone);
                Assert.False(extra.IsValid());
                Assert.Equal(1, SceneManager.sceneCount);
                Assert.Equal(1, SceneManager.loadedSceneCount);
            }
            finally
            {
                SceneManager.activeSceneChanged -= onActive;
                SceneManagerInternal.ResetPending();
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
                SceneManagerInternal.ResetPending();
                LightmapSettings.Reset();
                var mainScene = scenes.Loaded("Main", UniqueScenePath());
                var main = Tetrahedralized(MainBox, 1f);
                LightProbes.SceneLoaded(mainScene.Handle.Value, NewLightingData(), main);

                var empty = scenes.Loaded("EmptyUnmeasured");
                Assert.Same(main, LightProbes.GetSharedLightProbesForScene(new Scene(empty.Handle)));
                Assert.Same(main, LightProbes.GetInstantiatedLightProbesForScene(new Scene(mainScene.Handle)));

                SceneManager.SetActiveScene(new Scene(empty.Handle));
                Assert.Same(main, LightmapSettings.lightProbes);

                // Unmeasured family retains synchronous UnloadSceneAsync fallback.
                var op = SceneManager.UnloadSceneAsync(new Scene(empty.Handle));
                Assert.NotNull(op);
                Assert.True(op.isDone);
                Assert.False(new Scene(empty.Handle).IsValid());
            }
            finally
            {
                SceneManagerInternal.ResetPending();
                LightmapSettings.Reset();
            }
        }
    }
}
