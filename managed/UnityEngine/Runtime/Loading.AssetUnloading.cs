using System;
using System.Collections.Generic;
using UnityEngine;
using Object = UnityEngine.Object;

namespace Unbound.Runtime
{
    internal static partial class AssetDatabaseRuntime
    {
        /// <summary>
        /// Resources.UnloadAsset of a loaded asset. On 6000.0.71f1 (<see cref="Compat.UnloadAssetKindsMeasured"/>,
        /// tests/projects/unloadassetkinds, tests/projects/materialalias, tests/projects/droppedparams):
        /// ScriptableObjects (alone or sharing a file) are destroyed and removed from their file without
        /// disturbing siblings, keeping their stable instance ID so later loads recreate them from disk;
        /// non-ScriptableObject assets (Material alone or in a shared file, serialized or imported
        /// Texture2D, Cubemap, Texture2DArray, Texture3D, CubemapArray, Sprite, Font, Shader,
        /// ComputeShader, AnimationClip, AudioClip) revert their shared state from disk/import, hide
        /// from FindObjectsOfTypeAll until reloaded, and give later loads a new wrapper aliasing the
        /// same identity and state. Meshes and TextAssets retain their unmeasured reload/lazy-unload
        /// paths; other release families retain the earlier unmeasured fallbacks.
        /// </summary>
        internal static bool Unload(Object asset)
        {
            string guid = null;
            long fileId = 0;
            Object canonical = null;
            if ((object)asset != null
                && s_LocationsById.TryGetValue(asset.m_InstanceID, out var loc)
                && s_Objects.TryGetValue(loc, out var found)
                && found == asset)
            {
                (guid, fileId) = loc;
                canonical = found;
            }
            if (guid == null || canonical == null || !s_Files.TryGetValue(guid, out var file) || file == null) return false;
            bool aloneInFile = !file.HasDeferredModelHierarchy
                && file.Objects.Count == 1
                && (file.UnloadedObjects == null || file.UnloadedObjects.Count == 0);
            switch (canonical)
            {
                case ScriptableObject when aloneInFile:
                    Invalidate(guid, invalidateArtifactCache: false);
                    DestroyWhileUnloading(canonical);
                    return true;
                case ScriptableObject when Compat.UnloadAssetKindsMeasured:
                    if (ReferenceEquals(file.MainObject, canonical))
                    {
                        file.MainFileId = fileId;
                        file.MainObject = null;
                    }
                    file.Objects.Remove(fileId);
                    RemoveCachedObject((guid, fileId));
                    (file.UnloadedObjects ??= new Dictionary<long, Type>())[fileId] = canonical.GetType();
                    DestroyWhileUnloading(canonical);
                    return true;
                // Only a material alone in its file on unmeasured releases: reading a shared file
                // again would build and destroy fresh copies of its siblings. On 6000.0, shared-file
                // materials read only their own document against the live file resolver.
                case Material material when aloneInFile:
                    var saved = ReadAgain(guid, fileId) as Material;
                    if (saved == null) return false;
                    material.RevertTo(saved);
                    FinalizeUnloadWrapper(material, guid, fileId, file,
                        createWrapper: Compat.MaterialReloadWrappersMeasured,
                        hideUntilReload: Compat.UnloadAssetKindsMeasured);
                    return true;
                case Material material when Compat.UnloadAssetKindsMeasured:
                    if (!ReloadMaterialDocument(material, guid, fileId, file)) return false;
                    FinalizeUnloadWrapper(material, guid, fileId, file, createWrapper: true, hideUntilReload: true);
                    return true;
                case Texture2D texture:
                    if (texture.IsImported)
                    {
                        if (!texture.ReloadImported()) return false;
                        if (Compat.UnloadAssetKindsMeasured)
                        {
                            if (!string.IsNullOrEmpty(file.Path))
                                texture.m_Name = System.IO.Path.GetFileNameWithoutExtension(file.Path);
                            texture.SetHideFlagsQuietly(HideFlags.NotEditable);
                            FinalizeUnloadWrapper(texture, guid, fileId, file, createWrapper: true, hideUntilReload: true);
                        }
                        return true;
                    }
                    if (!Compat.UnloadAssetKindsMeasured) return false;
                    if (!TryFindDocument(guid, fileId, file, 28, out var texDoc)) return false;
                    texture.ReadSerialized(texDoc.Body, file);
                    RestoreDocumentMetadata(texture, texDoc.Body, file);
                    FinalizeUnloadWrapper(texture, guid, fileId, file, createWrapper: true, hideUntilReload: true);
                    return true;
                case Cubemap cubemap when Compat.UnloadAssetKindsMeasured:
                    if (cubemap.m_ImportedFrom != null)
                    {
                        if (!cubemap.ReloadImported()) return false;
                        if (!string.IsNullOrEmpty(file.Path))
                            cubemap.m_Name = System.IO.Path.GetFileNameWithoutExtension(file.Path);
                        cubemap.SetHideFlagsQuietly(Compat.AssetCloneResourcesMeasured ? HideFlags.NotEditable : HideFlags.None);
                        FinalizeUnloadWrapper(cubemap, guid, fileId, file, createWrapper: true, hideUntilReload: true);
                        return true;
                    }
                    if (!TryFindDocument(guid, fileId, file, 89, out var cubeDoc)) return false;
                    cubemap.ReadSerialized(cubeDoc.Body, file);
                    RestoreDocumentMetadata(cubemap, cubeDoc.Body, file);
                    FinalizeUnloadWrapper(cubemap, guid, fileId, file, createWrapper: true, hideUntilReload: true);
                    return true;
                case Texture2DArray array when Compat.UnloadAssetKindsMeasured:
                    if (array.m_ImportedFrom != null)
                    {
                        if (!array.ReloadImported()) return false;
                        if (!string.IsNullOrEmpty(file.Path))
                            array.m_Name = System.IO.Path.GetFileNameWithoutExtension(file.Path);
                        array.SetHideFlagsQuietly(HideFlags.None);
                        FinalizeUnloadWrapper(array, guid, fileId, file, createWrapper: true, hideUntilReload: true);
                        return true;
                    }
                    if (!TryFindDocument(guid, fileId, file, 187, out var arrDoc)) return false;
                    array.ReadSerialized(arrDoc.Body, file);
                    RestoreDocumentMetadata(array, arrDoc.Body, file);
                    FinalizeUnloadWrapper(array, guid, fileId, file, createWrapper: true, hideUntilReload: true);
                    return true;
                case Texture3D volume when Compat.UnloadAssetKindsMeasured:
                    if (volume.m_ImportedFrom != null)
                    {
                        if (!volume.ReloadImported()) return false;
                        if (!string.IsNullOrEmpty(file.Path))
                            volume.m_Name = System.IO.Path.GetFileNameWithoutExtension(file.Path);
                        volume.SetHideFlagsQuietly(HideFlags.None);
                        FinalizeUnloadWrapper(volume, guid, fileId, file, createWrapper: true, hideUntilReload: true);
                        return true;
                    }
                    if (!TryFindDocument(guid, fileId, file, 117, out var volDoc)) return false;
                    volume.ReadSerialized(volDoc.Body, file);
                    RestoreDocumentMetadata(volume, volDoc.Body, file);
                    FinalizeUnloadWrapper(volume, guid, fileId, file, createWrapper: true, hideUntilReload: true);
                    return true;
                case CubemapArray cubeArray when Compat.UnloadAssetKindsMeasured:
                    if (!TryFindDocument(guid, fileId, file, 188, out var cubeArrDoc)) return false;
                    cubeArray.ReadSerialized(cubeArrDoc.Body, file);
                    RestoreDocumentMetadata(cubeArray, cubeArrDoc.Body, file);
                    FinalizeUnloadWrapper(cubeArray, guid, fileId, file, createWrapper: true, hideUntilReload: true);
                    return true;
                case Sprite sprite when Compat.UnloadAssetKindsMeasured:
                    if (!ReloadSprite(sprite, guid, fileId, file)) return false;
                    FinalizeUnloadWrapper(sprite, guid, fileId, file, createWrapper: true, hideUntilReload: true);
                    return true;
                case Font font when Compat.UnloadAssetKindsMeasured:
                    if (!string.IsNullOrEmpty(font.m_ImportedGuid))
                    {
                        var fontName = !string.IsNullOrEmpty(file.Path)
                            ? System.IO.Path.GetFileNameWithoutExtension(file.Path) : font.m_Name;
                        if (!FontImporter.ReloadImported(font, fontName, file)) return false;
                        FinalizeUnloadWrapper(font, guid, fileId, file, createWrapper: true, hideUntilReload: true);
                        return true;
                    }
                    if (!TryFindDocument(guid, fileId, file, 128, out var fontDoc)) return false;
                    font.ReadSerialized(fontDoc.Body, file);
                    RestoreDocumentMetadata(font, fontDoc.Body, file);
                    FinalizeUnloadWrapper(font, guid, fileId, file, createWrapper: true, hideUntilReload: true);
                    return true;
                case Shader shader when Compat.UnloadAssetKindsMeasured:
                    if (!AssetImporters.ReloadShader(shader, guid)) return false;
                    FinalizeUnloadWrapper(shader, guid, fileId, file, createWrapper: true, hideUntilReload: true);
                    return true;
                case ComputeShader compute when Compat.UnloadAssetKindsMeasured:
                    var computeName = !string.IsNullOrEmpty(file.Path)
                        ? System.IO.Path.GetFileNameWithoutExtension(file.Path) : compute.m_Name;
                    if (!compute.ReloadImported(computeName)) return false;
                    FinalizeUnloadWrapper(compute, guid, fileId, file, createWrapper: true, hideUntilReload: true);
                    return true;
                case AnimationClip clip when Compat.UnloadAssetKindsMeasured:
                    if (!ReloadAnimationClip(clip, guid, fileId, file)) return false;
                    FinalizeUnloadWrapper(clip, guid, fileId, file, createWrapper: true, hideUntilReload: true);
                    return true;
                case Mesh mesh:
                    return ReloadMesh(mesh, guid, fileId, file);
                case AudioClip clip:
                    if (!clip.ReloadImported()) return false;
                    if (Compat.UnloadAssetKindsMeasured)
                    {
                        if (!string.IsNullOrEmpty(file.Path))
                            clip.m_Name = System.IO.Path.GetFileNameWithoutExtension(file.Path);
                        clip.SetHideFlagsQuietly(HideFlags.None);
                        FinalizeUnloadWrapper(clip, guid, fileId, file, createWrapper: true, hideUntilReload: true);
                    }
                    return true;
                case TextAsset text when UnloadsLazily(text):
                    if (!text.UnloadData()) return false;
                    if (Compat.AssetDbHelpersMeasured) text.Unloaded = true;
                    return true;
                default:
                    return false;
            }
        }

        static void DestroyWhileUnloading(Object asset)
        {
            var prevUnloading = s_UnloadingAsset;
            s_UnloadingAsset = asset;
            try { Object.DestroyImmediate(asset, true); }
            finally { s_UnloadingAsset = prevUnloading; }
        }

        static void FinalizeUnloadWrapper(Object target, string guid, long fileId, LoadedFile file, bool createWrapper, bool hideUntilReload)
        {
            Object current = target;
            if (createWrapper)
            {
                var wrapper = target.CreateReloadWrapper();
                SetCachedObject((guid, fileId), wrapper);
                file.Objects[fileId] = wrapper;
                if (file.MainObject == target) file.MainObject = wrapper;
                if (target is Shader oldShader && wrapper is Shader newShader)
                    Shader.ReplaceRegistered(oldShader, newShader);
                if (wrapper is Texture newTexture)
                    newTexture.OnReloadWrapperCreated();
                current = wrapper;
            }
            if (hideUntilReload) current.IsAssetUnloaded = true;
            target.NotifyEngineObjectUnloadedOrDestroyed(destroyed: false);
        }

        static bool TryFindDocument(string guid, long fileId, LoadedFile file, int expectedClassId, out YDocument document, List<YDocument> prepared = null)
        {
            document = null;
            if (file.UnknownFileIds) return false;
            List<YDocument> docs;
            try { docs = prepared ?? ReloadDocuments(guid); }
            catch (Exception) { return false; }
            if (docs == null) return false;
            foreach (var doc in docs)
                if (!doc.Stripped && doc.FileId == fileId) { document = doc; break; }
            return document != null && (expectedClassId == 0 || document.ClassId == expectedClassId);
        }

        static void RestoreDocumentMetadata(Object target, YNode body, LoadedFile file)
        {
            string name = body.Str("m_Name");
            if (string.IsNullOrEmpty(name) && target == file.MainObject && !string.IsNullOrEmpty(file.Path))
                name = System.IO.Path.GetFileNameWithoutExtension(file.Path);
            target.m_Name = name;
            target.SetHideFlagsQuietly((HideFlags)body.Int("m_ObjectHideFlags"));
        }

        static bool ReloadMaterialDocument(Material material, string guid, long fileId, LoadedFile file)
        {
            if (!TryFindDocument(guid, fileId, file, 21, out var doc)) return false;
            var saved = (Material)Activator.CreateInstance(typeof(Material), nonPublic: true);
            RestoreDocumentMetadata(saved, doc.Body, file);
            try
            {
                saved.ReadSerialized(doc.Body, file);
                EditorHooks.Current.ValidateSingleMaterial(saved);
                material.RevertTo(saved);
                return true;
            }
            catch (Exception e)
            {
                Debug.LogWarning($"Unbound: reading material '{material.m_Name}' again: {e.Message}");
                if (!saved.m_Destroyed) Object.DestroyImmediate(saved, true);
                return false;
            }
        }

        static bool ReloadSprite(Sprite sprite, string guid, long fileId, LoadedFile file)
        {
            if (file.Objects.TryGetValue(AssetImporters.Texture2DFileId, out var texObj)
                && texObj is Texture2D importedTex && importedTex.IsImported)
            {
                var texName = !string.IsNullOrEmpty(file.Path)
                    ? System.IO.Path.GetFileNameWithoutExtension(file.Path) : importedTex.m_Name;
                List<(long FileId, Sprite Sprite)> imported;
                try { imported = AssetImporters.ImportedSprites(importedTex, guid, texName); }
                catch (Exception e)
                {
                    Debug.LogWarning($"Unbound: reading sprite '{sprite.m_Name}' again: {e.Message}");
                    return false;
                }
                Sprite matched = null;
                foreach (var (id, fresh) in imported)
                    if (id == fileId) { matched = fresh; break; }
                if (matched == null)
                {
                    foreach (var (_, fresh) in imported) Object.DestroyImmediate(fresh, true);
                    return false;
                }
                using (Unbound.Runtime.Log.PlayModeStep())
                    UnityEngine.U2D.SpriteAtlasPacking.Apply(matched, guid, fileId);
                string savedName = matched.m_Name;
                var savedFlags = matched.HideFlagsNoThrow;
                SwapContent(matched, sprite);
                sprite.m_Name = savedName;
                sprite.SetHideFlagsQuietly(savedFlags);
                foreach (var (_, fresh) in imported) Object.DestroyImmediate(fresh, true);
                return true;
            }
            if (!TryFindDocument(guid, fileId, file, 213, out var doc)) return false;
            Sprite saved;
            ObjectConstruction.Loading = true;
            try { saved = (Sprite)Activator.CreateInstance(typeof(Sprite), nonPublic: true); }
            finally { ObjectConstruction.Loading = false; }
            try
            {
                saved.ReadSerialized(doc.Body, file);
                SwapContent(saved, sprite);
                RestoreDocumentMetadata(sprite, doc.Body, file);
                return true;
            }
            catch (Exception e)
            {
                Debug.LogWarning($"Unbound: reading sprite '{sprite.m_Name}' again: {e.Message}");
                return false;
            }
            finally
            {
                if (!saved.m_Destroyed) Object.DestroyImmediate(saved, true);
            }
        }

        static bool ReloadAnimationClip(AnimationClip clip, string guid, long fileId, LoadedFile file)
        {
            if (!TryFindDocument(guid, fileId, file, 74, out var doc)) return false;
            AnimationClip saved;
            ObjectConstruction.Loading = true;
            try { saved = (AnimationClip)Activator.CreateInstance(typeof(AnimationClip), nonPublic: true); }
            finally { ObjectConstruction.Loading = false; }
            int previousVersion = clip.m_Version;
            try
            {
                saved.ReadSerialized(doc.Body, file);
                SwapContent(saved, clip);
                clip.m_Version = Math.Max(previousVersion, clip.m_Version) + 1;
                RestoreDocumentMetadata(clip, doc.Body, file);
                return true;
            }
            catch (Exception e)
            {
                Debug.LogWarning($"Unbound: reading animation clip '{clip.m_Name}' again: {e.Message}");
                return false;
            }
            finally
            {
                if (!saved.m_Destroyed) Object.DestroyImmediate(saved, true);
            }
        }

        /// <summary>Re-hydrates domain sub-assets that were surgically evicted from
        /// <paramref name="file"/> across a domain reload (for example a <c>.shadergraph</c>'s
        /// metadata sub-asset) without disturbing the surviving pure-engine main object or its
        /// siblings.</summary>
        internal static void ReloadDomainEvictedSubAssets(LoadedFile file, List<YDocument> prepared = null)
        {
            if (file == null || file.DomainEvictedSubAssets == null || file.DomainEvictedSubAssets.Count == 0) return;
            if (string.IsNullOrEmpty(file.Guid) || !s_Files.TryGetValue(file.Guid, out var current) || !ReferenceEquals(current, file))
            {
                file.DomainEvictedSubAssets = null;
                return;
            }
            var missing = file.DomainEvictedSubAssets;
            file.DomainEvictedSubAssets = null;
            if (!Native.IsReady && InfoOverride == null) return;
            var (fresh, registered) = ReadFileAgain(file.Guid, suppressCallbacks: true, prepared: prepared);
            if (fresh == null) return;
            try
            {
                // Map fresh copies of surviving objects back to the live instances in `file` so
                // intra-file references from restored sub-assets never dangle into DestroyFresh.
                var kept = new Dictionary<Object, Object>(ReferenceEqualityComparer.Instance);
                foreach (var pair in fresh.Objects)
                {
                    if (missing.Contains(pair.Key) || pair.Value is null) continue;
                    if (file.Objects.TryGetValue(pair.Key, out var surviving) && surviving is not null && !surviving.m_Destroyed)
                        kept[pair.Value] = surviving;
                }
                Object RemapToSurviving(Object o) => o is not null && kept.TryGetValue(o, out var mine) ? mine : o;

                var restored = new List<Object>();
                foreach (var pair in fresh.Objects)
                {
                    if (!missing.Contains(pair.Key) || pair.Value is null) continue;
                    file.Objects[pair.Key] = pair.Value;
                    if (fresh.SourceObjects != null && fresh.SourceObjects.Contains(pair.Value))
                        (file.SourceObjects ??= new HashSet<Object>(ReferenceEqualityComparer.Instance)).Add(pair.Value);
                    RegisterObject(file.Guid, pair.Key, pair.Value);
                    registered[(file.Guid, pair.Key)] = pair.Value;
                    restored.Add(pair.Value);
                }
                if (kept.Count > 0)
                {
                    for (int i = 0; i < restored.Count; i++)
                        RemapReferences(restored[i], RemapToSurviving);
                }
                RecordFileRoles(file);
                if (restored.Count > 0)
                    EditorHooks.Current.RunAssetLoadCallbacks(restored, () =>
                    {
                        foreach (var obj in restored)
                            if (obj is ScriptableObject so && !so.m_Destroyed)
                            {
                                ScriptMessages.Validate(so);
                                if (!so.m_Destroyed) so.RunCreationCallbacks();
                            }
                    });
            }
            finally
            {
                foreach (var o in fresh.Objects.Values)
                    if (o is Shader s && !registered.ContainsValue(o)) Shader.Unregister(s);
                DestroyFresh(fresh, registered);
            }
        }

        /// <summary>Reloads a single individually-unloaded object (e.g. a ScriptableObject in a
        /// shared asset file) from its document without touching live siblings.</summary>
        internal static Object ReloadUnloadedObject(LoadedFile file, long fileId, List<YDocument> prepared = null)
        {
            if (file == null || file.UnloadedObjects == null || !file.UnloadedObjects.ContainsKey(fileId))
                return file != null && file.Objects.TryGetValue(fileId, out var existing) ? existing : null;
            if (!TryFindDocument(file.Guid, fileId, file, 0, out var doc, prepared)) return null;
            Object obj;
            using (ObjectRegistry.AsAssets())
                obj = ObjectGraphBuilder.CreateAsset(doc, file.Guid, ObjectGraphBuilder.Kind.Asset);
            if ((object)obj == null) return null;
            obj.IsPersistentAsset = true;
            obj.m_InNativeFile = true;
            file.UnloadedObjects.Remove(fileId);
            file.Objects[fileId] = obj;
            if (file.MainFileId == fileId) file.MainObject = obj;
            if (string.IsNullOrEmpty(obj.m_Name) && ReferenceEquals(obj, file.MainObject)
                && !string.IsNullOrEmpty(file.Path) && !EditorHooks.Current.IsDefaultAsset(obj))
                obj.m_Name = System.IO.Path.GetFileNameWithoutExtension(file.Path);
            RegisterObject(file.Guid, fileId, obj);
            ObjectGraphBuilder.ReadAsset(obj, doc, file);
            RecordFileRoles(file);
            if (obj is ScriptableObject so)
            {
                EditorHooks.Current.RunAssetLoadCallbacks(new[] { obj }, () =>
                {
                    ScriptMessages.Validate(so);
                    if (!so.m_Destroyed) so.RunCreationCallbacks();
                });
            }
            return obj;
        }

        /// <summary>A mesh built from a document of its file (a model's mesh, a mesh asset) takes
        /// that document's data again. Its siblings are not read: a mesh references none.</summary>
        static bool ReloadMesh(Mesh mesh, string guid, long fileId, LoadedFile file)
        {
            if (file.UnknownFileIds) return false;
            YDocument document = null;
            try
            {
                foreach (var doc in ReloadDocuments(guid))
                    if (doc.FileId == fileId && !doc.Stripped) { document = doc; break; }
            }
            catch (Exception e)
            {
                Debug.LogWarning($"Unbound: reading mesh '{mesh.m_Name}' again: {e.Message}");
                return false;
            }
            if (document == null || !typeof(Mesh).IsAssignableFrom(EngineTypes.ForClassId(document.ClassId, document.TypeName, warn: false))) return false;
            var saved = new Mesh { m_Name = document.Body.Str("m_Name") };
            try
            {
                saved.ReadSerialized(document.Body, file);
                mesh.RevertTo(saved);
            }
            finally
            {
                Object.DestroyImmediate(saved);
            }
            return true;
        }

        /// <summary>
        /// Resources.UnloadUnusedAssets (Scripting API 6000.0): walks the live Unity object graph
        /// (active scenes, DontDestroyOnLoad objects, runtime objects, DontUnloadUnusedAsset objects,
        /// readable static fields, and <see cref="Reachability.EngineRoots"/>). Lazy text assets
        /// free their bytes in place so they reload on next access. All other unreached clean
        /// persistent assets (textures, meshes, materials, sprites, fonts, audio clips, animation
        /// clips, compute shaders, ScriptableObjects, etc.) are verified unreachable across the
        /// entire managed heap via a weak-reference GC probe before eviction, so assets held by
        /// initialized static caches, generic singletons, or live script frames are never broken
        /// while genuinely unreferenced assets have their native GPU/audio handles released and are
        /// removed from <see cref="Resources.FindObjectsOfTypeAll"/> until loaded again.
        /// Keeps built-in/system assets, shaders, in-flight imports, dirty Editor assets, and
        /// objects flagged <see cref="HideFlags.DontUnloadUnusedAsset"/>.
        /// </summary>
        internal static int UnloadUnused()
        {
            var detached = DetachUnreachedCandidates(out int unloaded);
            if (detached == null || detached.Count == 0)
                return unloaded;

            Resources.RunUnloadGcCollect();
            return unloaded + FinalizeDetached(detached, compactRegistry: true);
        }

        internal static int FinalizeDetached(List<DetachedUnusedEntry> detached, bool compactRegistry)
        {
            if (detached == null || detached.Count == 0)
                return 0;

            int unloaded = 0;
            Dictionary<string, (LoadedFile File, List<(long FileId, Type Type, bool WasMain)> Dead)> affected = null;
            for (int i = 0; i < detached.Count; i++)
            {
                var entry = detached[i];
                if (entry.Weak.TryGetTarget(out var stillHeld))
                {
                    // Still referenced somewhere on the managed heap (for example a static
                    // field initializer, generic singleton, closure, or active stack frame):
                    // restore into the asset tables untouched so live references never break.
                    SetCachedObject((entry.Guid, entry.FileId), stillHeld);
                    entry.File.Objects[entry.FileId] = stillHeld;
                    if (entry.WasMain) entry.File.MainObject = stillHeld;
                    if (entry.WasInSourceObjects)
                        (entry.File.SourceObjects ??= new HashSet<Object>(ReferenceEqualityComparer.Instance)).Add(stillHeld);
                    continue;
                }

                try
                {
                    entry.ReleaseNative?.Invoke();
                }
                catch (Exception e)
                {
                    Debug.LogWarning($"Unbound: Resources.UnloadUnusedAssets releasing native resources for '{entry.Name}' ({entry.Type.Name}): {e.Message}");
                }

                unloaded++;
                affected ??= new Dictionary<string, (LoadedFile, List<(long, Type, bool)>)>(StringComparer.OrdinalIgnoreCase);
                if (!affected.TryGetValue(entry.Guid, out var info))
                    affected[entry.Guid] = info = (entry.File, new List<(long, Type, bool)>());
                info.Dead.Add((entry.FileId, entry.Type, entry.WasMain));
            }

            if (affected != null)
            {
                foreach (var (guid, (file, dead)) in affected)
                {
                    if (file.Objects.Count == 0)
                    {
                        UnityEngine.U2D.SpriteAtlasPacking.ClearSpriteReferences(guid);
                        s_Files.Remove(guid);
                    }
                    else
                    {
                        for (int i = 0; i < dead.Count; i++)
                        {
                            var (fileId, type, wasMain) = dead[i];
                            if (wasMain)
                            {
                                file.MainFileId = fileId;
                                file.MainObject = null;
                            }
                            (file.UnloadedObjects ??= new Dictionary<long, Type>())[fileId] = type;
                        }
                    }
                }
                if (compactRegistry)
                    ObjectRegistry.Compact();
            }

            return unloaded;
        }

        internal struct DetachedUnusedEntry
        {
            internal string Guid;
            internal long FileId;
            internal LoadedFile File;
            internal Type Type;
            internal string Name;
            internal bool WasMain;
            internal bool WasInSourceObjects;
            internal WeakReference<Object> Weak;
            internal Action ReleaseNative;
        }

        internal static bool CollectUnloadCandidates(
            out List<(string Guid, long FileId, Object Asset)> candidates,
            out HashSet<Object> candidateSet)
        {
            candidates = null;
            candidateSet = null;
            foreach (var pair in s_Objects)
            {
                var obj = pair.Value;
                if (!IsUnloadUnusedCandidate(pair.Key.Item1, obj)) continue;
                candidateSet ??= new HashSet<Object>(ReferenceEqualityComparer.Instance);
                if (candidateSet.Add(obj))
                    (candidates ??= new List<(string, long, Object)>()).Add((pair.Key.Item1, pair.Key.Item2, obj));
            }
            return candidates != null;
        }

        [System.Runtime.CompilerServices.MethodImpl(System.Runtime.CompilerServices.MethodImplOptions.NoInlining)]
        static List<DetachedUnusedEntry> DetachUnreachedCandidates(out int lazyUnloaded)
        {
            lazyUnloaded = 0;
            if (!CollectUnloadCandidates(out var candidates, out var candidateSet))
                return null;
            var reached = Reachability.Walk();
            return DetachCandidates(candidates, candidateSet, reached, out lazyUnloaded);
        }

        internal static List<DetachedUnusedEntry> DetachCandidates(
            List<(string Guid, long FileId, Object Asset)> candidates,
            HashSet<Object> candidateSet,
            HashSet<object> reached,
            out int lazyUnloaded)
        {
            lazyUnloaded = 0;
            if (candidates == null) return null;

            List<DetachedUnusedEntry> detached = null;
            Dictionary<string, List<(long FileId, Object Asset)>> byGuid = null;
            for (int i = 0; i < candidates.Count; i++)
            {
                var c = candidates[i];
                if (c.Asset.m_Destroyed || reached.Contains(c.Asset)) continue;

                // Fast path for single-object files (the vast majority of assets): avoid allocating
                // per-GUID grouping lists and dictionaries.
                if (c.Asset is TextAsset singleText && UnloadsLazily(singleText))
                {
                    if (!s_Files.TryGetValue(c.Guid, out var textFile) || textFile == null || textFile.Objects.Count <= 1)
                    {
                        try
                        {
                            if (singleText.UnloadUnused()) lazyUnloaded++;
                        }
                        catch (Exception e)
                        {
                            Debug.LogWarning($"Unbound: Resources.UnloadUnusedAssets could not unload '{singleText.m_Name}' ({singleText.GetType().Name}): {e.Message}");
                        }
                        continue;
                    }
                }
                else if (s_Files.TryGetValue(c.Guid, out var singleFile)
                    && singleFile != null
                    && singleFile.Objects.Count == 1
                    && singleFile.Objects.TryGetValue(c.FileId, out var sole)
                    && ReferenceEquals(sole, c.Asset))
                {
                    bool wasMain = ReferenceEquals(singleFile.MainObject, c.Asset);
                    bool wasInSource = singleFile.SourceObjects != null && singleFile.SourceObjects.Remove(c.Asset);
                    if (wasMain)
                    {
                        singleFile.MainFileId = c.FileId;
                        singleFile.MainObject = null;
                    }
                    singleFile.Objects.Remove(c.FileId);
                    RemoveCachedObject((c.Guid, c.FileId));
                    (detached ??= new List<DetachedUnusedEntry>(16)).Add(new DetachedUnusedEntry
                    {
                        Guid = c.Guid,
                        FileId = c.FileId,
                        File = singleFile,
                        Type = c.Asset.GetType(),
                        Name = c.Asset.m_Name ?? "",
                        WasMain = wasMain,
                        WasInSourceObjects = wasInSource,
                        Weak = new WeakReference<Object>(c.Asset),
                        ReleaseNative = c.Asset.CreateDetachedNativeReleaser(),
                    });
                    continue;
                }

                byGuid ??= new Dictionary<string, List<(long, Object)>>(StringComparer.OrdinalIgnoreCase);
                if (!byGuid.TryGetValue(c.Guid, out var list))
                    byGuid[c.Guid] = list = new List<(long, Object)>();
                list.Add((c.FileId, c.Asset));
            }
            if (byGuid == null) return detached;

            foreach (var (guid, list) in byGuid)
            {
                if (list.Count == 1 && list[0].Asset is TextAsset singleText && UnloadsLazily(singleText))
                {
                    try
                    {
                        if (singleText.UnloadUnused()) lazyUnloaded++;
                    }
                    catch (Exception e)
                    {
                        Debug.LogWarning($"Unbound: Resources.UnloadUnusedAssets could not unload '{singleText.m_Name}' ({singleText.GetType().Name}): {e.Message}");
                    }
                    continue;
                }

                if (!s_Files.TryGetValue(guid, out var file) || file == null) continue;

                // O(1) per sibling check using candidateSet and reached.
                bool wholeFile = true;
                foreach (var entry in file.Objects)
                {
                    var sibling = entry.Value;
                    if (sibling is null || sibling.m_Destroyed) continue;
                    if (!candidateSet.Contains(sibling) || reached.Contains(sibling))
                    {
                        wholeFile = false;
                        break;
                    }
                }

                for (int i = 0; i < list.Count; i++)
                {
                    var (fileId, asset) = list[i];
                    if (asset.m_Destroyed) continue;
                    if (asset is TextAsset lazyText && UnloadsLazily(lazyText))
                    {
                        try
                        {
                            if (lazyText.UnloadUnused()) lazyUnloaded++;
                        }
                        catch (Exception e)
                        {
                            Debug.LogWarning($"Unbound: Resources.UnloadUnusedAssets could not unload '{lazyText.m_Name}' (TextAsset): {e.Message}");
                        }
                        continue;
                    }
                    if (!wholeFile && (!asset.m_InNativeFile || file.UnknownFileIds)) continue;

                    bool wasMain = ReferenceEquals(file.MainObject, asset);
                    bool wasInSource = file.SourceObjects != null && file.SourceObjects.Remove(asset);
                    if (wasMain)
                    {
                        file.MainFileId = fileId;
                        file.MainObject = null;
                    }
                    file.Objects.Remove(fileId);
                    RemoveCachedObject((guid, fileId));
                    (detached ??= new List<DetachedUnusedEntry>()).Add(new DetachedUnusedEntry
                    {
                        Guid = guid,
                        FileId = fileId,
                        File = file,
                        Type = asset.GetType(),
                        Name = asset.m_Name ?? "",
                        WasMain = wasMain,
                        WasInSourceObjects = wasInSource,
                        Weak = new WeakReference<Object>(asset),
                        ReleaseNative = asset.CreateDetachedNativeReleaser(),
                    });
                }
            }
            return detached;
        }

        static bool IsUnloadUnusedCandidate(string guid, Object obj)
        {
            if (obj is null || obj.m_Destroyed || !obj.IsPersistentAsset) return false;
            if (obj.IsAssetUnloaded || (obj is TextAsset ta && ta.Unloaded)) return false;
            if ((obj.HideFlagsNoThrow & HideFlags.DontUnloadUnusedAsset) != 0) return false;
            if (string.IsNullOrEmpty(guid) || guid.StartsWith("0000000000000000", StringComparison.Ordinal)) return false;
            if (Importing(guid)) return false;
            if (obj is GameObject || obj is Component || obj is AssetBundle || obj is Shader) return false;
            if (obj is UnityEngine.Rendering.GraphicsSettings || obj is UnityEngine.QualitySettings) return false;
            if (EditorHooks.Current.IsEditorSettingsOrPersistentSystemAsset(obj)) return false;
            if (obj is TextAsset text && !UnloadsLazily(text)) return false;
            if (EditorHooks.Current.IsDirty(obj)) return false;
            return true;
        }

        /// <summary>An imported text file's TextAsset (a package's PackageManifest too), whose
        /// bytes are read again at their next use; not a MonoScript or another TextAsset class
        /// (unloading those is not covered).</summary>
        static bool UnloadsLazily(TextAsset text) =>
            text.GetType() == typeof(TextAsset) || EditorHooks.Current.IsPackageManifest(text);

        /// <summary>An asset obtained again is loaded again (an unloaded asset is listed once more).</summary>
        internal static Object Reloaded(Object asset)
        {
            if (asset is TextAsset text) text.Unloaded = false;
            if (asset is not null && asset.IsAssetUnloaded) asset.IsAssetUnloaded = false;
            return asset;
        }
    }
}
