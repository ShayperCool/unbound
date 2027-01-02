using System;
using System.Collections.Generic;
using System.IO;
using System.Reflection;
using Unbound.Runtime;
using UnityEditor;
using UnityEngine.SceneManagement;
using Xunit;
using Object = UnityEngine.Object;

namespace UnityEngine.Tests
{
    [Collection("Frames")]
    public sealed class SceneReloadMemoryTests
    {
        const uint BatchingStaticFlag = 4u;

        static Mesh MakeTriangleMesh(string name, int triangles = 4)
        {
            var mesh = new Mesh { name = name };
            var verts = new Vector3[triangles * 3];
            var norms = new Vector3[triangles * 3];
            var uvs = new Vector2[triangles * 3];
            var idx = new int[triangles * 3];
            for (int t = 0; t < triangles; t++)
            {
                int b = t * 3;
                verts[b] = new Vector3(t, 0f, 0f);
                verts[b + 1] = new Vector3(t + 1f, 0f, 0f);
                verts[b + 2] = new Vector3(t, 1f, 0f);
                norms[b] = norms[b + 1] = norms[b + 2] = Vector3.back;
                uvs[b] = Vector2.zero;
                uvs[b + 1] = Vector2.right;
                uvs[b + 2] = Vector2.up;
                idx[b] = b;
                idx[b + 1] = b + 1;
                idx[b + 2] = b + 2;
            }
            mesh.vertices = verts;
            mesh.normals = norms;
            mesh.uv = uvs;
            mesh.triangles = idx;
            mesh.RecalculateBounds();
            return mesh;
        }

        static (GameObject Go, MeshFilter Filter, MeshRenderer Renderer) MakeStaticObject(string name, Mesh mesh, Scene scene)
        {
            var go = new GameObject(name) { m_StaticEditorFlags = BatchingStaticFlag };
            if (scene.IsValid())
                SceneManager.MoveGameObjectToScene(go, scene);
            var mf = go.AddComponent<MeshFilter>();
            var mr = go.AddComponent<MeshRenderer>();
            mf.sharedMesh = mesh;
            go.SetActive(true);
            return (go, mf, mr);
        }

        static int CountLiveCombinedMeshes()
        {
            int count = 0;
            foreach (var m in Resources.FindObjectsOfTypeAll<Mesh>())
                if (m is not null && !m.m_Destroyed && m.name == "Combined Mesh (root: scene)")
                    count++;
            return count;
        }

        [Fact]
        public void SingleSceneReload_DestroysAutomaticStaticBatchCombinedMeshesAcrossRepeatedReloads()
        {
            bool prevInteractive = EditorSession.InteractiveEditMode;
            bool prevPlaying = EditorSession.IsPlaying;
            string prevProjectPath = ProjectInfo.ProjectPath;
            string prevProjectRoot = ProjectInfo.ProjectRootPath;
            var prevReader = SceneLoader.DocumentReader;
            var prevBuildScenes = new List<(string Path, string Guid)>(ProjectInfo.BuildScenes);
            string tempDir = Path.Combine(Path.GetTempPath(), "unbound-reload-leak-" + Guid.NewGuid().ToString("N"));
            Directory.CreateDirectory(Path.Combine(tempDir, "Assets", "Scenes"));
            const string scenePath = "Assets/Scenes/ReloadTest.unity";
            File.WriteAllText(Path.Combine(tempDir, scenePath), "%YAML 1.1\n");

            Mesh srcA = null;
            Mesh srcB = null;
            var seenCombined = new List<Mesh>();
            try
            {
                ProjectInfo.ProjectPath = tempDir;
                ProjectInfo.ProjectRootPath = tempDir;
                ProjectInfo.BuildScenes.Clear();
                ProjectInfo.BuildScenes.Add((scenePath, "0123456789abcdef0123456789abcdef"));
                SceneLoader.DocumentReader = _ => new List<YDocument>();
                EditorSession.InteractiveEditMode = true;
                EditorSession.IsPlaying = true;
                StaticBatchingUtility.ResetDomainState();
                SceneManagerInternal.ClearLoadedForSetup();

                srcA = MakeTriangleMesh("ReloadSrcA", triangles: 8);
                srcB = MakeTriangleMesh("ReloadSrcB", triangles: 8);

                int baselineCombined = CountLiveCombinedMeshes();
                int expectedPerScene = -1;

                for (int reload = 0; reload < 12; reload++)
                {
                    SceneManager.LoadScene("ReloadTest", LoadSceneMode.Single);
                    Time.BeginFrame(1.0 / 60.0);
                    SceneManagerInternal.PreparePending();
                    SceneManagerInternal.ProcessPending();
                    Time.BeginFrame(1.0 / 60.0);
                    SceneManagerInternal.PreparePending();
                    SceneManagerInternal.ProcessPending();

                    // All combined meshes from prior reloads must already be destroyed.
                    for (int i = 0; i < seenCombined.Count; i++)
                    {
                        var old = seenCombined[i];
                        Assert.True(old.m_Destroyed, $"Reload {reload}: previous combined mesh #{i} leaked across SceneManager.LoadScene");
                        Assert.Empty(old.m_Vertices);
                    }

                    var active = SceneManager.GetActiveScene();
                    Assert.True(active.IsValid());
                    var (_, mf1, mr1) = MakeStaticObject($"StaticA_{reload}", srcA, active);
                    var (_, mf2, mr2) = MakeStaticObject($"StaticB_{reload}", srcB, active);

                    StaticBatchingUtility.CombineSceneStaticIfNeeded();

                    Assert.True(mr1.m_StaticBatched);
                    Assert.True(mr2.m_StaticBatched);
                    var combined = mr1.m_StaticBatchCombinedMesh;
                    Assert.NotNull(combined);
                    Assert.Same(combined, mf1.sharedMesh);
                    Assert.Same(combined, mf2.sharedMesh);
                    Assert.Equal("Combined Mesh (root: scene)", combined.name);
                    Assert.False(combined.m_Destroyed);
                    Assert.Equal(48, combined.vertexCount);

                    seenCombined.Add(combined);
                    int liveCombined = CountLiveCombinedMeshes() - baselineCombined;
                    if (expectedPerScene < 0) expectedPerScene = liveCombined;
                    Assert.Equal(expectedPerScene, liveCombined);
                    Assert.Equal(1, StaticBatchingUtility.SceneCombinedMeshCount);
                }

                Assert.False(srcA.m_Destroyed);
                Assert.False(srcB.m_Destroyed);
            }
            finally
            {
                SceneManagerInternal.ResetPending();
                SceneManagerInternal.ClearLoadedForSetup();
                StaticBatchingUtility.ResetDomainState();
                if (srcA is not null && !srcA.m_Destroyed) Object.DestroyImmediate(srcA);
                if (srcB is not null && !srcB.m_Destroyed) Object.DestroyImmediate(srcB);
                ProjectInfo.BuildScenes.Clear();
                ProjectInfo.BuildScenes.AddRange(prevBuildScenes);
                SceneLoader.DocumentReader = prevReader;
                ProjectInfo.ProjectPath = prevProjectPath;
                ProjectInfo.ProjectRootPath = prevProjectRoot;
                EditorSession.IsPlaying = prevPlaying;
                EditorSession.InteractiveEditMode = prevInteractive;
                try { if (Directory.Exists(tempDir)) Directory.Delete(tempDir, true); } catch { }
            }
        }

        [Fact]
        public void AdditiveSceneUnload_DestroysOnlyUnloadedSceneCombinedMeshes()
        {
            bool prevInteractive = EditorSession.InteractiveEditMode;
            bool prevPlaying = EditorSession.IsPlaying;
            Mesh src = null;
            try
            {
                EditorSession.InteractiveEditMode = true;
                EditorSession.IsPlaying = true;
                StaticBatchingUtility.ResetDomainState();
                SceneManagerInternal.ClearLoadedForSetup();

                var sceneA = SceneManager.CreateScene("AdditiveBatchA");
                var sceneB = SceneManager.CreateScene("AdditiveBatchB");
                src = MakeTriangleMesh("AdditiveSrc", triangles: 4);

                var (_, mfA1, mrA1) = MakeStaticObject("A1", src, sceneA);
                var (_, _, mrA2) = MakeStaticObject("A2", src, sceneA);
                var (_, _, mrB1) = MakeStaticObject("B1", src, sceneB);
                var (_, _, mrB2) = MakeStaticObject("B2", src, sceneB);

                // Both scenes batch in the same pass: must partition into per-scene combined meshes.
                StaticBatchingUtility.CombineSceneStaticIfNeeded();
                var combinedA = mrA1.m_StaticBatchCombinedMesh;
                var combinedB = mrB1.m_StaticBatchCombinedMesh;
                Assert.NotNull(combinedA);
                Assert.NotNull(combinedB);
                Assert.NotSame(combinedA, combinedB);
                Assert.Same(combinedA, mrA2.m_StaticBatchCombinedMesh);
                Assert.Same(combinedB, mrB2.m_StaticBatchCombinedMesh);
                Assert.Equal(2, StaticBatchingUtility.SceneCombinedMeshCount);

                // Unload scene B only: B's combined mesh must be destroyed while A's survives.
                var unload = SceneManager.UnloadSceneAsync(sceneB);
                Assert.NotNull(unload);
                for (int step = 0; step < 4 && !unload.isDone; step++)
                {
                    Time.BeginFrame(1.0 / 60.0);
                    SceneManagerInternal.PreparePending();
                    SceneManagerInternal.ProcessPending();
                }
                Assert.True(unload.isDone);

                Assert.True(combinedB.m_Destroyed);
                Assert.False(combinedA.m_Destroyed);
                Assert.Same(combinedA, mfA1.sharedMesh);
                Assert.Equal(1, StaticBatchingUtility.SceneCombinedMeshCount);
            }
            finally
            {
                SceneManagerInternal.ResetPending();
                SceneManagerInternal.ClearLoadedForSetup();
                StaticBatchingUtility.ResetDomainState();
                if (src is not null && !src.m_Destroyed) Object.DestroyImmediate(src);
                EditorSession.IsPlaying = prevPlaying;
                EditorSession.InteractiveEditMode = prevInteractive;
            }
        }

        [Fact]
        public void SurvivingDontDestroyOnLoadRenderer_KeepsCombinedMeshUntilDestroyed()
        {
            bool prevInteractive = EditorSession.InteractiveEditMode;
            bool prevPlaying = EditorSession.IsPlaying;
            Mesh src = null;
            GameObject survivingGo = null;
            try
            {
                EditorSession.InteractiveEditMode = true;
                EditorSession.IsPlaying = true;
                StaticBatchingUtility.ResetDomainState();
                SceneManagerInternal.ClearLoadedForSetup();

                var sceneA = SceneManager.CreateScene("SurvivingBatchA");
                var sceneNext = SceneManager.CreateScene("SurvivingBatchNext");
                src = MakeTriangleMesh("SurvivingSrc", triangles: 4);

                var (go1, mf1, mr1) = MakeStaticObject("KeepMe", src, sceneA);
                var (_, _, mr2) = MakeStaticObject("DestroyMe", src, sceneA);
                survivingGo = go1;

                StaticBatchingUtility.CombineSceneStaticIfNeeded();
                var combined = mr1.m_StaticBatchCombinedMesh;
                Assert.NotNull(combined);
                Assert.Same(combined, mr2.m_StaticBatchCombinedMesh);

                // Move go1 to DontDestroyOnLoad before sceneA unloads.
                Object.DontDestroyOnLoad(go1);

                var unload = SceneManager.UnloadSceneAsync(sceneA);
                Assert.NotNull(unload);
                for (int step = 0; step < 4 && !unload.isDone; step++)
                {
                    Time.BeginFrame(1.0 / 60.0);
                    SceneManagerInternal.PreparePending();
                    SceneManagerInternal.ProcessPending();
                }
                Assert.True(unload.isDone);

                // go2 is gone, but go1 still renders from combined -> combined mesh must stay alive.
                Assert.True(mr2.m_Destroyed);
                Assert.False(mr1.m_Destroyed);
                Assert.False(combined.m_Destroyed);
                Assert.Same(combined, mf1.sharedMesh);
                Assert.Equal(1, StaticBatchingUtility.SceneCombinedMeshCount);

                // Once the last surviving renderer is destroyed, the unloaded scene's combined
                // mesh must be destroyed immediately.
                Object.DestroyImmediate(go1);
                survivingGo = null;
                Assert.True(combined.m_Destroyed);
                Assert.Equal(0, StaticBatchingUtility.SceneCombinedMeshCount);
            }
            finally
            {
                if (survivingGo is not null && !survivingGo.m_Destroyed) Object.DestroyImmediate(survivingGo);
                SceneManagerInternal.ResetPending();
                SceneManagerInternal.ClearLoadedForSetup();
                StaticBatchingUtility.ResetDomainState();
                if (src is not null && !src.m_Destroyed) Object.DestroyImmediate(src);
                EditorSession.IsPlaying = prevPlaying;
                EditorSession.InteractiveEditMode = prevInteractive;
            }
        }

        [Fact]
        public void SceneForget_ClearsRenderSettingsAndFrameBuilderDestroyedCaches()
        {
            const BindingFlags StaticNonPublic = BindingFlags.Static | BindingFlags.NonPublic;
            var sceneSettingsField = typeof(RenderSettings).GetField("s_SceneSettings", StaticNonPublic);
            var settingsSceneField = typeof(RenderSettings).GetField("s_SettingsScene", StaticNonPublic);
            var pendingSunField = typeof(RenderSettings).GetField("s_PendingSun", StaticNonPublic);
            var unownedBaselinesField = typeof(RenderSettings).GetField("s_UnownedBaselines", StaticNonPublic);
            var motionSeededField = typeof(FrameBuilder).GetField("s_MotionSeeded", StaticNonPublic);
            var motionTexturesField = typeof(FrameBuilder).GetField("s_MotionTextures", StaticNonPublic);
            var cameraMotionVectorsField = typeof(FrameBuilder).GetField("s_CameraMotionVectors", StaticNonPublic);
            var replacementMaterialsField = typeof(FrameBuilder).GetField("s_ReplacementMaterials", StaticNonPublic);
            var motionPendingField = typeof(FrameBuilder).GetField("s_MotionPendingRenderers", StaticNonPublic);
            var motionDirtyField = typeof(FrameBuilder).GetField("s_MotionDirtyTransforms", StaticNonPublic);

            Assert.NotNull(sceneSettingsField);
            Assert.NotNull(settingsSceneField);
            Assert.NotNull(pendingSunField);
            Assert.NotNull(unownedBaselinesField);
            Assert.NotNull(motionSeededField);
            Assert.NotNull(motionTexturesField);
            Assert.NotNull(cameraMotionVectorsField);
            Assert.NotNull(replacementMaterialsField);
            Assert.NotNull(motionPendingField);
            Assert.NotNull(motionDirtyField);

            var sceneData = SceneRegistry.Create("ForgetRenderSettingsScene", "", -1);
            var unownedScene = SceneRegistry.Create("ForgetUnownedScene", "", -1);
            sceneData.IsLoaded = true;
            unownedScene.IsLoaded = true;
            var sceneFile = new LoadedFile { Path = "Assets/ForgetPendingSun.unity" };
            unownedScene.File = sceneFile;
            SceneRegistry.Loaded.Add(sceneData);
            SceneRegistry.Loaded.Add(unownedScene);

            var prevActive = SceneRegistry.Active;
            bool prevMotionSeeded = (bool)motionSeededField.GetValue(null);
            var prevCameraMotionVectors = (RenderTexture)cameraMotionVectorsField.GetValue(null);

            GameObject motionGo = null;
            GameObject camGo = null;
            RenderTexture motionRt = null;
            Material srcMat = null;
            Material copyMat = null;
            Shader shader = null;
            try
            {
                // 1. RenderSettings: active scene settings + non-active scene's unowned baseline & pending sun resolver.
                SceneRegistry.Active = sceneData;
                RenderSettings.SceneLoaded(sceneData, new YNode(), resolver: null);
                RenderSettings.RefreshBaseline(unownedScene);
                pendingSunField.SetValue(null, ((ObjectRef, IReferenceResolver)?)(new ObjectRef(12345, null, 2), sceneFile));

                var settingsMap = (System.Collections.IDictionary)sceneSettingsField.GetValue(null);
                var unownedTable = unownedBaselinesField.GetValue(null);
                var unownedTryGet = unownedTable.GetType().GetMethod("TryGetValue");
                bool HasUnownedBaseline(SceneData s)
                {
                    var args = new object[] { s, null };
                    return (bool)unownedTryGet.Invoke(unownedTable, args);
                }
                Assert.True(settingsMap.Contains(sceneData));
                Assert.Same(sceneData, settingsSceneField.GetValue(null));
                Assert.True(HasUnownedBaseline(unownedScene));
                Assert.NotNull(pendingSunField.GetValue(null));

                // Forgetting the non-active scene must clear its unowned baseline and pending sun resolver
                // BEFORE scene.File is nulled.
                SceneRegistry.Forget(unownedScene);
                Assert.False(HasUnownedBaseline(unownedScene));
                Assert.Null(pendingSunField.GetValue(null));

                // Forgetting the active scene must clear s_SceneSettings and active slot pointers.
                SceneRegistry.Forget(sceneData);
                Assert.False(settingsMap.Contains(sceneData));
                Assert.Null(settingsSceneField.GetValue(null));

                // 2. FrameBuilder destroyed caches: verify preconditions BEFORE UnloadUnusedAssetsInternal().
                motionSeededField.SetValue(null, true);
                motionGo = new GameObject("MotionCacheCleanupObj");
                var mr = motionGo.AddComponent<MeshRenderer>();
                var tr = motionGo.transform;
                FrameBuilder.RegisterMotionRenderer(mr);
                FrameBuilder.MarkMotionTransformDirty(tr);

                camGo = new GameObject("MotionCamCleanupObj");
                var cam = camGo.AddComponent<Camera>();
                motionRt = new RenderTexture(16, 16, 0);
                var motionTextures = (Dictionary<Camera, RenderTexture>)motionTexturesField.GetValue(null);
                motionTextures[cam] = motionRt;
                cameraMotionVectorsField.SetValue(null, motionRt);

                shader = Shader.Create("TempReplacementShader", 2000);
                srcMat = new Material(shader) { name = "TempSrcMat" };
                copyMat = new Material(shader) { name = "TempCopyMat" };
                var replacementMaterials = (Dictionary<(Material, Shader), (Material Copy, int Version)>)replacementMaterialsField.GetValue(null);
                replacementMaterials[(srcMat, shader)] = (copyMat, srcMat.m_Version);

                // Destroy the owners while the caches still hold them.
                Object.DestroyImmediate(motionGo);
                motionGo = null;
                Object.DestroyImmediate(camGo);
                camGo = null;
                Object.DestroyImmediate(srcMat);

                var pend = (List<Renderer>)motionPendingField.GetValue(null);
                var dirty = (List<Transform>)motionDirtyField.GetValue(null);
                Assert.Contains(mr, pend);
                Assert.Contains(tr, dirty);
                Assert.True(motionTextures.ContainsKey(cam));
                Assert.False(motionRt.m_Destroyed);
                Assert.Same(motionRt, cameraMotionVectorsField.GetValue(null));
                Assert.True(replacementMaterials.ContainsKey((srcMat, shader)));
                Assert.False(copyMat.m_Destroyed);

                // Now UnloadUnusedAssetsInternal() must purge every destroyed cache entry immediately.
                Resources.UnloadUnusedAssetsInternal();

                Assert.DoesNotContain(mr, pend);
                Assert.DoesNotContain(tr, dirty);
                Assert.False(motionTextures.ContainsKey(cam));
                Assert.True(motionRt.m_Destroyed);
                Assert.Null(cameraMotionVectorsField.GetValue(null));
                Assert.False(replacementMaterials.ContainsKey((srcMat, shader)));
                Assert.True(copyMat.m_Destroyed);
            }
            finally
            {
                motionSeededField.SetValue(null, prevMotionSeeded);
                if (prevCameraMotionVectors is not null && !prevCameraMotionVectors.m_Destroyed)
                    cameraMotionVectorsField.SetValue(null, prevCameraMotionVectors);
                if (motionGo is not null && !motionGo.m_Destroyed) Object.DestroyImmediate(motionGo);
                if (camGo is not null && !camGo.m_Destroyed) Object.DestroyImmediate(camGo);
                if (motionRt is not null && !motionRt.m_Destroyed) Object.DestroyImmediate(motionRt);
                if (srcMat is not null && !srcMat.m_Destroyed) Object.DestroyImmediate(srcMat);
                if (copyMat is not null && !copyMat.m_Destroyed) Object.DestroyImmediate(copyMat);
                if (shader is not null && shader.name == "TempReplacementShader" && !shader.m_Destroyed) Object.DestroyImmediate(shader);
                if (SceneRegistry.Get(unownedScene.Handle) != null) SceneRegistry.Forget(unownedScene);
                if (SceneRegistry.Get(sceneData.Handle) != null) SceneRegistry.Forget(sceneData);
                SceneRegistry.Active = prevActive;
                RenderSettings.ClearDomainState();
                FrameBuilder.PurgeDestroyedCaches();
            }
        }

        [Fact]
        public void StandaloneEditorHooks_ForceAssetUnloadAndGCOnSceneLoad_FollowsStandaloneFlag()
        {
            bool prevDesktop = ProjectInfo.IsDesktopPlayer;
            bool prevAndroid = ProjectInfo.IsAndroidPlayer;
            bool prevIos = ProjectInfo.IsIosPlayer;
            try
            {
                ProjectInfo.IsDesktopPlayer = false;
                ProjectInfo.IsAndroidPlayer = false;
                ProjectInfo.IsIosPlayer = false;
                Assert.False(StandaloneEditorHooks.Instance.ForceAssetUnloadAndGCOnSceneLoad);
                ProjectInfo.IsDesktopPlayer = true;
                Assert.True(StandaloneEditorHooks.Instance.ForceAssetUnloadAndGCOnSceneLoad);
            }
            finally
            {
                ProjectInfo.IsDesktopPlayer = prevDesktop;
                ProjectInfo.IsAndroidPlayer = prevAndroid;
                ProjectInfo.IsIosPlayer = prevIos;
            }
        }

        sealed class ReloadTickerBehaviour : MonoBehaviour
        {
            public byte[] Payload;
            public int UpdateCount;
            public int LateUpdateCount;
            public int FixedUpdateCount;

            void Update() => UpdateCount++;
            void LateUpdate() => LateUpdateCount++;
            void FixedUpdate() => FixedUpdateCount++;
        }

        [System.Runtime.CompilerServices.MethodImpl(System.Runtime.CompilerServices.MethodImplOptions.NoInlining)]
        static (WeakReference<ReloadTickerBehaviour> Behaviour, WeakReference<byte[]> Payload) SpawnSceneTicker(
            Scene scene,
            string name)
        {
            var go = new GameObject(name);
            SceneManager.MoveGameObjectToScene(go, scene);
            var mb = go.AddComponent<ReloadTickerBehaviour>();
            var payload = new byte[256 * 1024];
            payload[0] = 42;
            mb.Payload = payload;
            go.SetActive(true);
            return (new WeakReference<ReloadTickerBehaviour>(mb), new WeakReference<byte[]>(payload));
        }

        [Fact]
        public void SceneUnload_CompactsLifecycleUpdateListsAndReleasesDestroyedBehavioursImmediately()
        {
            bool prevInteractive = EditorSession.InteractiveEditMode;
            bool prevPlaying = EditorSession.IsPlaying;
            GameObject persistentGo = null;
            try
            {
                EditorSession.InteractiveEditMode = true;
                EditorSession.IsPlaying = true;
                SceneManagerInternal.ClearLoadedForSetup();

                // Control: a DontDestroyOnLoad behaviour with Update/LateUpdate/FixedUpdate keeps
                // every UpdateList non-empty across scene reloads (preventing m_Items.Clear()).
                var bootstrapScene = SceneManager.CreateScene("LifecycleCompactBootstrap");
                persistentGo = new GameObject("PersistentTicker");
                SceneManager.MoveGameObjectToScene(persistentGo, bootstrapScene);
                var persistent = persistentGo.AddComponent<ReloadTickerBehaviour>();
                persistentGo.SetActive(true);
                Object.DontDestroyOnLoad(persistentGo);

                int expectedPersistentTicks = 0;
                var retired = new List<(WeakReference<ReloadTickerBehaviour> Behaviour, WeakReference<byte[]> Payload)>();

                for (int reload = 0; reload < 4; reload++)
                {
                    var levelScene = SceneManager.CreateScene($"LifecycleCompactLevel_{reload}");
                    var refs = SpawnSceneTicker(levelScene, $"SceneTicker_{reload}");
                    retired.Add(refs);

                    Lifecycle.RunPendingStarts();
                    Lifecycle.RunFixedUpdate();
                    Lifecycle.RunUpdate();
                    Lifecycle.RunLateUpdate();
                    expectedPersistentTicks++;

                    Assert.Equal(expectedPersistentTicks, persistent.UpdateCount);
                    Assert.Equal(expectedPersistentTicks, persistent.LateUpdateCount);
                    Assert.Equal(expectedPersistentTicks, persistent.FixedUpdateCount);

                    var unload = SceneManager.UnloadSceneAsync(levelScene);
                    Assert.NotNull(unload);
                    for (int step = 0; step < 4 && !unload.isDone; step++)
                    {
                        Time.BeginFrame(1.0 / 60.0);
                        SceneManagerInternal.PreparePending();
                        SceneManagerInternal.ProcessPending();
                    }
                    Assert.True(unload.isDone);

                    ObjectRegistry.Compact();
                    GC.Collect(GC.MaxGeneration, GCCollectionMode.Aggressive, blocking: true, compacting: true);
                    GC.WaitForPendingFinalizers();
                    GC.Collect(GC.MaxGeneration, GCCollectionMode.Aggressive, blocking: true, compacting: true);

                    // Destroyed behaviours and their referenced payloads must not stay pinned in
                    // deferred-removal UpdateList backing arrays across even a single reload.
                    Assert.False(refs.Behaviour.TryGetTarget(out _), $"Reload {reload}: destroyed MonoBehaviour stayed pinned in Lifecycle.UpdateList");
                    Assert.False(refs.Payload.TryGetTarget(out _), $"Reload {reload}: destroyed MonoBehaviour payload stayed pinned");
                }

                // Control: the persistent behaviour still receives callbacks after compaction.
                Lifecycle.RunFixedUpdate();
                Lifecycle.RunUpdate();
                Lifecycle.RunLateUpdate();
                expectedPersistentTicks++;
                Assert.Equal(expectedPersistentTicks, persistent.UpdateCount);
                Assert.Equal(expectedPersistentTicks, persistent.LateUpdateCount);
                Assert.Equal(expectedPersistentTicks, persistent.FixedUpdateCount);
            }
            finally
            {
                if (persistentGo is not null && !persistentGo.m_Destroyed) Object.DestroyImmediate(persistentGo);
                Lifecycle.CompactRemoved();
                SceneManagerInternal.ResetPending();
                SceneManagerInternal.ClearLoadedForSetup();
                EditorSession.IsPlaying = prevPlaying;
                EditorSession.InteractiveEditMode = prevInteractive;
            }
        }

        sealed class ReentrantCompactBehaviour : MonoBehaviour
        {
            public Action OnUpdate;
            public byte[] Payload;

            void Update() => OnUpdate?.Invoke();
        }

        sealed class PendingStartBehaviour : MonoBehaviour
        {
            public byte[] Payload;
            public int StartCount;

            void Start() => StartCount++;
        }

        [System.Runtime.CompilerServices.MethodImpl(System.Runtime.CompilerServices.MethodImplOptions.NoInlining)]
        static (WeakReference<ReentrantCompactBehaviour> Behaviour, WeakReference<byte[]> Payload) SpawnReentrantCompactTicker()
        {
            var go = new GameObject("ReentrantCompactVictim");
            var mb = go.AddComponent<ReentrantCompactBehaviour>();
            var payload = new byte[128 * 1024];
            payload[0] = 7;
            mb.Payload = payload;
            mb.OnUpdate = () =>
            {
                Object.DestroyImmediate(go);
                Lifecycle.CompactRemoved();
            };
            go.SetActive(true);
            return (new WeakReference<ReentrantCompactBehaviour>(mb), new WeakReference<byte[]>(payload));
        }

        [System.Runtime.CompilerServices.MethodImpl(System.Runtime.CompilerServices.MethodImplOptions.NoInlining)]
        static (WeakReference<PendingStartBehaviour> Behaviour, WeakReference<byte[]> Payload) SpawnAndDestroyPendingStartVictim()
        {
            var go = new GameObject("PendingStartVictim");
            var mb = go.AddComponent<PendingStartBehaviour>();
            var payload = new byte[128 * 1024];
            payload[0] = 9;
            mb.Payload = payload;
            go.SetActive(true);
            Object.DestroyImmediate(go);
            return (new WeakReference<PendingStartBehaviour>(mb), new WeakReference<byte[]>(payload));
        }

        [Fact]
        public void Lifecycle_CompactRemoved_ReentrantInsideUpdate_DefersCompactionAndPreservesPersistentBehaviour()
        {
            bool prevInteractive = EditorSession.InteractiveEditMode;
            bool prevPlaying = EditorSession.IsPlaying;
            GameObject persistentGo = null;
            try
            {
                EditorSession.InteractiveEditMode = true;
                EditorSession.IsPlaying = true;
                SceneManagerInternal.ClearLoadedForSetup();

                persistentGo = new GameObject("PersistentReentrantControl");
                var persistent = persistentGo.AddComponent<ReloadTickerBehaviour>();
                persistentGo.SetActive(true);

                var victimRefs = SpawnReentrantCompactTicker();

                // Running Update invokes DestroyImmediate + Lifecycle.CompactRemoved() while
                // m_RunningDepth > 0; compaction must defer safely to FlushPendingAndCompact()
                // without skipping the persistent behaviour or pinning the victim afterwards.
                Lifecycle.RunUpdate();
                Assert.Equal(1, persistent.UpdateCount);

                ObjectRegistry.Compact();
                GC.Collect(GC.MaxGeneration, GCCollectionMode.Aggressive, blocking: true, compacting: true);
                GC.WaitForPendingFinalizers();
                GC.Collect(GC.MaxGeneration, GCCollectionMode.Aggressive, blocking: true, compacting: true);

                Assert.False(victimRefs.Behaviour.TryGetTarget(out _), "Reentrant CompactRemoved must release destroyed Update behaviour once RunUpdate finishes");
                Assert.False(victimRefs.Payload.TryGetTarget(out _), "Reentrant CompactRemoved must release destroyed Update behaviour payload");

                // Control: persistent behaviour keeps ticking cleanly on the next frame.
                Lifecycle.RunUpdate();
                Assert.Equal(2, persistent.UpdateCount);
            }
            finally
            {
                if (persistentGo is not null && !persistentGo.m_Destroyed) Object.DestroyImmediate(persistentGo);
                Lifecycle.CompactRemoved();
                SceneManagerInternal.ResetPending();
                SceneManagerInternal.ClearLoadedForSetup();
                EditorSession.IsPlaying = prevPlaying;
                EditorSession.InteractiveEditMode = prevInteractive;
            }
        }

        [Fact]
        public void Lifecycle_CompactRemoved_CompactsPendingStartWhilePreservingUnstartedPersistentBehaviour()
        {
            bool prevInteractive = EditorSession.InteractiveEditMode;
            bool prevPlaying = EditorSession.IsPlaying;
            GameObject persistentGo = null;
            try
            {
                EditorSession.InteractiveEditMode = true;
                EditorSession.IsPlaying = true;
                SceneManagerInternal.ClearLoadedForSetup();

                // Control: an unstarted persistent behaviour keeps s_PendingStartSet non-empty.
                persistentGo = new GameObject("UnstartedPersistentControl");
                var persistent = persistentGo.AddComponent<PendingStartBehaviour>();
                persistentGo.SetActive(true);

                var victimRefs = SpawnAndDestroyPendingStartVictim();

                Lifecycle.CompactRemoved();
                ObjectRegistry.Compact();
                GC.Collect(GC.MaxGeneration, GCCollectionMode.Aggressive, blocking: true, compacting: true);
                GC.WaitForPendingFinalizers();
                GC.Collect(GC.MaxGeneration, GCCollectionMode.Aggressive, blocking: true, compacting: true);

                Assert.False(victimRefs.Behaviour.TryGetTarget(out _), "Destroyed unstarted MonoBehaviour must not stay pinned in s_PendingStart after CompactRemoved");
                Assert.False(victimRefs.Payload.TryGetTarget(out _), "Destroyed unstarted MonoBehaviour payload must not stay pinned");

                // Control: the unstarted persistent behaviour still receives Start once.
                Lifecycle.RunPendingStarts();
                Assert.Equal(1, persistent.StartCount);
            }
            finally
            {
                if (persistentGo is not null && !persistentGo.m_Destroyed) Object.DestroyImmediate(persistentGo);
                Lifecycle.CompactRemoved();
                SceneManagerInternal.ResetPending();
                SceneManagerInternal.ClearLoadedForSetup();
                EditorSession.IsPlaying = prevPlaying;
                EditorSession.InteractiveEditMode = prevInteractive;
            }
        }

        [Fact]
        public void UnloadUnusedAssetsInternal_CompactsTransformPendingDirtyAndReleasesIdleTemporaryRenderTextures()
        {
            Assert.True(EditorHooks.IsEditorLoaded, "Precondition: EditorHooks must be active so Transform.QueuePendingDirty records dirty IDs");
            var pendingIdsField = typeof(Transform).GetField(
                "s_PendingDirtyIds",
                BindingFlags.NonPublic | BindingFlags.Static);
            Assert.NotNull(pendingIdsField);

            var liveGo = new GameObject("LiveDirtyTransform");
            var deadGo = new GameObject("DeadDirtyTransform");
            var idleRt = RenderTexture.GetTemporary(32, 32, 0);
            var activeRt = RenderTexture.GetTemporary(32, 32, 0);
            try
            {
                liveGo.transform.position = new Vector3(1f, 2f, 3f);
                deadGo.transform.position = new Vector3(4f, 5f, 6f);
                int liveId = liveGo.transform.GetInstanceID();
                int deadId = deadGo.transform.GetInstanceID();

                var pendingIdsBefore = (List<int>)pendingIdsField.GetValue(null);
                Assert.Contains(liveId, pendingIdsBefore);
                Assert.Contains(deadId, pendingIdsBefore);

                Object.DestroyImmediate(deadGo);
                RenderTexture.ReleaseTemporary(idleRt);

                Resources.UnloadUnusedAssetsInternal();

                var pendingIds = (List<int>)pendingIdsField.GetValue(null);
                Assert.DoesNotContain(deadId, pendingIds);
                Assert.Contains(liveId, pendingIds);
                Assert.True(idleRt.m_Destroyed, "Idle temporary RenderTexture must be released on UnloadUnusedAssetsInternal");
                Assert.False(activeRt.m_Destroyed, "Control: in-use temporary RenderTexture must remain live");
                // Control: live transform remains intact.
                Assert.False(liveGo.m_Destroyed);
                Assert.Equal(liveId, liveGo.transform.GetInstanceID());
            }
            finally
            {
                if (liveGo is not null && !liveGo.m_Destroyed) Object.DestroyImmediate(liveGo);
                if (deadGo is not null && !deadGo.m_Destroyed) Object.DestroyImmediate(deadGo);
                if (activeRt is not null && !activeRt.m_Destroyed) RenderTexture.ReleaseTemporary(activeRt);
                RenderTexture.ReleaseIdleTemporaries();
                Transform.CompactPendingDirty();
            }
        }

        [Fact]
        public void UnloadUnusedAssetsNow_TrimsNativeCachesOnMobileEvenWithoutOpenedBundles()
        {
            bool prevAndroid = ProjectInfo.IsAndroidPlayer;
            bool prevIos = ProjectInfo.IsIosPlayer;
            var prevOverride = Native.CallOverride;
            var anyBundleField = typeof(BundleFiles).GetField(
                "s_AnyBundleOpened",
                BindingFlags.NonPublic | BindingFlags.Static);
            Assert.NotNull(anyBundleField);
            bool prevAnyBundle = (bool)anyBundleField.GetValue(null);
            int trimCalls = 0;
            try
            {
                anyBundleField.SetValue(null, false);
                Native.CallOverride = (op, _) =>
                {
                    if (op == "bundle-trim-caches") trimCalls++;
                    return "{}";
                };

                // Control: non-mobile runtime with zero opened bundles does not call bundle-trim-caches.
                ProjectInfo.IsAndroidPlayer = false;
                ProjectInfo.IsIosPlayer = false;
                Resources.UnloadUnusedAssetsNow(forceGc: false);
                Assert.Equal(0, trimCalls);

                // Android runtime evicts native decode/document caches even with zero opened bundles.
                ProjectInfo.IsAndroidPlayer = true;
                Resources.UnloadUnusedAssetsNow(forceGc: false);
                Assert.Equal(1, trimCalls);

                // iOS runtime evicts native decode/document caches even with zero opened bundles.
                ProjectInfo.IsAndroidPlayer = false;
                ProjectInfo.IsIosPlayer = true;
                Resources.UnloadUnusedAssetsNow(forceGc: false);
                Assert.Equal(2, trimCalls);
            }
            finally
            {
                Native.CallOverride = prevOverride;
                anyBundleField.SetValue(null, prevAnyBundle);
                ProjectInfo.IsAndroidPlayer = prevAndroid;
                ProjectInfo.IsIosPlayer = prevIos;
            }
        }

        [Fact]
        public void BuildSceneDocumentCache_HitsOnReload_RespectsCaps_AndClearsOnLowMemory()
        {
            bool prevAndroid = ProjectInfo.IsAndroidPlayer;
            bool prevDesktop = ProjectInfo.IsDesktopPlayer;
            bool prevIos = ProjectInfo.IsIosPlayer;
            var prevReader = SceneLoader.DocumentReader;
            var prevLoaderOverride = Native.DocumentLoaderOverride;
            try
            {
                BuildSceneDocumentCache.Clear();
                BuildSceneDocumentCache.ResetStats();
                ProjectInfo.IsDesktopPlayer = false;
                ProjectInfo.IsIosPlayer = false;

                int readCalls = 0;
                Func<string, List<YDocument>> readerA = key =>
                {
                    readCalls++;
                    return new List<YDocument>
                    {
                        new YDocument
                        {
                            ClassId = 1,
                            FileId = readCalls,
                            TypeName = "GameObject",
                            Body = new YNode
                            {
                                Kind = YKind.Map,
                                Keys = new[] { "m_Name" },
                                Values = new[] { new YNode { Kind = YKind.Scalar, Scalar = key } },
                            },
                        },
                    };
                };

                // Control: in Editor mode (!IsStandalonePlayer), build scenes are never cached so
                // edits on disk are never shadowed.
                ProjectInfo.IsAndroidPlayer = false;
                SceneLoader.DocumentReader = readerA;
                var scene1 = new SceneData { Name = "Level1", Path = "Assets/Scenes/Level1.unity" };
                var ed1 = SceneLoader.ReadDocuments(scene1);
                var ed2 = SceneLoader.ReadDocuments(scene1);
                Assert.NotSame(ed1, ed2);
                Assert.Equal(2, readCalls);
                Assert.Equal(0, BuildSceneDocumentCache.Count);

                // Standalone Android player: repeated reloads of the exact same build scene hit
                // BuildSceneDocumentCache via both SceneLoader.ReadDocuments and Native.TryLoadDocumentsOffMain.
                ProjectInfo.IsAndroidPlayer = true;
                readCalls = 0;
                var first = SceneLoader.ReadDocuments(scene1);
                Assert.Equal(1, readCalls);
                Assert.Equal(1, BuildSceneDocumentCache.Count);
                Assert.True(BuildSceneDocumentCache.TotalEstimatedBytes > 0);
                Assert.True(BuildSceneDocumentCache.TotalEstimatedBytes <= BuildSceneDocumentCache.MaxTotalBytes);

                var second = SceneLoader.ReadDocuments(scene1);
                Assert.Same(first, second);
                Assert.Equal(1, readCalls);
                Assert.True(BuildSceneDocumentCache.HitCount >= 1);

                // Swapping DocumentReader must NOT return stale documents from readerA.
                int readerBCalls = 0;
                SceneLoader.DocumentReader = key =>
                {
                    readerBCalls++;
                    return new List<YDocument> { new YDocument { ClassId = 1, FileId = 999, TypeName = "GameObject", Body = new YNode() } };
                };
                var fromB = SceneLoader.ReadDocuments(scene1);
                Assert.NotSame(first, fromB);
                Assert.Equal(1, readerBCalls);

                // Native.TryLoadDocumentsOffMain hits BuildSceneDocumentCache on standalone native
                // builds (DocumentLoaderOverride == null) and skips non-.unity asset keys (GUIDs).
                BuildSceneDocumentCache.Clear();
                Native.DocumentLoaderOverride = null;
                var stageADocs = new List<YDocument>
                {
                    new YDocument
                    {
                        ClassId = 1,
                        FileId = 101,
                        TypeName = "GameObject",
                        Body = new YNode
                        {
                            Kind = YKind.Map,
                            Keys = new[] { "m_Name" },
                            Values = new[] { new YNode { Kind = YKind.Scalar, Scalar = "StageA" } },
                        },
                    },
                };
                BuildSceneDocumentCache.Store("Assets/Scenes/StageA.unity", Native.LoadDocuments, null, stageADocs);
                var omHit = Native.TryLoadDocumentsOffMain("Assets/Scenes/StageA.unity");
                Assert.Same(stageADocs, omHit);
                // Non-scene asset GUID is never eligible for BuildSceneDocumentCache.
                Assert.False(BuildSceneDocumentCache.IsEligibleKey("0123456789abcdef0123456789abcdef"));
                Assert.False(BuildSceneDocumentCache.IsEligibleKey("bundle:1/CAB-level"));
                BuildSceneDocumentCache.Store("0123456789abcdef0123456789abcdef", Native.LoadDocuments, null, stageADocs);
                Assert.Equal(1, BuildSceneDocumentCache.Count);

                // Bounded entry cap (MaxEntries = 4) evicts LRU on a 5th distinct scene.
                Assert.Equal(4, BuildSceneDocumentCache.MaxEntries);
                Assert.Equal(8 * 1024 * 1024, BuildSceneDocumentCache.MaxTotalBytes);
                var stageBDocs = new List<YDocument> { new YDocument { ClassId = 1, FileId = 102, TypeName = "GameObject", Body = new YNode() } };
                var stageCDocs = new List<YDocument> { new YDocument { ClassId = 1, FileId = 103, TypeName = "GameObject", Body = new YNode() } };
                var stageDDocs = new List<YDocument> { new YDocument { ClassId = 1, FileId = 104, TypeName = "GameObject", Body = new YNode() } };
                var stageEDocs = new List<YDocument> { new YDocument { ClassId = 1, FileId = 105, TypeName = "GameObject", Body = new YNode() } };
                BuildSceneDocumentCache.Store("Assets/Scenes/StageB.unity", Native.LoadDocuments, null, stageBDocs);
                BuildSceneDocumentCache.Store("Assets/Scenes/StageC.unity", Native.LoadDocuments, null, stageCDocs);
                BuildSceneDocumentCache.Store("Assets/Scenes/StageD.unity", Native.LoadDocuments, null, stageDDocs);
                Assert.Equal(4, BuildSceneDocumentCache.Count);
                BuildSceneDocumentCache.Store("Assets/Scenes/StageE.unity", Native.LoadDocuments, null, stageEDocs);
                Assert.Equal(BuildSceneDocumentCache.MaxEntries, BuildSceneDocumentCache.Count);
                Assert.False(BuildSceneDocumentCache.TryGet("Assets/Scenes/StageA.unity", Native.LoadDocuments, null, out _));
                Assert.True(BuildSceneDocumentCache.TryGet("Assets/Scenes/StageB.unity", Native.LoadDocuments, null, out _));
                Assert.True(BuildSceneDocumentCache.TryGet("Assets/Scenes/StageC.unity", Native.LoadDocuments, null, out _));
                Assert.True(BuildSceneDocumentCache.TryGet("Assets/Scenes/StageD.unity", Native.LoadDocuments, null, out _));
                Assert.True(BuildSceneDocumentCache.TryGet("Assets/Scenes/StageE.unity", Native.LoadDocuments, null, out _));

                // Oversized scene (> 8 MiB) is rejected without evicting existing cached scenes.
                var hugeScene = new List<YDocument>
                {
                    new YDocument
                    {
                        ClassId = 1,
                        FileId = 777,
                        TypeName = "GameObject",
                        Body = new YNode
                        {
                            Kind = YKind.Map,
                            Keys = new[] { "blob" },
                            Values = new[] { new YNode { Kind = YKind.Scalar, RawBytes = new byte[BuildSceneDocumentCache.MaxTotalBytes + 128] } },
                        },
                    },
                };
                BuildSceneDocumentCache.Store("Assets/Scenes/Huge.unity", Native.LoadDocuments, null, hugeScene);
                Assert.Equal(BuildSceneDocumentCache.MaxEntries, BuildSceneDocumentCache.Count);
                Assert.False(BuildSceneDocumentCache.TryGet("Assets/Scenes/Huge.unity", Native.LoadDocuments, null, out _));
                Assert.True(BuildSceneDocumentCache.TryGet("Assets/Scenes/StageC.unity", Native.LoadDocuments, null, out _));

                // Application.lowMemory clears the entire cache immediately.
                Application.Internal_LowMemory();
                Assert.Equal(0, BuildSceneDocumentCache.Count);
                Assert.Equal(0, BuildSceneDocumentCache.TotalEstimatedBytes);
            }
            finally
            {
                BuildSceneDocumentCache.Clear();
                SceneLoader.DocumentReader = prevReader;
                Native.DocumentLoaderOverride = prevLoaderOverride;
                ProjectInfo.IsAndroidPlayer = prevAndroid;
                ProjectInfo.IsDesktopPlayer = prevDesktop;
                ProjectInfo.IsIosPlayer = prevIos;
            }
        }

        [System.Runtime.CompilerServices.MethodImpl(System.Runtime.CompilerServices.MethodImplOptions.NoInlining)]
        static int SeedDeadAssetAndDrop(string guid, string path)
        {
            var mat = new Material { name = "DeadSingleReloadMat", IsPersistentAsset = true };
            int id = mat.GetInstanceID();
            var file = new LoadedFile { Guid = guid, Path = path, MainObject = mat };
            file.Objects[2100000] = mat;
            AssetDatabaseRuntime.AddLoaded(file);
            return id;
        }

        [System.Runtime.CompilerServices.MethodImpl(System.Runtime.CompilerServices.MethodImplOptions.NoInlining)]
        static int SeedDeadTextureAndDrop(string guid, string path, int width, int height, TextureFormat format)
        {
            var tex = new Texture2D(width, height, format, mipChain: false) { name = "DeadSingleReloadTex", IsPersistentAsset = true };
            int id = tex.GetInstanceID();
            var file = new LoadedFile { Guid = guid, Path = path, MainObject = tex };
            file.Objects[2800000] = tex;
            AssetDatabaseRuntime.AddLoaded(file);
            return id;
        }

        [Fact]
        public void MobileUnloadAfterSingleLoad_SkipsGcAndNativeTrimWhenIdleUnderBudget_AndRunsWhenDetachedOrPressured()
        {
            bool prevAndroid = ProjectInfo.IsAndroidPlayer;
            bool prevIos = ProjectInfo.IsIosPlayer;
            var prevCallOverride = Native.CallOverride;
            var prevPressureOverride = Resources.MobileUnloadPressureOverride;
            const string deadGuid = "c0de0000000000000000000000009911";
            const string explicitGuid = "c0de0000000000000000000000009912";
            const string pressuredGuid = "c0de0000000000000000000000009913";
            int trimCalls = 0;
            try
            {
                const long mb = 1024L * 1024L;
                Resources.s_MobileSingleUnloadSinceGc = 0;
                // Verify managed heap threshold calculation directly (including committed GC
                // segments exceeding the cap while live managed heap remains low).
                Assert.False(Resources.IsMobileUnloadUnderMemoryPressure(
                    managedHeapBytes: 32L * mb,
                    committedHeapBytes: 48L * mb,
                    totalAvailableMemoryBytes: 320L * mb));
                Assert.True(Resources.IsMobileUnloadUnderMemoryPressure(
                    managedHeapBytes: 24L * mb,
                    committedHeapBytes: Resources.MobileUnloadForceGcHeapBytes,
                    totalAvailableMemoryBytes: 320L * mb));
                Assert.True(Resources.IsMobileUnloadUnderMemoryPressure(
                    managedHeapBytes: Resources.MobileUnloadForceGcHeapBytes,
                    committedHeapBytes: Resources.MobileUnloadForceGcHeapBytes,
                    totalAvailableMemoryBytes: 320L * mb));
                // Tight 120 MiB budget -> 60% = 72 MiB (< 96 MiB floor).
                Assert.True(Resources.IsMobileUnloadUnderMemoryPressure(
                    managedHeapBytes: 75L * mb,
                    committedHeapBytes: 75L * mb,
                    totalAvailableMemoryBytes: 120L * mb));

                // Verify PSS/RSS awareness: healthy 400–500 MiB games on >= 2 GiB devices stay
                // non-pressured when managed heap is low, while a 600+ MiB native/GPU footprint
                // triggers memory pressure even when managed heap is < 96 MiB.
                Assert.False(Resources.IsMobileUnloadUnderMemoryPressure(
                    managedHeapBytes: 36L * mb,
                    committedHeapBytes: 48L * mb,
                    totalAvailableMemoryBytes: 1024L * mb,
                    processWorkingSetBytes: 480L * mb,
                    totalDeviceMemoryBytes: 4096L * mb));
                Assert.True(Resources.IsMobileUnloadUnderMemoryPressure(
                    managedHeapBytes: 36L * mb,
                    committedHeapBytes: 48L * mb,
                    totalAvailableMemoryBytes: 1024L * mb,
                    processWorkingSetBytes: Resources.MobileUnloadForceGcRssBytes,
                    totalDeviceMemoryBytes: 4096L * mb));
                // Low-RAM 1 GiB device: 30% = 307 MiB -> 290 MiB stays fast, 310 MiB triggers pressure.
                Assert.False(Resources.IsMobileUnloadUnderMemoryPressure(
                    managedHeapBytes: 32L * mb,
                    committedHeapBytes: 48L * mb,
                    totalAvailableMemoryBytes: 512L * mb,
                    processWorkingSetBytes: 290L * mb,
                    totalDeviceMemoryBytes: 1024L * mb));
                Assert.True(Resources.IsMobileUnloadUnderMemoryPressure(
                    managedHeapBytes: 32L * mb,
                    committedHeapBytes: 48L * mb,
                    totalAvailableMemoryBytes: 512L * mb,
                    processWorkingSetBytes: 310L * mb,
                    totalDeviceMemoryBytes: 1024L * mb));
                // Ultra-low-RAM 512 MiB device: clamped at 256 MiB floor so routine loads do not thrash.
                Assert.False(Resources.IsMobileUnloadUnderMemoryPressure(
                    managedHeapBytes: 24L * mb,
                    committedHeapBytes: 32L * mb,
                    totalAvailableMemoryBytes: 256L * mb,
                    processWorkingSetBytes: 240L * mb,
                    totalDeviceMemoryBytes: 512L * mb));
                Assert.True(Resources.IsMobileUnloadUnderMemoryPressure(
                    managedHeapBytes: 24L * mb,
                    committedHeapBytes: 32L * mb,
                    totalAvailableMemoryBytes: 256L * mb,
                    processWorkingSetBytes: Resources.MobileUnloadMinRssThresholdBytes,
                    totalDeviceMemoryBytes: 512L * mb));

                Native.CallOverride = (op, _) =>
                {
                    if (op == "bundle-trim-caches") trimCalls++;
                    return "{}";
                };

                // Direct Resources.TrimNativeCaches() always trims regardless of platform or bundles.
                ProjectInfo.IsAndroidPlayer = false;
                ProjectInfo.IsIosPlayer = false;
                Resources.TrimNativeCaches();
                Assert.Equal(1, trimCalls);

                // Android rapid same-level reload with zero unreachable assets and memory below budget:
                // skips Reachability.Walk(), blocking Gen2 GC, and preserves warm native decode caches.
                ProjectInfo.IsAndroidPlayer = true;
                Resources.MobileUnloadPressureOverride = () => false;
                Resources.UnloadUnusedAssetsNow(forceGc: false);
                Resources.s_MobileSingleUnloadSinceGc = 0;
                trimCalls = 0;
                int gcBefore = Resources.s_UnloadGcCount;
                int walkBefore = Resources.s_ReachabilityWalkCount;

                for (int step = 1; step < Resources.MobileUnloadGcInterval; step++)
                {
                    Resources.UnloadAfterSingleLoad();
                    Assert.Equal(gcBefore, Resources.s_UnloadGcCount);
                    Assert.Equal(0, trimCalls);
                }
                // On the Nth consecutive low-pressure single-scene load, the periodic cadence
                // sweep runs compacting Gen2 GC and native cache trim even when no assets were
                // detached so Scudo free pages and Gen2 garbage do not accumulate indefinitely.
                Resources.UnloadAfterSingleLoad();
                Assert.Equal(gcBefore + 1, Resources.s_UnloadGcCount);
                Assert.Equal(1, trimCalls);
                Assert.Equal(0, Resources.s_MobileSingleUnloadSinceGc);
                gcBefore = Resources.s_UnloadGcCount;
                trimCalls = 0;

                // Control 1: on low-pressure mobile single-scene transitions below MobileUnloadGcInterval,
                // skip Reachability.Walk(), blocking Gen2 GC, and native decode-cache wipes so cross-level
                // shared assets remain warm in AssetDatabaseRuntime while still running
                // UnloadUnusedAssetsInternal() (e.g. releasing idle temp RTs).
                int deadId = SeedDeadAssetAndDrop(deadGuid, "Assets/Resources/DeadSingleReloadMat.mat");
                var idleRt = RenderTexture.GetTemporary(64, 64, 0);
                RenderTexture.ReleaseTemporary(idleRt);
                walkBefore = Resources.s_ReachabilityWalkCount;
                for (int step = 1; step < Resources.MobileUnloadGcInterval; step++)
                {
                    Resources.UnloadAfterSingleLoad();
                    Assert.Equal(walkBefore, Resources.s_ReachabilityWalkCount);
                    Assert.Equal(gcBefore, Resources.s_UnloadGcCount);
                    Assert.Equal(0, trimCalls);
                    Assert.Equal(step, Resources.s_MobileSingleUnloadSinceGc);
                    Assert.True(AssetDatabaseRuntime.IsLoaded(deadGuid));
                }
                Assert.True(idleRt.m_Destroyed);

                // Control 2 (periodic cadence): the Nth consecutive unload walks reachability,
                // collects, unloads the dead asset, trims native caches, and resets the counter.
                Resources.UnloadAfterSingleLoad();
                Assert.Equal(walkBefore + 1, Resources.s_ReachabilityWalkCount);
                Assert.Equal(gcBefore + 1, Resources.s_UnloadGcCount);
                Assert.Equal(1, trimCalls);
                Assert.Equal(0, Resources.s_MobileSingleUnloadSinceGc);
                Assert.False(AssetDatabaseRuntime.IsLoaded(deadGuid));
                Assert.Null(ObjectRegistry.FindById(deadId));

                // Control 3 (explicit Resources.UnloadUnusedAssets preservation): explicit user
                // calls ALWAYS walk reachability, collect, evict dead assets, and trim native caches
                // immediately even on mobile low-pressure at step 0.
                int explicitId = SeedDeadAssetAndDrop(explicitGuid, "Assets/Resources/ExplicitUnloadMat.mat");
                gcBefore = Resources.s_UnloadGcCount;
                walkBefore = Resources.s_ReachabilityWalkCount;
                trimCalls = 0;
                Resources.UnloadUnusedAssetsNow();
                Assert.Equal(walkBefore + 1, Resources.s_ReachabilityWalkCount);
                Assert.Equal(gcBefore + 1, Resources.s_UnloadGcCount);
                Assert.Equal(1, trimCalls);
                Assert.False(AssetDatabaseRuntime.IsLoaded(explicitGuid));
                Assert.Null(ObjectRegistry.FindById(explicitId));

                // Control 4 (memory pressure): under memory pressure (managed heap OR RSS ceiling),
                // mobile UnloadAfterSingleLoad immediately walks, collects, evicts dead assets, and
                // trims native caches on the very first unload.
                Resources.MobileUnloadPressureOverride = () => true;
                int pressuredId = SeedDeadTextureAndDrop(
                    pressuredGuid, "Assets/Resources/PressuredDeadTex.png", 1024, 1024, TextureFormat.RGBA32);
                gcBefore = Resources.s_UnloadGcCount;
                walkBefore = Resources.s_ReachabilityWalkCount;
                trimCalls = 0;
                Resources.UnloadAfterSingleLoad();
                Assert.Equal(walkBefore + 1, Resources.s_ReachabilityWalkCount);
                Assert.Equal(gcBefore + 1, Resources.s_UnloadGcCount);
                Assert.Equal(1, trimCalls);
                Assert.Equal(0, Resources.s_MobileSingleUnloadSinceGc);
                Assert.False(AssetDatabaseRuntime.IsLoaded(pressuredGuid));
                Assert.Null(ObjectRegistry.FindById(pressuredId));

                // Control 5 (fresh OS RSS sample): IsMobileUnloadUnderMemoryPressure() invalidates
                // ProfilerCore's 250 ms OS memory cache before sampling so adjacent-frame checks
                // never act on stale pre-GC RSS or miss a scene-load RSS spike.
                Resources.MobileUnloadPressureOverride = null;
                long osReadsBefore = Unbound.Runtime.Profiling.ProfilerCore.OsMemoryReadCount;
                _ = Resources.IsMobileUnloadUnderMemoryPressure();
                long osReadsAfterFirst = Unbound.Runtime.Profiling.ProfilerCore.OsMemoryReadCount;
                Assert.True(osReadsAfterFirst > osReadsBefore);
                _ = Resources.IsMobileUnloadUnderMemoryPressure();
                Assert.True(Unbound.Runtime.Profiling.ProfilerCore.OsMemoryReadCount > osReadsAfterFirst);
            }
            finally
            {
                Resources.s_MobileSingleUnloadSinceGc = 0;
                Resources.s_LastFullUnloadFrame = -1;
                AssetDatabaseRuntime.Invalidate(deadGuid);
                AssetDatabaseRuntime.Invalidate(explicitGuid);
                AssetDatabaseRuntime.Invalidate(pressuredGuid);
                Resources.MobileUnloadPressureOverride = prevPressureOverride;
                Native.CallOverride = prevCallOverride;
                ProjectInfo.IsAndroidPlayer = prevAndroid;
                ProjectInfo.IsIosPlayer = prevIos;
            }
        }
    }
}
