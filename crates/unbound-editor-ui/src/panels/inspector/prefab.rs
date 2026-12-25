//! Prefab Stage read-only banner, Prefab Instance bar, and Prefab Overrides popup.

use crate::{
    bridge::{EditorBridge, NativeGuiCommand, NativeGuiRequest, RefreshFlags},
    layout::EditorTab,
    state::{EditorState, GameObjectNode},
    theme::Theme,
    widgets::{self, IconKind},
};
use egui::{Color32, Margin, RichText, Stroke, Ui};

pub(super) fn show_prefab_stage_read_only_banner(
    ui: &mut Ui,
    state: &mut EditorState,
    bridge: &EditorBridge,
    theme: &Theme,
    stage_path: &str,
) {
    egui::Frame::NONE
        .fill(theme.sem_prefab_bg)
        .stroke(Stroke::new(1.0, theme.sem_prefab.linear_multiply(0.45)))
        .corner_radius(theme.small_radius())
        .inner_margin(Margin::symmetric(8, 5))
        .show(ui, |ui| {
            ui.set_max_width(ui.available_width().max(80.0));
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                widgets::icon_widget(ui, 13.0, IconKind::Lock, theme.sem_prefab);
                ui.label(
                    RichText::new("Read-Only Model Asset")
                        .size(11.0)
                        .strong()
                        .color(theme.text),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("Open Model Importer")
                                    .size(10.5)
                                    .color(theme.text),
                            )
                            .fill(theme.panel)
                            .stroke(Stroke::new(1.0, theme.border))
                            .corner_radius(theme.small_radius()),
                        )
                        .clicked()
                    {
                        state.selected_ids.clear();
                        state.active_selection_id = None;
                        state.selected_asset_path = Some(stage_path.to_string());
                        state.inspector_dirty = true;
                        bridge.send_command(
                            NativeGuiCommand::EditorSelectionSet {
                                clear: true,
                                ids: Vec::new(),
                                active_id: None,
                            },
                            "Select Model Importer",
                            RefreshFlags::new(false, true, false),
                        );
                    }
                });
            });
        });
}

pub(super) fn show_prefab_bar(
    ui: &mut Ui,
    state: &mut EditorState,
    bridge: &EditorBridge,
    theme: &Theme,
    node: &GameObjectNode,
) {
    let go_id = &node.id;
    let overrides_data = state
        .inspected_prefab_overrides
        .as_ref()
        .filter(|o| o.go_id == *go_id)
        .cloned();
    let prefab_path = node
        .prefab_asset_path
        .as_deref()
        .or_else(|| {
            overrides_data
                .as_ref()
                .map(|o| o.prefab_asset_path.as_str())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or("")
        .to_string();
    let override_count = overrides_data
        .as_ref()
        .map(|o| o.total_count)
        .unwrap_or(usize::from(node.has_prefab_overrides));

    egui::Frame::NONE
        .fill(theme.sem_prefab_bg)
        .stroke(Stroke::new(1.0, theme.sem_prefab.linear_multiply(0.55)))
        .corner_radius(theme.small_radius())
        .inner_margin(Margin::symmetric(8, 6))
        .show(ui, |ui| {
            ui.set_max_width(ui.available_width().max(80.0));
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let (bar_title, bar_col) = if node.is_prefab_asset_missing {
                    ("Missing Prefab", theme.sem_err)
                } else if node.is_prefab_variant {
                    ("Prefab Variant", Color32::from_rgb(138, 198, 255))
                } else {
                    ("Prefab", theme.sem_prefab)
                };
                widgets::icon_widget(ui, 13.0, IconKind::Prefab, bar_col);
                ui.label(RichText::new(bar_title).size(11.0).strong().color(bar_col));
                if !prefab_path.is_empty() {
                    let short = prefab_path.rsplit('/').next().unwrap_or(&prefab_path);
                    ui.label(RichText::new(short).size(10.5).color(theme.text_2))
                        .on_hover_text(&prefab_path);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let ov_label = format!("Overrides ({override_count})");
                    if ui
                        .add(
                            egui::Button::new(RichText::new(ov_label).size(10.5).color(
                                if override_count > 0 {
                                    theme.sem_prefab
                                } else {
                                    theme.text_2
                                },
                            ))
                            .fill(theme.panel)
                            .stroke(Stroke::new(1.0, theme.sem_prefab.linear_multiply(0.45)))
                            .corner_radius(theme.small_radius()),
                        )
                        .clicked()
                    {
                        state.prefab_overrides_popup_open = !state.prefab_overrides_popup_open;
                        if state.prefab_overrides_popup_open {
                            bridge.request_native(NativeGuiRequest::PrefabOverrides {
                                go_id: go_id.clone(),
                            });
                        }
                    }

                    if !prefab_path.is_empty() {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("Select").size(10.5).color(theme.text),
                                )
                                .fill(theme.panel)
                                .stroke(Stroke::new(1.0, theme.border))
                                .corner_radius(theme.small_radius()),
                            )
                            .on_hover_text("Highlight source prefab asset in Project")
                            .clicked()
                        {
                            if let Some((parent, _)) = prefab_path.rsplit_once('/') {
                                state.project_current_folder = parent.to_string();
                                let mut cur = String::new();
                                for seg in parent.split('/') {
                                    if !cur.is_empty() {
                                        cur.push('/');
                                    }
                                    cur.push_str(seg);
                                    if state.project_expanded_folders.insert(cur.clone()) {
                                        state.project_expanded_version =
                                            state.project_expanded_version.wrapping_add(1);
                                    }
                                }
                            }
                            state.selected_asset_path = Some(prefab_path.clone());
                            state.open_tab(EditorTab::Project);
                            state.toast(format!("Selected {prefab_path}"));
                        }

                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("Open").size(10.5).color(theme.text),
                                )
                                .fill(theme.panel)
                                .stroke(Stroke::new(1.0, theme.border))
                                .corner_radius(theme.small_radius()),
                            )
                            .on_hover_text("Open Prefab in Context (Alt+Click for Isolation)")
                            .clicked()
                        {
                            let alt = ui.input(|i| i.modifiers.alt);
                            crate::app::request_prefab_stage_exit(
                                state,
                                bridge,
                                crate::state::PrefabStageExitAction::OpenPrefab {
                                    asset_path: prefab_path.clone(),
                                    opened_from_instance_id: (!alt).then(|| go_id.clone()),
                                    mode: if alt { 1 } else { 2 },
                                },
                            );
                        }
                    }
                });
            });
        });

    if state.prefab_overrides_popup_open {
        egui::Frame::NONE
            .fill(theme.elevated)
            .stroke(Stroke::new(1.0, theme.sem_prefab.linear_multiply(0.55)))
            .corner_radius(theme.small_radius())
            .inner_margin(Margin::same(8))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Prefab Overrides")
                            .size(11.5)
                            .strong()
                            .color(theme.sem_prefab),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("×").clicked() {
                            state.prefab_overrides_popup_open = false;
                        }
                    });
                });
                ui.separator();

                let entries = overrides_data
                    .as_ref()
                    .map(|o| o.entries.as_slice())
                    .unwrap_or(&[]);
                if entries.is_empty() {
                    ui.label(
                        RichText::new("No overrides on this Prefab instance.")
                            .size(11.0)
                            .color(theme.text_3),
                    );
                } else {
                    egui::ScrollArea::vertical()
                        .id_salt(("prefab_overrides_scroll", go_id))
                        .max_height(240.0)
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 4.0;
                            let groups = [
                                ("Added GameObjects", "Added GameObject"),
                                ("Added Components", "Added Component"),
                                ("Removed Components", "Removed Component"),
                                ("Modified Properties", "Property"),
                            ];
                            for (heading, kind_key) in groups {
                                let matching: Vec<_> =
                                    entries.iter().filter(|e| e.kind == kind_key).collect();
                                if matching.is_empty() {
                                    continue;
                                }
                                ui.label(
                                    RichText::new(format!("{heading} ({})", matching.len()))
                                        .size(10.0)
                                        .strong()
                                        .color(theme.text_2),
                                );
                                for entry in matching {
                                    let resolved_target_id = if !entry.target_id.is_empty() {
                                        Some(entry.target_id.clone())
                                    } else {
                                        node.components
                                            .iter()
                                            .find(|c| {
                                                c.short_name == entry.target_name
                                                    || c.type_name == entry.target_name
                                            })
                                            .map(|c| c.id.clone())
                                            .or_else(|| Some(go_id.clone()))
                                    };
                                    egui::Frame::NONE
                                        .fill(theme.panel)
                                        .stroke(Stroke::new(1.0, theme.border))
                                        .corner_radius(theme.small_radius())
                                        .inner_margin(Margin::symmetric(6, 4))
                                        .show(ui, |ui| {
                                            ui.horizontal(|ui| {
                                                ui.vertical(|ui| {
                                                    ui.spacing_mut().item_spacing.y = 1.0;
                                                    let title = if entry.property_path.is_empty()
                                                        || entry
                                                            .property_path
                                                            .starts_with("__removed_component:")
                                                    {
                                                        format!(
                                                            "{}: {}",
                                                            entry.kind, entry.target_name
                                                        )
                                                    } else {
                                                        format!(
                                                            "{} · {}",
                                                            entry.target_name, entry.property_path
                                                        )
                                                    };
                                                    ui.add(
                                                        egui::Label::new(
                                                            RichText::new(title)
                                                                .size(10.5)
                                                                .strong()
                                                                .color(theme.text),
                                                        )
                                                        .truncate(),
                                                    );
                                                    if entry.kind == "Property"
                                                        && (!entry.asset_value.is_empty()
                                                            || !entry.value.is_empty())
                                                    {
                                                        let asset_disp = if entry.asset_value.is_empty() {
                                                            "\"\""
                                                        } else {
                                                            entry.asset_value.as_str()
                                                        };
                                                        let inst_disp = if entry.value.is_empty() {
                                                            "\"\""
                                                        } else {
                                                            entry.value.as_str()
                                                        };
                                                        ui.add(
                                                            egui::Label::new(
                                                                RichText::new(format!(
                                                                    "Asset: {asset_disp}  →  Instance: {inst_disp}",
                                                                ))
                                                                .size(10.0)
                                                                .color(theme.sem_prefab),
                                                            )
                                                            .truncate(),
                                                        );
                                                    } else if !entry.value.is_empty() {
                                                        ui.add(
                                                            egui::Label::new(
                                                                RichText::new(&entry.value)
                                                                    .size(10.0)
                                                                    .color(theme.text_3),
                                                            )
                                                            .truncate(),
                                                        );
                                                    }
                                                });
                                                ui.with_layout(
                                                    egui::Layout::right_to_left(
                                                        egui::Align::Center,
                                                    ),
                                                    |ui| {
                                                        if ui.small_button("Apply").clicked() {
                                                            let prop_path = (!entry
                                                                .property_path
                                                                .is_empty()
                                                                && resolved_target_id.is_some())
                                                            .then(|| entry.property_path.clone());
                                                            bridge.send_command(
                                                                NativeGuiCommand::PrefabOverrideApply {
                                                                    id: go_id.clone(),
                                                                    target_id: resolved_target_id
                                                                        .clone(),
                                                                    property_path: prop_path,
                                                                },
                                                                "Apply Prefab Override",
                                                                RefreshFlags::new(true, true, true),
                                                            );
                                                        }
                                                        if ui.small_button("Revert").clicked() {
                                                            let prop_path = (!entry
                                                                .property_path
                                                                .is_empty()
                                                                && resolved_target_id.is_some())
                                                            .then(|| entry.property_path.clone());
                                                            bridge.send_command(
                                                                NativeGuiCommand::PrefabOverrideRevert {
                                                                    id: go_id.clone(),
                                                                    target_id: resolved_target_id
                                                                        .clone(),
                                                                    property_path: prop_path,
                                                                },
                                                                "Revert Prefab Override",
                                                                RefreshFlags::new(
                                                                    true, true, false,
                                                                ),
                                                            );
                                                        }
                                                    },
                                                );
                                            });
                                        });
                                }
                            }
                        });
                }

                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(
                            override_count > 0,
                            egui::Button::new(
                                RichText::new("Revert All").size(11.0).color(theme.text),
                            ),
                        )
                        .clicked()
                    {
                        bridge.send_command(
                            NativeGuiCommand::PrefabOverrideRevert {
                                id: go_id.clone(),
                                target_id: None,
                                property_path: None,
                            },
                            "Revert All Overrides",
                            RefreshFlags::new(true, true, false),
                        );
                        state.prefab_overrides_popup_open = false;
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add_enabled(
                                override_count > 0,
                                egui::Button::new(
                                    RichText::new("Apply All")
                                        .size(11.0)
                                        .strong()
                                        .color(theme.sem_prefab),
                                ),
                            )
                            .clicked()
                        {
                            bridge.send_command(
                                NativeGuiCommand::PrefabOverrideApply {
                                    id: go_id.clone(),
                                    target_id: None,
                                    property_path: None,
                                },
                                "Apply All Overrides",
                                RefreshFlags::new(true, true, true),
                            );
                            state.prefab_overrides_popup_open = false;
                        }
                    });
                });
            });
    }
}
