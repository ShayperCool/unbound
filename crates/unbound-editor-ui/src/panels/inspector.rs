use crate::{bridge::EditorBridge, state::EditorState};
use egui::Ui;

pub fn show(ui: &mut Ui, _state: &mut EditorState, _bridge: &EditorBridge) {
    ui.label("Inspector");
}
