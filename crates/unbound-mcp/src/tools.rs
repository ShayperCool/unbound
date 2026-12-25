use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::OnceLock;

mod animation_ui_2d;
mod particles_audio;
mod playmode_viewport;
mod prefabs_assets;
mod scene_objects;
mod schema;
mod settings_packages;
mod world_physics;

pub const DEFAULT_COMMAND_TIMEOUT_MS: u64 = 30_000;
pub const DEFAULT_LIFECYCLE_COMMAND_TIMEOUT_MS: u64 = 180_000;

/// Returns the default execution timeout (in milliseconds) for a main-thread MCP tool.
/// Heavy lifecycle operations (entering/exiting Play mode, domain reloads, script compilation,
/// large scene open/save, asset refresh/reimport, test runs, and navmesh bakes) default to
/// [`DEFAULT_LIFECYCLE_COMMAND_TIMEOUT_MS`] so large projects under host load do not time out
/// spuriously while the operation is still progressing.
pub fn default_timeout_ms_for_tool(name: &str) -> u64 {
    match name {
        "play_enter" | "play_stop" | "play_step" | "playmode" | "checkpoint" | "screenshot"
        | "tests_run" | "scripts_compile" | "scene_open" | "scene_save" | "scene_save_as"
        | "scene_save_all" | "asset_refresh" | "asset_reimport" | "navmesh_bake" => {
            DEFAULT_LIFECYCLE_COMMAND_TIMEOUT_MS
        }
        _ => DEFAULT_COMMAND_TIMEOUT_MS,
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolDefinition {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
}

fn build_all_tools() -> Vec<ToolDefinition> {
    let mut tools = Vec::with_capacity(148);
    tools.extend(playmode_viewport::session_playmode_tools());
    tools.extend(scene_objects::scene_tools());
    tools.extend(scene_objects::gameobject_component_undo_tools());
    tools.extend(prefabs_assets::prefab_tools());
    tools.extend(prefabs_assets::asset_importer_tools());
    tools.extend(playmode_viewport::viewport_input_wait_tools());
    tools.extend(playmode_viewport::console_compile_test_tools());
    tools.extend(playmode_viewport::introspection_telemetry_tools());
    tools.extend(animation_ui_2d::animation_tools());
    tools.extend(playmode_viewport::batch_tools());
    tools.extend(animation_ui_2d::ui_tools());
    tools.extend(world_physics::render_settings_tools());
    tools.extend(animation_ui_2d::sprite_tilemap_tools());
    tools.extend(particles_audio::particle_system_tools());
    tools.extend(world_physics::physics_settings_tools());
    tools.extend(settings_packages::package_asmdef_tools());
    tools.extend(settings_packages::dedicated_settings_tools());
    tools.extend(particles_audio::audio_tools());
    tools.extend(settings_packages::validation_dependency_tools());
    tools.extend(world_physics::navmesh_tools());
    tools.extend(prefabs_assets::scriptable_object_tools());
    tools.extend(prefabs_assets::material_shader_tools());
    tools.extend(scene_objects::camera_light_undo_tools());
    tools.extend(world_physics::terrain_tools());
    tools.extend(world_physics::physics_authoring_tools());
    tools.extend(settings_packages::diagnostics_tools());
    tools.extend(prefabs_assets::script_atlas_tools());
    tools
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
mod tests;
