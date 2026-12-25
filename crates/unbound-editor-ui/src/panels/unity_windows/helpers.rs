//! Shared chrome, headings, key-value rows, stat tiles, and viewport preview helpers
//! used across the built-in Unity Editor windows.

use crate::{
    theme::Theme,
    widgets::{self, IconKind},
};
use egui::{Color32, Margin, RichText, Stroke, Ui, vec2};

pub(super) fn viewport_preview(
    ui: &mut Ui,
    theme: &Theme,
    texture: Option<egui::TextureId>,
    (width, height): (u32, u32),
    caption: &str,
) {
    let Some(texture) = texture else { return };
    if width == 0 || height == 0 {
        return;
    }
    let aspect = width as f32 / height as f32;
    let w = ui.available_width().min(320. * aspect);
    section_heading(ui, theme, caption);
    ui.image((texture, vec2(w, w / aspect)));
    ui.add_space(6.);
}

pub(crate) fn panel_header(ui: &mut Ui, theme: &Theme, title: &str, content: impl FnOnce(&mut Ui)) {
    egui::Frame::NONE
        .fill(theme.chrome)
        .inner_margin(Margin::symmetric(10, 5))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 4.;
                let icon = match title {
                    "Lighting" => IconKind::Light,
                    "Light Explorer" => IconKind::Bulb,
                    "Frame Debugger" => IconKind::Camera,
                    "Animation" => IconKind::Animation,
                    "Audio Mixer" => IconKind::Mixer,
                    "Navigation" => IconKind::Navigation,
                    "Physics Debugger" => IconKind::Gizmo,
                    "Occlusion Culling" => IconKind::ViewTool,
                    _ => IconKind::Layout,
                };
                ui.horizontal(|ui| {
                    widgets::icon_widget(ui, 16., icon, theme.sem_prefab);
                    ui.label(crate::theme::heading(title).color(theme.text));
                });
                ui.separator();
                content(ui);
            });
        });
}

pub(crate) fn section_heading(ui: &mut Ui, theme: &Theme, text: &str) {
    egui::Frame::NONE
        .fill(theme.chrome)
        .inner_margin(Margin::symmetric(8, 5))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(crate::theme::heading(text).color(theme.text));
        });
}

pub(crate) fn kv_row(ui: &mut Ui, theme: &Theme, k: &str, v: &str) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(k).size(12.).color(theme.text_2));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(RichText::new(v).size(12.).monospace().color(theme.text));
        });
    });
}

pub(crate) fn stat_tile(ui: &mut Ui, theme: &Theme, label: &str, value: &str, accent: Color32) {
    egui::Frame::NONE
        .fill(theme.panel_alt)
        .stroke(Stroke::new(1.0, theme.border))
        .corner_radius(theme.small_radius())
        .inner_margin(Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.set_min_width(92.0);
            ui.vertical(|ui| {
                ui.label(RichText::new(label).size(11.).color(theme.text_3));
                ui.label(
                    RichText::new(value)
                        .size(13.5)
                        .strong()
                        .monospace()
                        .color(accent),
                );
            });
        });
}
