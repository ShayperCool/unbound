using System;
using System.Collections.Generic;
using UnityEngine;
using Object = UnityEngine.Object;

namespace Unbound.Runtime
{
    /// <summary>Scenes: builds the scene's objects into the scene and wakes them.</summary>
    internal static class SceneLoader
    {
        internal static Func<string, List<YDocument>> DocumentReader = Native.LoadDocuments;

        internal static bool TryReadDocuments(string path, out List<YDocument> documents, out string error)
        {
            try
            {
                documents = DocumentReader(path);
                error = null;
                return documents != null;
            }
            catch (Exception e)
            {
                documents = null;
                error = e.Message;
                return false;
            }
        }

        internal static List<YDocument> ReadDocuments(SceneData scene)
        {
            try { return DocumentReader(scene.LoadKey ?? scene.Path); }
            catch (Exception e)
            {
                Debug.LogError($"Unbound: could not load scene {scene.Path}: {e.Message}" + ClassCoverage.DoctorHint);
                return null;
            }
        }

        internal static Func<SceneData, List<YDocument>> ReloadDocuments =
            scene => Native.IsReady ? ReadDocuments(scene) : null;

        internal static List<YDocument> ReadDocumentsForReload(SceneData scene) => ReloadDocuments(scene);

        internal static LoadedFile BuildPrepared(
            SceneData scene,
            List<YDocument> documents,
            bool? firstOverride = null,
            bool capturePrefabBaselines = true)
        {
            var file = ObjectGraphBuilder.Build(documents, scene.Path, null, ObjectGraphBuilder.Kind.Scene, scene);
            scene.File = file;
            foreach (var doc in documents)
                if (!doc.Stripped) SceneSettings.Apply(doc, file, scene, firstOverride);
            foreach (var root in file.SceneRoots ?? file.Roots) scene.Roots.Add(root);
            SceneRegistry.BumpHierarchyRevision();
            foreach (var pair in file.Objects) scene.FileIds[pair.Value] = pair.Key;
            scene.MissingPrefabErrors = MissingPrefabErrors(documents, file);
            if (!Application.IsPlayingRuntime
                && capturePrefabBaselines
                && (scene.LoadKey == null || string.Equals(scene.LoadKey, scene.Path, StringComparison.Ordinal)))
            {
                EditorHooks.Current.CaptureScenePrefabBaselines(scene);
            }
            return file;
        }

        internal static void LoadInto(SceneData scene, Action beforeAwake = null)
        {
            ulong prefetchGen = 0;
            string key = scene.LoadKey ?? scene.Path;
            if (Native.IsReady
                && DocumentReader == Native.LoadDocuments
                && !string.IsNullOrEmpty(key)
                && !key.StartsWith("bundle:", StringComparison.Ordinal)
                && !key.StartsWith("meta:", StringComparison.Ordinal)
                && !key.StartsWith("raw:", StringComparison.Ordinal))
            {
                prefetchGen = Native.PrefetchSceneAssets(key, packAtlases: Application.isPlaying).Generation;
            }
            AssetDatabaseRuntime.EnterPrefetchScope();
            bool inScope = true;
            LoadedFile file;
            try
            {
                // Keep the parsed YDocument tree scoped strictly to ReadAndBuildInto so it is
                // dead on the stack and eligible for GC before ActivateRoots (Awake/OnEnable)
                // allocates game runtime state.
                file = ReadAndBuildInto(scene, key);
                if (file == null) return;
                AssetDatabaseRuntime.ExitPrefetchScope(prefetchGen);
                prefetchGen = 0;
                inScope = false;
            }
            finally
            {
                if (inScope) AssetDatabaseRuntime.ExitPrefetchScope(prefetchGen);
            }
            FinishLoadPrepared(scene, file, beforeAwake);
        }

        [System.Runtime.CompilerServices.MethodImpl(System.Runtime.CompilerServices.MethodImplOptions.NoInlining)]
        static LoadedFile ReadAndBuildInto(SceneData scene, string key)
        {
            var documents = ReadDocuments(scene);
            if (documents == null) return null;
            if (EditorSession.InteractiveEditMode
                && EditorSession.PlayModeRamCacheEnabled
                && !string.IsNullOrEmpty(key)
                && !key.StartsWith("bundle:", StringComparison.Ordinal)
                && !key.StartsWith("meta:", StringComparison.Ordinal)
                && !key.StartsWith("raw:", StringComparison.Ordinal))
            {
                EditorSession.SeedPlayModeRamCache(key, documents);
            }
            return BuildPrepared(scene, documents);
        }

        internal static void LoadPrepared(SceneData scene, List<YDocument> documents, Action beforeAwake = null, Action onBuilt = null)
        {
            if (documents == null) return;
            LoadedFile file;
            AssetDatabaseRuntime.EnterPrefetchScope();
            try
            {
                file = BuildPrepared(scene, documents);
            }
            finally
            {
                AssetDatabaseRuntime.ExitPrefetchScope(0);
            }
            // Drop reference to the transient YAML document tree before onBuilt/Awake/OnEnable
            // allocate runtime objects, lowering peak managed heap during scene boot.
            documents = null;
            onBuilt?.Invoke();
            FinishLoadPrepared(scene, file, beforeAwake);
        }

        static void FinishLoadPrepared(SceneData scene, LoadedFile file, Action beforeAwake)
        {
            // 6000.0 RuntimeInitializeOnLoadMethod: the initial scene is loaded before
            // BeforeSceneLoad, but its scripts have not awakened. Runtime-created objects
            // now belong to that scene rather than an outgoing bootstrap scene.
            ActivateRoots(file.Roots, beforeAwake);
            // Capture the post-activation Edit-mode state so [ExecuteAlways]/[ExecuteInEditMode]
            // scripts that initialize fields in Awake/OnEnable on open do not look like user edits.
            // Interactive Edit sessions track dirty state via Undo/Scene.IsDirty and snapshot via
            // EditorSession.CaptureOpenScenesSnapshot instead of CanReloadFromFile, so skip the
            // full-scene reflection/SHA-256 hash there.
            if (!Application.IsPlayingRuntime && !EditorSession.InteractiveEditMode && Compat.SceneFileInstanceIdsMeasured)
            {
                RenderSettings.RefreshBaseline(scene);
                scene.EditModeSnapshot = EditorSession.CaptureEditModeSnapshot(scene);
            }
            else
            {
                scene.EditModeSnapshot = null;
            }
            // The Editor reports the scene's missing prefabs once its objects have awoken.
            LogMissingPrefabs(scene);
        }

        /// <summary>The Editor's errors for a scene's instances of missing prefabs: one per missing
        /// prefab, in GUID order, naming its first instance in hierarchy order (Unity 6000.0.71f1,
        /// tests/projects/missingprefab).</summary>
        static List<string> MissingPrefabErrors(List<YDocument> documents, LoadedFile file)
        {
            List<(string Guid, string Name, Object Root)> instances = null;
            foreach (var doc in documents)
            {
                if (doc.Stripped || doc.ClassId != EngineTypes.PrefabInstanceId || !doc.Body.TryGet(PrefabLinks.MissingPrefabName, out var name)) continue;
                file.Objects.TryGetValue(doc.Body.Ref(PrefabLinks.MissingPrefabRoot).FileId, out var root);
                (instances ??= new List<(string, string, Object)>()).Add((doc.Body.Ref("m_SourcePrefab").Guid ?? "", name.Scalar, root));
            }
            if (instances == null) return null;
            var order = new Dictionary<Object, int>(ReferenceEqualityComparer.Instance);
            void Walk(Transform t)
            {
                order[t.m_GameObject] = order.Count;
                foreach (var child in t.m_Children) Walk(child);
            }
            foreach (var root in file.SceneRoots ?? file.Roots) Walk(root.m_Transform);
            var missing = new SortedDictionary<string, (string Name, int Count, int Order)>(StringComparer.Ordinal);
            foreach (var (guid, name, root) in instances)
            {
                int at = root is not null && order.TryGetValue(root, out var o) ? o : int.MaxValue;
                missing[guid] = missing.TryGetValue(guid, out var seen)
                    ? (at < seen.Order ? name : seen.Name, seen.Count + 1, Math.Min(at, seen.Order))
                    : (name, 1, at);
            }
            var errors = new List<string>(missing.Count);
            foreach (var pair in missing)
                errors.Add(pair.Value.Count == 1
                    ? $"Prefab instance problem. Missing Prefab Asset: '{pair.Value.Name}'"
                    : $"Prefab instance problem: '{pair.Value.Name}'. {pair.Value.Count} instances are missing the same Prefab Asset with guid {pair.Key}.");
            return errors;
        }

        /// <summary>Logs a scene's missing-prefab errors, as the Editor does each time it loads it.</summary>
        internal static void LogMissingPrefabs(SceneData scene)
        {
            if (scene.MissingPrefabErrors == null) return;
            foreach (var error in scene.MissingPrefabErrors) Debug.LogError(error);
        }

        /// <summary>A loaded scene wakes in execution order, then by ascending instance id: its prefab
        /// instances' copies (runtime ids) last made first, then its own objects in the order they
        /// were read (fileID order in the files Unity writes) (matches the Unity 6000.0.71f1 Editor,
        /// tests/projects/activationcontrols scene.load and initial.load,
        /// tests/projects/editorcallbacks).</summary>
        internal static void ActivateRoots(IReadOnlyList<GameObject> roots, Action beforeAwake = null)
        {
            if (beforeAwake != null)
            {
                foreach (var root in roots) root.m_AwaitingSceneAwake = true;
                try { beforeAwake(); }
                finally { foreach (var root in roots) root.m_AwaitingSceneAwake = false; }
            }
            var active = new List<Component>(roots.Count * 2);
            for (int i = 0; i < roots.Count; i++) CollectActive(roots[i].m_Transform, active);
            // Measured for Play-mode loads, whose prefab instances are copies (CreationOrder); an
            // Edit-mode open keeps its instances linked, with ids after the file's own, and keeps
            // the hierarchy order (unmeasured).
            Lifecycle.Activate(active, Application.IsPlayingRuntime ? Lifecycle.ScriptOrder.InstanceIdAscending : Lifecycle.ScriptOrder.Listed);
        }

        static void CollectActive(Transform t, List<Component> into)
        {
            var go = t.m_GameObject;
            if (!go.m_IsActive) return;
            foreach (var c in go.m_Components)
                if (!c.m_Destroyed) into.Add(c);
            foreach (var child in t.m_Children) CollectActive(child, into);
        }
    }

    /// <summary>Scene-level settings documents (RenderSettings, LightmapSettings, ...).</summary>
    internal static class SceneSettings
    {
        internal static event Action<YDocument> Loaded;

        /// <summary>OcclusionCullingSettings, RenderSettings, LightmapSettings, NavMeshSettings.</summary>
        internal static bool IsSettingsClass(int classId) => classId == 29 || classId == 104 || classId == 157 || classId == 196;

        internal static (ObjectRef Data, ObjectRef Settings) LightingReferences(YNode body) =>
            (body.Ref("m_LightingDataAsset"), body.Ref("m_LightingSettings"));

        /// <summary>Whether a scene asks the Editor to bake it when it opens
        /// (Lightmapping.bakeOnSceneLoad IfMissingLightingData) and has no lighting data: the
        /// Editor then bakes it (tests/projects/realtimegi, the bake cases; a scene loaded at
        /// runtime is not baked).</summary>
        internal static bool AsksForBake(YNode lightmapSettings, ObjectRef data) =>
            data.IsNull && lightmapSettings.Int("m_BakeOnSceneLoad") != 0;

        /// <summary>Whether a scene without a LightingDataAsset asks for automatic environment
        /// baking (matches Unity 6000.0.71f1, tests/projects/autodefaultreflection):
        /// <c>serializedVersion &gt;= 13</c> reads <c>m_BakeOnSceneLoad != 0</c>;
        /// <c>serializedVersion == 12</c> migrates from <see cref="LightingSettings.LegacyAutoGenerate"/>;
        /// <c>serializedVersion &lt;= 11</c> migrates directly from <c>m_GIWorkflowMode == 0</c>.</summary>
        internal static bool AsksAutoEnvironment(YNode lightmapSettings, ObjectRef data, LightingSettings lightingSettings)
        {
            if (!data.IsNull) return false;
            if (lightmapSettings.Int("m_BakeOnSceneLoad") != 0) return true;
            int version = lightmapSettings.Int("serializedVersion", 13);
            if (version <= 11)
                return lightmapSettings.Get("m_GIWorkflowMode") != null
                    && lightmapSettings.Int("m_GIWorkflowMode", 1) == 0;
            if (version == 12)
                return lightingSettings != null && lightingSettings.LegacyAutoGenerate;
            return false;
        }

        internal static void Apply(YDocument doc, IReferenceResolver resolver, SceneData scene = null, bool? firstOverride = null)
        {
            if (!IsSettingsClass(doc.ClassId)) return;
            if (doc.ClassId == 104) RenderSettings.SceneLoaded(scene, doc.Body, resolver);
            if (doc.ClassId == 196) SceneNavMesh.SceneLoaded(scene, doc.Body, resolver);
            if (doc.ClassId == 157)
            {
                // The first scene loaded (the others unloaded) replaces the baked lighting; an
                // additive one adds to it. A full Edit-to-Play open-scene reload batch passes
                // firstOverride = (index == 0) because every scene's SceneData stays in
                // SceneRegistry.Loaded across the reload.
                bool first = firstOverride ?? (scene == null || SceneRegistry.Loaded.TrueForAll(s => s == scene || SceneRegistry.IsDontDestroyOnLoad(s) || !s.IsLoaded));
                var references = LightingReferences(doc.Body);
                // The Editor bakes a scene it opens; its bake then stays the scene's for the
                // session, also when the scene is loaded again at runtime. So does a script's
                // bake in Edit mode (Lightmapping.Bake), whose lighting data the scene then names
                // in place of what its file names.
                bool scriptBaked = scene != null && RealtimeGI.ScriptBakedThisSession(scene.Path);
                ObjectRef? writtenBake = scriptBaked ? RealtimeGI.WrittenLightingData(scene.Path) : null;
                if (writtenBake is ObjectRef written) references.Data = written;
                else if (scriptBaked) references.Data = default;
                var resolvedData = RenderSettings.ReadLightingData(references.Data, resolver as LoadedFile, first, scene?.Handle.Value ?? 0);
                // Unresolved m_LightingDataAsset references (missing GUID or stale sub-asset fileID)
                // behave as null lighting data in Unity 6000.0.71f1.
                if (!scriptBaked || writtenBake.HasValue) references.Data = resolvedData;
                if (references.Data.IsNull)
                    BakedLighting.ReadBuiltScene(doc.Body, resolver as LoadedFile, scene?.Handle.Value ?? 0, setMode: first);
                var settingsRef = references.Settings;
                var lightingSettings = settingsRef.IsNull || resolver == null
                    ? null
                    : resolver.Resolve(settingsRef, typeof(LightingSettings)) as LightingSettings;
                bool loadedWritten = writtenBake.HasValue && !references.Data.IsNull;
                bool bake = scene != null && ((scriptBaked && !loadedWritten) || (AsksForBake(doc.Body, references.Data)
                    && (scene.OpenedInEditor || RealtimeGI.BakedThisSession(scene.Path))));
                // Scenes with auto-bake requested (m_BakeOnSceneLoad != 0) or legacy pre-Unity 6
                // auto-generate settings (v11 m_GIWorkflowMode == 0, or v12 with a LightingSettings
                // asset whose m_GIWorkflowMode == 0) auto-bake their skybox ambient probe and
                // default reflection on Editor scene open and in standalone players (matches Unity
                // 6000.0.71f1, tests/projects/autodefaultreflection).
                bool asksAutoEnvironment = AsksAutoEnvironment(doc.Body, references.Data, lightingSettings);
                if (asksAutoEnvironment && (!Application.isEditor || (scene != null && (scene.OpenedInEditor || RealtimeGI.BakedThisSession(scene.Path)))))
                    RenderSettings.ScheduleAutoSkyboxProbe(resolver as LoadedFile);
                // With the environment lighting that bake made of it (when not loaded from the written asset).
                if (scriptBaked && !loadedWritten) RealtimeGI.ReapplyEnvironment(scene.Path, resolver);
                if (scene != null)
                {
                    scene.LightingDataRef = references.Data;
                    if (loadedWritten) scene.LightingDataWritten = true;
                    scene.BakedOnOpen = bake;
                    scene.LightingSettings = lightingSettings;
                    var lmEditor = doc.Body.Get("m_LightmapEditorSettings");
                    scene.ReflectionCubemapCompression = lmEditor != null
                        ? (UnityEngine.Rendering.ReflectionCubemapCompression)lmEditor.Int("m_ReflectionCompression", (int)UnityEngine.Rendering.ReflectionCubemapCompression.Auto)
                        : UnityEngine.Rendering.ReflectionCubemapCompression.Auto;
                    if (first) DynamicGI.SceneLoaded(scene.LightingSettings);
                }
                RealtimeGI.SceneLoaded(scene?.Handle.Value ?? 0, references.Data, resolver as LoadedFile, scene?.LightingSettings, first, bake);
            }
            Loaded?.Invoke(doc);
        }
    }
}
