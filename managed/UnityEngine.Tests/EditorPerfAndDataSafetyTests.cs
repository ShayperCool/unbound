using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Runtime.Loader;
using System.Text;
using System.Text.Json;
using Unbound.Host;
using Unbound.Mcp;
using Unbound.Runtime;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;
using Xunit;
using Object = UnityEngine.Object;

namespace UnityEngine.Tests
{
    [Collection("Frames")]
    public sealed class EditorPerfAndDataSafetyTests : IDisposable
    {
        readonly IDisposable m_Release = TestRelease.Pin(TestRelease.Measured);
        readonly string m_Project = Path.Combine(Path.GetTempPath(), "unbound-editor-perf-safety-" + Guid.NewGuid().ToString("N"));
        readonly string m_PreviousProject = ProjectInfo.ProjectPath;
        readonly bool m_PreviousPlaying = Unbound.Editor.EditorSession.IsPlaying;
        readonly bool m_PreviousInteractive = Unbound.Editor.EditorSession.InteractiveEditMode;
        readonly bool m_PreviousStartedInEdit = Unbound.Editor.EditorSession.StartedInEditMode;
        readonly SceneData m_PreviousActiveScene = SceneRegistry.Active;
        readonly bool m_PreviousAutoSave = StageNavigationManager.instance.autoSave;
        readonly List<Object> m_Made = new List<Object>();
        readonly List<LoadedFile> m_Files = new List<LoadedFile>();
        readonly SceneData m_MainScene;

        public EditorPerfAndDataSafetyTests()
        {
            Directory.CreateDirectory(Path.Combine(m_Project, "Assets"));
            Directory.CreateDirectory(Path.Combine(m_Project, "ProjectSettings"));
            ProjectInfo.ProjectPath = m_Project;
            AssetDatabase.Invalidate();
            Unbound.Editor.EditorSession.IsPlaying = false;
            Unbound.Editor.EditorSession.InteractiveEditMode = true;
            Unbound.Editor.EditorSession.StartedInEditMode = true;
            EditorGuiNativeBridge.EnsureHooksRegistered();

            m_MainScene = SceneRegistry.Create("PerfSafetyScene", "Assets/PerfSafetyScene.unity", 0);
            m_MainScene.IsLoaded = true;
            SceneRegistry.Loaded.Add(m_MainScene);
            SceneRegistry.Active = m_MainScene;
        }

        public void Dispose()
        {
            try { EditMcpBridge.CloseAllPrefabEditSessions(save: false); } catch { }
            try { EditorGuiNativeBridge.RestoreAnimPreviewPose(); } catch { }
            StageNavigationManager.instance.autoSave = m_PreviousAutoSave;
            Undo.ClearAll();
            for (int i = m_Made.Count - 1; i >= 0; i--)
                if (m_Made[i] != null && !m_Made[i].m_Destroyed) Object.DestroyImmediate(m_Made[i], true);
            foreach (var s in SceneRegistry.Loaded.ToArray())
            {
                if (s != null && (ReferenceEquals(s, m_MainScene) || s.Name == "PerfSafetyScene"))
                {
                    foreach (var root in s.Roots.ToArray())
                        if (root != null && !root.m_Destroyed) Object.DestroyImmediate(root);
                    SceneRegistry.Loaded.Remove(s);
                }
            }
            SceneRegistry.Active = m_PreviousActiveScene;
            foreach (var f in m_Files)
                AssetDatabaseRuntime.Invalidate(f.Guid);
            ProjectInfo.ProjectPath = m_PreviousProject;
            AssetDatabase.Invalidate();
            Unbound.Editor.EditorSession.IsPlaying = m_PreviousPlaying;
            Unbound.Editor.EditorSession.InteractiveEditMode = m_PreviousInteractive;
            Unbound.Editor.EditorSession.StartedInEditMode = m_PreviousStartedInEdit;
            try { if (Directory.Exists(m_Project)) Directory.Delete(m_Project, true); } catch { }
            m_Release.Dispose();
        }

        static JsonDocument ExecMcp(string tool, object arguments = null)
        {
            var payload = JsonSerializer.Serialize(new { tool, arguments = arguments ?? new { } });
            var raw = EditMcpBridge.Execute(Encoding.UTF8.GetBytes(payload));
            return JsonDocument.Parse(raw);
        }

        LoadedFile CreatePrefabAsset(string relPath, string rootName, Action<GameObject> configure = null)
        {
            string guid = Guid.NewGuid().ToString("N");
            var file = new LoadedFile { Path = relPath, Guid = guid };
            using (ObjectRegistry.AsAssets())
            {
                var root = new GameObject(rootName, bare: true) { m_IsPrefabAsset = true, IsPersistentAsset = true };
                var tr = (Transform)ComponentFactory.Create(typeof(Transform), root, deserializing: true);
                tr.IsPersistentAsset = true;
                root.m_Transform = tr;
                root.m_Components.Add(tr);
                file.Objects[100] = root;
                file.Objects[101] = tr;
                configure?.Invoke(root);
                long nextId = 200;
                foreach (var c in root.m_Components)
                {
                    if (c == tr) continue;
                    c.IsPersistentAsset = true;
                    file.Objects[nextId++] = c;
                }
                file.MainObject = root;
                file.Roots.Add(root);
                m_Made.Add(root);
            }
            AssetDatabaseRuntime.AddLoaded(file);
            m_Files.Add(file);
            Assert.True(PrefabAssets.Save(file));
            AssetDatabase.WriteAllTextAtomic(Path.Combine(m_Project, relPath + ".meta"), $"fileFormatVersion: 2\nguid: {guid}\n");
            AssetDatabase.Refresh();
            return file;
        }

        [Fact]
        public void WriteAllTextAtomic_ReplacesAtomicallyWithoutTempFilesOrBom()
        {
            string target = Path.Combine(m_Project, "ProjectSettings", "AtomicTest.asset");
            AssetDatabase.WriteAllTextAtomic(target, "first-version\n");
            Assert.Equal("first-version\n", File.ReadAllText(target));

            AssetDatabase.WriteAllTextAtomic(target, "second-version\n");
            byte[] bytes = File.ReadAllBytes(target);
            Assert.False(bytes.Length >= 3 && bytes[0] == 0xEF && bytes[1] == 0xBB && bytes[2] == 0xBF,
                "Atomic write must emit UTF-8 without BOM");
            Assert.Equal("second-version\n", Encoding.UTF8.GetString(bytes));

            var leftovers = Directory.GetFiles(Path.Combine(m_Project, "ProjectSettings"), "*.tmp");
            Assert.Empty(leftovers);
        }

        [Fact]
        public void ImportOffline_MetaWriteFailure_LogsErrorInsteadOfSwallowing()
        {
            string assetFull = Path.Combine(m_Project, "Assets", "BlockedMeta.txt");
            File.WriteAllText(assetFull, "hello");
            // Create a directory at the .meta path so writing the .meta file fails with IOException/UnauthorizedAccessException.
            Directory.CreateDirectory(assetFull + ".meta");

            var errors = new List<string>();
            Application.LogCallback handler = (cond, stack, type) =>
            {
                if (type == LogType.Error) errors.Add(cond);
            };
            Application.logMessageReceived += handler;
            try
            {
                AssetDatabase.ImportAsset("Assets/BlockedMeta.txt");
            }
            finally
            {
                Application.logMessageReceived -= handler;
                try { Directory.Delete(assetFull + ".meta", true); } catch { }
            }

            Assert.Contains(errors, e => e.Contains("failed to write meta file", StringComparison.OrdinalIgnoreCase));
        }

        [Fact]
        public void AnimationPreviewPose_RestoredBeforeMcpSceneSaveAndHotReloadHook()
        {
            var go = new GameObject("AnimHero");
            m_Made.Add(go);
            go.transform.localPosition = new Vector3(1f, 2f, 3f);
            go.transform.localScale = new Vector3(1f, 1f, 1f);

            // Simulate active Animation window pose preview mutating the Transform.
            EditorGuiNativeBridge.CaptureAnimPreviewPoseForTests(go);
            go.transform.localPosition = new Vector3(99f, 88f, 77f);
            go.transform.localScale = new Vector3(5f, 5f, 5f);
            Assert.True(EditorGuiNativeBridge.HasActiveAnimPreviewForTests);

            // 1. Saving via MCP must restore rest pose BEFORE serializing .unity YAML.
            using var saveDoc = ExecMcp("scene_save", new { scene = "PerfSafetyScene", path = "Assets/PerfSafetyScene.unity" });
            Assert.True(saveDoc.RootElement.GetProperty("ok").GetBoolean(), saveDoc.RootElement.ToString());
            Assert.False(EditorGuiNativeBridge.HasActiveAnimPreviewForTests);
            Assert.Equal(new Vector3(1f, 2f, 3f), go.transform.localPosition);
            Assert.Equal(new Vector3(1f, 1f, 1f), go.transform.localScale);

            string savedYaml = File.ReadAllText(Path.Combine(m_Project, "Assets", "PerfSafetyScene.unity"));
            Assert.Contains("m_LocalPosition: {x: 1, y: 2, z: 3}", savedYaml);
            Assert.Contains("m_LocalScale: {x: 1, y: 1, z: 1}", savedYaml);
            Assert.DoesNotContain("m_LocalPosition: {x: 99, y: 88, z: 77}", savedYaml);
            Assert.DoesNotContain("m_LocalScale: {x: 5, y: 5, z: 5}", savedYaml);

            // 2. Shared pre-reload / pre-transition hook (used by HotReload and PlayEnter) restores pose too.
            EditorGuiNativeBridge.CaptureAnimPreviewPoseForTests(go);
            go.transform.localPosition = new Vector3(-42f, 0f, 0f);
            Assert.True(EditorGuiNativeBridge.HasActiveAnimPreviewForTests);
            Unbound.Editor.EditorPreviewHooks.NotifyBeforeSceneSerializeOrTransition();
            Assert.False(EditorGuiNativeBridge.HasActiveAnimPreviewForTests);
            Assert.Equal(new Vector3(1f, 2f, 3f), go.transform.localPosition);
        }

        [Fact]
        public void EditorPreviewHooks_EditorSessionCaptureOpenScenesSnapshot_RestoresPoseBeforeSerializing()
        {
            var go = new GameObject("SnapshotPreviewHero");
            m_Made.Add(go);
            go.transform.localPosition = new Vector3(3f, 4f, 5f);
            EditorSceneManager.MarkSceneDirty(new Scene(m_MainScene.Handle));

            // 1. Registered custom preview hook must fire BEFORE CaptureOpenScenesSnapshot serializes scene YAML.
            go.transform.localPosition = new Vector3(111f, 222f, 333f);
            int hookCalls = 0;
            Action restoreHook = () =>
            {
                hookCalls++;
                go.transform.localPosition = new Vector3(3f, 4f, 5f);
            };
            Unbound.Editor.EditorPreviewHooks.BeforeSceneSerializeOrTransition += restoreHook;
            Unbound.Editor.EditorSession.EditSceneSnapshotSet snapshot = null;
            try
            {
                snapshot = Unbound.Editor.EditorSession.CaptureOpenScenesSnapshot("PreviewHookUnitTest");
            }
            finally
            {
                Unbound.Editor.EditorPreviewHooks.BeforeSceneSerializeOrTransition -= restoreHook;
            }

            try
            {
                Assert.Equal(1, hookCalls);
                Assert.Equal(new Vector3(3f, 4f, 5f), go.transform.localPosition);
                var entry = Assert.Single(snapshot.Entries, e => e.Name == "PerfSafetyScene" && e.IsActive);
                Assert.NotNull(entry.SnapshotFile);
                string yaml = File.ReadAllText(entry.SnapshotFile);
                Assert.Contains("m_LocalPosition: {x: 3, y: 4, z: 5}", yaml);
                Assert.DoesNotContain("m_LocalPosition: {x: 111, y: 222, z: 333}", yaml);
            }
            finally
            {
                if (snapshot?.Directory != null && Directory.Exists(snapshot.Directory))
                    Directory.Delete(snapshot.Directory, recursive: true);
            }

            // 2. Active Animation window preview pose is also restored before Play-mode snapshot serialization.
            EditorGuiNativeBridge.CaptureAnimPreviewPoseForTests(go);
            go.transform.localPosition = new Vector3(444f, 555f, 777f);
            Assert.True(EditorGuiNativeBridge.HasActiveAnimPreviewForTests);
            var animSnapshot = Unbound.Editor.EditorSession.CaptureOpenScenesSnapshot("AnimPreviewHookUnitTest");
            try
            {
                Assert.False(EditorGuiNativeBridge.HasActiveAnimPreviewForTests);
                Assert.Equal(new Vector3(3f, 4f, 5f), go.transform.localPosition);
                var entry = Assert.Single(animSnapshot.Entries, e => e.Name == "PerfSafetyScene" && e.IsActive);
                Assert.NotNull(entry.SnapshotFile);
                string yaml = File.ReadAllText(entry.SnapshotFile);
                Assert.Contains("m_LocalPosition: {x: 3, y: 4, z: 5}", yaml);
                Assert.DoesNotContain("m_LocalPosition: {x: 444, y: 555, z: 777}", yaml);
            }
            finally
            {
                if (animSnapshot?.Directory != null && Directory.Exists(animSnapshot.Directory))
                    Directory.Delete(animSnapshot.Directory, recursive: true);
            }
        }

        [Fact]
        public void PrefabStage_AutoSaveOnDomainReload_SavesWhenEnabledAndRespectsDisabledControl()
        {
            const string prefabPath = "Assets/AutoSaveHero.prefab";
            CreatePrefabAsset(prefabPath, "AutoSaveHero");

            // Case 1: autoSave = true -> dirty PrefabStage edits survive domain reload.
            StageNavigationManager.instance.autoSave = true;
            var stage = PrefabStageUtility.OpenPrefab(prefabPath);
            Assert.NotNull(stage);
            stage.prefabContentsRoot.transform.localPosition = new Vector3(12f, 34f, 56f);
            EditorSceneManager.MarkSceneDirty(stage.scene);
            Assert.True(stage.hasUnsavedChanges);

            var dummyAlc = new AssemblyLoadContext("dummy-reload-test", isCollectible: true);
            try
            {
                StageNavigationManager.ClearDomainState(dummyAlc);
            }
            finally
            {
                dummyAlc.Unload();
            }

            Assert.Null(PrefabStageUtility.GetCurrentPrefabStage());
            string savedText = File.ReadAllText(Path.Combine(m_Project, prefabPath));
            Assert.Contains("m_LocalPosition: {x: 12, y: 34, z: 56}", savedText);

            // Case 2 (control): autoSave = false -> dirty edits are NOT auto-saved on domain reload.
            StageNavigationManager.instance.autoSave = false;
            var stage2 = PrefabStageUtility.OpenPrefab(prefabPath);
            Assert.NotNull(stage2);
            stage2.prefabContentsRoot.transform.localPosition = new Vector3(777f, 888f, 999f);
            EditorSceneManager.MarkSceneDirty(stage2.scene);
            Assert.True(stage2.hasUnsavedChanges);

            var dummyAlc2 = new AssemblyLoadContext("dummy-reload-test-2", isCollectible: true);
            try
            {
                StageNavigationManager.ClearDomainState(dummyAlc2);
            }
            finally
            {
                dummyAlc2.Unload();
            }

            string afterDisabledReload = File.ReadAllText(Path.Combine(m_Project, prefabPath));
            Assert.Contains("m_LocalPosition: {x: 12, y: 34, z: 56}", afterDisabledReload);
            Assert.DoesNotContain("m_LocalPosition: {x: 777, y: 888, z: 999}", afterDisabledReload);
        }

        [Fact]
        public void UnifiedPrefabStage_McpOpenVisibleToGuiAndCloseReturnsToMainStage()
        {
            const string prefabPath = "Assets/UnifiedHero.prefab";
            CreatePrefabAsset(prefabPath, "UnifiedHero");

            using var openDoc = ExecMcp("prefab_edit_open", new { assetPath = prefabPath });
            Assert.True(openDoc.RootElement.GetProperty("ok").GetBoolean(), openDoc.RootElement.ToString());
            string sessionId = openDoc.RootElement.GetProperty("result").GetProperty("sessionId").GetString();

            var guiStage = PrefabStageUtility.GetCurrentPrefabStage();
            Assert.NotNull(guiStage);
            Assert.Equal(prefabPath, guiStage.assetPath);
            Assert.True(guiStage.isValid);

            // Edit inside the shared stage root and save via MCP.
            guiStage.prefabContentsRoot.transform.localPosition = new Vector3(4f, 5f, 6f);
            EditorSceneManager.MarkSceneDirty(guiStage.scene);

            using var saveDoc = ExecMcp("prefab_edit_save", new { sessionId });
            Assert.True(saveDoc.RootElement.GetProperty("ok").GetBoolean(), saveDoc.RootElement.ToString());
            Assert.False(guiStage.hasUnsavedChanges);

            using var closeDoc = ExecMcp("prefab_edit_close", new { sessionId, save = false });
            Assert.True(closeDoc.RootElement.GetProperty("ok").GetBoolean(), closeDoc.RootElement.ToString());
            Assert.Null(PrefabStageUtility.GetCurrentPrefabStage());
            Assert.IsType<MainStage>(StageNavigationManager.instance.currentStage);
        }

        [Fact]
        public void PrefabUtility_ApplyStructuralOverrides_UndoAndRedoWithoutErrors()
        {
            const string prefabPath = "Assets/StructHero.prefab";
            var file = CreatePrefabAsset(prefabPath, "StructHero", root =>
            {
                root.AddComponent<BoxCollider>();
            });
            var prefabAsset = (GameObject)file.MainObject;

            var inst = (GameObject)PrefabUtility.InstantiatePrefab(prefabAsset, new Scene(m_MainScene.Handle));
            m_Made.Add(inst);

            // 1. Apply AddedComponent + AddedGameObject + RemovedComponent overrides with UserAction.
            var addedSphere = inst.AddComponent<SphereCollider>();
            addedSphere.radius = 3.5f;
            var addedChild = new GameObject("ExtraWeapon");
            addedChild.transform.SetParent(inst.transform, false);
            var existingBox = inst.GetComponent<BoxCollider>();
            Assert.NotNull(existingBox);
            Object.DestroyImmediate(existingBox);

            Assert.Single(PrefabUtility.GetAddedComponents(inst));
            Assert.Single(PrefabUtility.GetAddedGameObjects(inst));
            Assert.Single(PrefabUtility.GetRemovedComponents(inst));

            var errors = new List<string>();
            Application.LogCallback handler = (cond, stack, type) =>
            {
                if (type == LogType.Error) errors.Add(cond);
            };
            Application.logMessageReceived += handler;
            try
            {
                PrefabUtility.ApplyPrefabInstance(inst, InteractionMode.UserAction);
                Assert.Empty(PrefabUtility.GetAddedComponents(inst));
                Assert.Empty(PrefabUtility.GetAddedGameObjects(inst));
                Assert.Empty(PrefabUtility.GetRemovedComponents(inst));
                Assert.NotNull(prefabAsset.GetComponent<SphereCollider>());
                Assert.Null(prefabAsset.GetComponent<BoxCollider>());
                Assert.Equal(1, prefabAsset.transform.childCount);

                // Undo must NOT log an error and must restore structural overrides cleanly.
                Undo.PerformUndo();
                Assert.Empty(errors);
                Assert.Null(prefabAsset.GetComponent<SphereCollider>());
                Assert.NotNull(prefabAsset.GetComponent<BoxCollider>());
                Assert.Equal(0, prefabAsset.transform.childCount);
                Assert.Single(PrefabUtility.GetAddedComponents(inst));
                Assert.Single(PrefabUtility.GetAddedGameObjects(inst));
                Assert.Single(PrefabUtility.GetRemovedComponents(inst));

                // Redo must cleanly re-apply the structural overrides to the prefab asset.
                Undo.PerformRedo();
                Assert.Empty(errors);
                Assert.NotNull(prefabAsset.GetComponent<SphereCollider>());
                Assert.Null(prefabAsset.GetComponent<BoxCollider>());
                Assert.Equal(1, prefabAsset.transform.childCount);
                Assert.Empty(PrefabUtility.GetAddedComponents(inst));
                Assert.Empty(PrefabUtility.GetAddedGameObjects(inst));
                Assert.Empty(PrefabUtility.GetRemovedComponents(inst));
            }
            finally
            {
                Application.logMessageReceived -= handler;
            }
        }

        [Fact]
        public unsafe void ReadRuntimeStats_CachesHierarchyAndTracksLiveCamerasAndAudio()
        {
            var camGo = new GameObject("StatsCam");
            m_Made.Add(camGo);
            var cam = camGo.AddComponent<Camera>();
            var rbGo = new GameObject("StatsRb");
            m_Made.Add(rbGo);
            rbGo.AddComponent<Rigidbody>();
            var rb2dGo = new GameObject("StatsRb2D");
            m_Made.Add(rb2dGo);
            rb2dGo.AddComponent<Rigidbody2D>();
            var audGo = new GameObject("StatsAudio");
            m_Made.Add(audGo);
            var aud = audGo.AddComponent<AudioSource>();

            EditorGuiNativeBridge.NativeRuntimeStats s1;
            Assert.Equal(0, EditorGuiNativeBridge.ReadRuntimeStatsCore(&s1));
            Assert.True(s1.GameObjectCount >= 4u);
            Assert.True(s1.ActiveCameraCount >= 1u);
            Assert.True(s1.ActiveAudioSourceCount >= 1u);
            Assert.True(s1.RigidbodyCount >= 1u);
            Assert.True(s1.Rigidbody2DCount >= 1u);

            // Disabling camera & audio without adding/removing GameObjects updates live counts on cached path.
            cam.enabled = false;
            aud.enabled = false;
            EditorGuiNativeBridge.NativeRuntimeStats s2;
            Assert.Equal(0, EditorGuiNativeBridge.ReadRuntimeStatsCore(&s2));
            Assert.Equal(s1.ActiveCameraCount - 1u, s2.ActiveCameraCount);
            Assert.Equal(s1.ActiveAudioSourceCount - 1u, s2.ActiveAudioSourceCount);
            Assert.Equal(s1.GameObjectCount, s2.GameObjectCount);

            // Adding a GameObject bumps HierarchyRevision and refreshes cached structural counts.
            var extraGo = new GameObject("StatsExtra");
            m_Made.Add(extraGo);
            EditorGuiNativeBridge.NativeRuntimeStats s3;
            Assert.Equal(0, EditorGuiNativeBridge.ReadRuntimeStatsCore(&s3));
            Assert.Equal(s1.GameObjectCount + 1u, s3.GameObjectCount);

            // Component-level add/remove on an existing GameObject also refreshes cached structural counts.
            var addedRb = extraGo.AddComponent<Rigidbody>();
            EditorGuiNativeBridge.NativeRuntimeStats s4;
            Assert.Equal(0, EditorGuiNativeBridge.ReadRuntimeStatsCore(&s4));
            Assert.Equal(s3.RigidbodyCount + 1u, s4.RigidbodyCount);

            Object.DestroyImmediate(addedRb);
            EditorGuiNativeBridge.NativeRuntimeStats s5;
            Assert.Equal(0, EditorGuiNativeBridge.ReadRuntimeStatsCore(&s5));
            Assert.Equal(s3.RigidbodyCount, s5.RigidbodyCount);
        }

        [Fact]
        public void EditorSessionClearDomainCaches_InvokesLiveEditorGuiNativeBridgeCacheClear()
        {
            var go = new GameObject("CacheTarget");
            m_Made.Add(go);
            var box = go.AddComponent<BoxCollider>();
            // Populate EditorGuiNativeBridge's custom editor cache indirectly, or verify delegate registration.
            var deleg = Unbound.Editor.EditorSession.OnClearCustomEditorCache;
            Assert.NotNull(deleg);
            var targets = deleg.GetInvocationList();
            Assert.Contains(targets, d => d.Method.DeclaringType == typeof(EditorGuiNativeBridge)
                && d.Method.Name == nameof(EditorGuiNativeBridge.ClearCustomEditorCache));
            Assert.Contains(targets, d => d.Method.DeclaringType == typeof(EditMcpBridge)
                && d.Method.Name == nameof(EditMcpBridge.ClearCustomEditorCache));

            Unbound.Editor.EditorSession.ClearDomainCaches();
            Assert.Equal(0, EditorGuiNativeBridge.CachedCustomEditorCountForTests);
        }

        [Fact]
        public void ReadAssetList_UnlimitedDoesNotClipAt5000AndFastNoLoadDoesNotLoadUnloadedAssets()
        {
            string bulkDir = Path.Combine(m_Project, "Assets", "Bulk");
            Directory.CreateDirectory(bulkDir);
            File.WriteAllText(bulkDir + ".meta", $"fileFormatVersion: 2\nguid: {Guid.NewGuid():N}\nfolderAsset: yes\n");
            // Create 5,050 lightweight text files + .meta files to verify the 5,000 cap is gone.
            for (int i = 0; i < 5050; i++)
            {
                string p = Path.Combine(bulkDir, $"a{i:D4}.txt");
                File.WriteAllText(p, "x");
                File.WriteAllText(p + ".meta", $"fileFormatVersion: 2\nguid: {Guid.NewGuid():N}\n");
            }
            // Create a custom-extension file that has no built-in importer.
            string customPath = Path.Combine(m_Project, "Assets", "Bulk", "sample.customext");
            string customGuidExpected = Guid.NewGuid().ToString("N");
            File.WriteAllText(customPath, "custom-payload");
            File.WriteAllText(customPath + ".meta", $"fileFormatVersion: 2\nguid: {customGuidExpected}\n");
            AssetDatabase.Invalidate();

            string customGuid = AssetDatabase.AssetPathToGUID("Assets/Bulk/sample.customext");
            Assert.False(string.IsNullOrEmpty(customGuid));
            Assert.False(AssetDatabaseRuntime.IsMainLoaded(customGuid));

            byte[] blob = EditorGuiNativeBridge.ReadAssetListBytesForTests(limit: 0);
            Assert.True(blob.Length > 8);
            // Decode UBA2 header: magic (4), string count (4) + strings, then entry count (4).
            using var ms = new MemoryStream(blob);
            using var br = new BinaryReader(ms, Encoding.UTF8);
            uint magic = br.ReadUInt32();
            Assert.Equal(0x32414255u, magic);
            uint strCount = br.ReadUInt32();
            for (uint i = 0; i < strCount; i++)
            {
                int len = br.ReadInt32();
                br.ReadBytes(len);
            }
            uint assetCount = br.ReadUInt32();
            Assert.True(assetCount > 5050u, $"Expected >5050 assets without 5,000 clip, got {assetCount}");
            Assert.False(AssetDatabaseRuntime.IsMainLoaded(customGuid),
                "ReadAssetList must not synchronously load custom-extension assets on the main thread");
        }

        [Fact]
        public void PrefabUtility_ApplyMultipleRemovedComponents_UndoPreservesOrderAndObjectReferences()
        {
            const string prefabPath = "Assets/MultiRemoveHero.prefab";
            var file = CreatePrefabAsset(prefabPath, "MultiRemoveHero", root =>
            {
                var holder = root.AddComponent<PrefabTestHolder>();
                holder.link = root.transform;
                holder.count = 42;
                root.AddComponent<SphereCollider>();
            });
            var prefabAsset = (GameObject)file.MainObject;
            Assert.Equal(3, prefabAsset.m_Components.Count);
            var origHolder = Assert.IsType<PrefabTestHolder>(prefabAsset.m_Components[1]);
            Assert.IsType<SphereCollider>(prefabAsset.m_Components[2]);
            Assert.Same(prefabAsset.transform, origHolder.link);

            var inst = (GameObject)PrefabUtility.InstantiatePrefab(prefabAsset, new Scene(m_MainScene.Handle));
            m_Made.Add(inst);

            Object.DestroyImmediate(inst.GetComponent<PrefabTestHolder>());
            Object.DestroyImmediate(inst.GetComponent<SphereCollider>());
            Assert.Equal(2, PrefabUtility.GetRemovedComponents(inst).Count);

            PrefabUtility.ApplyPrefabInstance(inst, InteractionMode.UserAction);
            Assert.Single(prefabAsset.m_Components);

            // Undo must restore BOTH removed components in their exact original order [Transform, PrefabTestHolder, SphereCollider]
            // AND preserve the Object reference (PrefabTestHolder.link -> prefabAsset.transform)!
            Undo.PerformUndo();
            Assert.Equal(3, prefabAsset.m_Components.Count);
            var restoredHolder = Assert.IsType<PrefabTestHolder>(prefabAsset.m_Components[1]);
            Assert.IsType<SphereCollider>(prefabAsset.m_Components[2]);
            Assert.Same(prefabAsset.transform, restoredHolder.link);
            Assert.Equal(42, restoredHolder.count);
            Assert.Equal(2, PrefabUtility.GetRemovedComponents(inst).Count);

            Undo.PerformRedo();
            Assert.Single(prefabAsset.m_Components);
            Assert.Empty(PrefabUtility.GetRemovedComponents(inst));
        }

        [Fact]
        public void AnimationPreviewPose_RestoredBeforePrefabStageSave()
        {
            const string prefabPath = "Assets/AnimPreviewPrefab.prefab";
            CreatePrefabAsset(prefabPath, "AnimPreviewPrefab");

            var stage = PrefabStageUtility.OpenPrefab(prefabPath);
            Assert.NotNull(stage);
            var root = stage.prefabContentsRoot;
            root.transform.localPosition = new Vector3(2f, 3f, 4f);

            EditorGuiNativeBridge.CaptureAnimPreviewPoseForTests(root);
            root.transform.localPosition = new Vector3(555f, 666f, 777f);
            EditorSceneManager.MarkSceneDirty(stage.scene);

            Assert.True(stage.Save());
            Assert.False(EditorGuiNativeBridge.HasActiveAnimPreviewForTests);
            Assert.Equal(new Vector3(2f, 3f, 4f), root.transform.localPosition);
            string savedText = File.ReadAllText(Path.Combine(m_Project, prefabPath));
            Assert.Contains("m_LocalPosition: {x: 2, y: 3, z: 4}", savedText);
            Assert.DoesNotContain("m_LocalPosition: {x: 555, y: 666, z: 777}", savedText);
        }

        [Fact]
        public void PlayEntry_WithDisableDomainReload_ClosesOpenPrefabStageAndRespectsAutoSave()
        {
            const string prefabPath = "Assets/PlayClosePrefab.prefab";
            CreatePrefabAsset(prefabPath, "PlayClosePrefab");

            // Case 1: autoSave = true -> entering play mode with disableDomainReload saves & closes stage.
            StageNavigationManager.instance.autoSave = true;
            using var open1 = ExecMcp("prefab_edit_open", new { assetPath = prefabPath });
            Assert.True(open1.RootElement.GetProperty("ok").GetBoolean(), open1.RootElement.ToString());
            var stage1 = PrefabStageUtility.GetCurrentPrefabStage();
            Assert.NotNull(stage1);
            stage1.prefabContentsRoot.transform.localPosition = new Vector3(111f, 222f, 333f);
            EditorSceneManager.MarkSceneDirty(stage1.scene);

            using var play1 = ExecMcp("play_enter", new { disableDomainReload = true });
            Assert.True(play1.RootElement.GetProperty("ok").GetBoolean(), play1.RootElement.ToString());
            Assert.Null(PrefabStageUtility.GetCurrentPrefabStage());
            Assert.Contains("m_LocalPosition: {x: 111, y: 222, z: 333}", File.ReadAllText(Path.Combine(m_Project, prefabPath)));
            using var stop1 = ExecMcp("play_stop", new { });
            Assert.True(stop1.RootElement.GetProperty("ok").GetBoolean(), stop1.RootElement.ToString());

            // Case 2 (control): autoSave = false -> entering play mode closes stage WITHOUT baking edits.
            StageNavigationManager.instance.autoSave = false;
            using var open2 = ExecMcp("prefab_edit_open", new { assetPath = prefabPath });
            Assert.True(open2.RootElement.GetProperty("ok").GetBoolean(), open2.RootElement.ToString());
            var stage2 = PrefabStageUtility.GetCurrentPrefabStage();
            Assert.NotNull(stage2);
            stage2.prefabContentsRoot.transform.localPosition = new Vector3(888f, 999f, 444f);
            EditorSceneManager.MarkSceneDirty(stage2.scene);

            using var play2 = ExecMcp("play_enter", new { disableDomainReload = true });
            Assert.True(play2.RootElement.GetProperty("ok").GetBoolean(), play2.RootElement.ToString());
            Assert.Null(PrefabStageUtility.GetCurrentPrefabStage());
            string afterPlay2 = File.ReadAllText(Path.Combine(m_Project, prefabPath));
            Assert.Contains("m_LocalPosition: {x: 111, y: 222, z: 333}", afterPlay2);
            Assert.DoesNotContain("m_LocalPosition: {x: 888, y: 999, z: 444}", afterPlay2);
            using var stop2 = ExecMcp("play_stop", new { });
            Assert.True(stop2.RootElement.GetProperty("ok").GetBoolean(), stop2.RootElement.ToString());
        }

        [Fact]
        public void PrefabEditSaveWithoutSessionId_TargetsActiveNestedGuiStage()
        {
            const string pathA = "Assets/StageA.prefab";
            const string pathB = "Assets/StageB.prefab";
            CreatePrefabAsset(pathA, "StageA");
            CreatePrefabAsset(pathB, "StageB");

            // MCP opens StageA, then GUI opens nested StageB on top.
            using var openA = ExecMcp("prefab_edit_open", new { assetPath = pathA });
            Assert.True(openA.RootElement.GetProperty("ok").GetBoolean());

            var stageB = PrefabStageUtility.OpenPrefab(pathB);
            Assert.NotNull(stageB);
            stageB.prefabContentsRoot.transform.localPosition = new Vector3(42f, 43f, 44f);
            EditorSceneManager.MarkSceneDirty(stageB.scene);

            // Calling prefab_edit_save with no sessionId must target active StageB, not background StageA.
            using var saveDoc = ExecMcp("prefab_edit_save", new { });
            Assert.True(saveDoc.RootElement.GetProperty("ok").GetBoolean(), saveDoc.RootElement.ToString());
            Assert.Equal(pathB, saveDoc.RootElement.GetProperty("result").GetProperty("assetPath").GetString());
            Assert.Contains("m_LocalPosition: {x: 42, y: 43, z: 44}", File.ReadAllText(Path.Combine(m_Project, pathB)));
            Assert.DoesNotContain("m_LocalPosition: {x: 42, y: 43, z: 44}", File.ReadAllText(Path.Combine(m_Project, pathA)));
        }
    }
}
