//! Positioned interactive basic & scalar controls inside a canvas (`button`, `toggle`,
//! `foldout`, `text`/`text_area`/`search_field`, numeric fields, and `slider`/`int_slider`).

use super::{
    CustomGuiTextureKey, GuiCmd, GuiEvent,
    canvas::CanvasFrameState,
    paint::{
        brighten_color32, corner_radii_to_egui, effective_font_size, finite_rect,
        normalize_ui_glyphs, paint_borders, paint_positioned_field_label, paint_texture_in_rect,
        rgba_f32_to_color32,
    },
};
use crate::theme::{FIELD_FONT, Theme};
use egui::{Color32, CornerRadius, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2};
use serde_json::{Value, json};
use std::collections::HashMap;

#[allow(clippy::too_many_arguments)]
pub(super) fn render_canvas_button(
    ui: &mut Ui,
    painter: &egui::Painter,
    theme: &Theme,
    id_prefix: &str,
    cmd: &GuiCmd,
    cmd_idx: usize,
    origin: Pos2,
    current_clip: Rect,
    textures: &HashMap<CustomGuiTextureKey, egui::TextureId>,
    state: &mut CanvasFrameState,
    events: &mut Vec<GuiEvent>,
) {
    if let Some(dst) = cmd.rect.and_then(|r| finite_rect(origin, r, 14.0, 14.0)) {
        if dst.intersects(current_clip) {
            let title = if cmd.text.is_empty() {
                &cmd.label
            } else {
                &cmd.text
            };
            let id = ui.make_persistent_id((id_prefix, "cbtn", &cmd.id, cmd_idx));
            let sense = if cmd.enabled {
                Sense::click()
            } else {
                Sense::hover()
            };
            let resp = ui.interact(dst.intersect(current_clip), id, sense);
            let radius = corner_radii_to_egui(cmd.corner_radii, false);
            let base_fill = cmd
                .color
                .map(rgba_f32_to_color32)
                .filter(|c| c.a() > 0)
                .unwrap_or(theme.panel_alt);
            let fill = if cmd.enabled && resp.hovered() {
                brighten_color32(base_fill, 14)
            } else {
                base_fill
            };
            painter.rect_filled(dst, radius, fill);
            if cmd.border_widths.is_some() || cmd.stroke_color.is_some() {
                paint_borders(painter, dst, radius, cmd);
            } else {
                painter.rect_stroke(
                    dst,
                    radius,
                    Stroke::new(1.0, theme.border),
                    StrokeKind::Inside,
                );
            }
            if let Some(tex) = cmd.texture.as_ref() {
                let icon_sz = (dst.height() - 4.0).clamp(10.0, 16.0);
                let icon_rect = Rect::from_center_size(
                    if title.is_empty() {
                        dst.center()
                    } else {
                        Pos2::new(dst.min.x + icon_sz * 0.5 + 5.0, dst.center().y)
                    },
                    Vec2::splat(icon_sz),
                );
                paint_texture_in_rect(painter, theme, icon_rect, tex, textures);
            }
            if !title.is_empty() {
                let norm = normalize_ui_glyphs(title);
                let label_str: std::borrow::Cow<'_, str> = if cmd.kind == "dropdown_button" {
                    std::borrow::Cow::Owned(format!("{norm} v"))
                } else {
                    norm
                };
                let fsize = effective_font_size(cmd.font_size, 11.5);
                let text_col = if cmd.enabled {
                    theme.text
                } else {
                    theme.text_3
                };
                let clipped = ui.painter().with_clip_rect(dst.intersect(current_clip));
                clipped.text(
                    dst.center(),
                    egui::Align2::CENTER_CENTER,
                    label_str.as_ref(),
                    FontId::proportional(fsize),
                    text_col,
                );
            }
            if resp.hovered() || resp.is_pointer_button_down_on() || resp.clicked() {
                state.widget_consumed_pointer = true;
            }
            if cmd.enabled && resp.clicked() {
                events.push(GuiEvent {
                    control_id: cmd.id.clone(),
                    kind: "click".into(),
                    value: Value::Bool(true),
                });
            }
            if !cmd.tooltip.is_empty() {
                resp.on_hover_text(&cmd.tooltip);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn render_canvas_toggle(
    ui: &mut Ui,
    painter: &egui::Painter,
    theme: &Theme,
    id_prefix: &str,
    cmd: &GuiCmd,
    cmd_idx: usize,
    origin: Pos2,
    current_clip: Rect,
    textures: &HashMap<CustomGuiTextureKey, egui::TextureId>,
    state: &mut CanvasFrameState,
    events: &mut Vec<GuiEvent>,
) {
    if let Some(dst) = cmd.rect.and_then(|r| finite_rect(origin, r, 14.0, 14.0)) {
        if dst.intersects(current_clip) {
            let cur = cmd.value.as_bool().unwrap_or(false);
            let id = ui.make_persistent_id((id_prefix, "ctog", &cmd.id, cmd_idx));
            let sense = if cmd.enabled {
                Sense::click()
            } else {
                Sense::hover()
            };
            let resp = ui.interact(dst.intersect(current_clip), id, sense);
            if cmd.kind == "toggle" && cmd.texture.is_none() {
                // Standard checkbox toggle (with optional left prefix label and/or right text)
                let clipped = ui.painter().with_clip_rect(dst.intersect(current_clip));
                let box_sz = 14.0f32.min(dst.height() - 2.0).max(10.0);
                let box_x = if !cmd.label.is_empty() {
                    let label_w = if dst.width() < 120.0 {
                        (dst.width() * 0.42).clamp(28.0, 64.0)
                    } else {
                        (dst.width() * 0.42).clamp(52.0, 180.0)
                    };
                    let label_rect = Rect::from_min_size(
                        dst.min,
                        Vec2::new((label_w - 4.0).max(0.0), dst.height()),
                    );
                    let lbl_clip = ui
                        .painter()
                        .with_clip_rect(label_rect.intersect(current_clip));
                    lbl_clip.text(
                        Pos2::new(label_rect.min.x + 2.0, dst.center().y),
                        egui::Align2::LEFT_CENTER,
                        &cmd.label,
                        FontId::proportional(effective_font_size(cmd.font_size, 11.5)),
                        if cmd.enabled {
                            theme.text
                        } else {
                            theme.text_3
                        },
                    );
                    dst.min.x + label_w + 4.0
                } else {
                    dst.min.x + 1.0
                };
                let box_rect = Rect::from_min_size(
                    Pos2::new(box_x, dst.center().y - box_sz * 0.5),
                    Vec2::splat(box_sz),
                );
                let box_fill = if cur {
                    theme.selected_strong
                } else if cmd.enabled && resp.hovered() {
                    theme.hover
                } else {
                    theme.input
                };
                painter.rect_filled(box_rect, CornerRadius::same(2), box_fill);
                painter.rect_stroke(
                    box_rect,
                    CornerRadius::same(2),
                    Stroke::new(
                        1.0,
                        if cur {
                            theme.selected_strong
                        } else {
                            theme.border
                        },
                    ),
                    StrokeKind::Inside,
                );
                if cur {
                    let p0 = Pos2::new(box_rect.min.x + 3.0, box_rect.center().y);
                    let p1 = Pos2::new(box_rect.center().x - 1.0, box_rect.max.y - 3.0);
                    let p2 = Pos2::new(box_rect.max.x - 3.0, box_rect.min.y + 3.0);
                    painter.line_segment([p0, p1], Stroke::new(1.8, Color32::WHITE));
                    painter.line_segment([p1, p2], Stroke::new(1.8, Color32::WHITE));
                }
                if !cmd.text.is_empty() {
                    clipped.text(
                        Pos2::new(box_rect.max.x + 5.0, dst.center().y),
                        egui::Align2::LEFT_CENTER,
                        &cmd.text,
                        FontId::proportional(effective_font_size(cmd.font_size, 11.5)),
                        if cmd.enabled {
                            theme.text
                        } else {
                            theme.text_3
                        },
                    );
                }
            } else {
                let radius = corner_radii_to_egui(cmd.corner_radii, false);
                let fill = if cur {
                    theme.selected
                } else if cmd.enabled && resp.hovered() {
                    theme.hover
                } else {
                    cmd.color
                        .map(rgba_f32_to_color32)
                        .filter(|c| c.a() > 0)
                        .unwrap_or(theme.panel_alt)
                };
                painter.rect_filled(dst, radius, fill);
                painter.rect_stroke(
                    dst,
                    radius,
                    Stroke::new(
                        1.0,
                        if cur {
                            theme.selected_strong
                        } else {
                            theme.border
                        },
                    ),
                    StrokeKind::Inside,
                );
                if let Some(tex) = cmd.texture.as_ref() {
                    let icon_sz = (dst.height() - 4.0).clamp(10.0, 16.0);
                    let icon_rect = Rect::from_center_size(dst.center(), Vec2::splat(icon_sz));
                    paint_texture_in_rect(painter, theme, icon_rect, tex, textures);
                } else {
                    let label = if !cmd.text.is_empty() {
                        &cmd.text
                    } else if !cmd.label.is_empty() {
                        &cmd.label
                    } else {
                        ""
                    };
                    if !label.is_empty() {
                        painter.text(
                            dst.center(),
                            egui::Align2::CENTER_CENTER,
                            label,
                            FontId::proportional(effective_font_size(cmd.font_size, 11.0)),
                            theme.text,
                        );
                    } else if cur {
                        let c = dst.center();
                        let p0 = Pos2::new(c.x - 4.0, c.y);
                        let p1 = Pos2::new(c.x - 1.0, c.y + 3.0);
                        let p2 = Pos2::new(c.x + 4.5, c.y - 3.5);
                        painter.line_segment([p0, p1], Stroke::new(1.6, theme.text));
                        painter.line_segment([p1, p2], Stroke::new(1.6, theme.text));
                    }
                }
            }
            if resp.hovered() || resp.is_pointer_button_down_on() || resp.clicked() {
                state.widget_consumed_pointer = true;
            }
            if cmd.enabled && resp.clicked() {
                events.push(GuiEvent {
                    control_id: cmd.id.clone(),
                    kind: "change".into(),
                    value: Value::Bool(!cur),
                });
            }
            if !cmd.tooltip.is_empty() {
                resp.on_hover_text(&cmd.tooltip);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn render_canvas_foldout(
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
    if let Some(dst) = cmd.rect.and_then(|r| finite_rect(origin, r, 20.0, 16.0)) {
        if dst.intersects(current_clip) {
            let open = cmd.value.as_bool().unwrap_or(true);
            let id = ui.make_persistent_id((id_prefix, "cfold", &cmd.id, cmd_idx));
            let resp = ui.interact(
                dst.intersect(current_clip),
                id,
                if cmd.enabled {
                    Sense::click()
                } else {
                    Sense::hover()
                },
            );
            if resp.hovered() && cmd.enabled {
                painter.rect_filled(dst, CornerRadius::same(2), theme.hover);
            }
            let clipped = ui.painter().with_clip_rect(dst.intersect(current_clip));
            let chev_col = if cmd.enabled {
                theme.text_2
            } else {
                theme.text_3
            };
            let cx = dst.min.x + 7.0;
            let cy = dst.center().y;
            let tri = if open {
                vec![
                    Pos2::new(cx - 3.5, cy - 2.0),
                    Pos2::new(cx + 3.5, cy - 2.0),
                    Pos2::new(cx, cy + 3.0),
                ]
            } else {
                vec![
                    Pos2::new(cx - 2.0, cy - 3.5),
                    Pos2::new(cx + 3.0, cy),
                    Pos2::new(cx - 2.0, cy + 3.5),
                ]
            };
            clipped.add(egui::Shape::convex_polygon(tri, chev_col, Stroke::NONE));
            clipped.text(
                Pos2::new(dst.min.x + 15.0, dst.center().y),
                egui::Align2::LEFT_CENTER,
                &cmd.label,
                FontId::proportional(effective_font_size(cmd.font_size, 12.0)),
                if cmd.enabled {
                    theme.text
                } else {
                    theme.text_3
                },
            );
            if resp.hovered() || resp.is_pointer_button_down_on() || resp.clicked() {
                state.widget_consumed_pointer = true;
            }
            if cmd.enabled && resp.clicked() {
                events.push(GuiEvent {
                    control_id: cmd.id.clone(),
                    kind: "change".into(),
                    value: Value::Bool(!open),
                });
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn render_canvas_text(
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
    if let Some(dst) = cmd.rect.and_then(|r| finite_rect(origin, r, 24.0, 18.0)) {
        if dst.intersects(current_clip) {
            let mut val = cmd.value.as_str().unwrap_or("").to_string();
            let is_search = cmd.kind == "search_field";
            let multiline = cmd.kind == "text_area";
            let input_rect = paint_positioned_field_label(
                painter,
                theme,
                dst,
                current_clip,
                if is_search { "" } else { &cmd.label },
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
            let hint = if is_search {
                if cmd.label.is_empty() {
                    "Search..."
                } else {
                    &cmd.label
                }
            } else {
                ""
            };
            let edit = if multiline {
                egui::TextEdit::multiline(&mut val)
                    .id_salt((id_prefix, "ctxt", &cmd.id, cmd_idx))
                    .desired_width(input_rect.width().max(16.0))
                    .font(FontId::proportional(effective_font_size(
                        cmd.font_size,
                        FIELD_FONT,
                    )))
            } else {
                egui::TextEdit::singleline(&mut val)
                    .id_salt((id_prefix, "ctxt", &cmd.id, cmd_idx))
                    .hint_text(hint)
                    .desired_width(input_rect.width().max(16.0))
                    .font(FontId::proportional(effective_font_size(
                        cmd.font_size,
                        FIELD_FONT,
                    )))
            };
            if let Some(tint) = cmd.color {
                child.visuals_mut().extreme_bg_color = rgba_f32_to_color32(tint);
            }
            let resp = child.add_sized(input_rect.size(), edit);
            if resp.has_focus() {
                state.text_widget_focused = true;
            }
            if resp.hovered()
                || resp.is_pointer_button_down_on()
                || resp.has_focus()
                || resp.clicked()
            {
                state.widget_consumed_pointer = true;
            }
            if resp.changed() {
                events.push(GuiEvent {
                    control_id: cmd.id.clone(),
                    kind: "change".into(),
                    value: Value::String(val),
                });
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn render_canvas_numeric(
    ui: &mut Ui,
    painter: &egui::Painter,
    theme: &Theme,
    cmd: &GuiCmd,
    origin: Pos2,
    current_clip: Rect,
    state: &mut CanvasFrameState,
    events: &mut Vec<GuiEvent>,
) {
    if let Some(dst) = cmd.rect.and_then(|r| finite_rect(origin, r, 28.0, 18.0)) {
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
            if let Some(tint) = cmd.color {
                let c = rgba_f32_to_color32(tint);
                child.visuals_mut().widgets.inactive.weak_bg_fill = c;
                child.visuals_mut().widgets.hovered.weak_bg_fill = c;
                child.visuals_mut().extreme_bg_color = c;
            }
            let resp = if cmd.kind == "int" || cmd.kind == "long" {
                let mut v = cmd.value.as_i64().unwrap_or(0);
                let r = child.add_sized(input_rect.size(), egui::DragValue::new(&mut v).speed(1.0));
                if r.changed() {
                    events.push(GuiEvent {
                        control_id: cmd.id.clone(),
                        kind: "change".into(),
                        value: json!(v),
                    });
                }
                r
            } else {
                let mut v = cmd.value.as_f64().unwrap_or(0.0);
                let r =
                    child.add_sized(input_rect.size(), egui::DragValue::new(&mut v).speed(0.05));
                if r.changed() {
                    events.push(GuiEvent {
                        control_id: cmd.id.clone(),
                        kind: "change".into(),
                        value: json!(v),
                    });
                }
                r
            };
            if resp.has_focus() {
                state.text_widget_focused = true;
            }
            if resp.hovered()
                || resp.is_pointer_button_down_on()
                || resp.has_focus()
                || resp.clicked()
                || resp.dragged()
            {
                state.widget_consumed_pointer = true;
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn render_canvas_slider(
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
            let value_w = 42.0f32.min(input_rect.width() * 0.35);
            let track_area = Rect::from_min_max(
                input_rect.min,
                Pos2::new(
                    (input_rect.max.x - value_w - 4.0).max(input_rect.min.x + 16.0),
                    input_rect.max.y,
                ),
            );
            let val_rect = Rect::from_min_max(
                Pos2::new(track_area.max.x + 4.0, input_rect.min.y),
                input_rect.max,
            );
            let id = ui.make_persistent_id((id_prefix, "csld", &cmd.id, cmd_idx));
            let resp = ui.interact(
                track_area.intersect(current_clip),
                id,
                if cmd.enabled {
                    Sense::click_and_drag()
                } else {
                    Sense::hover()
                },
            );
            let (mut t, value_text) = if cmd.kind == "int_slider" {
                let val = cmd.value.as_i64().unwrap_or(0);
                let min_f = cmd.min.filter(|v| v.is_finite()).unwrap_or(0.0);
                let max_f = cmd.max.filter(|v| v.is_finite()).unwrap_or(100.0);
                let min = min_f.clamp(i64::MIN as f64, i64::MAX as f64) as i64;
                let max = (max_f.clamp(i64::MIN as f64, i64::MAX as f64) as i64)
                    .max(min.saturating_add(1));
                let span = (max as f64 - min as f64).max(1.0);
                let frac = ((val as f64 - min as f64) / span).clamp(0.0, 1.0) as f32;
                (frac, val.to_string())
            } else {
                let min = cmd
                    .min
                    .filter(|v| v.is_finite())
                    .map(|v| v as f32)
                    .filter(|v| v.is_finite())
                    .unwrap_or(0.0);
                let max = cmd
                    .max
                    .filter(|v| v.is_finite())
                    .map(|v| v as f32)
                    .filter(|v| v.is_finite())
                    .unwrap_or(1.0)
                    .max(min + 1e-4);
                let val = cmd
                    .value
                    .as_f64()
                    .filter(|v| v.is_finite())
                    .map(|v| v as f32)
                    .filter(|v| v.is_finite())
                    .unwrap_or(min);
                let span = (max - min).max(1e-4);
                let frac = ((val - min) / span).clamp(0.0, 1.0);
                let frac = if frac.is_finite() { frac } else { 0.0 };
                (frac, format!("{val:.2}"))
            };
            if cmd.enabled
                && (resp.clicked() || resp.dragged())
                && let Some(pos) = resp.interact_pointer_pos()
                && track_area.width() > 4.0
            {
                state.widget_consumed_pointer = true;
                t = ((pos.x - track_area.min.x) / track_area.width()).clamp(0.0, 1.0);
                if cmd.kind == "int_slider" {
                    let min_f = cmd.min.filter(|v| v.is_finite()).unwrap_or(0.0);
                    let max_f = cmd.max.filter(|v| v.is_finite()).unwrap_or(100.0);
                    let min = min_f.clamp(i64::MIN as f64, i64::MAX as f64) as i64;
                    let max = (max_f.clamp(i64::MIN as f64, i64::MAX as f64) as i64)
                        .max(min.saturating_add(1));
                    let span = (max as f64 - min as f64).max(1.0);
                    let next = (min as f64 + span * (t as f64))
                        .round()
                        .clamp(min as f64, max as f64) as i64;
                    events.push(GuiEvent {
                        control_id: cmd.id.clone(),
                        kind: "change".into(),
                        value: json!(next),
                    });
                } else {
                    let min = cmd
                        .min
                        .filter(|v| v.is_finite())
                        .map(|v| v as f32)
                        .filter(|v| v.is_finite())
                        .unwrap_or(0.0);
                    let max = cmd
                        .max
                        .filter(|v| v.is_finite())
                        .map(|v| v as f32)
                        .filter(|v| v.is_finite())
                        .unwrap_or(1.0)
                        .max(min + 1e-4);
                    let next = min + (max - min) * t;
                    events.push(GuiEvent {
                        control_id: cmd.id.clone(),
                        kind: "change".into(),
                        value: json!(next),
                    });
                }
            } else if resp.hovered() || resp.is_pointer_button_down_on() {
                state.widget_consumed_pointer = true;
            }
            let rail_h = 4.0;
            let rail = Rect::from_min_size(
                Pos2::new(track_area.min.x + 4.0, track_area.center().y - rail_h * 0.5),
                Vec2::new((track_area.width() - 8.0).max(4.0), rail_h),
            );
            painter.rect_filled(rail, CornerRadius::same(2), theme.input);
            painter.rect_stroke(
                rail,
                CornerRadius::same(2),
                Stroke::new(1.0, theme.border),
                StrokeKind::Inside,
            );
            let fill_w = rail.width() * t;
            if fill_w > 0.5 {
                let fill_rail = Rect::from_min_size(rail.min, Vec2::new(fill_w, rail_h));
                painter.rect_filled(fill_rail, CornerRadius::same(2), theme.selected_strong);
            }
            let knob = Pos2::new(rail.min.x + fill_w, rail.center().y);
            painter.circle_filled(
                knob,
                5.0,
                if resp.hovered() || resp.dragged() {
                    theme.text
                } else {
                    theme.text_2
                },
            );
            painter.circle_stroke(knob, 5.0, Stroke::new(1.0, theme.border));
            painter.rect_filled(val_rect, CornerRadius::same(2), theme.input);
            painter.rect_stroke(
                val_rect,
                CornerRadius::same(2),
                Stroke::new(1.0, theme.border),
                StrokeKind::Inside,
            );
            painter.text(
                val_rect.center(),
                egui::Align2::CENTER_CENTER,
                value_text,
                FontId::proportional(effective_font_size(cmd.font_size, 11.0)),
                if cmd.enabled {
                    theme.text
                } else {
                    theme.text_3
                },
            );
        }
    }
}
