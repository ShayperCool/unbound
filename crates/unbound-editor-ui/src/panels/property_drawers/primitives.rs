//! Primitive, string, enum, vector, rect, and bounds property drawers.

use super::{
    drag_undo::PropTarget,
    serialized::PropPendingEdit,
    values::{
        enum_options_for_prop, enum_values_for_prop, flags_enum_summary, is_unit_range_prop_name,
        json_to_ivec2, json_to_ivec3, json_to_rect, json_to_vec2, json_to_vec3, json_to_vec4,
    },
};
use crate::{
    state::SerializedProp,
    theme::Theme,
    widgets::{self, DragChange},
};
use egui::{RichText, Ui};
use serde_json::{Value, json};

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_integer_prop(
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
    let server_val = prop.value.as_i64().unwrap_or(0);
    let delayed_id =
        egui::Id::NULL.with(("prop_delayed_i64", target.id_key(), &prop.property_path));
    let mut v = if prop.is_delayed {
        ui.data_mut(|d| d.get_temp::<i64>(delayed_id))
            .unwrap_or(server_val)
    } else {
        server_val
    };
    if matches!(
        target,
        PropTarget::Component {
            comp_type: "UnityEngine.CapsuleCollider",
            ..
        }
    ) && prop.property_path == "m_Direction"
        && (0..=2).contains(&v)
    {
        const AXES: [&str; 3] = ["X-Axis", "Y-Axis", "Z-Axis"];
        widgets::property_row_with_tooltip(ui, theme, label, tooltip, overridden, |ui| {
            let selected_txt = if mixed { "—" } else { AXES[v as usize] };
            widgets::field_combo(ui, theme, ("capsule_axis", target.id_key()), selected_txt)
                .show_ui(ui, |ui| {
                    for (i, axis) in AXES.iter().enumerate() {
                        if ui.selectable_value(&mut v, i as i64, *axis).changed() {
                            pending.commit = Some(json!(v));
                        }
                    }
                });
        });
    } else {
        let min_clamp = prop.min_value.map(|m| m.ceil() as i64);
        let range_attr = prop
            .range
            .map(|(lo, hi)| (lo.round() as i64, hi.round() as i64));
        let mut value_has_focus = false;
        let mut value_lost_focus = false;
        let change = widgets::property_row_scrub_i64(
            ui,
            theme,
            label,
            tooltip,
            overridden,
            &mut v,
            1.0,
            |ui, val| {
                let resp = if let Some((lo, hi)) = range_attr {
                    let val_w = ui.available_width().max(60.0);
                    ui.spacing_mut().slider_width = (val_w - 58.0).max(36.0);
                    ui.add(egui::Slider::new(val, lo..=hi.max(lo)))
                } else {
                    widgets::scalar_drag_i64_mixed(ui, theme, val, 1.0, mixed)
                };
                value_has_focus = resp.has_focus();
                value_lost_focus = resp.lost_focus();
                DragChange::from_response(&resp)
            },
        );
        if let Some((lo, hi)) = range_attr {
            v = v.clamp(lo, hi.max(lo));
        }
        if let Some(mn) = min_clamp {
            v = v.max(mn);
        }
        if prop.is_delayed {
            let enter = value_has_focus && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if change.stopped || value_lost_focus || enter {
                ui.data_mut(|d| d.remove::<i64>(delayed_id));
                if mixed || v != server_val {
                    pending.commit = Some(json!(v));
                }
            } else if change.changed || change.dragging || value_has_focus {
                ui.data_mut(|d| d.insert_temp(delayed_id, v));
            } else {
                ui.data_mut(|d| d.remove::<i64>(delayed_id));
            }
        } else if change.changed || change.stopped {
            pending.drag = Some((json!(v), change));
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_float_prop(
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
    let server_val = prop.value.as_f64().unwrap_or(0.0) as f32;
    let delayed_id =
        egui::Id::NULL.with(("prop_delayed_f32", target.id_key(), &prop.property_path));
    let mut v = if prop.is_delayed {
        ui.data_mut(|d| d.get_temp::<f32>(delayed_id))
            .unwrap_or(server_val)
    } else {
        server_val
    };
    let range_attr = prop.range;
    let min_clamp = prop.min_value;
    let use_unit_slider =
        range_attr.is_none() && is_unit_range_prop_name(&prop.name) && (-0.01..=1.01).contains(&v);
    let mut value_has_focus = false;
    let mut value_lost_focus = false;
    let change = widgets::property_row_scrub_f32(
        ui,
        theme,
        label,
        tooltip,
        overridden,
        &mut v,
        0.05,
        |ui, val| {
            let resp = if let Some((lo, hi)) = range_attr {
                let val_w = ui.available_width().max(60.0);
                ui.spacing_mut().slider_width = (val_w - 58.0).max(36.0);
                ui.add(egui::Slider::new(val, lo..=hi.max(lo)).max_decimals(3))
            } else if use_unit_slider {
                let val_w = ui.available_width().max(60.0);
                ui.spacing_mut().slider_width = (val_w - 58.0).max(36.0);
                ui.add(egui::Slider::new(val, 0.0..=1.0).max_decimals(3))
            } else {
                widgets::scalar_drag_f32_mixed(ui, theme, val, 0.05, 4, mixed)
            };
            value_has_focus = resp.has_focus();
            value_lost_focus = resp.lost_focus();
            DragChange::from_response(&resp)
        },
    );
    if let Some((lo, hi)) = range_attr {
        v = v.clamp(lo, hi.max(lo));
    }
    if let Some(mn) = min_clamp {
        v = v.max(mn);
    }
    if prop.is_delayed {
        let enter = value_has_focus && ui.input(|i| i.key_pressed(egui::Key::Enter));
        if change.stopped || value_lost_focus || enter {
            ui.data_mut(|d| d.remove::<f32>(delayed_id));
            if mixed || v.to_bits() != server_val.to_bits() {
                pending.commit = Some(json!(v));
            }
        } else if change.changed || change.dragging || value_has_focus {
            ui.data_mut(|d| d.insert_temp(delayed_id, v));
        } else {
            ui.data_mut(|d| d.remove::<f32>(delayed_id));
        }
    } else if change.changed || change.stopped {
        pending.drag = Some((json!(v), change));
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_boolean_prop(
    ui: &mut Ui,
    theme: &Theme,
    prop: &SerializedProp,
    label: &str,
    tooltip: Option<&str>,
    mixed: bool,
    overridden: bool,
    pending: &mut PropPendingEdit,
) {
    let mut v = prop.value.as_bool().unwrap_or(false);
    widgets::property_row_with_tooltip(ui, theme, label, tooltip, overridden, |ui| {
        if widgets::checkbox_mixed(ui, theme, &mut v, mixed, "")
            .on_hover_text(tooltip.unwrap_or(label))
            .changed()
        {
            pending.commit = Some(Value::Bool(v));
        }
    });
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_string_prop(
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
    let server_val = prop.value.as_str().unwrap_or("");
    let edit_id = egui::Id::NULL.with(("prop_str", target.id_key(), &prop.property_path));
    let mut buf: String = ui
        .data_mut(|d| d.get_temp::<String>(edit_id))
        .unwrap_or_else(|| {
            if mixed {
                String::new()
            } else {
                server_val.to_string()
            }
        });
    let mut has_focus = false;
    let mut committed = false;

    if let Some((min_lines, max_lines)) = prop.text_area {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 3.0;
            ui.label(
                RichText::new(label)
                    .size(crate::theme::LABEL_FONT)
                    .color(if overridden { theme.text } else { theme.text_2 }),
            )
            .on_hover_text(tooltip.unwrap_or(label));
            let max_h = (max_lines.max(min_lines).clamp(2, 16) as f32) * 16.0 + 10.0;
            egui::ScrollArea::vertical()
                .id_salt(("prop_textarea", target.id_key(), &prop.property_path))
                .max_height(max_h)
                .show(ui, |ui| {
                    let mut edit = egui::TextEdit::multiline(&mut buf)
                        .desired_width(f32::INFINITY)
                        .desired_rows(min_lines.clamp(2, 12) as usize)
                        .font(egui::FontId::proportional(crate::theme::FIELD_FONT));
                    if mixed {
                        edit = edit.hint_text("—");
                    }
                    let resp = ui.add(edit);
                    has_focus = resp.has_focus();
                    let ctrl_enter = has_focus
                        && ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::Enter));
                    if (resp.lost_focus() || ctrl_enter)
                        && ((mixed && !buf.is_empty()) || (!mixed && buf != server_val))
                    {
                        committed = true;
                    }
                });
        });
    } else {
        widgets::property_row_with_tooltip(ui, theme, label, tooltip, overridden, |ui| {
            let mut edit = widgets::field_edit(&mut buf);
            if mixed {
                edit = edit.hint_text("—");
            }
            let resp = ui.add(edit);
            has_focus = resp.has_focus();
            if (resp.lost_focus() || (has_focus && ui.input(|i| i.key_pressed(egui::Key::Enter))))
                && (mixed && !buf.is_empty() || !mixed && buf != server_val)
            {
                committed = true;
            }
        });
    }

    if committed {
        let final_val = if prop.property_type == "Character" {
            buf.chars()
                .next()
                .map(|c| c.to_string())
                .unwrap_or_default()
        } else {
            buf.clone()
        };
        pending.commit = Some(Value::String(final_val));
        ui.data_mut(|d| d.remove::<String>(edit_id));
    } else if has_focus {
        ui.data_mut(|d| d.insert_temp(edit_id, buf));
    } else {
        ui.data_mut(|d| d.remove::<String>(edit_id));
    }
}

pub(super) fn resolve_enum_selected_index(
    prop: &SerializedProp,
    options: &[String],
    enum_values: &[i64],
    cur_name: &str,
    cur_int: i64,
    explicit_idx: Option<i64>,
) -> Option<usize> {
    if options.is_empty() {
        return None;
    }
    // 1. Exact value match against `enum_values` (handles sparse enums like SkinQuality=[0,1,2,4]
    //    and negative-based enums like RenderingPath=[-1,0,1,2,3] unambiguously).
    if prop.value.get("value").and_then(|v| v.as_i64()).is_some() || prop.value.as_i64().is_some() {
        if let Some(pos) = enum_values.iter().position(|&v| v == cur_int) {
            return Some(pos);
        }
    }
    // 2. Name match when value is string-keyed or enum_values had no match.
    if !cur_name.is_empty() {
        if let Some(pos) = options
            .iter()
            .position(|o| o.eq_ignore_ascii_case(cur_name))
        {
            return Some(pos);
        }
    }
    // 3. Explicit `"index"` fallback only if provided in the serialized payload.
    explicit_idx
        .and_then(|i| usize::try_from(i).ok())
        .filter(|&i| i < options.len())
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_enum_prop(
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
    let explicit_idx = prop.value.get("index").and_then(|v| v.as_i64());
    let cur_idx = explicit_idx.or_else(|| prop.value.as_i64()).unwrap_or(0);
    let cur_int = prop
        .value
        .get("value")
        .and_then(|v| v.as_i64())
        .unwrap_or(cur_idx);
    let options = enum_options_for_prop(prop);
    let enum_values = enum_values_for_prop(prop, options.len());

    let cur_name = prop
        .value
        .get("name")
        .and_then(|v| v.as_str())
        .or_else(|| prop.value.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| {
            enum_values
                .iter()
                .position(|&v| v == cur_int)
                .and_then(|pos| options.get(pos).cloned())
                .or_else(|| {
                    explicit_idx
                        .and_then(|i| usize::try_from(i).ok())
                        .and_then(|pos| options.get(pos).cloned())
                })
        })
        .unwrap_or_else(|| format!("Value ({cur_int})"));

    if prop.is_flags_enum && !options.is_empty() {
        let mut mask = cur_int;
        let summary = if mixed {
            "—".to_string()
        } else {
            flags_enum_summary(mask, &options, &enum_values)
        };
        widgets::property_row_with_tooltip(ui, theme, label, tooltip, overridden, |ui| {
            widgets::field_combo(
                ui,
                theme,
                ("prop_flags_enum", target.id_key(), &prop.property_path),
                &summary,
            )
            .show_ui(ui, |ui| {
                if ui
                    .selectable_label(!mixed && mask == 0, "Nothing")
                    .clicked()
                {
                    mask = 0;
                    pending.commit = Some(json!(mask));
                }
                let all_bits: i64 = enum_values
                    .iter()
                    .copied()
                    .filter(|&v| v != -1)
                    .fold(0i64, |acc, v| acc | v);
                if ui
                    .selectable_label(
                        !mixed && (mask == -1 || (all_bits != 0 && (mask & all_bits) == all_bits)),
                        "Everything",
                    )
                    .clicked()
                {
                    mask = -1;
                    pending.commit = Some(json!(mask));
                }
                ui.separator();
                for (opt, &bit) in options.iter().zip(enum_values.iter()) {
                    if bit == 0 || bit == -1 {
                        continue;
                    }
                    let mut set = !mixed && (mask & bit) == bit;
                    if ui.checkbox(&mut set, opt).changed() {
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
    } else {
        let selected_txt = if mixed { "—" } else { cur_name.as_str() };
        widgets::property_row_with_tooltip(ui, theme, label, tooltip, overridden, |ui| {
            widgets::field_combo(
                ui,
                theme,
                ("prop_enum", target.id_key(), &prop.property_path),
                selected_txt,
            )
            .show_ui(ui, |ui| {
                if !options.is_empty() {
                    let selected_idx = resolve_enum_selected_index(
                        prop,
                        &options,
                        &enum_values,
                        &cur_name,
                        cur_int,
                        explicit_idx,
                    );
                    for (i, opt) in options.iter().enumerate() {
                        let selected = !mixed && selected_idx == Some(i);
                        if ui.selectable_label(selected, opt).clicked() {
                            pending.commit = Some(json!(opt));
                        }
                    }
                } else {
                    let mut idx_val = cur_int as i32;
                    ui.label(
                        RichText::new(format!("Current: {cur_name}"))
                            .size(10.5)
                            .color(theme.text_3),
                    );
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Index").size(11.0).color(theme.text_2));
                        if ui
                            .add(egui::DragValue::new(&mut idx_val).speed(1))
                            .changed()
                        {
                            pending.commit = Some(json!(idx_val));
                        }
                    });
                }
            });
        });
    }
}

pub(super) fn draw_vector_or_bounds_prop(
    ui: &mut Ui,
    theme: &Theme,
    prop: &SerializedProp,
    label: &str,
    overridden: bool,
    pending: &mut PropPendingEdit,
) {
    match prop.property_type.as_str() {
        "Vector2" => {
            let mut v = json_to_vec2(&prop.value);
            widgets::property_row(ui, theme, label, overridden, |ui| {
                let change = widgets::vec2_editor_drag(ui, theme, &mut v, 0.05);
                if change.changed || change.stopped {
                    pending.drag = Some((json!({ "x": v[0], "y": v[1] }), change));
                }
            });
        }
        "Vector2Int" => {
            let mut v = json_to_ivec2(&prop.value);
            widgets::property_row(ui, theme, label, overridden, |ui| {
                let change = widgets::vec2_int_editor_drag(ui, theme, &mut v);
                if change.changed || change.stopped {
                    pending.drag = Some((json!({ "x": v[0], "y": v[1] }), change));
                }
            });
        }
        "Vector3" => {
            let mut v = json_to_vec3(&prop.value);
            widgets::property_row(ui, theme, label, overridden, |ui| {
                let change = widgets::vec3_editor_drag(ui, theme, &mut v, 0.05);
                if change.changed || change.stopped {
                    pending.drag = Some((json!({ "x": v[0], "y": v[1], "z": v[2] }), change));
                }
            });
        }
        "Vector3Int" => {
            let mut v = json_to_ivec3(&prop.value);
            widgets::property_row(ui, theme, label, overridden, |ui| {
                let change = widgets::vec3_int_editor_drag(ui, theme, &mut v);
                if change.changed || change.stopped {
                    pending.drag = Some((json!({ "x": v[0], "y": v[1], "z": v[2] }), change));
                }
            });
        }
        "Vector4" | "Quaternion" => {
            let mut v = json_to_vec4(&prop.value);
            widgets::property_row(ui, theme, label, overridden, |ui| {
                let change = widgets::vec4_editor_drag(ui, theme, &mut v, 0.05);
                if change.changed || change.stopped {
                    pending.drag = Some((
                        json!({ "x": v[0], "y": v[1], "z": v[2], "w": v[3] }),
                        change,
                    ));
                }
            });
        }
        "Rect" => {
            let mut r = json_to_rect(&prop.value);
            widgets::property_row(ui, theme, label, overridden, |ui| {
                let change = widgets::rect_editor_drag(ui, theme, &mut r, 0.1);
                if change.changed || change.stopped {
                    pending.drag = Some((
                        json!({
                            "x": r[0],
                            "y": r[1],
                            "width": r[2],
                            "height": r[3],
                        }),
                        change,
                    ));
                }
            });
        }
        "RectInt" => {
            let mut r = [
                prop.value.get("x").and_then(|v| v.as_i64()).unwrap_or(0) as i32,
                prop.value.get("y").and_then(|v| v.as_i64()).unwrap_or(0) as i32,
                prop.value
                    .get("width")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(0) as i32,
                prop.value
                    .get("height")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(0) as i32,
            ];
            widgets::property_row(ui, theme, label, overridden, |ui| {
                let change = widgets::rect_int_editor_drag(ui, theme, &mut r);
                if change.changed || change.stopped {
                    pending.drag = Some((
                        json!({
                            "x": r[0],
                            "y": r[1],
                            "width": r[2],
                            "height": r[3],
                        }),
                        change,
                    ));
                }
            });
        }
        "Bounds" => {
            let mut center = json_to_vec3(prop.value.get("center").unwrap_or(&Value::Null));
            let mut extent = if let Some(ext) = prop.value.get("extents") {
                json_to_vec3(ext)
            } else {
                let s = json_to_vec3(prop.value.get("size").unwrap_or(&Value::Null));
                [s[0] * 0.5, s[1] * 0.5, s[2] * 0.5]
            };
            let mut change = DragChange::default();
            widgets::property_row(ui, theme, label, overridden, |ui| {
                let val_w = ui.available_width().max(60.0);
                ui.vertical(|ui| {
                    ui.set_min_width(val_w);
                    ui.set_max_width(val_w);
                    ui.spacing_mut().item_spacing.y = 3.0;
                    ui.label(RichText::new("Center").size(10.0).color(theme.text_3));
                    change = change.merge(widgets::vec3_editor_drag(ui, theme, &mut center, 0.05));
                    ui.label(RichText::new("Extent").size(10.0).color(theme.text_3));
                    change = change.merge(widgets::vec3_editor_drag(ui, theme, &mut extent, 0.05));
                });
            });
            if change.changed || change.stopped {
                pending.drag = Some((
                    json!({
                        "center": { "x": center[0], "y": center[1], "z": center[2] },
                        "extents": { "x": extent[0], "y": extent[1], "z": extent[2] },
                        "size": { "x": extent[0] * 2.0, "y": extent[1] * 2.0, "z": extent[2] * 2.0 },
                    }),
                    change,
                ));
            }
        }
        "BoundsInt" => {
            let pos_v = prop.value.get("position").unwrap_or(&Value::Null);
            let sz_v = prop.value.get("size").unwrap_or(&Value::Null);
            let mut pos = json_to_ivec3(pos_v);
            let mut sz = json_to_ivec3(sz_v);
            let mut change = DragChange::default();
            widgets::property_row(ui, theme, label, overridden, |ui| {
                let val_w = ui.available_width().max(60.0);
                ui.vertical(|ui| {
                    ui.set_min_width(val_w);
                    ui.set_max_width(val_w);
                    ui.spacing_mut().item_spacing.y = 3.0;
                    ui.label(RichText::new("Position").size(10.0).color(theme.text_3));
                    change = change.merge(widgets::vec3_int_editor_drag(ui, theme, &mut pos));
                    ui.label(RichText::new("Size").size(10.0).color(theme.text_3));
                    change = change.merge(widgets::vec3_int_editor_drag(ui, theme, &mut sz));
                });
            });
            if change.changed || change.stopped {
                pending.drag = Some((
                    json!({
                        "position": { "x": pos[0], "y": pos[1], "z": pos[2] },
                        "size": { "x": sz[0], "y": sz[1], "z": sz[2] },
                    }),
                    change,
                ));
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enum_selection_resolves_single_index_for_sparse_and_negative_enums() {
        // SkinQuality.Bone4 = 4 with NO `"index"` field (sparse values [0, 1, 2, 4])
        let skin_prop = SerializedProp {
            property_path: "m_Quality".into(),
            name: "m_Quality".into(),
            property_type: "Enum".into(),
            type_name: "SkinQuality".into(),
            value: json!({ "value": 4 }),
            ..Default::default()
        };
        let skin_opts = enum_options_for_prop(&skin_prop);
        let skin_vals = enum_values_for_prop(&skin_prop, skin_opts.len());
        let skin_sel =
            resolve_enum_selected_index(&skin_prop, &skin_opts, &skin_vals, "Bone4", 4, None);
        assert_eq!(skin_sel, Some(3), "expected only Bone4 (idx 3) selected");
        assert_eq!(skin_opts[3], "Bone4");

        // RenderingPath.VertexLit = 0 with negative-based values [-1, 0, 1, 2, 3]
        let rp_prop = SerializedProp {
            property_path: "m_RenderingPath".into(),
            name: "m_RenderingPath".into(),
            property_type: "Enum".into(),
            type_name: "RenderingPath".into(),
            value: json!({ "value": 0 }),
            ..Default::default()
        };
        let rp_opts = enum_options_for_prop(&rp_prop);
        let rp_vals = enum_values_for_prop(&rp_prop, rp_opts.len());
        let rp_sel =
            resolve_enum_selected_index(&rp_prop, &rp_opts, &rp_vals, "VertexLit", 0, None);
        assert_eq!(rp_sel, Some(1), "expected only VertexLit (idx 1) selected");
        assert_eq!(rp_opts[1], "VertexLit");

        // ReceiveGI.LightProbes = 2 with 1-based values [1, 2]
        let gi_prop = SerializedProp {
            property_path: "m_ReceiveGI".into(),
            name: "m_ReceiveGI".into(),
            property_type: "Enum".into(),
            type_name: "ReceiveGI".into(),
            value: json!({ "value": 2 }),
            ..Default::default()
        };
        let gi_opts = enum_options_for_prop(&gi_prop);
        let gi_vals = enum_values_for_prop(&gi_prop, gi_opts.len());
        let gi_sel =
            resolve_enum_selected_index(&gi_prop, &gi_opts, &gi_vals, "LightProbes", 2, None);
        assert_eq!(
            gi_sel,
            Some(1),
            "expected only LightProbes (idx 1) selected"
        );
        assert_eq!(gi_opts[1], "LightProbes");
    }
}
