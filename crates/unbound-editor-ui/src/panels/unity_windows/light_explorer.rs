//! Light Explorer Window (live `Light`, `ReflectionProbe`, `LightProbeGroup` & Static Emissive tables).

use super::{helpers::viewport_preview, kv_row, panel_header, section_heading};
use crate::{
    bridge::{EditorBridge, NativeGuiCommand, NativeGuiRequest, RefreshFlags},
    state::EditorState,
    theme::Theme,
    widgets::{self, IconKind},
};
use egui::{Color32, CornerRadius, Id, Margin, RichText, Sense, Ui, vec2};
use serde_json::json;

pub fn show_light_explorer(ui: &mut Ui, state: &mut EditorState, bridge: &EditorBridge) {
    let theme = state.theme.clone();
    let filter_id = Id::NULL.with("light_explorer_filter_tab");
    let search_id = Id::NULL.with("light_explorer_search");
    let fetch_id = Id::NULL.with("light_explorer_fetched");

    if !state.light_explorer.loaded {
        let already = ui
            .ctx()
            .data_mut(|d| d.get_temp::<bool>(fetch_id).unwrap_or(false));
        if !already {
            ui.ctx().data_mut(|d| d.insert_temp(fetch_id, true));
            bridge.request_native(NativeGuiRequest::LightExplorerState);
        }
    }

    let mut tab_idx: usize = ui.ctx().data_mut(|d| d.get_temp(filter_id).unwrap_or(0));
    let mut search: String = ui
        .ctx()
        .data_mut(|d| d.get_temp(search_id).unwrap_or_default());

    let light_count = state.light_explorer.lights.len();
    let rp_count = state.light_explorer.reflection_probes.len();
    let lp_count = state.light_explorer.light_probes.len();
    let em_count = state.light_explorer.emissives.len();

    panel_header(ui, &theme, "Light Explorer", |ui| {
        for (i, lbl) in [
            (0, format!("Lights ({light_count})")),
            (1, format!("Reflection Probes ({rp_count})")),
            (2, format!("Light Probes ({lp_count})")),
            (3, format!("Static Emissives ({em_count})")),
        ] {
            if widgets::toolbar_text_btn(ui, &theme, tab_idx == i, &lbl, &lbl).clicked() {
                tab_idx = i;
            }
        }
        ui.separator();
        ui.allocate_ui(vec2(140.0, 22.0), |ui| {
            widgets::search_field(ui, &theme, &mut search, "Filter...");
        });
        ui.horizontal_wrapped(|ui| {
            if widgets::small_action(ui, &theme, widgets::IconKind::Refresh, "Refresh", false)
                .clicked()
            {
                bridge.request_native(NativeGuiRequest::LightExplorerState);
            }
        });
    });

    let needle = search.trim();

    if tab_idx == 0
        && ui.available_width() >= 1220.
        && let Some(light) = state.light_explorer.lights.iter().find(|l| {
            Some(l.go_id.as_str()) == state.active_selection_id.as_deref()
                && (contains_name(&l.go_name, needle) || contains_name(&l.go_path, needle))
        })
    {
        egui::Panel::right(ui.scope_id().with("active_light"))
            .exact_size(328.)
            .resizable(false)
            .frame(
                egui::Frame::NONE
                    .fill(theme.panel_alt)
                    .inner_margin(Margin::same(10)),
            )
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("light_summary")
                    .show(ui, |ui| {
                        section_heading(ui, &theme, &light.go_name);
                        ui.label(&light.go_path);
                        ui.add_space(8.);
                        viewport_preview(
                            ui,
                            &theme,
                            state.scene_viewport_texture_id,
                            state.scene_viewport_texture_size,
                            "Scene viewport preview",
                        );
                        section_heading(ui, &theme, "Light");
                        kv_row(ui, &theme, "Type", &light.light_type);
                        kv_row(ui, &theme, "Mode", &light.light_mode);
                        kv_row(ui, &theme, "Intensity", &light.intensity.to_string());
                        if light.light_type != "Directional" {
                            kv_row(ui, &theme, "Range", &light.range.to_string());
                        }
                        kv_row(ui, &theme, "Shadows", &light.shadows);
                        kv_row(ui, &theme, "Layer", &light.layer.to_string());
                        kv_row(
                            ui,
                            &theme,
                            "Static",
                            if light.is_static { "Yes" } else { "No" },
                        );
                    });
            });
    }
    egui::ScrollArea::both()
        .id_salt("light_explorer_table")
        .show(ui, |ui| {
            egui::Frame::NONE
                .inner_margin(Margin::same(8))
                .show(ui, |ui| match tab_idx {
                    0 => show_light_explorer_lights(ui, &theme, state, bridge, needle),
                    1 => show_light_explorer_refl_probes(ui, &theme, state, bridge, needle),
                    2 => show_light_explorer_light_probes(ui, &theme, state, bridge, needle),
                    _ => show_light_explorer_emissives(ui, &theme, state, bridge, needle),
                });
        });

    ui.ctx().data_mut(|d| {
        d.insert_temp(filter_id, tab_idx);
        d.insert_temp(search_id, search);
    });
}

fn contains_name(text: &str, needle: &str) -> bool {
    needle.is_empty()
        || text
            .as_bytes()
            .windows(needle.len())
            .any(|w| w.eq_ignore_ascii_case(needle.as_bytes()))
}

fn show_light_explorer_lights(
    ui: &mut Ui,
    theme: &Theme,
    state: &mut EditorState,
    bridge: &EditorBridge,
    needle: &str,
) {
    let mut matching = state
        .light_explorer
        .lights
        .iter_mut()
        .filter(|r| contains_name(&r.go_name, needle) || contains_name(&r.go_path, needle))
        .peekable();
    if matching.peek().is_none() {
        ui.label(
            RichText::new("No Light components found in open scenes.")
                .size(11.5)
                .color(theme.text_3),
        );
        return;
    }

    let spacing = ((ui.available_width() - 760.) / 9.).clamp(12., 48.);
    egui::Grid::new("light_explorer_lights_grid")
        .num_columns(9)
        .striped(true)
        .spacing([spacing, 8.0])
        .min_col_width(34.0)
        .show(ui, |ui| {
            for hdr in [
                "On",
                "Name",
                "Type",
                "Mode",
                "Color",
                "Intensity",
                "Range",
                "Shadows",
                "Actions",
            ] {
                ui.label(crate::theme::heading(hdr).size(12.).color(theme.text_3));
            }
            ui.end_row();

            for row in matching {
                if ui.checkbox(&mut row.enabled, "").changed() {
                    bridge.send_command(
                        NativeGuiCommand::ComponentSetEnabled {
                            id: row.comp_id.clone(),
                            enabled: row.enabled,
                        },
                        format!("Toggle {}", row.go_name),
                        RefreshFlags::HIERARCHY_AND_INSPECTOR,
                    );
                }

                let is_sel = state.active_selection_id.as_deref() == Some(&row.go_id);
                ui.horizontal(|ui| {
                    widgets::icon_widget(
                        ui,
                        13.0,
                        IconKind::Light,
                        if row.active && row.enabled {
                            theme.sem_warn
                        } else {
                            theme.text_3
                        },
                    );
                    if ui
                        .selectable_label(is_sel, &row.go_name)
                        .on_hover_text(&row.go_path)
                        .clicked()
                    {
                        state.active_selection_id = Some(row.go_id.clone());
                        state.selected_ids = vec![row.go_id.clone()];
                        bridge.send_command(
                            NativeGuiCommand::EditorSelectionSet {
                                clear: false,
                                ids: vec![row.go_id.clone()],
                                active_id: Some(row.go_id.clone()),
                            },
                            format!("Select {}", row.go_name),
                            RefreshFlags::INSPECTOR,
                        );
                    }
                });

                egui::ComboBox::from_id_salt(("le_type", &row.comp_id))
                    .selected_text(&row.light_type)
                    .width(86.0)
                    .show_ui(ui, |ui| {
                        for (val, name) in [(1, "Directional"), (2, "Point"), (0, "Spot")] {
                            if ui.selectable_label(row.light_type == name, name).clicked() {
                                row.light_type = name.into();
                                bridge.send_command(
                                    NativeGuiCommand::PropertySet {
                                        target_id: row.comp_id.clone(),
                                        property_path: "m_Type".into(),
                                        value: json!(val),
                                        undo_group_name: Some("Change Light Type".into()),
                                    },
                                    "Change Light Type",
                                    RefreshFlags::INSPECTOR,
                                );
                            }
                        }
                    });

                egui::ComboBox::from_id_salt(("le_mode", &row.comp_id))
                    .selected_text(&row.light_mode)
                    .width(74.0)
                    .show_ui(ui, |ui| {
                        for (val, name) in [(4, "Realtime"), (1, "Mixed"), (2, "Baked")] {
                            if ui.selectable_label(row.light_mode == name, name).clicked() {
                                row.light_mode = name.into();
                                bridge.send_command(
                                    NativeGuiCommand::PropertySet {
                                        target_id: row.comp_id.clone(),
                                        property_path: "m_Lightmapping".into(),
                                        value: json!(val),
                                        undo_group_name: Some("Change Light Mode".into()),
                                    },
                                    "Change Light Mode",
                                    RefreshFlags::INSPECTOR,
                                );
                            }
                        }
                    });

                let col_resp = ui.color_edit_button_rgba_unmultiplied(&mut row.color);
                if col_resp.changed() {
                    bridge.coalesce_command(
                        format!("le_col::{}", row.comp_id),
                        NativeGuiCommand::PropertySet {
                            target_id: row.comp_id.clone(),
                            property_path: "m_Color".into(),
                            value: json!({
                                "r": row.color[0],
                                "g": row.color[1],
                                "b": row.color[2],
                                "a": row.color[3],
                            }),
                            undo_group_name: None,
                        },
                        "Edit Light Color",
                        RefreshFlags::INSPECTOR,
                    );
                }

                let int_resp = ui.add(
                    egui::DragValue::new(&mut row.intensity)
                        .range(0.0..=100.0)
                        .speed(0.05)
                        .max_decimals(2),
                );
                if int_resp.drag_started() {
                    bridge.send_command(
                        NativeGuiCommand::UndoBeginGroup {
                            name: "Edit Light Intensity".into(),
                        },
                        "Begin Light Intensity",
                        RefreshFlags::NONE,
                    );
                }
                if int_resp.changed() {
                    let single_edit = !int_resp.dragged();
                    bridge.coalesce_command(
                        format!("le_int::{}", row.comp_id),
                        NativeGuiCommand::PropertySet {
                            target_id: row.comp_id.clone(),
                            property_path: "m_Intensity".into(),
                            value: json!(row.intensity),
                            undo_group_name: single_edit
                                .then(|| "Edit Light Intensity".to_string()),
                        },
                        "Edit Light Intensity",
                        RefreshFlags::INSPECTOR,
                    );
                }
                if int_resp.drag_stopped() {
                    bridge.send_command(
                        NativeGuiCommand::UndoEndGroup { collapse: true },
                        "End Light Intensity",
                        RefreshFlags::INSPECTOR,
                    );
                }

                if row.light_type == "Directional" {
                    ui.label(RichText::new("-").color(theme.text_3));
                } else {
                    let rng_resp = ui.add(
                        egui::DragValue::new(&mut row.range)
                            .range(0.01..=5000.0)
                            .speed(0.1)
                            .max_decimals(1),
                    );
                    if rng_resp.drag_started() {
                        bridge.send_command(
                            NativeGuiCommand::UndoBeginGroup {
                                name: "Edit Light Range".into(),
                            },
                            "Begin Light Range",
                            RefreshFlags::NONE,
                        );
                    }
                    if rng_resp.changed() {
                        let single_edit = !rng_resp.dragged();
                        bridge.coalesce_command(
                            format!("le_rng::{}", row.comp_id),
                            NativeGuiCommand::PropertySet {
                                target_id: row.comp_id.clone(),
                                property_path: "m_Range".into(),
                                value: json!(row.range),
                                undo_group_name: single_edit
                                    .then(|| "Edit Light Range".to_string()),
                            },
                            "Edit Light Range",
                            RefreshFlags::INSPECTOR,
                        );
                    }
                    if rng_resp.drag_stopped() {
                        bridge.send_command(
                            NativeGuiCommand::UndoEndGroup { collapse: true },
                            "End Light Range",
                            RefreshFlags::INSPECTOR,
                        );
                    }
                }

                egui::ComboBox::from_id_salt(("le_shd", &row.comp_id))
                    .selected_text(&row.shadows)
                    .width(66.0)
                    .show_ui(ui, |ui| {
                        for (val, name) in [(0, "None"), (1, "Hard"), (2, "Soft")] {
                            if ui.selectable_label(row.shadows == name, name).clicked() {
                                row.shadows = name.into();
                                bridge.send_command(
                                    NativeGuiCommand::PropertySet {
                                        target_id: row.comp_id.clone(),
                                        property_path: "m_Shadows.m_Type".into(),
                                        value: json!(val),
                                        undo_group_name: Some("Change Light Shadows".into()),
                                    },
                                    "Change Light Shadows",
                                    RefreshFlags::INSPECTOR,
                                );
                            }
                        }
                    });

                if ui.small_button("Focus").clicked() {
                    bridge.send_command(
                        NativeGuiCommand::EditorCameraFocus {
                            target_id: Some(row.go_id.clone()),
                        },
                        format!("Focus {}", row.go_name),
                        RefreshFlags::NONE,
                    );
                }
                ui.end_row();
            }
        });
}

fn show_light_explorer_refl_probes(
    ui: &mut Ui,
    theme: &Theme,
    state: &mut EditorState,
    bridge: &EditorBridge,
    needle: &str,
) {
    let probes = &mut state.light_explorer.reflection_probes;
    if !probes.iter().any(|r| contains_name(&r.go_name, needle)) {
        ui.label(
            RichText::new("No ReflectionProbe components found in open scenes.")
                .size(11.5)
                .color(theme.text_3),
        );
        return;
    }
    egui::Grid::new("le_rp_grid")
        .num_columns(6)
        .striped(true)
        .spacing([12.0, 4.0])
        .show(ui, |ui| {
            for hdr in ["On", "Name", "Mode", "Resolution", "Intensity", "Actions"] {
                ui.label(crate::theme::heading(hdr).size(12.).color(theme.text_3));
            }
            ui.end_row();
            for row in probes.iter_mut() {
                if !contains_name(&row.go_name, needle) {
                    continue;
                }
                if ui.checkbox(&mut row.enabled, "").changed() {
                    bridge.send_command(
                        NativeGuiCommand::ComponentSetEnabled {
                            id: row.comp_id.clone(),
                            enabled: row.enabled,
                        },
                        format!("Toggle {}", row.go_name),
                        RefreshFlags::HIERARCHY_AND_INSPECTOR,
                    );
                    bridge.request_native(NativeGuiRequest::LightExplorerState);
                }
                let is_sel = state.active_selection_id.as_deref() == Some(&row.go_id);
                if ui.selectable_label(is_sel, &row.go_name).clicked() {
                    state.active_selection_id = Some(row.go_id.clone());
                    state.selected_ids = vec![row.go_id.clone()];
                    bridge.send_command(
                        NativeGuiCommand::EditorSelectionSet {
                            clear: false,
                            ids: vec![row.go_id.clone()],
                            active_id: Some(row.go_id.clone()),
                        },
                        format!("Select {}", row.go_name),
                        RefreshFlags::INSPECTOR,
                    );
                }
                ui.label(&row.mode);
                ui.label(format!("{}", row.resolution));
                ui.label(format!("{:.2}", row.intensity));
                if ui.small_button("Focus").clicked() {
                    bridge.send_command(
                        NativeGuiCommand::EditorCameraFocus {
                            target_id: Some(row.go_id.clone()),
                        },
                        format!("Focus {}", row.go_name),
                        RefreshFlags::NONE,
                    );
                }
                ui.end_row();
            }
        });
}

fn show_light_explorer_light_probes(
    ui: &mut Ui,
    theme: &Theme,
    state: &mut EditorState,
    bridge: &EditorBridge,
    needle: &str,
) {
    let groups = &mut state.light_explorer.light_probes;
    if !groups.iter().any(|r| contains_name(&r.go_name, needle)) {
        ui.label(
            RichText::new("No LightProbeGroup components found in open scenes.")
                .size(11.5)
                .color(theme.text_3),
        );
        return;
    }
    egui::Grid::new("le_lp_grid")
        .num_columns(4)
        .striped(true)
        .spacing([12.0, 4.0])
        .show(ui, |ui| {
            for hdr in ["On", "Name", "Probes", "Actions"] {
                ui.label(crate::theme::heading(hdr).size(12.).color(theme.text_3));
            }
            ui.end_row();
            for row in groups.iter_mut() {
                if !contains_name(&row.go_name, needle) {
                    continue;
                }
                if ui.checkbox(&mut row.enabled, "").changed() {
                    bridge.send_command(
                        NativeGuiCommand::ComponentSetEnabled {
                            id: row.comp_id.clone(),
                            enabled: row.enabled,
                        },
                        format!("Toggle {}", row.go_name),
                        RefreshFlags::HIERARCHY_AND_INSPECTOR,
                    );
                    bridge.request_native(NativeGuiRequest::LightExplorerState);
                }
                if ui
                    .selectable_label(
                        state.active_selection_id.as_deref() == Some(&row.go_id),
                        &row.go_name,
                    )
                    .clicked()
                {
                    state.active_selection_id = Some(row.go_id.clone());
                    state.selected_ids = vec![row.go_id.clone()];
                    bridge.send_command(
                        NativeGuiCommand::EditorSelectionSet {
                            clear: false,
                            ids: vec![row.go_id.clone()],
                            active_id: Some(row.go_id.clone()),
                        },
                        format!("Select {}", row.go_name),
                        RefreshFlags::INSPECTOR,
                    );
                }
                ui.label(row.probe_count.to_string());
                if ui.small_button("Focus").clicked() {
                    bridge.send_command(
                        NativeGuiCommand::EditorCameraFocus {
                            target_id: Some(row.go_id.clone()),
                        },
                        format!("Focus {}", row.go_name),
                        RefreshFlags::NONE,
                    );
                }
                ui.end_row();
            }
        });
}

fn show_light_explorer_emissives(
    ui: &mut Ui,
    theme: &Theme,
    state: &mut EditorState,
    bridge: &EditorBridge,
    needle: &str,
) {
    let mut filtered = state
        .light_explorer
        .emissives
        .iter()
        .filter(|r| contains_name(&r.go_name, needle))
        .peekable();
    if filtered.peek().is_none() {
        ui.label(
            RichText::new("No Static Emissive MeshRenderers found in open scenes.")
                .size(11.5)
                .color(theme.text_3),
        );
        return;
    }
    egui::Grid::new("le_em_grid")
        .num_columns(4)
        .striped(true)
        .spacing([12.0, 4.0])
        .show(ui, |ui| {
            for hdr in ["GameObject", "Material", "Emission", "Actions"] {
                ui.label(crate::theme::heading(hdr).size(12.).color(theme.text_3));
            }
            ui.end_row();
            for row in filtered {
                if ui
                    .selectable_label(
                        state.active_selection_id.as_deref() == Some(&row.go_id),
                        &row.go_name,
                    )
                    .clicked()
                {
                    state.active_selection_id = Some(row.go_id.clone());
                    state.selected_ids = vec![row.go_id.clone()];
                    bridge.send_command(
                        NativeGuiCommand::EditorSelectionSet {
                            clear: false,
                            ids: vec![row.go_id.clone()],
                            active_id: Some(row.go_id.clone()),
                        },
                        format!("Select {}", row.go_name),
                        RefreshFlags::INSPECTOR,
                    );
                }
                ui.label(&row.material_name);
                let col = Color32::from_rgb(
                    (row.emission_color[0].clamp(0.0, 1.0) * 255.0) as u8,
                    (row.emission_color[1].clamp(0.0, 1.0) * 255.0) as u8,
                    (row.emission_color[2].clamp(0.0, 1.0) * 255.0) as u8,
                );
                let (r, _) = ui.allocate_exact_size(vec2(26.0, 12.0), Sense::hover());
                ui.painter().rect_filled(r, CornerRadius::same(2), col);
                if ui.small_button("Focus").clicked() {
                    bridge.send_command(
                        NativeGuiCommand::EditorCameraFocus {
                            target_id: Some(row.go_id.clone()),
                        },
                        format!("Focus {}", row.go_name),
                        RefreshFlags::NONE,
                    );
                }
                ui.end_row();
            }
        });
}
