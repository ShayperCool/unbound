using System;
using System.Collections.Generic;
using UnityEngine;
using Object = UnityEngine.Object;

namespace Unbound.Runtime
{
    internal static partial class AssetDatabaseRuntime
    {
        /// <summary>The object `{fileID, guid}` names; null when it does not exist.</summary>
        internal static Object Load(string guid, long fileId, Type expected)
        {
            if (guid == null) return null;
            if (guid.StartsWith("bundle:", StringComparison.Ordinal)) return BundleFiles.Load(guid, fileId);
            if (string.Equals(guid, "0000000000000000d000000000000000", StringComparison.OrdinalIgnoreCase))
                return Builtin(Unbound.UIElements.UiResources.LoadObject(fileId), guid, fileId);
            // The built-in resources' GUIDs; the Assets folder's GUID has the same form but is an asset.
            if (guid.StartsWith("0000000000000000", StringComparison.Ordinal))
            {
                var builtin = BuiltinShaders.Resolve(guid, fileId);
                if (builtin != null || !EditorHooks.Current.AssetDatabaseLists(guid)) return Builtin(builtin, guid, fileId);
            }
            guid = CanonicalizeGuid(guid);
            if (s_Objects.TryGetValue((guid, fileId), out var cached) && !cached.m_Destroyed) return Reloaded(cached);
            if (s_Files.TryGetValue(guid, out var existingFile))
            {
                if (existingFile == null) return null;
                if (existingFile.Objects.TryGetValue(fileId, out var existingObj)) return Reloaded(existingObj);
                if (existingFile.UnloadedObjects != null && existingFile.UnloadedObjects.ContainsKey(fileId))
                    return Reloaded(ReloadUnloadedObject(existingFile, fileId));
                if (existingFile.DeferredPrefabRoot != null)
                {
                    existingFile.DeferredPrefabRoot.EnsurePrefabHydrated();
                    if (existingFile.Objects.TryGetValue(fileId, out existingObj)) return Reloaded(existingObj);
                }
                if (existingFile.HasDeferredModelHierarchy)
                {
                    var resolved = ResolveDeferredModelObject(existingFile, fileId, expected);
                    if (resolved != null) return Reloaded(resolved);
                    if (existingFile.Objects.TryGetValue(fileId, out existingObj)) return Reloaded(existingObj);
                }
            }
            else if (fileId != 0)
            {
                if (TryCreateDeferredPrefabRoot(guid, fileId, expected, out var deferredPrefab))
                    return Reloaded(deferredPrefab);
                if (TryLoadSelectiveModelSubAsset(guid, fileId, expected, out var selectiveObj))
                    return Reloaded(selectiveObj);
            }
            var file = LoadFile(guid);
            if (file == null) return null;
            if (file.Objects.TryGetValue(fileId, out var obj)) return Reloaded(obj);
            if (file.UnloadedObjects != null && file.UnloadedObjects.ContainsKey(fileId))
                return Reloaded(ReloadUnloadedObject(file, fileId));
            if (file.DomainEvictedSubAssets != null && file.DomainEvictedSubAssets.Contains(fileId))
            {
                ReloadDomainEvictedSubAssets(file);
                if (file.Objects.TryGetValue(fileId, out obj)) return Reloaded(obj);
            }
            // On standalone Android player, ScriptedImporter assets (e.g. custom text/cert
            // extensions) are packed without Editor ScriptedImporter fileIDs. Restrict the
            // fallback to single-object non-multi-sub-asset files so missing fileIDs on
            // models, prefabs, controllers, textures, or clip/mesh/material/sprite assets
            // resolve to null instead of silently substituting MainObject.
            if (ProjectInfo.IsAndroidPlayer
                && file.Objects.Count == 1
                && file.MainObject != null
                && !(file.MainObject is GameObject || file.MainObject is Component
                    || file.MainObject is Motion || file.MainObject is Mesh
                    || file.MainObject is Material || file.MainObject is Sprite
                    || file.MainObject is Texture || file.MainObject is RuntimeAnimatorController)
                && (expected == null || expected.IsInstanceOfType(file.MainObject)))
                return Reloaded(file.MainObject);
            return null;
        }

        /// <summary>The main object of an asset (Resources.Load, AssetDatabase.LoadAssetAtPath).</summary>
        internal static Object LoadMain(string guid, Type expected, List<YDocument> prepared = null, byte[] preparedBytes = null) =>
            Reloaded(LoadMainObject(guid, expected, prepared, preparedBytes));

        static Object LoadMainObject(string guid, Type expected, List<YDocument> prepared, byte[] preparedBytes)
        {
            guid = CanonicalizeGuid(guid);
            if (prepared == null && !s_Files.ContainsKey(guid)
                && (expected == null || expected == typeof(GameObject) || expected == typeof(Object))
                && TryInfoCore(guid, out var info, out _)
                && info != null && info.MainFileId != 0)
            {
                string canonical = !string.IsNullOrEmpty(info.Guid) ? info.Guid : guid;
                if (!s_Files.ContainsKey(canonical)
                    && TryCreateDeferredPrefabRoot(canonical, info.MainFileId, expected, out var deferredRoot))
                {
                    return deferredRoot;
                }
            }
            var file = LoadFile(guid, prepared, preparedBytes);
            if (file == null) return null;
            if (file.HasDeferredModelHierarchy) UpgradePartialModel(file, file.Guid ?? guid);
            if (prepared != null && file.DeferredPrefabRoot is { } stub)
                HydrateDeferredPrefab(file.Guid ?? guid, stub, prepared);
            if (file.DeferredPrefabRoot != null
                && expected != null && expected != typeof(GameObject) && expected != typeof(Object))
            {
                file.DeferredPrefabRoot.EnsurePrefabHydrated();
            }
            if (file.MainObject == null && file.MainFileId != 0
                && file.UnloadedObjects != null
                && file.UnloadedObjects.TryGetValue(file.MainFileId, out var mainType)
                && (expected == null || expected.IsAssignableFrom(mainType)))
                ReloadUnloadedObject(file, file.MainFileId, prepared);
            if (file.MainObject != null && (expected == null || expected.IsInstanceOfType(file.MainObject)))
                return file.MainObject;
            if (expected != null)
            {
                if (expected == typeof(GameObject) || typeof(Component).IsAssignableFrom(expected))
                {
                    if (file.MainObject is GameObject root)
                        return expected == typeof(GameObject) ? root : root.GetComponent(expected);
                }
                foreach (var o in file.Objects.Values)
                    if (expected.IsInstanceOfType(o)) return o;
                if (file.DomainEvictedSubAssets is { Count: > 0 })
                {
                    ReloadDomainEvictedSubAssets(file, prepared);
                    foreach (var o in file.Objects.Values)
                        if (expected.IsInstanceOfType(o)) return o;
                }
                if (file.UnloadedObjects is { Count: > 0 })
                {
                    List<long> matching = null;
                    foreach (var pair in file.UnloadedObjects)
                        if (expected.IsAssignableFrom(pair.Value))
                            (matching ??= new List<long>()).Add(pair.Key);
                    if (matching != null)
                    {
                        foreach (var unloadedId in matching)
                        {
                            var reloaded = ReloadUnloadedObject(file, unloadedId, prepared);
                            if (reloaded != null && expected.IsInstanceOfType(reloaded)) return reloaded;
                        }
                    }
                }
            }
            return null;
        }

        /// <summary>The objects of an asset file as Resources.LoadAll lists them: the main object and
        /// its sub-assets; for a prefab, its root only. <paramref name="hierarchy"/> adds every
        /// GameObject and component of a prefab or model, as AssetDatabase.LoadAllAssetsAtPath
        /// lists them (measured for models: tests/projects/modelfileids; prefabs and the order
        /// of the list are not measured).</summary>
        internal static IEnumerable<Object> LoadAll(string guid, bool hierarchy = false)
        {
            var file = LoadFile(guid);
            if (file == null) return Array.Empty<Object>();
            if (file.HasDeferredModelHierarchy) UpgradePartialModel(file, file.Guid ?? guid);
            if (file.DeferredPrefabRoot != null) file.DeferredPrefabRoot.EnsurePrefabHydrated();
            if (file.UnloadedObjects is { Count: > 0 })
                foreach (var unloadedId in new List<long>(file.UnloadedObjects.Keys))
                    ReloadUnloadedObject(file, unloadedId);
            if (file.DomainEvictedSubAssets is { Count: > 0 })
                ReloadDomainEvictedSubAssets(file);
            var list = new List<Object>();
            if (file.MainObject != null) list.Add(Reloaded(file.MainObject));
            foreach (var o in file.Objects.Values)
                if (o != file.MainObject && (hierarchy || !(o is Component) && !(o is GameObject))
                    && (file.SourceObjects == null || !file.SourceObjects.Contains(o))) list.Add(Reloaded(o));
            return list;
        }

        /// <summary>A model's hidden `__preview__&lt;take&gt;` clip: listed by
        /// AssetDatabase.LoadAllAssetsAtPath, not by Resources or LoadAllAssetRepresentationsAtPath
        /// (measured, tests/projects/modelclips).</summary>
        internal static bool IsTakePreview(Object o) =>
            o is AnimationClip && (o.HideFlagsNoThrow & HideFlags.HideInHierarchy) != 0;

        static bool DeferredPrefabHydrationActive =>
            s_AllowDeferredPrefabsForTests
            || (Application.IsPlayingRuntime && !Application.isEditor);

        static bool TryCreateDeferredPrefabRoot(string guid, long fileId, Type expected, out GameObject stub)
        {
            stub = null;
            if (!DeferredPrefabHydrationActive) return false;
            if (expected != null && expected != typeof(GameObject) && expected != typeof(Object))
                return false;
            if (EditorHooks.Current.HasHierarchyPostprocessors(false))
                return false;
            if (s_InImportCallbacks.Contains(guid) || s_Loading.Contains(guid))
                return false;
            if (!TryInfoCore(guid, out var info, out _) || info == null)
                return false;
            if (!string.IsNullOrEmpty(info.Guid)
                && !string.Equals(guid, info.Guid, StringComparison.OrdinalIgnoreCase))
            {
                guid = info.Guid;
                if (s_Files.ContainsKey(guid) || s_InImportCallbacks.Contains(guid) || s_Loading.Contains(guid))
                    return false;
            }
            if (info.Kind == "scripted" && !EditorHooks.Current.ImportsScriptedAsset(info.Importer, info.ImporterFileId, info.Path, info.ImporterOverride))
                info = info.WithKind(info.ListedKind);
            if (info.Kind != "prefab" || info.MainFileId == 0 || fileId != info.MainFileId)
                return false;
            if (EditorHooks.Current.IsRecordingScriptedArtifacts && !string.IsNullOrEmpty(guid))
                EditorHooks.Current.RecordObservedScriptedAsset(guid);

            string rootName = !string.IsNullOrEmpty(info.MainName)
                ? info.MainName
                : (!string.IsNullOrEmpty(info.Path) ? System.IO.Path.GetFileNameWithoutExtension(info.Path) : "");
            using (ObjectRegistry.AsAssets())
            {
                stub = new GameObject(rootName, bare: true)
                {
                    m_IsPrefabAsset = true,
                    IsPersistentAsset = true,
                };
            }
            stub.MarkDeferredPrefab(guid);
            var file = new LoadedFile
            {
                Path = info.Path,
                Guid = guid,
                MainFileId = fileId,
                MainObject = stub,
                DeferredPrefabRoot = stub,
            };
            file.Objects[fileId] = stub;
            RegisterObject(guid, fileId, stub);
            s_Files[guid] = file;
            return true;
        }

        internal static void HydrateDeferredPrefab(string guid, GameObject stub, List<YDocument> prepared = null)
        {
            if (string.IsNullOrEmpty(guid) || stub == null) return;
            if (!s_Files.TryGetValue(guid, out var file) || file == null) return;
            if (!ReferenceEquals(file.DeferredPrefabRoot, stub)) return;
            if (!s_Loading.Add(guid)) return;
            long stageStart = StageProfile.BeginTimestamp();
            file.DeferredPrefabRoot = null;
            stub.ClearDeferredPrefabMarker();
            bool read = false;
            try
            {
                var existing = new Dictionary<long, Object>(1) { [file.MainFileId] = stub };
                var documents = prepared ?? Native.LoadDocuments(guid);
                void PublishHydrated(LoadedFile f)
                {
                    f.Guid = guid;
                    f.Path = file.Path;
                    foreach (var pair in f.Objects)
                        if (!existing.ContainsKey(pair.Key))
                            RegisterObject(guid, pair.Key, pair.Value);
                    RecordFileRoles(f);
                }
                ObjectGraphBuilder.Build(
                    documents,
                    file.Path,
                    guid,
                    ObjectGraphBuilder.Kind.PrefabAsset,
                    null,
                    PublishHydrated,
                    deferScriptableCallbacks: true,
                    targetFile: file,
                    existingObjects: existing);
                // Release the parsed YDocument/YNode tree before running OnValidate / Awake callbacks.
                documents = null;
                foreach (var pair in file.Objects)
                {
                    if (!existing.ContainsKey(pair.Key))
                        RegisterObject(guid, pair.Key, pair.Value);
                    pair.Value.m_InNativeFile = false;
                    if (string.IsNullOrEmpty(pair.Value.m_Name) && pair.Value == file.MainObject && !EditorHooks.Current.IsDefaultAsset(pair.Value))
                        pair.Value.m_Name = System.IO.Path.GetFileNameWithoutExtension(file.Path);
                }
                RecordFileRoles(file);
                RunPostLoadCallbacks(file, "prefab", runDeferredScriptableCallbacks: true);
                read = true;
            }
            catch (Exception e)
            {
                Debug.LogWarning($"Unbound: hydrating deferred prefab '{file.Path}': {e.Message}");
            }
            finally
            {
                if (stub.m_Transform == null && !stub.m_Destroyed)
                    stub.AddTransform(typeof(Transform));
                s_Loading.Remove(guid);
                if (s_WhenLoaded.Remove(guid, out var pending) && read)
                    foreach (var action in pending)
                    {
                        try { action(); }
                        catch (Exception e) { Debug.LogException(e); }
                    }
                if (read) NotifyFileRead(file);
                if (stageStart != 0L)
                {
                    double durMs = StageProfile.ElapsedMsSince(stageStart);
                    if (durMs >= 1.0) StageProfile.EmitPrefabHydrate(file.Path, durMs);
                }
            }
        }

        static bool IsStandaloneModelClass(int classId) =>
            classId == 21 || classId == 43 || classId == 74;

        static bool IsStandaloneModelSubAssetRequest(Type expected, long fileId, long mainFileId)
        {
            if (fileId == 0 || (mainFileId != 0 && fileId == mainFileId)) return false;
            if (expected == null || expected == typeof(Object)) return true;
            return expected == typeof(Mesh)
                || expected == typeof(AnimationClip)
                || expected == typeof(Motion)
                || expected == typeof(Material);
        }

        static bool IsLocalNonNullRef(ObjectRef reference, string fileGuid) =>
            !reference.IsNull && (reference.IsLocal || string.Equals(reference.Guid, fileGuid, StringComparison.OrdinalIgnoreCase));

        static bool IsStandaloneModelDoc(YDocument doc, string fileGuid)
        {
            if (doc == null || doc.Stripped || !IsStandaloneModelClass(doc.ClassId))
                return false;
            if (doc.ClassId == 74)
            {
                // Humanoid clips with an inline clip avatar or a local avatar reference require
                // the model's GameObject/Transform hierarchy to build their AvatarConstant.
                if (doc.Body.Get("m_UnboundClipAvatar") != null)
                    return false;
                if (IsLocalNonNullRef(doc.Body.Ref("m_UnboundHumanAvatar"), fileGuid))
                    return false;
                if (doc.Body.Get("m_AnimationClipSettings") is YNode settings)
                {
                    var additiveRef = settings.Ref("m_AdditiveReferencePoseClip");
                    if (IsLocalNonNullRef(additiveRef, fileGuid) && additiveRef.FileId != doc.FileId)
                        return false;
                }
            }
            return true;
        }

        static bool TryLoadSelectiveModelSubAsset(string guid, long fileId, Type expected, out Object asset)
        {
            asset = null;
            if (Importers.ContainsKey("model") || EditorHooks.Current.HasHierarchyPostprocessors(true))
                return false;
            if (s_InImportCallbacks.Contains(guid) || s_Loading.Contains(guid))
                return false;
            if (!TryInfoCore(guid, out var info, out _) || info == null)
                return false;
            if (!string.IsNullOrEmpty(info.Guid)
                && !string.Equals(guid, info.Guid, StringComparison.OrdinalIgnoreCase))
            {
                guid = info.Guid;
                if (s_Files.ContainsKey(guid) || s_InImportCallbacks.Contains(guid) || s_Loading.Contains(guid))
                    return false;
            }
            if (info.Kind == "scripted" && !EditorHooks.Current.ImportsScriptedAsset(info.Importer, info.ImporterFileId, info.Path, info.ImporterOverride))
                info = info.WithKind(info.ListedKind);
            if (info.Kind != "model" || !IsStandaloneModelSubAssetRequest(expected, fileId, info.MainFileId))
                return false;
            if (EditorHooks.Current.IsRecordingScriptedArtifacts && !string.IsNullOrEmpty(guid))
                EditorHooks.Current.RecordObservedScriptedAsset(guid);

            if (!s_Loading.Add(guid)) return false;
            bool holdingLoading = true;
            try
            {
                using (ImportMessages(guid))
                {
                    EditorHooks.Current.EnsureAssetPreprocessed(info.Path, "model", guid);
                    var doc = Native.TryLoadSingleDocument(guid, fileId);
                    if (!IsStandaloneModelDoc(doc, guid))
                        return false;
                    LogModelImportErrors(guid);
                    var file = new LoadedFile
                    {
                        Path = info.Path,
                        Guid = guid,
                        MainFileId = info.MainFileId,
                        HasDeferredModelHierarchy = true,
                    };
                    asset = CreateStandaloneModelAsset(file, guid, doc);
                    if ((object)asset == null)
                        return false;
                    s_Files[guid] = file;
                    // Release s_Loading before ReadAsset so any local reference that requires
                    // UpgradePartialModel can hydrate the model hierarchy instead of bailing out.
                    s_Loading.Remove(guid);
                    holdingLoading = false;
                    ReadStandaloneModelAsset(file, asset, doc);
                    if (file.HasDeferredModelHierarchy)
                    {
                        EditorHooks.Current.EndAssetPostprocessSession(info.Path);
                        if (s_WhenLoaded.Remove(guid, out var pending))
                            foreach (var action in pending)
                            {
                                try { action(); }
                                catch (Exception e) { Debug.LogException(e); }
                            }
                    }
                    NotifyFileRead(file);
                    return true;
                }
            }
            finally
            {
                if (holdingLoading) s_Loading.Remove(guid);
            }
        }

        static Object CreateStandaloneModelAsset(LoadedFile file, string guid, YDocument doc)
        {
            Object asset;
            using (ObjectRegistry.AsAssets())
                asset = ObjectGraphBuilder.CreateAsset(doc, guid, ObjectGraphBuilder.Kind.PrefabAsset);
            if ((object)asset == null) return null;
            asset.IsPersistentAsset = true;
            file.Objects[doc.FileId] = asset;
            RegisterObject(guid, doc.FileId, asset);
            return asset;
        }

        static void ReadStandaloneModelAsset(LoadedFile file, Object asset, YDocument doc)
        {
            try
            {
                ObjectGraphBuilder.ReadAsset(asset, doc, file);
            }
            catch (Exception e)
            {
                Debug.LogWarning($"Unbound: reading {doc.TypeName} {doc.FileId} in {file.Path}: {e}");
            }
            if (asset is Material)
                EditorHooks.Current.UsePipelineDefaultModelMaterial(file);
            RecordFileRoles(file);
        }

        internal static Object ResolveDeferredModelObject(LoadedFile file, long fileId, Type expected)
        {
            if (file == null || !file.HasDeferredModelHierarchy || string.IsNullOrEmpty(file.Guid))
                return null;
            if (file.Objects.TryGetValue(fileId, out var already))
                return already;
            if (IsStandaloneModelSubAssetRequest(expected, fileId, file.MainFileId))
            {
                var doc = Native.TryLoadSingleDocument(file.Guid, fileId);
                if (IsStandaloneModelDoc(doc, file.Guid))
                {
                    Object created;
                    using (ImportMessages(file.Guid))
                    {
                        created = CreateStandaloneModelAsset(file, file.Guid, doc);
                        if ((object)created != null)
                            ReadStandaloneModelAsset(file, created, doc);
                    }
                    if ((object)created != null)
                    {
                        NotifyFileRead(file);
                        return created;
                    }
                }
            }
            UpgradePartialModel(file, file.Guid);
            return file.Objects.TryGetValue(fileId, out var obj) ? obj : null;
        }

        internal static void UpgradePartialModel(LoadedFile file, string guid)
        {
            if (file == null || !file.HasDeferredModelHierarchy || string.IsNullOrEmpty(guid)) return;
            if (!s_Loading.Add(guid)) return;
            file.HasDeferredModelHierarchy = false;
            bool read = false;
            try
            {
                var existing = new Dictionary<long, Object>(file.Objects);
                using (ImportMessages(guid))
                {
                    var documents = Native.LoadDocuments(guid);
                    void PublishUpgraded(LoadedFile f)
                    {
                        f.Guid = guid;
                        foreach (var pair in f.Objects)
                            if (!existing.ContainsKey(pair.Key))
                                RegisterObject(guid, pair.Key, pair.Value);
                        RecordFileRoles(f);
                    }
                    ObjectGraphBuilder.Build(
                        documents,
                        file.Path,
                        guid,
                        ObjectGraphBuilder.Kind.PrefabAsset,
                        null,
                        PublishUpgraded,
                        deferScriptableCallbacks: false,
                        targetFile: file,
                        existingObjects: existing);
                    // Release the parsed YDocument/YNode tree before running material / postprocess hooks.
                    documents = null;
                    EditorHooks.Current.UsePipelineDefaultModelMaterial(file);
                    EditorHooks.Current.EndAssetPostprocessSession(file.Path);
                }
                foreach (var pair in file.Objects)
                {
                    if (!existing.ContainsKey(pair.Key))
                        RegisterObject(guid, pair.Key, pair.Value);
                    pair.Value.m_InNativeFile = false;
                    if (string.IsNullOrEmpty(pair.Value.m_Name) && pair.Value == file.MainObject && !EditorHooks.Current.IsDefaultAsset(pair.Value))
                        pair.Value.m_Name = System.IO.Path.GetFileNameWithoutExtension(file.Path);
                }
                RecordFileRoles(file);
                read = true;
            }
            finally
            {
                s_Loading.Remove(guid);
                if (s_WhenLoaded.Remove(guid, out var pending) && read)
                    foreach (var action in pending)
                    {
                        try { action(); }
                        catch (Exception e) { Debug.LogException(e); }
                    }
                if (read) NotifyFileRead(file);
            }
        }

        internal static LoadedFile LoadFile(string guid, List<YDocument> prepared = null, byte[] preparedBytes = null)
        {
            if (EditorHooks.Current.IsRecordingScriptedArtifacts && !string.IsNullOrEmpty(guid))
                EditorHooks.Current.RecordObservedScriptedAsset(guid);
            guid = CanonicalizeGuid(guid);
            if (s_Files.TryGetValue(guid, out var loaded)) return loaded;
            // An import's own postprocessors loading the asset: the Editor's first import has no
            // artifact to give yet (ShaderGraph's OnPreprocessAsset asks, expecting null), and the
            // asset is not imported from inside its own callbacks.
            if (s_InImportCallbacks.Contains(guid)) return null;
            if (!s_Loading.Add(guid))
            {
                if (s_ReadingForPostprocessors.Contains(guid))
                    Debug.LogError($"Unbound: asset {guid} is referenced by a prefab it nests while its postprocessors' import reads it; the reference is empty (not supported yet).");
                else
                    Debug.LogError($"Unbound: asset {guid} references itself while loading.");
                return null;
            }
            bool read = false;
            ulong assetPrefetchGen = 0;
            bool enteredAssetPrefetch = false;
            try
            {
                AssetInfo info;
                if (!TryInfoCore(guid, out info, out var infoError))
                {
                    if (infoError != null && !IsMissingAssetInfoError(infoError))
                        Debug.LogWarning($"Unbound: asset {guid}: {infoError}");
                    s_Files[guid] = null;
                    return null;
                }
                if (info == null)
                {
                    s_Files[guid] = null;
                    return null;
                }
                if (!string.IsNullOrEmpty(info.Guid)
                    && !string.Equals(guid, info.Guid, StringComparison.OrdinalIgnoreCase))
                {
                    return LoadFile(info.Guid);
                }
                // A .meta naming a ScriptedImporter that does not import the file: the
                // extension's own importer imports it (ScriptedImports.ImportsAsset).
                // Clone before overriding Kind so the cached AssetInfo stays immutable.
                if (info.Kind == "scripted" && !EditorHooks.Current.ImportsScriptedAsset(info.Importer, info.ImporterFileId, info.Path, info.ImporterOverride))
                    info = info.WithKind(info.ListedKind);
                if (Application.isPlaying
                    && Native.IsReady
                    && s_PrefetchDepth == 0
                    && (info.Kind == "prefab" || info.Kind == "yaml"))
                {
                    assetPrefetchGen = Native.PrefetchAsset(guid);
                    EnterPrefetchScope();
                    enteredAssetPrefetch = true;
                }
                LoadedFile file = null;
                // Published as soon as its objects exist, so cyclic references between assets
                // resolve (to objects whose data is read right after).
                void Publish(LoadedFile f)
                {
                    if (info.Kind == "yaml" && info.MainFileId != 0 && f.Objects.TryGetValue(info.MainFileId, out var main)) f.MainObject = main;
                    f.Guid = guid;
                    f.Path = info.Path;
                    foreach (var pair in f.Objects) RegisterObject(guid, pair.Key, pair.Value);
                    RecordFileRoles(f);
                    s_Files[guid] = f;
                }
                switch (info.Kind)
                {
                    case "prefab":
                    case "model":
                    if (info.Kind == "model" && Importers.TryGetValue("model", out var modelImporter))
                    {
                        try
                        {
                            using (ImportMessages(guid))
                                file = modelImporter(info);
                        }
                        catch (Exception e)
                        {
                            Debug.LogWarning($"Unbound: importing {info.Path}: {e.Message}");
                        }
                        break;
                    }
                    using (info.Kind == "model" ? ImportMessages(guid) : null)
                    {
                        bool model = info.Kind == "model";
                        if (model) EditorHooks.Current.EnsureAssetPreprocessed(info.Path, "model", guid);
                        // A model is the prefab it imports to (the native side makes its documents).
                        // When postprocessors change this kind of import, they get the documents
                        // without their changes and run on the objects.
                        bool postprocessed = EditorHooks.Current.HasHierarchyPostprocessors(model);
                        List<YDocument> documents;
                        // While its documents are read (the prefabs it nests imported on the way),
                        // the asset has no objects a reference could take.
                        if (postprocessed) s_ReadingForPostprocessors.Add(guid);
                        try { documents = postprocessed ? Native.LoadDocuments("raw:" + guid) : prepared ?? Native.LoadDocuments(guid); }
                        finally { s_ReadingForPostprocessors.Remove(guid); }
                        if (model) LogModelImportErrors(guid);
                        using (postprocessed && model ? EditorHooks.Current.DeferModelMaterialImport(info.Path) : null)
                            file = ObjectGraphBuilder.Build(documents, info.Path, guid, ObjectGraphBuilder.Kind.PrefabAsset, null, Publish, deferScriptableCallbacks: !model);
                        // Release the parsed YDocument/YNode tree before postprocessors and callbacks allocate.
                        documents = null;
                        if (model) EditorHooks.Current.UsePipelineDefaultModelMaterial(file);
                        // A prefab's postprocessors are its import's too (a model's whole load is).
                        using (model ? null : ImportMessages(guid))
                        {
                            if (postprocessed) EditorHooks.Current.RunHierarchyPostprocessors(file, model);
                            else
                            {
                                if (!model) EditorHooks.Current.EnsureAssetPreprocessed(info.Path, "prefab", guid);
                                EditorHooks.Current.EndAssetPostprocessSession(info.Path);
                            }
                        }
                        break;
                    }
                    case "yaml":
                        file = ObjectGraphBuilder.Build(prepared ?? Native.LoadDocuments(guid), info.Path, guid, ObjectGraphBuilder.Kind.Asset, null, Publish, deferScriptableCallbacks: true);
                        if (info.MainFileId != 0 && file.Objects.TryGetValue(info.MainFileId, out var main)) file.MainObject = main;
                        // A sprite atlas v2 is referenced by the object its importer makes, named
                        // after the asset file even when SpriteAtlasAsset.m_Name differs.
                        if (file.MainObject is UnityEngine.U2D.SpriteAtlas atlas)
                        {
                            if (atlas.IsFromImporter)
                            {
                                atlas.m_Name = System.IO.Path.GetFileNameWithoutExtension(info.Path);
                                atlas.Import(guid);
                            }
                            file.Objects[UnityEngine.U2D.SpriteAtlas.ImportedFileId] = atlas;
                        }
                        break;
                    case "sico":
                        try
                        {
                            var sicoBytes = preparedBytes ?? (!string.IsNullOrEmpty(info.File) && System.IO.File.Exists(info.File)
                                ? System.IO.File.ReadAllBytes(info.File)
                                : null);
                            if (sicoBytes == null)
                            {
                                Debug.LogWarning($"Unbound: baked scripted artifact '{info.Path}' is missing at '{info.File}'.");
                            }
                            else if (!ScriptedArtifactReader.TryDeserialize(sicoBytes, info.Path, guid, out file, out var sicoErr, Publish))
                            {
                                Debug.LogWarning($"Unbound: loading baked scripted artifact '{info.Path}': {sicoErr}");
                            }
                            sicoBytes = null;
                        }
                        catch (Exception e)
                        {
                            Debug.LogWarning($"Unbound: loading baked scripted artifact '{info.Path}': {e.Message}");
                        }
                        break;
                    case "vfx":
                        // A graph's models look their asset up while they load and compile.
                        try
                        {
                            file = EditorHooks.Current.ImportVisualEffect(info, Publish);
                        }
                        catch (Exception e)
                        {
                            Debug.LogWarning($"Unbound: importing {info.Path}: {e.Message}");
                        }
                        break;
                    default:
                        if (Importers.TryGetValue(info.Kind ?? "", out var importer))
                        {
                            try
                            {
                                using (ImportMessages(guid))
                                    file = importer(info);
                            }
                            catch (Exception e)
                            {
                                Debug.LogWarning($"Unbound: importing {info.Path}: {e.Message}");
                            }
                        }
                        else
                        {
                            Debug.LogWarning($"Unbound: assets of kind '{info.Kind}' are not supported yet ({info.Path}).");
                        }
                        break;
                }
                if (file != null)
                {
                    file.Guid = guid;
                    file.Path = info.Path;
                    bool native = info.Kind == "yaml";
                    foreach (var pair in file.Objects)
                    {
                        RegisterObject(guid, pair.Key, pair.Value);
                        pair.Value.m_InNativeFile = native;
                        // A DefaultAsset is named by its importer (a managed plug-in's has no name).
                        if (string.IsNullOrEmpty(pair.Value.m_Name) && pair.Value == file.MainObject && !EditorHooks.Current.IsDefaultAsset(pair.Value))
                            pair.Value.m_Name = System.IO.Path.GetFileNameWithoutExtension(info.Path);
                    }
                    RecordFileRoles(file);
                }
                s_Files[guid] = file;
                RunPostLoadCallbacks(file, info.Kind, runDeferredScriptableCallbacks: info.Kind == "prefab" || info.Kind == "yaml");
                read = true;
                return file;
            }
            finally
            {
                if (enteredAssetPrefetch) ExitPrefetchScope(assetPrefetchGen);
                s_Loading.Remove(guid);
                // What waited for the file runs once it is read whole (not after a failed read);
                // one that fails does not keep the others from running.
                if (s_WhenLoaded.Remove(guid, out var pending) && read)
                    foreach (var action in pending)
                    {
                        try { action(); }
                        catch (Exception e) { Debug.LogException(e); }
                    }
                if (read && s_Files.TryGetValue(guid, out var done) && done != null) NotifyFileRead(done);
            }
        }

        internal static void RunPostLoadCallbacks(LoadedFile file, string kind, bool runDeferredScriptableCallbacks = false)
        {
            if (file != null && IsSuppressingLoadCallbacks(file.Guid)) return;
            // As the Editor: the materials of a loaded material or prefab file are validated by
            // their shaders' editors (a model's, as it imports: ModelMaterialImport).
            if (kind == "prefab" || kind == "yaml")
                EditorHooks.Current.ValidateLoadedMaterials(file);
            // As the Editor: a loaded asset's behaviours and scriptable objects get OnValidate
            // before each ScriptableObject's Awake/OnEnable (matches the Unity 6000.0.71f1 Editor,
            // tests/projects/scriptableloadorder); what they mark dirty in the file is no change
            // (tests/projects/urprendererwrites, also a prefab's behaviour).
            if (file != null && file.Objects.Count > 0 && (kind == "prefab" || kind == "yaml"))
            {
                var objects = new List<Object>(file.Objects.Values);
                EditorHooks.Current.RunAssetLoadCallbacks(objects, () =>
                {
                    foreach (var o in objects)
                    {
                        if (o == null || o.m_Destroyed) continue;
                        ScriptMessages.Validate(o);
                        if (runDeferredScriptableCallbacks && o is ScriptableObject so && !so.m_Destroyed)
                            so.RunCreationCallbacks();
                    }
                });
            }
        }

        internal static void NotifyFileRead(LoadedFile done)
        {
            if (done != null && !IsSuppressingLoadCallbacks(done.Guid)) FileRead?.Invoke(done);
        }
    }
}
