use serde_json::{Map, Value, json};

use super::{DEFAULT_COMMAND_TIMEOUT_MS, ToolDefinition, default_timeout_ms_for_tool};

pub(super) fn vec2_schema() -> Value {
    json!({
        "description": "[x, y] array or {x, y} object.",
        "oneOf": [
            { "type": "array", "items": { "type": "number" }, "minItems": 2, "maxItems": 2 },
            {
                "type": "object",
                "properties": {
                    "x": { "type": "number" },
                    "y": { "type": "number" }
                }
            }
        ]
    })
}

pub(super) fn vec3_schema() -> Value {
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

pub(super) fn quat_schema() -> Value {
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

pub(super) fn color_schema() -> Value {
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

pub(super) fn strict_vec2_schema() -> Value {
    json!({
        "description": "[x, y] array or {x, y} object.",
        "oneOf": [
            { "type": "array", "items": { "type": "number" }, "minItems": 2, "maxItems": 2 },
            {
                "type": "object",
                "properties": {
                    "x": { "type": "number" },
                    "y": { "type": "number" }
                },
                "additionalProperties": false
            }
        ]
    })
}

pub(super) fn strict_vec2_or_3_schema() -> Value {
    json!({
        "description": "[x, y], [x, y, z], or {x, y, z?} object.",
        "oneOf": [
            { "type": "array", "items": { "type": "number" }, "minItems": 2, "maxItems": 2 },
            { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
            {
                "type": "object",
                "properties": {
                    "x": { "type": "number" },
                    "y": { "type": "number" },
                    "z": { "type": "number" }
                },
                "additionalProperties": false
            }
        ]
    })
}

pub(super) fn strict_vec3_schema() -> Value {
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
                },
                "additionalProperties": false
            }
        ]
    })
}

pub(super) fn strict_color_schema() -> Value {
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
                },
                "additionalProperties": false
            },
            { "type": "string" }
        ]
    })
}

pub(super) fn strict_rect_schema() -> Value {
    json!({
        "description": "Normalized viewport rect as {x, y, width, height} or [x, y, width, height].",
        "oneOf": [
            {
                "type": "object",
                "properties": {
                    "x": { "type": "number" },
                    "y": { "type": "number" },
                    "width": { "type": "number", "exclusiveMinimum": 0 },
                    "height": { "type": "number", "exclusiveMinimum": 0 }
                },
                "additionalProperties": false
            },
            { "type": "array", "items": { "type": "number" }, "minItems": 4, "maxItems": 4 }
        ]
    })
}

pub(super) fn strict_culling_mask_schema() -> Value {
    json!({
        "description": "Layer bitmask integer (-1 = Everything, 0 = Nothing) or array of layer names/indices.",
        "oneOf": [
            { "type": "integer" },
            { "type": "array", "items": layer_schema() }
        ]
    })
}

pub(super) fn layer_schema() -> Value {
    json!({
        "description": "Layer index (0..31) or layer name string.",
        "oneOf": [
            { "type": "integer", "minimum": 0, "maximum": 31 },
            { "type": "string" }
        ]
    })
}

pub(super) fn vec4_schema() -> Value {
    json!({
        "description": "[x, y, z, w] array or {x, y, z, w} object.",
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

pub(super) fn cell_pos_schema() -> Value {
    json!({
        "description": "Tilemap cell coordinates as [x, y], [x, y, z], or {x, y, z?} (integers; z defaults to 0).",
        "anyOf": [
            { "type": "array", "items": { "type": "integer" }, "minItems": 2, "maxItems": 3 },
            {
                "type": "object",
                "properties": {
                    "x": { "type": "integer" },
                    "y": { "type": "integer" },
                    "z": { "type": "integer" }
                },
                "required": ["x", "y"]
            }
        ]
    })
}

pub(super) fn rect_schema() -> Value {
    json!({
        "description": "Rectangle as [x, y, width, height] or {x, y, width, height} (pixels from bottom-left).",
        "oneOf": [
            { "type": "array", "items": { "type": "number" }, "minItems": 4, "maxItems": 4 },
            {
                "type": "object",
                "properties": {
                    "x": { "type": "number" },
                    "y": { "type": "number" },
                    "width": { "type": "number" },
                    "height": { "type": "number" }
                },
                "required": ["x", "y", "width", "height"]
            }
        ]
    })
}

pub(super) fn position_2d_or_3d_schema() -> Value {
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

fn build_schema_with_timeout(
    properties: Value,
    required: &[&str],
    include_wait_options: bool,
    default_timeout_ms: u64,
) -> Value {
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
                "default": default_timeout_ms,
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

pub(super) fn main_tool(
    name: &str,
    description: &str,
    properties: Value,
    required: &[&str],
) -> ToolDefinition {
    ToolDefinition {
        name: name.to_string(),
        description: description.to_string(),
        input_schema: build_schema_with_timeout(
            properties,
            required,
            true,
            default_timeout_ms_for_tool(name),
        ),
    }
}

pub(super) fn main_tool_with_defs(
    name: &str,
    description: &str,
    properties: Value,
    required: &[&str],
    defs: Value,
) -> ToolDefinition {
    let mut schema = build_schema_with_timeout(
        properties,
        required,
        true,
        default_timeout_ms_for_tool(name),
    );
    if let Some(obj) = schema.as_object_mut() {
        obj.insert("$defs".to_string(), defs);
    }
    ToolDefinition {
        name: name.to_string(),
        description: description.to_string(),
        input_schema: schema,
    }
}

pub(super) fn immediate_tool(
    name: &str,
    description: &str,
    properties: Value,
    required: &[&str],
) -> ToolDefinition {
    ToolDefinition {
        name: name.to_string(),
        description: description.to_string(),
        input_schema: build_schema_with_timeout(
            properties,
            required,
            false,
            DEFAULT_COMMAND_TIMEOUT_MS,
        ),
    }
}
