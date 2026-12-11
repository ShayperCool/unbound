use crate::{bridge::EditorBridge, state::EditorState};
use egui::{Context, Ui};

pub fn show_panel(ui: &mut Ui, _state: &mut EditorState, _bridge: &EditorBridge) {
    ui.label("Search");
}

pub fn show_modal(_ctx: &Context, _state: &mut EditorState, _bridge: &EditorBridge) {}
