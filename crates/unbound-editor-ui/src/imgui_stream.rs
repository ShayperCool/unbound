//! Compact IMGUI + UI Toolkit widget command stream for rendering C# `[CustomEditor]`,
//! `[CustomPropertyDrawer]`, and custom `EditorWindow` subclasses natively in `egui`
//! with the active Unbound Editor theme.

mod canvas;
mod canvas_controls;
mod canvas_fields;
mod flow;
mod leaf;
mod paint;
mod uitk_events;

#[cfg(test)]
mod tests;

use crate::theme::{FIELD_HEIGHT, PROPERTY_PITCH, Theme};
use egui::Ui;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;

/// Key into the native GPU custom-GUI texture pool: `(native_handle, channel_mask, mip_level)`.
pub type CustomGuiTextureKey = (u64, u8, u8);

/// Native GPU texture reference attached to a `GuiCmd` (zero CPU pixel readback, zero JSON).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GuiTextureRef {
    pub handle: u64,
    pub width: u32,
    pub height: u32,
    /// Normalized UV rect `[u0, v0, u1, v1]` in top-left UV coordinates (`0..1`).
    pub uv: [f32; 4],
    /// Multiplicative RGBA tint (`0..1`).
    pub tint: [f32; 4],
    /// Channel blit mode (`0` = RGBA checker, `1` = RGB, `5` = Alpha, `6` = premultiplied RGBA).
    pub channel_mask: u8,
    pub mip_level: u8,
}

impl GuiTextureRef {
    #[inline]
    pub fn key(&self) -> CustomGuiTextureKey {
        (self.handle, self.channel_mask, self.mip_level)
    }
}

/// Triangulated 2D vector mesh emitted by UI Toolkit `Painter2D` / `MeshGenerationContext` / `VectorImage`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GuiMesh {
    pub positions: Vec<[f32; 2]>,
    pub colors: Vec<[u8; 4]>,
    pub indices: Vec<u32>,
}

/// A single recorded widget command emitted by managed `EditorGUI` / `EditorGUILayout` /
/// `GUI` / `GUILayout` or UI Toolkit `VisualElement` traversal.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GuiCmd {
    pub id: String,
    pub kind: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub tooltip: String,
    #[serde(default)]
    pub value: Value,
    #[serde(default)]
    pub min: Option<f64>,
    #[serde(default)]
    pub max: Option<f64>,
    #[serde(default)]
    pub options: Vec<String>,
    #[serde(default)]
    pub message_type: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub bold: bool,
    #[serde(default)]
    pub indent: i32,
    #[serde(default)]
    pub object_type: String,
    #[serde(default)]
    pub rect: Option<[f32; 4]>,
    #[serde(default)]
    pub texture: Option<GuiTextureRef>,
    #[serde(default)]
    pub color: Option<[f32; 4]>,
    #[serde(default)]
    pub stroke_color: Option<[f32; 4]>,
    #[serde(default = "default_thickness")]
    pub thickness: f32,
    #[serde(default)]
    pub points: Vec<[f32; 2]>,
    #[serde(default)]
    pub corner_radii: [f32; 4],
    #[serde(default)]
    pub font_size: f32,
    #[serde(default = "default_text_align")]
    pub text_align: u8,
    #[serde(default)]
    pub italic: bool,
    #[serde(default)]
    pub wrap: bool,
    #[serde(default)]
    pub border_widths: Option<[f32; 4]>,
    #[serde(default)]
    pub border_colors: Option<[[f32; 4]; 4]>,
    #[serde(default)]
    pub mesh: Option<GuiMesh>,
}

fn default_text_align() -> u8 {
    3 // MiddleLeft
}

fn default_true() -> bool {
    true
}

fn default_thickness() -> f32 {
    1.0
}

/// Interactive event sent back to managed code when the user clicks or edits a custom GUI control.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GuiEvent {
    pub control_id: String,
    pub kind: String,
    pub value: Value,
}

/// Cached output of evaluating one custom Inspector or custom `EditorWindow` pass.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GuiStreamSnapshot {
    #[serde(default)]
    pub has_custom_editor: bool,
    #[serde(default)]
    pub editor_type: Option<String>,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub commands: Vec<GuiCmd>,
    #[serde(default)]
    pub error: Option<String>,
}

/// Renders a flat `GuiCmd` stream natively in `egui` using `theme` (no custom GPU textures).
pub fn render_gui_stream(
    ui: &mut Ui,
    theme: &Theme,
    id_prefix: &str,
    cmds: &[GuiCmd],
    foldouts: &mut HashMap<String, bool>,
) -> Vec<GuiEvent> {
    let empty: HashMap<CustomGuiTextureKey, egui::TextureId> = HashMap::new();
    render_gui_stream_with_textures(ui, theme, id_prefix, cmds, foldouts, &empty)
}

/// Renders a flat `GuiCmd` stream natively in `egui` using `theme` and resolves native GPU
/// texture handles from `textures`, returning any user interaction events to replay on the
/// managed side.
pub fn render_gui_stream_with_textures(
    ui: &mut Ui,
    theme: &Theme,
    id_prefix: &str,
    cmds: &[GuiCmd],
    foldouts: &mut HashMap<String, bool>,
    textures: &HashMap<CustomGuiTextureKey, egui::TextureId>,
) -> Vec<GuiEvent> {
    let mut events = Vec::new();
    let mut idx = 0usize;
    ui.push_id(id_prefix, |ui| {
        ui.spacing_mut().item_spacing.y = PROPERTY_PITCH - FIELD_HEIGHT;
        flow::render_slice(
            ui,
            theme,
            id_prefix,
            cmds,
            &mut idx,
            None,
            foldouts,
            textures,
            &mut events,
        );
    });
    events
}
