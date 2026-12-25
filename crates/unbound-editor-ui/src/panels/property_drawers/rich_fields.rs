//! Rich property drawers: HDR Color picker, LayerMask bitmask dropdown,
//! ObjectReference field (with drag-and-drop & ping), AnimationCurve, and Gradient editors.

use super::{
    drag_undo::PropTarget,
    object_picker::{
        InspectorDragPayload, ObjectPingRequest, is_drag_compatible_with_object_field,
    },
    serialized::PropPendingEdit,
    values::{
        clean_object_type_name, extract_curve_keys, extract_gradient_stops, json_to_rgba,
        layer_mask_summary,
    },
};
use crate::{
    state::SerializedProp,
    theme::Theme,
    widgets::{self, ObjectDropHighlight},
};
use egui::{Color32, RichText, Ui, vec2};
use serde_json::{Value, json};

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_color_prop(
    ui: &mut Ui,
    theme: &Theme,
    prop: &SerializedProp,
    label: &str,
    tooltip: Option<&str>,
    mixed: bool,
    overridden: bool,
    target: PropTarget<'_>,
    pending: &mut PropPendingEdit,
) {
    let rgba = json_to_rgba(&prop.value);
    let lower = prop.name.to_ascii_lowercase();
    let (show_alpha, attr_hdr) = prop.color_usage.unwrap_or((true, false));
    let is_hdr = attr_hdr
        || rgba[0] > 1.0
        || rgba[1] > 1.0
        || rgba[2] > 1.0
        || lower.contains("emission")
        || lower.contains("hdr");
    let popup_id = egui::Id::NULL.with(("color_pop", target.id_key(), &prop.property_path));
    let mut pop_open = ui.data_mut(|d| d.get_temp::<bool>(popup_id).unwrap_or(false));

    widgets::property_row_with_tooltip(ui, theme, label, tooltip, overridden, |ui| {
        let display_rgba = if show_alpha {
            rgba
        } else {
            [rgba[0], rgba[1], rgba[2], 1.0]
        };
        let swatch = widgets::color_swatch_button(ui, theme, display_rgba, is_hdr);
        if mixed {
            ui.painter().text(
                swatch.rect.center(),
                egui::Align2::CENTER_CENTER,
                "—",
                egui::FontId::proportional(12.0),
                Color32::WHITE,
            );
        }
        if swatch.clicked() {
            pop_open = !pop_open;
            ui.data_mut(|d| d.insert_temp(popup_id, pop_open));
        }
    });

    if pop_open {
        let mut open_flag = true;
        let mut edited = rgba;
        let max_rgb = edited[0].max(edited[1]).max(edited[2]);
        let mut intensity = if max_rgb > 1.0 { max_rgb.log2() } else { 0.0 };
        let scale = 2.0f32.powf(intensity).max(1e-4);
        let mut base_rgba = [
            (edited[0] / scale).clamp(0.0, 1.0),
            (edited[1] / scale).clamp(0.0, 1.0),
            (edited[2] / scale).clamp(0.0, 1.0),
            edited[3].clamp(0.0, 1.0),
        ];
        let mut changed = false;

        egui::Window::new(format!("Color — {label}"))
            .id(popup_id.with("win"))
            .open(&mut open_flag)
            .collapsible(false)
            .resizable(false)
            .show(ui.ctx(), |ui| {
                ui.set_min_width(240.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Picker").size(11.0).color(theme.text_2));
                    if ui
                        .color_edit_button_rgba_unmultiplied(&mut base_rgba)
                        .changed()
                    {
                        let mult = 2.0f32.powf(intensity);
                        edited = [
                            base_rgba[0] * mult,
                            base_rgba[1] * mult,
                            base_rgba[2] * mult,
                            if show_alpha { base_rgba[3] } else { 1.0 },
                        ];
                        changed = true;
                    }
                });
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("R").size(10.5).color(theme.sem_x));
                    changed |= ui
                        .add(
                            egui::DragValue::new(&mut edited[0])
                                .speed(0.01)
                                .range(0.0..=100.0),
                        )
                        .changed();
                    ui.label(RichText::new("G").size(10.5).color(theme.sem_y));
                    changed |= ui
                        .add(
                            egui::DragValue::new(&mut edited[1])
                                .speed(0.01)
                                .range(0.0..=100.0),
                        )
                        .changed();
                    ui.label(RichText::new("B").size(10.5).color(theme.sem_z));
                    changed |= ui
                        .add(
                            egui::DragValue::new(&mut edited[2])
                                .speed(0.01)
                                .range(0.0..=100.0),
                        )
                        .changed();
                    if show_alpha {
                        ui.label(RichText::new("A").size(10.5).color(theme.text_2));
                        changed |= ui
                            .add(
                                egui::DragValue::new(&mut edited[3])
                                    .speed(0.01)
                                    .range(0.0..=1.0),
                            )
                            .changed();
                    }
                });
                if is_hdr {
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("HDR Intensity")
                                .size(11.0)
                                .color(theme.text_2),
                        );
                        if ui
                            .add(egui::Slider::new(&mut intensity, -4.0..=10.0).max_decimals(2))
                            .changed()
                        {
                            let mult = 2.0f32.powf(intensity);
                            edited[0] = base_rgba[0] * mult;
                            edited[1] = base_rgba[1] * mult;
                            edited[2] = base_rgba[2] * mult;
                            changed = true;
                        }
                    });
                }
            });

        if !open_flag {
            ui.data_mut(|d| d.insert_temp(popup_id, false));
        }
        if changed {
            pending.commit = Some(json!({
                "r": edited[0],
                "g": edited[1],
                "b": edited[2],
                "a": if show_alpha { edited[3] } else { 1.0 },
            }));
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_layer_mask_prop(
    ui: &mut Ui,
    theme: &Theme,
    prop: &SerializedProp,
    label: &str,
    overridden: bool,
    target: PropTarget<'_>,
    available_layers: &[(i32, String)],
    pending: &mut PropPendingEdit,
) {
    let mut mask = prop.value.as_i64().unwrap_or(0) as i32;
    let summary = layer_mask_summary(mask, available_layers);
    widgets::property_row(ui, theme, label, overridden, |ui| {
        widgets::field_combo(
            ui,
            theme,
            ("prop_layermask", target.id_key(), &prop.property_path),
            summary,
        )
        .show_ui(ui, |ui| {
            if ui.selectable_label(mask == 0, "Nothing").clicked() {
                mask = 0;
                pending.commit = Some(json!(mask));
            }
            if ui.selectable_label(mask == -1, "Everything").clicked() {
                mask = -1;
                pending.commit = Some(json!(mask));
            }
            ui.separator();
            for &(idx, ref layer_name) in available_layers {
                if !(0..32).contains(&idx) {
                    continue;
                }
                let bit = 1i32 << idx;
                let mut set = (mask & bit) != 0;
                if ui
                    .checkbox(&mut set, format!("{idx}: {layer_name}"))
                    .changed()
                {
                    if set {
                        mask |= bit;
                    } else {
                        mask &= !bit;
                    }
                    pending.commit = Some(json!(mask));
                }
            }
        });
    });
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_object_reference_prop(
    ui: &mut Ui,
    theme: &Theme,
    prop: &SerializedProp,
    label: &str,
    tooltip: Option<&str>,
    mixed: bool,
    overridden: bool,
    pending: &mut PropPendingEdit,
) {
    let expected_type = clean_object_type_name(&prop.type_name);
    let is_missing = prop
        .value
        .get("missing")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
        || (prop.value.is_object()
            && prop
                .value
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .is_empty()
            && prop
                .value
                .get("instanceId")
                .and_then(|v| v.as_i64())
                .unwrap_or(0)
                != 0);
    let assigned_name = prop
        .value
        .get("name")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            prop.value
                .get("assetPath")
                .and_then(|v| v.as_str())
                .and_then(|p| p.rsplit('/').next())
        });
    let is_assigned = !prop.value.is_null() && (assigned_name.is_some() || is_missing);
    let display = if is_missing {
        format!("Missing ({expected_type})")
    } else if let Some(name) = assigned_name {
        name.to_owned()
    } else {
        format!("None ({expected_type})")
    };

    let active_drag = ui.ctx().data(|d| {
        d.get_temp::<InspectorDragPayload>(egui::Id::NULL.with("unbound_inspector_drag_payload"))
    });
    let drag_compatible = active_drag
        .as_ref()
        .map(|p| is_drag_compatible_with_object_field(p, &expected_type));
    let pointer_pos = ui.input(|i| i.pointer.hover_pos());
    let pointer_released = ui.input(|i| i.pointer.any_released());

    widgets::property_row_with_tooltip(ui, theme, label, tooltip, overridden, |ui| {
        // Predict drop rect before painting so valid/invalid highlight appears immediately on hover.
        let next_rect = egui::Rect::from_min_size(
            ui.cursor().min,
            vec2(
                ui.available_width().max(crate::theme::FIELD_HEIGHT),
                crate::theme::FIELD_HEIGHT,
            ),
        );
        let visible_rect = next_rect.intersect(ui.clip_rect());
        let pointer_over = !prop.is_read_only
            && pointer_pos.is_some_and(|p| {
                visible_rect.is_positive()
                    && visible_rect.contains(p)
                    && ui.ctx().layer_id_at(p) == Some(ui.layer_id())
            });
        let drop_hl = match (pointer_over, drag_compatible) {
            (true, Some(true)) => ObjectDropHighlight::Valid,
            (true, Some(false)) => ObjectDropHighlight::Invalid,
            _ => ObjectDropHighlight::None,
        };
        let (field, obj_res) = widgets::object_field_ex(
            ui,
            theme,
            ui.available_width(),
            &display,
            is_missing,
            is_assigned,
            mixed,
            drop_hl,
        );
        if pointer_over
            && pointer_released
            && drag_compatible == Some(true)
            && let Some(payload) = &active_drag
        {
            let drop_val = match payload {
                InspectorDragPayload::HierarchyObject { id, .. } => Value::String(id.clone()),
                InspectorDragPayload::ProjectAsset { path, .. } => Value::String(path.clone()),
                InspectorDragPayload::ProjectSubAsset {
                    object_id, path, ..
                } => Value::String(if !object_id.is_empty() {
                    object_id.clone()
                } else {
                    path.clone()
                }),
            };
            pending.commit = Some(drop_val);
            ui.ctx().data_mut(|d| {
                d.insert_temp(egui::Id::NULL.with("unbound_inspector_drop_consumed"), true);
            });
        } else if obj_res.picker_clicked || (obj_res.body_clicked && !is_assigned) {
            pending.open_picker = true;
        } else if obj_res.body_clicked && is_assigned && !mixed {
            let ping_key = egui::Id::NULL.with("unbound_inspector_ping_req");
            if let Some(asset_path) = prop
                .value
                .get("assetPath")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
            {
                ui.ctx().data_mut(|d| {
                    d.insert_temp(
                        ping_key,
                        ObjectPingRequest::AssetPath {
                            path: asset_path.to_string(),
                            name: display.clone(),
                        },
                    );
                });
            } else if let Some(inst_id) = prop.value.get("instanceId").and_then(|v| v.as_i64())
                && inst_id != 0
            {
                ui.ctx().data_mut(|d| {
                    d.insert_temp(
                        ping_key,
                        ObjectPingRequest::SceneInstance {
                            instance_id: inst_id,
                            name: display.clone(),
                        },
                    );
                });
            }
        }
        if is_assigned {
            field.on_hover_text(&expected_type).context_menu(|ui| {
                if ui.button("Clear Reference").clicked() {
                    pending.commit = Some(Value::Null);
                    ui.close();
                }
            });
        }
    });
}

pub(super) fn draw_animation_curve_prop(
    ui: &mut Ui,
    theme: &Theme,
    prop: &SerializedProp,
    label: &str,
    overridden: bool,
    target: PropTarget<'_>,
    pending: &mut PropPendingEdit,
) {
    let keys = extract_curve_keys(&prop.value);
    let pop_id = egui::Id::NULL.with(("curve_pop", target.id_key(), &prop.property_path));
    let mut pop_open = ui.data_mut(|d| d.get_temp::<bool>(pop_id).unwrap_or(false));
    widgets::property_row(ui, theme, label, overridden, |ui| {
        if widgets::curve_preview(ui, theme, &keys, 24.0)
            .on_hover_text("Click to edit AnimationCurve keyframes")
            .clicked()
        {
            pop_open = !pop_open;
            ui.data_mut(|d| d.insert_temp(pop_id, pop_open));
        }
    });
    if pop_open {
        let mut open_flag = true;
        let mut edited_keys = if keys.is_empty() {
            vec![(0.0, 0.0), (1.0, 1.0)]
        } else {
            keys
        };
        let mut changed = false;
        egui::Window::new(format!("Curve — {label}"))
            .id(pop_id.with("win"))
            .open(&mut open_flag)
            .collapsible(false)
            .resizable(false)
            .show(ui.ctx(), |ui| {
                ui.set_min_width(250.0);
                widgets::curve_preview(ui, theme, &edited_keys, 76.0);
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui.small_button("Linear").clicked() {
                        edited_keys = vec![(0.0, 0.0), (1.0, 1.0)];
                        changed = true;
                    }
                    if ui.small_button("Constant 1").clicked() {
                        edited_keys = vec![(0.0, 1.0), (1.0, 1.0)];
                        changed = true;
                    }
                    if ui.small_button("Ease").clicked() {
                        edited_keys = vec![(0.0, 0.0), (0.5, 0.5), (1.0, 1.0)];
                        changed = true;
                    }
                    if ui.small_button("+ Key").clicked() {
                        let last_t = edited_keys.last().map(|k| k.0).unwrap_or(0.0);
                        edited_keys.push((last_t + 0.5, 0.5));
                        changed = true;
                    }
                });
                ui.add_space(4.0);
                let mut remove_idx = None;
                for (i, (t, v)) in edited_keys.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!("#{i}"))
                                .size(10.5)
                                .color(theme.text_3),
                        );
                        ui.label(RichText::new("t").size(10.5).color(theme.text_2));
                        changed |= ui.add(egui::DragValue::new(t).speed(0.02)).changed();
                        ui.label(RichText::new("v").size(10.5).color(theme.text_2));
                        changed |= ui.add(egui::DragValue::new(v).speed(0.02)).changed();
                        if ui.small_button("×").clicked() {
                            remove_idx = Some(i);
                        }
                    });
                }
                if let Some(ri) = remove_idx
                    && edited_keys.len() > 1
                {
                    edited_keys.remove(ri);
                    changed = true;
                }
            });
        if !open_flag {
            ui.data_mut(|d| d.insert_temp(pop_id, false));
        }
        if changed {
            let keys_json: Vec<Value> = edited_keys
                .iter()
                .map(|&(t, v)| json!({ "time": t, "value": v }))
                .collect();
            pending.commit = Some(json!({ "keys": keys_json }));
        }
    }
}

pub(super) fn draw_gradient_prop(
    ui: &mut Ui,
    theme: &Theme,
    prop: &SerializedProp,
    label: &str,
    overridden: bool,
    target: PropTarget<'_>,
    pending: &mut PropPendingEdit,
) {
    let stops = extract_gradient_stops(&prop.value);
    let pop_id = egui::Id::NULL.with(("grad_pop", target.id_key(), &prop.property_path));
    let mut pop_open = ui.data_mut(|d| d.get_temp::<bool>(pop_id).unwrap_or(false));
    widgets::property_row(ui, theme, label, overridden, |ui| {
        if widgets::gradient_preview(ui, theme, &stops, 20.0)
            .on_hover_text("Click to edit Gradient stops")
            .clicked()
        {
            pop_open = !pop_open;
            ui.data_mut(|d| d.insert_temp(pop_id, pop_open));
        }
    });
    if pop_open {
        let mut open_flag = true;
        let mut edited_stops = if stops.is_empty() {
            vec![(0.0, [1.0, 1.0, 1.0, 1.0]), (1.0, [0.0, 0.0, 0.0, 1.0])]
        } else {
            stops
        };
        let mut changed = false;
        egui::Window::new(format!("Gradient — {label}"))
            .id(pop_id.with("win"))
            .open(&mut open_flag)
            .collapsible(false)
            .resizable(false)
            .show(ui.ctx(), |ui| {
                ui.set_min_width(250.0);
                widgets::gradient_preview(ui, theme, &edited_stops, 28.0);
                ui.add_space(6.0);
                let mut remove_idx = None;
                let stop_count = edited_stops.len();
                for (i, (t, col)) in edited_stops.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        changed |= ui.color_edit_button_rgba_unmultiplied(col).changed();
                        ui.label(RichText::new("t").size(10.5).color(theme.text_2));
                        changed |= ui
                            .add(egui::Slider::new(t, 0.0..=1.0).max_decimals(2))
                            .changed();
                        if stop_count > 2 && ui.small_button("×").clicked() {
                            remove_idx = Some(i);
                        }
                    });
                }
                if let Some(ri) = remove_idx {
                    edited_stops.remove(ri);
                    changed = true;
                }
                if edited_stops.len() < 8 && ui.small_button("+ Add Color Stop").clicked() {
                    edited_stops.push((0.5, [0.5, 0.5, 0.5, 1.0]));
                    edited_stops.sort_by(|a, b| a.0.total_cmp(&b.0));
                    changed = true;
                }
            });
        if !open_flag {
            ui.data_mut(|d| d.insert_temp(pop_id, false));
        }
        if changed {
            let color_keys: Vec<Value> = edited_stops
                .iter()
                .map(|&(t, c)| {
                    json!({
                        "time": t,
                        "color": { "r": c[0], "g": c[1], "b": c[2], "a": c[3] }
                    })
                })
                .collect();
            let alpha_keys: Vec<Value> = edited_stops
                .iter()
                .map(|&(t, c)| json!({ "time": t, "alpha": c[3] }))
                .collect();
            pending.commit = Some(json!({
                "colorKeys": color_keys,
                "alphaKeys": alpha_keys,
            }));
        }
    }
}
