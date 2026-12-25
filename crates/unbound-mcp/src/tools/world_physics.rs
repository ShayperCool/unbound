use serde_json::{Value, json};

use super::ToolDefinition;
use super::schema::{
    color_schema, layer_schema, main_tool, strict_vec2_or_3_schema, strict_vec2_schema,
    strict_vec3_schema, vec2_schema, vec3_schema,
};

fn layer_collision_entry_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "layerA": layer_schema(),
            "layerB": layer_schema(),
            "collide": { "type": "boolean", "description": "true to allow collisions between layerA and layerB; false to ignore collisions." }
        },
        "required": ["layerA", "layerB", "collide"],
        "additionalProperties": false
    })
}

pub(super) fn render_settings_tools() -> Vec<ToolDefinition> {
    vec![
        // ── Section 13: Scene Lighting & RenderSettings (2) ───────────────────────────────
        main_tool(
            "render_settings_get",
            "Reads the active scene's RenderSettings (ambient lighting, fog, skybox material, sun light, and reflection settings).",
            json!({}),
            &[],
        ),
        main_tool(
            "render_settings_set",
            "Updates the active scene's RenderSettings (ambient mode/colors/intensity, fog, skybox material, sun light, reflections) and marks the active scene dirty so scene_save persists them in standard Unity RenderSettings YAML.",
            json!({
                "ambientMode": {
                    "description": "Ambient lighting mode: 'Skybox', 'Trilight', 'Flat', or 'Custom'.",
                    "oneOf": [
                        { "type": "string", "enum": ["Skybox", "Trilight", "Flat", "Custom"] },
                        { "type": "integer" }
                    ]
                },
                "ambientLight": color_schema(),
                "ambientSkyColor": color_schema(),
                "ambientEquatorColor": color_schema(),
                "ambientGroundColor": color_schema(),
                "ambientIntensity": { "type": "number", "minimum": 0 },
                "fog": { "type": "boolean" },
                "fogMode": {
                    "description": "Fog mode: 'Linear', 'Exponential', or 'ExponentialSquared'.",
                    "oneOf": [
                        { "type": "string", "enum": ["Linear", "Exponential", "ExponentialSquared"] },
                        { "type": "integer" }
                    ]
                },
                "fogColor": color_schema(),
                "fogDensity": { "type": "number", "minimum": 0 },
                "fogStartDistance": { "type": "number" },
                "fogEndDistance": { "type": "number" },
                "skybox": { "oneOf": [{ "type": "string" }, { "type": "null" }], "description": "Material asset path ('Assets/...mat') or null to clear skybox." },
                "sun": { "oneOf": [{ "type": "string" }, { "type": "null" }], "description": "Light component handle or GameObject handle containing a Light, or null to clear explicit sun." },
                "subtractiveShadowColor": color_schema(),
                "reflectionIntensity": { "type": "number", "minimum": 0 },
                "reflectionBounces": { "type": "integer", "minimum": 1, "maximum": 5 },
                "undoGroupName": { "type": "string" }
            }),
            &[],
        ),
    ]
}

pub(super) fn physics_settings_tools() -> Vec<ToolDefinition> {
    vec![
        // ── Section 16: Physics & Physics2D Settings + Layer Collision Matrices ───────────────
        main_tool(
            "physics_settings_get",
            "Reads 3D Physics (DynamicsManager) and 2D Physics2D (Physics2DSettings) settings including gravity, solver iterations, defaultContactOffset, and Layer Collision Matrices.",
            json!({
                "mode": { "type": "string", "enum": ["both", "3d", "2d"], "default": "both" },
                "includeMatrix": { "type": "boolean", "default": true },
                "includeUnnamedLayers": { "type": "boolean", "default": false }
            }),
            &[],
        ),
        main_tool(
            "physics_settings_set",
            "Updates 3D Physics and/or 2D Physics2D settings (gravity, solver iterations, defaultContactOffset, queries, and 3D/2D Layer Collision Matrices by layer name or index), persisted in ProjectSettings/DynamicsManager.asset and ProjectSettings/Physics2DSettings.asset.",
            json!({
                "physics3d": {
                    "type": "object",
                    "description": "3D Physics (DynamicsManager) settings to update.",
                    "properties": {
                        "gravity": vec3_schema(),
                        "defaultSolverIterations": { "type": "integer", "minimum": 1, "maximum": 255 },
                        "solverIterations": { "type": "integer", "minimum": 1, "maximum": 255 },
                        "defaultSolverVelocityIterations": { "type": "integer", "minimum": 1, "maximum": 255 },
                        "solverVelocityIterations": { "type": "integer", "minimum": 1, "maximum": 255 },
                        "defaultContactOffset": { "type": "number", "exclusiveMinimum": 0 },
                        "bounceThreshold": { "type": "number", "minimum": 0 },
                        "sleepThreshold": { "type": "number", "minimum": 0 },
                        "defaultMaxAngularSpeed": { "type": "number", "minimum": 0 },
                        "defaultMaxDepenetrationVelocity": { "type": "number", "exclusiveMinimum": 0 },
                        "queriesHitTriggers": { "type": "boolean" },
                        "queriesHitBackfaces": { "type": "boolean" },
                        "autoSyncTransforms": { "type": "boolean" },
                        "reuseCollisionCallbacks": { "type": "boolean" },
                        "invokeCollisionCallbacks": { "type": "boolean" },
                        "simulationMode": { "type": "string", "enum": ["FixedUpdate", "Update", "Script"] },
                        "layerCollisions": { "type": "array", "items": layer_collision_entry_schema() }
                    },
                    "additionalProperties": false
                },
                "physics2d": {
                    "type": "object",
                    "description": "2D Physics (Physics2DSettings) settings to update.",
                    "properties": {
                        "gravity": vec2_schema(),
                        "velocityIterations": { "type": "integer", "minimum": 1 },
                        "positionIterations": { "type": "integer", "minimum": 1 },
                        "defaultContactOffset": { "type": "number", "exclusiveMinimum": 0 },
                        "bounceThreshold": { "type": "number", "minimum": 0 },
                        "queriesHitTriggers": { "type": "boolean" },
                        "queriesStartInColliders": { "type": "boolean" },
                        "autoSyncTransforms": { "type": "boolean" },
                        "reuseCollisionCallbacks": { "type": "boolean" },
                        "callbacksOnDisable": { "type": "boolean" },
                        "simulationMode": { "type": "string", "enum": ["FixedUpdate", "Update", "Script"] },
                        "layerCollisions": { "type": "array", "items": layer_collision_entry_schema() }
                    },
                    "additionalProperties": false
                }
            }),
            &[],
        ),
    ]
}

pub(super) fn navmesh_tools() -> Vec<ToolDefinition> {
    vec![
        // ── Section 21: NavMesh & Navigation ──────────────────────────────────────────────────
        main_tool(
            "navmesh_bake",
            "Bakes scene NavMesh using Unbound's Recast/NavMesh builder with optional agent radius/height/slope/stepHeight overrides, optionally persists NavMesh.asset, and returns tile/polygon/vertex/bounds stats.",
            json!({
                "scene": { "type": "string", "description": "Optional open scene selector (path, name, index, or 'handle:<id>'). Defaults to active scene." },
                "rootId": { "type": "string", "description": "Optional GameObject handle to restrict source collection to a subtree." },
                "collectGeometry": { "type": "string", "enum": ["RenderMeshes", "PhysicsColliders"], "default": "RenderMeshes" },
                "staticOnly": { "type": "boolean", "default": false, "description": "If true, only include GameObjects marked NavigationStatic." },
                "layerMask": { "type": "integer", "default": -1 },
                "defaultArea": { "oneOf": [{ "type": "integer", "minimum": 0, "maximum": 31 }, { "type": "string" }], "default": 0 },
                "agentTypeID": { "type": "integer", "description": "Agent type ID from ProjectSettings/NavMeshAreas.asset (default 0)." },
                "agentTypeName": { "type": "string", "description": "Agent type name from ProjectSettings/NavMeshAreas.asset." },
                "agentRadius": { "type": "number", "exclusiveMinimum": 0 },
                "agentHeight": { "type": "number", "exclusiveMinimum": 0 },
                "agentSlope": { "type": "number", "minimum": 0, "maximum": 60 },
                "agentClimb": { "type": "number", "minimum": 0 },
                "stepHeight": { "type": "number", "minimum": 0, "description": "Alias for agentClimb." },
                "minRegionArea": { "type": "number", "minimum": 0 },
                "voxelSize": { "type": "number", "exclusiveMinimum": 0 },
                "tileSize": { "type": "integer", "minimum": 16 },
                "buildHeightMesh": { "type": "boolean" },
                "bounds": {
                    "type": "object",
                    "properties": {
                        "center": strict_vec3_schema(),
                        "size": strict_vec3_schema()
                    },
                    "required": ["size"],
                    "additionalProperties": false
                },
                "markups": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "rootId": { "type": "string" },
                            "area": { "oneOf": [{ "type": "integer", "minimum": 0, "maximum": 31 }, { "type": "string" }] },
                            "ignoreFromBuild": { "type": "boolean" },
                            "applyToChildren": { "type": "boolean", "default": true }
                        },
                        "required": ["rootId"],
                        "additionalProperties": false
                    }
                },
                "clearExisting": { "type": "boolean", "default": true },
                "saveAsset": { "type": "boolean", "description": "Persist NavMeshData to <SceneDir>/<SceneName>/NavMesh.asset or 'assetPath' in Edit mode." },
                "assetPath": { "type": "string", "description": "Optional explicit Assets/.../*.asset output path." }
            }),
            &[],
        ),
        main_tool(
            "navmesh_clear",
            "Clears baked NavMesh data from the live NavMesh world (and optionally deletes the persisted NavMesh.asset file).",
            json!({
                "scene": { "type": "string", "description": "Optional open scene selector." },
                "all": { "type": "boolean", "description": "Clear all live NavMeshData instances across scenes (defaults to true when 'scene' is omitted, false when 'scene' is specified)." },
                "deleteAsset": { "type": "boolean", "default": false, "description": "Also delete the scene's NavMesh.asset (or explicit assetPath)." },
                "assetPath": { "type": "string", "description": "Optional explicit Assets/.../*.asset path to delete when deleteAsset is true." }
            }),
            &[],
        ),
        main_tool(
            "navmesh_settings_get",
            "Reads ProjectSettings/NavMeshAreas.asset (NavMesh area names/costs and agent type bake settings).",
            json!({
                "includeUnnamedAreas": { "type": "boolean", "default": false }
            }),
            &[],
        ),
        main_tool(
            "navmesh_settings_set",
            "Updates ProjectSettings/NavMeshAreas.asset (area names/costs, agent type bake settings, and agent additions/removals) in Unity YAML format.",
            json!({
                "areas": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "index": { "type": "integer", "minimum": 0, "maximum": 31 },
                            "name": { "type": "string" },
                            "cost": { "type": "number", "exclusiveMinimum": 0 }
                        },
                        "required": ["index"],
                        "additionalProperties": false
                    }
                },
                "agents": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "agentTypeID": { "type": "integer" },
                            "name": { "type": "string" },
                            "create": { "type": "boolean", "default": false },
                            "agentRadius": { "type": "number", "exclusiveMinimum": 0 },
                            "agentHeight": { "type": "number", "exclusiveMinimum": 0 },
                            "agentSlope": { "type": "number", "minimum": 0, "maximum": 60 },
                            "agentClimb": { "type": "number", "minimum": 0 },
                            "stepHeight": { "type": "number", "minimum": 0 },
                            "ledgeDropHeight": { "type": "number", "minimum": 0 },
                            "maxJumpAcrossDistance": { "type": "number", "minimum": 0 },
                            "minRegionArea": { "type": "number", "minimum": 0 },
                            "overrideVoxelSize": { "type": "boolean" },
                            "voxelSize": { "type": "number", "exclusiveMinimum": 0 },
                            "overrideTileSize": { "type": "boolean" },
                            "tileSize": { "type": "integer", "minimum": 16 },
                            "buildHeightMesh": { "type": "boolean" },
                            "maxJobWorkers": { "type": "integer", "minimum": 0 },
                            "preserveTilesOutsideBounds": { "type": "boolean" }
                        },
                        "additionalProperties": false
                    }
                },
                "removeAgentTypeIDs": { "type": "array", "items": { "type": "integer" } },
                "includeUnnamedAreas": { "type": "boolean", "default": false }
            }),
            &[],
        ),
        main_tool(
            "navmesh_query",
            "Queries the live NavMesh in Edit or Play Mode: 'sample_position' (NavMesh.SamplePosition), 'calculate_path' (NavMesh.CalculatePath returning status + corners), 'raycast', or 'find_closest_edge'.",
            json!({
                "operation": { "type": "string", "enum": ["sample_position", "calculate_path", "raycast", "find_closest_edge"] },
                "position": strict_vec3_schema(),
                "sourcePosition": strict_vec3_schema(),
                "targetPosition": strict_vec3_schema(),
                "maxDistance": { "type": "number", "exclusiveMinimum": 0, "default": 2.0 },
                "areaMask": { "type": "integer", "default": -1 },
                "agentTypeID": { "type": "integer" }
            }),
            &["operation"],
        ),
    ]
}

pub(super) fn terrain_tools() -> Vec<ToolDefinition> {
    vec![
        // ── Section 25: Terrain Authoring ─────────────────────────────────────────────────────
        main_tool(
            "terrain_create",
            "Creates a TerrainData .asset + .meta and a Terrain (+ optional TerrainCollider) GameObject with configurable dimensions and resolutions.",
            json!({
                "name": { "type": "string", "default": "Terrain" },
                "assetPath": { "type": "string", "description": "Destination .asset path under Assets/ (defaults to Assets/<name>Data.asset)." },
                "parentId": { "type": "string", "description": "Optional parent GameObject handle." },
                "position": strict_vec3_schema(),
                "width": { "type": "number", "exclusiveMinimum": 0, "default": 100 },
                "length": { "type": "number", "exclusiveMinimum": 0, "default": 100 },
                "height": { "type": "number", "exclusiveMinimum": 0, "default": 50 },
                "heightmapResolution": { "type": "integer", "minimum": 33, "maximum": 4097, "default": 129 },
                "alphamapResolution": { "type": "integer", "minimum": 16, "maximum": 4096, "default": 128 },
                "baseMapResolution": { "type": "integer", "minimum": 16, "maximum": 2048, "default": 256 },
                "addCollider": { "type": "boolean", "default": true },
                "overwrite": { "type": "boolean", "default": false },
                "undoGroupName": { "type": "string" }
            }),
            &[],
        ),
        main_tool(
            "terrain_heights_get",
            "Samples a Terrain heightmap region and returns min/max/avg statistics plus an optional (downsampled) 2D height grid.",
            json!({
                "id": { "type": "string", "description": "GameObject or Terrain component handle." },
                "x": { "type": "integer", "minimum": 0, "default": 0 },
                "y": { "type": "integer", "minimum": 0, "default": 0 },
                "width": { "type": "integer", "minimum": 1 },
                "height": { "type": "integer", "minimum": 1 },
                "maxGridSize": { "type": "integer", "minimum": 1, "maximum": 128, "default": 33 },
                "includeGrid": { "type": "boolean", "default": true },
                "worldSpace": { "type": "boolean", "default": false }
            }),
            &["id"],
        ),
        main_tool(
            "terrain_heights_set",
            "Writes Terrain heightmap heights via flat fill, radial brush (raise/lower/smooth/set), or explicit 2D grid patch with Undo and TerrainData save.",
            json!({
                "id": { "type": "string", "description": "GameObject or Terrain component handle." },
                "mode": { "type": "string", "enum": ["flat", "brush", "patch"], "description": "Sculpt mode (inferred from parameters when omitted)." },
                "value": { "type": "number", "description": "Target height for mode='flat' or mode='brush' with brushOp='set'." },
                "brushOp": { "type": "string", "enum": ["raise", "lower", "smooth", "set"], "default": "raise" },
                "coordSpace": { "type": "string", "enum": ["normalized", "samples", "world"], "default": "normalized" },
                "center": strict_vec2_schema(),
                "radius": { "type": "number", "exclusiveMinimum": 0 },
                "strength": { "type": "number", "minimum": 0, "description": "Delta height (raise/lower), blend factor (smooth), or opacity [0..1] when value is set (brushOp='set')." },
                "falloff": { "type": "string", "enum": ["smooth", "linear", "hard"], "default": "smooth" },
                "x": { "type": "integer", "minimum": 0, "default": 0 },
                "y": { "type": "integer", "minimum": 0, "default": 0 },
                "width": { "type": "integer", "minimum": 1 },
                "height": { "type": "integer", "minimum": 1 },
                "heights": { "type": "array", "items": { "type": "array", "items": { "type": "number" } }, "description": "2D [row][col] height grid for mode='patch'." },
                "worldSpace": { "type": "boolean", "default": false },
                "save": { "type": "boolean", "default": true },
                "undoGroupName": { "type": "string" }
            }),
            &["id"],
        ),
        main_tool(
            "terrain_layers_set",
            "Configures TerrainLayer assets (diffuse/normal/mask textures, tileSize) on a Terrain and paints alphamap splat weights on regions with Undo.",
            json!({
                "id": { "type": "string", "description": "GameObject or Terrain component handle." },
                "layers": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "assetPath": { "type": "string", "description": "Existing or new Assets/.../*.terrainlayer path." },
                            "name": { "type": "string" },
                            "diffuseTexture": { "type": ["string", "null"] },
                            "normalMapTexture": { "type": ["string", "null"] },
                            "maskMapTexture": { "type": ["string", "null"] },
                            "tileSize": strict_vec2_schema(),
                            "tileOffset": strict_vec2_schema(),
                            "metallic": { "type": "number", "minimum": 0, "maximum": 1 },
                            "smoothness": { "type": "number", "minimum": 0, "maximum": 1 },
                            "normalScale": { "type": "number" }
                        },
                        "additionalProperties": false
                    }
                },
                "paint": {
                    "description": "Single alphamap paint op object or array of paint ops.",
                    "oneOf": [
                        {
                            "type": "object",
                            "properties": {
                                "layerIndex": { "type": "integer", "minimum": 0 },
                                "weight": { "type": "number", "minimum": 0, "maximum": 1 },
                                "weights": { "type": "array", "items": { "type": "number", "minimum": 0 } },
                                "x": { "type": "integer", "minimum": 0 },
                                "y": { "type": "integer", "minimum": 0 },
                                "width": { "type": "integer", "minimum": 1 },
                                "height": { "type": "integer", "minimum": 1 },
                                "center": strict_vec2_schema(),
                                "radius": { "type": "number", "exclusiveMinimum": 0 },
                                "falloff": { "type": "string", "enum": ["smooth", "linear", "hard"] }
                            },
                            "additionalProperties": false
                        },
                        {
                            "type": "array",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "layerIndex": { "type": "integer", "minimum": 0 },
                                    "weight": { "type": "number", "minimum": 0, "maximum": 1 },
                                    "weights": { "type": "array", "items": { "type": "number", "minimum": 0 } },
                                    "x": { "type": "integer", "minimum": 0 },
                                    "y": { "type": "integer", "minimum": 0 },
                                    "width": { "type": "integer", "minimum": 1 },
                                    "height": { "type": "integer", "minimum": 1 },
                                    "center": strict_vec2_schema(),
                                    "radius": { "type": "number", "exclusiveMinimum": 0 },
                                    "falloff": { "type": "string", "enum": ["smooth", "linear", "hard"] }
                                },
                                "additionalProperties": false
                            }
                        }
                    ]
                },
                "save": { "type": "boolean", "default": true },
                "undoGroupName": { "type": "string" }
            }),
            &["id"],
        ),
    ]
}

pub(super) fn physics_authoring_tools() -> Vec<ToolDefinition> {
    vec![
        // ── Section 26: Physics & Colliders Authoring ─────────────────────────────────────────
        main_tool(
            "collider_configure",
            "One-call read/write configuration for 3D (Box/Sphere/Capsule/Mesh) and 2D (Box/Circle/Capsule/Polygon) colliders with Undo.",
            json!({
                "id": { "type": "string", "description": "GameObject or Collider/Collider2D component handle." },
                "colliderType": { "type": "string", "enum": ["BoxCollider", "SphereCollider", "CapsuleCollider", "MeshCollider", "BoxCollider2D", "CircleCollider2D", "CapsuleCollider2D", "PolygonCollider2D"] },
                "index": { "type": "integer", "minimum": 0, "description": "Collider index when multiple matching colliders exist on a GameObject." },
                "enabled": { "type": "boolean" },
                "isTrigger": { "type": "boolean" },
                "center": strict_vec2_or_3_schema(),
                "offset": strict_vec2_schema(),
                "size": strict_vec2_or_3_schema(),
                "radius": { "type": "number", "exclusiveMinimum": 0 },
                "height": { "type": "number", "minimum": 0 },
                "direction": { "oneOf": [{ "type": "string", "enum": ["X", "Y", "Z", "Vertical", "Horizontal"] }, { "type": "integer", "minimum": 0, "maximum": 2 }] },
                "convex": { "type": "boolean" },
                "sharedMesh": { "type": ["string", "null"], "description": "Mesh asset path, GUID, built-in primitive name, or null/empty to clear." },
                "points": { "type": "array", "minItems": 3, "items": strict_vec2_schema(), "description": "PolygonCollider2D path 0 vertices." },
                "paths": { "type": "array", "minItems": 1, "items": { "type": "array", "minItems": 3, "items": strict_vec2_schema() }, "description": "PolygonCollider2D multi-path vertices." },
                "sharedMaterial": { "type": ["string", "null"], "description": "PhysicsMaterial / PhysicsMaterial2D asset path, GUID, or null/empty to clear." },
                "undoGroupName": { "type": "string" }
            }),
            &["id"],
        ),
        main_tool(
            "rigidbody_configure",
            "One-call read/write configuration for Rigidbody (3D) and Rigidbody2D (2D) components with Undo.",
            json!({
                "id": { "type": "string", "description": "GameObject, Rigidbody, or Rigidbody2D handle." },
                "mode": { "type": "string", "enum": ["3d", "2d"] },
                "mass": { "type": "number", "exclusiveMinimum": 0 },
                "linearDamping": { "type": "number", "minimum": 0 },
                "drag": { "type": "number", "minimum": 0 },
                "angularDamping": { "type": "number", "minimum": 0 },
                "angularDrag": { "type": "number", "minimum": 0 },
                "useGravity": { "type": "boolean" },
                "gravityScale": { "type": "number" },
                "isKinematic": { "type": "boolean" },
                "bodyType": { "oneOf": [{ "type": "string", "enum": ["Dynamic", "Kinematic", "Static"] }, { "type": "integer", "minimum": 0, "maximum": 2 }] },
                "simulated": { "type": "boolean" },
                "interpolation": { "oneOf": [{ "type": "string", "enum": ["None", "Interpolate", "Extrapolate"] }, { "type": "integer", "minimum": 0, "maximum": 2 }] },
                "collisionDetectionMode": { "oneOf": [{ "type": "string", "enum": ["Discrete", "Continuous", "ContinuousDynamic", "ContinuousSpeculative"] }, { "type": "integer", "minimum": 0, "maximum": 3 }] },
                "constraints": {
                    "oneOf": [
                        { "type": "integer" },
                        { "type": "string" },
                        { "type": "array", "items": { "oneOf": [{ "type": "string" }, { "type": "integer" }] } }
                    ]
                },
                "undoGroupName": { "type": "string" }
            }),
            &["id"],
        ),
        main_tool(
            "physics_material_create",
            "Creates a 3D PhysicsMaterial (.physicMaterial/.physicsMaterial) or 2D PhysicsMaterial2D (.physicsMaterial2D) asset in Unity YAML + .meta.",
            json!({
                "path": { "type": "string", "description": "Destination path under Assets/ ending in '.physicMaterial', '.physicsMaterial', or '.physicsMaterial2D'." },
                "dimension": { "type": "string", "enum": ["3d", "2d"] },
                "friction": { "type": "number", "minimum": 0 },
                "dynamicFriction": { "type": "number", "minimum": 0 },
                "staticFriction": { "type": "number", "minimum": 0 },
                "bounciness": { "type": "number", "minimum": 0 },
                "frictionCombine": { "oneOf": [{ "type": "string", "enum": ["Average", "Mean", "Minimum", "Multiply", "Maximum"] }, { "type": "integer", "minimum": 0, "maximum": 4 }] },
                "bounceCombine": { "oneOf": [{ "type": "string", "enum": ["Average", "Mean", "Minimum", "Multiply", "Maximum"] }, { "type": "integer", "minimum": 0, "maximum": 4 }] },
                "overwrite": { "type": "boolean", "default": false }
            }),
            &["path"],
        ),
    ]
}
