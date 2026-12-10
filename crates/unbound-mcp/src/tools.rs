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

static TOOL_CATALOG: OnceLock<Vec<ToolDefinition>> = OnceLock::new();

pub fn all_tools() -> &'static [ToolDefinition] {
    TOOL_CATALOG.get_or_init(build_tool_catalog).as_slice()
}

pub fn is_known_tool(name: &str) -> bool {
    all_tools().iter().any(|t| t.name == name)
}

pub fn is_immediate_tool(name: &str) -> bool {
    matches!(name, "session_status" | "console_read" | "console_clear")
}

fn vec3_schema(description: &str) -> Value {
    json!({
        "type": "object",
        "description": description,
        "properties": {
            "x": { "type": "number" },
            "y": { "type": "number" },
            "z": { "type": "number" }
        },
        "required": ["x", "y", "z"]
    })
}

fn target_properties() -> Map<String, Value> {
    let mut map = Map::new();
    map.insert(
        "target".to_string(),
        json!({
            "description": "Target GameObject reference (instanceId integer, GlobalObjectId string, or hierarchy path).",
            "oneOf": [
                { "type": "integer" },
                { "type": "string" }
            ]
        }),
    );
    map.insert(
        "instanceId".to_string(),
        json!({
            "type": "integer",
            "description": "Optional Unity Object instance ID."
        }),
    );
    map.insert(
        "path".to_string(),
        json!({
            "type": "string",
            "description": "Optional hierarchy path (e.g. 'Root/Child')."
        }),
    );
    map.insert(
        "scene".to_string(),
        json!({
            "type": "string",
            "description": "Optional scene name or asset path when disambiguating hierarchy paths."
        }),
    );
    map
}

fn make_schema(
    mut properties: Map<String, Value>,
    required: &[&str],
    include_wait_controls: bool,
) -> Value {
    if include_wait_controls {
        properties.entry("wait".to_string()).or_insert_with(|| {
            json!({
                "type": "boolean",
                "default": true,
                "description": "When true (default), waits if the session is in a busy transition phase instead of returning a busy error."
            })
        });
        properties
            .entry("timeoutMs".to_string())
            .or_insert_with(|| {
                json!({
                    "type": "integer",
                    "minimum": 0,
                    "default": DEFAULT_COMMAND_TIMEOUT_MS,
                    "description": "Maximum time in milliseconds to wait for busy phases and command completion."
                })
            });
    }

    let mut schema = Map::new();
    schema.insert("type".to_string(), Value::String("object".to_string()));
    schema.insert("properties".to_string(), Value::Object(properties));
    if !required.is_empty() {
        schema.insert(
            "required".to_string(),
            Value::Array(
                required
                    .iter()
                    .map(|r| Value::String((*r).to_string()))
                    .collect(),
            ),
        );
    }
    Value::Object(schema)
}

fn props(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(map) => map,
        _ => Map::new(),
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
        input_schema: make_schema(props(properties), required, false),
    }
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
        input_schema: make_schema(props(properties), required, true),
    }
}

fn main_target_tool(
    name: &str,
    description: &str,
    extra_properties: Value,
    required: &[&str],
) -> ToolDefinition {
    let mut map = target_properties();
    for (k, v) in props(extra_properties) {
        map.insert(k, v);
    }
    ToolDefinition {
        name: name.to_string(),
        description: description.to_string(),
        input_schema: make_schema(map, required, true),
    }
}

fn build_tool_catalog() -> Vec<ToolDefinition> {
    vec![
        // Section 2: Session & Play (7)
        immediate_tool(
            "session_status",
            "Return the current edit session status snapshot immediately without blocking on busy phases.",
            json!({}),
            &[],
        ),
        main_tool(
            "session_close",
            "Gracefully shut down the interactive edit session.",
            json!({
                "save": { "type": "boolean", "default": false, "description": "Save dirty scenes before closing." }
            }),
            &[],
        ),
        main_tool(
            "play_enter",
            "Enter Play Mode from Edit Mode.",
            json!({}),
            &[],
        ),
        main_tool(
            "play_stop",
            "Exit Play Mode and restore Edit Mode scene state.",
            json!({}),
            &[],
        ),
        main_tool(
            "play_pause",
            "Pause simulation in Play Mode.",
            json!({}),
            &[],
        ),
        main_tool(
            "play_resume",
            "Resume simulation from a paused Play Mode state.",
            json!({}),
            &[],
        ),
        main_tool(
            "play_step",
            "Advance simulation by a specified number of frames while paused in Play Mode.",
            json!({
                "frames": { "type": "integer", "minimum": 1, "default": 1, "description": "Number of frames to step." }
            }),
            &[],
        ),
        // Section 3: Scenes (9)
        main_tool(
            "scene_new",
            "Create a new scene in the editor.",
            json!({
                "setup": {
                    "type": "string",
                    "enum": ["empty", "default"],
                    "default": "default",
                    "description": "Scene setup template ('empty' or 'default' with camera and directional light)."
                },
                "mode": {
                    "type": "string",
                    "enum": ["single", "additive"],
                    "default": "single",
                    "description": "Whether to replace open scenes or open additively."
                }
            }),
            &[],
        ),
        main_tool(
            "scene_open",
            "Open an existing scene asset by path.",
            json!({
                "path": { "type": "string", "description": "Project-relative scene asset path (e.g. 'Assets/Scenes/Main.unity')." },
                "mode": {
                    "type": "string",
                    "enum": ["single", "additive", "additive_without_loading"],
                    "default": "single",
                    "description": "OpenSceneMode for loading the scene."
                }
            }),
            &["path"],
        ),
        main_tool(
            "scene_close",
            "Close an open scene.",
            json!({
                "scene": { "type": "string", "description": "Scene name or asset path to close." },
                "removeScene": { "type": "boolean", "default": true, "description": "Remove the scene from the hierarchy instead of leaving it unloaded." }
            }),
            &["scene"],
        ),
        main_tool(
            "scene_set_active",
            "Set the active scene among currently loaded scenes.",
            json!({
                "scene": { "type": "string", "description": "Scene name or asset path to make active." }
            }),
            &["scene"],
        ),
        main_tool(
            "scene_save",
            "Save the active scene or a specified open scene.",
            json!({
                "scene": { "type": "string", "description": "Optional scene name or path; defaults to active scene." }
            }),
            &[],
        ),
        main_tool(
            "scene_save_as",
            "Save a scene to a new asset path.",
            json!({
                "path": { "type": "string", "description": "Destination project-relative .unity path." },
                "scene": { "type": "string", "description": "Optional source scene name or path; defaults to active scene." },
                "saveAsCopy": { "type": "boolean", "default": false, "description": "Save a copy without changing the open scene's path." }
            }),
            &["path"],
        ),
        main_tool(
            "scene_save_all",
            "Save all open modified scenes.",
            json!({}),
            &[],
        ),
        main_tool(
            "scene_hierarchy",
            "Inspect the GameObject hierarchy for open scenes.",
            json!({
                "scene": { "type": "string", "description": "Optional scene name or path filter." },
                "root": {
                    "description": "Optional root GameObject target (instanceId or hierarchy path).",
                    "oneOf": [{ "type": "integer" }, { "type": "string" }]
                },
                "maxDepth": { "type": "integer", "minimum": 0, "description": "Optional maximum traversal depth." },
                "includeComponents": { "type": "boolean", "default": true, "description": "Include component type names on each node." },
                "includeInactive": { "type": "boolean", "default": true, "description": "Include inactive GameObjects." }
            }),
            &[],
        ),
        main_tool(
            "scene_find",
            "Search for GameObjects in open scenes by name, tag, layer, or component type.",
            json!({
                "name": { "type": "string", "description": "Substring or pattern matching GameObject name." },
                "tag": { "type": "string", "description": "Filter by Unity tag." },
                "layer": {
                    "description": "Filter by layer name or index.",
                    "oneOf": [{ "type": "integer" }, { "type": "string" }]
                },
                "component": { "type": "string", "description": "Filter to GameObjects having this component type." },
                "scene": { "type": "string", "description": "Optional scene name or path filter." },
                "includeInactive": { "type": "boolean", "default": true },
                "limit": { "type": "integer", "minimum": 1, "default": 100 }
            }),
            &[],
        ),
        // Section 4: Objects, Transforms, Components, Properties & Undo (16)
        main_tool(
            "gameobject_create",
            "Create a new GameObject or primitive in the scene.",
            json!({
                "name": { "type": "string", "default": "GameObject", "description": "Name for the new GameObject." },
                "primitive": {
                    "type": "string",
                    "enum": ["Sphere", "Capsule", "Cylinder", "Cube", "Plane", "Quad"],
                    "description": "Optional PrimitiveType to create."
                },
                "parent": {
                    "description": "Optional parent GameObject target (instanceId or path).",
                    "oneOf": [{ "type": "integer" }, { "type": "string" }]
                },
                "scene": { "type": "string", "description": "Optional target scene name or path." },
                "position": vec3_schema("Optional initial position."),
                "rotation": vec3_schema("Optional initial Euler rotation in degrees."),
                "scale": vec3_schema("Optional initial local scale."),
                "components": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Optional component type names to attach on creation."
                },
                "tag": { "type": "string" },
                "layer": { "oneOf": [{ "type": "integer" }, { "type": "string" }] },
                "active": { "type": "boolean", "default": true }
            }),
            &[],
        ),
        main_target_tool(
            "gameobject_duplicate",
            "Duplicate an existing GameObject.",
            json!({
                "name": { "type": "string", "description": "Optional name override for the duplicate." },
                "parent": {
                    "description": "Optional parent override.",
                    "oneOf": [{ "type": "integer" }, { "type": "string" }]
                }
            }),
            &[],
        ),
        main_target_tool(
            "gameobject_delete",
            "Delete a GameObject from the scene (supports Undo).",
            json!({}),
            &[],
        ),
        main_target_tool(
            "gameobject_modify",
            "Modify GameObject metadata such as name, active state, tag, layer, static flags, or parent.",
            json!({
                "name": { "type": "string" },
                "active": { "type": "boolean" },
                "tag": { "type": "string" },
                "layer": { "oneOf": [{ "type": "integer" }, { "type": "string" }] },
                "isStatic": { "type": "boolean" },
                "parent": {
                    "description": "New parent target, or null to move to scene root.",
                    "oneOf": [{ "type": "integer" }, { "type": "string" }, { "type": "null" }]
                },
                "worldPositionStays": { "type": "boolean", "default": true },
                "siblingIndex": { "type": "integer", "minimum": 0 }
            }),
            &[],
        ),
        main_target_tool(
            "transform_get",
            "Read a GameObject's world and local Transform (and RectTransform if present).",
            json!({}),
            &[],
        ),
        main_target_tool(
            "transform_set",
            "Update a GameObject's Transform position, rotation, or scale.",
            json!({
                "space": { "type": "string", "enum": ["local", "world"], "default": "local" },
                "position": vec3_schema("Position vector."),
                "rotation": vec3_schema("Euler angles in degrees."),
                "quaternion": {
                    "type": "object",
                    "properties": {
                        "x": { "type": "number" },
                        "y": { "type": "number" },
                        "z": { "type": "number" },
                        "w": { "type": "number" }
                    },
                    "required": ["x", "y", "z", "w"]
                },
                "scale": vec3_schema("Local scale vector.")
            }),
            &[],
        ),
        main_target_tool(
            "component_add",
            "Add a component by type name to a GameObject.",
            json!({
                "type": { "type": "string", "description": "Component type name (short or assembly-qualified)." }
            }),
            &["type"],
        ),
        main_target_tool(
            "component_remove",
            "Remove a component from a GameObject.",
            json!({
                "component": {
                    "description": "Component type name or instanceId.",
                    "oneOf": [{ "type": "integer" }, { "type": "string" }]
                },
                "index": { "type": "integer", "minimum": 0, "default": 0, "description": "Index when multiple components of the same type exist." }
            }),
            &["component"],
        ),
        main_target_tool(
            "component_set_enabled",
            "Enable or disable a Behaviour, Renderer, or Collider component.",
            json!({
                "component": {
                    "description": "Component type name or instanceId.",
                    "oneOf": [{ "type": "integer" }, { "type": "string" }]
                },
                "index": { "type": "integer", "minimum": 0, "default": 0 },
                "enabled": { "type": "boolean" }
            }),
            &["component", "enabled"],
        ),
        main_target_tool(
            "component_reorder",
            "Move a component up or down in a GameObject's component list.",
            json!({
                "component": {
                    "description": "Component type name or instanceId.",
                    "oneOf": [{ "type": "integer" }, { "type": "string" }]
                },
                "index": { "type": "integer", "minimum": 0, "default": 0 },
                "direction": { "type": "string", "enum": ["up", "down"] },
                "steps": { "type": "integer", "minimum": 1, "default": 1 }
            }),
            &["component", "direction"],
        ),
        main_target_tool(
            "property_get",
            "Read serialized properties from a GameObject or Component via SerializedObject.",
            json!({
                "component": {
                    "description": "Optional component type name or instanceId.",
                    "oneOf": [{ "type": "integer" }, { "type": "string" }]
                },
                "componentIndex": { "type": "integer", "minimum": 0, "default": 0 },
                "propertyPath": { "type": "string", "description": "Optional SerializedProperty path; omit to list all visible properties." },
                "maxDepth": { "type": "integer", "minimum": 1, "default": 4 }
            }),
            &[],
        ),
        main_target_tool(
            "property_set",
            "Write a serialized property value on a GameObject or Component via SerializedObject (with Undo).",
            json!({
                "component": {
                    "description": "Optional component type name or instanceId.",
                    "oneOf": [{ "type": "integer" }, { "type": "string" }]
                },
                "componentIndex": { "type": "integer", "minimum": 0, "default": 0 },
                "propertyPath": { "type": "string", "description": "SerializedProperty path to modify." },
                "value": { "description": "New property value (scalar, vector, color, object reference, or array)." }
            }),
            &["propertyPath", "value"],
        ),
        main_tool(
            "undo_begin_group",
            "Start a named Undo group so subsequent edits collapse into one undo step.",
            json!({
                "name": { "type": "string", "description": "Name for the Undo group." }
            }),
            &["name"],
        ),
        main_tool(
            "undo_end_group",
            "Collapse and finish the current Undo group.",
            json!({
                "group": { "type": "integer", "description": "Optional group index returned by undo_begin_group." }
            }),
            &[],
        ),
        main_tool(
            "undo",
            "Perform one or more editor Undo operations.",
            json!({
                "steps": { "type": "integer", "minimum": 1, "default": 1 }
            }),
            &[],
        ),
        main_tool(
            "redo",
            "Perform one or more editor Redo operations.",
            json!({
                "steps": { "type": "integer", "minimum": 1, "default": 1 }
            }),
            &[],
        ),
        // Section 5: Prefabs (9)
        main_tool(
            "prefab_instantiate",
            "Instantiate a prefab asset into the active or specified scene as a prefab instance.",
            json!({
                "assetPath": { "type": "string", "description": "Project-relative path to the .prefab asset." },
                "parent": {
                    "description": "Optional parent GameObject target.",
                    "oneOf": [{ "type": "integer" }, { "type": "string" }]
                },
                "scene": { "type": "string", "description": "Optional target scene name or path." },
                "position": vec3_schema("Optional world position."),
                "rotation": vec3_schema("Optional Euler rotation in degrees."),
                "name": { "type": "string", "description": "Optional name override." }
            }),
            &["assetPath"],
        ),
        main_target_tool(
            "prefab_overrides_get",
            "List property modifications, added/removed components, and added GameObjects on a prefab instance.",
            json!({}),
            &[],
        ),
        main_target_tool(
            "prefab_override_apply",
            "Apply prefab instance overrides back to the source prefab asset.",
            json!({
                "scope": { "type": "string", "enum": ["all", "property", "component", "gameobject"], "default": "all" },
                "component": { "oneOf": [{ "type": "integer" }, { "type": "string" }] },
                "propertyPath": { "type": "string" }
            }),
            &[],
        ),
        main_target_tool(
            "prefab_override_revert",
            "Revert prefab instance overrides back to the source prefab asset values.",
            json!({
                "scope": { "type": "string", "enum": ["all", "property", "component", "gameobject"], "default": "all" },
                "component": { "oneOf": [{ "type": "integer" }, { "type": "string" }] },
                "propertyPath": { "type": "string" }
            }),
            &[],
        ),
        main_target_tool(
            "prefab_create",
            "Save a scene GameObject as a new prefab asset.",
            json!({
                "assetPath": { "type": "string", "description": "Destination project-relative .prefab path." },
                "connect": { "type": "boolean", "default": true, "description": "Connect the scene GameObject to the newly created prefab." },
                "variant": { "type": "boolean", "default": false, "description": "Create a prefab variant when target is already a prefab instance." }
            }),
            &["assetPath"],
        ),
        main_target_tool(
            "prefab_unpack",
            "Unpack a prefab instance in the scene.",
            json!({
                "mode": { "type": "string", "enum": ["outermost_root", "completely"], "default": "outermost_root" }
            }),
            &[],
        ),
        main_tool(
            "prefab_edit_open",
            "Open a prefab asset in isolated Prefab Stage editing mode.",
            json!({
                "assetPath": { "type": "string", "description": "Project-relative path to the .prefab asset." }
            }),
            &["assetPath"],
        ),
        main_tool(
            "prefab_edit_save",
            "Save changes in the currently open Prefab Stage.",
            json!({}),
            &[],
        ),
        main_tool(
            "prefab_edit_close",
            "Close the currently open Prefab Stage and return to the main scene stage.",
            json!({
                "save": { "type": "boolean", "default": false, "description": "Save changes before closing." }
            }),
            &[],
        ),
        // Section 6: Assets & Settings (15)
        main_tool(
            "asset_list",
            "List assets under a project directory.",
            json!({
                "directory": { "type": "string", "default": "Assets", "description": "Project-relative directory path." },
                "recursive": { "type": "boolean", "default": true },
                "limit": { "type": "integer", "minimum": 1, "default": 200 },
                "offset": { "type": "integer", "minimum": 0, "default": 0 }
            }),
            &[],
        ),
        main_tool(
            "asset_find",
            "Search the AssetDatabase using a Unity AssetDatabase.FindAssets filter string.",
            json!({
                "filter": { "type": "string", "description": "Search filter (e.g. 't:Material', 'l:UI', or name substring)." },
                "searchInFolders": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Optional list of project-relative folders to search."
                },
                "limit": { "type": "integer", "minimum": 1, "default": 200 }
            }),
            &["filter"],
        ),
        main_tool(
            "asset_info",
            "Get metadata (GUID, main type, importer, labels, dependencies) for an asset.",
            json!({
                "assetPath": { "type": "string", "description": "Project-relative asset path." },
                "guid": { "type": "string", "description": "Alternative asset GUID." },
                "includeDependencies": { "type": "boolean", "default": false }
            }),
            &[],
        ),
        main_tool(
            "asset_create",
            "Create a new asset (ScriptableObject, Material, folder, or text/script file).",
            json!({
                "assetPath": { "type": "string", "description": "Destination project-relative asset path." },
                "type": { "type": "string", "description": "Asset type name (e.g. 'Material', 'Folder', 'ScriptableObject' subclass, or 'Text')." },
                "shader": { "type": "string", "description": "Optional shader name when creating a Material." },
                "content": { "type": "string", "description": "Optional text content when creating a text or C# script file." },
                "properties": { "type": "object", "description": "Optional initial serialized property map." }
            }),
            &["assetPath", "type"],
        ),
        main_tool(
            "asset_copy",
            "Copy an asset to a new path via AssetDatabase.CopyAsset.",
            json!({
                "sourcePath": { "type": "string" },
                "destinationPath": { "type": "string" }
            }),
            &["sourcePath", "destinationPath"],
        ),
        main_tool(
            "asset_move",
            "Move or rename an asset via AssetDatabase.MoveAsset.",
            json!({
                "sourcePath": { "type": "string" },
                "destinationPath": { "type": "string" }
            }),
            &["sourcePath", "destinationPath"],
        ),
        main_tool(
            "asset_delete",
            "Delete an asset via AssetDatabase.DeleteAsset.",
            json!({
                "assetPath": { "type": "string" }
            }),
            &["assetPath"],
        ),
        main_tool(
            "asset_property_get",
            "Read serialized properties from an asset (Material, ScriptableObject, etc.).",
            json!({
                "assetPath": { "type": "string" },
                "propertyPath": { "type": "string", "description": "Optional SerializedProperty path; omit to list properties." },
                "maxDepth": { "type": "integer", "minimum": 1, "default": 4 }
            }),
            &["assetPath"],
        ),
        main_tool(
            "asset_property_set",
            "Modify a serialized property on an asset and mark it dirty/saved.",
            json!({
                "assetPath": { "type": "string" },
                "propertyPath": { "type": "string" },
                "value": { "description": "New property value." },
                "save": { "type": "boolean", "default": true }
            }),
            &["assetPath", "propertyPath", "value"],
        ),
        main_tool(
            "importer_get",
            "Read AssetImporter settings for an asset.",
            json!({
                "assetPath": { "type": "string" },
                "propertyPath": { "type": "string", "description": "Optional importer property path." }
            }),
            &["assetPath"],
        ),
        main_tool(
            "importer_set",
            "Update AssetImporter settings and optionally reimport the asset.",
            json!({
                "assetPath": { "type": "string" },
                "settings": { "type": "object", "description": "Map of importer property names/paths to values." },
                "reimport": { "type": "boolean", "default": true }
            }),
            &["assetPath", "settings"],
        ),
        main_tool(
            "asset_refresh",
            "Refresh the AssetDatabase to detect external file changes.",
            json!({
                "force": { "type": "boolean", "default": false }
            }),
            &[],
        ),
        main_tool(
            "asset_reimport",
            "Force reimport of a specific asset.",
            json!({
                "assetPath": { "type": "string" }
            }),
            &["assetPath"],
        ),
        main_tool(
            "project_settings_get",
            "Read values from a ProjectSettings asset (e.g. TagManager, PhysicsManager, GraphicsSettings, TimeManager).",
            json!({
                "asset": { "type": "string", "description": "Settings asset name or path (e.g. 'TagManager' or 'ProjectSettings/TagManager.asset')." },
                "propertyPath": { "type": "string", "description": "Optional SerializedProperty path." }
            }),
            &["asset"],
        ),
        main_tool(
            "project_settings_set",
            "Modify a property in a ProjectSettings asset and save.",
            json!({
                "asset": { "type": "string", "description": "Settings asset name or path." },
                "propertyPath": { "type": "string" },
                "value": { "description": "New property value." }
            }),
            &["asset", "propertyPath", "value"],
        ),
        // Section 7: Camera, Screenshots, Input & Wait (9)
        main_tool(
            "editor_camera_get",
            "Get the current edit-mode viewport camera pose, projection, and clipping planes.",
            json!({}),
            &[],
        ),
        main_tool(
            "editor_camera_set",
            "Set the edit-mode viewport camera position, orientation, target, or projection parameters.",
            json!({
                "position": vec3_schema("Camera world position."),
                "rotation": vec3_schema("Camera Euler rotation in degrees."),
                "lookAt": vec3_schema("Optional world point for the camera to look at."),
                "fov": { "type": "number", "minimum": 1.0, "maximum": 179.0 },
                "orthographic": { "type": "boolean" },
                "orthographicSize": { "type": "number", "minimum": 0.001 },
                "nearClip": { "type": "number", "minimum": 0.0001 },
                "farClip": { "type": "number", "minimum": 0.01 }
            }),
            &[],
        ),
        main_target_tool(
            "editor_camera_focus",
            "Frame the edit-mode viewport camera on a GameObject or world bounds.",
            json!({
                "distance": { "type": "number", "minimum": 0.01, "description": "Optional framing distance override." },
                "padding": { "type": "number", "minimum": 1.0, "default": 1.5, "description": "Framing margin multiplier." }
            }),
            &[],
        ),
        main_tool(
            "screenshot",
            "Capture a PNG/JPEG screenshot from the scene/editor camera, game camera, or a specific Camera component.",
            json!({
                "source": {
                    "type": "string",
                    "enum": ["auto", "editor", "game", "camera"],
                    "default": "auto",
                    "description": "Which camera view to capture."
                },
                "camera": {
                    "description": "Target Camera GameObject when source is 'camera'.",
                    "oneOf": [{ "type": "integer" }, { "type": "string" }]
                },
                "width": { "type": "integer", "minimum": 1, "maximum": 4096 },
                "height": { "type": "integer", "minimum": 1, "maximum": 4096 },
                "format": { "type": "string", "enum": ["png", "jpeg"], "default": "png" },
                "quality": { "type": "integer", "minimum": 1, "maximum": 100, "default": 90 },
                "savePath": { "type": "string", "description": "Optional file path to also write the captured image." }
            }),
            &[],
        ),
        main_tool(
            "input_mouse",
            "Inject synthetic mouse move, click, button down/up, drag, or scroll events into Play Mode.",
            json!({
                "action": {
                    "type": "string",
                    "enum": ["move", "down", "up", "click", "drag", "scroll"]
                },
                "x": { "type": "number", "description": "Viewport X coordinate (pixels, or normalized 0..1 when normalized=true)." },
                "y": { "type": "number", "description": "Viewport Y coordinate." },
                "toX": { "type": "number", "description": "End X coordinate for drag." },
                "toY": { "type": "number", "description": "End Y coordinate for drag." },
                "button": { "type": "integer", "minimum": 0, "maximum": 4, "default": 0 },
                "deltaX": { "type": "number", "default": 0.0 },
                "deltaY": { "type": "number", "default": 0.0 },
                "normalized": { "type": "boolean", "default": false },
                "frames": { "type": "integer", "minimum": 1, "default": 1 }
            }),
            &["action"],
        ),
        main_tool(
            "input_key",
            "Inject synthetic keyboard press, down, or up events into Play Mode.",
            json!({
                "action": { "type": "string", "enum": ["down", "up", "press"] },
                "key": { "type": "string", "description": "Unity KeyCode name (e.g. 'W', 'Space', 'Return', 'LeftArrow')." },
                "frames": { "type": "integer", "minimum": 1, "default": 1 }
            }),
            &["action", "key"],
        ),
        main_tool(
            "input_text",
            "Inject text input characters into the active UI/game input handler.",
            json!({
                "text": { "type": "string" }
            }),
            &["text"],
        ),
        main_tool(
            "wait_frames",
            "Advance and wait for a specific number of rendered/simulated frames.",
            json!({
                "frames": { "type": "integer", "minimum": 1, "default": 1 }
            }),
            &[],
        ),
        main_tool(
            "wait_for",
            "Wait until a condition is met (console log match, object presence, property value, or phase).",
            json!({
                "condition": {
                    "type": "string",
                    "enum": ["log", "phase", "object_exists", "object_missing", "property"]
                },
                "pattern": { "type": "string", "description": "Substring or regex pattern for 'log' condition." },
                "regex": { "type": "boolean", "default": false },
                "levels": {
                    "type": "array",
                    "items": { "type": "string", "enum": ["log", "warning", "error", "assert", "exception"] }
                },
                "afterSeq": { "type": "integer", "minimum": 0 },
                "phase": { "type": "string", "description": "Target SessionPhase for 'phase' condition." },
                "target": { "oneOf": [{ "type": "integer" }, { "type": "string" }] },
                "component": { "oneOf": [{ "type": "integer" }, { "type": "string" }] },
                "propertyPath": { "type": "string" },
                "equals": { "description": "Expected property value for 'property' condition." },
                "maxFrames": { "type": "integer", "minimum": 1 }
            }),
            &["condition"],
        ),
        // Section 8: Console, Compilation, Tests & Editor Commands (7)
        immediate_tool(
            "console_read",
            "Read buffered Unity console logs immediately with optional level/text/regex filtering and pagination.",
            json!({
                "levels": {
                    "type": "array",
                    "items": { "type": "string", "enum": ["log", "warning", "error", "assert", "exception"] },
                    "description": "Optional list of log levels to include."
                },
                "search": { "type": "string", "description": "Optional substring or regex search pattern." },
                "regex": { "type": "boolean", "default": false, "description": "Treat 'search' as a regular expression." },
                "offset": { "type": "integer", "minimum": 0, "default": 0 },
                "limit": { "type": "integer", "minimum": 0, "default": 200 }
            }),
            &[],
        ),
        immediate_tool(
            "console_clear",
            "Clear the in-memory console log buffer immediately.",
            json!({}),
            &[],
        ),
        main_tool(
            "scripts_compile",
            "Compile project C# scripts and trigger domain reload on success, returning structured diagnostics.",
            json!({
                "reload": { "type": "boolean", "default": true, "description": "Perform domain reload if compilation succeeds." }
            }),
            &[],
        ),
        main_tool(
            "tests_run",
            "Run Unity Test Framework EditMode or PlayMode tests and return parsed NUnit results.",
            json!({
                "mode": { "type": "string", "enum": ["editmode", "playmode"], "default": "editmode" },
                "filter": { "type": "string", "description": "Optional test name or regex filter." },
                "category": { "type": "string", "description": "Optional NUnit category filter." },
                "assembly": { "type": "string", "description": "Optional test assembly name." }
            }),
            &[],
        ),
        main_tool(
            "menu_list",
            "List registered [MenuItem] commands discovered in loaded editor assemblies.",
            json!({
                "prefix": { "type": "string", "description": "Optional menu path prefix filter." }
            }),
            &[],
        ),
        main_tool(
            "menu_execute",
            "Execute a registered [MenuItem] command by path.",
            json!({
                "menuPath": { "type": "string", "description": "Exact MenuItem path (e.g. 'Tools/Build Levels')." }
            }),
            &["menuPath"],
        ),
        main_tool(
            "editor_invoke",
            "Invoke a public static C# editor method with optional JSON arguments.",
            json!({
                "typeName": { "type": "string", "description": "Full type name (namespace.TypeName)." },
                "methodName": { "type": "string", "description": "Static method name." },
                "args": {
                    "type": "array",
                    "default": [],
                    "description": "Optional JSON arguments converted to parameter types."
                }
            }),
            &["typeName", "methodName"],
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn tool_catalog_has_72_unique_valid_tools() {
        let tools = all_tools();
        assert_eq!(tools.len(), 72, "expected exact 72 MCP tools");

        let mut names = HashSet::new();
        for tool in tools {
            assert!(
                names.insert(tool.name.as_str()),
                "duplicate tool {}",
                tool.name
            );
            assert!(
                !tool.description.is_empty(),
                "empty description for {}",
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
                .expect("schema must have properties object");
            if is_immediate_tool(&tool.name) {
                assert!(!props.contains_key("wait"));
                assert!(!props.contains_key("timeoutMs"));
            } else {
                assert!(
                    props.contains_key("wait"),
                    "main-thread tool {} missing wait param",
                    tool.name
                );
                assert!(
                    props.contains_key("timeoutMs"),
                    "main-thread tool {} missing timeoutMs param",
                    tool.name
                );
            }
        }
    }
}
