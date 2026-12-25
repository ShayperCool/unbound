use serde_json::json;

use super::ToolDefinition;
use super::schema::{
    color_schema, immediate_tool, layer_schema, main_tool, quat_schema, vec3_schema,
};

pub(super) fn session_playmode_tools() -> Vec<ToolDefinition> {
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
            "Snapshots all open scenes (including unsaved edits and isDirty flags) and enters Play mode (or updates render_mode/fixed_fps if already playing).",
            json!({
                "disableDomainReload": { "type": "boolean", "description": "Override Enter Play Mode Options to skip domain reload." },
                "disableSceneReload": { "type": "boolean", "description": "Override Enter Play Mode Options to skip scene reload." },
                "render_mode": {
                    "type": "string",
                    "enum": ["always", "on_demand", "none"],
                    "description": "Optional rendering mode ('always', 'on_demand', or 'none')."
                },
                "fixed_fps": {
                    "type": "number",
                    "exclusiveMinimum": 0,
                    "description": "Optional deterministic simulation step rate in FPS (defaults to 60 in on_demand/none)."
                },
                "virtual_wall_clock": {
                    "type": "boolean",
                    "description": "Opt-in virtual wall clock emulation for DateTime/DateTimeOffset (never alters Stopwatch; default false)."
                },
                "virtual_clock_start": {
                    "oneOf": [
                        { "type": "string" },
                        { "type": "number" },
                        { "type": "null" }
                    ],
                    "description": "Optional starting UTC timestamp (ISO-8601 UTC string or Unix seconds) for virtual_wall_clock; null resets to dynamic real UTC anchor."
                }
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
            "Advances Play mode by N frames or T simulated seconds in a tight deterministic loop (returning wall_ms, effective_fps, render_mode, and new errors).",
            json!({
                "frames": { "type": "integer", "minimum": 1, "maximum": 100000, "description": "Number of Play frames to step (1..=100000)." },
                "seconds": { "type": "number", "exclusiveMinimum": 0, "description": "Simulated seconds to advance (converted using active fixed_fps, default 60)." }
            }),
            &[],
        ),
    ]
}

pub(super) fn viewport_input_wait_tools() -> Vec<ToolDefinition> {
    vec![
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
                "showSelectionWire": { "type": "boolean" },
                "showColliders": { "type": "boolean" },
                "showMarkers": { "type": "boolean" },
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
            "Captures a PNG screenshot from editor_camera, game_view, or a specific scene camera (lazily initializing the offscreen renderer in on_demand mode) and returns MCP image content + metadata.",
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
                "savePath": { "type": "string", "description": "Optional file path to also write the PNG bytes to disk." },
                "force_render": { "type": "boolean", "default": false, "description": "When true, forces a one-shot lazy render even if render_mode is 'none'." }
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
    ]
}

pub(super) fn console_compile_test_tools() -> Vec<ToolDefinition> {
    vec![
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
    ]
}

pub(super) fn introspection_telemetry_tools() -> Vec<ToolDefinition> {
    vec![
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
    ]
}

pub(super) fn batch_tools() -> Vec<ToolDefinition> {
    vec![
        // ── Section 11: Batch Execution (1) ───────────────────────────────────────────────
        main_tool(
            "batch_execute",
            "Executes an ordered array of main-thread MCP tool calls in a single round-trip with optional grouped Undo and '$<index>.<path>' / '$prev.<path>' result interpolation. Rejects recursive batch_execute and session/async lifecycle transitions up front.",
            json!({
                "operations": {
                    "type": "array",
                    "minItems": 1,
                    "description": "Ordered list of tool invocations to execute sequentially.",
                    "items": {
                        "type": "object",
                        "properties": {
                            "tool": { "type": "string", "description": "Name of the MCP tool to invoke." },
                            "arguments": { "type": "object", "description": "Tool arguments object. String values matching '$<index>.<field.path>' or '$prev.<field.path>' resolve from earlier step results." }
                        },
                        "required": ["tool"],
                        "additionalProperties": false
                    }
                },
                "undoGroupName": { "type": "string", "description": "Optional Undo group name collapsing all mutations in the batch into a single Undo step." },
                "stopOnError": { "type": "boolean", "default": true, "description": "Stop executing remaining operations on the first error (default true)." }
            }),
            &["operations"],
        ),
    ]
}
