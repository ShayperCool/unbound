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
                }

                if (!hasAnyOnValidate)
                    return patches;

                // Include any secondary objects registered into file.Objects so local references resolve.
                foreach (var kv in file.Objects)
                {
                    if (kv.Value != null)
                        localIds.TryAdd(kv.Value, kv.Key);
                }

                var located = new Dictionary<Object, string>(ReferenceEqualityComparer.Instance);
                var locations = new AssetDatabaseRuntime.Locations();

                // 1. Snapshot serialized fields BEFORE OnValidate.
                var beforeSnapshots = new List<(long FileId, Object Obj, bool IsScript, Dictionary<string, string> Fields)>();
                for (int i = 0; i < orderedObjects.Count; i++)
                {
                    var (fileId, obj) = orderedObjects[i];
                    if (!TrySnapshotObject(obj, fileId, localIds, located, locations, out bool isScript, out var fields, out _))
                        continue;
                    beforeSnapshots.Add((fileId, obj, isScript, fields));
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

                // 3. Snapshot AFTER OnValidate and emit ONLY changed/added keys per object.
                for (int i = 0; i < beforeSnapshots.Count; i++)
                {
                    var (fileId, obj, isScript, beforeFields) = beforeSnapshots[i];
                    if (obj == null || obj.m_Destroyed) continue;
                    if (!TrySnapshotObject(obj, fileId, localIds, located, locations, out _, out var afterFields, out var afterMap))
                        continue;

                    var skipKeys = isScript
                        ? s_ScriptHeaderKeys
                        : (obj is GameObject ? s_GameObjectHeaderKeys : s_NativeComponentHeaderKeys);

                    var patchMap = YText.Map();
                    for (int k = 0; k < afterMap.Keys.Count; k++)
                    {
                        string key = afterMap.Keys[k];
                        if (skipKeys.Contains(key)) continue;
                        if (!afterFields.TryGetValue(key, out string afterText)) continue;
                        if (beforeFields.TryGetValue(key, out string beforeText)
                            && string.Equals(beforeText, afterText, StringComparison.Ordinal))
                        {
                            continue;
                        }
                        if (afterText.Contains(UnityYamlWriter.Writer.UnlocatedReference, StringComparison.Ordinal))
                            continue;
                        patchMap.Set(key, afterMap.Values[k]);
                    }

                    if (patchMap.Keys.Count > 0)
                    {
                        string yaml = UnityYamlText.WriteTopLevel(patchMap);
                        if (!string.IsNullOrEmpty(yaml))
                            patches.Add(new ValidatedFieldPatch(fileId, yaml));
                    }
                }
            }
            finally
            {
                CleanupTemporaryFile(file);
            }

            return patches;
        }

        static bool TrySnapshotObject(
            Object obj,
            long fileId,
            Dictionary<Object, long> localIds,
            Dictionary<Object, string> located,
            AssetDatabaseRuntime.Locations locations,
            out bool isScript,
            out Dictionary<string, string> canonicalByKey,
            out YText bodyMap)
        {
            isScript = false;
            canonicalByKey = null;
            bodyMap = null;
            if (obj == null || obj.m_Destroyed || obj.m_MissingScriptPlaceholder)
                return false;

            if (obj is MonoBehaviour || obj is ScriptableObject)
            {
                isScript = true;
                var sb = new StringBuilder(256);
                sb.Append("MonoBehaviour:\n");
                var writer = new UnityYamlWriter.Writer(sb, localIds, null, null, locations);
                writer.ScriptBody(obj);
                var parsed = UnityYamlText.ParseTopLevel(sb.ToString());
                if (parsed == null || parsed.Kind != YKind.Map || parsed.Values.Count == 0)
                    return false;
                bodyMap = parsed.Values[0];
            }
            else if (obj is GameObject || (obj is Component comp && ImportedPrefabDocuments.Writable(comp.GetType())))
            {
                string docText = ImportedPrefabDocuments.Document(obj, fileId, localIds, null, located);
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

            if (bodyMap == null || bodyMap.Kind != YKind.Map)
                return false;

            canonicalByKey = new Dictionary<string, string>(bodyMap.Keys.Count, StringComparer.Ordinal);
            for (int i = 0; i < bodyMap.Keys.Count; i++)
            {
                var single = YText.Map();
                single.Add(bodyMap.Keys[i], bodyMap.Values[i]);
                canonicalByKey[bodyMap.Keys[i]] = UnityYamlText.WriteTopLevel(single);
            }
            return true;
        }

        /// <summary>Releases temporary validation objects without firing user lifecycle callbacks
        /// (<c>OnDisable</c>/<c>OnDestroy</c>), since they were never awakened.</summary>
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
                    obj.m_Destroyed = true;
                    if (obj is Component comp)
                        comp.OnEngineDestroy();
                    ObjectRegistry.Unregister(obj);
                    EditorHooks.Current.ForgetDestroyed(obj.m_InstanceID);
                }
                catch
                {
                    // Best-effort cleanup of throwaway validation instances.
                }
            }
        }
    }
}
