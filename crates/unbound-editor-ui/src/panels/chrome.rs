use crate::{bridge::EditorBridge, layout::EditorDockLayout, state::EditorState};
use egui::Ui;

pub fn show_menu_bar(
    _ui: &mut Ui,
    _state: &mut EditorState,
    _layout: &mut EditorDockLayout,
    _bridge: &EditorBridge,
) {
}

pub fn show_toolbar(
    _ui: &mut Ui,
    _state: &mut EditorState,
    _layout: &mut EditorDockLayout,
    _bridge: &EditorBridge,
) {
}

pub fn show_status_bar(_ui: &mut Ui, _state: &mut EditorState, _layout: &mut EditorDockLayout) {}
