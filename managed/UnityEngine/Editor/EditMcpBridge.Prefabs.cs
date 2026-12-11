using System;
using System.Collections.Generic;
using System.IO;
using System.Text.Json;
using System.Text.Json.Nodes;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using Object = UnityEngine.Object;

namespace Unbound.Runtime
{
    internal static partial class EditMcpBridge
    {
        sealed class PrefabEditSession
        {
            internal string SessionId;
            internal string AssetPath;
            internal GameObject Root;
        }

        static readonly Dictionary<string, PrefabEditSession> s_PrefabEditSessions = new Dictionary<string, PrefabEditSession>(StringComparer.Ordinal);
        static string s_LatestPrefabEditSessionId;

        internal static void CloseAllPrefabEditSessions(bool save)
        {
            foreach (var session in new List<PrefabEditSession>(s_PrefabEditSessions.Values))
            {
                try
                {
                    if (session.Root != null && !session.Root.m_Destroyed)
                    {
                        if (save) PrefabUtility.SaveAsPrefabAsset(session.Root, session.AssetPath);
                        PrefabUtility.UnloadPrefabContents(session.Root);
                    }
                }
                catch (Exception e) { Debug.LogWarning($"Unbound: closing prefab stage '{session.AssetPath}': {e.Message}"); }
            }
            s_PrefabEditSessions.Clear();
            s_LatestPrefabEditSessionId = null;
        }

        // ── Section 5: Prefabs ────────────────────────────────────────────────────────────────

        static JsonNode HandlePrefabInstantiate(JsonElement args)
        {
            string assetPath = RequireString(args, "assetPath").Replace('\\', '/');
            var prefabAsset = AssetDatabase.LoadAssetAtPath<GameObject>(assetPath);
            if (prefabAsset == null)
                throw new McpError("not_found", $"Prefab asset not found at '{assetPath}'.");

            string name = GetString(args, "name");
            string parentId = GetString(args, "parentId");
            string sceneArg = GetString(args, "scene");
            GameObject parentGo = !string.IsNullOrEmpty(parentId) ? RequireGameObject(parentId, "parentId") : null;
            SceneData targetScene = parentGo != null
                ? SceneRegistry.Get(parentGo.m_Scene)
                : ResolveScene(sceneArg, requireLoaded: true);

            int undoGroup = BeginToolUndo(args, $"Instantiate {prefabAsset.name}");
            Object instObj = parentGo != null
                ? PrefabUtility.InstantiatePrefab(prefabAsset, parentGo.transform)
                : PrefabUtility.InstantiatePrefab(prefabAsset, new UnityEngine.SceneManagement.Scene(targetScene.Handle));
            if (instObj is not GameObject instGo)
                throw new McpError("invalid_operation", $"Failed to instantiate prefab '{assetPath}'.");

            if (!string.IsNullOrEmpty(name))
            {
                instGo.name = name;
                PrefabUtility.RecordPrefabInstancePropertyModifications(instGo);
            }
            ApplyOptionalTransform(instGo.transform, args, localByDefault: parentGo != null);
            Undo.RegisterCreatedObjectUndo(instGo, $"Instantiate {prefabAsset.name}");
            EndToolUndo(undoGroup);
            MarkObjectSceneDirty(instGo);
            return SerializeGameObjectSummary(instGo);
        }

        static JsonNode HandlePrefabOverridesGet(JsonElement args)
        {
            var go = RequireGameObject(RequireString(args, "id"));
            if (!PrefabUtility.IsPartOfPrefabInstance(go))
                throw new McpError("invalid_argument", $"GameObject '{go.name}' is not part of a prefab instance.");

            var root = PrefabUtility.GetNearestPrefabInstanceRoot(go) ?? go;
            string assetPath = PrefabUtility.GetPrefabAssetPathOfNearestInstanceRoot(root);
            bool hasOverrides = PrefabUtility.HasPrefabInstanceAnyOverrides(root, includeDefaultOverrides: false);

            var propMods = new JsonArray();
            var mods = PrefabUtility.GetPropertyModifications(root);
            if (mods != null)
            {
                foreach (var m in mods)
                {
                    if (m == null) continue;
                    propMods.Add(new JsonObject
                    {
                        ["targetName"] = m.target != null ? m.target.name : null,
                        ["targetType"] = m.target != null ? m.target.GetType().Name : null,
                        ["propertyPath"] = m.propertyPath ?? "",
                        ["value"] = m.value,
                        ["objectReference"] = SerializeObjectReference(m.objectReference),
                    });
                }
            }

            var objOverrides = new JsonArray();
            foreach (var ov in PrefabUtility.GetObjectOverrides(root, includeDefaultOverrides: false))
            {
                objOverrides.Add(new JsonObject
                {
                    ["instanceObjectId"] = MakeHandle(ov.instanceObject),
                    ["instanceObjectName"] = ov.instanceObject?.name ?? "",
                    ["instanceObjectType"] = ov.instanceObject?.GetType().Name ?? "",
                });
            }

            var addedComps = new JsonArray();
            foreach (var ac in PrefabUtility.GetAddedComponents(root))
            {
                addedComps.Add(new JsonObject
                {
                    ["componentId"] = MakeHandle(ac.instanceComponent),
                    ["type"] = ac.instanceComponent?.GetType().FullName ?? "",
                    ["gameObjectId"] = MakeHandle(ac.instanceComponent?.gameObject),
                });
            }

            var removedComps = new JsonArray();
            foreach (var rc in PrefabUtility.GetRemovedComponents(root))
            {
                removedComps.Add(new JsonObject
                {
                    ["containingGameObjectId"] = MakeHandle(rc.containingInstanceGameObject),
                    ["assetComponentType"] = rc.assetComponent?.GetType().FullName ?? "",
                });
            }

            var addedGos = new JsonArray();
            foreach (var ago in PrefabUtility.GetAddedGameObjects(root))
            {
                addedGos.Add(new JsonObject
                {
                    ["gameObjectId"] = MakeHandle(ago.instanceGameObject),
                    ["name"] = ago.instanceGameObject?.name ?? "",
                });
            }

            return new JsonObject
            {
                ["rootId"] = MakeHandle(root),
                ["prefabAssetPath"] = assetPath,
                ["hasOverrides"] = hasOverrides,
                ["propertyModifications"] = propMods,
                ["objectOverrides"] = objOverrides,
                ["addedComponents"] = addedComps,
                ["removedComponents"] = removedComps,
                ["addedGameObjects"] = addedGos,
            };
        }

        static JsonNode HandlePrefabOverrideApply(JsonElement args)
        {
            RequireEditMode("prefab_override_apply");
            var go = RequireGameObject(RequireString(args, "id"));
            if (!PrefabUtility.IsPartOfPrefabInstance(go))
                throw new McpError("invalid_argument", $"GameObject '{go.name}' is not part of a prefab instance.");

            var root = PrefabUtility.GetNearestPrefabInstanceRoot(go) ?? go;
            string assetPath = PrefabUtility.GetPrefabAssetPathOfNearestInstanceRoot(root);
            string targetId = GetString(args, "targetId");
            string propPath = GetString(args, "propertyPath");

            if (!string.IsNullOrEmpty(targetId) && !string.IsNullOrEmpty(propPath))
            {
                var targetObj = RequireObject(targetId, "targetId");
                using var so = new SerializedObject(targetObj);
                so.Update();
                var prop = so.FindProperty(propPath);
                if (prop == null)
                    throw new McpError("not_found", $"Property '{propPath}' not found on target '{targetId}'.");
                PrefabUtility.ApplyPropertyOverride(prop, assetPath, InteractionMode.UserAction);
            }
            else if (!string.IsNullOrEmpty(targetId))
            {
                var targetObj = RequireObject(targetId, "targetId");
                PrefabUtility.ApplyObjectOverride(targetObj, assetPath, InteractionMode.UserAction);
            }
            else
            {
                PrefabUtility.ApplyPrefabInstance(root, InteractionMode.UserAction);
            }

            MarkObjectSceneDirty(root);
            return HandlePrefabOverridesGet(args);
        }

        static JsonNode HandlePrefabOverrideRevert(JsonElement args)
        {
            RequireEditMode("prefab_override_revert");
            var go = RequireGameObject(RequireString(args, "id"));
            if (!PrefabUtility.IsPartOfPrefabInstance(go))
                throw new McpError("invalid_argument", $"GameObject '{go.name}' is not part of a prefab instance.");

            var root = PrefabUtility.GetNearestPrefabInstanceRoot(go) ?? go;
            string targetId = GetString(args, "targetId");
            string propPath = GetString(args, "propertyPath");

            if (!string.IsNullOrEmpty(targetId) && !string.IsNullOrEmpty(propPath))
            {
                var targetObj = RequireObject(targetId, "targetId");
                using var so = new SerializedObject(targetObj);
                so.Update();
                var prop = so.FindProperty(propPath);
                if (prop == null)
                    throw new McpError("not_found", $"Property '{propPath}' not found on target '{targetId}'.");
                PrefabUtility.RevertPropertyOverride(prop, InteractionMode.UserAction);
            }
            else if (!string.IsNullOrEmpty(targetId))
            {
                var targetObj = RequireObject(targetId, "targetId");
                PrefabUtility.RevertObjectOverride(targetObj, InteractionMode.UserAction);
            }
            else
            {
                PrefabUtility.RevertPrefabInstance(root, InteractionMode.UserAction);
            }

            MarkObjectSceneDirty(root);
            return HandlePrefabOverridesGet(args);
        }

        static JsonNode HandlePrefabCreate(JsonElement args)
        {
            RequireEditMode("prefab_create");
            var go = RequireGameObject(RequireString(args, "gameObjectId"), "gameObjectId");
            string assetPath = RequireString(args, "assetPath").Replace('\\', '/');
            if (!assetPath.EndsWith(".prefab", StringComparison.OrdinalIgnoreCase))
                throw new McpError("invalid_argument", $"Prefab assetPath must end with '.prefab', got '{assetPath}'.");
            EnsureParentFolderExists(assetPath);

            bool connect = GetBool(args, "connect") ?? true;
            bool ok;
            GameObject prefabAsset = connect
                ? PrefabUtility.SaveAsPrefabAssetAndConnect(go, assetPath, InteractionMode.UserAction, out ok)
                : PrefabUtility.SaveAsPrefabAsset(go, assetPath, out ok);

            if (!ok || prefabAsset == null)
                throw new McpError("save_failed", $"Failed to create prefab asset at '{assetPath}'.");

            MarkObjectSceneDirty(go);
            return new JsonObject
            {
                ["assetPath"] = assetPath,
                ["guid"] = AssetDatabase.AssetPathToGUID(assetPath),
                ["isVariant"] = PrefabUtility.IsPartOfVariantPrefab(prefabAsset),
                ["connected"] = connect,
                ["gameObject"] = SerializeGameObjectSummary(go),
            };
        }

        static JsonNode HandlePrefabUnpack(JsonElement args)
        {
            RequireEditMode("prefab_unpack");
            var go = RequireGameObject(RequireString(args, "id"));
            if (!PrefabUtility.IsPartOfPrefabInstance(go))
                throw new McpError("invalid_argument", $"GameObject '{go.name}' is not part of a prefab instance.");

            var root = PrefabUtility.GetOutermostPrefabInstanceRoot(go) ?? go;
            string modeStr = GetString(args, "mode", "OutermostRoot");
            var mode = string.Equals(modeStr, "Completely", StringComparison.OrdinalIgnoreCase)
                ? PrefabUnpackMode.Completely
                : PrefabUnpackMode.OutermostRoot;

            PrefabUtility.UnpackPrefabInstance(root, mode, InteractionMode.UserAction);
            MarkObjectSceneDirty(root);
            return SerializeGameObjectSummary(root);
        }

        static JsonNode HandlePrefabEditOpen(JsonElement args)
        {
            RequireEditMode("prefab_edit_open");
            string assetPath = RequireString(args, "assetPath").Replace('\\', '/');
            if (!AssetDatabase.AssetPathExists(assetPath))
                throw new McpError("not_found", $"Prefab asset '{assetPath}' does not exist.");

            var root = PrefabUtility.LoadPrefabContents(assetPath);
            if (root == null)
                throw new McpError("invalid_operation", $"Failed to load prefab contents for '{assetPath}'.");

            string sessionId = "prefab_" + Guid.NewGuid().ToString("N").Substring(0, 12);
            var session = new PrefabEditSession
            {
                SessionId = sessionId,
                AssetPath = assetPath,
                Root = root,
            };
            s_PrefabEditSessions[sessionId] = session;
            s_LatestPrefabEditSessionId = sessionId;

            return new JsonObject
            {
                ["sessionId"] = sessionId,
                ["assetPath"] = assetPath,
                ["rootId"] = MakeHandle(root),
                ["hierarchy"] = SerializeGameObjectNode(root, 0, int.MaxValue, includeComponents: true),
            };
        }

        static JsonNode HandlePrefabEditSave(JsonElement args)
        {
            RequireEditMode("prefab_edit_save");
            var session = ResolvePrefabEditSession(args);
            string targetPath = GetString(args, "assetPath", session.AssetPath)?.Replace('\\', '/') ?? session.AssetPath;
            EnsureParentFolderExists(targetPath);
            var saved = PrefabUtility.SaveAsPrefabAsset(session.Root, targetPath, out bool success);
            if (!success || saved == null)
                throw new McpError("save_failed", $"Failed to save edited prefab to '{targetPath}'.");
            session.AssetPath = targetPath;
            return new JsonObject
            {
                ["sessionId"] = session.SessionId,
                ["assetPath"] = targetPath,
                ["guid"] = AssetDatabase.AssetPathToGUID(targetPath),
                ["saved"] = true,
            };
        }

        static JsonNode HandlePrefabEditClose(JsonElement args)
        {
            RequireEditMode("prefab_edit_close");
            var session = ResolvePrefabEditSession(args);
            bool save = GetBool(args, "save") ?? false;
            if (save)
            {
                PrefabUtility.SaveAsPrefabAsset(session.Root, session.AssetPath, out bool success);
                if (!success)
                    throw new McpError("save_failed", $"Failed to save prefab '{session.AssetPath}' before closing.");
            }
            PrefabUtility.UnloadPrefabContents(session.Root);
            s_PrefabEditSessions.Remove(session.SessionId);
            if (s_LatestPrefabEditSessionId == session.SessionId)
            {
                s_LatestPrefabEditSessionId = null;
                foreach (var remainingKey in s_PrefabEditSessions.Keys)
                    s_LatestPrefabEditSessionId = remainingKey;
            }

            return new JsonObject
            {
                ["sessionId"] = session.SessionId,
                ["assetPath"] = session.AssetPath,
                ["saved"] = save,
                ["closed"] = true,
            };
        }

        static PrefabEditSession ResolvePrefabEditSession(JsonElement args)
        {
            string id = GetString(args, "sessionId") ?? s_LatestPrefabEditSessionId;
            if (string.IsNullOrEmpty(id) || !s_PrefabEditSessions.TryGetValue(id, out var session))
                throw new McpError("not_found", "No open prefab edit session found. Call prefab_edit_open first.");
            if (session.Root == null || session.Root.m_Destroyed)
            {
                s_PrefabEditSessions.Remove(id);
                throw new McpError("stale_object_handle", $"Prefab edit session '{id}' root was destroyed.");
            }
            return session;
        }
    }
}
