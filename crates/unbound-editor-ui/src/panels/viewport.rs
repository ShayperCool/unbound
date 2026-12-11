use crate::{bridge::EditorBridge, state::EditorState};
use egui::Ui;

pub fn show_scene(ui: &mut Ui, _state: &mut EditorState, _bridge: &EditorBridge) {
    ui.label("Scene");
}

pub fn show_game(ui: &mut Ui, _state: &mut EditorState, _bridge: &EditorBridge) {
    ui.label("Game");
}
