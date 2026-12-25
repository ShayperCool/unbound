use serde_json::json;

use super::ToolDefinition;
use super::schema::{main_tool, quat_schema, vec3_schema};

pub(super) fn prefab_tools() -> Vec<ToolDefinition> {
    vec![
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
            "Lists source prefab asset path/GUID, property modifications (with instanceValue vs prefabValue), object overrides, added/removed components, and added GameObjects on a prefab instance.",
            json!({
                "id": { "type": "string", "description": "Prefab instance GameObject handle." }
            }),
            &["id"],
        ),
        main_tool(
            "prefab_override_apply",
            "Applies overrides from a prefab instance (whole instance, one object, or one property) back to its source prefab asset with Undo/Redo and dirty-asset save.",
            json!({
                "id": { "type": "string", "description": "Prefab instance GameObject handle." },
                "targetId": { "type": "string", "description": "Optional specific object/component handle inside the instance." },
                "propertyPath": { "type": "string", "description": "Optional specific SerializedProperty path (requires targetId)." },
                "undoGroupName": { "type": "string" }
            }),
            &["id"],
        ),
        main_tool(
            "prefab_override_revert",
            "Reverts overrides on a prefab instance (whole instance, one object, or one property) with Undo/Redo.",
            json!({
                "id": { "type": "string", "description": "Prefab instance GameObject handle." },
                "targetId": { "type": "string", "description": "Optional specific object/component handle inside the instance." },
                "propertyPath": { "type": "string", "description": "Optional specific SerializedProperty path (requires targetId)." },
                "undoGroupName": { "type": "string" }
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
            "Unpacks a prefab instance into plain scene GameObjects with Undo/Redo (outermost root or completely nested).",
            json!({
                "id": { "type": "string", "description": "Prefab instance GameObject handle." },
                "mode": {
                    "type": "string",
                    "enum": ["OutermostRoot", "Completely"],
                    "description": "Unpack mode ('OutermostRoot' or 'Completely')."
                },
                "completely": {
                    "type": "boolean",
                    "description": "Shorthand for mode: false => OutermostRoot, true => Completely."
                },
                "undoGroupName": { "type": "string" }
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
    ]
}

pub(super) fn asset_importer_tools() -> Vec<ToolDefinition> {
    vec![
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
            "Reads ProjectSettings sections (buildScenes, tags, layers, player, editor, scriptOrder, all) or an arbitrary ProjectSettings asset.",
            json!({
                "section": {
                    "type": "string",
                    "enum": ["all", "buildScenes", "tags", "layers", "player", "editor", "scriptOrder", "asset"],
                    "default": "all"
                },
                "assetName": { "type": "string", "description": "Settings asset name when section='asset' (e.g. 'TimeManager')." },
                "propertyPath": { "type": "string", "description": "Optional SerializedProperty path when section='asset'." }
            }),
            &[],
        ),
        main_tool(
            "project_settings_set",
            "Updates ProjectSettings sections (buildScenes, tags, layers, player, editor, scriptOrder, asset) and persists them in Unity YAML format.",
            json!({
                "section": {
                    "type": "string",
                    "enum": ["buildScenes", "tags", "layers", "player", "editor", "scriptOrder", "asset"]
                },
                "values": { "description": "Section payload (array/object for buildScenes, {add,remove} for tags, {index: name} for layers, settings object for player/editor, {path, order} for scriptOrder)." },
                "assetName": { "type": "string", "description": "Settings asset name when section='asset'." },
                "propertyPath": { "type": "string", "description": "Property path when section='asset'." },
                "value": { "description": "Property value when section='asset'." }
            }),
            &["section"],
        ),
    ]
}

pub(super) fn scriptable_object_tools() -> Vec<ToolDefinition> {
    vec![
        // ── Section 22: ScriptableObject Asset CRUD ───────────────────────────────────────────
        main_tool(
            "scriptable_object_create",
            "Instantiates any concrete ScriptableObject subclass (built-in or user-compiled script), optionally initializes serialized fields, saves Assets/.../*.asset in Unity YAML with .meta, and returns path + GUID.",
            json!({
                "typeName": { "type": "string", "description": "Full or short ScriptableObject C# type name." },
                "path": { "type": "string", "description": "Destination asset path under Assets/ ending in '.asset'." },
                "fields": { "type": "object", "description": "Optional map of serialized field names/paths to initial values." },
                "overwrite": { "type": "boolean", "default": false }
            }),
            &["typeName", "path"],
        ),
        main_tool(
            "scriptable_object_get",
            "Inspects serialized fields (primitives, enums, vectors, colors, arrays/lists, nested [Serializable] structs/classes, object references) of a ScriptableObject .asset.",
            json!({
                "path": { "type": "string", "description": "Project-relative asset path under Assets/." },
                "guid": { "type": "string", "description": "32-char asset GUID (alternative to path)." },
                "field": { "type": "string", "description": "Optional specific serialized field/propertyPath to inspect." },
                "includeHidden": { "type": "boolean", "default": false }
            }),
            &[],
        ),
        main_tool(
            "scriptable_object_set",
            "Atomically patches serialized fields on a ScriptableObject .asset with Undo, EditorUtility.SetDirty, and AssetDatabase.SaveAssets.",
            json!({
                "path": { "type": "string", "description": "Project-relative asset path under Assets/." },
                "guid": { "type": "string", "description": "32-char asset GUID (alternative to path)." },
                "fields": { "type": "object", "description": "Map of serialized field names/propertyPaths to new values." },
                "save": { "type": "boolean", "default": true },
                "undoGroupName": { "type": "string" }
            }),
            &["fields"],
        ),
    ]
}

pub(super) fn material_shader_tools() -> Vec<ToolDefinition> {
    vec![
        // ── Section 23: Material & Shader Authoring ───────────────────────────────────────────
        main_tool(
            "material_create",
            "Creates a new .mat asset under Assets/ using a named or project shader with optional initial properties, keywords, renderQueue, and instancing flags in Unity YAML + .meta.",
            json!({
                "path": { "type": "string", "description": "Destination path under Assets/ ending in '.mat'." },
                "shader": { "type": "string", "default": "Standard", "description": "Shader name (e.g. 'Standard', 'Universal Render Pipeline/Lit', 'Sprites/Default', 'Unlit/Color') or Assets/.../*.shader path." },
                "properties": { "type": "object", "description": "Optional map of shader property names to values (colors, floats, ints, vectors, or texture paths/GUIDs/{texture, scale?, offset?})." },
                "keywords": { "type": "array", "items": { "type": "string" } },
                "renderQueue": { "type": "integer", "minimum": -1, "maximum": 5000 },
                "enableInstancing": { "type": "boolean" },
                "doubleSidedGI": { "type": "boolean" },
                "overwrite": { "type": "boolean", "default": false }
            }),
            &["path"],
        ),
        main_tool(
            "material_get",
            "Inspects a Material's shader, renderQueue, enableInstancing, doubleSidedGI, enabledKeywords, and all active shader properties (colors, floats/ranges, ints, vectors, textures + scale/offset).",
            json!({
                "path": { "type": "string", "description": "Material asset path under Assets/ or Packages/." },
                "guid": { "type": "string", "description": "32-char Material asset GUID." },
                "id": { "type": "string", "description": "Material, Renderer, or GameObject handle." },
                "includeHidden": { "type": "boolean", "default": false }
            }),
            &[],
        ),
        main_tool(
            "material_set",
            "Atomically updates a Material's shader, shader properties (textures by path/GUID + scale/offset, colors, floats, ints, vectors), keywords, renderQueue, enableInstancing, and doubleSidedGI with Undo + YAML save.",
            json!({
                "path": { "type": "string", "description": "Material asset path under Assets/." },
                "guid": { "type": "string", "description": "32-char Material asset GUID." },
                "id": { "type": "string", "description": "Material, Renderer, or GameObject handle." },
                "shader": { "type": "string", "description": "New shader name or Assets/.../*.shader path." },
                "properties": { "type": "object", "description": "Map of shader property names to values." },
                "keywords": { "type": "array", "items": { "type": "string" }, "description": "Full replacement keyword list (mutually exclusive with enableKeywords/disableKeywords)." },
                "enableKeywords": { "type": "array", "items": { "type": "string" } },
                "disableKeywords": { "type": "array", "items": { "type": "string" } },
                "renderQueue": { "type": "integer", "minimum": -1, "maximum": 5000 },
                "enableInstancing": { "type": "boolean" },
                "doubleSidedGI": { "type": "boolean" },
                "save": { "type": "boolean", "default": true },
                "undoGroupName": { "type": "string" }
            }),
            &[],
        ),
        main_tool(
            "shader_list",
            "Lists available built-in and project shaders with optional substring filter.",
            json!({
                "filter": { "type": "string", "description": "Case-insensitive substring filter on shader name or asset path." },
                "includeHidden": { "type": "boolean", "default": false },
                "includeBuiltIn": { "type": "boolean", "default": true },
                "includeProject": { "type": "boolean", "default": true },
                "limit": { "type": "integer", "minimum": 1, "maximum": 5000, "default": 500 }
            }),
            &[],
        ),
    ]
}

pub(super) fn script_atlas_tools() -> Vec<ToolDefinition> {
    vec![
        // ── Section 28: C# Script, Component & SpriteAtlas Authoring ──────────────────────────
        main_tool(
            "script_create",
            "Generates a Unity C# script (MonoBehaviour, ScriptableObject, Editor, EditorWindow, or PlainClass) at Assets/.../*.cs with .meta and optional immediate scripts_compile.",
            json!({
                "path": { "type": "string", "description": "Destination path under Assets/ ending in '.cs'." },
                "template": { "type": "string", "enum": ["MonoBehaviour", "ScriptableObject", "Editor", "EditorWindow", "PlainClass"], "default": "MonoBehaviour" },
                "className": { "type": "string", "description": "C# class name (defaults to file stem)." },
                "namespace": { "type": "string" },
                "targetType": { "type": "string", "description": "Target type for [CustomEditor(typeof(...))] when template='Editor'." },
                "menuName": { "type": "string", "description": "Menu path for [CreateAssetMenu] or [MenuItem]." },
                "body": { "type": "string", "description": "Optional member code inserted inside the generated class body." },
                "contents": { "type": "string", "description": "Optional full explicit C# source (mutually exclusive with body)." },
                "compile": { "type": "boolean", "default": false, "description": "If true, immediately runs scripts_compile and returns diagnostics." },
                "reload": { "type": "boolean", "default": true, "description": "Whether to domain-reload when compile=true." },
                "overwrite": { "type": "boolean", "default": false }
            }),
            &["path"],
        ),
        main_tool(
            "component_copy_values",
            "Copies serialized field values from one component instance to another component of the same type with Undo.",
            json!({
                "sourceId": { "type": "string", "description": "Source Component handle (or GameObject handle when componentType is specified)." },
                "targetId": { "type": "string", "description": "Target Component handle (or GameObject handle when componentType is specified)." },
                "componentType": { "type": "string", "description": "Component type name (required when sourceId/targetId are GameObject handles)." },
                "excludeFields": { "type": "array", "items": { "type": "string" }, "description": "Optional serialized property names/paths to exclude." },
                "undoGroupName": { "type": "string" }
            }),
            &["sourceId", "targetId"],
        ),
        main_tool(
            "sprite_atlas_create",
            "Creates a .spriteatlasv2 or .spriteatlas Unity YAML asset + .meta with optional initial packables, packing settings, and texture settings.",
            json!({
                "path": { "type": "string", "description": "Destination path under Assets/ ending in '.spriteatlasv2' or '.spriteatlas'." },
                "packables": { "type": "array", "items": { "type": "string" }, "description": "Initial sprite, texture, or folder asset paths/GUIDs." },
                "includeInBuild": { "type": "boolean", "default": true },
                "padding": { "type": "integer", "minimum": 0, "maximum": 64 },
                "blockOffset": { "type": "integer", "minimum": 0 },
                "allowRotation": { "type": "boolean" },
                "enableRotation": { "type": "boolean" },
                "tightPacking": { "type": "boolean" },
                "enableTightPacking": { "type": "boolean" },
                "enableAlphaDilation": { "type": "boolean" },
                "sRGB": { "type": "boolean" },
                "filterMode": { "oneOf": [{ "type": "string", "enum": ["Point", "Bilinear", "Trilinear"] }, { "type": "integer", "minimum": 0, "maximum": 2 }] },
                "generateMipMaps": { "type": "boolean" },
                "readable": { "type": "boolean" },
                "anisoLevel": { "type": "integer", "minimum": 0, "maximum": 16 },
                "packingSettings": {
                    "type": "object",
                    "properties": {
                        "padding": { "type": "integer", "minimum": 0, "maximum": 64 },
                        "blockOffset": { "type": "integer", "minimum": 0 },
                        "allowRotation": { "type": "boolean" },
                        "enableRotation": { "type": "boolean" },
                        "tightPacking": { "type": "boolean" },
                        "enableTightPacking": { "type": "boolean" },
                        "enableAlphaDilation": { "type": "boolean" }
                    },
                    "additionalProperties": false
                },
                "textureSettings": {
                    "type": "object",
                    "properties": {
                        "sRGB": { "type": "boolean" },
                        "filterMode": { "oneOf": [{ "type": "string", "enum": ["Point", "Bilinear", "Trilinear"] }, { "type": "integer", "minimum": 0, "maximum": 2 }] },
                        "generateMipMaps": { "type": "boolean" },
                        "readable": { "type": "boolean" },
                        "anisoLevel": { "type": "integer", "minimum": 0, "maximum": 16 }
                    },
                    "additionalProperties": false
                },
                "overwrite": { "type": "boolean", "default": false }
            }),
            &["path"],
        ),
        main_tool(
            "sprite_atlas_configure",
            "Reads or updates an existing .spriteatlasv2/.spriteatlas asset's packables (add/remove/replace), packing settings, and texture settings with Undo.",
            json!({
                "path": { "type": "string", "description": "SpriteAtlas asset path under Assets/." },
                "guid": { "type": "string", "description": "32-char SpriteAtlas asset GUID." },
                "packables": { "type": "array", "items": { "type": "string" }, "description": "Full replacement packable list (mutually exclusive with addPackables/removePackables)." },
                "addPackables": { "type": "array", "items": { "type": "string" } },
                "removePackables": { "type": "array", "items": { "type": "string" } },
                "includeInBuild": { "type": "boolean" },
                "padding": { "type": "integer", "minimum": 0, "maximum": 64 },
                "blockOffset": { "type": "integer", "minimum": 0 },
                "allowRotation": { "type": "boolean" },
                "enableRotation": { "type": "boolean" },
                "tightPacking": { "type": "boolean" },
                "enableTightPacking": { "type": "boolean" },
                "enableAlphaDilation": { "type": "boolean" },
                "sRGB": { "type": "boolean" },
                "filterMode": { "oneOf": [{ "type": "string", "enum": ["Point", "Bilinear", "Trilinear"] }, { "type": "integer", "minimum": 0, "maximum": 2 }] },
                "generateMipMaps": { "type": "boolean" },
                "readable": { "type": "boolean" },
                "anisoLevel": { "type": "integer", "minimum": 0, "maximum": 16 },
                "packingSettings": {
                    "type": "object",
                    "properties": {
                        "padding": { "type": "integer", "minimum": 0, "maximum": 64 },
                        "blockOffset": { "type": "integer", "minimum": 0 },
                        "allowRotation": { "type": "boolean" },
                        "enableRotation": { "type": "boolean" },
                        "tightPacking": { "type": "boolean" },
                        "enableTightPacking": { "type": "boolean" },
                        "enableAlphaDilation": { "type": "boolean" }
                    },
                    "additionalProperties": false
                },
                "textureSettings": {
                    "type": "object",
                    "properties": {
                        "sRGB": { "type": "boolean" },
                        "filterMode": { "oneOf": [{ "type": "string", "enum": ["Point", "Bilinear", "Trilinear"] }, { "type": "integer", "minimum": 0, "maximum": 2 }] },
                        "generateMipMaps": { "type": "boolean" },
                        "readable": { "type": "boolean" },
                        "anisoLevel": { "type": "integer", "minimum": 0, "maximum": 16 }
                    },
                    "additionalProperties": false
                },
                "undoGroupName": { "type": "string" }
            }),
            &[],
        ),
    ]
}
