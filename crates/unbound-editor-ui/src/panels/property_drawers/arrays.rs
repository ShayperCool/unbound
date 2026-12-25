//! Unity `ReorderableList`-style serialized array/list drawer and inline element editing.

use super::{
    drag_undo::PropTarget,
    object_picker::open_picker_for,
    values::{clean_object_type_name, compact_value_preview, json_to_rgba, json_to_vec3},
};
use crate::{
    bridge::EditorBridge,
    state::{ObjectPickerState, SerializedProp},
    theme::Theme,
    widgets::{self, IconKind},
};
use egui::{CornerRadius, Margin, RichText, Sense, Ui, pos2, vec2};
use serde_json::{Value, json};

/// Unity `ReorderableList`-style drawer for serialized arrays/lists:
/// - Clean header row: foldout + label on left, right-aligned `Size` integer box on right.
/// - Framed list container with drag-reorder grip (`≡`), element label, and exact remaining-width
///   value control so `ObjectField` + `◎` picker NEVER overlap at any Inspector width.
/// - Compact bottom-right `[ + | - ]` footer tab attached to the list frame.
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_array_prop(
    ui: &mut Ui,
    theme: &Theme,
    prop: &mut SerializedProp,
    label: &str,
    overridden: bool,
    target: PropTarget<'_>,
    object_picker: &mut Option<ObjectPickerState>,
    bridge: &EditorBridge,
) {
    let mut items: Vec<Value> = prop.value.as_array().cloned().unwrap_or_default();
    let fold_id = egui::Id::NULL.with(("prop_array", target.id_key(), &prop.property_path));
    let sel_id = fold_id.with("selected_idx");
    let drag_id = fold_id.with("dragging_idx");
    let default_open = prop.name == "m_Materials" && items.len() <= 8;
    let mut open = ui.data_mut(|d| d.get_temp::<bool>(fold_id).unwrap_or(default_open));
    let mut selected_idx: Option<usize> = ui.data_mut(|d| d.get_temp::<usize>(sel_id));
    if selected_idx.is_some_and(|i| i >= items.len()) {
        selected_idx = None;
    }
    let mut dirty = false;

    let full_w = ui.available_width().max(120.0);
    let row_start = ui.cursor().min;

    // 1. Header Row: [v] Label                                     [Size]
    let hdr_resp = ui.horizontal(|ui| {
        ui.set_min_width(full_w);
        ui.set_max_width(full_w);
        ui.spacing_mut().item_spacing.x = 5.0;
        let ico = if open {
            IconKind::ChevronDown
        } else {
            IconKind::ChevronRight
        };
        let chev = widgets::icon_widget(ui, 11.0, ico, theme.text_3).interact(Sense::click());

        let size_box_w = 48.0;
        let lbl_w = (full_w - 11.0 - 5.0 - size_box_w - 8.0).max(40.0);
        let lbl = ui
            .allocate_ui_with_layout(
                vec2(lbl_w, crate::theme::FIELD_HEIGHT),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    ui.set_max_width(lbl_w);
                    let lbl_rt = if overridden {
                        RichText::new(label)
                            .size(crate::theme::LABEL_FONT)
                            .strong()
                            .color(theme.text)
                    } else {
                        RichText::new(label)
                            .size(crate::theme::LABEL_FONT)
                            .color(theme.text_2)
                    };
                    ui.add(egui::Label::new(lbl_rt).truncate().sense(Sense::click()))
                },
            )
            .inner;
        if chev.clicked() || lbl.clicked() {
            open = !open;
            ui.data_mut(|d| d.insert_temp(fold_id, open));
        }

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let mut size = items.len() as i64;
            let sz_changed = ui
                .allocate_ui_with_layout(
                    vec2(size_box_w, crate::theme::FIELD_HEIGHT),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        widgets::scalar_drag_i64(ui, theme, &mut size, 0.2)
                            .on_hover_text("Array Size")
                            .changed()
                    },
                )
                .inner;
            if sz_changed {
                let target_len = size.clamp(0, 512) as usize;
                while items.len() < target_len {
                    items.push(default_array_element(&items, &prop.type_name));
                }
                items.truncate(target_len);
                dirty = true;
            }
        });
    });

    if overridden {
        let bar = egui::Rect::from_min_max(
            pos2(row_start.x - 6.0, hdr_resp.response.rect.top() + 1.0),
            pos2(row_start.x - 3.5, hdr_resp.response.rect.bottom() - 1.0),
        );
        ui.painter()
            .rect_filled(bar, CornerRadius::same(1), theme.sem_override);
    }

    if open {
        let mut move_from_to: Option<(usize, usize)> = None;
        let mut duplicate_idx: Option<usize> = None;
        let mut remove_idx: Option<usize> = None;
        let mut clear_ref_idx: Option<usize> = None;
        let len = items.len();

        let mut dragging_idx: Option<usize> = ui.data_mut(|d| d.get_temp::<usize>(drag_id));
        let pointer_pos = ui.input(|i| i.pointer.interact_pos());
        let pointer_released = ui.input(|i| i.pointer.primary_released());
        let mut row_rects: Vec<egui::Rect> = Vec::with_capacity(len);

        // 2. Framed List Body + 3. Flush Unity-style bottom-right `[ + | - ]` footer tab
        let body_frame_w = full_w;
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            egui::Frame::NONE
                .fill(theme.panel_alt)
                .stroke(egui::Stroke::new(1.0, theme.border))
                .corner_radius(CornerRadius {
                    nw: 4,
                    ne: 4,
                    sw: 4,
                    se: 0,
                })
                .inner_margin(Margin::symmetric(6, 5))
                .show(ui, |ui| {
                    // Subtract horizontal inner margin (6 * 2) plus 1px border stroke on both sides
                    // so the framed list never widens the parent Inspector ScrollArea by +2px.
                    let inner_w = (body_frame_w - 14.0).max(100.0);
                    ui.set_min_width(inner_w);
                    ui.set_max_width(inner_w);
                    ui.spacing_mut().item_spacing.y = 3.0;

                    if items.is_empty() {
                        ui.allocate_ui_with_layout(
                            vec2(inner_w, crate::theme::FIELD_HEIGHT),
                            egui::Layout::centered_and_justified(egui::Direction::LeftToRight),
                            |ui| {
                                ui.label(
                                    RichText::new("List is Empty")
                                        .size(11.0)
                                        .italics()
                                        .color(theme.text_3),
                                );
                            },
                        );
                    } else {
                        let grip_w = 14.0;
                        let spacing = 5.0;
                        let elem_lbl_w = (inner_w * 0.24).round().clamp(48.0, 64.0);
                        let val_w = (inner_w - grip_w - elem_lbl_w - spacing * 2.0).max(52.0);

                        for (i, item) in items.iter_mut().enumerate() {
                            let is_selected = selected_idx == Some(i);
                            let row_top = ui.cursor().min;
                            let row_bg_rect = egui::Rect::from_min_size(
                                row_top - vec2(3.0, 1.0),
                                vec2(inner_w + 6.0, crate::theme::FIELD_HEIGHT + 2.0),
                            );
                            if is_selected {
                                ui.painter().rect_filled(
                                    row_bg_rect,
                                    CornerRadius::same(3),
                                    theme.selected,
                                );
                            }

                            let row_out = ui.horizontal(|ui| {
                                ui.set_min_width(inner_w);
                                ui.set_max_width(inner_w);
                                ui.spacing_mut().item_spacing.x = spacing;

                                // Left: Reorder drag grip (≡)
                                let (grip_rect, grip_resp) = ui.allocate_exact_size(
                                    vec2(grip_w, crate::theme::FIELD_HEIGHT),
                                    Sense::click_and_drag(),
                                );
                                let grip_col = if grip_resp.hovered() || dragging_idx == Some(i) {
                                    theme.text
                                } else {
                                    theme.text_3
                                };
                                let cy = grip_rect.center().y;
                                let x0 = grip_rect.left() + 2.0;
                                let x1 = grip_rect.right() - 2.0;
                                ui.painter().line_segment(
                                    [pos2(x0, cy - 2.5), pos2(x1, cy - 2.5)],
                                    egui::Stroke::new(1.25, grip_col),
                                );
                                ui.painter().line_segment(
                                    [pos2(x0, cy + 2.5), pos2(x1, cy + 2.5)],
                                    egui::Stroke::new(1.25, grip_col),
                                );
                                if grip_resp.drag_started() {
                                    dragging_idx = Some(i);
                                    selected_idx = Some(i);
                                    ui.data_mut(|d| d.insert_temp(drag_id, i));
                                }
                                if grip_resp.clicked() {
                                    selected_idx = Some(i);
                                }

                                // Middle: Compact Element label
                                let lbl_resp = ui
                                    .allocate_ui_with_layout(
                                        vec2(elem_lbl_w, crate::theme::FIELD_HEIGHT),
                                        egui::Layout::left_to_right(egui::Align::Center),
                                        |ui| {
                                            ui.set_max_width(elem_lbl_w);
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(format!("Element {i}"))
                                                        .size(11.0)
                                                        .color(if is_selected {
                                                            theme.text
                                                        } else {
                                                            theme.text_2
                                                        }),
                                                )
                                                .truncate()
                                                .sense(Sense::click()),
                                            )
                                        },
                                    )
                                    .inner;
                                if lbl_resp.clicked() {
                                    selected_idx = Some(i);
                                }

                                // Right: Value control inside EXACT remaining width (zero overlap!)
                                let changed = ui
                                    .allocate_ui_with_layout(
                                        vec2(val_w, crate::theme::FIELD_HEIGHT),
                                        egui::Layout::left_to_right(egui::Align::Center),
                                        |ui| {
                                            ui.set_min_width(val_w);
                                            ui.set_max_width(val_w);
                                            draw_array_element_inline(
                                                ui,
                                                theme,
                                                item,
                                                val_w,
                                                target,
                                                &prop.property_path,
                                                i,
                                                &prop.type_name,
                                                object_picker,
                                                bridge,
                                                &mut clear_ref_idx,
                                            )
                                        },
                                    )
                                    .inner;
                                if changed {
                                    selected_idx = Some(i);
                                    dirty = true;
                                }

                                grip_resp.union(lbl_resp)
                            });

                            row_rects.push(row_out.response.rect);

                            // Right-click context menu for Move Up / Move Down / Duplicate / Delete
                            row_out.inner.context_menu(|ui| {
                                if ui
                                    .add_enabled(i > 0, egui::Button::new("Move Up"))
                                    .clicked()
                                {
                                    move_from_to = Some((i, i - 1));
                                    ui.close();
                                }
                                if ui
                                    .add_enabled(i + 1 < len, egui::Button::new("Move Down"))
                                    .clicked()
                                {
                                    move_from_to = Some((i, i + 1));
                                    ui.close();
                                }
                                ui.separator();
                                if ui.button("Duplicate Array Element").clicked() {
                                    duplicate_idx = Some(i);
                                    ui.close();
                                }
                                if ui.button("Delete Array Element").clicked() {
                                    remove_idx = Some(i);
                                    ui.close();
                                }
                            });
                        }

                        // Live drag-to-reorder drop indicator & commit
                        if let Some(src) = dragging_idx
                            && src < row_rects.len()
                        {
                            let primary_down = ui.input(|i| i.pointer.primary_down());
                            if let Some(pos) = pointer_pos {
                                let mut insert_slot = len;
                                let mut indicator_y = row_rects[len - 1].bottom();
                                for (idx, r) in row_rects.iter().enumerate() {
                                    if pos.y < r.center().y {
                                        insert_slot = idx;
                                        indicator_y = r.top();
                                        break;
                                    }
                                }
                                let line_x0 = row_rects[0].left();
                                let line_x1 = row_rects[0].right();
                                ui.painter().line_segment(
                                    [pos2(line_x0, indicator_y), pos2(line_x1, indicator_y)],
                                    egui::Stroke::new(2.0, theme.sem_prefab),
                                );
                                if pointer_released || !primary_down {
                                    let target = reorder_target_index(src, insert_slot, len);
                                    if target != src {
                                        move_from_to = Some((src, target));
                                    }
                                    ui.data_mut(|d| d.remove::<usize>(drag_id));
                                }
                            } else if pointer_released || !primary_down {
                                ui.data_mut(|d| d.remove::<usize>(drag_id));
                            }
                        }
                    }
                });

            // 3. Unity-style compact bottom-right `[ + | - ]` footer tab attached to the frame
            ui.horizontal(|ui| {
                ui.set_min_width(full_w);
                ui.set_max_width(full_w);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::TOP), |ui| {
                    egui::Frame::NONE
                        .fill(theme.panel_alt)
                        .stroke(egui::Stroke::new(1.0, theme.border))
                        .corner_radius(CornerRadius {
                            nw: 0,
                            ne: 0,
                            sw: 4,
                            se: 4,
                        })
                        .inner_margin(Margin::symmetric(3, 1))
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.x = 2.0;
                            let remove_btn = ui
                                .add_enabled(
                                    !items.is_empty(),
                                    egui::Button::new(RichText::new("−").size(12.0).color(
                                        if items.is_empty() {
                                            theme.text_3
                                        } else {
                                            theme.text
                                        },
                                    ))
                                    .frame(false)
                                    .min_size(vec2(20.0, 17.0)),
                                )
                                .on_hover_text("Remove Selected or Last Element");
                            if remove_btn.clicked() {
                                remove_idx = Some(selected_idx.unwrap_or(items.len() - 1));
                            }
                            let add_btn = ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("+").size(12.0).color(theme.text),
                                    )
                                    .frame(false)
                                    .min_size(vec2(20.0, 17.0)),
                                )
                                .on_hover_text("Add Element to List");
                            if add_btn.clicked() {
                                let sample = default_array_element(&items, &prop.type_name);
                                items.push(sample);
                                selected_idx = Some(items.len() - 1);
                                dirty = true;
                            }
                        });
                });
            });
        });

        if let Some(idx) = clear_ref_idx
            && idx < items.len()
        {
            items[idx] = Value::Null;
            dirty = true;
        }
        if let Some((from, to)) = move_from_to
            && from < items.len()
            && to < items.len()
            && from != to
        {
            let elem = items.remove(from);
            items.insert(to, elem);
            selected_idx = Some(to);
            dirty = true;
        }
        if let Some(idx) = duplicate_idx
            && idx < items.len()
        {
            let cloned = items[idx].clone();
            items.insert(idx + 1, cloned);
            selected_idx = Some(idx + 1);
            dirty = true;
        }
        if let Some(idx) = remove_idx
            && idx < items.len()
        {
            items.remove(idx);
            selected_idx = if items.is_empty() {
                None
            } else {
                Some(idx.min(items.len() - 1))
            };
            dirty = true;
        }
    }

    ui.data_mut(|d| {
        if let Some(idx) = selected_idx {
            d.insert_temp(sel_id, idx);
        } else {
            d.remove::<usize>(sel_id);
        }
    });

    if dirty {
        let new_val = Value::Array(items);
        prop.value = new_val.clone();
        target.commit(
            bridge,
            &prop.property_path,
            new_val,
            &format!("Edit {label}"),
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_array_element_inline(
    ui: &mut Ui,
    theme: &Theme,
    item: &mut Value,
    width: f32,
    target: PropTarget<'_>,
    parent_path: &str,
    index: usize,
    type_name: &str,
    object_picker: &mut Option<ObjectPickerState>,
    bridge: &EditorBridge,
    clear_ref_idx: &mut Option<usize>,
) -> bool {
    match item {
        Value::Bool(b) => ui.checkbox(b, "").changed(),
        Value::Number(n) => {
            if let Some(mut iv) = n.as_i64() {
                let changed = widgets::scalar_drag_i64(ui, theme, &mut iv, 1.0).changed();
                if changed {
                    *item = json!(iv);
                    return true;
                }
            } else if let Some(fv) = n.as_f64() {
                let mut f = fv as f32;
                let changed = widgets::scalar_drag_f32(ui, theme, &mut f, 0.05, 3).changed();
                if changed {
                    *item = json!(f);
                    return true;
                }
            }
            false
        }
        Value::String(s) => {
            let resp = ui.add(widgets::field_edit(s).desired_width(width.max(40.0)));
            resp.lost_focus() || (resp.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)))
        }
        Value::Null => {
            let elem_path = format!("{parent_path}.Array.data[{index}]");
            let expected = clean_object_type_name(type_name);
            let display = if expected.is_empty() || expected == "Object" {
                "None".to_string()
            } else {
                format!("None ({expected})")
            };
            if widgets::object_field(ui, theme, width, &display, false, false).clicked() {
                open_picker_for(
                    object_picker,
                    bridge,
                    target.picker_target(),
                    elem_path,
                    expected,
                );
            }
            false
        }
        Value::Object(map) => {
            if map.contains_key("r") && map.contains_key("g") && map.contains_key("b") {
                let mut rgba = json_to_rgba(&Value::Object(map.clone()));
                if ui.color_edit_button_rgba_unmultiplied(&mut rgba).changed() {
                    *item = json!({ "r": rgba[0], "g": rgba[1], "b": rgba[2], "a": rgba[3] });
                    return true;
                }
                false
            } else if map.contains_key("x") && map.contains_key("y") && map.contains_key("z") {
                let mut v = json_to_vec3(&Value::Object(map.clone()));
                if widgets::vec3_editor(ui, theme, &mut v, 0.05) {
                    *item = json!({ "x": v[0], "y": v[1], "z": v[2] });
                    return true;
                }
                false
            } else if let Some(name) = map.get("name").and_then(|v| v.as_str()) {
                let elem_path = format!("{parent_path}.Array.data[{index}]");
                let missing = map.get("missing").and_then(Value::as_bool).unwrap_or(false);
                let assigned = !name.is_empty() || missing;
                let expected = clean_object_type_name(type_name);
                let display = if missing {
                    format!("Missing ({expected})")
                } else if name.is_empty() {
                    format!("None ({expected})")
                } else {
                    name.to_string()
                };
                let field = widgets::object_field(ui, theme, width, &display, missing, assigned);
                if field.clicked() {
                    open_picker_for(
                        object_picker,
                        bridge,
                        target.picker_target(),
                        elem_path,
                        expected,
                    );
                }
                if assigned {
                    field.context_menu(|ui| {
                        if ui.button("Clear Reference").clicked() {
                            *clear_ref_idx = Some(index);
                            ui.close();
                        }
                    });
                }
                false
            } else {
                ui.add(
                    egui::Label::new(
                        RichText::new(compact_value_preview(item))
                            .size(10.5)
                            .color(theme.text_3),
                    )
                    .truncate(),
                );
                false
            }
        }
        _ => {
            ui.add(
                egui::Label::new(
                    RichText::new(compact_value_preview(item))
                        .size(10.5)
                        .color(theme.text_3),
                )
                .truncate(),
            );
            false
        }
    }
}

fn default_array_element(existing: &[Value], type_name: &str) -> Value {
    if let Some(first) = existing.last() {
        return match first {
            Value::Bool(_) => Value::Bool(false),
            Value::Number(n) => {
                if n.is_i64() {
                    json!(0)
                } else {
                    json!(0.0)
                }
            }
            Value::String(_) => Value::String(String::new()),
            Value::Null => Value::Null,
            Value::Object(map) => {
                if map.contains_key("r") && map.contains_key("g") {
                    json!({ "r": 1.0, "g": 1.0, "b": 1.0, "a": 1.0 })
                } else if map.contains_key("x") && map.contains_key("y") && map.contains_key("z") {
                    json!({ "x": 0.0, "y": 0.0, "z": 0.0 })
                } else {
                    Value::Null
                }
            }
            Value::Array(_) => Value::Array(Vec::new()),
        };
    }
    let lower = type_name.to_ascii_lowercase();
    if lower.contains("int") {
        json!(0)
    } else if lower.contains("float") || lower.contains("single") || lower.contains("double") {
        json!(0.0)
    } else if lower.contains("bool") {
        Value::Bool(false)
    } else if lower.contains("string") {
        Value::String(String::new())
    } else {
        Value::Null
    }
}

/// Maps a `ReorderableList` drop insertion slot (`0..=len`, before row `insert_slot`) into the
/// post-`remove(src)` insertion index for `items.insert(target, elem)`.
pub(crate) fn reorder_target_index(src: usize, insert_slot: usize, len: usize) -> usize {
    if len == 0 {
        return 0;
    }
    let clamped = insert_slot.min(len);
    if clamped > src {
        (clamped - 1).min(len - 1)
    } else {
        clamped.min(len - 1)
    }
}
