using System;
using System.Collections.Generic;
using UnityEngine;
using Object = UnityEngine.Object;

namespace Unbound.Runtime
{
    internal static partial class AssetDatabaseRuntime
    {
        /// <summary>A new copy of one object of a file, read from it again; the loaded file and its
        /// objects stay what they are. The copy's other objects are destroyed.</summary>
        static Object ReadAgain(string guid, long fileId)
        {
            var (fresh, objects) = ReadFileAgain(guid);
            if (fresh == null) return null;
            fresh.Objects.TryGetValue(fileId, out var copy);
            foreach (var o in fresh.Objects.Values)
                if (!ReferenceEquals(o, copy) && !objects.ContainsValue(o)) Object.DestroyImmediate(o, true);
            return copy;
        }

        /// <summary>An asset whose file changed imported again with its loaded objects kept, as the
        /// Editor reimports it (matches the Unity 6000.0.71f1 Editor, tests/projects/scenesave
        /// refresh-changes: a text file, a YAML asset, an image and a material a scene object uses
        /// changed on disk, an image's importer setting changed in its .meta; each object loaded before is alive with the new
        /// content and the asset loads as it, of the same instance id). A game script's object
        /// takes the new serialized values (its references to the file's other objects pointing at
        /// the kept ones), a text asset the new bytes, a material its file's values (as when it is
        /// unloaded), an imported or generated 2D texture the new import under
        /// its renderer handle (so materials that bind it draw the new texels), a sprite the new
        /// import's geometry and settings, a UI Toolkit document (VisualTreeAsset) the new document
        /// tree (refresh-changes document.*: a clone made after shows the new content; elements
        /// cloned before keep theirs, unmeasured). An asset imported again unchanged by ImportAsset
        /// takes its new import so too (matches the Unity 6000.0.71f1 Editor,
        /// tests/projects/importselfload kept.*: a sprite, its texture and a ScriptedImporter's
        /// generated texture keep their instance ids, the generated one takes the new size). The
        /// import runs the asset's preprocessors again (Scripting API 6000.0,
        /// AssetPostprocessor.OnPreprocessTexture: called before the texture importer runs). An asset with
        /// objects of other kinds (a material variant among them), or whose new import has other
        /// objects, keeps its loaded objects
        /// as they are, with a warning: not measured. Nothing loaded: the next load reads the file.
        /// Returns true when the loaded objects took the new import in place, false when not loaded
        /// or refused.
        /// </summary>
        internal static bool ReimportInPlace(string guid, bool changed = true)
        {
            BumpPrefabAssetRevision();
            if (!s_Files.TryGetValue(guid, out var loaded) || loaded == null)
            {
                Invalidate(guid);
                return false;
            }
            ImportedInSession(guid);
            EditorHooks.Current.ForgetAssetPreprocessed(loaded.Path);
            // A loaded imported 2D (or layered) texture: the new import (its texels, what its
            // postprocessors set) is made under its renderer handle, which materials and sprites bind.
            var texture = ImportedTextureOf(loaded);
            var layeredTexture = texture == null ? ImportedLayeredTextureOf(loaded) : null;
            var sharedTexture = (Texture)texture ?? layeredTexture;
            if (sharedTexture != null) s_ReimportTextureHandles[guid] = sharedTexture.m_NativeHandle;
            LoadedFile fresh;
            Dictionary<(string, long), Object> registered;
            InvalidateInfo(guid, loaded.Path);
            UnityEngine.U2D.SpriteAtlasPacking.ClearSpriteReferences(guid);
            EditorHooks.Current.InvalidateCachesForReimport(guid, invalidateArtifactCache: true);
            try
            {
                (fresh, registered) = ReadFileAgain(guid);
            }
            finally { s_ReimportTextureHandles.Remove(guid); }
            var kept = new Dictionary<Object, Object>(ReferenceEqualityComparer.Instance);
            List<(long Key, Sprite Sprite)> addedSprites = null;
            List<(long Key, Sprite Sprite)> removedSprites = null;
            List<(long Key, Object Obj)> restoredEvicted = null;
            bool allowSpriteDiff = Compat.ImporterReimportMeasured && texture != null;
            var evictedSubAssets = loaded.DomainEvictedSubAssets;
            string refused = fresh == null ? "its file no longer imports" : null;
            // A failed import may have uploaded into the texture's handle: the texture takes what its
            // file imports to again, without postprocessors (said).
            if (fresh == null && sharedTexture != null)
            {
                sharedTexture.IncrementUpdateCount();
                bool reloaded = sharedTexture switch
                {
                    Texture2D t2d => t2d.ReloadImported(),
                    Texture2DArray arr => arr.ReloadImported(),
                    Texture3D vol => vol.ReloadImported(),
                    _ => false,
                };
                if (reloaded) refused += " (its texture takes the file's import again, without its postprocessors)";
            }
            if (fresh != null)
            {
                foreach (var pair in loaded.Objects)
                {
                    var old = pair.Value;
                    if (old == null || old.m_Destroyed) continue;
                    fresh.Objects.TryGetValue(pair.Key, out var copy);
                    if (copy == null && allowSpriteDiff && old is Sprite oldSprite && oldSprite.m_AtlasBinding == null)
                    {
                        (removedSprites ??= new List<(long, Sprite)>()).Add((pair.Key, oldSprite));
                        continue;
                    }
                    if (InPlaceRefusal(old, copy) is string why) refused ??= why;
                    else kept[copy] = old;
                }
                foreach (var pair in fresh.Objects)
                {
                    if (loaded.Objects.ContainsKey(pair.Key)) continue;
                    if (evictedSubAssets != null && evictedSubAssets.Contains(pair.Key) && pair.Value is not null)
                        (restoredEvicted ??= new List<(long, Object)>()).Add((pair.Key, pair.Value));
                    else if (allowSpriteDiff && pair.Value is Sprite newSprite && newSprite.m_AtlasBinding == null)
                        (addedSprites ??= new List<(long, Sprite)>()).Add((pair.Key, newSprite));
                    else
                        refused ??= "its new import has objects the loaded one has not";
                }
            }
            if (refused != null)
            {
                // The new import is in the texture's renderer handle already: the texture takes it.
                string shared = sharedTexture != null && fresh != null ? TakeSharedTexture(sharedTexture, fresh) : null;
                Debug.LogWarning($"Unbound: {loaded.Path} was imported again; its loaded objects keep their old content{shared}: {refused}");
                if (fresh != null) DestroyFresh(fresh, registered);
                return false;
            }
            TakeInPlace(kept, loaded.Path, changed);
            Object Kept(Object o) => o is not null && kept.TryGetValue(o, out var mine) ? mine : o;
            if (restoredEvicted != null)
            {
                foreach (var (key, freshObj) in restoredEvicted)
                {
                    RemapReferences(freshObj, Kept);
                    loaded.Objects[key] = freshObj;
                    if (fresh.SourceObjects != null && fresh.SourceObjects.Contains(freshObj))
                        (loaded.SourceObjects ??= new HashSet<Object>(ReferenceEqualityComparer.Instance)).Add(freshObj);
                    RegisterObject(guid, key, freshObj);
                    registered[(guid, key)] = freshObj;
                }
                RecordFileRoles(loaded);
            }
            loaded.DomainEvictedSubAssets = null;
            if (addedSprites != null || removedSprites != null)
            {
                var removedIds = new List<long>();
                if (removedSprites != null)
                {
                    foreach (var (key, _) in removedSprites)
                    {
                        loaded.Objects.Remove(key);
                        removedIds.Add(key);
                    }
                }
                if (addedSprites != null)
                {
                    foreach (var (key, freshSprite) in addedSprites)
                    {
                        RemapReferences(freshSprite, Kept);
                        loaded.Objects[key] = freshSprite;
                        registered[(guid, key)] = freshSprite;
                    }
                }
                RefreshObjects(loaded, removedIds);
                if (removedSprites != null)
                {
                    foreach (var (_, oldSprite) in removedSprites)
                        if (oldSprite != null && !oldSprite.m_Destroyed) Object.DestroyImmediate(oldSprite, true);
                }
            }
            DestroyFresh(fresh, registered);
            return true;
        }

        /// <summary>Reimports a loaded model asset in place, preserving surviving GameObject,
        /// Component, Mesh, Material, and sub-asset identities and instance IDs while updating
        /// geometry, hierarchy, and import settings (matches Unity 6000.0.71f1,
        /// tests/projects/importerreimport mdl.*).</summary>
        internal static void ReimportModelInPlace(string guid)
        {
            if (!s_Files.TryGetValue(guid, out var loaded) || loaded == null)
            {
                Invalidate(guid);
                if (Native.IsReady) LoadFile(guid);
                return;
            }
            loaded.DomainEvictedSubAssets = null;
            ImportedInSession(guid);
            EditorHooks.Current.ForgetAssetPreprocessed(loaded.Path);
            var (fresh, registered) = ReadFileAgain(guid);
            if (fresh == null
                || loaded.MainObject is not GameObject oldRoot || oldRoot == null || oldRoot.m_Destroyed
                || fresh.MainObject is not GameObject freshRoot || freshRoot == null || freshRoot.m_Destroyed
                || oldRoot.m_Transform == null || freshRoot.m_Transform == null
                || oldRoot.m_Transform.GetType() != freshRoot.m_Transform.GetType())
            {
                if (fresh != null) DestroyFresh(fresh, registered);
                Invalidate(guid);
                if (Native.IsReady) LoadFile(guid);
                return;
            }
            try
            {
                var map = new Dictionary<Object, Object>(ReferenceEqualityComparer.Instance);
                foreach (var pair in fresh.Objects)
                {
                    var freshObj = pair.Value;
                    if (freshObj == null || freshObj.m_Destroyed) continue;
                    if (loaded.Objects.TryGetValue(pair.Key, out var oldObj)
                        && oldObj != null && !oldObj.m_Destroyed
                        && oldObj.GetType() == freshObj.GetType())
                    {
                        if (freshObj is GameObject fgo && oldObj is GameObject ogo
                            && (fgo.m_Transform == null || ogo.m_Transform == null || fgo.m_Transform.GetType() != ogo.m_Transform.GetType()))
                            continue;
                        map[freshObj] = oldObj;
                    }
                }
                map[freshRoot] = oldRoot;
                map[freshRoot.m_Transform] = oldRoot.m_Transform;
                var drop = new List<Object>();
                foreach (var pair in map)
                {
                    if (pair.Key is Component fc && pair.Value is Component oc)
                    {
                        if (fc.m_GameObject == null || !map.TryGetValue(fc.m_GameObject, out var mappedGo)
                            || !ReferenceEquals(mappedGo, oc.m_GameObject))
                            drop.Add(pair.Key);
                    }
                }
                foreach (var k in drop) map.Remove(k);

                // Update mapped non-hierarchy sub-assets in place and adopt newly created sub-assets.
                List<Object> swappedSubAssets = null;
                foreach (var pair in fresh.Objects)
                {
                    var freshObj = pair.Value;
                    if (freshObj == null || freshObj.m_Destroyed || freshObj is GameObject || freshObj is Component) continue;
                    if (map.TryGetValue(freshObj, out var oldObj))
                    {
                        oldObj.m_Name = freshObj.m_Name;
                        if (oldObj is Mesh oldMesh && freshObj is Mesh freshMesh)
                        {
                            using (EditorHooks.BeginSuppressSetterDirty())
                                oldMesh.RevertTo(freshMesh);
                        }
                        else if (oldObj is Material oldMat && freshObj is Material freshMat)
                        {
                            oldMat.RevertTo(freshMat, destroySaved: false);
                        }
                        else
                        {
                            SwapContent(freshObj, oldObj);
                            (swappedSubAssets ??= new List<Object>()).Add(oldObj);
                        }
                        oldObj.SetHideFlagsQuietly(freshObj.HideFlagsNoThrow);
                    }
                    else
                    {
                        map[freshObj] = freshObj;
                        registered[(guid, pair.Key)] = freshObj;
                    }
                }

                // Sync the model's GameObject and Component hierarchy in place, remapping references to kept objects.
                using (PrefabRecordTiming.QuietScope.Begin())
                using (EditorHooks.BeginSuppressSetterDirty())
                    EditorHooks.Current.SyncPrefabContents(freshRoot, oldRoot, map);

                Object Kept(Object o) => o != null && map.TryGetValue(o, out var mine) ? mine : o;
                if (swappedSubAssets != null)
                    for (int i = 0; i < swappedSubAssets.Count; i++)
                        RemapReferences(swappedSubAssets[i], Kept);

                foreach (var pair in map)
                    if (pair.Key != null && pair.Value != null && !pair.Value.m_Destroyed)
                        pair.Value.SetHideFlagsQuietly(pair.Key.HideFlagsNoThrow);
                loaded.PostprocessAnswer = fresh.PostprocessAnswer;

                var oldSnapshot = new List<(long Id, Object Obj)>(loaded.Objects.Count);
                foreach (var pair in loaded.Objects) oldSnapshot.Add((pair.Key, pair.Value));

                loaded.Objects.Clear();
                foreach (var pair in fresh.Objects)
                {
                    if (pair.Value is not null && map.TryGetValue(pair.Value, out var target)
                        && target is not null && !target.m_Destroyed)
                    {
                        loaded.Objects[pair.Key] = target;
                    }
                }
                var removedIds = new List<long>();
                var removedSubAssets = new List<Object>();
                foreach (var (id, oldObj) in oldSnapshot)
                {
                    if (!loaded.Objects.ContainsKey(id))
                    {
                        removedIds.Add(id);
                        if (oldObj != null && !oldObj.m_Destroyed && oldObj is not GameObject && oldObj is not Component)
                            removedSubAssets.Add(oldObj);
                    }
                }
                RefreshObjects(loaded, removedIds);
                for (int i = 0; i < removedSubAssets.Count; i++)
                    if (!removedSubAssets[i].m_Destroyed) Object.DestroyImmediate(removedSubAssets[i], true);
                foreach (var o in loaded.Objects.Values)
                    if (o != null && !o.m_Destroyed) EditorHooks.Current.ClearDirty(o);
            }
            finally
            {
                DestroyFresh(fresh, registered);
            }
        }

        /// <summary>Whether a non-hierarchy sub-asset of a <c>ScriptedImporter</c> can take a new
        /// import's content in place without losing object identity.</summary>
        static bool CanScriptedObjectTakeInPlace(Object oldObj, Object freshObj) =>
            InPlaceRefusal(oldObj, freshObj) == null
            || oldObj is Mesh
            || oldObj is AnimationClip;

        /// <summary>Reimports a loaded <c>ScriptedImporter</c> asset in place, running its
        /// preprocessors, importer, and postprocessors again. Surviving objects (including
        /// generated <see cref="GameObject"/> prefab hierarchies, <see cref="Texture2D"/>,
        /// <see cref="Sprite"/>, <see cref="AnimationClip"/>, <see cref="Mesh"/>,
        /// <see cref="Material"/>, <see cref="TextAsset"/>, and game script objects) keep their
        /// identities and instance IDs; newly generated or injected sub-assets and complex editor
        /// objects (such as animator controllers) are adopted cleanly with references remapped to
        /// kept objects, and removed or replaced objects are destroyed without leaking.</summary>
        internal static bool ReimportScriptedInPlace(string guid, bool changed = true)
        {
            BumpPrefabAssetRevision();
            if (!s_Files.TryGetValue(guid, out var loaded) || loaded == null)
            {
                Invalidate(guid);
                return false;
            }
            loaded.DomainEvictedSubAssets = null;
            ImportedInSession(guid);
            EditorHooks.Current.ForgetAssetPreprocessed(loaded.Path);
            var sharedTexture = (Texture)ImportedTextureOf(loaded) ?? ImportedLayeredTextureOf(loaded);
            if (sharedTexture != null) s_ReimportTextureHandles[guid] = sharedTexture.m_NativeHandle;
            InvalidateInfo(guid, loaded.Path);
            UnityEngine.U2D.SpriteAtlasPacking.ClearSpriteReferences(guid);
            EditorHooks.Current.InvalidateCachesForReimport(guid, invalidateArtifactCache: true);
            LoadedFile fresh;
            Dictionary<(string, long), Object> registered;
            try { (fresh, registered) = ReadFileAgain(guid); }
            finally { s_ReimportTextureHandles.Remove(guid); }
            if (fresh == null)
            {
                Debug.LogWarning($"Unbound: {loaded.Path} was imported again; its loaded objects keep their old content: its file no longer imports");
                return false;
            }
            try
            {
                var map = new Dictionary<Object, Object>(ReferenceEqualityComparer.Instance);
                foreach (var pair in fresh.Objects)
                {
                    var freshObj = pair.Value;
                    if (freshObj == null || freshObj.m_Destroyed) continue;
                    if (!loaded.Objects.TryGetValue(pair.Key, out var oldObj)
                        || oldObj == null || oldObj.m_Destroyed
                        || oldObj.GetType() != freshObj.GetType())
                        continue;
                    if (freshObj is GameObject fgo && oldObj is GameObject ogo)
                    {
                        if (fgo.m_Transform == null || ogo.m_Transform == null
                            || fgo.m_Transform.GetType() != ogo.m_Transform.GetType())
                            continue;
                        map[freshObj] = oldObj;
                    }
                    else if (freshObj is Component)
                    {
                        map[freshObj] = oldObj;
                    }
                    else if (CanScriptedObjectTakeInPlace(oldObj, freshObj))
                    {
                        map[freshObj] = oldObj;
                    }
                }

                // Keep a GameObject mapping only when its hierarchy root also maps to the same root.
                List<Object> drop = null;
                foreach (var pair in map)
                {
                    if (pair.Key is GameObject fg && pair.Value is GameObject og)
                    {
                        var fRoot = fg.transform.root.gameObject;
                        var oRoot = og.transform.root.gameObject;
                        if (!map.TryGetValue(fRoot, out var mappedRoot) || !ReferenceEquals(mappedRoot, oRoot))
                            (drop ??= new List<Object>()).Add(pair.Key);
                    }
                }
                if (drop != null)
                {
                    for (int i = 0; i < drop.Count; i++) map.Remove(drop[i]);
                    drop.Clear();
                }

                // Keep a Component mapping only when its owning GameObject maps to the old component's GameObject.
                foreach (var pair in map)
                {
                    if (pair.Key is Component fc && pair.Value is Component oc)
                    {
                        if (fc.m_GameObject == null || !map.TryGetValue(fc.m_GameObject, out var mappedGo)
                            || !ReferenceEquals(mappedGo, oc.m_GameObject))
                            (drop ??= new List<Object>()).Add(pair.Key);
                    }
                }
                if (drop != null)
                    for (int i = 0; i < drop.Count; i++) map.Remove(drop[i]);

                // Identify matched root GameObjects to sync in place and adopt all unmatched objects.
                List<(GameObject FreshRoot, GameObject OldRoot)> matchedRoots = null;
                foreach (var pair in fresh.Objects)
                {
                    if (pair.Value is GameObject fgo && !fgo.m_Destroyed && fgo.transform.parent == null
                        && map.TryGetValue(fgo, out var mapped) && mapped is GameObject ogo && !ogo.m_Destroyed
                        && ogo.transform.parent == null)
                    {
                        (matchedRoots ??= new List<(GameObject, GameObject)>()).Add((fgo, ogo));
                    }
                }

                List<Object> adopted = null;
                List<(long FileId, Object Obj)> adoptedEntries = null;
                foreach (var pair in fresh.Objects)
                {
                    var freshObj = pair.Value;
                    if (freshObj == null || freshObj.m_Destroyed) continue;
                    if (freshObj is GameObject || freshObj is Component)
                    {
                        var fRoot = freshObj is GameObject g ? g.transform.root.gameObject : ((Component)freshObj).m_GameObject?.transform.root.gameObject;
                        if (fRoot != null && map.TryGetValue(fRoot, out var mappedRoot) && !ReferenceEquals(mappedRoot, fRoot))
                            continue;
                        map[freshObj] = freshObj;
                        (adoptedEntries ??= new List<(long, Object)>()).Add((pair.Key, freshObj));
                        if (freshObj is Component) (adopted ??= new List<Object>()).Add(freshObj);
                    }
                    else if (!map.ContainsKey(freshObj))
                    {
                        map[freshObj] = freshObj;
                        (adoptedEntries ??= new List<(long, Object)>()).Add((pair.Key, freshObj));
                        (adopted ??= new List<Object>()).Add(freshObj);
                    }
                }

                // Sync matched GameObject hierarchies in place (two-pass across all roots so cross-root
                // references to newly added children/components resolve against the complete map).
                if (matchedRoots != null)
                {
                    using (PrefabRecordTiming.QuietScope.Begin())
                    using (EditorHooks.BeginSuppressSetterDirty())
                        EditorHooks.Current.SyncPrefabContentsBatch(matchedRoots, map);
                }

                Object Kept(Object o) => o != null && map.TryGetValue(o, out var mine) ? mine : o;
                var copier = new SerializedCopier(Kept);

                // Update mapped non-hierarchy sub-assets in place.
                foreach (var pair in fresh.Objects)
                {
                    var freshObj = pair.Value;
                    if (freshObj == null || freshObj.m_Destroyed || freshObj is GameObject || freshObj is Component) continue;
                    if (!map.TryGetValue(freshObj, out var oldObj) || ReferenceEquals(oldObj, freshObj)) continue;

                    oldObj.m_Name = freshObj.m_Name;
                    if (oldObj.GetType() == typeof(UnityEngine.UIElements.VisualTreeAsset))
                    {
                        Unbound.UIElements.UxmlImporter.Adopt((UnityEngine.UIElements.VisualTreeAsset)oldObj, (UnityEngine.UIElements.VisualTreeAsset)freshObj, loaded.Path, changed);
                    }
                    else if (Compat.UiToolkitScriptedImportersMeasured
                        && (oldObj.GetType() == typeof(UnityEngine.UIElements.StyleSheet) || oldObj.GetType() == typeof(UnityEngine.UIElements.ThemeStyleSheet)))
                    {
                        Unbound.UIElements.UssImporter.Adopt((UnityEngine.UIElements.StyleSheet)oldObj, (UnityEngine.UIElements.StyleSheet)freshObj, loaded.Path, changed);
                    }
                    else if (oldObj is ScriptableObject)
                    {
                        copier.CopyScriptObject(freshObj, oldObj);
                    }
                    else if (oldObj is Mesh oldMesh && freshObj is Mesh freshMesh)
                    {
                        using (EditorHooks.BeginSuppressSetterDirty())
                            oldMesh.RevertTo(freshMesh);
                    }
                    else if (oldObj is Material oldMat && freshObj is Material freshMat)
                    {
                        oldMat.RevertTo(freshMat, destroySaved: false);
                        oldMat.RemapObjectReferences(Kept);
                    }
                    else if (oldObj is Texture2D oldTex && freshObj is Texture2D freshTex)
                    {
                        oldTex.IncrementUpdateCount();
                        if (oldTex.TakeImport(freshTex) is string why)
                            Debug.LogWarning($"Unbound: {loaded.Path} was imported again; its texture '{oldTex.name}' {why}");
                        oldTex.alphaIsTransparency = freshTex.alphaIsTransparency;
                    }
                    else if (Compat.AssetPostprocessorParityMeasured && oldObj is Texture2DArray oldArr && freshObj is Texture2DArray freshArr)
                    {
                        oldArr.IncrementUpdateCount();
                        if (oldArr.TakeImport(freshArr) is string why)
                            Debug.LogWarning($"Unbound: {loaded.Path} was imported again; its texture '{oldArr.name}' {why}");
                    }
                    else if (Compat.AssetPostprocessorParityMeasured && oldObj is Texture3D oldVol && freshObj is Texture3D freshVol)
                    {
                        oldVol.IncrementUpdateCount();
                        if (oldVol.TakeImport(freshVol) is string why)
                            Debug.LogWarning($"Unbound: {loaded.Path} was imported again; its texture '{oldVol.name}' {why}");
                    }
                    else if (Compat.ImporterReimportMeasured && oldObj is Shader oldShader && freshObj is Shader freshShader)
                    {
                        oldShader.TakeImport(freshShader);
                    }
                    else if (Compat.ImporterReimportMeasured && oldObj is ComputeShader oldCompute && freshObj is ComputeShader freshCompute)
                    {
                        oldCompute.TakeImport(freshCompute);
                    }
                    else if (oldObj is AnimationClip oldClip && freshObj is AnimationClip freshClip)
                    {
                        int nextVersion = Math.Max(oldClip.m_Version, freshClip.m_Version) + 1;
                        int nextEventsVersion = Math.Max(oldClip.m_EventsVersion, freshClip.m_EventsVersion) + 1;
                        SwapContent(freshClip, oldClip);
                        RemapReferences(oldClip, Kept);
                        oldClip.FinishInPlaceSwap(nextVersion, nextEventsVersion);
                    }
                    else
                    {
                        SwapContent(freshObj, oldObj);
                        RemapReferences(oldObj, Kept);
                    }
                    oldObj.SetHideFlagsQuietly(freshObj.HideFlagsNoThrow);
                }

                // Remap references inside adopted fresh objects (e.g. AnimatorController -> kept AnimationClips,
                // newly added Sprites -> kept Texture2D, newly adopted GameObject components -> kept sub-assets).
                if (adopted != null)
                    for (int i = 0; i < adopted.Count; i++)
                        RemapReferences(adopted[i], Kept);

                foreach (var pair in map)
                    if (pair.Key != null && pair.Value != null && !pair.Value.m_Destroyed)
                        pair.Value.SetHideFlagsQuietly(pair.Key.HideFlagsNoThrow);

                loaded.MainObject = fresh.MainObject != null && map.TryGetValue(fresh.MainObject, out var keptMain)
                    ? keptMain
                    : fresh.MainObject;
                loaded.MainFileId = fresh.MainFileId;
                loaded.PostprocessAnswer = fresh.PostprocessAnswer;
                loaded.UnloadedObjects = null;
                if (fresh.SourceObjects != null)
                {
                    var remappedSources = new HashSet<Object>(ReferenceEqualityComparer.Instance);
                    foreach (var src in fresh.SourceObjects)
                    {
                        var target = src != null && map.TryGetValue(src, out var mappedSrc) ? mappedSrc : src;
                        if (target != null && !target.m_Destroyed) remappedSources.Add(target);
                    }
                    loaded.SourceObjects = remappedSources;
                }
                else
                {
                    loaded.SourceObjects = null;
                }

                var oldSnapshot = new List<(long Id, Object Obj)>(loaded.Objects.Count);
                foreach (var pair in loaded.Objects) oldSnapshot.Add((pair.Key, pair.Value));

                loaded.Objects.Clear();
                foreach (var pair in fresh.Objects)
                {
                    if (pair.Value is not null && map.TryGetValue(pair.Value, out var target)
                        && target is not null && !target.m_Destroyed)
                    {
                        loaded.Objects[pair.Key] = target;
                        if (loaded.MainFileId == 0 && ReferenceEquals(target, loaded.MainObject))
                            loaded.MainFileId = pair.Key;
                    }
                }

                var removedIds = new List<long>();
                var removedObjects = new List<Object>();
                foreach (var (id, oldObj) in oldSnapshot)
                {
                    bool hasId = loaded.Objects.TryGetValue(id, out var current);
                    if (!hasId) removedIds.Add(id);
                    if (oldObj == null || oldObj.m_Destroyed || (hasId && ReferenceEquals(current, oldObj))) continue;
                    if (oldObj is GameObject oldGo)
                    {
                        if (oldGo.transform.parent == null) removedObjects.Add(oldGo);
                    }
                    else if (oldObj is not Component)
                    {
                        removedObjects.Add(oldObj);
                    }
                }
                RefreshObjects(loaded, removedIds);
                if (adoptedEntries != null)
                    for (int i = 0; i < adoptedEntries.Count; i++)
                        registered[(guid, adoptedEntries[i].FileId)] = adoptedEntries[i].Obj;
                for (int i = 0; i < removedObjects.Count; i++)
                    if (!removedObjects[i].m_Destroyed) Object.DestroyImmediate(removedObjects[i], true);
                foreach (var o in loaded.Objects.Values)
                    if (o != null && !o.m_Destroyed) EditorHooks.Current.ClearDirty(o);
                return true;
            }
            finally
            {
                DestroyFresh(fresh, registered);
            }
        }

        /// <summary>The renderer handle an import of the asset's texture file makes its texture
        /// under: the loaded texture's when the asset is read again in place, else a new one.</summary>
        internal static ulong TextureImportHandle(string guid) =>
            guid != null && s_ReimportTextureHandles.TryGetValue(guid, out var handle) ? handle : RenderHandles.Next();

        /// <summary>Whether <paramref name="handle"/> is a loaded texture's, lent to the asset's
        /// import (<see cref="TextureImportHandle"/>): an import that fails gives it back.</summary>
        internal static bool LentTextureHandle(string guid, ulong handle) =>
            guid != null && s_ReimportTextureHandles.TryGetValue(guid, out var lent) && lent == handle;

        /// <summary>The loaded 2D texture an asset's texture file made (its main texture object,
        /// alive, under a renderer handle), or null.</summary>
        static Texture2D ImportedTextureOf(LoadedFile loaded) =>
            loaded.Objects.TryGetValue(AssetImporters.Texture2DFileId, out var o) && o is Texture2D t && !t.m_Destroyed
                && t.m_NativeHandle != 0 && t.IsImported && !t.IsGenerated ? t : null;

        /// <summary>The loaded imported <see cref="Texture2DArray"/> or <see cref="Texture3D"/>
        /// of a texture file (alive, under a renderer handle), or null.</summary>
        static Texture ImportedLayeredTextureOf(LoadedFile loaded)
        {
            if (!Compat.AssetPostprocessorParityMeasured) return null;
            if (loaded.Objects.TryGetValue(AssetImporters.Texture2DArrayFileId, out var a) && a is Texture2DArray arr
                && !arr.m_Destroyed && arr.m_NativeHandle != 0 && arr.IsImported)
                return arr;
            if (loaded.Objects.TryGetValue(AssetImporters.Texture3DFileId, out var v) && v is Texture3D vol
                && !vol.m_Destroyed && vol.m_NativeHandle != 0 && vol.IsImported)
                return vol;
            return null;
        }

        /// <summary>Replaces a model's <see cref="AnimationClip"/> sub-assets from its current
        /// native import (after <c>OnPreprocessAnimation</c> changed its clip settings), and
        /// refreshes any Legacy <see cref="Animation"/> component on the root so its clip
        /// references point to the reloaded clips.</summary>
        internal static void ReloadModelClips(LoadedFile file)
        {
            if (file == null || string.IsNullOrEmpty(file.Guid) || !Native.IsReady) return;
            List<YDocument> documents;
            try { documents = Native.LoadDocuments("raw:" + file.Guid); }
            catch (Exception e)
            {
                Debug.LogWarning($"Unbound: reloading clips of {file.Path}: {e.Message}");
                return;
            }
            var oldIds = new List<long>();
            var oldClips = new List<AnimationClip>();
            foreach (var pair in file.Objects)
                if (pair.Value is AnimationClip clip)
                {
                    oldIds.Add(pair.Key);
                    oldClips.Add(clip);
                }
            foreach (var id in oldIds)
            {
                file.Objects.Remove(id);
                RemoveCachedObject((file.Guid, id));
            }
            foreach (var clip in oldClips)
                if (!clip.m_Destroyed) Object.DestroyImmediate(clip, true);
            YDocument legacyAnimDoc = null;
            foreach (var doc in documents)
            {
                if (doc.ClassId == 111)
                {
                    legacyAnimDoc ??= doc;
                    continue;
                }
                if (doc.ClassId != 74) continue;
                AnimationClip clip;
                using (ObjectRegistry.AsAssets())
                {
                    ObjectConstruction.Loading = true;
                    try { clip = (AnimationClip)Activator.CreateInstance(typeof(AnimationClip), nonPublic: true); }
                    finally { ObjectConstruction.Loading = false; }
                    clip.IsPersistentAsset = true;
                    clip.ReadSerialized(doc.Body, file);
                    RestoreDocumentMetadata(clip, doc.Body, file);
                }
                file.Objects[doc.FileId] = clip;
                RegisterObject(file.Guid, doc.FileId, clip);
            }
            if (legacyAnimDoc != null && file.MainObject is GameObject root && root.GetComponent<Animation>() is Animation anim)
                anim.ReadSerialized(legacyAnimDoc.Body, file);
            RecordFileRoles(file);
        }

        /// <summary>A refused reimport whose new import was made under the loaded texture's handle:
        /// the texture takes it (its renderer data is the new import's already); an object of
        /// another type in its place leaves the handle to it. What to add to the warning.</summary>
        static string TakeSharedTexture(Texture texture, LoadedFile fresh)
        {
            if (texture is Texture2D t2d
                && fresh.Objects.TryGetValue(AssetImporters.Texture2DFileId, out var copy2d)
                && copy2d is Texture2D fresh2d && fresh2d.m_NativeHandle == t2d.m_NativeHandle)
            {
                t2d.IncrementUpdateCount();
                t2d.TakeImport(fresh2d);
                return " (its texture takes the new import)";
            }
            if (texture is Texture2DArray arr
                && fresh.Objects.TryGetValue(AssetImporters.Texture2DArrayFileId, out var copyArr)
                && copyArr is Texture2DArray freshArr && freshArr.m_NativeHandle == arr.m_NativeHandle)
            {
                arr.IncrementUpdateCount();
                arr.TakeImport(freshArr);
                return " (its texture takes the new import)";
            }
            if (texture is Texture3D vol
                && fresh.Objects.TryGetValue(AssetImporters.Texture3DFileId, out var copyVol)
                && copyVol is Texture3D freshVol && freshVol.m_NativeHandle == vol.m_NativeHandle)
            {
                vol.IncrementUpdateCount();
                vol.TakeImport(freshVol);
                return " (its texture takes the new import)";
            }
            foreach (var o in fresh.Objects.Values)
                if (o is Texture other && other.m_NativeHandle == texture.m_NativeHandle)
                {
                    other.m_NativeHandle = 0;
                    return $" (its texture's renderer data is the new import's {other.GetType().Name})";
                }
            return null;
        }

        /// <summary>Each loaded object takes its new import's copy (<paramref name="kept"/>: copy to
        /// loaded object); references to the copies become references to the loaded objects.
        /// <paramref name="changed"/>: the file changed on disk (an unchanged one imports to what its
        /// loaded objects hold, so nothing shown from them is stale).</summary>
        internal static void TakeInPlace(Dictionary<Object, Object> kept, string path, bool changed = true)
        {
            Object Kept(Object o) => o != null && kept.TryGetValue(o, out var mine) ? mine : o;
            var copier = new SerializedCopier(Kept);
            foreach (var pair in kept)
            {
                // A UI Toolkit document's tree is state its serialized values do not hold: the
                // loaded document takes the new import's (clones made after show the new content).
                if (pair.Value.GetType() == typeof(UnityEngine.UIElements.VisualTreeAsset))
                    Unbound.UIElements.UxmlImporter.Adopt((UnityEngine.UIElements.VisualTreeAsset)pair.Value, (UnityEngine.UIElements.VisualTreeAsset)pair.Key, path, changed);
                else if (Compat.UiToolkitScriptedImportersMeasured
                    && (pair.Value.GetType() == typeof(UnityEngine.UIElements.StyleSheet) || pair.Value.GetType() == typeof(UnityEngine.UIElements.ThemeStyleSheet)))
                    Unbound.UIElements.UssImporter.Adopt((UnityEngine.UIElements.StyleSheet)pair.Value, (UnityEngine.UIElements.StyleSheet)pair.Key, path, changed);
                else if (pair.Value is ScriptableObject) copier.CopyScriptObject(pair.Key, pair.Value);
                // As a material unloaded reads its file again (it draws the new values).
                else if (pair.Value is Material material) material.RevertTo((Material)pair.Key);
                else if (pair.Value is Texture2D texture)
                {
                    // Counted as updated once, then the import's count is the one it now has.
                    texture.IncrementUpdateCount();
                    if (texture.TakeImport((Texture2D)pair.Key) is string why)
                        Debug.LogWarning($"Unbound: {path} was imported again; its texture '{texture.name}' {why}");
                }
                else if (Compat.AssetPostprocessorParityMeasured && pair.Value is Texture2DArray array)
                {
                    array.IncrementUpdateCount();
                    if (array.TakeImport((Texture2DArray)pair.Key) is string why)
                        Debug.LogWarning($"Unbound: {path} was imported again; its texture '{array.name}' {why}");
                }
                else if (Compat.AssetPostprocessorParityMeasured && pair.Value is Texture3D volume)
                {
                    volume.IncrementUpdateCount();
                    if (volume.TakeImport((Texture3D)pair.Key) is string why)
                        Debug.LogWarning($"Unbound: {path} was imported again; its texture '{volume.name}' {why}");
                }
                else if (Compat.ImporterReimportMeasured && pair.Value is Shader shader)
                {
                    shader.TakeImport((Shader)pair.Key);
                }
                else if (Compat.ImporterReimportMeasured && pair.Value is ComputeShader compute)
                {
                    compute.TakeImport((ComputeShader)pair.Key);
                }
                else if (pair.Value is AnimationClip oldClip && pair.Key is AnimationClip freshClip)
                {
                    int nextVersion = Math.Max(oldClip.m_Version, freshClip.m_Version) + 1;
                    int nextEventsVersion = Math.Max(oldClip.m_EventsVersion, freshClip.m_EventsVersion) + 1;
                    SwapContent(freshClip, oldClip);
                    RemapReferences(oldClip, Kept);
                    oldClip.FinishInPlaceSwap(nextVersion, nextEventsVersion);
                }
                else
                {
                    SwapContent(pair.Key, pair.Value);
                    // A sprite's texture is the kept one, not the new import's (destroyed next).
                    RemapReferences(pair.Value, Kept);
                }
            }
        }

        /// <summary>Why the asset's loaded objects cannot take a new import in place (a kind
        /// <see cref="TakesContentInPlace"/> does not take, a material variant or a sprite in an
        /// atlas), before it is read again; null when they can or nothing is loaded.</summary>
        internal static string LoadedRefusal(string guid)
        {
            if (!s_Files.TryGetValue(guid, out var loaded) || loaded == null) return null;
            foreach (var old in loaded.Objects.Values)
                if (old != null && !old.m_Destroyed && InPlaceRefusal(old, old) is string why) return why;
            return null;
        }

        /// <summary>The fields below Object of <paramref name="obj"/> (including any
        /// <see cref="ISharedAssetState"/> container, material bindings, animation curves,
        /// renderer materials, animator graphs, and serialized script collections) that hold an
        /// object <paramref name="map"/> replaces, given its replacement.</summary>
        static void RemapReferences(Object obj, Func<Object, Object> map)
        {
            RemapObjectFields(obj, map, typeof(Object));
            if (obj is AnimationClip clip) clip.RemapObjectReferences(map);
            else if (obj is Sprite sprite) sprite.RemapSecondaryTextures(map);
            else if (obj is Renderer renderer) renderer.RemapMaterialReferences(map);
            else if (obj is Material material) material.RemapObjectReferences(map);
            else if (obj is Animation anim) anim.RemapClipReferences(map);
            else if (obj is AnimatorOverrideController aoc) aoc.RemapOverrideReferences(map);
            else if (obj is MonoBehaviour || obj is ScriptableObject) RemapScriptFields(obj, obj.GetType(), map, 0);
            EditorHooks.Current.RemapEditorObjectReferences(obj, map);
        }

        static void RemapScriptFields(object target, Type type, Func<Object, Object> map, int depth)
        {
            if (target == null || depth > 10) return;
            foreach (var member in SerializationRules.Members(type))
            {
                if (member.Shape == Shape.UnityObject)
                {
                    if (member.Field.GetValue(target) is Object val && val != null)
                    {
                        var mapped = map(val);
                        if (!ReferenceEquals(mapped, val)) member.Field.SetValue(target, mapped);
                    }
                }
                else if (member.Shape == Shape.Array || member.Shape == Shape.List)
                {
                    if (member.Field.GetValue(target) is not System.Collections.IList list) continue;
                    if (member.ElementShape == Shape.UnityObject)
                    {
                        for (int i = 0; i < list.Count; i++)
                        {
                            if (list[i] is Object el && el != null)
                            {
                                var mapped = map(el);
                                if (!ReferenceEquals(mapped, el)) list[i] = mapped;
                            }
                        }
                    }
                    else if (SerializationRules.IsComposite(member.ElementShape))
                    {
                        for (int i = 0; i < list.Count; i++)
                        {
                            var item = list[i];
                            if (item == null) continue;
                            RemapScriptFields(item, item.GetType(), map, depth + 1);
                            if (member.ElementType.IsValueType) list[i] = item;
                        }
                    }
                }
                else if (SerializationRules.IsComposite(member.Shape))
                {
                    var child = member.Field.GetValue(target);
                    if (child == null) continue;
                    RemapScriptFields(child, child.GetType(), map, depth + 1);
                    if (member.Field.FieldType.IsValueType) member.Field.SetValue(target, child);
                }
            }
        }

        static void RemapObjectFields(object target, Func<Object, Object> map, Type stopAt)
        {
            for (var type = target.GetType(); type != null && type != stopAt; type = type.BaseType)
                foreach (var field in type.GetFields(System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.Public
                    | System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.DeclaredOnly))
                {
                    if (typeof(ISharedAssetState).IsAssignableFrom(field.FieldType))
                    {
                        var state = field.GetValue(target);
                        if (state != null) RemapObjectFields(state, map, typeof(object));
                        continue;
                    }
                    if (field.IsInitOnly || !typeof(Object).IsAssignableFrom(field.FieldType)) continue;
                    var value = (Object)field.GetValue(target);
                    var mapped = map(value);
                    if (!ReferenceEquals(mapped, value)) field.SetValue(target, mapped);
                }
        }

        /// <summary>Why a loaded object cannot take its new import's copy in place, or null: not
        /// in the new import (or of another type), a kind not measured, or a material variant or a
        /// material with locked properties, whose variant state the file sets (unmeasured: the
        /// value copy would keep the old parent and overrides).</summary>
        internal static string InPlaceRefusal(Object old, Object copy)
        {
            if (copy == null || copy.GetType() != old.GetType()) return $"its {old.GetType().Name} '{old.name}' is not in its new import";
            if (!TakesContentInPlace(old))
                return $"Unbound takes a new import into loaded objects only for text assets, materials, imported 2D textures, their sprites, UI Toolkit documents and style sheets, and game scripts' objects, not a {old.GetType().Name}";
            if (old is Material a && copy is Material b && (a.isVariant || b.isVariant || a.HasLockedProperties || b.HasLockedProperties))
                return $"its material '{old.name}' is a material variant or has locked properties";
            // Bound to a packed atlas's page in Play mode: not measured.
            if ((old is Sprite s && s.m_AtlasBinding != null) || (copy is Sprite t && t.m_AtlasBinding != null))
                return $"its sprite '{old.name}' is packed in a sprite atlas";
            return null;
        }

        /// <summary>Whether a loaded object takes a new import's content in place (measured kinds:
        /// a game script's object as a YAML asset holds it, a text asset, a material, an imported or
        /// generated 2D texture and its sprites, a UI Toolkit document or style sheet, a
        /// DefaultAsset, which holds nothing).
        /// The engine's other script objects (panel settings, ...) build state the serialized
        /// values do not hold: not kept (unmeasured).</summary>
        internal static bool TakesContentInPlace(Object o) =>
            (o is ScriptableObject && o.GetType().Assembly != typeof(Object).Assembly && o.GetType().Assembly != EditorHooks.Current.EditorAssembly)
            || o.GetType() == typeof(UnityEngine.UIElements.VisualTreeAsset)
            || (Compat.UiToolkitScriptedImportersMeasured && (o.GetType() == typeof(UnityEngine.UIElements.StyleSheet) || o.GetType() == typeof(UnityEngine.UIElements.ThemeStyleSheet)))
            || (o is TextAsset && !EditorHooks.Current.IsMonoScript(o))
            || o.GetType() == typeof(Material)
            || o.GetType() == typeof(Texture2D) && ((Texture2D)o).IsImported
            || (Compat.AssetPostprocessorParityMeasured && ((o is Texture2DArray arr && arr.IsImported) || (o is Texture3D vol && vol.IsImported)))
            || o.GetType() == typeof(Sprite)
            || EditorHooks.Current.IsDefaultAsset(o)
            || (Compat.ImporterReimportMeasured && (o.GetType() == typeof(Shader) || o.GetType() == typeof(ComputeShader)));

        /// <summary>The fields below Object of <paramref name="kept"/> (and the fields of any
        /// <see cref="ISharedAssetState"/> containers, swapped in place so alias wrappers stay
        /// synchronized) traded between a new import's copy and the loaded object; the copy,
        /// destroyed next, takes the old one.</summary>
        internal static void SwapContent(Object copy, Object kept)
        {
            for (var type = kept.GetType(); type != null && type != typeof(Object); type = type.BaseType)
                foreach (var field in type.GetFields(System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.Public
                    | System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.DeclaredOnly))
                {
                    var keptValue = field.GetValue(kept);
                    var copyValue = field.GetValue(copy);
                    if (keptValue is ISharedAssetState && copyValue is ISharedAssetState && keptValue.GetType() == copyValue.GetType())
                    {
                        SwapStateFields(copyValue, keptValue);
                        continue;
                    }
                    if (field.IsInitOnly) continue;
                    field.SetValue(kept, copyValue);
                    field.SetValue(copy, keptValue);
                }
        }

        static void SwapStateFields(object copy, object kept)
        {
            for (var type = kept.GetType(); type != null && type != typeof(object); type = type.BaseType)
                foreach (var field in type.GetFields(System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.Public
                    | System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.DeclaredOnly))
                {
                    if (field.IsInitOnly) continue;
                    var value = field.GetValue(kept);
                    field.SetValue(kept, field.GetValue(copy));
                    field.SetValue(copy, value);
                }
        }

        /// <summary>The new import's own objects destroyed (not the asset's registered ones).</summary>
        internal static void DestroyFresh(LoadedFile fresh, Dictionary<(string, long), Object> registered)
        {
            foreach (var o in fresh.Objects.Values)
                if (o != null && !o.m_Destroyed && !registered.ContainsValue(o)) Object.DestroyImmediate(o, true);
        }

        /// <summary>The file read again as a new import whose objects are not the asset's (the
        /// loaded file and its registered objects, also returned, stay registered). When
        /// <paramref name="suppressCallbacks"/> is true, load-time validation, <c>OnValidate</c>,
        /// and <see cref="FileRead"/> are skipped on the temporary copy.</summary>
        internal static (LoadedFile Fresh, Dictionary<(string, long), Object> Registered) ReadFileAgain(string guid, bool suppressCallbacks = false, List<YDocument> prepared = null)
        {
            var loaded = s_Files[guid];
            var objects = new Dictionary<(string, long), Object>();
            foreach (var pair in s_Objects) if (string.Equals(pair.Key.Item1, guid, StringComparison.OrdinalIgnoreCase)) objects[pair.Key] = pair.Value;
            s_Files.Remove(guid);
            bool addedReadingAgain = !string.IsNullOrEmpty(guid) && s_ReadingAgainGuids.Add(guid);
            using var _ = suppressCallbacks ? SuppressLoadCallbacksScope(guid) : null;
            try { return (LoadFile(guid, prepared), objects); }
            finally
            {
                if (addedReadingAgain) s_ReadingAgainGuids.Remove(guid);
                s_Files[guid] = loaded;
                var added = new List<(string, long)>();
                foreach (var key in s_Objects.Keys)
                    if (string.Equals(key.Item1, guid, StringComparison.OrdinalIgnoreCase) && !objects.ContainsKey(key))
                        added.Add(key);
                foreach (var key in added) RemoveCachedObject(key);
                foreach (var pair in objects) SetCachedObject(pair.Key, pair.Value);
            }
        }

        internal static IDisposable SuppressLoadCallbacksScope(string guid)
        {
            bool added = !string.IsNullOrEmpty(guid) && s_SuppressLoadCallbackGuids.Add(guid);
            return new CallbackScope(added ? guid : null);
        }

        sealed class CallbackScope : IDisposable
        {
            readonly string m_Guid;
            internal CallbackScope(string guid) => m_Guid = guid;
            public void Dispose() { if (m_Guid != null) s_SuppressLoadCallbackGuids.Remove(m_Guid); }
        }

        static bool IsReadingAgain(string guid) => !string.IsNullOrEmpty(guid) && s_ReadingAgainGuids.Contains(guid);
        static bool IsSuppressingLoadCallbacks(string guid) => !string.IsNullOrEmpty(guid) && s_SuppressLoadCallbackGuids.Contains(guid);

        internal static bool IsUnloading(Object obj) => ReferenceEquals(obj, s_UnloadingAsset);
    }
}
