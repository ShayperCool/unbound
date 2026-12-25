use serde_json::json;

use super::ToolDefinition;
use super::schema::{
    layer_schema, main_tool, main_tool_with_defs, quat_schema, strict_color_schema,
    strict_culling_mask_schema, strict_rect_schema, vec3_schema,
};

pub(super) fn scene_tools() -> Vec<ToolDefinition> {
    vec![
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
    ]
}

pub(super) fn gameobject_component_undo_tools() -> Vec<ToolDefinition> {
    vec![
        // ── Section 4: GameObjects, Transforms, Components, Properties & Undo (16) ─────────
        main_tool_with_defs(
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
                "position": { "$ref": "#/$defs/vec3" },
                "localPosition": { "$ref": "#/$defs/vec3" },
                "rotation": { "$ref": "#/$defs/quat" },
                "localRotation": { "$ref": "#/$defs/quat" },
                "eulerAngles": { "$ref": "#/$defs/vec3" },
                "localEulerAngles": { "$ref": "#/$defs/vec3" },
                "localScale": { "$ref": "#/$defs/vec3" },
                "active": { "type": "boolean" },
                "tag": { "type": "string" },
                "layer": layer_schema(),
                "undoGroupName": { "type": "string" }
            }),
            &[],
            json!({
                "vec3": vec3_schema(),
                "quat": quat_schema()
            }),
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
    ]
}

pub(super) fn camera_light_undo_tools() -> Vec<ToolDefinition> {
    vec![
        // ── Section 24: Camera & Light Inspection/Config + Undo/Redo Control ──────────────────
        main_tool(
            "light_configure",
            "One-call read/write configuration for a Light component (type, color, intensity, range, spotAngle, shadows, shadowStrength, shadowBias, cullingMask, lightmapBakeType) with Undo.",
            json!({
                "id": { "type": "string", "description": "GameObject or Light component handle." },
                "type": { "oneOf": [{ "type": "string", "enum": ["Spot", "Directional", "Point", "Area", "Rectangle", "Disc", "Pyramid", "Box", "Tube"] }, { "type": "integer", "minimum": 0 }] },
                "color": strict_color_schema(),
                "intensity": { "type": "number", "minimum": 0 },
                "range": { "type": "number", "minimum": 0 },
                "spotAngle": { "type": "number", "minimum": 1, "maximum": 179 },
                "shadows": { "oneOf": [{ "type": "string", "enum": ["None", "Hard", "Soft"] }, { "type": "integer", "minimum": 0, "maximum": 2 }] },
                "shadowStrength": { "type": "number", "minimum": 0, "maximum": 1 },
                "shadowBias": { "type": "number", "minimum": 0, "maximum": 2 },
                "cullingMask": strict_culling_mask_schema(),
                "lightmapBakeType": { "oneOf": [{ "type": "string", "enum": ["Realtime", "Baked", "Mixed"] }, { "type": "integer", "enum": [1, 2, 4] }] },
                "enabled": { "type": "boolean" },
                "undoGroupName": { "type": "string" }
            }),
            &["id"],
        ),
        main_tool(
            "camera_configure",
            "One-call read/write configuration for a Camera component (clearFlags, backgroundColor, fieldOfView, orthographic, orthographicSize, nearClipPlane, farClipPlane, depth, cullingMask, rect, allowHDR, allowMSAA) with Undo.",
            json!({
                "id": { "type": "string", "description": "GameObject or Camera component handle." },
                "clearFlags": { "oneOf": [{ "type": "string", "enum": ["Skybox", "Color", "SolidColor", "Depth", "Nothing"] }, { "type": "integer", "minimum": 1, "maximum": 4 }] },
                "backgroundColor": strict_color_schema(),
                "fieldOfView": { "type": "number", "exclusiveMinimum": 0, "exclusiveMaximum": 180 },
                "orthographic": { "type": "boolean" },
                "orthographicSize": { "type": "number", "exclusiveMinimum": 0 },
                "nearClipPlane": { "type": "number", "exclusiveMinimum": 0 },
                "farClipPlane": { "type": "number", "exclusiveMinimum": 0 },
                "depth": { "type": "number" },
                "cullingMask": strict_culling_mask_schema(),
                "rect": strict_rect_schema(),
                "allowHDR": { "type": "boolean" },
                "allowMSAA": { "type": "boolean" },
                "enabled": { "type": "boolean" },
                "undoGroupName": { "type": "string" }
            }),
            &["id"],
        ),
        main_tool(
            "undo_redo",
            "Performs 'undo' or 'redo' for 1 or N steps and returns the updated Undo/Redo stack summary.",
            json!({
                "action": { "type": "string", "enum": ["undo", "redo"] },
                "steps": { "type": "integer", "minimum": 1, "maximum": 100, "default": 1 }
            }),
            &["action"],
        ),
        main_tool(
            "undo_history_get",
            "Inspects current Undo and Redo group names, stack depths, and active explicit Undo group state.",
            json!({
                "limit": { "type": "integer", "minimum": 1, "maximum": 500, "default": 50 }
            }),
            &[],
        ),
    ]
}
