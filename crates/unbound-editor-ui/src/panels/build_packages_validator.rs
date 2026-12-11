use crate::{bridge::EditorBridge, state::EditorState};
use egui::Ui;

pub fn show_build_settings(ui: &mut Ui, _state: &mut EditorState, _bridge: &EditorBridge) {
    ui.label("Build Settings");
}

pub fn show_package_manager(ui: &mut Ui, _state: &mut EditorState, _bridge: &EditorBridge) {
    ui.label("Package Manager");
}

pub fn show_scene_validator(ui: &mut Ui, _state: &mut EditorState, _bridge: &EditorBridge) {
    ui.label("Scene Validator");
}
