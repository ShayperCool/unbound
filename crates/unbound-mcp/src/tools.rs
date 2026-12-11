use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::sync::OnceLock;

pub const DEFAULT_COMMAND_TIMEOUT_MS: u64 = 30_000;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolDefinition {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
}

fn vec3_schema() -> Value {
    json!({
        "description": "[x, y, z] array or {x, y, z} object.",
        "oneOf": [
            { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
            {
                "type": "object",
                "properties": {
                    "x": { "type": "number" },
                    "y": { "type": "number" },
                    "z": { "type": "number" }
                }
            }
        ]
    })
}

fn quat_schema() -> Value {
    json!({
        "description": "Quaternion as [x, y, z, w] array or {x, y, z, w} object.",
        "oneOf": [
            { "type": "array", "items": { "type": "number" }, "minItems": 4, "maxItems": 4 },
            {
                "type": "object",
                "properties": {
                    "x": { "type": "number" },
                    "y": { "type": "number" },
                    "z": { "type": "number" },
                    "w": { "type": "number" }
                }
            }
        ]
    })
}

fn color_schema() -> Value {
    json!({
        "description": "Color as [r, g, b, a?], {r, g, b, a?}, or '#RRGGBB[AA]'.",
        "oneOf": [
            { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 4 },
            {
                "type": "object",
                "properties": {
                    "r": { "type": "number" },
                    "g": { "type": "number" },
                    "b": { "type": "number" },
                    "a": { "type": "number" }
                }
            },
            { "type": "string" }
        ]
    })
}

fn layer_schema() -> Value {
    json!({
        "description": "Layer index (0..31) or layer name string.",
        "oneOf": [
            { "type": "integer", "minimum": 0, "maximum": 31 },
            { "type": "string" }
        ]
    })
}

fn position_2d_or_3d_schema() -> Value {
    json!({
        "description": "2D or 3D position as [x, y], [x, y, z], or {x, y, z?}.",
        "anyOf": [
            { "type": "array", "items": { "type": "number" }, "minItems": 2, "maxItems": 3 },
            {
                "type": "object",
                "properties": {
                    "x": { "type": "number" },
                    "y": { "type": "number" },
                    "z": { "type": "number" }
                }
            }
        ]
    })
}

fn animator_condition_schema() -> Value {
    json!({
        "type": "array",
        "items": {
            "type": "object",
            "properties": {
                "parameter": { "type": "string" },
                "mode": { "type": "string", "enum": ["If", "IfNot", "Greater", "Less", "Equals", "NotEqual"] },
                "threshold": { "type": "number" }
            },
            "required": ["parameter", "mode"]
        }
    })
}

fn animator_edit_operation_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "op": {
                "type": "string",
                "enum": [
                    "add_parameter",
                    "remove_parameter",
                    "add_layer",
                    "remove_layer",
                    "add_state",
                    "edit_state",
                    "remove_state",
                    "set_default_state",
                    "add_transition",
                    "remove_transition"
                ]
            },
            "layer": { "oneOf": [{ "type": "integer", "minimum": 0 }, { "type": "string" }] },
            "name": { "type": "string" },
            "newName": { "type": "string" },
            "type": { "type": "string", "enum": ["Float", "Int", "Bool", "Trigger"] },
            "defaultFloat": { "type": "number" },
            "defaultInt": { "type": "integer" },
            "defaultBool": { "type": "boolean" },
            "defaultWeight": { "type": "number", "minimum": 0, "maximum": 1 },
            "blendingMode": { "type": "string", "enum": ["Override", "Additive"] },
            "ikPass": { "type": "boolean" },
            "motionPath": { "oneOf": [{ "type": "string" }, { "type": "null" }] },
            "speed": { "type": "number" },
            "cycleOffset": { "type": "number" },
            "writeDefaultValues": { "type": "boolean" },
            "mirror": { "type": "boolean" },
            "tag": { "type": "string" },
            "position": position_2d_or_3d_schema(),
            "setDefault": { "type": "boolean" },
            "from": { "type": "string" },
            "to": { "type": "string" },
            "index": { "type": "integer", "minimum": 0 },
            "hasExitTime": { "type": "boolean" },
            "exitTime": { "type": "number" },
            "duration": { "type": "number" },
            "hasFixedDuration": { "type": "boolean" },
            "offset": { "type": "number" },
            "canTransitionToSelf": { "type": "boolean" },
            "solo": { "type": "boolean" },
            "mute": { "type": "boolean" },
            "conditions": animator_condition_schema()
        },
        "required": ["op"]
    })
}

fn build_schema(properties: Value, required: &[&str], include_wait_options: bool) -> Value {
    let mut props_map = match properties {
        Value::Object(map) => map,
        _ => Map::new(),
    };
    if include_wait_options {
        props_map
            .entry("wait".to_string())
            .or_insert_with(|| {
                json!({
                    "type": "boolean",
                    "default": true,
                    "description": "Wait for transitional engine phases (EnteringPlay, ExitingPlay, Compiling, ReloadingDomain) to finish instead of failing with 'busy'."
                })
            });
        props_map.entry("timeoutMs".to_string()).or_insert_with(|| {
            json!({
                "type": "integer",
                "minimum": 1,
                "default": DEFAULT_COMMAND_TIMEOUT_MS,
                "description": "Maximum milliseconds to wait for readiness and execution."
            })
        });
    }

    let mut schema = Map::new();
    schema.insert("type".to_string(), Value::String("object".to_string()));
    schema.insert("properties".to_string(), Value::Object(props_map));
    if !required.is_empty() {
        schema.insert(
            "required".to_string(),
            Value::Array(
                required
                    .iter()
                    .map(|name| Value::String((*name).to_string()))
                    .collect(),
            ),
        );
    }
    schema.insert("additionalProperties".to_string(), Value::Bool(false));
    Value::Object(schema)
}

fn main_tool(
    name: &str,
    description: &str,
    properties: Value,
    required: &[&str],
) -> ToolDefinition {
    ToolDefinition {
        name: name.to_string(),
        description: description.to_string(),
        input_schema: build_schema(properties, required, true),
    }
}

fn immediate_tool(
    name: &str,
    description: &str,
    properties: Value,
    required: &[&str],
) -> ToolDefinition {
    ToolDefinition {
        name: name.to_string(),
        description: description.to_string(),
        input_schema: build_schema(properties, required, false),
    }
}

fn build_all_tools() -> Vec<ToolDefinition> {
    vec![
        // ── Section 2: Session Lifecycle & Play Mode (7) ──────────────────────────────────
        immediate_tool(
            "session_status",
            "Returns current session phase/mode, compile diagnostics summary, console counts, open scenes, undo/redo availability, and editor camera state immediately from Rust.",
            json!({}),
            &[],
        ),
        main_tool(
            "session_close",
            "Closes the Edit session cleanly. Refuses if dirty scenes exist unless save: true or discard: true is passed.",
            json!({
                "save": { "type": "boolean", "default": false, "description": "Save dirty scenes and assets before closing." },
                "discard": { "type": "boolean", "default": false, "description": "Discard unsaved changes before closing." }
            }),
            &[],
        ),
        main_tool(
            "play_enter",
            "Snapshots all open scenes (including unsaved edits and isDirty flags) into private storage and enters Play mode.",
            json!({
                "disableDomainReload": { "type": "boolean", "description": "Override Enter Play Mode Options to skip domain reload." },
                "disableSceneReload": { "type": "boolean", "description": "Override Enter Play Mode Options to skip scene reload." }
            }),
            &[],
        ),
        main_tool(
            "play_stop",
            "Exits Play mode, destroys runtime objects, and restores all pre-Play open scenes including unsaved edits and isDirty flags.",
            json!({}),
            &[],
        ),
        main_tool("play_pause", "Pauses Play mode simulation.", json!({}), &[]),
        main_tool(
            "play_resume",
            "Resumes paused Play mode simulation.",
            json!({}),
            &[],
        ),
        main_tool(
            "play_step",
            "Advances Play mode by one or more frames while paused.",
            json!({
                "frames": { "type": "integer", "minimum": 1, "default": 1, "description": "Number of Play frames to step." }
            }),
            &[],
        ),
        // ── Section 3: Scenes (9) ─────────────────────────────────────────────────────────
        main_tool(
            "scene_new",
            "Creates a new scene in Edit mode.",
            json!({
                "setup": {
                    "type": "string",
                    "enum": ["DefaultGameObjects", "EmptyScene"],
                    "default": "DefaultGameObjects",
                    "description": "Initial scene setup."
                },
                "mode": {
                    "type": "string",
                    "enum": ["Single", "Additive"],
                    "default": "Single",
                    "description": "Replace open scenes or open additively."
                }
            }),
            &[],
        ),
        main_tool(
            "scene_open",
            "Opens an existing scene asset by project path.",
            json!({
                "path": { "type": "string", "description": "Project-relative path (e.g. 'Assets/Scenes/Main.unity')." },
                "mode": {
                    "type": "string",
                    "enum": ["Single", "Additive", "AdditiveWithoutLoading"],
                    "default": "Single",
                    "description": "Scene open mode."
                }
            }),
            &["path"],
        ),
        main_tool(
            "scene_close",
            "Closes or unloads an open scene.",
            json!({
                "scene": { "type": "string", "description": "Scene path, name, index, or 'handle:<id>'. Defaults to active scene." },
                "remove": { "type": "boolean", "default": true, "description": "Remove the scene from the hierarchy when true; unload only when false." }
            }),
            &[],
        ),
        main_tool(
            "scene_set_active",
            "Sets the active scene among loaded open scenes.",
            json!({
                "scene": { "type": "string", "description": "Scene path, name, index, or 'handle:<id>'." }
            }),
            &["scene"],
        ),
        main_tool(
            "scene_save",
            "Saves an open scene (supply path for untitled scenes).",
            json!({
                "scene": { "type": "string", "description": "Scene path, name, index, or 'handle:<id>'. Defaults to active scene." },
                "path": { "type": "string", "description": "Optional destination path (required for untitled scenes)." }
            }),
            &[],
        ),
        main_tool(
            "scene_save_as",
            "Saves an open scene to a new asset path.",
            json!({
                "scene": { "type": "string", "description": "Scene path, name, index, or 'handle:<id>'. Defaults to active scene." },
                "path": { "type": "string", "description": "Destination project-relative '.unity' path." },
                "saveAsCopy": { "type": "boolean", "default": false, "description": "Save a copy without changing the open scene's path." }
            }),
            &["path"],
        ),
        main_tool(
            "scene_save_all",
            "Saves all open scenes that have asset paths.",
            json!({}),
            &[],
        ),
        main_tool(
            "scene_hierarchy",
            "Returns the hierarchy of open scenes (or a subtree rooted at rootId) with generation-checked handles, components, and prefab info.",
            json!({
                "scene": { "type": "string", "description": "Optional scene path, name, index, or 'handle:<id>' filter." },
                "rootId": { "type": "string", "description": "Optional root GameObject handle to return a subtree." },
                "maxDepth": { "type": "integer", "minimum": 0, "description": "Maximum child depth." },
                "includeComponents": { "type": "boolean", "default": true, "description": "Include component summaries on each GameObject." }
            }),
            &[],
        ),
        main_tool(
            "scene_find",
            "Searches open scenes for GameObjects matching name, path, tag, layer, componentType, or prefabAssetPath.",
            json!({
                "name": { "type": "string", "description": "Name filter text or regex." },
                "matchMode": { "type": "string", "enum": ["substring", "exact", "regex"], "default": "substring" },
                "path": { "type": "string", "description": "Exact or suffix hierarchy path." },
                "tag": { "type": "string", "description": "Exact Unity tag." },
                "layer": layer_schema(),
                "componentType": { "type": "string", "description": "Component type short or full name." },
                "prefabAssetPath": { "type": "string", "description": "Source prefab asset path." },
                "scene": { "type": "string", "description": "Optional scene filter." },
                "maxDepth": { "type": "integer", "minimum": 0 },
                "offset": { "type": "integer", "minimum": 0, "default": 0 },
                "limit": { "type": "integer", "minimum": 1, "maximum": 5000, "default": 200 }
            }),
            &[],
        ),
        // ── Section 4: GameObjects, Transforms, Components, Properties & Undo (16) ─────────
        main_tool(
            "gameobject_create",
            "Creates an empty or primitive GameObject with optional parent, scene, transform, active state, tag, and layer.",
            json!({
                "name": { "type": "string", "description": "GameObject name." },
                "primitive": {
                    "type": "string",
                    "enum": ["Cube", "Sphere", "Capsule", "Cylinder", "Plane", "Quad"],
                    "description": "Optional built-in primitive shape."
                },
                "parentId": { "type": "string", "description": "Optional parent GameObject handle." },
                "scene": { "type": "string", "description": "Optional destination scene when parentId is omitted." },
                "position": vec3_schema(),
                "localPosition": vec3_schema(),
                "rotation": quat_schema(),
                "localRotation": quat_schema(),
                "eulerAngles": vec3_schema(),
                "localEulerAngles": vec3_schema(),
                "localScale": vec3_schema(),
                "active": { "type": "boolean" },
                "tag": { "type": "string" },
                "layer": layer_schema(),
                "undoGroupName": { "type": "string" }
            }),
            &[],
        ),
        main_tool(
            "gameobject_duplicate",
            "Duplicates a GameObject (and its hierarchy/components) with Undo registration.",
            json!({
                "id": { "type": "string", "description": "Source GameObject handle." },
                "name": { "type": "string", "description": "Optional name for the duplicate." },
                "parentId": { "type": "string", "description": "Optional parent GameObject handle." },
                "undoGroupName": { "type": "string" }
            }),
            &["id"],
        ),
        main_tool(
            "gameobject_delete",
            "Deletes a GameObject from the scene.",
            json!({
                "id": { "type": "string", "description": "GameObject handle to delete." },
                "undoGroupName": { "type": "string" }
            }),
            &["id"],
        ),
        main_tool(
            "gameobject_modify",
            "Modifies a GameObject's name, active state, parent, sibling index, tag, layer, or selection.",
            json!({
                "id": { "type": "string", "description": "GameObject handle." },
                "name": { "type": "string" },
                "active": { "type": "boolean" },
                "parentId": { "type": ["string", "null"], "description": "New parent GameObject handle, or null to unparent to scene root." },
                "worldPositionStays": { "type": "boolean", "default": true },
                "siblingIndex": { "type": "integer", "minimum": 0 },
                "tag": { "type": "string" },
                "layer": layer_schema(),
                "select": { "type": "boolean", "description": "Set as Selection.activeGameObject when true." },
                "undoGroupName": { "type": "string" }
            }),
            &["id"],
        ),
        main_tool(
            "transform_get",
            "Reads local and world position, rotation, Euler angles, localScale, lossyScale, and basis vectors of a GameObject.",
            json!({
                "id": { "type": "string", "description": "GameObject handle." }
            }),
            &["id"],
        ),
        main_tool(
            "transform_set",
            "Sets local or world position, rotation (quaternion) or eulerAngles, and localScale of a GameObject with Undo.",
            json!({
                "id": { "type": "string", "description": "GameObject handle." },
                "space": { "type": "string", "enum": ["local", "world"], "default": "local" },
                "position": vec3_schema(),
                "localPosition": vec3_schema(),
                "rotation": quat_schema(),
                "localRotation": quat_schema(),
                "eulerAngles": vec3_schema(),
                "localEulerAngles": vec3_schema(),
                "localScale": vec3_schema(),
                "undoGroupName": { "type": "string" }
            }),
            &["id"],
        ),
        main_tool(
            "component_add",
            "Adds a Component to a GameObject by short or full type name.",
            json!({
                "gameObjectId": { "type": "string", "description": "Target GameObject handle." },
                "type": { "type": "string", "description": "Component type name (short or namespace-qualified)." },
                "undoGroupName": { "type": "string" }
            }),
            &["gameObjectId", "type"],
        ),
        main_tool(
            "component_remove",
            "Removes a Component from its GameObject.",
            json!({
                "id": { "type": "string", "description": "Component handle to remove." },
                "undoGroupName": { "type": "string" }
            }),
            &["id"],
        ),
        main_tool(
            "component_set_enabled",
            "Sets the enabled state of a Behaviour, Renderer, or Collider component.",
            json!({
                "id": { "type": "string", "description": "Component handle." },
                "enabled": { "type": "boolean" },
                "undoGroupName": { "type": "string" }
            }),
            &["id", "enabled"],
        ),
        main_tool(
            "component_reorder",
            "Reorders a Component up, down, or to a specific targetIndex (>= 1) with Undo.",
            json!({
                "id": { "type": "string", "description": "Component handle." },
                "direction": { "type": "string", "enum": ["up", "down"] },
                "targetIndex": { "type": "integer", "minimum": 1 },
                "undoGroupName": { "type": "string" }
            }),
            &["id"],
        ),
        main_tool(
            "property_get",
            "Reads a SerializedProperty (or lists all visible properties when propertyPath is omitted) on a GameObject or Component.",
            json!({
                "targetId": { "type": "string", "description": "GameObject, Component, or Object handle." },
                "propertyPath": { "type": "string", "description": "SerializedProperty path; omit to list all visible properties." }
            }),
            &["targetId"],
        ),
        main_tool(
            "property_set",
            "Validates and sets a SerializedProperty value on a GameObject or Component with Undo (never leaves partial mutations).",
            json!({
                "targetId": { "type": "string", "description": "GameObject, Component, or Object handle." },
                "propertyPath": { "type": "string", "description": "SerializedProperty path." },
                "value": { "description": "JSON value matching the property's serialized type." },
                "undoGroupName": { "type": "string" }
            }),
            &["targetId", "propertyPath", "value"],
        ),
        main_tool(
            "undo_begin_group",
            "Starts an explicit Undo group to collapse multiple mutations into one undoable step.",
            json!({
                "name": { "type": "string", "default": "MCP Undo Group" }
            }),
            &[],
        ),
        main_tool(
            "undo_end_group",
            "Ends and optionally collapses an explicit Undo group.",
            json!({
                "groupId": { "type": "integer", "description": "Group ID returned by undo_begin_group." },
                "collapse": { "type": "boolean", "default": true }
            }),
            &[],
        ),
        main_tool(
            "undo",
            "Performs one or more Undo steps.",
            json!({
                "steps": { "type": "integer", "minimum": 1, "maximum": 100, "default": 1 }
            }),
            &[],
        ),
        main_tool(
            "redo",
            "Performs one or more Redo steps.",
            json!({
                "steps": { "type": "integer", "minimum": 1, "maximum": 100, "default": 1 }
            }),
            &[],
        ),
        // ── Section 5: Prefabs (9) ────────────────────────────────────────────────────────
        main_tool(
            "prefab_instantiate",
            "Instantiates a prefab asset into a scene while preserving prefab linkage.",
            json!({
                "assetPath": { "type": "string", "description": "Prefab asset path (e.g. 'Assets/Prefabs/Hero.prefab')." },
                "name": { "type": "string", "description": "Optional name override for the instantiated prefab root." },
                "parentId": { "type": "string", "description": "Optional parent GameObject handle." },
                "scene": { "type": "string", "description": "Optional target scene when parentId is omitted." },
                "position": vec3_schema(),
                "localPosition": vec3_schema(),
                "rotation": quat_schema(),
                "localRotation": quat_schema(),
                "eulerAngles": vec3_schema(),
                "localEulerAngles": vec3_schema(),
                "localScale": vec3_schema(),
                "undoGroupName": { "type": "string" }
            }),
            &["assetPath"],
        ),
        main_tool(
            "prefab_overrides_get",
            "Lists property modifications, object overrides, added/removed components, and added GameObjects on a prefab instance.",
            json!({
                "id": { "type": "string", "description": "Prefab instance GameObject handle." }
            }),
            &["id"],
        ),
        main_tool(
            "prefab_override_apply",
            "Applies overrides from a prefab instance (whole instance, one object, or one property) back to its source prefab asset.",
            json!({
                "id": { "type": "string", "description": "Prefab instance GameObject handle." },
                "targetId": { "type": "string", "description": "Optional specific object/component handle inside the instance." },
                "propertyPath": { "type": "string", "description": "Optional specific SerializedProperty path (requires targetId)." }
            }),
            &["id"],
        ),
        main_tool(
            "prefab_override_revert",
            "Reverts overrides on a prefab instance (whole instance, one object, or one property).",
            json!({
                "id": { "type": "string", "description": "Prefab instance GameObject handle." },
                "targetId": { "type": "string", "description": "Optional specific object/component handle inside the instance." },
                "propertyPath": { "type": "string", "description": "Optional specific SerializedProperty path (requires targetId)." }
            }),
            &["id"],
        ),
        main_tool(
            "prefab_create",
            "Saves a scene GameObject as a new prefab asset (or prefab variant if it is already a prefab instance).",
            json!({
                "gameObjectId": { "type": "string", "description": "Scene GameObject handle." },
                "assetPath": { "type": "string", "description": "Destination '.prefab' asset path." },
                "connect": { "type": "boolean", "default": true, "description": "Connect the scene GameObject as an instance of the saved prefab." }
            }),
            &["gameObjectId", "assetPath"],
        ),
        main_tool(
            "prefab_unpack",
            "Unpacks a prefab instance into plain scene GameObjects.",
            json!({
                "id": { "type": "string", "description": "Prefab instance GameObject handle." },
                "mode": {
                    "type": "string",
                    "enum": ["OutermostRoot", "Completely"],
                    "default": "OutermostRoot"
                }
            }),
            &["id"],
        ),
        main_tool(
            "prefab_edit_open",
            "Loads a prefab asset into an isolated preview edit stage (LoadPrefabContents) so standard object/component/property tools can edit it directly.",
            json!({
                "assetPath": { "type": "string", "description": "Prefab asset path to open." }
            }),
            &["assetPath"],
        ),
        main_tool(
            "prefab_edit_save",
            "Saves an open prefab edit stage back to its prefab asset.",
            json!({
                "sessionId": { "type": "string", "description": "Optional prefab stage sessionId (defaults to most recently opened)." },
                "assetPath": { "type": "string", "description": "Optional alternate save path." }
            }),
            &[],
        ),
        main_tool(
            "prefab_edit_close",
            "Closes and unloads an open prefab edit stage.",
            json!({
                "sessionId": { "type": "string", "description": "Optional prefab stage sessionId (defaults to most recently opened)." },
                "save": { "type": "boolean", "default": false, "description": "Save changes before closing." }
            }),
            &[],
        ),
        // ── Section 6: Assets, Importers & Project Settings (15) ──────────────────────────
        main_tool(
            "asset_list",
            "Lists assets under a project folder with optional glob pattern and type filter.",
            json!({
                "folder": { "type": "string", "default": "Assets" },
                "pattern": { "type": "string", "description": "Optional filename/path glob (e.g. '*.mat')." },
                "type": { "type": "string", "description": "Optional main asset type name." },
                "offset": { "type": "integer", "minimum": 0, "default": 0 },
                "limit": { "type": "integer", "minimum": 1, "maximum": 5000, "default": 200 }
            }),
            &[],
        ),
        main_tool(
            "asset_find",
            "Searches project assets via AssetDatabase.FindAssets by query, type, labels, folders, or GUID.",
            json!({
                "query": { "type": "string" },
                "type": { "type": "string" },
                "labels": { "type": "array", "items": { "type": "string" } },
                "folder": { "type": "string" },
                "folders": { "type": "array", "items": { "type": "string" } },
                "guid": { "type": "string" },
                "offset": { "type": "integer", "minimum": 0, "default": 0 },
                "limit": { "type": "integer", "minimum": 1, "maximum": 5000, "default": 200 }
            }),
            &[],
        ),
        main_tool(
            "asset_info",
            "Returns GUID, path, type, labels, importer type, and optional dependencies for an asset.",
            json!({
                "path": { "type": "string" },
                "guid": { "type": "string" },
                "includeDependencies": { "type": "boolean", "default": true },
                "recursiveDependencies": { "type": "boolean", "default": true }
            }),
            &[],
        ),
        main_tool(
            "asset_create",
            "Creates a folder, Material, ScriptableObject, C# script, AnimationClip, Prefab, or text asset.",
            json!({
                "kind": {
                    "type": "string",
                    "enum": ["folder", "material", "scriptableObject", "script", "animationClip", "prefab", "text"]
                },
                "path": { "type": "string", "description": "Project-relative path under Assets/ or Packages/." },
                "shader": { "type": "string", "default": "Standard", "description": "Shader name for kind='material'." },
                "typeName": { "type": "string", "description": "ScriptableObject type name for kind='scriptableObject'." },
                "contents": { "type": "string", "description": "File text for kind='script' or 'text'." },
                "overwrite": { "type": "boolean", "default": false }
            }),
            &["kind", "path"],
        ),
        main_tool(
            "asset_copy",
            "Copies an asset to a new project path.",
            json!({
                "sourcePath": { "type": "string" },
                "destPath": { "type": "string" }
            }),
            &["sourcePath", "destPath"],
        ),
        main_tool(
            "asset_move",
            "Moves or renames an asset while preserving its GUID and .meta references.",
            json!({
                "sourcePath": { "type": "string" },
                "destPath": { "type": "string" }
            }),
            &["sourcePath", "destPath"],
        ),
        main_tool(
            "asset_delete",
            "Deletes an asset and its .meta file.",
            json!({
                "path": { "type": "string" }
            }),
            &["path"],
        ),
        main_tool(
            "asset_property_get",
            "Reads a SerializedProperty (or lists all properties) on an asset such as a Material or ScriptableObject.",
            json!({
                "path": { "type": "string" },
                "propertyPath": { "type": "string" }
            }),
            &["path"],
        ),
        main_tool(
            "asset_property_set",
            "Sets a SerializedProperty on an asset and optionally saves it to disk.",
            json!({
                "path": { "type": "string" },
                "propertyPath": { "type": "string" },
                "value": { "description": "JSON value matching the property's serialized type." },
                "save": { "type": "boolean", "default": true }
            }),
            &["path", "propertyPath", "value"],
        ),
        main_tool(
            "importer_get",
            "Reads AssetImporter properties (TextureImporter, ModelImporter, AudioImporter, MonoImporter, etc.) for an asset.",
            json!({
                "path": { "type": "string" },
                "propertyPath": { "type": "string" }
            }),
            &["path"],
        ),
        main_tool(
            "importer_set",
            "Updates AssetImporter properties and optionally saves & reimports the asset.",
            json!({
                "path": { "type": "string" },
                "properties": { "type": "object", "description": "Map of SerializedProperty path -> JSON value." },
                "propertyPath": { "type": "string", "description": "Single property path when not passing 'properties'." },
                "value": { "description": "Single property value paired with 'propertyPath'." },
                "reimport": { "type": "boolean", "default": true }
            }),
            &["path"],
        ),
        main_tool(
            "asset_refresh",
            "Refreshes the AssetDatabase to pick up external filesystem changes.",
            json!({}),
            &[],
        ),
        main_tool(
            "asset_reimport",
            "Forces reimport of a specific asset.",
            json!({
                "path": { "type": "string" }
            }),
            &["path"],
        ),
        main_tool(
            "project_settings_get",
            "Reads ProjectSettings sections (buildScenes, tags, layers, player, editor, all) or an arbitrary ProjectSettings asset.",
            json!({
                "section": {
                    "type": "string",
                    "enum": ["all", "buildScenes", "tags", "layers", "player", "editor", "asset"],
                    "default": "all"
                },
                "assetName": { "type": "string", "description": "Settings asset name when section='asset' (e.g. 'TimeManager')." },
                "propertyPath": { "type": "string", "description": "Optional SerializedProperty path when section='asset'." }
            }),
            &[],
        ),
        main_tool(
            "project_settings_set",
            "Updates ProjectSettings sections (buildScenes, tags, layers, player, editor, asset) and persists them in Unity YAML format.",
            json!({
                "section": {
                    "type": "string",
                    "enum": ["buildScenes", "tags", "layers", "player", "editor", "asset"]
                },
                "values": { "description": "Section payload (array/object for buildScenes, {add,remove} for tags, {index: name} for layers, settings object for player/editor)." },
                "assetName": { "type": "string", "description": "Settings asset name when section='asset'." },
                "propertyPath": { "type": "string", "description": "Property path when section='asset'." },
                "value": { "description": "Property value when section='asset'." }
            }),
            &["section"],
        ),
        // ── Section 7: Editor Camera, Screenshots, Input & Wait (9) ───────────────────────
        main_tool(
            "editor_camera_get",
            "Returns the Edit-mode viewport camera transform, projection, backgroundColor, showGrid, and showGizmos state.",
            json!({}),
            &[],
        ),
        main_tool(
            "editor_camera_set",
            "Configures the Edit-mode viewport camera transform, FOV/orthographic settings, clip planes, background color, grid, and gizmos.",
            json!({
                "position": vec3_schema(),
                "rotation": quat_schema(),
                "eulerAngles": vec3_schema(),
                "fov": { "type": "number", "minimum": 1, "maximum": 179 },
                "orthographic": { "type": "boolean" },
                "orthographicSize": { "type": "number", "exclusiveMinimum": 0 },
                "nearClip": { "type": "number", "exclusiveMinimum": 0 },
                "farClip": { "type": "number", "exclusiveMinimum": 0 },
                "backgroundColor": color_schema(),
                "showGrid": { "type": "boolean" },
                "showGizmos": { "type": "boolean" },
                "tool": { "type": "string", "enum": ["view", "move", "rotate", "scale"] },
                "pivotSpace": { "type": "string", "enum": ["local", "global"] }
            }),
            &[],
        ),
        main_tool(
            "editor_camera_focus",
            "Frames the Edit-mode viewport camera onto a target GameObject's bounds or a world point.",
            json!({
                "targetId": { "type": "string", "description": "Optional GameObject handle to frame." },
                "point": vec3_schema(),
                "distance": { "type": "number", "exclusiveMinimum": 0 },
                "eulerAngles": vec3_schema()
            }),
            &[],
        ),
        main_tool(
            "editor_selection_get",
            "Returns the currently selected GameObject handles and active selection in the Edit viewport.",
            json!({}),
            &[],
        ),
        main_tool(
            "editor_selection_set",
            "Sets or clears the active Edit-viewport GameObject selection (shared live with the interactive viewport).",
            json!({
                "id": { "type": "string", "description": "Single GameObject handle to select." },
                "ids": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "List of GameObject handles to select."
                },
                "activeId": { "type": "string", "description": "Optional GameObject handle to mark as activeGameObject." },
                "clear": { "type": "boolean", "default": false, "description": "Clears the selection when true." }
            }),
            &[],
        ),
        main_tool(
            "editor_tool_set",
            "Sets the active Edit-viewport transform tool ('view', 'move', 'rotate', 'scale'), pivot orientation ('local', 'global'), and grid/gizmo visibility.",
            json!({
                "tool": { "type": "string", "enum": ["view", "move", "rotate", "scale"] },
                "pivotSpace": { "type": "string", "enum": ["local", "global"] },
                "showGrid": { "type": "boolean" },
                "showGizmos": { "type": "boolean" }
            }),
            &[],
        ),
        main_tool(
            "screenshot",
            "Captures a PNG screenshot from editor_camera, game_view, or a specific scene camera and returns MCP image content + metadata.",
            json!({
                "source": {
                    "type": "string",
                    "enum": ["editor_camera", "game_view", "camera"],
                    "description": "Defaults to 'editor_camera' in Edit mode and 'game_view' in Play mode."
                },
                "cameraId": { "type": "string", "description": "Camera component or GameObject handle (implies source='camera')." },
                "cameraPath": { "type": "string", "description": "Hierarchy path or name of a Camera GameObject (implies source='camera')." },
                "width": { "type": "integer", "minimum": 16, "maximum": 4096 },
                "height": { "type": "integer", "minimum": 16, "maximum": 4096 },
                "savePath": { "type": "string", "description": "Optional file path to also write the PNG bytes to disk." }
            }),
            &[],
        ),
        main_tool(
            "input_mouse",
            "Injects mouse move, button down/up, click, drag, or scroll wheel events into the running engine.",
            json!({
                "action": { "type": "string", "enum": ["move", "down", "up", "click", "drag", "scroll"] },
                "x": { "type": "number", "description": "Viewport X in pixels from top-left." },
                "y": { "type": "number", "description": "Viewport Y in pixels from top-left." },
                "toX": { "type": "number", "description": "Drag destination X in pixels." },
                "toY": { "type": "number", "description": "Drag destination Y in pixels." },
                "deltaX": { "type": "number", "description": "Horizontal scroll delta in notches." },
                "deltaY": { "type": "number", "description": "Vertical scroll delta in notches." },
                "button": { "type": "integer", "minimum": 0, "maximum": 6, "default": 0 },
                "steps": { "type": "integer", "minimum": 1, "maximum": 120, "default": 5, "description": "Interpolation frames for drag." }
            }),
            &["action"],
        ),
        main_tool(
            "input_key",
            "Injects keyboard down, up, or press events using Unity KeyCode names.",
            json!({
                "action": { "type": "string", "enum": ["down", "up", "press"] },
                "key": { "type": "string", "description": "Unity KeyCode name (e.g. 'Space', 'W', 'Return', 'LeftArrow')." },
                "holdFrames": { "type": "integer", "minimum": 1, "maximum": 120, "default": 1, "description": "Frames to hold before release for action='press'." }
            }),
            &["action", "key"],
        ),
        main_tool(
            "input_text",
            "Injects typed text characters into the engine input stream.",
            json!({
                "text": { "type": "string" }
            }),
            &["text"],
        ),
        main_tool(
            "wait_frames",
            "Advances the engine loop by N frames before returning.",
            json!({
                "frames": { "type": "integer", "minimum": 1, "maximum": 10000, "default": 1 }
            }),
            &["frames"],
        ),
        main_tool(
            "wait_for",
            "Polls frame-by-frame up to timeoutMs/maxFrames until a scene object, SerializedProperty value, or console log matches.",
            json!({
                "kind": {
                    "type": "string",
                    "enum": ["object_exists", "object_missing", "property", "console_log"]
                },
                "name": { "type": "string", "description": "Exact GameObject name for object_exists/object_missing." },
                "path": { "type": "string", "description": "Hierarchy path for object_exists/object_missing." },
                "targetId": { "type": "string", "description": "Target handle for kind='property'." },
                "propertyPath": { "type": "string", "description": "Property path for kind='property'." },
                "expected": { "description": "Expected JSON value for kind='property'." },
                "pattern": { "type": "string", "description": "Substring or regex pattern for kind='console_log'." },
                "regex": { "type": "boolean", "default": false, "description": "Interpret 'pattern' as a regex for kind='console_log'." },
                "levels": {
                    "type": "array",
                    "items": { "type": "string", "enum": ["log", "warning", "error", "assert", "exception"] }
                },
                "includeExisting": { "type": "boolean", "default": true, "description": "Check logs already buffered before wait_for started." },
                "maxFrames": { "type": "integer", "minimum": 1, "maximum": 60000, "default": 600 }
            }),
            &["kind"],
        ),
        // ── Section 8: Console, Compilation, Tests & Editor Commands (7) ──────────────────
        immediate_tool(
            "console_read",
            "Reads buffered Unity console logs immediately from Rust (persists across Play mode and domain reloads).",
            json!({
                "levels": {
                    "type": "array",
                    "items": { "type": "string", "enum": ["log", "warning", "error", "assert", "exception"] }
                },
                "search": { "type": "string", "description": "Substring or regex search query." },
                "regex": { "type": "boolean", "default": false },
                "offset": { "type": "integer", "minimum": 0, "default": 0 },
                "limit": { "type": "integer", "minimum": 1, "maximum": 4096, "default": 200 }
            }),
            &[],
        ),
        immediate_tool(
            "console_clear",
            "Clears the Rust-owned console log buffer immediately.",
            json!({}),
            &[],
        ),
        main_tool(
            "scripts_compile",
            "Compiles project scripts via Roslyn, returns structured diagnostics, and optionally performs an in-process collectible domain reload preserving open scenes.",
            json!({
                "reload": { "type": "boolean", "default": true },
                "force": { "type": "boolean", "default": false }
            }),
            &[],
        ),
        main_tool(
            "tests_run",
            "Runs Unity Test Framework tests (EditMode or PlayMode) and returns structured per-test pass/fail/skip results and captured output.",
            json!({
                "mode": { "type": "string", "enum": ["EditMode", "PlayMode"], "default": "EditMode" },
                "filter": { "type": "string", "description": "Semicolon-separated test full names or regexes." },
                "category": { "type": "string", "description": "Semicolon-separated NUnit categories." },
                "assemblyNames": { "type": "string", "description": "Semicolon-separated test assembly names." }
            }),
            &[],
        ),
        main_tool(
            "menu_list",
            "Lists registered [MenuItem] commands with priority, enabled, and checked states.",
            json!({
                "prefix": { "type": "string", "default": "" },
                "includeDisabled": { "type": "boolean", "default": true }
            }),
            &[],
        ),
        main_tool(
            "menu_execute",
            "Executes a Unity [MenuItem] command by exact menu path.",
            json!({
                "path": { "type": "string", "description": "Menu item path (e.g. 'Tools/McpTest/Ping')." }
            }),
            &["path"],
        ),
        main_tool(
            "editor_invoke",
            "Invokes a public static method on an editor or runtime type with JSON arguments.",
            json!({
                "typeName": { "type": "string", "description": "Short or namespace-qualified type name." },
                "methodName": { "type": "string", "description": "Public static method name." },
                "args": { "type": "array", "description": "Positional JSON arguments." }
            }),
            &["typeName", "methodName"],
        ),
        // ── Section 9: Introspection, Spatial Reasoning & Runtime Telemetry (5) ───────────
        main_tool(
            "type_inspect",
            "Inspects a Component, MonoBehaviour, ScriptableObject, or live object/asset and returns every serialized property path, property type, enum names/values, Range/Min/Tooltip/Header attributes, and default (and current) value.",
            json!({
                "typeName": { "type": "string", "description": "Short or full C# type name (e.g. 'Light', 'Rigidbody', 'MyPlayerController')." },
                "targetId": { "type": "string", "description": "Optional live scene object or component handle to inspect." },
                "assetPath": { "type": "string", "description": "Optional project-relative asset path (e.g. ScriptableObject '.asset')." },
                "includeHidden": { "type": "boolean", "default": false, "description": "Include [HideInInspector] and internal serialized properties." }
            }),
            &[],
        ),
        main_tool(
            "shader_properties_list",
            "Lists every declared property of a Shader or Material (name, description, type, range limits, default value, texture dimension, hidden flag, and current material value if given).",
            json!({
                "shader": { "type": "string", "description": "Shader name (e.g. 'Standard', 'Unlit/Color') or '.shader' asset path." },
                "materialPath": { "type": "string", "description": "Project-relative '.mat' asset path." },
                "materialId": { "type": "string", "description": "Handle to a Material, Renderer, or GameObject with a Renderer." },
                "includeHidden": { "type": "boolean", "default": true, "description": "Include HideInInspector shader properties." }
            }),
            &[],
        ),
        main_tool(
            "bounds_get",
            "Returns the combined world-space AABB (center, size, extents, min, max) for a GameObject from its renderers and colliders.",
            json!({
                "id": { "type": "string", "description": "Target GameObject handle." },
                "includeChildren": { "type": "boolean", "default": true, "description": "Include child GameObjects when computing combined bounds." },
                "includeRenderers": { "type": "boolean", "default": true, "description": "Include Renderer bounds." },
                "includeColliders": { "type": "boolean", "default": true, "description": "Include Collider / Collider2D bounds." },
                "includeInactive": { "type": "boolean", "default": false, "description": "Include inactive children and disabled components." }
            }),
            &["id"],
        ),
        main_tool(
            "scene_raycast",
            "Casts a ray from origin+direction or from editor_camera/camera screenUv against scene meshes and colliders, returning hits sorted by distance with world point and surface normal.",
            json!({
                "origin": vec3_schema(),
                "direction": vec3_schema(),
                "screenUv": {
                    "description": "Normalized viewport UV [u, v] or {u, v} where (0,0) is bottom-left and (1,1) is top-right.",
                    "oneOf": [
                        { "type": "array", "items": { "type": "number" }, "minItems": 2, "maxItems": 2 },
                        {
                            "type": "object",
                            "properties": {
                                "u": { "type": "number" },
                                "v": { "type": "number" },
                                "x": { "type": "number" },
                                "y": { "type": "number" }
                            }
                        }
                    ]
                },
                "cameraId": { "type": "string", "description": "Optional Camera handle for screenUv (defaults to editor_camera)." },
                "cameraPath": { "type": "string", "description": "Optional Camera hierarchy path for screenUv." },
                "maxDistance": { "type": "number", "exclusiveMinimum": 0, "default": 10000 },
                "layerMask": {
                    "description": "Integer layer bitmask, single layer name, or array of layer names/indices.",
                    "oneOf": [
                        { "type": "integer" },
                        { "type": "string" },
                        { "type": "array", "items": layer_schema() }
                    ]
                },
                "includeRenderers": { "type": "boolean", "default": true },
                "includeColliders": { "type": "boolean", "default": true },
                "includeInactive": { "type": "boolean", "default": false },
                "ignoreIds": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "GameObject handles (and their descendants) to exclude from raycast hits."
                },
                "maxHits": { "type": "integer", "minimum": 1, "maximum": 256, "default": 32 }
            }),
            &[],
        ),
        main_tool(
            "runtime_stats",
            "Returns live frame and engine telemetry (fps, frameTimeMs, timeScale, frameCount, realtimeSinceStartup, activeCameraCount, activeAudioSourceCount, rigidbodyCount, managedHeapMb, phase).",
            json!({}),
            &[],
        ),
        // ── Section 10: AnimationClip & AnimatorController Authoring (5) ──────────────────
        main_tool(
            "animation_clip_get",
            "Reads an AnimationClip asset's curves, keyframes, loop settings, sampleRate, and events.",
            json!({
                "path": { "type": "string", "description": "Project-relative '.anim' asset path." }
            }),
            &["path"],
        ),
        main_tool(
            "animation_clip_set_curve",
            "Creates or edits keyframes, curves, loop settings, and sampleRate on an AnimationClip asset persisted in standard Unity '.anim' YAML.",
            json!({
                "path": { "type": "string", "description": "Project-relative '.anim' asset path." },
                "createIfMissing": { "type": "boolean", "default": true, "description": "Create the '.anim' asset if it does not exist yet." },
                "clearExisting": { "type": "boolean", "default": false, "description": "Clear existing curves before applying new ones." },
                "relativePath": { "type": "string", "default": "", "description": "Hierarchy path relative to the animated root ('' for root)." },
                "componentType": { "type": "string", "description": "Animated component type (e.g. 'Transform', 'MeshRenderer', 'Light', 'GameObject', or MonoBehaviour)." },
                "propertyName": { "type": "string", "description": "Serialized property path (e.g. 'm_LocalPosition.y', 'localEulerAnglesRaw.y', 'm_LocalScale.x', 'material._Color.r')." },
                "keys": {
                    "description": "Array of keyframes [{time, value, inTangent?, outTangent?, inWeight?, outWeight?, tangentMode?}] or null to remove the curve.",
                    "oneOf": [
                        { "type": "null" },
                        {
                            "type": "array",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "time": { "type": "number" },
                                    "value": { "type": "number" },
                                    "inTangent": { "type": "number" },
                                    "outTangent": { "type": "number" },
                                    "inWeight": { "type": "number" },
                                    "outWeight": { "type": "number" },
                                    "tangentMode": { "type": "string", "enum": ["clampedAuto", "auto", "linear", "constant", "free"] }
                                },
                                "required": ["time", "value"]
                            }
                        }
                    ]
                },
                "tangentMode": { "type": "string", "enum": ["clampedAuto", "auto", "linear", "constant", "free"], "description": "Default tangent mode for keyframes without explicit tangents." },
                "remove": { "type": "boolean", "default": false, "description": "Remove the specified curve." },
                "curves": {
                    "type": "array",
                    "description": "Optional batch list of curve edits [{relativePath?, componentType, propertyName, keys, tangentMode?, remove?}].",
                    "items": {
                        "type": "object",
                        "properties": {
                            "relativePath": { "type": "string", "default": "" },
                            "componentType": { "type": "string" },
                            "propertyName": { "type": "string" },
                            "keys": {
                                "oneOf": [
                                    { "type": "null" },
                                    {
                                        "type": "array",
                                        "items": {
                                            "type": "object",
                                            "properties": {
                                                "time": { "type": "number" },
                                                "value": { "type": "number" },
                                                "inTangent": { "type": "number" },
                                                "outTangent": { "type": "number" },
                                                "inWeight": { "type": "number" },
                                                "outWeight": { "type": "number" },
                                                "tangentMode": { "type": "string", "enum": ["clampedAuto", "auto", "linear", "constant", "free"] }
                                            },
                                            "required": ["time", "value"]
                                        }
                                    }
                                ]
                            },
                            "tangentMode": { "type": "string", "enum": ["clampedAuto", "auto", "linear", "constant", "free"] },
                            "remove": { "type": "boolean", "default": false }
                        },
                        "required": ["componentType", "propertyName"]
                    }
                },
                "sampleRate": { "type": "number", "exclusiveMinimum": 0, "description": "Clip sample rate / frameRate (e.g. 60)." },
                "frameRate": { "type": "number", "exclusiveMinimum": 0, "description": "Alias for sampleRate." },
                "loopTime": { "type": "boolean", "description": "Enable or disable AnimationClipSettings.loopTime." },
                "loopBlend": { "type": "boolean", "description": "Enable or disable AnimationClipSettings.loopBlend." },
                "wrapMode": { "type": "string", "enum": ["Default", "Once", "Loop", "PingPong", "ClampForever"] },
                "legacy": { "type": "boolean" },
                "save": { "type": "boolean", "default": true }
            }),
            &["path"],
        ),
        main_tool(
            "animator_controller_create",
            "Creates a standard Unity '.controller' AnimatorController asset with optional initial parameters, layers, states, motion clips, and transitions.",
            json!({
                "path": { "type": "string", "description": "Project-relative '.controller' asset path." },
                "overwrite": { "type": "boolean", "default": false },
                "parameters": {
                    "type": "array",
                    "description": "Initial parameters [{name, type: 'Float'|'Int'|'Bool'|'Trigger', defaultFloat?, defaultInt?, defaultBool?}].",
                    "items": {
                        "type": "object",
                        "properties": {
                            "name": { "type": "string" },
                            "type": { "type": "string", "enum": ["Float", "Int", "Bool", "Trigger"] },
                            "defaultFloat": { "type": "number" },
                            "defaultInt": { "type": "integer" },
                            "defaultBool": { "type": "boolean" }
                        },
                        "required": ["name", "type"]
                    }
                },
                "layers": {
                    "type": "array",
                    "description": "Optional layer definitions [{name, defaultWeight?, blendingMode?, ikPass?, states?, defaultState?, transitions?}].",
                    "items": {
                        "type": "object",
                        "properties": {
                            "name": { "type": "string" },
                            "defaultWeight": { "type": "number", "minimum": 0, "maximum": 1 },
                            "blendingMode": { "type": "string", "enum": ["Override", "Additive"] },
                            "ikPass": { "type": "boolean" },
                            "states": { "type": "array", "items": { "type": "object" } },
                            "defaultState": { "type": "string" },
                            "transitions": { "type": "array", "items": { "type": "object" } }
                        }
                    }
                },
                "states": {
                    "type": "array",
                    "description": "Shorthand Base Layer states [{name, motionPath?, speed?, cycleOffset?, writeDefaultValues?, mirror?, tag?, position?, setDefault?}].",
                    "items": {
                        "type": "object",
                        "properties": {
                            "name": { "type": "string" },
                            "motionPath": { "oneOf": [{ "type": "string" }, { "type": "null" }] },
                            "speed": { "type": "number" },
                            "cycleOffset": { "type": "number" },
                            "writeDefaultValues": { "type": "boolean" },
                            "mirror": { "type": "boolean" },
                            "tag": { "type": "string" },
                            "position": position_2d_or_3d_schema(),
                            "setDefault": { "type": "boolean" }
                        },
                        "required": ["name"]
                    }
                },
                "defaultState": { "type": "string", "description": "Default state name for Base Layer." },
                "transitions": {
                    "type": "array",
                    "description": "Shorthand Base Layer transitions [{from, to, hasExitTime?, exitTime?, duration?, hasFixedDuration?, offset?, canTransitionToSelf?, conditions?}].",
                    "items": {
                        "type": "object",
                        "properties": {
                            "from": { "type": "string", "description": "Source state name, 'AnyState', or 'Entry'." },
                            "to": { "type": "string", "description": "Destination state name or 'Exit'." },
                            "hasExitTime": { "type": "boolean" },
                            "exitTime": { "type": "number" },
                            "duration": { "type": "number" },
                            "hasFixedDuration": { "type": "boolean" },
                            "offset": { "type": "number" },
                            "canTransitionToSelf": { "type": "boolean" },
                            "solo": { "type": "boolean" },
                            "mute": { "type": "boolean" },
                            "conditions": animator_condition_schema()
                        },
                        "required": ["from", "to"]
                    }
                }
            }),
            &["path"],
        ),
        main_tool(
            "animator_controller_inspect",
            "Inspects an AnimatorController asset's parameters, layers, states, assigned motions, and transitions.",
            json!({
                "path": { "type": "string", "description": "Project-relative '.controller' asset path." }
            }),
            &["path"],
        ),
        main_tool(
            "animator_controller_edit",
            "Edits an existing AnimatorController asset (layers, parameters, states, motion assignments, transitions) and saves standard Unity '.controller' YAML.",
            json!({
                "path": { "type": "string", "description": "Project-relative '.controller' asset path." },
                "save": { "type": "boolean", "default": true },
                "operations": {
                    "type": "array",
                    "description": "Ordered list of edit operations, each with an 'op' field and operation-specific fields (parameter/layer/state/transition).",
                    "items": animator_edit_operation_schema()
                },
                "op": {
                    "type": "string",
                    "enum": [
                        "add_parameter",
                        "remove_parameter",
                        "add_layer",
                        "remove_layer",
                        "add_state",
                        "edit_state",
                        "remove_state",
                        "set_default_state",
                        "add_transition",
                        "remove_transition"
                    ],
                    "description": "Single-operation shorthand (alternative to 'operations')."
                },
                "layer": {
                    "description": "Target layer index or name (defaults to layer 0).",
                    "oneOf": [{ "type": "integer", "minimum": 0 }, { "type": "string" }]
                },
                "name": { "type": "string" },
                "newName": { "type": "string" },
                "type": { "type": "string", "enum": ["Float", "Int", "Bool", "Trigger"] },
                "defaultFloat": { "type": "number" },
                "defaultInt": { "type": "integer" },
                "defaultBool": { "type": "boolean" },
                "defaultWeight": { "type": "number", "minimum": 0, "maximum": 1 },
                "blendingMode": { "type": "string", "enum": ["Override", "Additive"] },
                "ikPass": { "type": "boolean" },
                "motionPath": { "oneOf": [{ "type": "string" }, { "type": "null" }] },
                "speed": { "type": "number" },
                "cycleOffset": { "type": "number" },
                "writeDefaultValues": { "type": "boolean" },
                "mirror": { "type": "boolean" },
                "tag": { "type": "string" },
                "position": position_2d_or_3d_schema(),
                "setDefault": { "type": "boolean" },
                "from": { "type": "string" },
                "to": { "type": "string" },
                "index": { "type": "integer", "minimum": 0 },
                "hasExitTime": { "type": "boolean" },
                "exitTime": { "type": "number" },
                "duration": { "type": "number" },
                "hasFixedDuration": { "type": "boolean" },
                "offset": { "type": "number" },
                "canTransitionToSelf": { "type": "boolean" },
                "solo": { "type": "boolean" },
                "mute": { "type": "boolean" },
                "conditions": animator_condition_schema()
            }),
            &["path"],
        ),
    ]
}

static TOOLS: OnceLock<Vec<ToolDefinition>> = OnceLock::new();

pub fn all_tools() -> &'static [ToolDefinition] {
    TOOLS.get_or_init(build_all_tools).as_slice()
}

pub fn is_known_tool(name: &str) -> bool {
    all_tools().iter().any(|t| t.name == name)
}

pub fn is_immediate_tool(name: &str) -> bool {
    matches!(name, "session_status" | "console_read" | "console_clear")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn tool_catalog_has_85_unique_valid_schemas() {
        let tools = all_tools();
        assert_eq!(tools.len(), 85, "expected 85 MCP tools");

        let mut seen = HashSet::new();
        for tool in tools {
            assert!(!tool.name.is_empty());
            assert!(!tool.description.is_empty());
            assert!(
                seen.insert(tool.name.as_str()),
                "duplicate tool {}",
                tool.name
            );

            let schema = tool
                .input_schema
                .as_object()
                .expect("schema must be object");
            assert_eq!(schema.get("type").and_then(Value::as_str), Some("object"));
            let props = schema
                .get("properties")
                .and_then(Value::as_object)
                .expect("properties must be object");
            if let Some(req) = schema.get("required").and_then(Value::as_array) {
                for key in req {
                    let key_str = key.as_str().expect("required key must be string");
                    assert!(
                        props.contains_key(key_str),
                        "tool {} marks '{}' required but it is missing from properties",
                        tool.name,
                        key_str
                    );
                }
            }

            if is_immediate_tool(&tool.name) {
                assert!(!props.contains_key("wait"));
            } else {
                assert!(
                    props.contains_key("wait"),
                    "main tool {} missing wait",
                    tool.name
                );
                assert!(
                    props.contains_key("timeoutMs"),
                    "main tool {} missing timeoutMs",
                    tool.name
                );
            }
        }
    }
}
