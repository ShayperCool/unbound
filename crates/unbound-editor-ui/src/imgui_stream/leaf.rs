//! Flow-layout leaf widget renderers for `GuiCmd` streams (headers, labels, buttons,
//! toggles, scalars, sliders, curves, gradients, vectors, colors, popups, masks, and object fields).

use super::{
    CustomGuiTextureKey, GuiCmd, GuiEvent, GuiTextureRef,
    paint::{
        json_to_rgba, json_to_vec2, json_to_vec3, json_to_vec4, paint_min_max_slider_in_rect,
        paint_texture_in_rect, rgba_f32_to_color32,
    },
};
use crate::{
    theme::{FIELD_FONT, LABEL_FONT, Theme},
    widgets::{self, IconKind},
};
use egui::{Color32, CornerRadius, FontId, Pos2, RichText, Sense, Stroke, StrokeKind, Ui, Vec2};
use serde_json::{Value, json};
use std::collections::HashMap;

pub(super) fn render_leaf(
    ui: &mut Ui,
    theme: &Theme,
    id_prefix: &str,
    cmd: &GuiCmd,
    textures: &HashMap<CustomGuiTextureKey, egui::TextureId>,
    events: &mut Vec<GuiEvent>,
) {
    match cmd.kind.as_str() {
        "header" => {
            ui.add_space(4.0);
            ui.label(
                RichText::new(&cmd.text)
                    .size(LABEL_FONT)
                    .strong()
                    .color(theme.text),
            );
        }
        "label" => {
            if !cmd.label.is_empty() && !cmd.text.is_empty() {
                widgets::property_row(ui, theme, &cmd.label, false, |ui| {
                    let mut rt = RichText::new(&cmd.text).size(LABEL_FONT).color(theme.text);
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
                if !text.is_empty() {
                    let mut rt = RichText::new(text).size(LABEL_FONT).color(if cmd.bold {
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
        }
        "space" => {
            let px = cmd.value.as_f64().unwrap_or(6.0).clamp(1.0, 64.0) as f32;
            ui.add_space(px);
        }
        "separator" => {
            ui.separator();
        }
        "toolbar" => {
            let selected = cmd.value.as_i64().unwrap_or(0).max(0) as usize;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                for (i, opt) in cmd.options.iter().enumerate() {
                    let active = i == selected;
                    let btn = egui::Button::new(RichText::new(opt).size(11.5).color(if active {
                        theme.text
                    } else {
                        theme.text_2
                    }))
                    .fill(if active {
                        theme.selected
                    } else {
                        theme.panel_alt
                    })
                    .stroke(Stroke::new(
                        1.0,
                        if active {
                            theme.selected_strong
                        } else {
                            theme.border
                        },
                    ))
                    .corner_radius(CornerRadius::same(4));
                    if ui.add(btn).clicked() && i != selected {
                        events.push(GuiEvent {
                            control_id: cmd.id.clone(),
                            kind: "change".into(),
                            value: json!(i),
                        });
                    }
                }
            });
        }
        "toolbar_button" | "dropdown_button" => {
            let raw_title = if !cmd.text.is_empty() {
                cmd.text.as_str()
            } else if !cmd.label.is_empty() {
                cmd.label.as_str()
            } else {
                short_tooltip_label(&cmd.tooltip)
            };
            let title = if cmd.kind == "dropdown_button" && !raw_title.is_empty() {
                format!("{raw_title} v")
            } else {
                raw_title.to_string()
            };
            let resp = render_icon_or_text_button(
                ui,
                theme,
                &title,
                cmd.texture.as_ref(),
                false,
                textures,
            );
            if resp.clicked() {
                events.push(GuiEvent {
                    control_id: cmd.id.clone(),
                    kind: "click".into(),
                    value: Value::Bool(true),
                });
            }
        }
        "toolbar_toggle" => {
            let cur = cmd.value.as_bool().unwrap_or(false);
            let title = if !cmd.text.is_empty() {
                cmd.text.as_str()
            } else if !cmd.label.is_empty() {
                cmd.label.as_str()
            } else {
                short_tooltip_label(&cmd.tooltip)
            };
            let resp =
                render_icon_or_text_button(ui, theme, title, cmd.texture.as_ref(), cur, textures);
            if resp.clicked() {
                events.push(GuiEvent {
                    control_id: cmd.id.clone(),
                    kind: "change".into(),
                    value: Value::Bool(!cur),
                });
            }
        }
        "search_field" => {
            let mut val = cmd.value.as_str().unwrap_or("").to_string();
            ui.horizontal(|ui| {
                widgets::icon_widget(ui, 13.0, IconKind::Search, theme.text_3);
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut val)
                        .hint_text(if cmd.label.is_empty() {
                            "Search..."
                        } else {
                            &cmd.label
                        })
                        .desired_width(180.0)
                        .font(FontId::proportional(FIELD_FONT)),
                );
                if resp.changed() {
                    events.push(GuiEvent {
                        control_id: cmd.id.clone(),
                        kind: "change".into(),
                        value: Value::String(val.clone()),
                    });
                }
                if !val.is_empty() && ui.small_button("x").on_hover_text("Clear search").clicked() {
                    events.push(GuiEvent {
                        control_id: cmd.id.clone(),
                        kind: "change".into(),
                        value: Value::String(String::new()),
                    });
                }
            });
        }
        "texture" => {
            if let Some(tex) = cmd.texture.as_ref() {
                let avail_w = ui.available_width().max(32.0);
                let (w, h) = if let Some(r) = cmd.rect {
                    (r[2].clamp(12.0, avail_w), r[3].clamp(12.0, 480.0))
                } else {
                    let aspect = (tex.width.max(1) as f32) / (tex.height.max(1) as f32);
                    let w = (tex.width as f32).clamp(16.0, avail_w.min(480.0));
                    (w, (w / aspect).clamp(16.0, 420.0))
                };
                let (dst, _) = ui.allocate_exact_size(Vec2::new(w, h), Sense::hover());
                paint_texture_in_rect(ui.painter(), theme, dst, tex, textures);
            }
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
            let title = if !cmd.text.is_empty() {
                cmd.text.as_str()
            } else if !cmd.label.is_empty() {
                cmd.label.as_str()
            } else {
                short_tooltip_label(&cmd.tooltip)
            };
            if cmd.texture.is_some() {
                let resp = render_icon_or_text_button(
                    ui,
                    theme,
                    title,
                    cmd.texture.as_ref(),
                    false,
                    textures,
                );
                if resp.clicked() {
                    events.push(GuiEvent {
                        control_id: cmd.id.clone(),
                        kind: "click".into(),
                        value: Value::Bool(true),
                    });
                }
            } else if ui.add(widgets::action_button(theme, title)).clicked() {
                events.push(GuiEvent {
                    control_id: cmd.id.clone(),
                    kind: "click".into(),
                    value: Value::Bool(true),
                });
            }
        }
        "toggle" => {
            let mut val = cmd.value.as_bool().unwrap_or(false);
            if cmd.label.is_empty() && (!cmd.text.is_empty() || cmd.texture.is_some()) {
                let title = if !cmd.text.is_empty() {
                    cmd.text.as_str()
                } else {
                    short_tooltip_label(&cmd.tooltip)
                };
                let resp = render_icon_or_text_button(
                    ui,
                    theme,
                    title,
                    cmd.texture.as_ref(),
                    val,
                    textures,
                );
                if resp.clicked() {
                    events.push(GuiEvent {
                        control_id: cmd.id.clone(),
                        kind: "change".into(),
                        value: Value::Bool(!val),
                    });
                }
            } else {
                widgets::property_row(ui, theme, &cmd.label, false, |ui| {
                    if ui.checkbox(&mut val, &cmd.text).changed() {
                        events.push(GuiEvent {
                            control_id: cmd.id.clone(),
                            kind: "change".into(),
                            value: Value::Bool(val),
                        });
                    }
                });
            }
        }
        "int" => {
            let mut val = cmd.value.as_i64().unwrap_or(0);
            widgets::property_row(ui, theme, &cmd.label, false, |ui| {
                if widgets::scalar_drag_i64(ui, theme, &mut val, 1.).changed() {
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
                if widgets::scalar_drag_f32(ui, theme, &mut val, 0.05, 4).changed() {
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
            if cmd.label.is_empty() {
                if ui.add(egui::Slider::new(&mut val, min..=max)).changed() {
                    events.push(GuiEvent {
                        control_id: cmd.id.clone(),
                        kind: "change".into(),
                        value: json!(val),
                    });
                }
            } else {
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
        }
        "int_slider" => {
            let mut val = cmd.value.as_i64().unwrap_or(0);
            let min = cmd.min.unwrap_or(0.0) as i64;
            let max = (cmd.max.unwrap_or(10.0) as i64).max(min.saturating_add(1));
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
        "min_max_slider" => {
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
            widgets::property_row(ui, theme, &cmd.label, false, |ui| {
                let w = ui.available_width().max(64.0);
                let (rect, _) = ui.allocate_exact_size(Vec2::new(w, 18.0), Sense::hover());
                let painter = ui.painter().with_clip_rect(ui.clip_rect());
                if paint_min_max_slider_in_rect(
                    ui,
                    &painter,
                    theme,
                    id_prefix,
                    &cmd.id,
                    0,
                    rect,
                    ui.clip_rect(),
                    cmd.enabled,
                    &mut lo_v,
                    &mut hi_v,
                    min_lim,
                    max_lim,
                ) {
                    events.push(GuiEvent {
                        control_id: cmd.id.clone(),
                        kind: "change".into(),
                        value: json!({ "x": lo_v, "y": hi_v }),
                    });
                }
            });
        }
        "curve" => {
            widgets::property_row(ui, theme, &cmd.label, false, |ui| {
                let w = ui.available_width().max(64.0);
                let (rect, _) = ui.allocate_exact_size(Vec2::new(w, 18.0), Sense::hover());
                let painter = ui.painter();
                painter.rect_filled(rect, CornerRadius::same(2), theme.input);
                painter.rect_stroke(
                    rect,
                    CornerRadius::same(2),
                    Stroke::new(1.0, theme.border),
                    StrokeKind::Inside,
                );
                if cmd.points.len() >= 2 {
                    let col = cmd
                        .color
                        .map(rgba_f32_to_color32)
                        .unwrap_or(Color32::from_rgb(90, 220, 120));
                    let inner = rect.shrink(1.5);
                    let pts: Vec<Pos2> = cmd
                        .points
                        .iter()
                        .filter(|p| p[0].is_finite() && p[1].is_finite())
                        .map(|p| {
                            Pos2::new(
                                inner.min.x + p[0].clamp(0.0, 1.0) * inner.width(),
                                inner.max.y - p[1].clamp(0.0, 1.0) * inner.height(),
                            )
                        })
                        .collect();
                    if pts.len() >= 2 {
                        painter.add(egui::Shape::line(pts, Stroke::new(1.5, col)));
                    }
                }
            });
        }
        "gradient" => {
            widgets::property_row(ui, theme, &cmd.label, false, |ui| {
                let w = ui.available_width().max(64.0);
                let (rect, _) = ui.allocate_exact_size(Vec2::new(w, 18.0), Sense::hover());
                let painter = ui.painter();
                let inner = rect.shrink(1.0);
                if let Some(stops) = cmd.value.as_array()
                    && stops.len() >= 2
                {
                    let mut mesh = egui::Mesh::default();
                    for (si, stop) in stops.iter().enumerate() {
                        let t = stop
                            .get("t")
                            .and_then(Value::as_f64)
                            .filter(|v| v.is_finite())
                            .unwrap_or(0.0)
                            .clamp(0.0, 1.0) as f32;
                        let x = inner.min.x + t * inner.width();
                        let col = rgba_f32_to_color32(json_to_rgba(stop));
                        mesh.vertices.push(egui::epaint::Vertex {
                            pos: Pos2::new(x, inner.min.y),
                            uv: egui::epaint::WHITE_UV,
                            color: col,
                        });
                        mesh.vertices.push(egui::epaint::Vertex {
                            pos: Pos2::new(x, inner.max.y),
                            uv: egui::epaint::WHITE_UV,
                            color: col,
                        });
                        if si > 0 {
                            let b = ((si - 1) * 2) as u32;
                            mesh.indices
                                .extend_from_slice(&[b, b + 2, b + 1, b + 1, b + 2, b + 3]);
                        }
                    }
                    painter.add(egui::Shape::mesh(mesh));
                } else {
                    painter.rect_filled(inner, CornerRadius::same(2), theme.input);
                }
                painter.rect_stroke(
                    rect,
                    CornerRadius::same(2),
                    Stroke::new(1.0, theme.border),
                    StrokeKind::Inside,
                );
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
                        .font(FontId::proportional(FIELD_FONT))
                } else {
                    widgets::field_edit(&mut val)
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
            if cmd.label.is_empty() {
                widgets::field_combo(ui, theme, (id_prefix, "popup", &cmd.id), current_text)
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
            } else {
                widgets::property_row(ui, theme, &cmd.label, false, |ui| {
                    widgets::field_combo(ui, theme, (id_prefix, "popup", &cmd.id), current_text)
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
                widgets::field_combo(ui, theme, (id_prefix, "mask", &cmd.id), summary).show_ui(
                    ui,
                    |ui| {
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
                    },
                );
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
                if field.clicked() {
                    events.push(GuiEvent {
                        control_id: cmd.id.clone(),
                        kind: "pick".into(),
                        value: json!(cmd.object_type),
                    });
                }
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

fn render_icon_or_text_button(
    ui: &mut Ui,
    theme: &Theme,
    title: &str,
    tex: Option<&GuiTextureRef>,
    active: bool,
    textures: &HashMap<CustomGuiTextureKey, egui::TextureId>,
) -> egui::Response {
    let resolved_tex = tex.and_then(|t| {
        textures
            .get(&t.key())
            .or_else(|| textures.get(&(t.handle, 0, t.mip_level)))
            .copied()
    });
    let fill = if active { theme.selected } else { theme.panel };
    let stroke = Stroke::new(
        1.0,
        if active {
            theme.selected_strong
        } else {
            theme.border
        },
    );
    if let Some(egui_id) = resolved_tex {
        let img = egui::Image::new(egui::load::SizedTexture::new(egui_id, Vec2::splat(14.0)));
        if title.is_empty() {
            ui.add(
                egui::Button::image(img)
                    .fill(fill)
                    .stroke(stroke)
                    .corner_radius(CornerRadius::same(3)),
            )
        } else {
            ui.add(
                egui::Button::image_and_text(
                    img,
                    RichText::new(title).size(11.0).color(theme.text),
                )
                .fill(fill)
                .stroke(stroke)
                .corner_radius(CornerRadius::same(3)),
            )
        }
    } else {
        let label = if title.is_empty() { "•" } else { title };
        ui.add(
            egui::Button::new(RichText::new(label).size(11.0).color(theme.text))
                .fill(fill)
                .stroke(stroke)
                .corner_radius(CornerRadius::same(3)),
        )
    }
}

fn short_tooltip_label(tooltip: &str) -> &str {
    let trimmed = tooltip.trim();
    if trimmed.is_empty() {
        return "";
    }
    let first = trimmed.split(['\n', '(']).next().unwrap_or(trimmed).trim();
    if first.len() <= 18 {
        first
    } else {
        first.split_whitespace().next().unwrap_or("")
    }
}
