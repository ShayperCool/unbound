use super::*;
use std::collections::HashSet;

#[test]
fn tool_catalog_has_148_unique_valid_schemas() {
    let tools = all_tools();
    assert_eq!(tools.len(), 148, "expected 148 MCP tools");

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
            let timeout_prop = props
                .get("timeoutMs")
                .and_then(Value::as_object)
                .unwrap_or_else(|| panic!("main tool {} missing timeoutMs", tool.name));
            if let Some(default_val) = timeout_prop.get("default").and_then(Value::as_u64) {
                assert_eq!(
                    default_val,
                    default_timeout_ms_for_tool(&tool.name),
                    "main tool {} timeoutMs schema default mismatch",
                    tool.name
                );
            }
        }
    }
}

#[test]
fn ui_lighting_2d_batch_tools_have_strict_schemas() {
    let expected = [
        "batch_execute",
        "ui_create",
        "rect_transform_get",
        "rect_transform_set",
        "render_settings_get",
        "render_settings_set",
        "sprite_slice_set",
        "tilemap_create",
        "tilemap_set_tiles",
        "tilemap_get_tiles",
    ];
    for name in expected {
        let def = all_tools()
            .iter()
            .find(|t| t.name == name)
            .unwrap_or_else(|| panic!("missing tool definition '{name}'"));
        let schema = def.input_schema.as_object().expect("schema object");
        assert_eq!(
            schema.get("additionalProperties").and_then(Value::as_bool),
            Some(false),
            "tool '{name}' must set additionalProperties=false"
        );
    }
}

#[test]
fn particles_physics_packages_tools_have_strict_schemas() {
    let expected = [
        "particle_system_get",
        "particle_system_set",
        "particle_system_preview",
        "physics_settings_get",
        "physics_settings_set",
        "packages_list",
        "asmdef_list",
        "asmdef_create",
    ];
    for name in expected {
        let def = all_tools()
            .iter()
            .find(|t| t.name == name)
            .unwrap_or_else(|| panic!("missing tool definition '{name}'"));
        let schema = def.input_schema.as_object().expect("schema object");
        assert_eq!(
            schema.get("additionalProperties").and_then(Value::as_bool),
            Some(false),
            "tool '{name}' must set additionalProperties=false"
        );
    }

    // Regression: particle_system_set must use $defs so its schema stays compact (< 12 KB).
    let ps_set = all_tools()
        .iter()
        .find(|t| t.name == "particle_system_set")
        .unwrap();
    let serialized = serde_json::to_string(&ps_set.input_schema).unwrap();
    assert!(
        serialized.len() < 12_000,
        "particle_system_set schema too large: {} bytes",
        serialized.len()
    );
    assert!(ps_set.input_schema.get("$defs").is_some());
}

fn assert_strict_object_schemas(tool_name: &str, node: &Value) {
    if let Some(obj) = node.as_object() {
        if obj.get("type").and_then(Value::as_str) == Some("object")
            && obj.contains_key("properties")
        {
            assert_eq!(
                obj.get("additionalProperties").and_then(Value::as_bool),
                Some(false),
                "tool '{tool_name}' has an object schema without additionalProperties=false: {node}"
            );
        }
        for (k, v) in obj {
            if k == "properties" {
                if let Some(props) = v.as_object() {
                    for prop_schema in props.values() {
                        assert_strict_object_schemas(tool_name, prop_schema);
                    }
                }
            } else {
                assert_strict_object_schemas(tool_name, v);
            }
        }
    } else if let Some(arr) = node.as_array() {
        for item in arr {
            assert_strict_object_schemas(tool_name, item);
        }
    }
}

#[test]
fn settings_audio_prefabs_validate_tools_have_strict_compact_schemas() {
    let expected = [
        "tags_layers_get",
        "tags_layers_set",
        "build_settings_get",
        "build_settings_set",
        "quality_settings_get",
        "quality_settings_set",
        "player_settings_get",
        "player_settings_set",
        "audio_source_get",
        "audio_source_set",
        "audio_import_get",
        "audio_import_set",
        "prefab_overrides_get",
        "prefab_override_apply",
        "prefab_override_revert",
        "prefab_unpack",
        "scene_validate",
        "asset_dependencies",
    ];
    for name in expected {
        let def = all_tools()
            .iter()
            .find(|t| t.name == name)
            .unwrap_or_else(|| panic!("missing tool definition '{name}'"));
        assert_strict_object_schemas(name, &def.input_schema);
        let serialized = serde_json::to_string(&def.input_schema).unwrap();
        assert!(
            serialized.len() < 8_000,
            "tool '{name}' schema too large: {} bytes",
            serialized.len()
        );
    }
}

#[test]
fn navmesh_so_materials_camera_light_undo_tools_have_strict_compact_schemas() {
    let expected = [
        "navmesh_bake",
        "navmesh_clear",
        "navmesh_settings_get",
        "navmesh_settings_set",
        "navmesh_query",
        "scriptable_object_create",
        "scriptable_object_get",
        "scriptable_object_set",
        "material_create",
        "material_get",
        "material_set",
        "shader_list",
        "light_configure",
        "camera_configure",
        "undo_redo",
        "undo_history_get",
    ];
    for name in expected {
        let def = all_tools()
            .iter()
            .find(|t| t.name == name)
            .unwrap_or_else(|| panic!("missing tool definition '{name}'"));
        assert_strict_object_schemas(name, &def.input_schema);
        let serialized = serde_json::to_string(&def.input_schema).unwrap();
        assert!(
            serialized.len() < 8_000,
            "tool '{name}' schema too large: {} bytes",
            serialized.len()
        );
    }
}

#[test]
fn wave6_terrain_physics_diag_scripts_tools_have_strict_compact_schemas() {
    let expected = [
        "terrain_create",
        "terrain_heights_get",
        "terrain_heights_set",
        "terrain_layers_set",
        "collider_configure",
        "rigidbody_configure",
        "physics_material_create",
        "scene_dependencies",
        "asset_references_find",
        "mesh_info",
        "texture_info",
        "script_create",
        "component_copy_values",
        "sprite_atlas_create",
        "sprite_atlas_configure",
    ];
    for name in expected {
        let def = all_tools()
            .iter()
            .find(|t| t.name == name)
            .unwrap_or_else(|| panic!("missing tool definition '{name}'"));
        assert_strict_object_schemas(name, &def.input_schema);
        let serialized = serde_json::to_string(&def.input_schema).unwrap();
        assert!(
            serialized.len() < 8_000,
            "tool '{name}' schema too large: {} bytes",
            serialized.len()
        );
    }
}
