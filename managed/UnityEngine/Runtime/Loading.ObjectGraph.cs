using System;
using System.Collections.Generic;
using UnityEngine;
using Object = UnityEngine.Object;

namespace Unbound.Runtime
{
    /// <summary>Builds objects from the documents of a scene, prefab or asset file.</summary>
    internal static class ObjectGraphBuilder
    {
        internal enum Kind
        {
            Scene,
            PrefabAsset,
            Asset,
            /// <summary>A serialized file of an AssetBundle: its GameObjects are prefab assets, its
            /// scripts its MonoScripts, its shaders the project's of their names.</summary>
            Bundle,
        }

        /// <param name="created">Called once every object exists, before any data is read: assets
        /// referencing each other in a cycle resolve to these objects, filled in afterwards.</param>
        internal static LoadedFile Build(
            List<YDocument> documents,
            string path,
            string guid,
            Kind kind,
            SceneData scene,
            Action<LoadedFile> created = null,
            bool deferScriptableCallbacks = false,
            LoadedFile targetFile = null,
            Dictionary<long, Object> existingObjects = null)
        {
            var file = targetFile ?? new LoadedFile { Path = path, Guid = guid };
            file.Path = path;
            file.Guid = guid;
            int docCount = documents.Count;
            HashSet<long> prunedControllerDocs = ProjectInfo.IsStandalonePlayer && kind == Kind.Asset && docCount > 1
                ? FindOrphanedControllerDocuments(documents, guid)
                : null;
            if (file.Objects.Count == 0 && docCount > 4) file.Objects.EnsureCapacity(docCount);
            var gameObjects = new Dictionary<long, (GameObject Go, YDocument Doc)>(docCount > 16 ? docCount / 4 : 0);
            var components = new List<(Component Component, YDocument Doc)>(docCount > 16 ? docCount / 2 : 0);
            var assets = new List<(Object Asset, YDocument Doc)>();
            bool isAsset = kind != Kind.Scene;
            bool hasFlareLayer = false;
            bool hasAnimator = false;
            bool hasRigidbody = false;
            YDocument sceneRoots = null;
            Dictionary<long, Type> deleted = null;
            Dictionary<long, List<long>> orderedComponents = null;
            // A built bundle keeps no prefab instances; nor do the scenes Play mode loads, whose
            // objects are plain objects (measured: tests/projects/editorcallbacks).
            var instances = kind == Kind.Bundle || kind == Kind.Scene && Application.IsPlayingRuntime ? null : PrefabLinks.Instances(documents, isAsset);

            // Editor Play mode copies a scene's prefab instances (negative runtime ids made after
            // the file's own objects); built standalone players bake prefab instances into the
            // scene with positive file instance ids after scene-own objects (measured on Unity
            // 6000.0.71f1). The lists below keep document order whatever the order objects are made in.
            HashSet<YDocument> copies = null;
            var creation = kind == Kind.Scene && Application.IsPlayingRuntime && Compat.SceneFileInstanceIdsMeasured
                ? CreationOrder(documents, out copies) : documents;
            if (ProjectInfo.IsStandalonePlayer) copies = null;
            using (isAsset || Compat.SceneFileInstanceIdsMeasured ? ObjectRegistry.AsAssets() : default)
            {
                // GameObjects first: components attach to them.
                foreach (var doc in creation)
                {
                    if (doc.Stripped || doc.ClassId != EngineTypes.GameObjectId) continue;
                    var body = doc.Body;
                    using var ids = copies != null && copies.Contains(doc) ? ObjectRegistry.AsRuntime() : (ObjectRegistry.AssetIdScope?)null;
                    GameObject go;
                    if (existingObjects != null && existingObjects.TryGetValue(doc.FileId, out var existingObj) && existingObj is GameObject existingGo)
                    {
                        go = HydrateExistingGameObject(existingGo, body, kind, scene, instances);
                    }
                    else
                    {
                        go = ReadGameObject(body, kind, scene, instances);
                    }
                    gameObjects[doc.FileId] = (go, doc);
                    file.Objects[doc.FileId] = go;
                }

                HashSet<long> dropped = null;
                if (Compat.ComponentFactoryEligibilityMeasured)
                    (dropped, orderedComponents) = ResolveAddedComponentConflicts(documents, gameObjects, guid, kind);

                foreach (var doc in creation)
                {
                    if (doc.Stripped || doc.ClassId == EngineTypes.GameObjectId) continue;
                    if (prunedControllerDocs != null && prunedControllerDocs.Contains(doc.FileId)) continue;
                    ClassCoverage.Note(doc, path);
                    if (doc.ClassId == EngineTypes.PrefabInstanceId) continue;
                    if (doc.ClassId == 1660057539) { sceneRoots = doc; continue; } // SceneRoots
                    if (SceneSettings.IsSettingsClass(doc.ClassId)) continue;
                    // A bundle's own objects: its AssetBundle object, the scripts and preload data.
                    if (doc.ClassId == 142 || doc.ClassId == 115 || doc.ClassId == 150) continue;
                    var body = doc.Body;
                    if (doc.ClassId == 48 && kind == Kind.Bundle)
                    {
                        // A built shader: the project's (or Unity's) shader of its name.
                        var shader = Shader.Find(body.Str("m_Name"));
                        if (shader == null) Debug.LogWarning($"Unbound: the AssetBundle shader '{body.Str("m_Name")}' is not one Unbound has the source of; its materials draw with the error shader.");
                        file.Objects[doc.FileId] = shader != null ? shader : Shader.Find("Hidden/InternalErrorShader");
                        continue;
                    }
                    if (doc.ClassId == 1120 && kind == Kind.Asset && !string.IsNullOrEmpty(guid))
                    {
                        var lda = EditorHooks.Current.GetLightingDataAsset(new ObjectRef(doc.FileId, guid, 2));
                        if (lda != null)
                        {
                            file.Objects[doc.FileId] = lda;
                            assets.Add((lda, doc));
                        }
                        continue;
                    }
                    var header = ReadComponentHeader(body, instances);
                    var owner = header.Owner;
                    if (!owner.IsNull)
                    {
                        if (!gameObjects.TryGetValue(owner.FileId, out var entry)) continue;
                        if (dropped != null && dropped.Contains(doc.FileId))
                        {
                            if (header.Link?.Instance != null && header.Link.SourceFileId != 0)
                                (header.Link.Instance.ConflictDroppedSources ??= new HashSet<(GameObject, long)>())
                                    .Add((entry.Go, header.Link.SourceFileId));
                            continue;
                        }
                        var type = ComponentTypeOf(doc, guid, kind);
                        if (type == null)
                        {
                            if (doc.ClassId == EngineTypes.MonoBehaviourId)
                                entry.Go.m_MissingScriptCount++;
                            continue;
                        }
                        if (kind == Kind.Scene && Application.IsPlayingRuntime && DisabledModules.Contains(type))
                        {
                            (deleted ??= new Dictionary<long, Type>())[doc.FileId] = type;
                            continue;
                        }
                        Component c;
                        try
                        {
                            using var ids = copies != null && copies.Contains(doc) ? ObjectRegistry.AsRuntime() : (ObjectRegistry.AssetIdScope?)null;
                            c = ComponentFactory.Create(type, entry.Go, deserializing: true);
                        }
                        catch (Exception e)
                        {
                            Debug.LogException(e);
                            continue;
                        }
                        c.IsPersistentAsset = isAsset;
                        if (header.Link != null) PrefabLinks.Set(c, header.Link);
                        if (c is Transform t) entry.Go.m_Transform = t;
                        else if (c is FlareLayer) hasFlareLayer = true;
                        else if (c is Animator) hasAnimator = true;
                        else if (c is Rigidbody) hasRigidbody = true;
                        file.Objects[doc.FileId] = c;
                        if (kind == Kind.Scene)
                        {
                            long prefabId = body.Ref("m_PrefabInstance").FileId;
                            if (prefabId != 0)
                            {
                                long sourceId = body.Ref("m_CorrespondingSourceObject").FileId;
                                if (sourceId != 0 && doc.FileId != ((sourceId ^ prefabId) & long.MaxValue))
                                    (file.PrefabSourceObjects ??= new Dictionary<(long, long), Object>())[(prefabId, sourceId)] = c;
                            }
                        }
                        components.Add((c, doc));
                        continue;
                    }
                    if (existingObjects != null && existingObjects.TryGetValue(doc.FileId, out var existingAsset) && existingAsset is not null)
                    {
                        file.Objects[doc.FileId] = existingAsset;
                        continue;
                    }
                    Object asset;
                    using (copies != null && copies.Contains(doc) ? ObjectRegistry.AsRuntime() : (ObjectRegistry.AssetIdScope?)null)
                        asset = CreateAsset(doc, guid, kind);
                    if ((object)asset == null) continue;
                    asset.IsPersistentAsset = isAsset;
                    file.Objects[doc.FileId] = asset;
                    assets.Add((asset, doc));
                }
            }
            if (!ReferenceEquals(creation, documents)) RestoreDocumentOrder(documents, gameObjects, components, assets);

            // Components of disabled modules, reported in the order each GameObject lists them.
            if (deleted != null && deleted.Count != 0)
            {
                foreach (var (_, doc) in gameObjects.Values)
                {
                    if (doc.Body.Get("m_Component") is { Kind: YKind.Seq, Items: var compItems })
                    {
                        for (int i = 0; i < compItems.Length; i++)
                        {
                            var reference = compItems[i].Ref("component");
                            if (deleted.Remove(reference.FileId, out var type)) LogDeleted(type);
                        }
                    }
                }
                foreach (var type in deleted.Values) LogDeleted(type);
            }

            // Component order as each GameObject lists it, the Transform first.
            foreach (var (ownerId, (go, doc)) in gameObjects)
            {
                if (orderedComponents != null && orderedComponents.TryGetValue(ownerId, out var resolvedOrder))
                {
                    for (int i = 0; i < resolvedOrder.Count; i++)
                        if (file.Objects.TryGetValue(resolvedOrder[i], out var o) && o is Component c && ReferenceEquals(c.m_GameObject, go))
                            go.m_Components.Add(c);
                }
                else if (doc.Body.Get("m_Component") is { Kind: YKind.Seq, Items: var compItems })
                {
                    for (int i = 0; i < compItems.Length; i++)
                    {
                        var compRef = compItems[i].Ref("component");
                        if (!compRef.IsNull && file.Objects.TryGetValue(compRef.FileId, out var o) && o is Component c && ReferenceEquals(c.m_GameObject, go))
                            go.m_Components.Add(c);
                    }
                }
            }
            // Components the list does not name (added by prefab overrides) keep document order.
            for (int i = 0; i < components.Count; i++)
            {
                var c = components[i].Component;
                var ownerGo = c.m_GameObject;
                if (ownerGo != null && !IdentityLists.Contains(ownerGo.m_Components, c))
                    ownerGo.m_Components.Add(c);
            }
            foreach (var (_, (go, _)) in gameObjects)
            {
                if (go.m_Transform == null)
                {
                    go.AddTransform(typeof(Transform));
                }
                else if (go.m_Components.Count == 0 || !ReferenceEquals(go.m_Components[0], go.m_Transform))
                {
                    go.m_Components.Remove(go.m_Transform);
                    go.m_Components.Insert(0, go.m_Transform);
                }
            }

            if (hasFlareLayer)
                foreach (var (go, _) in gameObjects.Values) FlareLayer.RepairCamera(go, path, isAsset);

            BuildHierarchy(file, components, gameObjects, sceneRoots);
            if (created != null)
            {
                SetMainObject(file, kind, assets);
                created(file);
            }

            // Data.
            YamlReader reader = null;
            if (!ProjectInfo.IsStandalonePlayer)
            {
                foreach (var (go, doc) in gameObjects.Values)
                {
                    var iconRef = doc.Body.Ref("m_Icon");
                    if (!iconRef.IsNull)
                        go.m_Icon = file.Resolve(iconRef, typeof(Texture2D)) as Texture2D;
                }
            }
            for (int i = 0; i < components.Count; i++)
            {
                var (c, doc) = components[i];
                try
                {
                    if (c is MonoBehaviour) reader ??= new YamlReader(file);
                    ReadComponent(c, doc.Body, file, reader);
                }
                catch (Exception e)
                {
                    Debug.LogWarning($"Unbound: reading {doc.TypeName} of '{c.m_GameObject?.m_Name}' in {path}: {e}");
                }
            }
            if (assets.Count > 0)
            {
                for (int pass = 0; pass < 2; pass++)
                {
                    for (int i = 0; i < assets.Count; i++)
                    {
                        var (asset, doc) = assets[i];
                        bool isSprite = asset is Sprite;
                        if ((pass == 0) == isSprite) continue;
                        try
                        {
                            if (asset is ScriptableObject) reader ??= new YamlReader(file);
                            ReadAsset(asset, doc, file, reader);
                            if (ProjectInfo.IsAndroidPlayer
                                && Native.IsReady
                                && (kind == Kind.Asset || kind == Kind.Bundle)
                                && asset is Mesh mesh
                                && !mesh.isReadable)
                            {
                                mesh.TryUploadAndDehydrateSerializedAsset(guid, doc.FileId);
                            }
                        }
                        catch (Exception e)
                        {
                            if (isSprite)
                            {
                                Debug.LogError($"Unbound: cannot load Sprite '{asset.m_Name}' (class 213, fileID {doc.FileId}) in {path}: {e.Message}");
                                file.Objects.Remove(doc.FileId);
                                Object.DestroyImmediate(asset, true);
                            }
                            else Debug.LogWarning($"Unbound: reading {doc.TypeName} {doc.FileId} in {path}: {e}");
                        }
                    }
                }
                assets.RemoveAll(entry => entry.Asset is Sprite && entry.Asset == null);
            }
            // A model imported with Optimize Game Objects: its hierarchy as the importer leaves it
            // (the objects it removes are not part of the file).
            bool optimized = false;
            using (PrefabRecordTiming.QuietScope.Begin())
            {
                if (hasAnimator)
                {
                    for (int i = 0; i < components.Count; i++)
                        if (components[i].Component is Animator animator && animator.m_OptimizeOnLoad != null)
                        {
                            var exposed = animator.m_OptimizeOnLoad;
                            animator.m_OptimizeOnLoad = null;
                            HierarchyOptimizer.Optimize(animator.m_GameObject, exposed, imported: true);
                            optimized = true;
                        }
                }
                if (optimized)
                {
                    var removed = new List<long>();
                    foreach (var (id, o) in file.Objects)
                        if (o == null) removed.Add(id);
                    foreach (var id in removed) file.Objects.Remove(id);
                    components.RemoveAll(entry => entry.Component == null);
                    foreach (var (go, _) in gameObjects.Values)
                        if (go != null && !go.m_Destroyed) go.m_Transform.InitializePoseSnapshot();
                }
                foreach (var (go, _) in gameObjects.Values)
                    if (go != null && go.m_Transform.m_Parent != null) go.m_Transform.InitializePoseSnapshot();
                foreach (var (go, _) in gameObjects.Values)
                    if (go != null && go.m_Transform.m_Parent == null) go.m_Transform.MarkChanged(layoutChanged: true, deferDirty: false);
            }

            // Attachment precedes serialized fields and may precede the Transform itself.
            // Snapshot only after every local pose and parent is final, including the
            // flattened prefab overrides. An inactive body must not capture later caller edits.
            if (hasRigidbody)
                for (int i = 0; i < components.Count; i++)
                    if (components[i].Component is Rigidbody rb) rb.CaptureInactivePose();

            SetMainObject(file, kind, assets);
            if (!deferScriptableCallbacks && assets.Count > 0)
            {
                bool hasSo = false;
                for (int i = 0; i < assets.Count; i++)
                    if (assets[i].Asset is ScriptableObject so && !so.m_Destroyed) { hasSo = true; break; }
                if (hasSo)
                {
                    void Created()
                    {
                        for (int i = 0; i < assets.Count; i++)
                            if (assets[i].Asset is ScriptableObject so && !so.m_Destroyed) so.RunCreationCallbacks();
                    }
                    // An asset's own load: what its Awake and OnEnable mark dirty in it is no change.
                    if (isAsset) EditorHooks.Current.RunAssetLoadCallbacks(file.Objects.Values, Created);
                    else Created();
                }
            }
            return file;
        }

        internal static GameObject ReadGameObject(YNode body, Kind kind, SceneData scene, Dictionary<long, PrefabInstanceData> instances)
        {
            var go = new GameObject("", bare: true);
            return HydrateExistingGameObject(go, body, kind, scene, instances);
        }

        internal static GameObject HydrateExistingGameObject(GameObject go, YNode body, Kind kind, SceneData scene, Dictionary<long, PrefabInstanceData> instances)
        {
            go.m_Name = body.Str("m_Name");
            go.m_IsActive = body.Bool("m_IsActive", true);
            go.m_Layer = body.Int("m_Layer");
            go.m_IsPrefabAsset = kind == Kind.PrefabAsset || kind == Kind.Bundle;
            go.IsPersistentAsset = kind != Kind.Scene;
            go.AssignSerializedTag(body.Str("m_TagString", "Untagged"));
            go.m_StaticEditorFlags = (uint)body.Long("m_StaticEditorFlags");
            go.m_NavMeshLayer = (uint)body.Long("m_NavMeshLayer");
            if (scene != null) go.m_Scene = scene.Handle;
            if (instances != null) PrefabLinks.Link(go, body, instances);
            return go;
        }

        /// <summary>Deterministic order of a scene's prefab instances when making Play-mode copies:
        /// PrefabInstance fileID ascending, then traversal order. Order among a scene's prefab
        /// instances is unmeasured (activationcontrols scene.load has one source prefab whose two
        /// instances wake in the other order; editorcallbacks Main's prefabs are confounded with
        /// dependency order).</summary>
        static int ComparePrefabInstance(long instanceA, int orderA, long instanceB, int orderB)
        {
            int c = instanceA.CompareTo(instanceB);
            return c != 0 ? c : orderA.CompareTo(orderB);
        }

        static List<YDocument> SortByFileId(List<YDocument> documents, HashSet<YDocument> exclude)
        {
            var items = new List<(long FileId, int Index, YDocument Doc)>(documents.Count);
            bool sorted = true;
            long previous = long.MinValue;
            for (int i = 0; i < documents.Count; i++)
            {
                var doc = documents[i];
                if (exclude != null && exclude.Contains(doc)) continue;
                if (doc.FileId < previous) sorted = false;
                previous = doc.FileId;
                items.Add((doc.FileId, i, doc));
            }
            if (exclude == null && sorted) return documents;
            if (!sorted)
                items.Sort((a, b) => { int c = a.FileId.CompareTo(b.FileId); return c != 0 ? c : a.Index.CompareTo(b.Index); });
            var result = new List<YDocument>(documents.Count);
            foreach (var item in items) result.Add(item.Doc);
            return result;
        }

        // The attachment header is shared with field coverage, including prefab links.
        /// <summary>The documents in the order a Play-mode scene load makes their objects: the file's
        /// own first, in ascending fileID order, then its prefab instances' objects (<paramref name="copies"/>,
        /// made with runtime ids) instance by instance, each in hierarchy pre-order: a GameObject,
        /// its components in their order, then its children (matches the Unity 6000.0.71f1 Editor,
        /// tests/projects/activationcontrols scene K and J, ids.txt; editorcallbacks' nested
        /// instance). Build makes every GameObject before any component, so the ids keep that order
        /// among GameObjects and among components, not between them as the Editor's do. Cross-prefab
        /// and same-prefab instance ordering uses <see cref="ComparePrefabInstance"/> (unmeasured/
        /// inferred; activationcontrols scene.load, editorcallbacks Main).</summary>
        static List<YDocument> CreationOrder(List<YDocument> documents, out HashSet<YDocument> copies)
        {
            copies = null;
            var sources = new Dictionary<long, string>();
            foreach (var doc in documents)
                if (!doc.Stripped && doc.ClassId == EngineTypes.PrefabInstanceId)
                    sources[doc.FileId] = doc.Body.Ref("m_SourcePrefab").Guid ?? "";
            if (sources.Count == 0) return SortByFileId(documents, null);

            var byId = new Dictionary<long, YDocument>();
            var instanceOf = new Dictionary<YDocument, long>(ReferenceEqualityComparer.Instance);
            foreach (var doc in documents)
            {
                if (doc.Stripped) continue;
                byId[doc.FileId] = doc;
                long instance = doc.Body.Ref("m_PrefabInstance").FileId;
                if (instance != 0 && sources.ContainsKey(instance)) instanceOf[doc] = instance;
            }
            if (instanceOf.Count == 0) return SortByFileId(documents, null);

            long InstanceOf(long fileId) => byId.TryGetValue(fileId, out var d) && instanceOf.TryGetValue(d, out long i) ? i : 0;
            YDocument TransformOf(YDocument go)
            {
                if (go.Body.Get("m_Component") is { Kind: YKind.Seq, Items: var compItems })
                {
                    for (int k = 0; k < compItems.Length; k++)
                    {
                        var reference = compItems[k].Ref("component");
                        if (byId.TryGetValue(reference.FileId, out var c) && (c.ClassId == 4 || c.ClassId == 224)) return c;
                    }
                }
                return null;
            }

            // Each instance's root GameObjects: a parent outside the instance (or none).
            var roots = new List<(long Instance, int Index, YDocument Go)>();
            for (int i = 0; i < documents.Count; i++)
            {
                var doc = documents[i];
                if (doc.Stripped || doc.ClassId != EngineTypes.GameObjectId || !instanceOf.TryGetValue(doc, out long instance)) continue;
                var transform = TransformOf(doc);
                long father = transform == null ? 0 : ParentOf(transform.Body).FileId;
                long fatherGo = father != 0 && byId.TryGetValue(father, out var f) ? OwnerOf(f.Body).FileId : 0;
                if (InstanceOf(fatherGo) != instance) roots.Add((instance, i, doc));
            }
            roots.Sort((a, b) => ComparePrefabInstance(a.Instance, a.Index, b.Instance, b.Index));

            var copied = new HashSet<YDocument>(ReferenceEqualityComparer.Instance);
            var made = new List<YDocument>(instanceOf.Count);
            void Visit(YDocument go, long instance)
            {
                if (!copied.Add(go)) return;
                made.Add(go);
                if (go.Body.Get("m_Component") is { Kind: YKind.Seq, Items: var compItems })
                {
                    for (int k = 0; k < compItems.Length; k++)
                    {
                        var reference = compItems[k].Ref("component");
                        if (byId.TryGetValue(reference.FileId, out var c) && instanceOf.TryGetValue(c, out long i) && i == instance && copied.Add(c))
                            made.Add(c);
                    }
                }
                var transform = TransformOf(go);
                if (transform == null) return;
                if (transform.Body.Get("m_Children") is { Kind: YKind.Seq, Items: var childItems })
                {
                    for (int k = 0; k < childItems.Length; k++)
                    {
                        var child = childItems[k].AsRef();
                        if (byId.TryGetValue(child.FileId, out var ct) && byId.TryGetValue(OwnerOf(ct.Body).FileId, out var childGo)
                            && instanceOf.TryGetValue(childGo, out long i) && i == instance)
                            Visit(childGo, instance);
                    }
                }
            }
            foreach (var root in roots) Visit(root.Go, root.Instance);
            // An instance's objects the walk did not reach keep document order after it.
            foreach (var doc in documents)
                if (instanceOf.ContainsKey(doc) && copied.Add(doc)) made.Add(doc);

            var order = SortByFileId(documents, copied);
            order.AddRange(made);
            copies = copied;
            return order;
        }

        /// <summary>Puts the GameObjects, components and embedded assets made in
        /// <see cref="CreationOrder"/> back in document order, which everything after their creation
        /// reads them in.</summary>
        static void RestoreDocumentOrder(List<YDocument> documents, Dictionary<long, (GameObject Go, YDocument Doc)> gameObjects,
            List<(Component Component, YDocument Doc)> components, List<(Object Asset, YDocument Doc)> assets)
        {
            var index = new Dictionary<YDocument, int>(documents.Count, ReferenceEqualityComparer.Instance);
            for (int i = 0; i < documents.Count; i++) index[documents[i]] = i;
            components.Sort((a, b) => index[a.Doc].CompareTo(index[b.Doc]));
            assets.Sort((a, b) => index[a.Doc].CompareTo(index[b.Doc]));
            var entries = new List<KeyValuePair<long, (GameObject Go, YDocument Doc)>>(gameObjects);
            entries.Sort((a, b) => index[a.Value.Doc].CompareTo(index[b.Value.Doc]));
            gameObjects.Clear();
            foreach (var entry in entries) gameObjects.Add(entry.Key, entry.Value);
        }

        internal static (ObjectRef Owner, PrefabLink Link) ReadComponentHeader(YNode body, Dictionary<long, PrefabInstanceData> instances)
        {
            var owner = OwnerOf(body);
            return (owner, owner.IsNull || instances == null ? null : PrefabLinks.ReadLink(body, instances));
        }

        internal static IEnumerable<YNode> RootRefs(YNode body) => body.Get("m_Roots")?.Seq() ?? Array.Empty<YNode>();
        internal static int RootOrder(YNode body) => body.Int("m_RootOrder");
        // Missing m_RootOrder defaults to -1 when ordering unlisted children
        // (measured on Unity 6000.0.71f1).
        internal static int UnlistedChildRootOrder(YNode body) => body.Int("m_RootOrder", -1);
        internal static void ReadBehaviour(Behaviour component, YNode body) => component.m_Enabled = body.Bool("m_Enabled", true);
        internal static void ReadName(Object target, YNode body) => target.m_Name = body.Str("m_Name");

        /// <summary>An asset file's object keeps the flags the file gives it (a controller's or a
        /// timeline's objects are hidden in the hierarchy, Unity 6000.0.71f1,
        /// tests/projects/animatorapi read.dump.*).</summary>
        static void ReadHideFlags(Object target, YNode body)
        {
            int flags = body.Int("m_ObjectHideFlags");
            if (flags != 0) target.SetHideFlagsQuietly((HideFlags)flags);
        }
        internal static IEnumerable<ObjectRef> ComponentReferences(YNode body)
        {
            foreach (var item in ComponentOrder(body)) yield return item.Ref("component");
        }
        internal static IEnumerable<ObjectRef> ChildReferences(YNode body)
        {
            foreach (var item in ChildrenOf(body)) yield return item.AsRef();
        }
        internal static IEnumerable<ObjectRef> RootReferences(YNode body)
        {
            foreach (var item in RootRefs(body)) yield return item.AsRef();
        }
        internal static ObjectRef OwnerOf(YNode body) => body.Ref("m_GameObject");
        internal static ObjectRef ParentOf(YNode body) => body.Ref("m_Father");
        internal static IEnumerable<YNode> ChildrenOf(YNode body) => body.Get("m_Children")?.Seq() ?? Array.Empty<YNode>();
        internal static IEnumerable<YNode> ComponentOrder(YNode body) => body.Get("m_Component")?.Seq() ?? Array.Empty<YNode>();

        /// <summary>The main object: a prefab's root GameObject; an asset file's first object.</summary>
        static void SetMainObject(LoadedFile file, Kind kind, List<(Object Asset, YDocument Doc)> assets)
        {
            if (kind == Kind.PrefabAsset) file.MainObject = file.Roots.Count > 0 ? file.Roots[0] : null;
            else if (kind == Kind.Asset) file.MainObject = assets.Count > 0 ? assets[0].Asset : null;
        }

        /// <summary>The class a MonoBehaviour's `m_Script` names: a project script by GUID, or an
        /// AssetBundle's MonoScript by its class.</summary>
        internal static Type ScriptOf(ObjectRef script, string fileGuid, Dictionary<(string File, long Id), Type> scripts = null) =>
            BundleFiles.IsBundleScript(script, fileGuid) ? BundleFiles.Script(script, fileGuid, scripts) : GameDomain.ResolveScript(script.Guid, script.FileId);

        static void LogDeleted(Type type) =>
            Debug.Log($"{type.Name} component deleted: Component belongs to a disabled built-in package.");

        static Type ResolveComponentType(int classId, string typeName, ObjectRef script, string fileGuid)
        {
            if (classId == EngineTypes.MonoBehaviourId)
            {
                var type = ScriptOf(script, fileGuid);
                return type != null && typeof(Component).IsAssignableFrom(type) ? type : null;
            }
            var engine = EngineTypes.ForClassId(classId, typeName, warn: false);
            return engine != null && typeof(Component).IsAssignableFrom(engine) ? engine : null;
        }

        static Type ResolveComponentType(YDocument doc, string fileGuid) =>
            ResolveComponentType(doc.ClassId, doc.TypeName, doc.ClassId == EngineTypes.MonoBehaviourId ? doc.Body.Ref("m_Script") : default, fileGuid);

        readonly struct AddedLayerEntry
        {
            internal readonly long FileId;
            internal readonly int InsertIndex;
            internal readonly bool Removed;
            internal readonly int ClassId;
            internal readonly string TypeName;
            internal readonly ObjectRef Script;

            internal AddedLayerEntry(long fileId, int insertIndex)
            {
                FileId = fileId;
                InsertIndex = insertIndex;
                Removed = false;
                ClassId = 0;
                TypeName = null;
                Script = default;
            }

            internal AddedLayerEntry(int classId, string typeName, ObjectRef script)
            {
                FileId = 0;
                InsertIndex = -1;
                Removed = true;
                ClassId = classId;
                TypeName = typeName;
                Script = script;
            }
        }

        /// <summary>When a PrefabInstance adds components via <c>m_AddedComponents</c> onto a
        /// prefab GameObject, Unity 6000.0.71f1 drops conflicting unique or
        /// <c>[DisallowMultipleComponent]</c> components from lower layers before inserting the
        /// added component at <c>insertIndex</c>, keeps the first conflicting entry within the
        /// same <c>m_AddedComponents</c> layer, and preserves replaced-component drops when an
        /// outer instance removes an inner variant's replacing component — all without logging
        /// (tests/projects/prefabdupcomp).</summary>
        static (HashSet<long> Dropped, Dictionary<long, List<long>> OrderedComponents) ResolveAddedComponentConflicts(
            List<YDocument> documents,
            Dictionary<long, (GameObject Go, YDocument Doc)> gameObjects,
            string fileGuid,
            Kind kind)
        {
            Dictionary<long, YDocument> targets = null;
            foreach (var (id, entry) in gameObjects)
            {
                var layersNode = entry.Doc.Body.Get(PrefabLinks.AddedComponentLayers);
                if (layersNode?.Items is { Length: > 0 })
                    (targets ??= new Dictionary<long, YDocument>())[id] = entry.Doc;
            }
            if (targets == null) return (null, null);

            bool checkDisabled = kind == Kind.Scene && Application.IsPlayingRuntime;
            var typesByOwner = new Dictionary<long, Dictionary<long, Type>>();
            var docsByOwner = new Dictionary<long, List<long>>();
            foreach (var doc in documents)
            {
                if (doc.Stripped || doc.ClassId == EngineTypes.GameObjectId || doc.ClassId == EngineTypes.PrefabInstanceId) continue;
                if (doc.ClassId == 1660057539 || SceneSettings.IsSettingsClass(doc.ClassId)) continue;
                if (doc.ClassId == 142 || doc.ClassId == 115 || doc.ClassId == 150) continue;
                if (doc.ClassId == 48 && kind == Kind.Bundle) continue;
                var owner = OwnerOf(doc.Body);
                if (owner.IsNull || !targets.ContainsKey(owner.FileId)) continue;
                var type = ResolveComponentType(doc, fileGuid);
                if (type == null || (checkDisabled && DisabledModules.Contains(type))) continue;
                if (!typesByOwner.TryGetValue(owner.FileId, out var map))
                    typesByOwner[owner.FileId] = map = new Dictionary<long, Type>();
                map[doc.FileId] = type;
                if (!docsByOwner.TryGetValue(owner.FileId, out var list))
                    docsByOwner[owner.FileId] = list = new List<long>();
                list.Add(doc.FileId);
            }

            HashSet<long> dropped = null;
            Dictionary<long, List<long>> orderedComponents = null;
            foreach (var (ownerId, goDoc) in targets)
            {
                typesByOwner.TryGetValue(ownerId, out var typeMap);
                var rawLayers = goDoc.Body.Get(PrefabLinks.AddedComponentLayers)?.Seq();
                if (rawLayers == null) continue;

                var layers = new List<List<AddedLayerEntry>>();
                var inAnyLayer = new HashSet<long>();
                foreach (var layerNode in rawLayers)
                {
                    var layer = new List<AddedLayerEntry>();
                    foreach (var item in layerNode.Seq())
                    {
                        if (item.Int("removed") != 0)
                        {
                            int classId = item.Int("classId");
                            string typeName = item.Str("typeName");
                            var script = item.Ref("m_Script");
                            layer.Add(new AddedLayerEntry(classId, typeName, script));
                            continue;
                        }
                        var compNode = item.Get("component");
                        long cid = compNode != null ? compNode.AsRef().FileId : item.AsRef().FileId;
                        int at = item.Int("insertIndex", -1);
                        if (cid != 0 && inAnyLayer.Add(cid))
                            layer.Add(new AddedLayerEntry(cid, at));
                    }
                    if (layer.Count > 0) layers.Add(layer);
                }
                if (layers.Count == 0) continue;

                // Layer 0: base prefab components (not introduced by any m_AddedComponents layer),
                // preserving m_Component order (including Transform and non-typed entries) then doc order.
                var kept = new List<(long Id, Type Type)>();
                var seenBase = new HashSet<long>();
                foreach (var r in ComponentReferences(goDoc.Body))
                {
                    long cid = r.FileId;
                    if (cid != 0 && !inAnyLayer.Contains(cid) && seenBase.Add(cid))
                        kept.Add((cid, typeMap != null && typeMap.TryGetValue(cid, out var t) ? t : null));
                }
                if (docsByOwner.TryGetValue(ownerId, out var docList))
                {
                    foreach (var cid in docList)
                        if (!inAnyLayer.Contains(cid) && seenBase.Add(cid))
                            kept.Add((cid, typeMap != null && typeMap.TryGetValue(cid, out var t) ? t : null));
                }

                // Resolve each m_AddedComponents layer from innermost to outermost.
                // Conflicting lower-layer components are dropped before inserting at insertIndex.
                foreach (var layer in layers)
                {
                    var layerKept = new List<Type>();
                    foreach (var entry in layer)
                    {
                        Type candidate;
                        if (entry.Removed)
                        {
                            candidate = ResolveComponentType(entry.ClassId, entry.TypeName, entry.Script, fileGuid);
                            if (candidate == null || (checkDisabled && DisabledModules.Contains(candidate)))
                                continue;
                        }
                        else if (typeMap == null || !typeMap.TryGetValue(entry.FileId, out candidate))
                        {
                            // Unresolved / missing-script / disabled-module added component: keep its
                            // position without participating in uniqueness conflicts.
                            InsertOrdered(kept, (entry.FileId, null), entry.InsertIndex);
                            continue;
                        }

                        bool sameLayerConflict = false;
                        for (int i = 0; i < layerKept.Count; i++)
                        {
                            if (ComponentFactory.Conflicts(layerKept[i], candidate))
                            {
                                sameLayerConflict = true;
                                break;
                            }
                        }
                        if (sameLayerConflict)
                        {
                            if (!entry.Removed)
                                (dropped ??= new HashSet<long>()).Add(entry.FileId);
                            continue;
                        }
                        for (int i = kept.Count - 1; i >= 0; i--)
                        {
                            if (ComponentFactory.Conflicts(kept[i].Type, candidate))
                            {
                                (dropped ??= new HashSet<long>()).Add(kept[i].Id);
                                kept.RemoveAt(i);
                            }
                        }
                        layerKept.Add(candidate);
                        if (!entry.Removed)
                            InsertOrdered(kept, (entry.FileId, candidate), entry.InsertIndex);
                    }
                }

                var order = new List<long>(kept.Count);
                for (int i = 0; i < kept.Count; i++) order.Add(kept[i].Id);
                (orderedComponents ??= new Dictionary<long, List<long>>())[ownerId] = order;
            }
            return (dropped, orderedComponents);
        }

        static void InsertOrdered(List<(long Id, Type Type)> list, (long Id, Type Type) item, int at)
        {
            if (at >= 0 && at <= list.Count)
                list.Insert(at, item);
            else
                list.Add(item);
        }

        static Type ComponentTypeOf(YDocument doc, string fileGuid, Kind kind)
        {
            if (doc.ClassId == EngineTypes.MonoBehaviourId)
            {
                var script = doc.Body.Ref("m_Script");
                var type = ScriptOf(script, fileGuid);
                if (type == null)
                {
                    // A component whose script is missing: a prefab's load says so for each one;
                    // a scene Play mode loads says nothing (Unity 6000.0.71f1, tests/projects/
                    // missingscripts 03.prefab.load, 01.scene.loaded). Other loads (a scene opened
                    // in Edit mode, a bundle) are unmeasured: Unbound names the script once.
                    if (!MissingScripts.ReportEditorOnly(script, doc))
                    {
                        // The Editor's rule is measured for a script no asset of the project is:
                        // one Unbound does not resolve though it exists is named, loudly.
                        if (!MissingScripts.NamesNoAsset(script.Guid)) MissingScripts.Report(script, doc);
                        else if (kind == Kind.PrefabAsset) MissingScripts.WarnUnknown();
                        else if (!(kind == Kind.Scene && Application.IsPlayingRuntime)) MissingScripts.Report(script, doc);
                    }
                    return null;
                }
                return typeof(Component).IsAssignableFrom(type) ? type : null;
            }
            var engine = EngineTypes.ForClassId(doc.ClassId, doc.TypeName, warn: false);
            return engine != null && typeof(Component).IsAssignableFrom(engine) ? engine : null;
        }

        internal static Object CreateAsset(YDocument doc, string fileGuid, Kind kind)
        {
            if (doc.ClassId == EngineTypes.MonoBehaviourId)
            {
                var script = doc.Body.Ref("m_Script");
                var type = ScriptOf(script, fileGuid);
                if (type == null)
                {
                    // The Editor's own classes are named; a script no asset of the project is
                    // is said when the object is loaded by itself, not when its file is read
                    // (MissingScripts.Loaded); in an AssetBundle, or a script that exists but
                    // Unbound does not resolve, it is named when the file is read.
                    bool editorOnly = MissingScripts.ReportEditorOnly(script, doc);
                    // A reference that names no script at all ({fileID: 0}) takes the Editor's
                    // other message (tests/projects/missingscripts 10.empty).
                    bool empty = string.IsNullOrEmpty(script.Guid) && script.FileId == 0;
                    bool editorRule = !editorOnly && kind != Kind.Bundle && (empty || MissingScripts.NamesNoAsset(script.Guid));
                    if (!editorOnly && !editorRule) MissingScripts.Report(script, doc);
                    // As in Unity, the asset still exists: an object of the base class that
                    // serialized references keep (its data cannot be read). It compares equal to
                    // null, as a timeline's markers of a missing class are no markers and raise no
                    // "empty marker" warning (Unity 6000.0.71f1, tests/projects/gameinterop
                    // timeline.CutsceneMissing); listings that skip null objects skip it.
                    var placeholder = ScriptableObject.CreateInstanceWithoutCallbacks(typeof(ScriptableObject));
                    if (placeholder != null)
                    {
                        ReadName(placeholder, doc.Body);
                        placeholder.m_MissingScriptPlaceholder = true;
                        placeholder.m_Destroyed = true;
                        if (editorRule) MissingScripts.Mark(placeholder, empty ? MissingScripts.EmptyMessage : MissingScripts.UnknownMessage);
                    }
                    return placeholder;
                }
                if (!typeof(ScriptableObject).IsAssignableFrom(type)) return null;
                var so = ScriptableObject.CreateInstanceWithoutCallbacks(type);
                if (so != null)
                {
                    ReadName(so, doc.Body);
                    ReadHideFlags(so, doc.Body);
                }
                return so;
            }
            var engine = EngineTypes.ForClassId(doc.ClassId, doc.TypeName, warn: false);
            if (engine == null || typeof(Component).IsAssignableFrom(engine)) return null;
            Object asset;
            ObjectConstruction.Loading = true;
            try { asset = (Object)Activator.CreateInstance(engine, nonPublic: true); }
            finally { ObjectConstruction.Loading = false; }
            // A class whose wrappers made by scripts stay uncreated (a VisualEffectAsset made
            // with `new` equals null, as in the Editor) still loads live: the engine's own object.
            if (asset.IsUncreated) asset = ObjectConstruction.CreateWithBacking(engine);
            ReadName(asset, doc.Body);
            ReadHideFlags(asset, doc.Body);
            return asset;
        }

        internal static void ReadComponent(Component c, YNode body, IReferenceResolver file, YamlReader reader = null)
        {
            if (c is Behaviour b) ReadBehaviour(b, body);
            if (c is MonoBehaviour)
                (reader ?? new YamlReader(file)).ReadScriptObject(c, body);
            else
            {
                c.ReadSerialized(body, file);
                if (Trace.UnreadOn) Trace.NoteUnread(c.GetType().Name, body);
            }
        }

        internal static void ReadAsset(Object asset, YDocument doc, LoadedFile file, YamlReader reader = null)
        {
            if (asset is ScriptableObject)
                (reader ?? new YamlReader(file)).ReadScriptObject(asset, doc.Body);
            else if (AssetAdapters.TryRead(asset, doc.Body, file))
            {
                if (Trace.UnreadOn) Trace.NoteUnread(asset.GetType().Name, doc.Body);
            }
            // Otherwise a class Unbound knows but cannot read: it loads with default settings
            // (ClassCoverage.Note warned).
        }

        static void BuildHierarchy(LoadedFile file, List<(Component Component, YDocument Doc)> components,
            Dictionary<long, (GameObject Go, YDocument Doc)> gameObjects, YDocument sceneRoots)
        {
            int goCount = gameObjects.Count;
            var transforms = new List<(Transform T, YNode Body)>(goCount);
            for (int i = 0; i < components.Count; i++)
                if (components[i].Component is Transform t) transforms.Add((t, components[i].Doc.Body));
            for (int i = 0; i < transforms.Count; i++)
            {
                var (t, body) = transforms[i];
                var father = ParentOf(body);
                t.m_Parent = !father.IsNull && file.Objects.TryGetValue(father.FileId, out var p) ? p as Transform : null;
            }
            var attachedChildren = new HashSet<Transform>(transforms.Count, ReferenceEqualityComparer.Instance);
            for (int i = 0; i < transforms.Count; i++)
            {
                var (t, body) = transforms[i];
                if (body.Get("m_Children") is { Kind: YKind.Seq, Items: var childItems })
                {
                    for (int k = 0; k < childItems.Length; k++)
                    {
                        var r = childItems[k].AsRef();
                        if (!r.IsNull && file.Objects.TryGetValue(r.FileId, out var o) && o is Transform child && ReferenceEquals(child.m_Parent, t) && attachedChildren.Add(child) && !IdentityLists.Contains(t.m_Children, child))
                            t.m_Children.Add(child);
                    }
                }
            }
            // Children whose parent does not list them: append after listed m_Children in stable
            // ascending m_RootOrder (default -1 when omitted, measured on Unity 6000.0.71f1).
            Dictionary<Transform, List<(Transform T, int Order, int Index)>> unlistedChildren = null;
            for (int i = 0; i < transforms.Count; i++)
            {
                var (t, body) = transforms[i];
                if (t.m_Parent != null && attachedChildren.Add(t) && !IdentityLists.Contains(t.m_Parent.m_Children, t))
                {
                    unlistedChildren ??= new Dictionary<Transform, List<(Transform T, int Order, int Index)>>(ReferenceEqualityComparer.Instance);
                    if (!unlistedChildren.TryGetValue(t.m_Parent, out var list))
                    {
                        list = new List<(Transform T, int Order, int Index)>();
                        unlistedChildren[t.m_Parent] = list;
                    }
                    list.Add((t, UnlistedChildRootOrder(body), i));
                }
            }
            if (unlistedChildren != null)
            {
                foreach (var (parent, list) in unlistedChildren)
                {
                    if (list.Count > 1)
                    {
                        list.Sort(static (a, b) =>
                        {
                            int c = a.Order.CompareTo(b.Order);
                            return c != 0 ? c : a.Index.CompareTo(b.Index);
                        });
                    }
                    for (int i = 0; i < list.Count; i++)
                        parent.m_Children.Add(list[i].T);
                }
            }

            int rootCap = Math.Min(goCount, 64);
            var roots = new List<Transform>(rootCap);
            var rootSet = new HashSet<Transform>(rootCap, ReferenceEqualityComparer.Instance);
            if (sceneRoots != null && sceneRoots.Body.Get("m_Roots") is { Kind: YKind.Seq, Items: var rootItems })
            {
                for (int i = 0; i < rootItems.Length; i++)
                {
                    var reference = rootItems[i].AsRef();
                    if (!reference.IsNull && file.Objects.TryGetValue(reference.FileId, out var o) && o is Transform root && root.m_Parent == null && rootSet.Add(root))
                        roots.Add(root);
                }
            }
            List<(Transform T, int Order)> unlisted = null;
            for (int i = 0; i < transforms.Count; i++)
            {
                var (t, body) = transforms[i];
                if (t.m_Parent == null && !rootSet.Contains(t))
                    (unlisted ??= new List<(Transform T, int Order)>()).Add((t, RootOrder(body)));
            }
            if (unlisted != null)
            {
                if (unlisted.Count > 1) unlisted.Sort((a, b) => a.Order.CompareTo(b.Order));
                for (int i = 0; i < unlisted.Count; i++)
                {
                    var t = unlisted[i].T;
                    roots.Add(t);
                    rootSet.Add(t);
                }
            }
            // GameObjects without a Transform document got one; they are roots.
            foreach (var (go, _) in gameObjects.Values)
                if (go.m_Transform != null && go.m_Transform.m_Parent == null && rootSet.Add(go.m_Transform))
                    roots.Add(go.m_Transform);
            for (int i = 0; i < roots.Count; i++)
            {
                var root = roots[i];
                root.InitializeHierarchyStorage(allocated: true);
                file.Roots.Add(root.m_GameObject);
            }
            if (sceneRoots != null)
            {
                // SceneRoots entries can name a Transform or a PrefabInstance. Expanded
                // objects retain the latter's reference; only its top-level Transform is a root.
                var instances = new Dictionary<long, GameObject>();
                foreach (var (transform, body) in transforms)
                {
                    long instance = body.Ref("m_PrefabInstance").FileId;
                    if (instance != 0 && transform.m_Parent == null)
                        instances[instance] = transform.m_GameObject;
                }
                var ordered = new List<GameObject>(roots.Count);
                var seen = new HashSet<GameObject>(roots.Count, ReferenceEqualityComparer.Instance);
                if (sceneRoots.Body.Get("m_Roots") is { Kind: YKind.Seq, Items: var srItems })
                {
                    for (int i = 0; i < srItems.Length; i++)
                    {
                        var reference = srItems[i].AsRef();
                        GameObject root = null;
                        if (file.Objects.TryGetValue(reference.FileId, out var obj) && obj is Transform transform && transform.m_Parent == null)
                            root = transform.m_GameObject;
                        else instances.TryGetValue(reference.FileId, out root);
                        if (root != null && seen.Add(root)) ordered.Add(root);
                    }
                }
                foreach (var root in file.Roots)
                    if (seen.Add(root)) ordered.Add(root);
                file.SceneRoots = ordered;
            }
        }

        static bool IsAnimatorGraphNodeClass(int classId) =>
            classId is 206 or 1101 or 1102 or 1107 or 1109;

        /// <summary>Returns the fileIDs of unreachable Editor animator graph sub-documents
        /// (<c>BlendTree</c> 206, <c>AnimatorStateTransition</c> 1101, <c>AnimatorState</c> 1102,
        /// <c>AnimatorStateMachine</c> 1107, <c>AnimatorTransition</c> 1109, and orphaned
        /// <c>StateMachineBehaviour</c> <c>MonoBehaviour</c> 114 docs referenced only by pruned
        /// graph nodes) inside a source-form <c>.controller</c> asset.</summary>
        static HashSet<long> FindOrphanedControllerDocuments(List<YDocument> documents, string fileGuid)
        {
            bool hasSourceController = false;
            bool hasGraphNode = false;
            for (int i = 0; i < documents.Count; i++)
            {
                var d = documents[i];
                if (d.Stripped) continue;
                if (d.ClassId == 91 && d.Body.Get("m_Controller") == null)
                    hasSourceController = true;
                else if (IsAnimatorGraphNodeClass(d.ClassId))
                    hasGraphNode = true;
            }
            if (!hasSourceController || !hasGraphNode) return null;

            var idToIdx = new Dictionary<long, int>(documents.Count);
            for (int i = 0; i < documents.Count; i++)
            {
                var d = documents[i];
                if (!d.Stripped) idToIdx.TryAdd(d.FileId, i);
            }

            var reachable = new bool[documents.Count];
            var stack = new Stack<int>(documents.Count);
            for (int i = 0; i < documents.Count; i++)
            {
                var d = documents[i];
                if (d.Stripped) continue;
                if (!IsAnimatorGraphNodeClass(d.ClassId) && d.ClassId != EngineTypes.MonoBehaviourId)
                {
                    reachable[i] = true;
                    stack.Push(i);
                }
            }

            var refs = new List<long>();
            while (stack.Count > 0)
            {
                int idx = stack.Pop();
                refs.Clear();
                CollectLocalFileIds(documents[idx].Body, fileGuid, refs);
                for (int r = 0; r < refs.Count; r++)
                {
                    if (idToIdx.TryGetValue(refs[r], out int target) && !reachable[target])
                    {
                        reachable[target] = true;
                        stack.Push(target);
                    }
                }
            }

            var ownedByOrphanGraph = new bool[documents.Count];
            for (int i = 0; i < documents.Count; i++)
            {
                var d = documents[i];
                if (d.Stripped || reachable[i] || !IsAnimatorGraphNodeClass(d.ClassId)) continue;
                refs.Clear();
                CollectLocalFileIds(d.Body, fileGuid, refs);
                for (int r = 0; r < refs.Count; r++)
                {
                    if (idToIdx.TryGetValue(refs[r], out int target)
                        && documents[target].ClassId == EngineTypes.MonoBehaviourId)
                    {
                        ownedByOrphanGraph[target] = true;
                    }
                }
            }

            HashSet<long> pruned = null;
            for (int i = 0; i < documents.Count; i++)
            {
                var d = documents[i];
                if (d.Stripped || reachable[i]) continue;
                if (IsAnimatorGraphNodeClass(d.ClassId)
                    || (d.ClassId == EngineTypes.MonoBehaviourId && ownedByOrphanGraph[i]))
                {
                    (pruned ??= new HashSet<long>()).Add(d.FileId);
                }
            }
            return pruned;
        }

        static void CollectLocalFileIds(YNode node, string fileGuid, List<long> outIds)
        {
            if (node == null) return;
            if (node.Kind == YKind.Map)
            {
                var keys = node.Keys;
                var values = node.Values;
                long fid = 0;
                bool hasExternalGuid = false;
                for (int i = 0; i < keys.Length; i++)
                {
                    string k = keys[i];
                    if (k == "fileID")
                    {
                        fid = values[i].AsLong(0);
                    }
                    else if (k == "guid")
                    {
                        string g = values[i].AsString();
                        if (!string.IsNullOrEmpty(g)
                            && (string.IsNullOrEmpty(fileGuid) || !string.Equals(g, fileGuid, StringComparison.OrdinalIgnoreCase)))
                        {
                            hasExternalGuid = true;
                        }
                    }
                }
                if (fid != 0 && !hasExternalGuid)
                    outIds.Add(fid);
                for (int i = 0; i < values.Length; i++)
                    CollectLocalFileIds(values[i], fileGuid, outIds);
            }
            else if (node.Kind == YKind.Seq)
            {
                var items = node.Items;
                for (int i = 0; i < items.Length; i++)
                    CollectLocalFileIds(items[i], fileGuid, outIds);
            }
        }
    }
}
