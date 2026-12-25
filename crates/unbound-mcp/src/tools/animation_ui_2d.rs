use serde_json::{Map, Value, json};

use super::ToolDefinition;
use super::schema::{
    cell_pos_schema, color_schema, main_tool, position_2d_or_3d_schema, rect_schema, vec2_schema,
    vec3_schema, vec4_schema,
};

fn rect_transform_preset_schema() -> Value {
    json!({
        "type": "string",
        "enum": [
            "stretch",
            "stretch_all",
            "center",
            "top_left",
            "top_center",
            "top_right",
            "middle_left",
            "middle_center",
            "middle_right",
            "bottom_left",
            "bottom_center",
            "bottom_right",
            "top_stretch",
            "middle_stretch",
            "bottom_stretch",
            "stretch_left",
            "stretch_center",
            "stretch_right"
        ],
        "description": "Optional anchor preset applied before any explicit anchor/offset/sizeDelta overrides."
    })
}

fn ui_create_properties() -> Value {
    let mut props = match json!({
        "kind": {
            "type": "string",
            "enum": [
                "canvas",
                "panel",
                "image",
                "button",
                "text",
                "slider",
                "toggle",
                "input_field",
                "scroll_view",
                "horizontal_layout",
                "vertical_layout",
                "grid_layout"
            ],
            "description": "UI element kind to create."
        },
        "name": { "type": "string", "description": "Optional GameObject name." },
        "parentId": { "type": "string", "description": "Optional parent GameObject handle. If omitted for non-canvas elements, attaches to an existing Canvas in the scene or creates one automatically." },
        "scene": { "type": "string", "description": "Optional target scene name, path, index, or handle." },
        "text": { "type": "string", "description": "Text content for text, button label, toggle label, or input_field." },
        "placeholder": { "type": "string", "description": "Placeholder text for input_field." },
        "fontSize": { "type": "number", "minimum": 1, "description": "Font size for text or child label." },
        "color": color_schema(),
        "textColor": color_schema(),
        "spritePath": { "type": "string", "description": "Optional Sprite asset path ('Assets/...png' or 'Assets/...png:subSpriteName') for Image components." },
        "useTmp": { "type": "boolean", "description": "Force TextMeshProUGUI (true) or UnityEngine.UI.Text (false). Defaults to TMP only when TMP default font is available, else UnityEngine.UI.Text with LegacyRuntime.ttf." },
        "raycastTarget": { "type": "boolean", "description": "Override Graphic.raycastTarget on the primary graphic." },
        "preset": rect_transform_preset_schema(),
        "anchorMin": vec2_schema(),
        "anchorMax": vec2_schema(),
        "pivot": vec2_schema(),
        "anchoredPosition": vec2_schema(),
        "sizeDelta": vec2_schema(),
        "offsetMin": vec2_schema(),
        "offsetMax": vec2_schema()
    }) {
        Value::Object(map) => map,
        _ => Map::new(),
    };

    if let Value::Object(extra) = json!({
        "renderMode": { "type": "string", "enum": ["ScreenSpaceOverlay", "ScreenSpaceCamera", "WorldSpace"], "description": "Canvas renderMode (canvas only)." },
        "worldCameraId": { "type": "string", "description": "Optional Camera handle for ScreenSpaceCamera/WorldSpace canvas." },
        "sortingOrder": { "type": "integer", "description": "Canvas sortingOrder (canvas only)." },
        "scaleMode": { "type": "string", "enum": ["ConstantPixelSize", "ScaleWithScreenSize", "ConstantPhysicalSize"], "description": "CanvasScaler uiScaleMode (canvas only)." },
        "referenceResolution": vec2_schema(),
        "matchWidthOrHeight": { "type": "number", "minimum": 0, "maximum": 1, "description": "CanvasScaler matchWidthOrHeight when using ScaleWithScreenSize." },
        "ensureEventSystem": { "type": "boolean", "default": true, "description": "Ensure an EventSystem with appropriate input module exists when creating a canvas." },
        "minValue": { "type": "number", "description": "Slider minimum value (slider only)." },
        "maxValue": { "type": "number", "description": "Slider maximum value (slider only)." },
        "value": { "type": "number", "description": "Initial Slider value (slider only)." },
        "wholeNumbers": { "type": "boolean", "description": "Slider wholeNumbers toggle (slider only)." },
        "isOn": { "type": "boolean", "description": "Initial Toggle isOn state (toggle only)." },
        "spacing": {
            "description": "Layout group spacing (number for horizontal/vertical layout, [x, y] or number for grid_layout).",
            "oneOf": [
                { "type": "number" },
                vec2_schema()
            ]
        },
        "padding": {
            "description": "Layout group padding as integer, [left, right, top, bottom], or {left, right, top, bottom}.",
            "oneOf": [
                { "type": "integer" },
                { "type": "array", "items": { "type": "integer" }, "minItems": 4, "maxItems": 4 },
                {
                    "type": "object",
                    "properties": {
                        "left": { "type": "integer" },
                        "right": { "type": "integer" },
                        "top": { "type": "integer" },
                        "bottom": { "type": "integer" }
                    }
                }
            ]
        },
        "childAlignment": {
            "type": "string",
            "enum": [
                "UpperLeft",
                "UpperCenter",
                "UpperRight",
                "MiddleLeft",
                "MiddleCenter",
                "MiddleRight",
                "LowerLeft",
                "LowerCenter",
                "LowerRight"
            ],
            "description": "Layout group childAlignment."
        },
        "childControlWidth": { "type": "boolean" },
        "childControlHeight": { "type": "boolean" },
        "childForceExpandWidth": { "type": "boolean" },
        "childForceExpandHeight": { "type": "boolean" },
        "cellSize": vec2_schema(),
        "constraint": { "type": "string", "enum": ["Flexible", "FixedColumnCount", "FixedRowCount"], "description": "GridLayoutGroup constraint." },
        "constraintCount": { "type": "integer", "minimum": 1, "description": "GridLayoutGroup constraintCount." },
        "undoGroupName": { "type": "string" }
    }) {
        props.extend(extra);
    }

    Value::Object(props)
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

pub(super) fn animation_tools() -> Vec<ToolDefinition> {
    vec![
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

pub(super) fn ui_tools() -> Vec<ToolDefinition> {
    vec![
        // ── Section 12: uGUI / Canvas & RectTransform Authoring (3) ───────────────────────
        main_tool(
            "ui_create",
            "Creates standard Unity uGUI elements (canvas, panel, image, button, text, slider, toggle, input_field, scroll_view, horizontal_layout, vertical_layout, grid_layout) with grouped Undo, auto-Canvas/EventSystem setup, and standard Unity scene YAML persistence.",
            ui_create_properties(),
            &["kind"],
        ),
        main_tool(
            "rect_transform_get",
            "Reads a GameObject's RectTransform layout properties (anchorMin, anchorMax, pivot, anchoredPosition, sizeDelta, offsetMin, offsetMax, rect, and local transform).",
            json!({
                "id": { "type": "string", "description": "GameObject or RectTransform handle." }
            }),
            &["id"],
        ),
        main_tool(
            "rect_transform_set",
            "Sets RectTransform anchor presets, anchors, pivot, anchoredPosition, sizeDelta, offsetMin, offsetMax, scale, or rotation with Undo.",
            json!({
                "id": { "type": "string", "description": "GameObject or RectTransform handle." },
                "preset": rect_transform_preset_schema(),
                "anchorMin": vec2_schema(),
                "anchorMax": vec2_schema(),
                "pivot": vec2_schema(),
                "anchoredPosition": vec2_schema(),
                "anchoredPosition3D": vec3_schema(),
                "sizeDelta": vec2_schema(),
                "offsetMin": vec2_schema(),
                "offsetMax": vec2_schema(),
                "localScale": vec3_schema(),
                "localEulerAngles": vec3_schema(),
                "undoGroupName": { "type": "string" }
            }),
            &["id"],
        ),
    ]
}

pub(super) fn sprite_tilemap_tools() -> Vec<ToolDefinition> {
    vec![
        // ── Section 14: 2D Sprite Slicing & Tilemap Authoring (4) ─────────────────────────
        main_tool(
            "sprite_slice_set",
            "Configures a TextureImporter as Sprite (Single or Multiple with grid cell slicing or explicit named rects/pivots), runs SaveAndReimport, and returns the resulting sprite sub-asset names and rects.",
            json!({
                "path": { "type": "string", "description": "Project-relative texture asset path ('Assets/...png')." },
                "mode": { "type": "string", "enum": ["Single", "Multiple"], "description": "Sprite import mode (defaults to 'Multiple' if 'grid' or 'sprites' is passed, else 'Single')." },
                "pixelsPerUnit": { "type": "number", "exclusiveMinimum": 0, "description": "Pixels per Unity unit (spritePixelsPerUnit)." },
                "filterMode": { "type": "string", "enum": ["Point", "Bilinear", "Trilinear"], "description": "Texture filter mode (use 'Point' for crisp pixel art)." },
                "pivot": vec2_schema(),
                "border": vec4_schema(),
                "grid": {
                    "type": "object",
                    "description": "Automatic grid slicer (Multiple mode). Slices top-to-bottom, left-to-right.",
                    "properties": {
                        "cellWidth": { "type": "integer", "minimum": 1 },
                        "cellHeight": { "type": "integer", "minimum": 1 },
                        "offsetX": { "type": "integer", "minimum": 0, "default": 0 },
                        "offsetY": { "type": "integer", "minimum": 0, "default": 0 },
                        "paddingX": { "type": "integer", "minimum": 0, "default": 0 },
                        "paddingY": { "type": "integer", "minimum": 0, "default": 0 },
                        "namePrefix": { "type": "string", "description": "Slice name prefix (default: texture filename). Slices are named '<prefix>_0', '<prefix>_1', ... (without doubling a trailing underscore)." },
                        "pivot": vec2_schema(),
                        "skipEmpty": { "type": "boolean", "default": false }
                    },
                    "required": ["cellWidth", "cellHeight"],
                    "additionalProperties": false
                },
                "sprites": {
                    "type": "array",
                    "description": "Explicit named sprite slices (Multiple mode).",
                    "items": {
                        "type": "object",
                        "properties": {
                            "name": { "type": "string" },
                            "rect": rect_schema(),
                            "pivot": vec2_schema(),
                            "border": vec4_schema(),
                            "alignment": { "type": "integer", "minimum": 0, "maximum": 9 }
                        },
                        "required": ["name", "rect"],
                        "additionalProperties": false
                    }
                }
            }),
            &["path"],
        ),
        main_tool(
            "tilemap_create",
            "Creates a Grid (or attaches to an existing Grid) with a child Tilemap + TilemapRenderer (and optional TilemapCollider2D) with grouped Undo and standard Unity scene YAML persistence. Returns both 'id' and 'tilemapId' for the created Tilemap GameObject.",
            json!({
                "name": { "type": "string", "default": "Tilemap", "description": "Tilemap GameObject name." },
                "gridName": { "type": "string", "default": "Grid", "description": "Grid GameObject name when creating a new Grid." },
                "gridId": { "type": "string", "description": "Existing Grid GameObject/Component handle to attach this Tilemap under." },
                "parentId": { "type": "string", "description": "Optional parent handle for a newly created Grid." },
                "scene": { "type": "string", "description": "Target scene name, path, index, or handle." },
                "cellSize": position_2d_or_3d_schema(),
                "cellGap": position_2d_or_3d_schema(),
                "cellLayout": { "type": "string", "enum": ["Rectangle", "Hexagon", "Isometric", "IsometricZAsY"] },
                "cellSwizzle": { "type": "string", "enum": ["XYZ", "XZY", "YXZ", "YZX", "ZXY", "ZYX"] },
                "tileAnchor": position_2d_or_3d_schema(),
                "sortingOrder": { "type": "integer" },
                "sortingLayerName": { "type": "string" },
                "color": color_schema(),
                "addCollider": { "type": "boolean", "default": false, "description": "Attach a TilemapCollider2D to the Tilemap." },
                "undoGroupName": { "type": "string" }
            }),
            &[],
        ),
        main_tool(
            "tilemap_set_tiles",
            "Paints or clears tiles at [x, y, z] coordinates on a Tilemap using TileBase asset paths or Sprite paths (automatically creating/reusing persistent Tile .asset files), persisted in standard Unity scene YAML.",
            json!({
                "id": { "type": "string", "description": "Tilemap GameObject or Tilemap component handle." },
                "tiles": {
                    "type": "array",
                    "description": "Tile placements or clears.",
                    "items": {
                        "type": "object",
                        "properties": {
                            "position": cell_pos_schema(),
                            "tilePath": { "oneOf": [{ "type": "string" }, { "type": "null" }], "description": "TileBase/Tile .asset path, or null to clear the cell." },
                            "spritePath": { "type": "string", "description": "Sprite path ('Assets/...png' or 'Assets/...png:subSprite') to auto-create/reuse a persistent Tile asset." },
                            "tileAssetPath": { "type": "string", "description": "Optional explicit '.asset' destination path when creating a Tile from spritePath." },
                            "colliderType": { "type": "string", "enum": ["None", "Sprite", "Grid"], "description": "ColliderType when creating a Tile from spritePath (default 'Sprite')." },
                            "color": color_schema(),
                            "rotationZ": { "type": "number", "description": "Optional Z-axis tile rotation in degrees." },
                            "flipX": { "type": "boolean" },
                            "flipY": { "type": "boolean" },
                            "clear": { "type": "boolean", "description": "Explicitly clear the cell." }
                        },
                        "required": ["position"],
                        "additionalProperties": false
                    }
                },
                "clearAll": { "type": "boolean", "default": false, "description": "Clear all existing tiles before painting." },
                "compressBounds": { "type": "boolean", "default": true, "description": "Compress tilemap bounds after painting." },
                "undoGroupName": { "type": "string" }
            }),
            &["id", "tiles"],
        ),
        main_tool(
            "tilemap_get_tiles",
            "Reads painted tiles, bounds, and referenced Tile/Sprite asset paths from a Tilemap.",
            json!({
                "id": { "type": "string", "description": "Tilemap GameObject or Tilemap component handle." },
                "bounds": {
                    "type": "object",
                    "description": "Optional region filter ({min, max} inclusive or {x, y, width, height, z?}).",
                    "properties": {
                        "min": cell_pos_schema(),
                        "max": cell_pos_schema(),
                        "x": { "type": "integer" },
                        "y": { "type": "integer" },
                        "z": { "type": "integer" },
                        "width": { "type": "integer", "minimum": 1 },
                        "height": { "type": "integer", "minimum": 1 },
                        "depth": { "type": "integer", "minimum": 1 }
                    },
                    "additionalProperties": false
                },
                "offset": { "type": "integer", "minimum": 0, "default": 0 },
                "limit": { "type": "integer", "minimum": 1, "maximum": 10000, "default": 2000 }
            }),
            &["id"],
        ),
    ]
}
