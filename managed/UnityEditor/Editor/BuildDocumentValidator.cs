using System;
using System.Collections.Generic;
using System.IO;
using System.Text;
using Unbound.Runtime;
using UnityEngine;
using Object = UnityEngine.Object;

namespace UnityEditor
{
    /// <summary>
    /// Runs Editor-domain <c>OnValidate</c> callbacks on flattened build documents (prefabs,
    /// <see cref="ScriptableObject"/> assets, and scenes) and computes minimal per-object YAML
    /// field patches for standalone/mobile player builds.
    ///
    /// Matches Unity 6000.0.71f1 <c>BuildPipeline.BuildPlayer</c>, where importing/loading assets
    /// in the Editor domain runs <c>OnValidate</c> (with <c>Application.isEditor == true</c>) and
    /// serializes the resulting field values into the player data while standalone players never
    /// invoke <c>OnValidate</c> at runtime.
    /// </summary>
    internal static class BuildDocumentValidator
    {
        internal readonly struct ValidatedFieldPatch
        {
            internal readonly long FileId;
            internal readonly string FieldsYaml;

            internal ValidatedFieldPatch(long fileId, string fieldsYaml)
            {
                FileId = fileId;
                FieldsYaml = fieldsYaml;
            }
        }

        static readonly HashSet<string> s_ScriptHeaderKeys = new(StringComparer.Ordinal)
        {
            "m_ObjectHideFlags",
            "m_CorrespondingSourceObject",
            "m_PrefabInstance",
            "m_PrefabAsset",
            "m_GameObject",
            "m_EditorHideFlags",
            "m_Script",
            "m_EditorClassIdentifier",
        };

        static readonly HashSet<string> s_GameObjectHeaderKeys = new(StringComparer.Ordinal)
        {
            "m_ObjectHideFlags",
            "m_CorrespondingSourceObject",
            "m_PrefabInstance",
            "m_PrefabAsset",
            "serializedVersion",
            "m_Component",
        };

        static readonly HashSet<string> s_NativeComponentHeaderKeys = new(StringComparer.Ordinal)
        {
            "m_ObjectHideFlags",
            "m_CorrespondingSourceObject",
            "m_PrefabInstance",
            "m_PrefabAsset",
            "m_GameObject",
            "serializedVersion",
            "m_Children",
            "m_Father",
        };

        /// <summary>Returns the subset of <paramref name="candidates"/> whose resolved script type
        /// declares or inherits an <c>OnValidate</c> callback.</summary>
        internal static List<(string Guid, long FileId)> FilterOnValidateScripts(
            IEnumerable<(string Guid, long FileId)> candidates)
        {
            var matching = new List<(string Guid, long FileId)>();
            if (candidates == null) return matching;
            foreach (var (guid, fileId) in candidates)
            {
                if (string.IsNullOrEmpty(guid)) continue;
                var type = GameDomain.ResolveScript(guid, fileId);
                if (type != null && ScriptMessages.HasOnValidate(type))
                    matching.Add((guid, fileId));
            }
            return matching;
        }

        /// <summary>Returns the subset of <paramref name="candidates"/> whose resolved script type
        /// implements <see cref="ISerializationCallbackReceiver"/>.</summary>
        internal static List<(string Guid, long FileId)> FilterSerializationCallbackScripts(
            IEnumerable<(string Guid, long FileId)> candidates)
        {
            var matching = new List<(string Guid, long FileId)>();
            if (candidates == null) return matching;
            foreach (var (guid, fileId) in candidates)
            {
                if (string.IsNullOrEmpty(guid)) continue;
                var type = GameDomain.ResolveScript(guid, fileId);
                if (type != null && SerializationRules.HasSerializationCallback(type))
                    matching.Add((guid, fileId));
            }
            return matching;
        }

        /// <summary>Decodes a flattened <c>UYB2</c> file and runs <see cref="ValidateDocuments"/>.</summary>
        internal static unsafe List<ValidatedFieldPatch> ValidateUyb2File(
            string uyb2Path, string kind, string guid, string path)
        {
            if (string.IsNullOrEmpty(uyb2Path) || !File.Exists(uyb2Path))
                return new List<ValidatedFieldPatch>();
            byte[] bytes = File.ReadAllBytes(uyb2Path);
            if (bytes.Length == 0)
                return new List<ValidatedFieldPatch>();
            List<YDocument> docs;
            fixed (byte* ptr = bytes)
                docs = YBinary.DecodeDocuments(ptr, bytes.Length);
            return ValidateDocuments(docs, kind, guid, path);
        }

        /// <summary>Builds an isolated in-memory graph from flattened <paramref name="documents"/>,
        /// snapshots every script object (and writable native object) before <c>OnValidate</c>,
        /// executes <c>OnValidate</c> in document order, and returns YAML field patches containing
        /// only keys whose serialized representation changed.</summary>
        internal static List<ValidatedFieldPatch> ValidateDocuments(
            List<YDocument> documents, string kind, string guid, string path)
        {
            var patches = new List<ValidatedFieldPatch>();
            if (documents == null || documents.Count == 0 || !Application.isEditor)
                return patches;

            var graphKind = kind switch
            {
                "prefab" => ObjectGraphBuilder.Kind.PrefabAsset,
                "scene" => ObjectGraphBuilder.Kind.Scene,
                _ => ObjectGraphBuilder.Kind.Asset,
            };
            SceneData tempScene = graphKind == ObjectGraphBuilder.Kind.Scene
                ? new SceneData
                {
                    Name = Path.GetFileNameWithoutExtension(path ?? ""),
                    Path = path ?? "",
                }
                : null;

            LoadedFile file = null;
            bool prevForceEditMode = Application.s_ForceEditModeForPrefabMerge;
            Application.s_ForceEditModeForPrefabMerge = true;
            try
            {
                file = ObjectGraphBuilder.Build(
                    documents,
                    path ?? "",
                    guid ?? "",
                    graphKind,
                    tempScene,
                    created: null,
                    deferScriptableCallbacks: true);
                if (file == null || file.Objects.Count == 0)
                    return patches;

                // Preserve document order for deterministic OnValidate execution and patching.
                var orderedObjects = new List<(long FileId, Object Obj)>(file.Objects.Count);
                var seenIds = new HashSet<long>();
                var localIds = new Dictionary<Object, long>(file.Objects.Count, ReferenceEqualityComparer.Instance);
                bool hasAnyOnValidate = false;
                Dictionary<long, HashSet<string>> replayedRootKeysById = null;

                for (int i = 0; i < documents.Count; i++)
                {
                    var doc = documents[i];
                    if (doc.Stripped || !seenIds.Add(doc.FileId)) continue;
                    if (!file.Objects.TryGetValue(doc.FileId, out var obj) || obj == null) continue;
                    localIds.TryAdd(obj, doc.FileId);
                    if (obj.m_Destroyed || obj.m_MissingScriptPlaceholder) continue;
                    orderedObjects.Add((doc.FileId, obj));
                    if ((obj is MonoBehaviour || obj is ScriptableObject)
                        && ScriptMessages.HasOnValidate(obj.GetType()))
                    {
                        hasAnyOnValidate = true;
                    }
                    if (obj is MonoBehaviour
                        && doc.Body.Get(PrefabLinks.ModificationLayers) is { Kind: YKind.Map } modLayers
                        && modLayers.Get("replay") is { Kind: YKind.Seq, Items: { Length: > 0 } } replayLayers
                        && PrefabModificationReplay.NeedsReplay(obj.GetType(), modLayers, replayLayers))
                    {
                        replayedRootKeysById ??= new Dictionary<long, HashSet<string>>();
                        replayedRootKeysById[doc.FileId] = PrefabModificationReplay.CollectTouchedRootKeys(replayLayers, obj.GetType());
                    }
                }

                if (!hasAnyOnValidate && replayedRootKeysById == null)
                    return patches;

                // Include any secondary objects registered into file.Objects so local references resolve.
                foreach (var kv in file.Objects)
                {
                    if (kv.Value != null)
                        localIds.TryAdd(kv.Value, kv.Key);
                }

                var locations = new AssetDatabaseRuntime.Locations();
                var scratch = new StringBuilder(512);

                // 1. Snapshot serialized fields BEFORE OnValidate (no runtime-instanced clones exist yet).
                var beforeSnapshots = new List<(long FileId, Object Obj, bool IsScript, YText BodyMap)>(orderedObjects.Count);
                for (int i = 0; i < orderedObjects.Count; i++)
                {
                    var (fileId, obj) = orderedObjects[i];
                    if (!TrySnapshotObject(obj, fileId, localIds, locations, references: null, scratch, out bool isScript, out var bodyMap))
                        continue;
                    beforeSnapshots.Add((fileId, obj, isScript, bodyMap));
                }

                // 2. Run OnValidate in document order, suppressing dirty flags on project assets.
                EditorHooks.Current.RunAssetLoadCallbacks(file.Objects.Values, () =>
                {
                    for (int i = 0; i < orderedObjects.Count; i++)
                    {
                        var (_, obj) = orderedObjects[i];
                        if (obj == null || obj.m_Destroyed) continue;
                        if ((obj is MonoBehaviour || obj is ScriptableObject)
                            && ScriptMessages.HasOnValidate(obj.GetType()))
                        {
                            ScriptMessages.Validate(obj);
                        }
                    }
                });

                // Collect runtime-instanced material clones created by `Renderer.material` during
                // OnValidate so they emit UnlocatedReference and never overwrite persistent
                // `m_Materials` entries with `{fileID: 0}`.
                HashSet<Material> ownedMaterials = null;
                for (int i = 0; i < orderedObjects.Count; i++)
                {
                    if (orderedObjects[i].Obj is Renderer renderer && renderer.m_OwnedMaterials.Count > 0)
                    {
                        ownedMaterials ??= new HashSet<Material>(ReferenceEqualityComparer.Instance);
                        foreach (var mat in renderer.m_OwnedMaterials)
                            if (mat != null) ownedMaterials.Add(mat);
                    }
                }

                Func<Object, string> afterReferenceOverride = o =>
                {
                    if (o is Mesh mesh && mesh.m_InstanceOwnerId != 0)
                        return UnityYamlWriter.Writer.UnlocatedReference;
                    if (ownedMaterials != null && o is Material mat && ownedMaterials.Contains(mat))
                        return UnityYamlWriter.Writer.UnlocatedReference;
                    return null;
                };

                // 3. Snapshot AFTER OnValidate and emit ONLY changed/added keys per object.
                for (int i = 0; i < beforeSnapshots.Count; i++)
                {
                    var (fileId, obj, isScript, beforeMap) = beforeSnapshots[i];
                    if (obj == null || obj.m_Destroyed) continue;
                    if (!TrySnapshotObject(obj, fileId, localIds, locations, afterReferenceOverride, scratch, out _, out var afterMap))
                        continue;

                    var skipKeys = isScript
                        ? s_ScriptHeaderKeys
                        : (obj is GameObject ? s_GameObjectHeaderKeys : s_NativeComponentHeaderKeys);

                    YText patchMap = null;
                    HashSet<string> replayedKeys = null;
                    replayedRootKeysById?.TryGetValue(fileId, out replayedKeys);
                    for (int k = 0; k < afterMap.Keys.Count; k++)
                    {
                        string key = afterMap.Keys[k];
                        if (skipKeys.Contains(key)) continue;
                        var afterVal = afterMap.Values[k];
                        var beforeVal = beforeMap.Get(key);
                        bool forceReplayKey = replayedKeys != null && replayedKeys.Contains(key);
                        if (!forceReplayKey && beforeVal != null && YTextEquals(beforeVal, afterVal))
                            continue;
                        if (ContainsUnlocatedReference(afterVal))
                            continue;
                        patchMap ??= YText.Map();
                        patchMap.Set(key, afterVal);
                    }

                    if (patchMap != null && patchMap.Keys.Count > 0)
                    {
                        string yaml = UnityYamlText.WriteTopLevel(patchMap);
                        if (!string.IsNullOrEmpty(yaml))
                            patches.Add(new ValidatedFieldPatch(fileId, yaml));
                    }
                }
            }
            finally
            {
                Application.s_ForceEditModeForPrefabMerge = prevForceEditMode;
                CleanupTemporaryFile(file);
            }

            return patches;
        }

        static bool TrySnapshotObject(
            Object obj,
            long fileId,
            Dictionary<Object, long> localIds,
            AssetDatabaseRuntime.Locations locations,
            Func<Object, string> references,
            StringBuilder scratch,
            out bool isScript,
            out YText bodyMap)
        {
            isScript = false;
            bodyMap = null;
            if (obj == null || obj.m_Destroyed || obj.m_MissingScriptPlaceholder)
                return false;

            if (obj is MonoBehaviour || obj is ScriptableObject)
            {
                isScript = true;
                scratch.Clear();
                scratch.Append("MonoBehaviour:\n");
                var writer = new UnityYamlWriter.Writer(scratch, localIds, null, references, locations);
                writer.ScriptBody(obj);
                var parsed = UnityYamlText.ParseTopLevel(scratch.ToString());
                if (parsed == null || parsed.Kind != YKind.Map || parsed.Values.Count == 0)
                    return false;
                bodyMap = parsed.Values[0];
            }
            else if (obj is GameObject || (obj is Component comp && ImportedPrefabDocuments.Writable(comp.GetType())))
            {
                string docText = ImportedPrefabDocuments.Document(
                    obj, fileId, localIds, null, located: null, locations: locations, references: references);
                if (string.IsNullOrEmpty(docText))
                    return false;
                var docs = UnityYamlText.Parse(ImportedPrefabDocuments.YamlHeader + docText);
                if (docs == null || docs.Count == 0 || docs[0].Body == null)
                    return false;
                bodyMap = docs[0].Body;
            }
            else
            {
                return false;
            }

            return bodyMap != null && bodyMap.Kind == YKind.Map;
        }

        static bool YTextEquals(YText a, YText b)
        {
            if (ReferenceEquals(a, b)) return true;
            if (a == null || b == null) return false;
            if (a.Kind != b.Kind) return false;
            switch (a.Kind)
            {
                case YKind.Scalar:
                    return string.Equals(a.Raw, b.Raw, StringComparison.Ordinal);
                case YKind.Seq:
                    if (a.Items.Count != b.Items.Count) return false;
                    for (int i = 0; i < a.Items.Count; i++)
                        if (!YTextEquals(a.Items[i], b.Items[i])) return false;
                    return true;
                case YKind.Map:
                    if (a.Flow && b.Flow && a.Raw != null && b.Raw != null)
                        return string.Equals(a.Raw, b.Raw, StringComparison.Ordinal);
                    if (a.Keys.Count != b.Keys.Count) return false;
                    for (int i = 0; i < a.Keys.Count; i++)
                    {
                        if (!string.Equals(a.Keys[i], b.Keys[i], StringComparison.Ordinal))
                            return false;
                        if (!YTextEquals(a.Values[i], b.Values[i]))
                            return false;
                    }
                    return true;
                default:
                    return false;
            }
        }

        static bool ContainsUnlocatedReference(YText node)
        {
            if (node == null) return false;
            switch (node.Kind)
            {
                case YKind.Scalar:
                    return node.Raw != null
                        && node.Raw.Contains(UnityYamlWriter.Writer.UnlocatedReference, StringComparison.Ordinal);
                case YKind.Seq:
                    for (int i = 0; i < node.Items.Count; i++)
                        if (ContainsUnlocatedReference(node.Items[i])) return true;
                    return false;
                case YKind.Map:
                    if (node.Flow && node.Raw != null
                        && node.Raw.Contains(UnityYamlWriter.Writer.UnlocatedReference, StringComparison.Ordinal))
                    {
                        return true;
                    }
                    for (int i = 0; i < node.Values.Count; i++)
                        if (ContainsUnlocatedReference(node.Values[i])) return true;
                    return false;
                default:
                    return false;
            }
        }

        /// <summary>Releases temporary validation objects and their native resources without
        /// firing user lifecycle callbacks (<c>OnDisable</c>/<c>OnDestroy</c>), since they were
        /// never awakened.</summary>
        static void CleanupTemporaryFile(LoadedFile file)
        {
            if (file == null) return;
            foreach (var obj in file.Objects.Values)
            {
                if (obj == null) continue;
                try
                {
                    if (obj is Shader shader)
                        Shader.Unregister(shader);
                    obj.MarkDestroyed();
                }
                catch
                {
                    // Best-effort cleanup of throwaway validation instances.
                }
            }
        }
    }
}
