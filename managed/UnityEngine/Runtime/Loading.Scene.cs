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
            long tRead = StageProfile.BeginTimestamp();
            long tTel = SceneLoadTelemetry.BeginTimestamp();
            string key = scene.LoadKey ?? scene.Path;
            var reader = DocumentReader;
            var loaderOverride = Native.DocumentLoaderOverride;
            bool fromBootPrefetch = false;
            if (BundleSceneDocumentCache.TryGet(key, reader, out var cached)
                || BuildSceneDocumentCache.TryGet(key, reader, loaderOverride, out cached)
                || (fromBootPrefetch = TryTakeBootPrefetchedDocuments(key, reader, out cached)))
            {
                if (fromBootPrefetch && BuildSceneDocumentCache.IsEligibleKey(key))
                    BuildSceneDocumentCache.Store(key, reader, loaderOverride, cached);
                long now = (tRead != 0L || tTel != 0L) ? System.Diagnostics.Stopwatch.GetTimestamp() : 0L;
                if (tRead != 0L) StageProfile.AddSceneReadDocsTicks(now - tRead);
                if (tTel != 0L) SceneLoadTelemetry.AddDocsTicks(now - tTel);
                return cached;
            }
            try
            {
                var docs = reader(key);
                if (docs != null)
                {
                    if (BundleSceneDocumentCache.TryGetLoadedBundle(key, out _, out var owner))
                        BundleSceneDocumentCache.Store(key, owner, reader, docs);
                    else if (BuildSceneDocumentCache.IsEligibleKey(key))
                        BuildSceneDocumentCache.Store(key, reader, loaderOverride, docs);
                }
                return docs;
            }
            catch (Exception e)
            {
                Debug.LogError($"Unbound: could not load scene {scene.Path}: {e.Message}" + ClassCoverage.DoctorHint);
                return null;
            }
            finally
            {
                long now = (tRead != 0L || tTel != 0L) ? System.Diagnostics.Stopwatch.GetTimestamp() : 0L;
                if (tRead != 0L) StageProfile.AddSceneReadDocsTicks(now - tRead);
                if (tTel != 0L) SceneLoadTelemetry.AddDocsTicks(now - tTel);
            }
        }

        internal static Func<SceneData, List<YDocument>> ReloadDocuments =
            scene => Native.IsReady ? ReadDocuments(scene) : null;

        internal static List<YDocument> ReadDocumentsForReload(SceneData scene) => ReloadDocuments(scene);

        internal static LoadedFile BuildPrepared(
            SceneData scene,
            List<YDocument> documents,
            bool? firstOverride = null,
            bool capturePrefabBaselines = true,
            bool deferSettings = false)
        {
            long tBuild = StageProfile.BeginTimestamp();
            long tTel = SceneLoadTelemetry.BeginTimestamp();
            var file = ObjectGraphBuilder.Build(documents, scene.Path, null, ObjectGraphBuilder.Kind.Scene, scene);
            scene.File = file;
            if (!deferSettings) ApplySettings(scene, documents, firstOverride);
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
            if (tBuild != 0L || tTel != 0L)
            {
                long now = System.Diagnostics.Stopwatch.GetTimestamp();
                if (tBuild != 0L) StageProfile.AddSceneGraphBuildTicks(now - tBuild);
                if (tTel != 0L) SceneLoadTelemetry.AddGraphTicks(now - tTel);
            }
            return file;
        }

        // Batch restore defers global lighting and navigation until every graph has built.
        internal static void ApplySettings(SceneData scene, List<YDocument> documents, bool? firstOverride)
        {
            foreach (var doc in documents)
                if (!doc.Stripped) SceneSettings.Apply(doc, scene.File, scene, firstOverride);
        }

        static string s_BootPrefetchKey;
        static ulong s_BootPrefetchGen;
        static System.Threading.Tasks.Task<List<YDocument>> s_BootPrefetchDocsTask;
        internal static bool AllowOffMainBootDocsInTests;

        static bool CanNativePrefetchKey(string key) =>
            (Native.IsReady || Native.CallOverride != null)
            && DocumentReader == Native.LoadDocuments
            && !string.IsNullOrEmpty(key)
            && !key.StartsWith("bundle:", StringComparison.Ordinal)
            && !key.StartsWith("meta:", StringComparison.Ordinal)
            && !key.StartsWith("raw:", StringComparison.Ordinal);

        /// <summary>Starts native parallel prefetch for the boot startup scene early (before
        /// preloaded assets and <c>RuntimeInitializeOnLoadMethod</c> callbacks) so disk/APK I/O,
        /// scene document decoding, and texture/mesh decoding overlap with managed startup.</summary>
        internal static void BeginBootScenePrefetch(string key)
        {
            ClearBootScenePrefetch();
            if (!CanNativePrefetchKey(key)) return;
            var result = Native.PrefetchSceneAssets(key, packAtlases: true);
            ulong gen = result.Generation;
            if (gen != 0)
            {
                string norm = key.Replace('\\', '/');
                s_BootPrefetchKey = norm;
                s_BootPrefetchGen = gen;
                if (ProjectInfo.IsStandalonePlayer
                    && (result.WarmPrefabs == null || result.WarmPrefabs.Length == 0)
                    && ((Native.IsReady && Native.DocumentLoaderOverride == null) || AllowOffMainBootDocsInTests))
                {
                    string docKey = key;
                    s_BootPrefetchDocsTask = System.Threading.Tasks.Task.Run(() => Native.TryLoadDocumentsOffMain(docKey));
                }
            }
        }

        internal static bool TryTakeBootPrefetchedDocuments(
            string key,
            Func<string, List<YDocument>> reader,
            out List<YDocument> documents)
        {
            documents = null;
            var task = s_BootPrefetchDocsTask;
            if (task == null || reader != Native.LoadDocuments || string.IsNullOrEmpty(key))
                return false;
            string bootKey = s_BootPrefetchKey;
            if (string.IsNullOrEmpty(bootKey)
                || !string.Equals(bootKey, key.Replace('\\', '/'), StringComparison.OrdinalIgnoreCase))
                return false;
            s_BootPrefetchDocsTask = null;
            if (s_BootPrefetchGen == 0) s_BootPrefetchKey = null;
            try
            {
                if (!task.IsCompleted) task.Wait();
                if (task.Status == System.Threading.Tasks.TaskStatus.RanToCompletion && task.Result != null)
                {
                    documents = task.Result;
                    return true;
                }
            }
            catch (Exception)
            {
                // Fall back to synchronous ReadDocuments for standard error reporting.
            }
            return false;
        }

        internal static bool TryTakeBootScenePrefetch(string key, out ulong generation)
        {
            if (s_BootPrefetchGen != 0
                && !string.IsNullOrEmpty(s_BootPrefetchKey)
                && !string.IsNullOrEmpty(key)
                && string.Equals(s_BootPrefetchKey, key.Replace('\\', '/'), StringComparison.OrdinalIgnoreCase))
            {
                generation = s_BootPrefetchGen;
                if (s_BootPrefetchDocsTask == null) s_BootPrefetchKey = null;
                s_BootPrefetchGen = 0;
                return true;
            }
            generation = 0;
            return false;
        }

        internal static void ClearBootScenePrefetch()
        {
            ulong gen = s_BootPrefetchGen;
            var docsTask = s_BootPrefetchDocsTask;
            s_BootPrefetchKey = null;
            s_BootPrefetchGen = 0;
            s_BootPrefetchDocsTask = null;
            if (docsTask != null && docsTask.IsFaulted) _ = docsTask.Exception;
            if (gen != 0 && (Native.IsReady || Native.CallOverride != null))
                Native.ClearScenePrefetch(gen);
        }

        internal static void LoadInto(SceneData scene, Action beforeAwake = null)
        {
            bool ownsTelemetry = !SceneLoadTelemetry.IsActive;
            var telemetryScope = ownsTelemetry ? SceneLoadTelemetry.Enter() : default;
            try
            {
                ulong prefetchGen = 0;
                string key = scene.LoadKey ?? scene.Path;
                if (CanNativePrefetchKey(key))
                {
                    long tPrefetch = StageProfile.BeginTimestamp();
                    if (!TryTakeBootScenePrefetch(key, out prefetchGen))
                        prefetchGen = Native.PrefetchSceneAssets(key, packAtlases: Application.isPlaying).Generation;
                    if (tPrefetch != 0L) StageProfile.AddScenePrefetchTicks(System.Diagnostics.Stopwatch.GetTimestamp() - tPrefetch);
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
            finally
            {
                if (ownsTelemetry) SceneLoadTelemetry.Exit(scene.Name, isBoot: true, telemetryScope);
            }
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
            long tActivate = StageProfile.BeginTimestamp();
            long tTel = SceneLoadTelemetry.BeginTimestamp();
            try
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
            finally
            {
                if (tActivate != 0L || tTel != 0L)
                {
                    long now = System.Diagnostics.Stopwatch.GetTimestamp();
                    if (tActivate != 0L) StageProfile.AddSceneActivateTicks(now - tActivate);
                    if (tTel != 0L) SceneLoadTelemetry.AddActivateTicks(now - tTel);
                }
            }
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

    /// <summary>Strictly bounded LRU cache of immutable decoded <see cref="YDocument"/> lists for
    /// loaded streamed-scene <see cref="AssetBundle"/>s (<c>bundle:&lt;id&gt;/&lt;file&gt;</c>).
    /// Avoids repeating UnityFS decompression, SerializedFile parsing, UYB2 encoding, and managed
    /// decoding on repeated reloads of the same bundled scene while remaining lifecycle-safe:
    /// entries track the owning <see cref="AssetBundle"/> instance via <see cref="WeakReference{T}"/>,
    /// purge automatically once the bundle unloads, enforce strict entry and byte caps, and clear
    /// on <see cref="Application.lowMemory"/> or session reset.</summary>
    internal static class BundleSceneDocumentCache
    {
        internal const int MaxEntries = 2;
        internal const long MaxTotalBytes = 8L * 1024 * 1024;

        sealed class Entry
        {
            internal string Key;
            internal ulong BundleId;
            internal WeakReference<AssetBundle> OwnerBundle;
            internal Func<string, List<YDocument>> Reader;
            internal List<YDocument> Documents;
            internal long EstimatedBytes;
            internal long LastUsedStamp;
        }

        static readonly object s_Lock = new object();
        static readonly List<Entry> s_Entries = new List<Entry>(MaxEntries);
        static long s_TotalBytes;
        static long s_Clock;
        static long s_Hits;
        static long s_Misses;

        static BundleSceneDocumentCache()
        {
            Application.lowMemory += Clear;
        }

        internal static int Count { get { lock (s_Lock) return s_Entries.Count; } }
        internal static long TotalEstimatedBytes { get { lock (s_Lock) return s_TotalBytes; } }
        internal static long HitCount { get { lock (s_Lock) return s_Hits; } }
        internal static long MissCount { get { lock (s_Lock) return s_Misses; } }

        internal static void ResetStats()
        {
            lock (s_Lock)
            {
                s_Hits = 0;
                s_Misses = 0;
            }
        }

        internal static void Clear()
        {
            lock (s_Lock)
            {
                s_Entries.Clear();
                s_TotalBytes = 0;
            }
            BuildSceneDocumentCache.Clear();
        }

        /// <summary>Parses a full streamed-scene bundle key (<c>bundle:&lt;id&gt;/&lt;file&gt;</c>).
        /// Rejects sub-request prefixes (<c>bundle:header:</c>, <c>bundle:ids:</c>,
        /// <c>bundle:closure:</c>) and non-numeric synthetic keys.</summary>
        internal static bool TryParseBundleSceneKey(string key, out ulong bundleId, out string file)
        {
            bundleId = 0;
            file = null;
            if (string.IsNullOrEmpty(key) || !key.StartsWith("bundle:", StringComparison.Ordinal))
                return false;
            const int prefixLen = 7;
            int slash = key.IndexOf('/', prefixLen);
            if (slash <= prefixLen || slash + 1 >= key.Length)
                return false;
            ReadOnlySpan<char> idSpan = key.AsSpan(prefixLen, slash - prefixLen);
            for (int i = 0; i < idSpan.Length; i++)
            {
                char c = idSpan[i];
                if (c < '0' || c > '9') return false;
            }
            if (!ulong.TryParse(idSpan, System.Globalization.NumberStyles.None,
                    System.Globalization.CultureInfo.InvariantCulture, out bundleId) || bundleId == 0)
                return false;
            file = key.Substring(slash + 1);
            return true;
        }

        /// <summary>Finds the currently loaded <see cref="AssetBundle"/> matching a
        /// <c>bundle:&lt;id&gt;/&lt;file&gt;</c> scene key. Must be called on the main thread.</summary>
        internal static bool TryGetLoadedBundle(string key, out ulong bundleId, out AssetBundle bundle)
        {
            bundle = null;
            if (!TryParseBundleSceneKey(key, out bundleId, out _))
                return false;
            var loaded = AssetBundle.GetAllLoadedAssetBundles_Native();
            for (int i = 0; i < loaded.Length; i++)
            {
                var candidate = loaded[i];
                if (candidate is not null && !candidate.m_Destroyed && candidate.m_NativeId == bundleId)
                {
                    bundle = candidate;
                    return true;
                }
            }
            return false;
        }

        /// <summary>Verifies on the main thread that <paramref name="bundle"/> is still loaded and
        /// owns <paramref name="bundleId"/>.</summary>
        internal static bool IsBundleStillLoaded(AssetBundle bundle, ulong bundleId)
        {
            if (bundle is null || bundle.m_Destroyed || bundle.m_NativeId != bundleId || bundleId == 0)
                return false;
            var loaded = AssetBundle.GetAllLoadedAssetBundles_Native();
            for (int i = 0; i < loaded.Length; i++)
                if (ReferenceEquals(loaded[i], bundle))
                    return true;
            return false;
        }

        /// <summary>Evicts cached entries whose owning <see cref="AssetBundle"/> has been unloaded.
        /// Must be called on the main thread.</summary>
        internal static void PruneUnloaded()
        {
            lock (s_Lock)
            {
                if (s_Entries.Count == 0) return;
            }
            var loaded = AssetBundle.GetAllLoadedAssetBundles_Native();
            lock (s_Lock)
            {
                PruneUnloadedLocked(loaded);
            }
        }

        /// <summary>Main-thread lookup for a cached bundle scene document list.</summary>
        internal static bool TryGet(string key, Func<string, List<YDocument>> reader, out List<YDocument> documents)
        {
            documents = null;
            if (!TryParseBundleSceneKey(key, out ulong bundleId, out _))
                return false;
            lock (s_Lock)
            {
                if (s_Entries.Count == 0)
                {
                    s_Misses++;
                    return false;
                }
            }
            var loaded = AssetBundle.GetAllLoadedAssetBundles_Native();
            AssetBundle owner = null;
            for (int i = 0; i < loaded.Length; i++)
            {
                var candidate = loaded[i];
                if (candidate is not null && !candidate.m_Destroyed && candidate.m_NativeId == bundleId)
                {
                    owner = candidate;
                    break;
                }
            }
            lock (s_Lock)
            {
                PruneUnloadedLocked(loaded);
                if (owner is null)
                {
                    s_Misses++;
                    return false;
                }
                for (int i = 0; i < s_Entries.Count; i++)
                {
                    var entry = s_Entries[i];
                    if (entry.BundleId == bundleId
                        && string.Equals(entry.Key, key, StringComparison.Ordinal)
                        && Equals(entry.Reader, reader)
                        && entry.OwnerBundle.TryGetTarget(out var entryOwner)
                        && ReferenceEquals(entryOwner, owner))
                    {
                        entry.LastUsedStamp = ++s_Clock;
                        s_Hits++;
                        documents = entry.Documents;
                        return true;
                    }
                }
                s_Misses++;
                return false;
            }
        }

        /// <summary>Main-thread insertion into the bounded LRU cache. Rejects entries from unloaded
        /// bundles or entries whose estimated footprint exceeds <see cref="MaxTotalBytes"/>.</summary>
        internal static void Store(string key, AssetBundle owner, Func<string, List<YDocument>> reader, List<YDocument> documents)
        {
            if (documents == null || owner is null || owner.m_Destroyed
                || !TryParseBundleSceneKey(key, out ulong bundleId, out _)
                || owner.m_NativeId != bundleId)
                return;
            var loaded = AssetBundle.GetAllLoadedAssetBundles_Native();
            bool ownerLoaded = false;
            for (int i = 0; i < loaded.Length; i++)
            {
                if (ReferenceEquals(loaded[i], owner))
                {
                    ownerLoaded = true;
                    break;
                }
            }
            if (!ownerLoaded)
            {
                lock (s_Lock) PruneUnloadedLocked(loaded);
                return;
            }
            long estimatedBytes = EstimateDocumentsBytes(documents, MaxTotalBytes + 1);
            lock (s_Lock)
            {
                PruneUnloadedLocked(loaded);
                for (int i = s_Entries.Count - 1; i >= 0; i--)
                {
                    var existing = s_Entries[i];
                    if (existing.BundleId == bundleId && string.Equals(existing.Key, key, StringComparison.Ordinal))
                    {
                        s_TotalBytes -= existing.EstimatedBytes;
                        s_Entries.RemoveAt(i);
                    }
                }
                if (estimatedBytes > MaxTotalBytes)
                    return;
                while (s_Entries.Count >= MaxEntries || s_TotalBytes + estimatedBytes > MaxTotalBytes)
                {
                    if (s_Entries.Count == 0) break;
                    int oldest = 0;
                    for (int i = 1; i < s_Entries.Count; i++)
                        if (s_Entries[i].LastUsedStamp < s_Entries[oldest].LastUsedStamp)
                            oldest = i;
                    s_TotalBytes -= s_Entries[oldest].EstimatedBytes;
                    s_Entries.RemoveAt(oldest);
                }
                if (s_TotalBytes + estimatedBytes > MaxTotalBytes)
                    return;
                s_Entries.Add(new Entry
                {
                    Key = key,
                    BundleId = bundleId,
                    OwnerBundle = new WeakReference<AssetBundle>(owner),
                    Reader = reader,
                    Documents = documents,
                    EstimatedBytes = estimatedBytes,
                    LastUsedStamp = ++s_Clock,
                });
                s_TotalBytes += estimatedBytes;
            }
        }

        static void PruneUnloadedLocked(AssetBundle[] loaded)
        {
            for (int i = s_Entries.Count - 1; i >= 0; i--)
            {
                var entry = s_Entries[i];
                if (!IsEntryAlive(entry, loaded))
                {
                    s_TotalBytes -= entry.EstimatedBytes;
                    s_Entries.RemoveAt(i);
                }
            }
            if (s_TotalBytes < 0) s_TotalBytes = 0;
        }

        static bool IsEntryAlive(Entry entry, AssetBundle[] loaded)
        {
            if (!entry.OwnerBundle.TryGetTarget(out var owner)
                || owner is null
                || owner.m_Destroyed
                || owner.m_NativeId != entry.BundleId)
                return false;
            for (int i = 0; i < loaded.Length; i++)
                if (ReferenceEquals(loaded[i], owner))
                    return true;
            return false;
        }

        internal static long EstimateDocumentsBytes(List<YDocument> documents, long stopAt = long.MaxValue)
        {
            if (documents == null) return 0;
            long total = 64L + (long)documents.Capacity * 8L;
            for (int i = 0; i < documents.Count && total < stopAt; i++)
            {
                var doc = documents[i];
                if (doc == null) continue;
                total += 48L;
                EstimateNodeBytes(doc.Body, ref total, stopAt, 0);
            }
            return total;
        }

        static void EstimateNodeBytes(YNode node, ref long total, long stopAt, int depth)
        {
            if (node == null || total >= stopAt) return;
            if (depth > 64)
            {
                total += 64L;
                return;
            }
            switch (node.Kind)
            {
                case YKind.Null:
                    return;
                case YKind.Scalar:
                {
                    var raw = node.RawBytes;
                    if (raw != null)
                    {
                        total += 64L + raw.Length;
                        return;
                    }
                    // Inspect the raw string field without forcing UYB3 inline int32/float scalars
                    // to allocate strings just to estimate cache memory footprint.
                    var s = node.RawScalarString;
                    if (s == null)
                    {
                        if (node.HasInlineNumeric) total += 40L;
                        return;
                    }
                    if (s.Length == 0) return;
                    total += s.Length <= 8 ? 8L : 32L + (long)s.Length * 2L;
                    return;
                }
                case YKind.Seq:
                {
                    var items = node.Items;
                    total += 40L;
                    if (items != null && items.Length > 0)
                    {
                        total += 24L + (long)items.Length * 8L;
                        for (int i = 0; i < items.Length && total < stopAt; i++)
                            EstimateNodeBytes(items[i], ref total, stopAt, depth + 1);
                    }
                    return;
                }
                case YKind.Map:
                {
                    var values = node.Values;
                    total += 40L;
                    if (values != null && values.Length > 0)
                    {
                        total += 24L + (long)values.Length * 8L;
                        for (int i = 0; i < values.Length && total < stopAt; i++)
                            EstimateNodeBytes(values[i], ref total, stopAt, depth + 1);
                    }
                    return;
                }
            }
        }
    }

    /// <summary>Strictly bounded, thread-safe LRU cache of immutable decoded <see cref="YDocument"/>
    /// lists for packed standalone build scenes (<c>Assets/.../*.unity</c>). Avoids repeating
    /// <c>.udocpack</c> reads and <see cref="YBinary.DecodeDocuments"/> allocations when reloading
    /// recent build scenes in standalone/mobile players, while staying strictly bounded (4 scenes,
    /// 8 MiB max), disabled in Editor mode so disk edits are never shadowed, and cleared on
    /// <see cref="Application.lowMemory"/> or session reset.</summary>
    internal static class BuildSceneDocumentCache
    {
        internal const int MaxEntries = 4;
        internal const long MaxTotalBytes = 8L * 1024 * 1024;

        sealed class Entry
        {
            internal string Key;
            internal Func<string, List<YDocument>> Reader;
            internal Func<string, List<YDocument>> LoaderOverride;
            internal List<YDocument> Documents;
            internal long EstimatedBytes;
            internal long LastUsedStamp;
        }

        static readonly object s_Lock = new object();
        static readonly List<Entry> s_Entries = new List<Entry>(MaxEntries);
        static long s_TotalBytes;
        static long s_Clock;
        static long s_Hits;
        static long s_Misses;

        static BuildSceneDocumentCache()
        {
            Application.lowMemory += Clear;
        }

        internal static int Count { get { lock (s_Lock) return s_Entries.Count; } }
        internal static long TotalEstimatedBytes { get { lock (s_Lock) return s_TotalBytes; } }
        internal static long HitCount { get { lock (s_Lock) return s_Hits; } }
        internal static long MissCount { get { lock (s_Lock) return s_Misses; } }

        internal static void ResetStats()
        {
            lock (s_Lock)
            {
                s_Hits = 0;
                s_Misses = 0;
            }
        }

        internal static void Clear()
        {
            lock (s_Lock)
            {
                s_Entries.Clear();
                s_TotalBytes = 0;
            }
        }

        internal static bool IsEligibleKey(string key) =>
            ProjectInfo.IsStandalonePlayer
            && !string.IsNullOrEmpty(key)
            && !key.StartsWith("bundle:", StringComparison.Ordinal)
            && !key.StartsWith("meta:", StringComparison.Ordinal)
            && !key.StartsWith("raw:", StringComparison.Ordinal)
            && !key.StartsWith("subdoc:", StringComparison.Ordinal)
            && !key.StartsWith("offmain:", StringComparison.Ordinal)
            && key.EndsWith(".unity", StringComparison.OrdinalIgnoreCase);

        static string NormalizeKey(string key) =>
            key.IndexOf('\\') >= 0 ? key.Replace('\\', '/') : key;

        internal static bool TryGet(
            string key,
            Func<string, List<YDocument>> reader,
            Func<string, List<YDocument>> loaderOverride,
            out List<YDocument> documents)
        {
            documents = null;
            if (!IsEligibleKey(key))
                return false;
            string norm = NormalizeKey(key);
            lock (s_Lock)
            {
                for (int i = 0; i < s_Entries.Count; i++)
                {
                    var entry = s_Entries[i];
                    if (string.Equals(entry.Key, norm, StringComparison.Ordinal)
                        && Equals(entry.Reader, reader)
                        && Equals(entry.LoaderOverride, loaderOverride))
                    {
                        entry.LastUsedStamp = ++s_Clock;
                        s_Hits++;
                        documents = entry.Documents;
                        return true;
                    }
                }
                s_Misses++;
                return false;
            }
        }

        internal static void Store(
            string key,
            Func<string, List<YDocument>> reader,
            Func<string, List<YDocument>> loaderOverride,
            List<YDocument> documents)
        {
            if (documents == null || !IsEligibleKey(key))
                return;
            long estimatedBytes = BundleSceneDocumentCache.EstimateDocumentsBytes(documents, MaxTotalBytes + 1);
            if (estimatedBytes > MaxTotalBytes)
                return;
            string norm = NormalizeKey(key);
            lock (s_Lock)
            {
                for (int i = s_Entries.Count - 1; i >= 0; i--)
                {
                    var existing = s_Entries[i];
                    if (string.Equals(existing.Key, norm, StringComparison.Ordinal))
                    {
                        s_TotalBytes -= existing.EstimatedBytes;
                        s_Entries.RemoveAt(i);
                    }
                }
                while (s_Entries.Count >= MaxEntries || s_TotalBytes + estimatedBytes > MaxTotalBytes)
                {
                    if (s_Entries.Count == 0) break;
                    int oldest = 0;
                    for (int i = 1; i < s_Entries.Count; i++)
                        if (s_Entries[i].LastUsedStamp < s_Entries[oldest].LastUsedStamp)
                            oldest = i;
                    s_TotalBytes -= s_Entries[oldest].EstimatedBytes;
                    s_Entries.RemoveAt(oldest);
                }
                if (s_TotalBytes + estimatedBytes > MaxTotalBytes)
                    return;
                s_Entries.Add(new Entry
                {
                    Key = norm,
                    Reader = reader,
                    LoaderOverride = loaderOverride,
                    Documents = documents,
                    EstimatedBytes = estimatedBytes,
                    LastUsedStamp = ++s_Clock,
                });
                s_TotalBytes += estimatedBytes;
            }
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
        /// (Lightmapping.bakeOnSceneLoad IfMissingLightingData, or migrated legacy auto-generate)
        /// and has no lighting data: the Editor then bakes it (tests/projects/realtimegi, the bake
        /// cases; a scene loaded at runtime is not baked).</summary>
        internal static bool AsksForBake(YNode lightmapSettings, ObjectRef data, LightingSettings lightingSettings = null) =>
            AsksAutoEnvironment(lightmapSettings, data, lightingSettings);

        /// <summary>Whether a scene without a LightingDataAsset asks for automatic environment
        /// baking (matches Unity 6000.0.71f1, tests/projects/autodefaultreflection):
        /// <c>serializedVersion &lt;= 11</c> migrates directly from <c>m_GIWorkflowMode == 0</c>
        /// (ignoring <c>m_BakeOnSceneLoad</c>);
        /// <c>serializedVersion == 12</c> takes <see cref="LightingSettings.LegacyAutoGenerate"/>
        /// when <paramref name="lightingSettings"/> is present (overriding <c>m_BakeOnSceneLoad</c>),
        /// else falls back to <c>m_BakeOnSceneLoad != 0</c>;
        /// <c>serializedVersion &gt;= 13</c> reads <c>m_BakeOnSceneLoad != 0</c>.</summary>
        internal static bool AsksAutoEnvironment(YNode lightmapSettings, ObjectRef data, LightingSettings lightingSettings)
        {
            if (!data.IsNull) return false;
            int version = lightmapSettings.Int("serializedVersion", 13);
            if (version <= 11)
                return lightmapSettings.Get("m_GIWorkflowMode") != null
                    && lightmapSettings.Int("m_GIWorkflowMode", 1) == 0;
            if (version == 12)
                return lightingSettings != null
                    ? lightingSettings.LegacyAutoGenerate
                    : lightmapSettings.Int("m_BakeOnSceneLoad") != 0;
            return lightmapSettings.Int("m_BakeOnSceneLoad") != 0;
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
                // Scenes with auto-bake requested (m_BakeOnSceneLoad != 0) or legacy pre-Unity 6
                // auto-generate settings (v11 m_GIWorkflowMode == 0, or v12 with a LightingSettings
                // asset whose m_GIWorkflowMode == 0) auto-bake their skybox ambient probe and
                // default reflection on Editor scene open and in standalone players (matches Unity
                // 6000.0.71f1, tests/projects/autodefaultreflection).
                bool asksAutoEnvironment = AsksAutoEnvironment(doc.Body, references.Data, lightingSettings);
                bool bake = scene != null && ((scriptBaked && !loadedWritten) || (asksAutoEnvironment
                    && (scene.OpenedInEditor || RealtimeGI.BakedThisSession(scene.Path))));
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
