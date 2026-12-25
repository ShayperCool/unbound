use serde_json::json;

use super::ToolDefinition;
use super::schema::main_tool;

pub(super) fn package_asmdef_tools() -> Vec<ToolDefinition> {
    vec![
        // ── Section 17: Package & Assembly Definition Inspection / Authoring ──────────────────
        main_tool(
            "packages_list",
            "Reads Packages/manifest.json (and resolved versions, sources, depths, and dependencies from Packages/packages-lock.json and embedded packages if present).",
            json!({
                "includeBuiltInModules": { "type": "boolean", "default": true },
                "includeIndirect": { "type": "boolean", "default": true },
                "search": { "type": "string", "description": "Optional case-insensitive substring filter on package name." }
            }),
            &[],
        ),
        main_tool(
            "asmdef_list",
            "Lists Unity Assembly Definition (.asmdef) files in Assets/ (and optionally Packages/), including GUID, references, platforms, rootNamespace, autoReferenced, and owned C# script counts.",
            json!({
                "includePackages": { "type": "boolean", "default": false },
                "search": { "type": "string", "description": "Optional case-insensitive substring filter on assembly name or path." }
            }),
            &[],
        ),
        main_tool(
            "asmdef_create",
            "Creates a standard Unity Assembly Definition (.asmdef) file and its AssemblyDefinitionImporter .meta under Assets/.",
            json!({
                "path": { "type": "string", "description": "Destination asset path under Assets/ ending in '.asmdef' (e.g. 'Assets/Scripts/Gameplay/Gameplay.asmdef')." },
                "name": { "type": "string", "description": "Assembly name (defaults to filename without '.asmdef')." },
                "rootNamespace": { "type": "string", "default": "" },
                "references": { "type": "array", "items": { "type": "string" } },
                "includePlatforms": { "type": "array", "items": { "type": "string" }, "description": "Platform names (e.g. ['Editor']). Mutually exclusive with excludePlatforms." },
                "excludePlatforms": { "type": "array", "items": { "type": "string" } },
                "allowUnsafeCode": { "type": "boolean", "default": false },
                "overrideReferences": { "type": "boolean", "default": false },
                "precompiledReferences": { "type": "array", "items": { "type": "string" } },
                "autoReferenced": { "type": "boolean", "default": true },
                "defineConstraints": { "type": "array", "items": { "type": "string" } },
                "versionDefines": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "name": { "type": "string" },
                            "expression": { "type": "string" },
                            "define": { "type": "string" }
                        },
                        "required": ["name", "define"],
                        "additionalProperties": false
                    }
                },
                "noEngineReferences": { "type": "boolean", "default": false },
                "overwrite": { "type": "boolean", "default": false }
            }),
            &["path"],
        ),
    ]
}

pub(super) fn dedicated_settings_tools() -> Vec<ToolDefinition> {
    vec![
        // ── Section 18: Dedicated Project Settings (Tags/Layers, Build, Quality, Player) ───────
        main_tool(
            "tags_layers_get",
            "Reads built-in and custom Tags, Layers (0..31), Sorting Layers, and Rendering Layers from ProjectSettings/TagManager.asset.",
            json!({
                "includeUnnamed": { "type": "boolean", "default": false, "description": "Include empty layer slots (0..31)." }
            }),
            &[],
        ),
        main_tool(
            "tags_layers_set",
            "Adds, renames, or removes custom Tags, Sorting Layers, and User Layers (indices 8..31; never modifies built-in layers 0..7 or Default sorting layer), persisted in ProjectSettings/TagManager.asset.",
            json!({
                "tags": {
                    "type": "object",
                    "properties": {
                        "add": { "type": "array", "items": { "type": "string" } },
                        "rename": {
                            "type": "array",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "from": { "type": "string" },
                                    "to": { "type": "string" }
                                },
                                "required": ["from", "to"],
                                "additionalProperties": false
                            }
                        },
                        "remove": { "type": "array", "items": { "type": "string" } }
                    },
                    "additionalProperties": false
                },
                "layers": {
                    "type": "object",
                    "properties": {
                        "add": { "type": "array", "items": { "type": "string" }, "description": "Assign each layer name to the first free user layer slot (8..31)." },
                        "set": {
                            "type": "array",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "index": { "type": "integer", "minimum": 8, "maximum": 31 },
                                    "name": { "oneOf": [{ "type": "string" }, { "type": "null" }] }
                                },
                                "required": ["index", "name"],
                                "additionalProperties": false
                            }
                        },
                        "rename": {
                            "type": "array",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "from": { "oneOf": [{ "type": "integer", "minimum": 8, "maximum": 31 }, { "type": "string" }] },
                                    "to": { "type": "string" }
                                },
                                "required": ["from", "to"],
                                "additionalProperties": false
                            }
                        },
                        "remove": {
                            "type": "array",
                            "items": { "oneOf": [{ "type": "integer", "minimum": 8, "maximum": 31 }, { "type": "string" }] }
                        }
                    },
                    "additionalProperties": false
                },
                "sortingLayers": {
                    "type": "object",
                    "properties": {
                        "add": {
                            "type": "array",
                            "items": {
                                "oneOf": [
                                    { "type": "string" },
                                    {
                                        "type": "object",
                                        "properties": {
                                            "name": { "type": "string" },
                                            "locked": { "type": "boolean" }
                                        },
                                        "required": ["name"],
                                        "additionalProperties": false
                                    }
                                ]
                            }
                        },
                        "rename": {
                            "type": "array",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "from": { "type": "string" },
                                    "to": { "type": "string" }
                                },
                                "required": ["from", "to"],
                                "additionalProperties": false
                            }
                        },
                        "setLocked": {
                            "type": "array",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "name": { "type": "string" },
                                    "locked": { "type": "boolean" }
                                },
                                "required": ["name", "locked"],
                                "additionalProperties": false
                            }
                        },
                        "remove": { "type": "array", "items": { "type": "string" } },
                        "reorder": { "type": "array", "items": { "type": "string" } }
                    },
                    "additionalProperties": false
                }
            }),
            &[],
        ),
        main_tool(
            "build_settings_get",
            "Reads ProjectSettings/EditorBuildSettings.asset scene list (path, guid, enabled, buildIndex, exists) alongside currently open scenes.",
            json!({}),
            &[],
        ),
        main_tool(
            "build_settings_set",
            "Updates ProjectSettings/EditorBuildSettings.asset scene list (full replacement via 'scenes' or incremental add/remove/setEnabled/reorder) and refreshes open scene build indices.",
            json!({
                "scenes": {
                    "type": "array",
                    "description": "Full replacement scene list. Mutually exclusive with add/remove/setEnabled/reorder.",
                    "items": {
                        "oneOf": [
                            { "type": "string" },
                            {
                                "type": "object",
                                "properties": {
                                    "path": { "type": "string" },
                                    "enabled": { "type": "boolean", "default": true },
                                    "guid": { "type": "string" }
                                },
                                "required": ["path"],
                                "additionalProperties": false
                            }
                        ]
                    }
                },
                "add": {
                    "type": "array",
                    "items": {
                        "oneOf": [
                            { "type": "string" },
                            {
                                "type": "object",
                                "properties": {
                                    "path": { "type": "string" },
                                    "enabled": { "type": "boolean", "default": true },
                                    "guid": { "type": "string" },
                                    "index": { "type": "integer", "minimum": 0 }
                                },
                                "required": ["path"],
                                "additionalProperties": false
                            }
                        ]
                    }
                },
                "remove": { "type": "array", "items": { "type": "string" } },
                "setEnabled": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "path": { "type": "string" },
                            "enabled": { "type": "boolean" }
                        },
                        "required": ["path", "enabled"],
                        "additionalProperties": false
                    }
                },
                "reorder": { "type": "array", "items": { "type": "string" } },
                "requireExisting": { "type": "boolean", "default": true, "description": "Verify each scene file exists before adding." }
            }),
            &[],
        ),
        main_tool(
            "quality_settings_get",
            "Reads ProjectSettings/QualitySettings.asset active quality level and settings (vSyncCount, shadows, shadowResolution, shadowDistance, shadowCascades, antiAliasing, pixelLightCount, anisotropicFiltering).",
            json!({
                "level": { "oneOf": [{ "type": "integer", "minimum": 0 }, { "type": "string" }], "description": "Optional quality level index or name to inspect (defaults to active level)." }
            }),
            &[],
        ),
        main_tool(
            "quality_settings_set",
            "Updates active quality level and/or patches quality settings persisted in ProjectSettings/QualitySettings.asset.",
            json!({
                "currentLevel": { "oneOf": [{ "type": "integer", "minimum": 0 }, { "type": "string" }], "description": "Switch active quality level by index or name." },
                "level": { "oneOf": [{ "type": "integer", "minimum": 0 }, { "type": "string" }], "description": "Target quality level to patch (defaults to currentLevel / active level)." },
                "vSyncCount": { "type": "integer", "minimum": 0, "maximum": 4 },
                "shadows": { "oneOf": [{ "type": "string", "enum": ["Disable", "HardOnly", "All"] }, { "type": "integer", "minimum": 0, "maximum": 2 }] },
                "shadowResolution": { "oneOf": [{ "type": "string", "enum": ["Low", "Medium", "High", "VeryHigh"] }, { "type": "integer", "minimum": 0, "maximum": 3 }] },
                "shadowProjection": { "oneOf": [{ "type": "string", "enum": ["CloseFit", "StableFit"] }, { "type": "integer", "minimum": 0, "maximum": 1 }] },
                "shadowDistance": { "type": "number", "minimum": 0 },
                "shadowCascades": { "type": "integer", "enum": [1, 2, 4] },
                "antiAliasing": { "type": "integer", "enum": [0, 2, 4, 8] },
                "pixelLightCount": { "type": "integer", "minimum": 0 },
                "anisotropicFiltering": { "oneOf": [{ "type": "string", "enum": ["Disable", "Enable", "ForceEnable"] }, { "type": "integer", "minimum": 0, "maximum": 2 }] },
                "lodBias": { "type": "number", "exclusiveMinimum": 0 },
                "maximumLODLevel": { "type": "integer", "minimum": 0 },
                "softParticles": { "type": "boolean" },
                "softVegetation": { "type": "boolean" },
                "realtimeReflectionProbes": { "type": "boolean" },
                "globalTextureMipmapLimit": { "type": "integer", "minimum": 0 }
            }),
            &[],
        ),
        main_tool(
            "player_settings_get",
            "Reads Player Settings (productName, companyName, bundleVersion, defaultScreenWidth/Height, fullScreenMode, runInBackground, colorSpace, scriptingDefineSymbols).",
            json!({}),
            &[],
        ),
        main_tool(
            "player_settings_set",
            "Updates Player Settings persisted in ProjectSettings/ProjectSettings.asset.",
            json!({
                "productName": { "type": "string" },
                "companyName": { "type": "string" },
                "bundleVersion": { "type": "string" },
                "defaultScreenWidth": { "type": "integer", "minimum": 1 },
                "defaultScreenHeight": { "type": "integer", "minimum": 1 },
                "runInBackground": { "type": "boolean" },
                "fullScreenMode": { "type": "string", "enum": ["ExclusiveFullScreen", "FullScreenWindow", "MaximizedWindow", "Windowed"] },
                "colorSpace": { "type": "string", "enum": ["Gamma", "Linear"] },
                "buildTarget": { "type": "string", "enum": ["Standalone", "Android", "iOS", "WebGL", "Server"], "default": "Standalone" },
                "scriptingDefineSymbols": { "oneOf": [{ "type": "string" }, { "type": "array", "items": { "type": "string" } }] }
            }),
            &[],
        ),
    ]
}

pub(super) fn validation_dependency_tools() -> Vec<ToolDefinition> {
    vec![
        // ── Section 20: Scene Validation & Asset Dependencies ─────────────────────────────────
        main_tool(
            "scene_validate",
            "Scans open scene(s) or a specific .unity/.prefab asset for missing scripts, missing asset references, duplicate active EventSystem/AudioListener, active scene missing from EditorBuildSettings, and invalid collider scales or missing MeshCollider.sharedMesh.",
            json!({
                "scene": { "type": "string", "description": "Optional open scene selector (path, name, index, or 'handle:<id>'). Mutually exclusive with assetPath." },
                "assetPath": { "type": "string", "description": "Optional .unity or .prefab asset path under Assets/ to validate directly." },
                "checkBuildSettings": { "type": "boolean", "description": "Check whether the active/target scene is enabled in EditorBuildSettings (defaults to true for open scenes, false for assetPath)." },
                "maxIssues": { "type": "integer", "minimum": 1, "maximum": 5000, "default": 500 }
            }),
            &[],
        ),
        main_tool(
            "asset_dependencies",
            "Returns direct and optional recursive dependencies (GUID, path, type, exists) for an asset under Assets/, plus optional bounded reverse referencers.",
            json!({
                "path": { "type": "string", "description": "Project-relative asset path under Assets/ or Packages/." },
                "recursive": { "type": "boolean", "default": true },
                "includeReferencers": { "type": "boolean", "default": false, "description": "Scan Assets/ for assets/scenes referencing this asset's GUID." },
                "maxResults": { "type": "integer", "minimum": 1, "maximum": 5000, "default": 500 },
                "maxScanAssets": { "type": "integer", "minimum": 1, "maximum": 50000, "default": 5000 }
            }),
            &["path"],
        ),
    ]
}

pub(super) fn diagnostics_tools() -> Vec<ToolDefinition> {
    vec![
        // ── Section 27: Asset, Scene, Mesh & Texture Diagnostics ──────────────────────────────
        main_tool(
            "scene_dependencies",
            "Inspects a scene's direct and transitive asset dependencies, missing scripts, and broken object/prefab GUID references.",
            json!({
                "scene": { "type": "string", "description": "Loaded scene path/name or .unity asset path (defaults to active scene)." },
                "recursive": { "type": "boolean", "default": true },
                "maxResults": { "type": "integer", "minimum": 1, "maximum": 5000, "default": 500 }
            }),
            &[],
        ),
        main_tool(
            "asset_references_find",
            "Reverse reference lookup: given an asset path or GUID, finds every .unity, .prefab, .mat, .asset, .controller (and other YAML assets) under Assets/ referencing it.",
            json!({
                "path": { "type": "string", "description": "Target asset path under Assets/ or Packages/." },
                "guid": { "type": "string", "description": "Target 32-char asset GUID." },
                "folder": { "type": "string", "default": "Assets", "description": "Root folder under Assets/ to scan." },
                "extensions": { "type": "array", "items": { "type": "string" }, "description": "Optional extension filter (e.g. ['.unity', '.prefab', '.mat'])." },
                "includeMeta": { "type": "boolean", "default": true },
                "maxResults": { "type": "integer", "minimum": 1, "maximum": 5000, "default": 500 },
                "maxScanFiles": { "type": "integer", "minimum": 1, "maximum": 100000, "default": 50000 }
            }),
            &[],
        ),
        main_tool(
            "mesh_info",
            "Inspects a Mesh asset, imported model (.fbx/.obj), or scene mesh handle (submeshes, vertex/triangle counts, bounds, attribute channels, blendshapes).",
            json!({
                "path": { "type": "string", "description": "Mesh or model asset path under Assets/ or Packages/." },
                "guid": { "type": "string", "description": "32-char asset GUID." },
                "id": { "type": "string", "description": "Mesh, MeshFilter, SkinnedMeshRenderer, MeshCollider, or GameObject handle." },
                "meshName": { "type": "string", "description": "Optional sub-mesh name filter for multi-mesh model assets." },
                "includeSubMeshes": { "type": "boolean", "default": true },
                "includeBlendShapes": { "type": "boolean", "default": true }
            }),
            &[],
        ),
        main_tool(
            "texture_info",
            "Inspects a Texture asset or handle (dimensions, format, mipmaps, sRGB, filter/wrap modes, sprite settings, and TextureImporter platform overrides).",
            json!({
                "path": { "type": "string", "description": "Texture asset path under Assets/ or Packages/." },
                "guid": { "type": "string", "description": "32-char texture asset GUID." },
                "id": { "type": "string", "description": "Texture or Sprite handle." },
                "includePlatformOverrides": { "type": "boolean", "default": true }
            }),
            &[],
        ),
    ]
}
