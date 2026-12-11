use crate::{bridge::EditorBridge, state::EditorState};
use egui::Ui;

pub fn show_lighting(ui: &mut Ui, _state: &mut EditorState, _bridge: &EditorBridge) {
    ui.label("Lighting");
}

pub fn show_light_explorer(ui: &mut Ui, _state: &mut EditorState, _bridge: &EditorBridge) {
    ui.label("Light Explorer");
}

pub fn show_frame_debugger(ui: &mut Ui, _state: &mut EditorState, _bridge: &EditorBridge) {
    ui.label("Frame Debugger");
}

pub fn show_animation(ui: &mut Ui, _state: &mut EditorState, _bridge: &EditorBridge) {
    ui.label("Animation");
}

pub fn show_animator(ui: &mut Ui, _state: &mut EditorState, _bridge: &EditorBridge) {
    ui.label("Animator");
}

pub fn show_audio_mixer(ui: &mut Ui, _state: &mut EditorState, _bridge: &EditorBridge) {
    ui.label("Audio Mixer");
}

pub fn show_navigation(ui: &mut Ui, _state: &mut EditorState, _bridge: &EditorBridge) {
    ui.label("Navigation");
}

pub fn show_profiler(ui: &mut Ui, _state: &mut EditorState, _bridge: &EditorBridge) {
    ui.label("Profiler");
}
