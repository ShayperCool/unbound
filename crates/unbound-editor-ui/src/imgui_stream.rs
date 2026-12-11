//! Compact IMGUI + UI Toolkit widget command stream for rendering C# `[CustomEditor]`,
//! `[CustomPropertyDrawer]`, and custom `EditorWindow` subclasses natively in `egui`
//! with the active Unbound Editor theme.

use crate::{
    theme::Theme,
    widgets::{self, IconKind},
};
use egui::{CornerRadius, FontId, RichText, Stroke, Ui};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;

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
}

fn default_true() -> bool {
    true
}

/// Interactive event sent back to managed code when the user clicks or edits a custom GUI control.
#[derive(Clone, Debug, Serialize, Deserialize)]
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

/// Renders a flat `GuiCmd` stream natively in `egui` using `theme` and returns any user interaction
/// events to replay on the managed side.
pub fn render_gui_stream(
    ui: &mut Ui,
    theme: &Theme,
    id_prefix: &str,
    assets: &[crate::state::AssetEntry],
    cmds: &[GuiCmd],
    foldouts: &mut HashMap<String, bool>,
) -> Vec<GuiEvent> {
    let mut events = Vec::new();
    let mut idx = 0usize;
    render_slice(
        ui,
        theme,
        id_prefix,
        assets,
        cmds,
        &mut idx,
        None,
        foldouts,
        &mut events,
    );
    events
}

fn render_slice(
    ui: &mut Ui,
    theme: &Theme,
    id_prefix: &str,
    assets: &[crate::state::AssetEntry],
    cmds: &[GuiCmd],
    idx: &mut usize,
    stop_kind: Option<&str>,
    foldouts: &mut HashMap<String, bool>,
    events: &mut Vec<GuiEvent>,
) {
    while *idx < cmds.len() {
        let cmd = &cmds[*idx];
        if let Some(stop) = stop_kind
            && cmd.kind == stop
        {
            *idx += 1;
            return;
        }
        *idx += 1;

        match cmd.kind.as_str() {
            "horizontal_begin" => {
                ui.horizontal(|ui| {
                    render_slice(
                        ui,
                        theme,
                        id_prefix,
                        assets,
                        cmds,
                        idx,
                        Some("horizontal_end"),
                        foldouts,
                        events,
                    );
                });
            }
            "vertical_begin" => {
                ui.vertical(|ui| {
                    render_slice(
                        ui,
                        theme,
                        id_prefix,
                        assets,
                        cmds,
                        idx,
                        Some("vertical_end"),
                        foldouts,
                        events,
                    );
                });
            }
            "scroll_begin" => {
                let scroll_id = format!("{id_prefix}::scroll::{}", cmd.id);
                egui::ScrollArea::vertical()
                    .id_salt(scroll_id)
                    .max_height(260.0)
                    .show(ui, |ui| {
                        render_slice(
                            ui,
                            theme,
                            id_prefix,
                            assets,
                            cmds,
                            idx,
                            Some("scroll_end"),
                            foldouts,
                            events,
                        );
                    });
            }
            "disabled_begin" => {
                let disabled = cmd.value.as_bool().unwrap_or(true);
                ui.add_enabled_ui(!disabled, |ui| {
                    render_slice(
                        ui,
                        theme,
                        id_prefix,
                        assets,
                        cmds,
                        idx,
                        Some("disabled_end"),
                        foldouts,
                        events,
                    );
                });
            }
            "foldout_begin" => {
                let key = format!("{id_prefix}::{}", cmd.id);
                let mut open = *foldouts
                    .entry(key.clone())
                    .or_insert_with(|| cmd.value.as_bool().unwrap_or(true));
                let header = ui.horizontal(|ui| {
                    let ico = if open {
                        IconKind::ChevronDown
                    } else {
                        IconKind::ChevronRight
                    };
                    widgets::icon_widget(ui, 12.0, ico, theme.text_3);
                    ui.add(
                        egui::Label::new(
                            RichText::new(&cmd.label)
                                .size(11.5)
                                .strong()
                                .color(theme.text),
                        )
                        .sense(egui::Sense::click()),
                    )
                });
                if header.inner.clicked() {
                    open = !open;
                    foldouts.insert(key, open);
                    events.push(GuiEvent {
                        control_id: cmd.id.clone(),
                        kind: "change".into(),
                        value: Value::Bool(open),
                    });
                }
                if open {
                    ui.indent(&cmd.id, |ui| {
                        render_slice(
                            ui,
                            theme,
                            id_prefix,
                            assets,
                            cmds,
                            idx,
                            Some("foldout_end"),
                            foldouts,
                            events,
                        );
                    });
                } else {
                    skip_until(cmds, idx, "foldout_begin", "foldout_end");
                }
            }
            "horizontal_end" | "vertical_end" | "scroll_end" | "disabled_end" | "foldout_end" => {}
            _ => {
                ui.add_enabled_ui(cmd.enabled, |ui| {
                    render_leaf(ui, theme, id_prefix, assets, cmd, events);
                });
            }
        }
    }
}

fn skip_until(cmds: &[GuiCmd], idx: &mut usize, open_kind: &str, close_kind: &str) {
    let mut depth = 1usize;
    while *idx < cmds.len() && depth > 0 {
        let k = cmds[*idx].kind.as_str();
        *idx += 1;
        if k == open_kind {
            depth += 1;
        } else if k == close_kind {
            depth -= 1;
        }
    }
}

fn render_leaf(
    ui: &mut Ui,
    theme: &Theme,
    id_prefix: &str,
    assets: &[crate::state::AssetEntry],
    cmd: &GuiCmd,
    events: &mut Vec<GuiEvent>,
) {
    match cmd.kind.as_str() {
        "header" => {
            ui.add_space(4.0);
            ui.label(
                RichText::new(&cmd.text)
                    .size(12.0)
                    .strong()
                    .color(theme.text),
            );
        }
        "label" => {
            if !cmd.label.is_empty() && !cmd.text.is_empty() {
                widgets::property_row(ui, theme, &cmd.label, false, |ui| {
                    let mut rt = RichText::new(&cmd.text).size(11.5).color(theme.text);
                    if cmd.bold {
                        rt = rt.strong();
                    }
                    ui.label(rt);
                });
            } else {
                let text = if cmd.text.is_empty() {
                    &cmd.label
                } else {
                    &cmd.text
                };
                let mut rt = RichText::new(text).size(11.5).color(if cmd.bold {
                    theme.text
                } else {
                    theme.text_2
                });
                if cmd.bold {
                    rt = rt.strong();
                }
                ui.label(rt);
            }
        }
        "space" => {
            let px = cmd.value.as_f64().unwrap_or(6.0).clamp(1.0, 64.0) as f32;
            ui.add_space(px);
        }
        "separator" => {
            ui.separator();
        }
        "help_box" => {
            let (bg, fg, icon) = match cmd.message_type.as_deref().unwrap_or("info") {
                "warning" | "Warning" => (theme.sem_warn_bg, theme.sem_warn, IconKind::Warning),
                "error" | "Error" => (theme.sem_err_bg, theme.sem_err, IconKind::Error),
                _ => (theme.panel_alt, theme.text_2, IconKind::Info),
            };
            egui::Frame::NONE
                .fill(bg)
                .stroke(Stroke::new(1.0, fg.linear_multiply(0.45)))
                .corner_radius(CornerRadius::same(5))
                .inner_margin(egui::Margin::symmetric(8, 6))
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        widgets::icon_widget(ui, 14.0, icon, fg);
                        ui.label(RichText::new(&cmd.text).size(11.0).color(theme.text));
                    });
                });
        }
        "button" => {
            let title = if cmd.text.is_empty() {
                &cmd.label
            } else {
                &cmd.text
            };
            if ui
                .add(
                    egui::Button::new(RichText::new(title).size(11.5).color(theme.text))
                        .fill(theme.elevated)
                        .stroke(Stroke::new(1.0, theme.border_strong))
                        .corner_radius(theme.small_radius()),
                )
                .clicked()
            {
                events.push(GuiEvent {
                    control_id: cmd.id.clone(),
                    kind: "click".into(),
                    value: Value::Bool(true),
                });
            }
        }
        "toggle" => {
            let mut val = cmd.value.as_bool().unwrap_or(false);
            widgets::property_row(ui, theme, &cmd.label, false, |ui| {
                if ui.checkbox(&mut val, "").changed() {
                    events.push(GuiEvent {
                        control_id: cmd.id.clone(),
                        kind: "change".into(),
                        value: Value::Bool(val),
                    });
                }
            });
        }
        "int" => {
            let mut val = cmd.value.as_i64().unwrap_or(0);
            widgets::property_row(ui, theme, &cmd.label, false, |ui| {
                if ui.add(egui::DragValue::new(&mut val).speed(1)).changed() {
                    events.push(GuiEvent {
                        control_id: cmd.id.clone(),
                        kind: "change".into(),
                        value: json!(val),
                    });
                }
            });
        }
        "float" => {
            let mut val = cmd.value.as_f64().unwrap_or(0.0) as f32;
            widgets::property_row(ui, theme, &cmd.label, false, |ui| {
                if ui.add(egui::DragValue::new(&mut val).speed(0.05)).changed() {
                    events.push(GuiEvent {
                        control_id: cmd.id.clone(),
                        kind: "change".into(),
                        value: json!(val),
                    });
                }
            });
        }
        "slider" => {
            let mut val = cmd.value.as_f64().unwrap_or(0.0) as f32;
            let min = cmd.min.unwrap_or(0.0) as f32;
            let max = cmd.max.unwrap_or(1.0).max(min as f64 + 1e-4) as f32;
            widgets::property_row(ui, theme, &cmd.label, false, |ui| {
                if ui.add(egui::Slider::new(&mut val, min..=max)).changed() {
                    events.push(GuiEvent {
                        control_id: cmd.id.clone(),
                        kind: "change".into(),
                        value: json!(val),
                    });
                }
            });
        }
        "int_slider" => {
            let mut val = cmd.value.as_i64().unwrap_or(0);
            let min = cmd.min.unwrap_or(0.0) as i64;
            let max = (cmd.max.unwrap_or(10.0) as i64).max(min + 1);
            widgets::property_row(ui, theme, &cmd.label, false, |ui| {
                if ui.add(egui::Slider::new(&mut val, min..=max)).changed() {
                    events.push(GuiEvent {
                        control_id: cmd.id.clone(),
                        kind: "change".into(),
                        value: json!(val),
                    });
                }
            });
        }
        "text" | "text_area" => {
            let mut val = cmd.value.as_str().unwrap_or("").to_string();
            let multiline = cmd.kind == "text_area";
            widgets::property_row(ui, theme, &cmd.label, false, |ui| {
                let edit = if multiline {
                    egui::TextEdit::multiline(&mut val)
                        .desired_rows(3)
                        .desired_width(f32::INFINITY)
                        .font(FontId::proportional(11.5))
                } else {
                    egui::TextEdit::singleline(&mut val)
                        .desired_width(f32::INFINITY)
                        .font(FontId::proportional(11.5))
                };
                if ui.add(edit).changed() {
                    events.push(GuiEvent {
                        control_id: cmd.id.clone(),
                        kind: "change".into(),
                        value: Value::String(val),
                    });
                }
            });
        }
        "vector2" => {
            let mut v = json_to_vec2(&cmd.value);
            widgets::property_row(ui, theme, &cmd.label, false, |ui| {
                if widgets::vec2_editor(ui, theme, &mut v, 0.05) {
                    events.push(GuiEvent {
                        control_id: cmd.id.clone(),
                        kind: "change".into(),
                        value: json!({ "x": v[0], "y": v[1] }),
                    });
                }
            });
        }
        "vector3" => {
            let mut v = json_to_vec3(&cmd.value);
            widgets::property_row(ui, theme, &cmd.label, false, |ui| {
                if widgets::vec3_editor(ui, theme, &mut v, 0.05) {
                    events.push(GuiEvent {
                        control_id: cmd.id.clone(),
                        kind: "change".into(),
                        value: json!({ "x": v[0], "y": v[1], "z": v[2] }),
                    });
                }
            });
        }
        "vector4" => {
            let mut v = json_to_vec4(&cmd.value);
            widgets::property_row(ui, theme, &cmd.label, false, |ui| {
                if widgets::vec4_editor(ui, theme, &mut v, 0.05) {
                    events.push(GuiEvent {
                        control_id: cmd.id.clone(),
                        kind: "change".into(),
                        value: json!({ "x": v[0], "y": v[1], "z": v[2], "w": v[3] }),
                    });
                }
            });
        }
        "color" => {
            let mut rgba = json_to_rgba(&cmd.value);
            widgets::property_row(ui, theme, &cmd.label, false, |ui| {
                if ui.color_edit_button_rgba_unmultiplied(&mut rgba).changed() {
                    events.push(GuiEvent {
                        control_id: cmd.id.clone(),
                        kind: "change".into(),
                        value: json!({ "r": rgba[0], "g": rgba[1], "b": rgba[2], "a": rgba[3] }),
                    });
                }
            });
        }
        "popup" | "enum_popup" => {
            let mut selected = cmd.value.as_i64().unwrap_or(0).max(0) as usize;
            let current_text = cmd
                .options
                .get(selected)
                .map(|s| s.as_str())
                .unwrap_or("<None>");
            widgets::property_row(ui, theme, &cmd.label, false, |ui| {
                egui::ComboBox::from_id_salt(format!("{id_prefix}::popup::{}", cmd.id))
                    .selected_text(current_text)
                    .width(ui.available_width().max(80.0))
                    .show_ui(ui, |ui| {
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
            });
        }
        "mask" => {
            let mut mask = cmd.value.as_i64().unwrap_or(0) as i32;
            widgets::property_row(ui, theme, &cmd.label, false, |ui| {
                let summary = if mask == 0 {
                    "Nothing".to_string()
                } else if mask == -1 {
                    "Everything".to_string()
                } else {
                    let names: Vec<&str> = cmd
                        .options
                        .iter()
                        .enumerate()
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
                egui::ComboBox::from_id_salt(format!("{id_prefix}::mask::{}", cmd.id))
                    .selected_text(summary)
                    .width(ui.available_width().max(80.0))
                    .show_ui(ui, |ui| {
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
            });
        }
        "object_field" => {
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
            widgets::property_row(ui, theme, &cmd.label, false, |ui| {
                let assigned = cmd
                    .value
                    .get("instanceId")
                    .and_then(Value::as_i64)
                    .unwrap_or(0)
                    != 0;
                let field = widgets::object_field(
                    ui,
                    theme,
                    ui.available_width(),
                    if is_missing { "Missing" } else { &display },
                    is_missing,
                    assigned,
                );
                egui::Popup::from_toggle_button_response(&field)
                    .width(280.)
                    .show(|ui| {
                        let mut choose = |ui: &mut Ui, value: Value| {
                            events.push(GuiEvent {
                                control_id: cmd.id.clone(),
                                kind: "change".into(),
                                value,
                            });
                            ui.close();
                        };
                        if ui.button("None").clicked() {
                            choose(ui, Value::Null);
                        }
                        egui::ScrollArea::vertical()
                            .max_height(240.)
                            .show(ui, |ui| {
                                for asset in assets.iter().filter(|a| {
                                    !a.is_folder
                                        && (cmd.object_type.is_empty()
                                            || cmd.object_type == "Object"
                                            || a.short_type == cmd.object_type
                                            || a.asset_type == cmd.object_type)
                                }) {
                                    if ui
                                        .add(egui::Button::new(&asset.name).truncate())
                                        .on_hover_text(&asset.path)
                                        .clicked()
                                    {
                                        choose(ui, json!({"assetPath":asset.path}));
                                    }
                                }
                            });
                    });
            });
        }
        _ => {
            if !cmd.label.is_empty() || !cmd.text.is_empty() {
                ui.label(
                    RichText::new(if cmd.text.is_empty() {
                        &cmd.label
                    } else {
                        &cmd.text
                    })
                    .size(11.0)
                    .color(theme.text_2),
                );
            }
        }
    }
}

fn json_to_vec2(v: &Value) -> [f32; 2] {
    [
        v.get("x").and_then(|x| x.as_f64()).unwrap_or(0.0) as f32,
        v.get("y").and_then(|y| y.as_f64()).unwrap_or(0.0) as f32,
    ]
}

fn json_to_vec3(v: &Value) -> [f32; 3] {
    [
        v.get("x").and_then(|x| x.as_f64()).unwrap_or(0.0) as f32,
        v.get("y").and_then(|y| y.as_f64()).unwrap_or(0.0) as f32,
        v.get("z").and_then(|z| z.as_f64()).unwrap_or(0.0) as f32,
    ]
}

fn json_to_vec4(v: &Value) -> [f32; 4] {
    [
        v.get("x").and_then(|x| x.as_f64()).unwrap_or(0.0) as f32,
        v.get("y").and_then(|y| y.as_f64()).unwrap_or(0.0) as f32,
        v.get("z").and_then(|z| z.as_f64()).unwrap_or(0.0) as f32,
        v.get("w").and_then(|w| w.as_f64()).unwrap_or(0.0) as f32,
    ]
}

fn json_to_rgba(v: &Value) -> [f32; 4] {
    [
        v.get("r").and_then(|x| x.as_f64()).unwrap_or(1.0) as f32,
        v.get("g").and_then(|x| x.as_f64()).unwrap_or(1.0) as f32,
        v.get("b").and_then(|x| x.as_f64()).unwrap_or(1.0) as f32,
        v.get("a").and_then(|x| x.as_f64()).unwrap_or(1.0) as f32,
    ]
}
