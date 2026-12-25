//! Positioned interactive compound fields inside a canvas (`color`, `popup`/`enum_popup`,
//! `mask`, `object_field`, `min_max_slider`, and `vector2`/`vector3`/`vector4`).

use super::{
    GuiCmd, GuiEvent,
    canvas::CanvasFrameState,
    paint::{
        finite_rect, json_to_rgba, json_to_vec2, json_to_vec3, json_to_vec4,
        paint_min_max_slider_in_rect, paint_positioned_field_label,
    },
};
use crate::{theme::Theme, widgets};
use egui::{Pos2, Rect, Ui};
use serde_json::{Value, json};

#[allow(clippy::too_many_arguments)]
pub(super) fn render_canvas_color(
    ui: &mut Ui,
    painter: &egui::Painter,
    theme: &Theme,
    cmd: &GuiCmd,
    origin: Pos2,
    current_clip: Rect,
    state: &mut CanvasFrameState,
    events: &mut Vec<GuiEvent>,
) {
    if let Some(dst) = cmd.rect.and_then(|r| finite_rect(origin, r, 32.0, 18.0)) {
        if dst.intersects(current_clip) {
            let input_rect = paint_positioned_field_label(
                painter,
                theme,
                dst,
                current_clip,
                &cmd.label,
                cmd.font_size,
                cmd.enabled,
            );
            let mut rgba = json_to_rgba(&cmd.value);
            let mut child = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(input_rect)
                    .layout(egui::Layout::left_to_right(egui::Align::Center)),
            );
            child.set_clip_rect(input_rect.intersect(current_clip));
            if !cmd.enabled {
                child.disable();
            }
            let resp = child.color_edit_button_rgba_unmultiplied(&mut rgba);
            if resp.hovered() || resp.clicked() {
                state.widget_consumed_pointer = true;
            }
            if resp.changed() {
                events.push(GuiEvent {
                    control_id: cmd.id.clone(),
                    kind: "change".into(),
                    value: json!({ "r": rgba[0], "g": rgba[1], "b": rgba[2], "a": rgba[3] }),
                });
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn render_canvas_popup_or_mask(
    ui: &mut Ui,
    painter: &egui::Painter,
    theme: &Theme,
    id_prefix: &str,
    cmd: &GuiCmd,
    cmd_idx: usize,
    origin: Pos2,
    current_clip: Rect,
    state: &mut CanvasFrameState,
    events: &mut Vec<GuiEvent>,
) {
    if let Some(dst) = cmd.rect.and_then(|r| finite_rect(origin, r, 36.0, 18.0)) {
        if dst.intersects(current_clip) {
            let input_rect = paint_positioned_field_label(
                painter,
                theme,
                dst,
                current_clip,
                &cmd.label,
                cmd.font_size,
                cmd.enabled,
            );
            let mut child = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(input_rect)
                    .layout(egui::Layout::left_to_right(egui::Align::Center)),
            );
            child.set_clip_rect(input_rect.intersect(current_clip));
            if !cmd.enabled {
                child.disable();
            }
            if cmd.kind == "mask" {
                let mut mask = cmd.value.as_i64().unwrap_or(0) as i32;
                let summary = if mask == 0 {
                    "Nothing".to_string()
                } else if mask == -1 {
                    "Everything".to_string()
                } else {
                    let names: Vec<&str> = cmd
                        .options
                        .iter()
                        .enumerate()
                        .take(32)
                        .filter(|(i, _)| (mask & (1 << i)) != 0)
                        .map(|(_, s)| s.as_str())
                        .take(3)
                        .collect();
                    if names.is_empty() {
                        format!("0x{mask:X}")
                    } else {
                        names.join(", ")
                    }
                };
                let cb = widgets::field_combo(
                    &mut child,
                    theme,
                    (id_prefix, "cmask", &cmd.id, cmd_idx),
                    summary,
                )
                .width(input_rect.width().max(32.0))
                .show_ui(&mut child, |ui| {
                    for (i, opt) in cmd.options.iter().enumerate() {
                        if i >= 32 {
                            break;
                        }
                        let bit = 1i32 << i;
                        let mut set = (mask & bit) != 0;
                        if ui.checkbox(&mut set, opt).changed() {
                            if set {
                                mask |= bit;
                            } else {
                                mask &= !bit;
                            }
                            events.push(GuiEvent {
                                control_id: cmd.id.clone(),
                                kind: "change".into(),
                                value: json!(mask),
                            });
                        }
                    }
                });
                if cb.response.hovered() || cb.response.clicked() {
                    state.widget_consumed_pointer = true;
                }
            } else {
                let raw_sel = cmd.value.as_i64().unwrap_or(0);
                let mut selected = raw_sel.max(0) as usize;
                let current_text = if raw_sel < 0 && !cmd.text.is_empty() {
                    cmd.text.as_str()
                } else {
                    cmd.options
                        .get(selected)
                        .map(|s| s.as_str())
                        .filter(|s| !s.is_empty())
                        .unwrap_or(if cmd.text.is_empty() {
                            "<None>"
                        } else {
                            &cmd.text
                        })
                };
                let cb = widgets::field_combo(
                    &mut child,
                    theme,
                    (id_prefix, "cpop", &cmd.id, cmd_idx),
                    current_text,
                )
                .width(input_rect.width().max(32.0))
                .show_ui(&mut child, |ui| {
                    for (i, opt) in cmd.options.iter().enumerate() {
                        if ui.selectable_value(&mut selected, i, opt).clicked() {
                            events.push(GuiEvent {
                                control_id: cmd.id.clone(),
                                kind: "change".into(),
                                value: json!(i),
                            });
                        }
                    }
                });
                if cb.response.hovered() || cb.response.clicked() {
                    state.widget_consumed_pointer = true;
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn render_canvas_object_field(
    ui: &mut Ui,
    painter: &egui::Painter,
    theme: &Theme,
    cmd: &GuiCmd,
    origin: Pos2,
    current_clip: Rect,
    state: &mut CanvasFrameState,
    events: &mut Vec<GuiEvent>,
) {
    if let Some(dst) = cmd.rect.and_then(|r| finite_rect(origin, r, 36.0, 18.0)) {
        if dst.intersects(current_clip) {
            let input_rect = paint_positioned_field_label(
                painter,
                theme,
                dst,
                current_clip,
                &cmd.label,
                cmd.font_size,
                cmd.enabled,
            );
            let display = cmd
                .value
                .get("name")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
                .unwrap_or_else(|| {
                    format!(
                        "None ({})",
                        if cmd.object_type.is_empty() {
                            "Object"
                        } else {
                            &cmd.object_type
                        }
                    )
                });
            let is_missing = cmd
                .value
                .get("missing")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let assigned = cmd
                .value
                .get("instanceId")
                .and_then(Value::as_i64)
                .unwrap_or(0)
                != 0;
            let mut child = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(input_rect)
                    .layout(egui::Layout::left_to_right(egui::Align::Center)),
            );
            child.set_clip_rect(input_rect.intersect(current_clip));
            if !cmd.enabled {
                child.disable();
            }
            let resp = widgets::object_field(
                &mut child,
                theme,
                input_rect.width().max(24.0),
                if is_missing { "Missing" } else { &display },
                is_missing,
                assigned,
            );
            if resp.hovered() || resp.clicked() {
                state.widget_consumed_pointer = true;
            }
            if cmd.enabled && resp.clicked() {
                events.push(GuiEvent {
                    control_id: cmd.id.clone(),
                    kind: "pick".into(),
                    value: json!(cmd.object_type),
                });
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn render_canvas_min_max_slider(
    ui: &mut Ui,
    painter: &egui::Painter,
    theme: &Theme,
    id_prefix: &str,
    cmd: &GuiCmd,
    cmd_idx: usize,
    origin: Pos2,
    current_clip: Rect,
    state: &mut CanvasFrameState,
    events: &mut Vec<GuiEvent>,
) {
    if let Some(dst) = cmd.rect.and_then(|r| finite_rect(origin, r, 48.0, 18.0)) {
        if dst.intersects(current_clip) {
            let input_rect = paint_positioned_field_label(
                painter,
                theme,
                dst,
                current_clip,
                &cmd.label,
                cmd.font_size,
                cmd.enabled,
            );
            let mut lo_v = cmd
                .value
                .get("x")
                .and_then(Value::as_f64)
                .filter(|v| v.is_finite())
                .unwrap_or(0.0) as f32;
            let mut hi_v = cmd
                .value
                .get("y")
                .and_then(Value::as_f64)
                .filter(|v| v.is_finite())
                .unwrap_or(1.0) as f32;
            let min_lim = cmd.min.filter(|v| v.is_finite()).unwrap_or(0.0) as f32;
            let max_lim = cmd
                .max
                .filter(|v| v.is_finite())
                .unwrap_or(1.0)
                .max(min_lim as f64 + 1e-4) as f32;
            if paint_min_max_slider_in_rect(
                ui,
                painter,
                theme,
                id_prefix,
                &cmd.id,
                cmd_idx,
                input_rect,
                current_clip,
                cmd.enabled,
                &mut lo_v,
                &mut hi_v,
                min_lim,
                max_lim,
            ) {
                state.widget_consumed_pointer = true;
                events.push(GuiEvent {
                    control_id: cmd.id.clone(),
                    kind: "change".into(),
                    value: json!({ "x": lo_v, "y": hi_v }),
                });
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn render_canvas_vector(
    ui: &mut Ui,
    painter: &egui::Painter,
    theme: &Theme,
    cmd: &GuiCmd,
    origin: Pos2,
    current_clip: Rect,
    state: &mut CanvasFrameState,
    events: &mut Vec<GuiEvent>,
) {
    if let Some(dst) = cmd.rect.and_then(|r| finite_rect(origin, r, 60.0, 18.0)) {
        if dst.intersects(current_clip) {
            let input_rect = paint_positioned_field_label(
                painter,
                theme,
                dst,
                current_clip,
                &cmd.label,
                cmd.font_size,
                cmd.enabled,
            );
            let mut child = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(input_rect)
                    .layout(egui::Layout::left_to_right(egui::Align::Center)),
            );
            child.set_clip_rect(input_rect.intersect(current_clip));
            if !cmd.enabled {
                child.disable();
            }
            if ui.rect_contains_pointer(input_rect.intersect(current_clip)) {
                state.widget_consumed_pointer = true;
            }
            match cmd.kind.as_str() {
                "vector2" => {
                    let mut v = json_to_vec2(&cmd.value);
                    if widgets::vec2_editor(&mut child, theme, &mut v, 0.05) {
                        events.push(GuiEvent {
                            control_id: cmd.id.clone(),
                            kind: "change".into(),
                            value: json!({ "x": v[0], "y": v[1] }),
                        });
                    }
                }
                "vector3" => {
                    let mut v = json_to_vec3(&cmd.value);
                    if widgets::vec3_editor(&mut child, theme, &mut v, 0.05) {
                        events.push(GuiEvent {
                            control_id: cmd.id.clone(),
                            kind: "change".into(),
                            value: json!({ "x": v[0], "y": v[1], "z": v[2] }),
                        });
                    }
                }
                _ => {
                    let mut v = json_to_vec4(&cmd.value);
                    if widgets::vec4_editor(&mut child, theme, &mut v, 0.05) {
                        events.push(GuiEvent {
                            control_id: cmd.id.clone(),
                            kind: "change".into(),
                            value: json!({ "x": v[0], "y": v[1], "z": v[2], "w": v[3] }),
                        });
                    }
                }
            }
            if child.ctx().egui_wants_keyboard_input() {
                state.text_widget_focused = true;
            }
        }
    }
}
