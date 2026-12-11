use crate::{bridge::EditorBridge, state::EditorState};
use egui::Ui;

pub fn show(ui: &mut Ui, _state: &mut EditorState, _bridge: &EditorBridge) {
    ui.label("Project Settings");
}

pub fn show_theme_preferences(ui: &mut Ui, _state: &mut EditorState) {
    ui.label("Theme Preferences");
}
