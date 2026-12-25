//! Top-level `SerializedProp` dispatch, slider helpers, nested struct / `SerializeReference`
//! drawers, and Prefab override context menus.

use super::{
    arrays::draw_array_prop,
    drag_undo::PropTarget,
    object_picker::open_picker_for,
    primitives, rich_fields,
    values::{
        clean_object_type_name, compact_value_preview, infer_json_prop_type, is_path_overridden,
        pretty_prop_label,
    },
};
use crate::{
    bridge::{EditorBridge, NativeGuiCommand, RefreshFlags},
    state::{LiveDragUndoState, ObjectPickerState, SerializedProp},
    theme::Theme,
    widgets::{self, DragChange, IconKind},
};
use egui::{RichText, Sense, Ui};
use serde_json::{Value, json};
use std::collections::HashSet;

#[derive(Default)]
pub(super) struct PropPendingEdit {
    pub(super) commit: Option<Value>,
    pub(super) drag: Option<(Value, DragChange)>,
    pub(super) open_picker: bool,
}

/// Renders a single Unity `SerializedProp` with full typed drawers, prefab override styling,
/// reorderable arrays/lists, HDR colors, curves, gradients, and object picker trigger.
#[allow(clippy::too_many_arguments)]
pub fn draw_serialized_prop(
    ui: &mut Ui,
    theme: &Theme,
    prop: &mut SerializedProp,
    target: PropTarget<'_>,
    overridden_paths: Option<&HashSet<String>>,
    available_layers: &[(i32, String)],
    object_picker: &mut Option<ObjectPickerState>,
    active_live_drag: &mut Option<LiveDragUndoState>,
    bridge: &EditorBridge,
) {
    draw_serialized_prop_with_label(
        ui,
        theme,
        prop,
        None,
        target,
        overridden_paths,
        available_layers,
        object_picker,
        active_live_drag,
        bridge,
    );
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_float_slider_prop(
    ui: &mut Ui,
    theme: &Theme,
    prop: &mut SerializedProp,
    label: &str,
    range: std::ops::RangeInclusive<f32>,
    target: PropTarget<'_>,
    overridden_paths: Option<&HashSet<String>>,
    active_live_drag: &mut Option<LiveDragUndoState>,
    bridge: &EditorBridge,
) {
    let mut v = prop.value.as_f64().unwrap_or(*range.start() as f64) as f32;
    let overridden = is_path_overridden(overridden_paths, &prop.property_path);
    let mut pending_drag: Option<(Value, DragChange)> = None;
    widgets::property_row(ui, theme, label, overridden, |ui| {
        let val_w = ui.available_width().max(72.0);
        ui.spacing_mut().slider_width = (val_w - 58.0).max(36.0);
        let resp = ui.add(egui::Slider::new(&mut v, range).max_decimals(3));
        let change = DragChange::from_response(&resp);
        if change.changed || change.stopped {
            pending_drag = Some((json!(v), change));
        }
    });
    if let Some((new_val, change)) = pending_drag {
        prop.value = new_val.clone();
        target.commit_coalesced(
            active_live_drag,
            bridge,
            &prop.property_path,
            new_val,
            &format!("Edit {label}"),
            change,
        );
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_int_slider_prop(
    ui: &mut Ui,
    theme: &Theme,
    prop: &mut SerializedProp,
    label: &str,
    range: std::ops::RangeInclusive<i64>,
    target: PropTarget<'_>,
    overridden_paths: Option<&HashSet<String>>,
    active_live_drag: &mut Option<LiveDragUndoState>,
    bridge: &EditorBridge,
) {
    let mut v = prop.value.as_i64().unwrap_or(*range.start());
    let overridden = is_path_overridden(overridden_paths, &prop.property_path);
    let mut pending_drag: Option<(Value, DragChange)> = None;
    widgets::property_row(ui, theme, label, overridden, |ui| {
        ui.add_enabled_ui(!prop.is_read_only, |ui| {
            let val_w = ui.available_width().max(72.0);
            ui.spacing_mut().slider_width = (val_w - 58.0).max(36.0);
            let resp = ui.add(egui::Slider::new(&mut v, range));
            let change = DragChange::from_response(&resp);
            if !prop.is_read_only && (change.changed || change.stopped) {
                pending_drag = Some((json!(v), change));
            }
        });
    });
    if let Some((new_val, change)) = pending_drag {
        prop.value = new_val.clone();
        prop.has_multiple_different_values = false;
        target.commit_coalesced(
            active_live_drag,
            bridge,
            &prop.property_path,
            new_val,
            &format!("Edit {label}"),
            change,
        );
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_serialized_prop_with_label(
    ui: &mut Ui,
    theme: &Theme,
    prop: &mut SerializedProp,
    label_override: Option<&str>,
    target: PropTarget<'_>,
    overridden_paths: Option<&HashSet<String>>,
    available_layers: &[(i32, String)],
    object_picker: &mut Option<ObjectPickerState>,
    active_live_drag: &mut Option<LiveDragUndoState>,
    bridge: &EditorBridge,
) {
    let label = label_override
        .map(str::to_string)
        .or_else(|| prop.inspector_name.clone())
        .unwrap_or_else(|| pretty_prop_label(&prop.name));
    let tooltip = prop.tooltip.as_deref();
    let mixed = prop.has_multiple_different_values;
    let overridden = is_path_overridden(overridden_paths, &prop.property_path);

    // UBP2 Decorators: [Space] and [Header]
    if let Some(space_h) = prop.space_height
        && space_h > 0.0
    {
        ui.add_space(space_h.min(64.0));
    }
    for header in &prop.headers {
        ui.add_space(6.0);
        ui.label(RichText::new(header).size(11.5).strong().color(theme.text));
    }

    let is_scalar_compound = matches!(
        prop.property_type.as_str(),
        "Color"
            | "Vector2"
            | "Vector2Int"
            | "Vector3"
            | "Vector3Int"
            | "Vector4"
            | "Quaternion"
            | "Rect"
            | "RectInt"
            | "Bounds"
            | "BoundsInt"
    );
    if prop.is_array || (!is_scalar_compound && prop.value.is_array()) {
        ui.add_enabled_ui(!prop.is_read_only, |ui| {
            draw_array_prop(
                ui,
                theme,
                prop,
                &label,
                overridden,
                target,
                object_picker,
                bridge,
            );
        });
        return;
    }

    let mut pending = PropPendingEdit::default();

    let row_resp = ui.add_enabled_ui(!prop.is_read_only, |ui| match prop.property_type.as_str() {
        "Integer" | "ArraySize" => primitives::draw_integer_prop(
            ui,
            theme,
            prop,
            &label,
            tooltip,
            mixed,
            overridden,
            target,
            &mut pending,
        ),
        "Float" => primitives::draw_float_prop(
            ui,
            theme,
            prop,
            &label,
            tooltip,
            mixed,
            overridden,
            target,
            &mut pending,
        ),
        "Boolean" => primitives::draw_boolean_prop(
            ui,
            theme,
            prop,
            &label,
            tooltip,
            mixed,
            overridden,
            &mut pending,
        ),
        "String" | "Character" | "Hash128" => primitives::draw_string_prop(
            ui,
            theme,
            prop,
            &label,
            tooltip,
            mixed,
            overridden,
            target,
            &mut pending,
        ),
        "Enum" => primitives::draw_enum_prop(
            ui,
            theme,
            prop,
            &label,
            tooltip,
            mixed,
            overridden,
            target,
            &mut pending,
        ),
        "Vector2" | "Vector2Int" | "Vector3" | "Vector3Int" | "Vector4" | "Quaternion" | "Rect"
        | "RectInt" | "Bounds" | "BoundsInt" => primitives::draw_vector_or_bounds_prop(
            ui,
            theme,
            prop,
            &label,
            overridden,
            &mut pending,
        ),
        "Color" => rich_fields::draw_color_prop(
            ui,
            theme,
            prop,
            &label,
            tooltip,
            mixed,
            overridden,
            target,
            &mut pending,
        ),
        "LayerMask" => rich_fields::draw_layer_mask_prop(
            ui,
            theme,
            prop,
            &label,
            overridden,
            target,
            available_layers,
            &mut pending,
        ),
        "ObjectReference" => rich_fields::draw_object_reference_prop(
            ui,
            theme,
            prop,
            &label,
            tooltip,
            mixed,
            overridden,
            &mut pending,
        ),
        "AnimationCurve" => rich_fields::draw_animation_curve_prop(
            ui,
            theme,
            prop,
            &label,
            overridden,
            target,
            &mut pending,
        ),
        "Gradient" => rich_fields::draw_gradient_prop(
            ui,
            theme,
            prop,
            &label,
            overridden,
            target,
            &mut pending,
        ),
        _ => draw_nested_or_fallback_prop(
            ui,
            theme,
            prop,
            &label,
            tooltip,
            mixed,
            overridden,
            target,
            overridden_paths,
            available_layers,
            object_picker,
            active_live_drag,
            bridge,
        ),
    });

    // Right-click Prefab Override Revert / Apply menu.
    if overridden
        && let PropTarget::Component {
            go_id,
            comp_id,
            is_prefab_instance: true,
            ..
        } = target
    {
        let prop_path = prop.property_path.clone();
        row_resp.response.context_menu(|ui| {
            if ui.button("Revert Override").clicked() {
                bridge.send_command(
                    NativeGuiCommand::PrefabOverrideRevert {
                        id: go_id.into(),
                        target_id: Some(comp_id.into()),
                        property_path: Some(prop_path.clone()),
                    },
                    "Revert Override",
                    RefreshFlags::new(true, true, false),
                );
                ui.close();
            }
            if ui.button("Apply Override to Prefab").clicked() {
                bridge.send_command(
                    NativeGuiCommand::PrefabOverrideApply {
                        id: go_id.into(),
                        target_id: Some(comp_id.into()),
                        property_path: Some(prop_path.clone()),
                    },
                    "Apply Override",
                    RefreshFlags::new(true, true, false),
                );
                ui.close();
            }
        });
    }

    if !prop.is_read_only && pending.open_picker {
        open_picker_for(
            object_picker,
            bridge,
            target.picker_target(),
            prop.property_path.clone(),
            clean_object_type_name(&prop.type_name),
        );
    }

    if prop.is_read_only {
        return;
    }

    if let Some((new_val, change)) = pending.drag {
        prop.value = new_val.clone();
        prop.has_multiple_different_values = false;
        target.commit_coalesced(
            active_live_drag,
            bridge,
            &prop.property_path,
            new_val,
            &format!("Edit {label}"),
            change,
        );
    } else if let Some(new_val) = pending.commit {
        prop.has_multiple_different_values = false;
        if prop.property_type == "Enum"
            && let Value::Object(map) = &mut prop.value
        {
            if let Some(opt_str) = new_val.as_str() {
                let resolved_idx = map
                    .get("enumNames")
                    .and_then(|v| v.as_array())
                    .and_then(|arr| {
                        arr.iter().position(|n| {
                            n.as_str().is_some_and(|s| s.eq_ignore_ascii_case(opt_str))
                        })
                    })
                    .map(|i| i as i64);
                map.insert("name".into(), Value::String(opt_str.to_string()));
                if let Some(idx) = resolved_idx {
                    map.insert("index".into(), json!(idx));
                    map.insert("value".into(), json!(idx));
                }
            } else if let Some(idx) = new_val.as_i64() {
                map.insert("index".into(), json!(idx));
                map.insert("value".into(), json!(idx));
            }
        } else {
            prop.value = new_val.clone();
        }
        target.commit(
            bridge,
            &prop.property_path,
            new_val,
            &format!("Edit {label}"),
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_nested_or_fallback_prop(
    ui: &mut Ui,
    theme: &Theme,
    prop: &SerializedProp,
    label: &str,
    tooltip: Option<&str>,
    mixed: bool,
    overridden: bool,
    target: PropTarget<'_>,
    overridden_paths: Option<&HashSet<String>>,
    available_layers: &[(i32, String)],
    object_picker: &mut Option<ObjectPickerState>,
    active_live_drag: &mut Option<LiveDragUndoState>,
    bridge: &EditorBridge,
) {
    let is_managed_ref = prop.is_serialize_reference || prop.property_type == "ManagedReference";
    if let Some(map) = prop.value.as_object()
        && (!map.is_empty() || is_managed_ref)
    {
        let fold_id = egui::Id::NULL.with(("prop_struct", target.id_key(), &prop.property_path));
        let mut open = ui.data_mut(|d| d.get_temp::<bool>(fold_id).unwrap_or(false));
        let hdr = ui.horizontal(|ui| {
            let ico = if open {
                IconKind::ChevronDown
            } else {
                IconKind::ChevronRight
            };
            widgets::icon_widget(ui, 11.0, ico, theme.text_3);
            let lbl_r = ui.add(
                egui::Label::new(RichText::new(label).size(11.5).color(if overridden {
                    theme.text
                } else {
                    theme.text_2
                }))
                .truncate()
                .sense(Sense::click()),
            );
            if is_managed_ref {
                let badge_txt = if let Some(cur) = prop.managed_ref_current_type.as_deref() {
                    cur.rsplit('.').next().unwrap_or(cur).to_string()
                } else if let Some(base) = prop.managed_ref_base_type.as_deref() {
                    format!("Null ({})", base.rsplit('.').next().unwrap_or(base))
                } else {
                    "SerializeReference".to_string()
                };
                widgets::pill_badge(
                    ui,
                    theme.elevated,
                    theme.sem_prefab,
                    theme.border_strong,
                    &badge_txt,
                    true,
                );
            }
            lbl_r
        });
        if hdr.inner.clicked() {
            open = !open;
            ui.data_mut(|d| d.insert_temp(fold_id, open));
        }
        if open {
            let entries: Vec<(String, Value)> =
                map.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
            ui.indent(fold_id, |ui| {
                if entries.is_empty() {
                    ui.label(
                        RichText::new("Null managed reference")
                            .size(10.5)
                            .italics()
                            .color(theme.text_3),
                    );
                }
                for (sub_k, sub_v) in entries {
                    let mut sub_prop = SerializedProp {
                        property_path: format!("{}.{}", prop.property_path, sub_k),
                        name: sub_k,
                        property_type: infer_json_prop_type(&sub_v).to_string(),
                        type_name: String::new(),
                        is_array: sub_v.is_array(),
                        value: sub_v,
                        ..Default::default()
                    };
                    draw_serialized_prop(
                        ui,
                        theme,
                        &mut sub_prop,
                        target,
                        overridden_paths,
                        available_layers,
                        object_picker,
                        active_live_drag,
                        bridge,
                    );
                }
            });
        }
    } else if is_managed_ref {
        let badge_txt = if let Some(cur) = prop.managed_ref_current_type.as_deref() {
            cur.rsplit('.').next().unwrap_or(cur).to_string()
        } else if let Some(base) = prop.managed_ref_base_type.as_deref() {
            format!("Null ({})", base.rsplit('.').next().unwrap_or(base))
        } else {
            "Null".to_string()
        };
        widgets::property_row_with_tooltip(ui, theme, label, tooltip, overridden, |ui| {
            widgets::pill_badge(
                ui,
                theme.elevated,
                theme.sem_prefab,
                theme.border_strong,
                &badge_txt,
                true,
            );
        });
    } else {
        let text = if mixed {
            "—".to_string()
        } else {
            compact_value_preview(&prop.value)
        };
        widgets::property_row_with_tooltip(ui, theme, label, tooltip, overridden, |ui| {
            ui.add(egui::Label::new(RichText::new(text).size(11.0).color(theme.text_3)).truncate());
        });
    }
}
