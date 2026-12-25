//! Unity Transform component card drawer with multi-object mixed-value indicators,
//! reset actions, and Prefab override revert menus.

use super::{drag_undo::commit_coalesced_edit, values::is_path_overridden};
use crate::{
    bridge::{EditorBridge, NativeGuiCommand, RefreshFlags},
    state::{EditorState, TransformData},
    widgets::{self, DragChange, IconKind},
};
use egui::{Margin, Sense, Ui};

/// Renders the Unity Transform component card with Position, Rotation, Scale RGB drag fields,
/// multi-object per-axis mixed-value `—` indicators, Reset / Reset Position / Reset Rotation /
/// Reset Scale menu, and Undo-backed `transform_set` / `multi_transform_set`.
#[allow(clippy::too_many_arguments)]
pub fn draw_transform_card(
    ui: &mut Ui,
    state: &mut EditorState,
    bridge: &EditorBridge,
    go_id: &str,
    extra_go_ids: &[String],
    transform_comp_id: Option<&str>,
    is_prefab_instance: bool,
) {
    let theme = state.theme.clone();
    let collapse_key = transform_comp_id
        .map(str::to_string)
        .unwrap_or_else(|| format!("transform::{go_id}"));
    let collapsed = state.inspector_collapsed_comps.contains(&collapse_key);

    let mut tf = state
        .inspected_transform
        .as_ref()
        .filter(|t| t.go_id == go_id)
        .cloned()
        .unwrap_or_else(|| TransformData {
            go_id: go_id.to_string(),
            local_position: [0.0; 3],
            local_euler_angles: [0.0; 3],
            local_scale: [1.0; 3],
            world_position: [0.0; 3],
            world_euler_angles: [0.0; 3],
            ..Default::default()
        });

    let overridden_paths = if is_prefab_instance && extra_go_ids.is_empty() {
        state
            .inspected_prefab_overrides
            .as_ref()
            .filter(|o| o.go_id == go_id)
            .map(|o| &o.overridden_paths)
    } else {
        None
    };

    let pos_overridden = is_path_overridden(overridden_paths, "m_LocalPosition");
    let rot_overridden = is_path_overridden(overridden_paths, "m_LocalRotation")
        || is_path_overridden(overridden_paths, "m_LocalEulerAnglesHint");
    let scale_overridden = is_path_overridden(overridden_paths, "m_LocalScale");

    let mut toggle_collapse = false;
    let mut reset_action: Option<&'static str> = None;
    let mut revert_prop: Option<&'static str> = None;
    let mut pos_change = DragChange::default();
    let mut pos_axis_mask = 0u8;
    let mut rot_change = DragChange::default();
    let mut rot_axis_mask = 0u8;
    let mut scale_change = DragChange::default();
    let mut scale_axis_mask = 0u8;

    let card_avail_w = ui.available_width().max(120.0);
    egui::Frame::NONE.fill(theme.panel).show(ui, |ui| {
        let card_inner_w = card_avail_w;
        ui.set_min_width(card_inner_w);
        ui.set_max_width(card_inner_w);
        ui.spacing_mut().item_spacing.y = 0.;
        // Card Header
        egui::Frame::NONE
            .fill(theme.elevated)
            .inner_margin(Margin::symmetric(10, 4))
            .show(ui, |ui| {
                let hdr_w = (card_inner_w - 20.0).max(100.0);
                ui.set_min_width(hdr_w);
                ui.set_max_width(hdr_w);
                ui.allocate_ui_with_layout(
                    egui::vec2(hdr_w, 20.0),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.set_min_height(20.0);
                        ui.set_max_height(20.0);
                        ui.spacing_mut().item_spacing.x = 7.;
                        let chev = if collapsed {
                            IconKind::ChevronRight
                        } else {
                            IconKind::ChevronDown
                        };
                        let chev_resp = widgets::icon_widget(ui, 12.0, chev, theme.text_3)
                            .interact(Sense::click());
                        widgets::icon_widget(ui, 16.0, IconKind::TransformTool, theme.sem_prefab);
                        let title_resp = ui.add(
                            egui::Label::new(crate::theme::heading("Transform").color(theme.text))
                                .sense(Sense::click()),
                        );
                        if chev_resp.clicked() || title_resp.clicked() {
                            toggle_collapse = true;
                        }

                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let button =
                                widgets::icon_widget(ui, 16., IconKind::DotsVertical, theme.text_2)
                                    .interact(Sense::click())
                                    .on_hover_text("Transform settings");
                            egui::Popup::menu(&button).show(|ui| {
                                if ui.button("Reset").clicked() {
                                    reset_action = Some("all");
                                    ui.close();
                                }
                                ui.separator();
                                if ui.button("Reset Position").clicked() {
                                    reset_action = Some("pos");
                                    ui.close();
                                }
                                if ui.button("Reset Rotation").clicked() {
                                    reset_action = Some("rot");
                                    ui.close();
                                }
                                if ui.button("Reset Scale").clicked() {
                                    reset_action = Some("scale");
                                    ui.close();
                                }
                            });
                        });
                    },
                );
            });

        if !collapsed {
            egui::Frame::NONE
                .inner_margin(Margin::symmetric(10, 6))
                .show(ui, |ui| {
                    let body_w = (card_inner_w - 20.0).max(100.0);
                    ui.set_min_width(body_w);
                    ui.set_max_width(body_w);
                    ui.spacing_mut().item_spacing.y =
                        crate::theme::PROPERTY_PITCH - crate::theme::FIELD_HEIGHT;

                    let pos_row = ui.scope(|ui| {
                        widgets::property_row(ui, &theme, "Position", pos_overridden, |ui| {
                            let (c, m) = widgets::vec3_editor_mixed_drag(
                                ui,
                                &theme,
                                &mut tf.local_position,
                                0.05,
                                tf.pos_mixed,
                            );
                            pos_change = c;
                            pos_axis_mask = m;
                        });
                    });
                    if pos_overridden {
                        pos_row.response.context_menu(|ui| {
                            if ui.button("Revert Position Override").clicked() {
                                revert_prop = Some("m_LocalPosition");
                                ui.close();
                            }
                        });
                    }

                    let rot_row = ui.scope(|ui| {
                        widgets::property_row(ui, &theme, "Rotation", rot_overridden, |ui| {
                            let (c, m) = widgets::vec3_editor_mixed_drag(
                                ui,
                                &theme,
                                &mut tf.local_euler_angles,
                                0.5,
                                tf.rot_mixed,
                            );
                            rot_change = c;
                            rot_axis_mask = m;
                        });
                    });
                    if rot_overridden {
                        rot_row.response.context_menu(|ui| {
                            if ui.button("Revert Rotation Override").clicked() {
                                revert_prop = Some("m_LocalRotation");
                                ui.close();
                            }
                        });
                    }

                    let scale_row = ui.scope(|ui| {
                        widgets::property_row(ui, &theme, "Scale", scale_overridden, |ui| {
                            let (c, m) = widgets::vec3_editor_mixed_drag(
                                ui,
                                &theme,
                                &mut tf.local_scale,
                                0.02,
                                tf.scale_mixed,
                            );
                            scale_change = c;
                            scale_axis_mask = m;
                        });
                    });
                    if scale_overridden {
                        scale_row.response.context_menu(|ui| {
                            if ui.button("Revert Scale Override").clicked() {
                                revert_prop = Some("m_LocalScale");
                                ui.close();
                            }
                        });
                    }
                });
        }
    });

    if toggle_collapse {
        if collapsed {
            state.inspector_collapsed_comps.remove(&collapse_key);
        } else {
            state.inspector_collapsed_comps.insert(collapse_key);
        }
    }

    let make_tf_cmd = |local_position: Option<[f32; 3]>,
                       local_euler_angles: Option<[f32; 3]>,
                       local_scale: Option<[f32; 3]>,
                       pos_mask: u8,
                       rot_mask: u8,
                       scale_mask: u8,
                       undo_name: &str| {
        if extra_go_ids.is_empty() {
            NativeGuiCommand::TransformSet {
                id: go_id.into(),
                space: "local".into(),
                position: None,
                local_position,
                euler_angles: None,
                local_euler_angles,
                local_scale,
                undo_group_name: Some(undo_name.into()),
            }
        } else {
            let mut ids = Vec::with_capacity(1 + extra_go_ids.len());
            ids.push(go_id.to_string());
            ids.extend_from_slice(extra_go_ids);
            NativeGuiCommand::MultiTransformSet {
                ids,
                space: "local".into(),
                local_position,
                local_euler_angles,
                local_scale,
                pos_mask,
                rot_mask,
                scale_mask,
                undo_group_name: Some(undo_name.into()),
            }
        }
    };

    if let Some(action) = reset_action {
        match action {
            "all" => {
                tf.local_position = [0.0; 3];
                tf.local_euler_angles = [0.0; 3];
                tf.local_scale = [1.0; 3];
                tf.pos_mixed = 0;
                tf.rot_mixed = 0;
                tf.scale_mixed = 0;
                bridge.send_command(
                    make_tf_cmd(
                        Some([0.0, 0.0, 0.0]),
                        Some([0.0, 0.0, 0.0]),
                        Some([1.0, 1.0, 1.0]),
                        7,
                        7,
                        7,
                        "Reset Transform",
                    ),
                    "Reset Transform",
                    RefreshFlags::new(false, true, false),
                );
            }
            "pos" => {
                tf.local_position = [0.0; 3];
                tf.pos_mixed = 0;
                bridge.send_command(
                    make_tf_cmd(Some([0.0, 0.0, 0.0]), None, None, 7, 0, 0, "Reset Position"),
                    "Reset Position",
                    RefreshFlags::new(false, true, false),
                );
            }
            "rot" => {
                tf.local_euler_angles = [0.0; 3];
                tf.rot_mixed = 0;
                bridge.send_command(
                    make_tf_cmd(None, Some([0.0, 0.0, 0.0]), None, 0, 7, 0, "Reset Rotation"),
                    "Reset Rotation",
                    RefreshFlags::new(false, true, false),
                );
            }
            "scale" => {
                tf.local_scale = [1.0; 3];
                tf.scale_mixed = 0;
                bridge.send_command(
                    make_tf_cmd(None, None, Some([1.0, 1.0, 1.0]), 0, 0, 7, "Reset Scale"),
                    "Reset Scale",
                    RefreshFlags::new(false, true, false),
                );
            }
            _ => {}
        }
        state.inspected_transform = Some(tf);
        return;
    }

    if let Some(prop_path) = revert_prop {
        bridge.send_command(
            NativeGuiCommand::PrefabOverrideRevert {
                id: go_id.into(),
                target_id: transform_comp_id.map(str::to_string),
                property_path: transform_comp_id.map(|_| prop_path.to_string()),
            },
            "Revert Transform Override",
            RefreshFlags::new(true, true, false),
        );
        return;
    }

    if pos_change.changed || pos_change.stopped {
        let mask = if pos_axis_mask == 0 { 7 } else { pos_axis_mask };
        tf.pos_mixed &= !mask;
        let key = format!("tf::pos::{go_id}");
        commit_coalesced_edit(
            &mut state.active_live_drag,
            bridge,
            &key,
            "Move Transform",
            make_tf_cmd(
                Some(tf.local_position),
                None,
                None,
                mask,
                0,
                0,
                "Move Transform",
            ),
            pos_change,
            RefreshFlags::new(false, true, false),
        );
        state.inspected_transform = Some(tf);
    } else if rot_change.changed || rot_change.stopped {
        let mask = if rot_axis_mask == 0 { 7 } else { rot_axis_mask };
        tf.rot_mixed &= !mask;
        let key = format!("tf::rot::{go_id}");
        commit_coalesced_edit(
            &mut state.active_live_drag,
            bridge,
            &key,
            "Rotate Transform",
            make_tf_cmd(
                None,
                Some(tf.local_euler_angles),
                None,
                0,
                mask,
                0,
                "Rotate Transform",
            ),
            rot_change,
            RefreshFlags::new(false, true, false),
        );
        state.inspected_transform = Some(tf);
    } else if scale_change.changed || scale_change.stopped {
        let mask = if scale_axis_mask == 0 {
            7
        } else {
            scale_axis_mask
        };
        tf.scale_mixed &= !mask;
        let key = format!("tf::scale::{go_id}");
        commit_coalesced_edit(
            &mut state.active_live_drag,
            bridge,
            &key,
            "Scale Transform",
            make_tf_cmd(
                None,
                None,
                Some(tf.local_scale),
                0,
                0,
                mask,
                "Scale Transform",
            ),
            scale_change,
            RefreshFlags::new(false, true, false),
        );
        state.inspected_transform = Some(tf);
    }
}
