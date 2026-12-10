using System;
using System.Collections.Generic;
using System.Text.Json;
using System.Text.Json.Nodes;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;
using Object = UnityEngine.Object;

namespace Unbound.Runtime
{
    internal static partial class EditMcpBridge
    {
        static int? s_ExplicitUndoGroup;

        static int BeginToolUndo(JsonElement args, string defaultName)
        {
            string groupName = GetString(args, "undoGroupName", defaultName);
            if (!s_ExplicitUndoGroup.HasValue)
                Undo.IncrementCurrentGroup();
            int group = Undo.GetCurrentGroup();
            Undo.SetCurrentGroupName(groupName);
            return group;
        }

        static void EndToolUndo(int group)
        {
            if (!s_ExplicitUndoGroup.HasValue)
                Undo.CollapseUndoOperations(group);
        }

        // ── Section 4: GameObjects, Transforms, Components, Undo ──────────────────────────────

        static JsonNode HandleGameObjectCreate(JsonElement args)
        {
            string name = GetString(args, "name");
            string primitiveStr = GetString(args, "primitive");
            string parentId = GetString(args, "parentId");
            string sceneArg = GetString(args, "scene");

            GameObject parentGo = !string.IsNullOrEmpty(parentId) ? RequireGameObject(parentId, "parentId") : null;
            SceneData targetScene = parentGo != null
                ? SceneRegistry.Get(parentGo.m_Scene)
                : ResolveScene(sceneArg, requireLoaded: true);

            int undoGroup = BeginToolUndo(args, string.IsNullOrEmpty(primitiveStr) ? "Create GameObject" : $"Create {primitiveStr}");
            GameObject go;
            if (!string.IsNullOrEmpty(primitiveStr))
            {
                if (!Enum.TryParse<PrimitiveType>(primitiveStr, ignoreCase: true, out var prim))
                    throw new McpError("invalid_argument", $"Unknown primitive '{primitiveStr}'. Expected Cube, Sphere, Capsule, Cylinder, Plane, or Quad.");
                go = GameObject.CreatePrimitive(prim);
                if (!string.IsNullOrEmpty(name)) go.name = name;
            }
            else
            {
                go = new GameObject(string.IsNullOrEmpty(name) ? "GameObject" : name);
            }

            if (targetScene != null && go.m_Scene != targetScene.Handle)
                SceneRegistry.MoveToScene(go, targetScene);

            if (parentGo != null)
                go.transform.SetParent(parentGo.transform, worldPositionStays: false);

            ApplyOptionalTransform(go.transform, args, localByDefault: parentGo != null);

            if (GetBool(args, "active") is bool activeVal)
                go.SetActive(activeVal);
            if (GetString(args, "tag") is string tagVal)
            {
                ValidateTagExists(tagVal);
                go.tag = tagVal;
            }
            if (TryProp(args, "layer", out var layerEl) && layerEl.ValueKind != JsonValueKind.Null)
                go.layer = ParseLayer(layerEl);

            Undo.RegisterCreatedObjectUndo(go, GetString(args, "undoGroupName", "Create GameObject"));
            EndToolUndo(undoGroup);
            MarkObjectSceneDirty(go);
            return SerializeGameObjectSummary(go);
        }

        static JsonNode HandleGameObjectDuplicate(JsonElement args)
        {
            var src = RequireGameObject(RequireString(args, "id"));
            string newName = GetString(args, "name");
            string parentId = GetString(args, "parentId");
            GameObject parentGo = !string.IsNullOrEmpty(parentId) ? RequireGameObject(parentId, "parentId") : src.transform.parent?.gameObject;

            int undoGroup = BeginToolUndo(args, "Duplicate GameObject");
            var clone = Object.Instantiate(src, parentGo != null ? parentGo.transform : null);
            clone.name = !string.IsNullOrEmpty(newName) ? newName : src.name;
            if (parentGo == null && SceneRegistry.Get(src.m_Scene) is SceneData srcScene && clone.m_Scene != srcScene.Handle)
                SceneRegistry.MoveToScene(clone, srcScene);
            Undo.RegisterCreatedObjectUndo(clone, GetString(args, "undoGroupName", "Duplicate GameObject"));
            EndToolUndo(undoGroup);
            MarkObjectSceneDirty(clone);
            return SerializeGameObjectSummary(clone);
        }

        static JsonNode HandleGameObjectDelete(JsonElement args)
        {
            var go = RequireGameObject(RequireString(args, "id"));
            var scene = SceneRegistry.Get(go.m_Scene);
            string name = go.name ?? "";
            string id = MakeHandle(go);

            int undoGroup = BeginToolUndo(args, "Delete GameObject");
            if (EditorSession.IsPlaying)
                Object.Destroy(go);
            else
                Undo.DestroyObjectImmediate(go);
            EndToolUndo(undoGroup);
            if (scene != null && !scene.IsPreview && !EditorSession.IsPlaying)
                EditorSceneManager.Dirty(scene);
            return new JsonObject
            {
                ["deleted"] = true,
                ["id"] = id,
                ["name"] = name,
            };
        }

        static JsonNode HandleGameObjectModify(JsonElement args)
        {
            var go = RequireGameObject(RequireString(args, "id"));
            int undoGroup = BeginToolUndo(args, "Modify GameObject");
            Undo.RecordObject(go, "Modify GameObject");

            if (GetString(args, "name") is string newName)
                go.name = newName;
            if (GetBool(args, "active") is bool activeVal)
                go.SetActive(activeVal);
            if (GetString(args, "tag") is string tagVal)
            {
                ValidateTagExists(tagVal);
                go.tag = tagVal;
            }
            if (TryProp(args, "layer", out var layerEl) && layerEl.ValueKind != JsonValueKind.Null)
                go.layer = ParseLayer(layerEl);

            if (TryProp(args, "parentId", out var parentEl))
            {
                bool worldStays = GetBool(args, "worldPositionStays") ?? true;
                if (parentEl.ValueKind == JsonValueKind.Null || (parentEl.ValueKind == JsonValueKind.String && string.IsNullOrEmpty(parentEl.GetString())))
                {
                    Undo.SetTransformParent(go.transform, null, worldStays, "Reparent GameObject");
                }
                else if (parentEl.ValueKind == JsonValueKind.String)
                {
                    var parentGo = RequireGameObject(parentEl.GetString(), "parentId");
                    if (parentGo == go || parentGo.transform.IsChildOf(go.transform))
                        throw new McpError("invalid_argument", "Cannot parent a GameObject to itself or one of its descendants.");
                    Undo.SetTransformParent(go.transform, parentGo.transform, worldStays, "Reparent GameObject");
                }
                else
                {
                    throw new McpError("type_mismatch", "'parentId' must be a GameObject handle string or null.");
                }
            }

            if (GetInt(args, "siblingIndex") is int siblingIdx)
                Undo.SetSiblingIndex(go.transform, siblingIdx, "Reorder Sibling");

            if (GetBool(args, "select") == true)
                Selection.activeGameObject = go;

            EndToolUndo(undoGroup);
            MarkObjectSceneDirty(go);
            return SerializeGameObjectSummary(go);
        }

        static JsonNode HandleTransformGet(JsonElement args)
        {
            var go = RequireGameObject(RequireString(args, "id"));
            var t = go.transform;
            return new JsonObject
            {
                ["id"] = MakeHandle(go),
                ["transformId"] = MakeHandle(t),
                ["position"] = ToJson(t.position),
                ["localPosition"] = ToJson(t.localPosition),
                ["rotation"] = ToJson(t.rotation),
                ["localRotation"] = ToJson(t.localRotation),
                ["eulerAngles"] = ToJson(t.eulerAngles),
                ["localEulerAngles"] = ToJson(t.localEulerAngles),
                ["localScale"] = ToJson(t.localScale),
                ["lossyScale"] = ToJson(t.lossyScale),
                ["forward"] = ToJson(t.forward),
                ["up"] = ToJson(t.up),
                ["right"] = ToJson(t.right),
            };
        }

        static JsonNode HandleTransformSet(JsonElement args)
        {
            var go = RequireGameObject(RequireString(args, "id"));
            var t = go.transform;
            string space = GetString(args, "space", "local")?.ToLowerInvariant() ?? "local";
            if (space != "local" && space != "world")
                throw new McpError("invalid_argument", $"Parameter 'space' must be 'local' or 'world', got '{space}'.");

            int undoGroup = BeginToolUndo(args, "Transform Set");
            Undo.RecordObject(t, "Transform Set");
            ApplyOptionalTransform(t, args, localByDefault: space == "local");
            EndToolUndo(undoGroup);
            MarkObjectSceneDirty(go);
            return HandleTransformGet(args);
        }

        static void ApplyOptionalTransform(Transform t, JsonElement args, bool localByDefault)
        {
            if (GetVector3(args, "position") is Vector3 pos)
            {
                if (localByDefault) t.localPosition = pos;
                else t.position = pos;
            }
            if (GetVector3(args, "localPosition") is Vector3 lpos)
                t.localPosition = lpos;
            if (GetQuaternion(args, "rotation") is Quaternion rot)
            {
                if (localByDefault) t.localRotation = rot;
                else t.rotation = rot;
            }
            else if (GetVector3(args, "eulerAngles") is Vector3 euler)
            {
                if (localByDefault) t.localEulerAngles = euler;
                else t.eulerAngles = euler;
            }
            if (GetQuaternion(args, "localRotation") is Quaternion lrot)
                t.localRotation = lrot;
            else if (GetVector3(args, "localEulerAngles") is Vector3 leuler)
                t.localEulerAngles = leuler;
            if (GetVector3(args, "localScale") is Vector3 scale)
                t.localScale = scale;
        }

        static JsonNode HandleComponentAdd(JsonElement args)
        {
            var go = RequireGameObject(RequireString(args, "gameObjectId"), "gameObjectId");
            string typeName = RequireString(args, "type");
            var type = ResolveType(typeName, typeof(Component));
            if (type.IsAbstract)
                throw new McpError("invalid_argument", $"Cannot add abstract component type '{type.FullName}'.");

            int undoGroup = BeginToolUndo(args, $"Add {type.Name}");
            var comp = EditorSession.IsPlaying ? go.AddComponent(type) : Undo.AddComponent(go, type);
            if (comp == null)
                throw new McpError("invalid_operation", $"Failed to add component '{type.FullName}' to '{go.name}'.");
            EndToolUndo(undoGroup);
            MarkObjectSceneDirty(go);
            return SerializeComponentSummary(comp, go.GetComponentIndex(comp));
        }

        static JsonNode HandleComponentRemove(JsonElement args)
        {
            var comp = RequireComponent(RequireString(args, "id"));
            if (comp is Transform)
                throw new McpError("invalid_operation", "Cannot remove the Transform component from a GameObject.");
            var go = comp.gameObject;
            string compType = comp.GetType().FullName ?? comp.GetType().Name;
            string id = MakeHandle(comp);

            int undoGroup = BeginToolUndo(args, $"Remove {comp.GetType().Name}");
            if (EditorSession.IsPlaying)
                Object.Destroy(comp);
            else
                Undo.DestroyObjectImmediate(comp);
            EndToolUndo(undoGroup);
            MarkObjectSceneDirty(go);
            return new JsonObject
            {
                ["removed"] = true,
                ["id"] = id,
                ["type"] = compType,
            };
        }

        static JsonNode HandleComponentSetEnabled(JsonElement args)
        {
            var comp = RequireComponent(RequireString(args, "id"));
            bool enabled = GetBool(args, "enabled")
                ?? throw new McpError("invalid_argument", "Missing required boolean parameter 'enabled'.");

            int undoGroup = BeginToolUndo(args, "Set Component Enabled");
            Undo.RecordObject(comp, "Set Component Enabled");
            if (comp is Behaviour b) b.enabled = enabled;
            else if (comp is Renderer r) r.enabled = enabled;
            else if (comp is Collider col) col.enabled = enabled;
            else throw new McpError("invalid_operation", $"Component type '{comp.GetType().Name}' does not have an 'enabled' property.");
            EndToolUndo(undoGroup);
            MarkObjectSceneDirty(comp);
            return SerializeComponentSummary(comp, comp.gameObject.GetComponentIndex(comp));
        }

        static JsonNode HandleComponentReorder(JsonElement args)
        {
            var comp = RequireComponent(RequireString(args, "id"));
            if (comp is Transform)
                throw new McpError("invalid_operation", "Transform is always pinned at component index 0 and cannot be reordered.");
            var go = comp.gameObject;
            int currentIdx = go.m_Components.IndexOf(comp);
            if (currentIdx <= 0)
                throw new McpError("not_found", "Component is not present in its GameObject's component list.");

            int targetIdx;
            if (GetInt(args, "targetIndex") is int explicitIdx)
            {
                targetIdx = explicitIdx;
            }
            else
            {
                string dir = GetString(args, "direction")?.ToLowerInvariant();
                targetIdx = dir switch
                {
                    "up" => currentIdx - 1,
                    "down" => currentIdx + 1,
                    _ => throw new McpError("invalid_argument", "Specify either 'direction' ('up' | 'down') or 'targetIndex' (>= 1)."),
                };
            }

            if (targetIdx < 1 || targetIdx >= go.m_Components.Count)
                throw new McpError("invalid_argument", $"Target component index {targetIdx} is out of valid range 1..{go.m_Components.Count - 1}.");

            if (targetIdx != currentIdx)
            {
                int from = currentIdx;
                int to = targetIdx;
                void Move(int srcIndex, int dstIndex)
                {
                    if (go == null || go.m_Destroyed) return;
                    if (srcIndex < 1 || srcIndex >= go.m_Components.Count) return;
                    dstIndex = Math.Clamp(dstIndex, 1, go.m_Components.Count - 1);
                    var item = go.m_Components[srcIndex];
                    go.m_Components.RemoveAt(srcIndex);
                    go.m_Components.Insert(dstIndex, item);
                    MarkObjectSceneDirty(go);
                }

                int undoGroup = BeginToolUndo(args, "Reorder Component");
                Move(from, to);
                Undo.RegisterOperation("Reorder Component", () => Move(to, from), () => Move(from, to));
                EndToolUndo(undoGroup);
            }

            var updated = new JsonArray();
            for (int i = 0; i < go.m_Components.Count; i++)
                if (go.m_Components[i] != null && !go.m_Components[i].m_Destroyed)
                    updated.Add(SerializeComponentSummary(go.m_Components[i], i));

            return new JsonObject
            {
                ["gameObjectId"] = MakeHandle(go),
                ["componentId"] = MakeHandle(comp),
                ["newIndex"] = go.m_Components.IndexOf(comp),
                ["components"] = updated,
            };
        }

        static JsonNode HandleUndoBeginGroup(JsonElement args)
        {
            string name = GetString(args, "name", "MCP Undo Group");
            Undo.IncrementCurrentGroup();
            int groupId = Undo.GetCurrentGroup();
            Undo.SetCurrentGroupName(name);
            s_ExplicitUndoGroup = groupId;
            return new JsonObject
            {
                ["groupId"] = groupId,
                ["name"] = name,
            };
        }

        static JsonNode HandleUndoEndGroup(JsonElement args)
        {
            int groupId = GetInt(args, "groupId") ?? s_ExplicitUndoGroup ?? Undo.GetCurrentGroup();
            bool collapse = GetBool(args, "collapse") ?? true;
            if (collapse) Undo.CollapseUndoOperations(groupId);
            s_ExplicitUndoGroup = null;
            return new JsonObject
            {
                ["groupId"] = groupId,
                ["collapsed"] = collapse,
                ["canUndo"] = Undo.HasUndo(),
                ["canRedo"] = Undo.HasRedo(),
            };
        }

        static JsonNode HandleUndo(JsonElement args)
        {
            int steps = Math.Clamp(GetInt(args, "steps") ?? 1, 1, 100);
            int performed = 0;
            for (int i = 0; i < steps && Undo.HasUndo(); i++)
            {
                Undo.PerformUndo();
                performed++;
            }
            return new JsonObject
            {
                ["performed"] = performed,
                ["canUndo"] = Undo.HasUndo(),
                ["canRedo"] = Undo.HasRedo(),
            };
        }

        static JsonNode HandleRedo(JsonElement args)
        {
            int steps = Math.Clamp(GetInt(args, "steps") ?? 1, 1, 100);
            int performed = 0;
            for (int i = 0; i < steps && Undo.HasRedo(); i++)
            {
                Undo.PerformRedo();
                performed++;
            }
            return new JsonObject
            {
                ["performed"] = performed,
                ["canUndo"] = Undo.HasUndo(),
                ["canRedo"] = Undo.HasRedo(),
            };
        }

        static void ValidateTagExists(string tag)
        {
            if (string.IsNullOrEmpty(tag))
                throw new McpError("invalid_argument", "Tag must not be empty.");
            var tags = UnityEditorInternal.InternalEditorUtility.tags;
            for (int i = 0; i < tags.Length; i++)
                if (string.Equals(tags[i], tag, StringComparison.Ordinal))
                    return;
            throw new McpError("not_found", $"Tag '{tag}' is not defined in TagManager. Add it via project_settings_set first.");
        }
    }
}
