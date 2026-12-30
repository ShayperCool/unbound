using System;
using System.Collections.Generic;
using System.Text.Json;
using UnityEngine;
using Object = UnityEngine.Object;

namespace Unbound.Runtime
{
    /// <summary>Assets by GUID: YAML assets and prefabs are built from their documents, imported
    /// assets (textures, audio, models, text) through their importers. Each object is created once.</summary>
    internal static partial class AssetDatabaseRuntime
    {
        static readonly Dictionary<string, LoadedFile> s_Files = new Dictionary<string, LoadedFile>(StringComparer.OrdinalIgnoreCase);
        static readonly Dictionary<(string, long), Object> s_Objects = new Dictionary<(string, long), Object>();
        // O(1) reverse index of s_Objects keyed by Object.m_InstanceID (matching Object.CompareBaseObjects
        // semantics, including reload wrappers that share an instance ID). Rare multi-key aliases sharing an
        // instance ID (e.g. secondary fileID aliases) spill into s_LocationIdCollisions.
        static readonly Dictionary<int, (string Guid, long FileId)> s_LocationsById = new Dictionary<int, (string, long)>();
        static readonly Dictionary<int, List<(string Guid, long FileId)>> s_LocationIdCollisions = new Dictionary<int, List<(string, long)>>();

        static long s_PrefabAssetRevision = 1;

        /// <summary>Stable instance IDs remembered per persistent `(guid, fileId)` so an asset
        /// unloaded via `Resources.UnloadAsset` keeps its ID and can be reloaded by
        /// `Resources.InstanceIDToObject` / `EditorUtility.InstanceIDToObject` (measured in
        /// Unity 6000.0.71f1, tests/projects/assetloaded).</summary>
        static readonly Dictionary<(string, long), int> s_AssetIds = new Dictionary<(string, long), int>();
        static readonly Dictionary<int, (string Guid, long FileId)> s_IdLocations = new Dictionary<int, (string, long)>();
        static readonly Dictionary<int, List<(string Guid, long FileId)>> s_AssetIdAliases = new Dictionary<int, List<(string, long)>>();
        static readonly HashSet<int> s_MainAssetIds = new HashSet<int>();
        static readonly HashSet<int> s_NonSubAssetIds = new HashSet<int>();
        static readonly HashSet<string> s_Loading = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        /// <summary>Assets whose import is calling its postprocessors (<see cref="ImportCallbacks"/>).</summary>
        static readonly HashSet<string> s_InImportCallbacks = new HashSet<string>(StringComparer.OrdinalIgnoreCase);

        /// <summary>Models and prefabs whose documents are being read for their postprocessors.</summary>
        static readonly HashSet<string> s_ReadingForPostprocessors = new HashSet<string>(StringComparer.OrdinalIgnoreCase);

        /// <summary>Loaders of imported asset kinds (textures, audio, ...), by kind name.</summary>
        internal static readonly Dictionary<string, Func<AssetInfo, LoadedFile>> Importers = new Dictionary<string, Func<AssetInfo, LoadedFile>>();

        static readonly JsonSerializerOptions s_Json = new JsonSerializerOptions { PropertyNamingPolicy = JsonNamingPolicy.CamelCase };

        internal static Func<string, AssetInfo> InfoOverride;

        const int MaxNegativeInfoEntries = 65536;
        static readonly Dictionary<string, AssetInfo> s_InfoByGuid = new Dictionary<string, AssetInfo>(StringComparer.OrdinalIgnoreCase);
        static readonly Dictionary<string, AssetInfo> s_InfoByPath = new Dictionary<string, AssetInfo>(StringComparer.OrdinalIgnoreCase);
        static readonly Dictionary<string, string> s_MissingInfoByGuid = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
        static readonly Dictionary<string, string> s_MissingInfoByPath = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
        static readonly Dictionary<string, List<string>> s_AliasGuidsByCanonical = new Dictionary<string, List<string>>(StringComparer.OrdinalIgnoreCase);
        static readonly Dictionary<string, List<string>> s_AliasPathsByCanonical = new Dictionary<string, List<string>>(StringComparer.OrdinalIgnoreCase);
        static readonly HashSet<string> s_LazyListGuids = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        static bool s_HasCompleteGuidSet;
        static Func<string, string, string> s_InfoCacheOverride;
        static long s_InfoCacheGeneration = 1;

        /// <summary>Built-in resources by the references that named them (a saved file names them alike).</summary>
        static readonly System.Runtime.CompilerServices.ConditionalWeakTable<Object, Tuple<string, long>> s_Builtins =
            new System.Runtime.CompilerServices.ConditionalWeakTable<Object, Tuple<string, long>>();

        /// <summary>The assets imported (or imported again) since Unbound started: an import of
        /// one of them is Play mode's, its messages Play mode's too; any other asset the Editor
        /// imported before Play mode (see Log.EarlierImport).</summary>
        static readonly HashSet<string> s_ImportedInSession = new HashSet<string>(StringComparer.OrdinalIgnoreCase);

        static int s_PrefetchDepth;

        internal static bool s_AllowDeferredPrefabsForTests;

        /// <summary>Told of each file once it is read whole, its load's own work done
        /// (UnityEditor.EditorInitialization: the dirtiness a load gives its objects is not a change).</summary>
        internal static Action<LoadedFile> FileRead;

        /// <summary>Actions waiting for a file being loaded to be read whole, by its GUID.</summary>
        static readonly Dictionary<string, List<Action>> s_WhenLoaded = new Dictionary<string, List<Action>>();

        /// <summary>The documents of an asset file, read again (tests replace it).</summary>
        internal static Func<string, List<YDocument>> ReloadDocuments = guid => Native.LoadDocuments(guid);

        /// <summary>The renderer handle each asset read again in place makes its new 2D texture
        /// import under: its loaded texture's (<see cref="ReimportInPlace"/>).</summary>
        static readonly Dictionary<string, ulong> s_ReimportTextureHandles = new Dictionary<string, ulong>(StringComparer.OrdinalIgnoreCase);

        static Object s_UnloadingAsset;

        static readonly HashSet<string> s_ReadingAgainGuids = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        static readonly HashSet<string> s_SuppressLoadCallbackGuids = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        internal static Func<string, bool> AssetExistsOverride;

        static void LinkObjectLocationId(int id, (string Guid, long FileId) key)
        {
            if (!s_LocationsById.TryGetValue(id, out var existing))
            {
                s_LocationsById[id] = key;
                return;
            }
            if (existing.FileId == key.FileId && string.Equals(existing.Guid, key.Guid, StringComparison.Ordinal))
                return;
            if (!s_LocationIdCollisions.TryGetValue(id, out var list))
                s_LocationIdCollisions[id] = list = new List<(string, long)>(2);
            for (int i = 0; i < list.Count; i++)
                if (list[i].FileId == key.FileId && string.Equals(list[i].Guid, key.Guid, StringComparison.Ordinal))
                    return;
            list.Add(key);
        }

        static void UnlinkObjectLocationId(int id, (string Guid, long FileId) key)
        {
            if (s_LocationsById.TryGetValue(id, out var existing)
                && existing.FileId == key.FileId
                && string.Equals(existing.Guid, key.Guid, StringComparison.Ordinal))
            {
                if (s_LocationIdCollisions.TryGetValue(id, out var list) && list.Count > 0)
                {
                    s_LocationsById[id] = list[0];
                    list.RemoveAt(0);
                    if (list.Count == 0) s_LocationIdCollisions.Remove(id);
                }
                else
                {
                    s_LocationsById.Remove(id);
                }
                return;
            }
            if (s_LocationIdCollisions.TryGetValue(id, out var collisions))
            {
                for (int i = 0; i < collisions.Count; i++)
                {
                    if (collisions[i].FileId == key.FileId && string.Equals(collisions[i].Guid, key.Guid, StringComparison.Ordinal))
                    {
                        collisions.RemoveAt(i);
                        if (collisions.Count == 0) s_LocationIdCollisions.Remove(id);
                        return;
                    }
                }
            }
        }

        static void SetCachedObject((string Guid, long FileId) key, Object obj)
        {
            if (s_Objects.TryGetValue(key, out var prev) && (object)prev != null)
            {
                if ((object)obj != null && prev.m_InstanceID == obj.m_InstanceID)
                {
                    s_Objects[key] = obj;
                    return;
                }
                UnlinkObjectLocationId(prev.m_InstanceID, key);
            }
            if ((object)obj == null)
            {
                s_Objects.Remove(key);
                return;
            }
            s_Objects[key] = obj;
            LinkObjectLocationId(obj.m_InstanceID, key);
        }

        static void RemoveCachedObject((string Guid, long FileId) key)
        {
            if (s_Objects.Remove(key, out var prev) && (object)prev != null)
                UnlinkObjectLocationId(prev.m_InstanceID, key);
        }

        static void ClearCachedObjects()
        {
            s_Objects.Clear();
            s_LocationsById.Clear();
            s_LocationIdCollisions.Clear();
            s_PrefabAssetRevision++;
        }

        internal static long PrefabAssetRevision => s_PrefabAssetRevision;
        internal static void BumpPrefabAssetRevision() => s_PrefabAssetRevision++;

        internal static void OnObjectIdReassigned(Object obj, int oldId, int newId)
        {
            if ((object)obj == null || oldId == newId) return;
            if (!s_LocationsById.TryGetValue(oldId, out var primary)) return;
            List<(string Guid, long FileId)> toMove = null;
            if (s_Objects.TryGetValue(primary, out var pObj) && ReferenceEquals(pObj, obj))
                (toMove ??= new List<(string, long)>(1)).Add(primary);
            if (s_LocationIdCollisions.TryGetValue(oldId, out var collisions))
            {
                for (int i = 0; i < collisions.Count; i++)
                {
                    var k = collisions[i];
                    if (s_Objects.TryGetValue(k, out var cObj) && ReferenceEquals(cObj, obj))
                        (toMove ??= new List<(string, long)>(2)).Add(k);
                }
            }
            if (toMove == null) return;
            for (int i = 0; i < toMove.Count; i++)
            {
                var k = toMove[i];
                UnlinkObjectLocationId(oldId, k);
                LinkObjectLocationId(newId, k);
            }
        }

        internal static void SetCachedObjectForTests(string guid, long fileId, Object obj)
        {
            if (obj == null) RemoveCachedObject((guid, fileId));
            else SetCachedObject((guid, fileId), obj);
        }

        internal static void RegisterFileForTests(string guid, LoadedFile file)
        {
            if (string.IsNullOrEmpty(guid) || file == null) return;
            file.Guid = guid;
            s_Files[guid] = file;
            foreach (var pair in file.Objects) RegisterObject(guid, pair.Key, pair.Value);
        }

        /// <summary>While the returned scope lasts, the asset's import calls its postprocessors:
        /// loading the asset meanwhile gives what it has published, else nothing.</summary>
        internal static ImportCallbackScope ImportCallbacks(string guid) => new ImportCallbackScope(guid);

        /// <summary>Whether the asset is being imported (its file read, or its import's callbacks running).</summary>
        internal static bool Importing(string guid) =>
            !string.IsNullOrEmpty(guid) && (s_Loading.Contains(guid) || s_InImportCallbacks.Contains(guid));

        internal readonly struct ImportCallbackScope : IDisposable
        {
            readonly string m_Guid;
            readonly bool m_Added;

            internal ImportCallbackScope(string guid)
            {
                m_Guid = guid;
                m_Added = !string.IsNullOrEmpty(guid) && s_InImportCallbacks.Add(guid);
            }

            public void Dispose()
            {
                if (m_Added) s_InImportCallbacks.Remove(m_Guid);
            }
        }

        internal static Object Builtin(Object o, string guid, long fileId)
        {
            if (o is not null) s_Builtins.AddOrUpdate(o, Tuple.Create(guid.ToLowerInvariant(), fileId));
            return o;
        }

        internal static bool IsBuiltin(Object o) => o is not null && s_Builtins.TryGetValue(o, out _);

        /// <summary>Where each loaded asset object is, for writing many references at once (a
        /// save): backed directly by <c>s_LocationsById</c> so construction is O(1) and assets
        /// loaded mid-save are immediately visible, with per-GUID reference types cached.</summary>
        internal sealed class Locations
        {
            readonly Dictionary<string, int> m_Types = new Dictionary<string, int>(StringComparer.OrdinalIgnoreCase);

            internal Locations() { }

            /// <summary>The object's reference: its file id, GUID and reference type (0 a built-in
            /// resource, 2 a YAML native asset, 3 a prefab or imported asset).</summary>
            internal bool TryGet(Object o, out string guid, out long fileId, out int type)
            {
                if ((object)o == null)
                {
                    (guid, fileId, type) = (null, 0, 0);
                    return false;
                }
                if (s_Builtins.TryGetValue(o, out var builtin))
                {
                    (guid, fileId, type) = (builtin.Item1, builtin.Item2, 0);
                    return true;
                }
                bool found = false;
                (string Guid, long FileId) at = default;
                if (s_LocationsById.TryGetValue(o.m_InstanceID, out var primary)
                    && s_Objects.TryGetValue(primary, out var registered)
                    && ReferenceEquals(registered, o))
                {
                    at = primary;
                    found = true;
                }
                else if (s_LocationIdCollisions.TryGetValue(o.m_InstanceID, out var collisions))
                {
                    for (int i = 0; i < collisions.Count; i++)
                    {
                        var candidate = collisions[i];
                        if (s_Objects.TryGetValue(candidate, out var cObj) && ReferenceEquals(cObj, o))
                        {
                            at = candidate;
                            found = true;
                            break;
                        }
                    }
                }
                if (!found)
                {
                    (guid, fileId, type) = (null, 0, 0);
                    return false;
                }
                (guid, fileId) = at;
                if (!m_Types.TryGetValue(guid, out type))
                {
                    type = TryInfo(guid, out var info) ? (info?.Kind == "yaml" ? 2 : 3) : 2;
                    m_Types[guid] = type;
                }
                return true;
            }
        }

        /// <summary>Where a loaded asset object comes from.</summary>
        internal static bool TryGetLocation(Object obj, out string guid, out long fileId)
        {
            if ((object)obj == null)
            {
                guid = null;
                fileId = 0;
                return false;
            }
            if (s_Builtins.TryGetValue(obj, out var builtin))
            {
                (guid, fileId) = (builtin.Item1, builtin.Item2);
                return true;
            }
            if (s_LocationsById.TryGetValue(obj.m_InstanceID, out var loc))
            {
                (guid, fileId) = loc;
                return true;
            }
            guid = null;
            fileId = 0;
            return false;
        }

        /// <summary>Whether the asset's file was loaded (imported) already.</summary>
        internal static bool IsLoaded(string guid) => !string.IsNullOrEmpty(guid) && s_Files.ContainsKey(CanonicalizeGuid(guid));

        /// <summary>The GUID of a loaded file by its project path (null: none loaded there).</summary>
        internal static string LoadedGuidAt(string path)
        {
            foreach (var pair in s_Files)
                if (pair.Value != null && string.Equals(pair.Value.Path, path, StringComparison.Ordinal)) return pair.Key;
            return null;
        }

        internal static string PathOf(string guid) => !string.IsNullOrEmpty(guid) && s_Files.TryGetValue(CanonicalizeGuid(guid), out var f) && f != null ? f.Path : null;

        /// <summary>The cached main object of a loaded file, without clearing lazy unload state.</summary>
        internal static Object LoadedMainObject(string guid) =>
            !string.IsNullOrEmpty(guid) && s_Files.TryGetValue(CanonicalizeGuid(guid), out var f) && f != null && f.MainObject != null ? f.MainObject : null;

        /// <summary>Whether the asset's file has been read and its main object is still alive (not
        /// unloaded or destroyed).</summary>
        internal static bool IsMainLoaded(string guid) =>
            !string.IsNullOrEmpty(guid)
            && s_Files.TryGetValue(CanonicalizeGuid(guid), out var f)
            && f != null
            && f.MainObject != null
            && !(Compat.AssetDbHelpersMeasured && f.MainObject is TextAsset { Unloaded: true })
            && !(Compat.UnloadAssetKindsMeasured && f.MainObject.IsAssetUnloaded);

        internal static void ImportedInSession(string guid)
        {
            if (!string.IsNullOrEmpty(guid)) s_ImportedInSession.Add(guid);
        }

        static IDisposable ImportMessages(string guid) => Unbound.Runtime.Log.EarlierImport(!s_ImportedInSession.Contains(guid));

        /// <summary>The errors the import of the model <paramref name="guid"/> logs, between its
        /// preprocessors and its postprocessors: a file whose content does not read logs the
        /// Editor's error, naming the file under the directory the project is seen in, and imports
        /// as an empty root (matches the Unity 6000.0.71f1 Editor, tests/projects/brokenmodel).</summary>
        static void LogModelImportErrors(string guid)
        {
            var root = System.IO.Path.GetDirectoryName(Application.dataPath);
            using var answer = JsonDocument.Parse(Native.Call("model-messages",
                "{\"guid\":\"" + System.Text.Json.JsonEncodedText.Encode(guid ?? "") + "\",\"root\":\"" + System.Text.Json.JsonEncodedText.Encode(root ?? "") + "\"}"));
            // An importer's message: the engine's, not Debug.unityLogger's (the route componentlogs
            // measured for the engine's diagnostics; an import message's stack is not measured).
            foreach (var error in answer.RootElement.GetProperty("errors").EnumerateArray())
                Unbound.Runtime.Log.Engine(LogType.Error, error.GetString(), null);
        }

        /// <summary>The files loaded now.</summary>
        internal static List<LoadedFile> LoadedFiles() => new List<LoadedFile>(s_Files.Values);

        /// <summary>The loaded file of a GUID, without loading it (null: not loaded).</summary>
        internal static LoadedFile LoadedOrNull(string guid) => !string.IsNullOrEmpty(guid) && s_Files.TryGetValue(CanonicalizeGuid(guid), out var f) ? f : null;

        internal static bool IsFileLoaded(string guid) => !string.IsNullOrEmpty(guid) && s_Files.ContainsKey(CanonicalizeGuid(guid));

        internal static int PrefetchDepth => s_PrefetchDepth;

        internal static void EnterPrefetchScope() => s_PrefetchDepth++;

        internal static void ExitPrefetchScope(ulong generation)
        {
            if (s_PrefetchDepth > 0) s_PrefetchDepth--;
            if (generation != 0 && (Native.IsReady || Native.CallOverride != null))
            {
                Native.ClearScenePrefetch(generation);
            }
        }

        /// <summary>When the file of <paramref name="asset"/> is still being read (an asset that
        /// references, through other assets, back into the file being loaded), runs
        /// <paramref name="action"/> once it is read whole and answers true; false, running
        /// nothing, for an asset already read (or not from a file).</summary>
        internal static bool WhenLoaded(Object asset, Action action)
        {
            if (!TryGetLocation(asset, out var guid, out _) || !s_Loading.Contains(guid)) return false;
            if (!s_WhenLoaded.TryGetValue(guid, out var pending)) s_WhenLoaded[guid] = pending = new List<Action>();
            pending.Add(action);
            return true;
        }

        static void LinkAssetId((string Guid, long FileId) key, int id)
        {
            s_AssetIds[key] = id;
            if (s_IdLocations.TryGetValue(id, out var existing)
                && (existing.FileId != key.FileId || !string.Equals(existing.Guid, key.Guid, StringComparison.Ordinal)))
            {
                if (!s_AssetIdAliases.TryGetValue(id, out var aliases))
                    s_AssetIdAliases[id] = aliases = new List<(string, long)>(2);
                bool seen = false;
                for (int i = 0; i < aliases.Count; i++)
                {
                    if (aliases[i].FileId == existing.FileId && string.Equals(aliases[i].Guid, existing.Guid, StringComparison.Ordinal))
                    {
                        seen = true;
                        break;
                    }
                }
                if (!seen) aliases.Add(existing);
                for (int i = 0; i < aliases.Count; i++)
                {
                    if (aliases[i].FileId == key.FileId && string.Equals(aliases[i].Guid, key.Guid, StringComparison.Ordinal))
                    {
                        aliases.RemoveAt(i);
                        break;
                    }
                }
                if (aliases.Count == 0) s_AssetIdAliases.Remove(id);
            }
            s_IdLocations[id] = key;
        }

        static void UnlinkAssetIdKey((string Guid, long FileId) key, int id)
        {
            if (s_IdLocations.TryGetValue(id, out var existing)
                && existing.FileId == key.FileId
                && string.Equals(existing.Guid, key.Guid, StringComparison.Ordinal))
            {
                if (s_AssetIdAliases.TryGetValue(id, out var aliases) && aliases.Count > 0)
                {
                    s_IdLocations[id] = aliases[0];
                    aliases.RemoveAt(0);
                    if (aliases.Count == 0) s_AssetIdAliases.Remove(id);
                }
                else
                {
                    s_IdLocations.Remove(id);
                    s_MainAssetIds.Remove(id);
                    s_NonSubAssetIds.Remove(id);
                }
                return;
            }
            if (s_AssetIdAliases.TryGetValue(id, out var list))
            {
                for (int i = 0; i < list.Count; i++)
                {
                    if (list[i].FileId == key.FileId && string.Equals(list[i].Guid, key.Guid, StringComparison.Ordinal))
                    {
                        list.RemoveAt(i);
                        if (list.Count == 0) s_AssetIdAliases.Remove(id);
                        return;
                    }
                }
            }
        }

        static void RegisterObject(string guid, long fileId, Object obj)
        {
            var key = (guid, fileId);
            SetCachedObject(key, obj);
            if (IsReadingAgain(guid) || obj.m_InstanceID == 0) return;
            if (Compat.PersistentAssetInstanceIdsMeasured && s_AssetIds.TryGetValue(key, out int stableId))
            {
                if (obj.m_InstanceID != stableId)
                {
                    if (ObjectRegistry.FindById(stableId) == null)
                    {
                        ObjectRegistry.ReassignId(obj, stableId);
                        LinkAssetId(key, stableId);
                    }
                    else
                    {
                        UnlinkAssetIdKey(key, stableId);
                        LinkAssetId(key, obj.m_InstanceID);
                    }
                }
            }
            else
            {
                if (s_AssetIds.TryGetValue(key, out int previousId) && previousId != obj.m_InstanceID)
                    UnlinkAssetIdKey(key, previousId);
                LinkAssetId(key, obj.m_InstanceID);
            }
        }

        internal static void OnAssetDestroyed(Object obj)
        {
            if (obj is null || IsUnloading(obj)) return;
            int id = obj.m_InstanceID;
            s_MainAssetIds.Remove(id);
            s_NonSubAssetIds.Remove(id);
            if (s_IdLocations.Remove(id, out var loc))
            {
                if (s_AssetIds.TryGetValue(loc, out int mapped) && mapped == id)
                    s_AssetIds.Remove(loc);
            }
            // Clear any secondary fileId aliases pointing at the same instance ID (e.g. SpriteAtlas v2) in O(1).
            if (s_AssetIdAliases.Remove(id, out var aliases))
            {
                for (int i = 0; i < aliases.Count; i++)
                {
                    var alias = aliases[i];
                    if (s_AssetIds.TryGetValue(alias, out int mapped) && mapped == id)
                        s_AssetIds.Remove(alias);
                }
            }
        }

        static bool AssetExists(string guid, long fileId)
        {
            if (s_Files.TryGetValue(guid, out var file))
                return file != null
                    && ((file.Objects.TryGetValue(fileId, out var obj) && obj is not null && !obj.m_Destroyed)
                        || (file.UnloadedObjects != null && file.UnloadedObjects.ContainsKey(fileId))
                        || (file.DomainEvictedSubAssets != null && file.DomainEvictedSubAssets.Contains(fileId)));
            if (AssetExistsOverride != null) return AssetExistsOverride(guid);
            return Native.IsReady && EditorHooks.Current.AssetDatabaseLists(guid);
        }

        internal static bool TryGetPersistentLocation(int instanceId, out string guid, out long fileId)
        {
            if (Compat.PersistentAssetInstanceIdsMeasured
                && s_IdLocations.TryGetValue(instanceId, out var loc)
                && AssetExists(loc.Guid, loc.FileId))
            {
                guid = loc.Guid;
                fileId = loc.FileId;
                return true;
            }
            guid = null;
            fileId = 0;
            return false;
        }

        internal static bool HasPersistentId(int instanceId) =>
            TryGetPersistentLocation(instanceId, out _, out _);

        internal static bool IsKnownMainAssetId(int instanceId) => s_MainAssetIds.Contains(instanceId);

        internal static bool IsNonSubAssetId(int instanceId) => s_NonSubAssetIds.Contains(instanceId);

        internal static void RecordFileRoles(LoadedFile file)
        {
            if (file == null) return;
            foreach (var obj in file.Objects.Values)
            {
                if (obj == null || obj.m_InstanceID == 0) continue;
                if (ReferenceEquals(obj, file.MainObject))
                {
                    s_MainAssetIds.Add(obj.m_InstanceID);
                    s_NonSubAssetIds.Remove(obj.m_InstanceID);
                }
                else
                {
                    s_MainAssetIds.Remove(obj.m_InstanceID);
                    if (obj is Component || (obj is GameObject go && go.m_IsPrefabAsset) || (obj.hideFlags & HideFlags.HideInHierarchy) != 0)
                        s_NonSubAssetIds.Add(obj.m_InstanceID);
                    else
                        s_NonSubAssetIds.Remove(obj.m_InstanceID);
                }
            }
        }

        /// <summary>Returns the main asset's instance ID for <paramref name="guid"/>, reserving a
        /// stable asset ID without loading the file whenever the main object's fileID is known from
        /// metadata (matches Unity 6000.0.71f1, tests/projects/assetdbhelpers mainId.*).</summary>
        internal static int GetOrReserveMainInstanceId(string guid)
        {
            if (string.IsNullOrEmpty(guid)) return 0;
            guid = CanonicalizeGuid(guid);
            if (s_Files.TryGetValue(guid, out var loaded))
            {
                if (loaded?.MainObject != null && !loaded.MainObject.m_Destroyed)
                    return loaded.MainObject.GetInstanceID();
                if (loaded != null && loaded.MainFileId != 0
                    && s_AssetIds.TryGetValue((loaded.Guid ?? guid, loaded.MainFileId), out int unloadedMainId))
                    return unloadedMainId;
                return 0;
            }
            if (!TryInfo(guid, out var info) || info == null) return 0;
            if (!string.IsNullOrEmpty(info.Guid) && !string.Equals(guid, info.Guid, StringComparison.OrdinalIgnoreCase))
            {
                guid = info.Guid;
                if (s_Files.TryGetValue(guid, out loaded))
                {
                    if (loaded?.MainObject != null && !loaded.MainObject.m_Destroyed)
                        return loaded.MainObject.GetInstanceID();
                    if (loaded != null && loaded.MainFileId != 0
                        && s_AssetIds.TryGetValue((loaded.Guid ?? guid, loaded.MainFileId), out int unloadedMainId))
                        return unloadedMainId;
                    return 0;
                }
            }
            long mainFileId = UnloadedMainFileId(info);
            if (Compat.PersistentAssetInstanceIdsMeasured && mainFileId != 0)
            {
                var key = (guid, mainFileId);
                if (!s_AssetIds.TryGetValue(key, out int id))
                {
                    id = ObjectRegistry.ReserveAssetId();
                    LinkAssetId(key, id);
                }
                s_MainAssetIds.Add(id);
                s_NonSubAssetIds.Remove(id);
                return id;
            }
            if (Compat.PersistentAssetInstanceIdsMeasured)
                Stubs.Ignored($"UnityEditor.AssetDatabase.GetMainAssetInstanceID({info.Kind})", "loads the asset to discover its main fileID");
            return LoadMain(guid, null)?.GetInstanceID() ?? 0;
        }

        internal static long UnloadedMainFileId(AssetInfo info)
        {
            string kind = info.Kind;
            if (kind == "scripted" && !EditorHooks.Current.ImportsScriptedAsset(info.Importer, info.ImporterFileId, info.Path, info.ImporterOverride))
                kind = info.ListedKind;
            switch (kind)
            {
                case "yaml":
                    return info.MainFileId;
                case "texture":
                    return EditorHooks.Current.GetTextureImporterMainFileId(info.Path) ?? 0;
                case "text":
                    return EditorHooks.Current.ImporterOf(info.Path) == "PackageManifestImporter"
                        ? SceneConstants.PackageManifestFileId
                        : AssetImporters.TextAssetFileId;
                case "shader":
                    return AssetImporters.ShaderFileId;
                case "script":
                    return AssetImporters.MonoScriptFileId;
                case "folder":
                case "scene":
                case "unknown":
                case "plugin":
                    return SceneConstants.DefaultAssetFileId;
                case "audio":
                    return AudioClipImporter.AudioClipFileId;
                case "font":
                    return FontImporter.FontFileId;
                case "video":
                    return AssetImporters.VideoClipFileId;
                case "uxml":
                    return Unbound.UIElements.UxmlImporter.VisualTreeAssetFileId;
                case "uss":
                    return Unbound.UIElements.UiImporters.StyleSheetFileId;
                case "tss":
                    return Unbound.UIElements.UiImporters.ThemeStyleSheetFileId;
                case "compute":
                    return ComputeShaderImporter.FileId;
                case "raytrace":
                    return Compat.RayTracingShaderFileId;
                default:
                    return 0;
            }
        }

        internal static Object FindOrReloadById(int instanceId)
        {
            var live = ObjectRegistry.FindById(instanceId);
            if (live != null) return Reloaded(live);
            if (TryGetPersistentLocation(instanceId, out var guid, out var fileId))
                return Load(guid, fileId, null);
            return null;
        }

        internal static void ForgetPersistentIds(string guid)
        {
            List<(string, long)> keys = null;
            foreach (var key in s_AssetIds.Keys)
                if (string.Equals(key.Item1, guid, StringComparison.OrdinalIgnoreCase))
                    (keys ??= new List<(string, long)>()).Add(key);
            if (keys == null) return;
            for (int i = 0; i < keys.Count; i++)
            {
                var key = keys[i];
                if (s_AssetIds.Remove(key, out int id))
                    UnlinkAssetIdKey(key, id);
            }
        }

        /// <summary>Forgets every loaded asset (a domain reload or a content change).</summary>
        internal static void Clear()
        {
            foreach (var f in s_Files.Values)
            {
                if (f?.DeferredPrefabRoot != null)
                {
                    f.DeferredPrefabRoot.ClearDeferredPrefabMarker();
                    f.DeferredPrefabRoot = null;
                }
            }
            s_Files.Clear();
            ClearCachedObjects();
            s_AssetIds.Clear();
            s_IdLocations.Clear();
            s_AssetIdAliases.Clear();
            s_MainAssetIds.Clear();
            s_NonSubAssetIds.Clear();
        }

        /// <summary>Makes an already built file and its objects loaded, as reading it would (tests).</summary>
        internal static void AddLoaded(LoadedFile file)
        {
            foreach (var pair in file.Objects) RegisterObject(file.Guid, pair.Key, pair.Value);
            RecordFileRoles(file);
            s_Files[file.Guid] = file;
        }

        /// <summary>Builds and registers a YAML asset from pre-parsed documents (used to restore
        /// dirty in-memory YAML assets across the Edit-to-Play startup reload handoff).</summary>
        internal static LoadedFile LoadYamlFromDocuments(string guid, string path, long mainFileId, List<YDocument> documents)
        {
            if (string.IsNullOrEmpty(guid) || documents == null) return null;
            EvictForDomainReload(guid);
            void Publish(LoadedFile f)
            {
                if (mainFileId != 0 && f.Objects.TryGetValue(mainFileId, out var main)) f.MainObject = main;
                f.Guid = guid;
                f.Path = path;
                foreach (var pair in f.Objects) RegisterObject(guid, pair.Key, pair.Value);
                RecordFileRoles(f);
                s_Files[guid] = f;
            }
            var file = ObjectGraphBuilder.Build(documents, path, guid, ObjectGraphBuilder.Kind.Asset, null, Publish);
            if (file == null) return null;
            if (mainFileId != 0 && file.Objects.TryGetValue(mainFileId, out var resolvedMain)) file.MainObject = resolvedMain;
            file.Guid = guid;
            file.Path = path;
            foreach (var pair in file.Objects)
            {
                RegisterObject(guid, pair.Key, pair.Value);
                pair.Value.m_InNativeFile = true;
                if (string.IsNullOrEmpty(pair.Value.m_Name) && pair.Value == file.MainObject && !EditorHooks.Current.IsDefaultAsset(pair.Value))
                    pair.Value.m_Name = System.IO.Path.GetFileNameWithoutExtension(path);
            }
            RecordFileRoles(file);
            s_Files[guid] = file;
            EditorHooks.Current.ValidateLoadedMaterials(file);
            return file;
        }

        /// <summary>Registers the objects of a loaded file again after an import changed them:
        /// the file ids it gave up are forgotten, its objects found by their file ids.</summary>
        internal static void RefreshObjects(LoadedFile file, List<long> removed)
        {
            foreach (long id in removed)
                if (!file.Objects.ContainsKey(id))
                {
                    var key = (file.Guid, id);
                    RemoveCachedObject(key);
                    if (!IsReadingAgain(file.Guid) && s_AssetIds.Remove(key, out int instanceId))
                        UnlinkAssetIdKey(key, instanceId);
                }
            foreach (var pair in file.Objects) RegisterObject(file.Guid, pair.Key, pair.Value);
            RecordFileRoles(file);
        }

        /// <summary>An asset an editor API wrote from live objects (AssetDatabase.CreateAsset): its
        /// file is loaded as <paramref name="main"/>, which becomes the asset's main object.</summary>
        internal static LoadedFile Adopt(string guid, string path, Object main, long mainFileId)
        {
            Invalidate(guid);
            var file = new LoadedFile { Guid = guid, Path = path, MainObject = main };
            s_Files[guid] = file;
            AddObject(file, main, mainFileId);
            RecordFileRoles(file);
            return file;
        }

        /// <summary>A live object made part of a loaded asset file (AssetDatabase.AddObjectToAsset).</summary>
        internal static void AddObject(LoadedFile file, Object o, long fileId)
        {
            file.Objects[fileId] = o;
            RegisterObject(file.Guid, fileId, o);
            o.IsPersistentAsset = true;
            RecordFileRoles(file);
        }

        /// <summary>A live object taken out of a loaded asset file again
        /// (AssetDatabase.RemoveObjectFromAsset): it lives on as an object of no asset.</summary>
        internal static void RemoveObject(LoadedFile file, Object o, long fileId)
        {
            file.Objects.Remove(fileId);
            var key = (file.Guid, fileId);
            RemoveCachedObject(key);
            if (s_AssetIds.Remove(key, out int id))
                UnlinkAssetIdKey(key, id);
            if (ReferenceEquals(file.MainObject, o)) file.MainObject = null;
            o.IsPersistentAsset = false;
        }

        static void EvictFileObjectsForDomainReload(LoadedFile file)
        {
            if (file == null) return;
            // Clear dirtiness and mark every evicted object destroyed before running
            // OnEngineDestroy/ObjectDispatch so component teardown (e.g. Canvas.OnEngineDestroy)
            // matches Object.MarkDestroyed's invariant and never sends callbacks into prefabs.
            foreach (var obj in file.Objects.Values)
            {
                if (obj is null) continue;
                EditorHooks.Current.ClearDirty(obj);
                obj.m_Destroyed = true;
            }
            bool separateMain = file.MainObject is not null && !file.Objects.ContainsValue(file.MainObject);
            if (separateMain)
            {
                EditorHooks.Current.ClearDirty(file.MainObject);
                file.MainObject.m_Destroyed = true;
            }
            foreach (var obj in file.Objects.Values)
            {
                if (obj is null) continue;
                if (obj is Shader evictedShader) Shader.Unregister(evictedShader);
                if (obj is GameObject evictedGo) SceneRegistry.RemoveRoot(evictedGo);
                ObjectDispatch.Destroyed(obj);
                if (obj is Component comp) comp.OnEngineDestroy();
                ObjectRegistry.Unregister(obj);
            }
            if (separateMain)
            {
                if (file.MainObject is Shader evictedMainShader) Shader.Unregister(evictedMainShader);
                if (file.MainObject is GameObject evictedMainGo) SceneRegistry.RemoveRoot(evictedMainGo);
                ObjectDispatch.Destroyed(file.MainObject);
                if (file.MainObject is Component mainComp) mainComp.OnEngineDestroy();
                ObjectRegistry.Unregister(file.MainObject);
            }
        }

        /// <summary>Surgically evicts only the listed domain-assembly sub-assets from
        /// <paramref name="file"/> across a domain reload while keeping the file's pure-engine main
        /// object and pure-engine siblings cached and live. Records the evicted numeric file IDs on
        /// <see cref="LoadedFile.DomainEvictedSubAssets"/> for lazy re-hydration on demand.</summary>
        internal static void EvictDomainSubAssetsForDomainReload(LoadedFile file, List<long> subAssetFileIds)
        {
            if (file == null || subAssetFileIds == null || subAssetFileIds.Count == 0) return;
            var evicted = new List<Object>(subAssetFileIds.Count);
            for (int i = 0; i < subAssetFileIds.Count; i++)
            {
                long id = subAssetFileIds[i];
                if (!file.Objects.Remove(id, out var obj)) continue;
                file.SourceObjects?.Remove(obj);
                if (!string.IsNullOrEmpty(file.Guid))
                    RemoveCachedObject((file.Guid, id));
                (file.DomainEvictedSubAssets ??= new HashSet<long>()).Add(id);
                if (obj is null) continue;
                EditorHooks.Current.ClearDirty(obj);
                obj.m_Destroyed = true;
                evicted.Add(obj);
            }
            for (int i = 0; i < evicted.Count; i++)
            {
                var obj = evicted[i];
                if (obj is Shader evictedShader) Shader.Unregister(evictedShader);
                if (obj is GameObject evictedGo) SceneRegistry.RemoveRoot(evictedGo);
                ObjectDispatch.Destroyed(obj);
                if (obj is Component comp) comp.OnEngineDestroy();
                ObjectRegistry.Unregister(obj);
            }
        }

        /// <summary>Forgets one file across a domain reload without marking it imported in this
        /// session, preserving stable asset instance IDs and unregistering its old-domain objects.</summary>
        internal static void EvictForDomainReload(string guid)
        {
            if (string.IsNullOrEmpty(guid)) return;
            if (s_Files.TryGetValue(guid, out var file))
                EvictFileObjectsForDomainReload(file);
            UnityEngine.U2D.SpriteAtlasPacking.ClearSpriteReferences(guid);
            if (s_Files.Remove(guid))
            {
                List<(string, long)> keys = null;
                foreach (var key in s_Objects.Keys)
                    if (string.Equals(key.Item1, guid, StringComparison.OrdinalIgnoreCase))
                        (keys ??= new List<(string, long)>()).Add(key);
                if (keys != null)
                    for (int i = 0; i < keys.Count; i++) RemoveCachedObject(keys[i]);
            }
        }

        /// <summary>Batch-evicts a set of GUIDs across a domain reload in a single O(N) pass over
        /// <c>s_Objects</c> instead of an O(M*N) scan per evicted file. Normalizes <paramref name="guids"/>
        /// to <see cref="StringComparer.OrdinalIgnoreCase"/> if needed to match <see cref="EvictForDomainReload"/>.</summary>
        internal static void EvictForDomainReloadBatch(HashSet<string> guids)
        {
            if (guids == null || guids.Count == 0) return;
            var lookup = ReferenceEquals(guids.Comparer, StringComparer.OrdinalIgnoreCase)
                ? guids
                : new HashSet<string>(guids, StringComparer.OrdinalIgnoreCase);
            bool removedAny = false;
            foreach (var guid in lookup)
            {
                if (string.IsNullOrEmpty(guid)) continue;
                if (s_Files.TryGetValue(guid, out var file))
                    EvictFileObjectsForDomainReload(file);
                if (s_Files.Remove(guid))
                    removedAny = true;
            }
            UnityEngine.U2D.SpriteAtlasPacking.ClearAllSpriteReferences();
            if (!removedAny || s_Objects.Count == 0) return;
            var keys = new List<(string, long)>();
            foreach (var key in s_Objects.Keys)
                if (lookup.Contains(key.Item1)) keys.Add(key);
            for (int i = 0; i < keys.Count; i++) RemoveCachedObject(keys[i]);
        }

        /// <summary>Evicts any remaining domain objects or plugin <c>MonoScript</c>s holding a
        /// type from <paramref name="oldContext"/> that were cached directly in <c>s_Objects</c>
        /// without an entry in <c>s_Files</c> (for example plugin-DLL script sub-assets loaded via
        /// <see cref="Load"/>), so they neither pin the collectible load context nor return stale
        /// old-domain types after reload.</summary>
        internal static void EvictStrayDomainObjectsForDomainReload(System.Runtime.Loader.AssemblyLoadContext oldContext)
        {
            if (oldContext == null || s_Objects.Count == 0) return;
            List<(string Guid, long FileId)> keys = null;
            List<Object> objs = null;
            foreach (var pair in s_Objects)
            {
                var obj = pair.Value;
                if (obj is null) continue;
                if (GameDomain.BelongsTo(obj.GetType(), oldContext)
                    || EditorHooks.Current.MonoScriptHoldsDomainType(obj, oldContext))
                {
                    (keys ??= new List<(string, long)>()).Add(pair.Key);
                    (objs ??= new List<Object>()).Add(obj);
                }
            }
            if (keys == null) return;
            for (int i = 0; i < keys.Count; i++)
            {
                var key = keys[i];
                var obj = objs[i];
                RemoveCachedObject(key);
                if (s_Files.TryGetValue(key.Guid, out var file) && file != null)
                {
                    file.Objects.Remove(key.FileId);
                    file.SourceObjects?.Remove(obj);
                    if (ReferenceEquals(file.MainObject, obj)) file.MainObject = null;
                }
            }
            for (int i = 0; i < objs.Count; i++)
            {
                var obj = objs[i];
                EditorHooks.Current.ClearDirty(obj);
                obj.m_Destroyed = true;
                ObjectDispatch.Destroyed(obj);
                ObjectRegistry.Unregister(obj);
            }
        }

        /// <summary>Forgets one file so that the next load reads it again (hot reload of content);
        /// that load is an import of this session. When <paramref name="invalidateArtifactCache"/>
        /// is true (explicit reimports, overwrites, deletions), also clears any persisted scripted
        /// or compiled-VFX artifact cache entry so the next load re-executes the importer.</summary>
        internal static void Invalidate(string guid, bool invalidateArtifactCache = true)
        {
            BumpPrefabAssetRevision();
            InvalidateInfo(guid);
            UnityEngine.U2D.SpriteAtlasPacking.ClearSpriteReferences(guid);
            EditorHooks.Current.InvalidateCachesForReimport(guid, invalidateArtifactCache);
            ImportedInSession(guid);
            if (s_Files.Remove(guid, out var file))
            {
                if (file != null)
                {
                    file.DeferredPrefabRoot?.ClearDeferredPrefabMarker();
                    file.DeferredPrefabRoot = null;
                    if (file.MainObject is Shader mainShader) Shader.Unregister(mainShader);
                    foreach (var obj in file.Objects.Values)
                        if (obj is Shader shader) Shader.Unregister(shader);
                }
                List<(string, long)> keys = null;
                foreach (var key in s_Objects.Keys)
                    if (string.Equals(key.Item1, guid, StringComparison.OrdinalIgnoreCase))
                        (keys ??= new List<(string, long)>()).Add(key);
                if (keys != null)
                    for (int i = 0; i < keys.Count; i++) RemoveCachedObject(keys[i]);
            }
        }
    }
}
