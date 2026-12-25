//! Multi-object shared component grouping and collapsible Component cards with
//! Unity-ordered headers, context menus, custom IMGUI/UITK editors, and built-in/generic bodies.

use crate::{
    bridge::{EditorBridge, NativeGuiCommand, NativeGuiRequest, RefreshFlags},
    imgui_stream,
    panels::{
        builtin_inspectors,
        property_drawers::{self, ObjectPingRequest, PropTarget},
    },
    state::{EditorState, GameObjectNode},
    theme::Theme,
    widgets::{self, IconKind},
};
use egui::{Margin, RichText, Sense, Ui, vec2};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

use super::{EnabledGroupState, SharedComponentGroup, component_icon, handle_object_ping};

/// Computes the intersection of components present on ALL selected GameObjects (matching by
/// component `type_name` and occurrence index, preserving the primary GameObject's order).
pub(crate) fn collect_shared_component_groups<'a>(
    nodes: &'a [GameObjectNode],
) -> Vec<SharedComponentGroup<'a>> {
    let Some(first) = nodes.first() else {
        return Vec::new();
    };
    if nodes.len() == 1 {
        return first
            .components
            .iter()
            .enumerate()
            .map(|(idx, c)| SharedComponentGroup {
                primary: c,
                primary_index: idx,
                comp_ids: vec![c.id.clone()],
                enabled_state: match c.enabled {
                    Some(b) => EnabledGroupState::Uniform(b),
                    None => EnabledGroupState::NotToggleable,
                },
            })
            .collect();
    }

    let mut out = Vec::new();
    let mut type_occurrence: HashMap<&str, usize> = HashMap::new();
    for (idx, c) in first.components.iter().enumerate() {
        let occ = {
            let entry = type_occurrence.entry(c.type_name.as_str()).or_insert(0);
            let cur = *entry;
            *entry += 1;
            cur
        };

        let mut matched_ids = Vec::with_capacity(nodes.len());
        matched_ids.push(c.id.clone());
        let mut enabled_state = match c.enabled {
            Some(b) => EnabledGroupState::Uniform(b),
            None => EnabledGroupState::NotToggleable,
        };
        let mut all_present = true;

        for other in &nodes[1..] {
            let found = other
                .components
                .iter()
                .filter(|oc| oc.type_name == c.type_name)
                .nth(occ);
            if let Some(oc) = found {
                matched_ids.push(oc.id.clone());
                enabled_state = match (enabled_state, oc.enabled) {
                    (EnabledGroupState::Uniform(a), Some(b)) if a == b => {
                        EnabledGroupState::Uniform(a)
                    }
                    (EnabledGroupState::Uniform(_), Some(_))
                    | (EnabledGroupState::Mixed, Some(_)) => EnabledGroupState::Mixed,
                    _ => EnabledGroupState::NotToggleable,
                };
            } else {
                all_present = false;
                break;
            }
        }

        if all_present {
            out.push(SharedComponentGroup {
                primary: c,
                primary_index: idx,
                comp_ids: matched_ids,
                enabled_state,
            });
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
pub(super) fn show_component_card(
    ui: &mut Ui,
    state: &mut EditorState,
    bridge: &EditorBridge,
    theme: &Theme,
    go_id: &str,
    all_go_ids: &[String],
    is_prefab_instance: bool,
    group: &SharedComponentGroup<'_>,
    total_comps: usize,
    overridden_paths: Option<&HashSet<String>>,
    available_layers: &[(i32, String)],
) {
    let comp = group.primary;
    let comp_id = comp.id.clone();
    let extra_comp_ids: &[String] = if group.comp_ids.len() > 1 {
        &group.comp_ids[1..]
    } else {
        &[]
    };
    let is_multi = !extra_comp_ids.is_empty();
    let is_debug = state.inspector_debug_mode;
    let collapsed = state.inspector_collapsed_comps.contains(&comp_id);
    let custom_gui = if !is_debug {
        state
            .inspected_custom_gui
            .get(&comp_id)
            .filter(|g| g.has_custom_editor && g.error.is_none() && !g.commands.is_empty())
            .cloned()
    } else {
        None
    };
    let has_custom = custom_gui.is_some();

    let can_move_up = !is_multi && group.primary_index > 1;
    let can_move_down = !is_multi && group.primary_index + 1 < total_comps;
    let can_paste_values = state
        .inspector_clipboard
        .as_ref()
        .is_some_and(|(t, _)| t == &comp.type_name);
    let can_paste_as_new = state.inspector_clipboard.is_some();
    let script_asset_path = state
        .find_script_asset_path(&comp.short_name)
        .map(str::to_owned);

    let mut toggle_collapse = false;
    let mut action_remove = false;
    let mut action_move_up = false;
    let mut action_move_down = false;
    let mut action_copy = false;
    let mut action_paste_values = false;
    let mut action_paste_as_new = false;
    let mut action_reset = false;
    let mut action_find_refs = false;
    let mut action_edit_script = false;

    let card_avail_w = ui.available_width().max(120.0);
    egui::Frame::NONE.fill(theme.panel).show(ui, |ui| {
        let card_inner_w = card_avail_w;
        ui.set_min_width(card_inner_w);
        ui.set_max_width(card_inner_w);
        ui.spacing_mut().item_spacing.y = 0.;
        // Component Card Header (Unity layout: Chevron | Icon | Enabled checkbox LEFT of title | Title | Custom badge | ⋮)
        egui::Frame::NONE
            .fill(theme.elevated)
            .inner_margin(Margin::symmetric(10, 4))
            .show(ui, |ui| {
                let hdr_w = (card_inner_w - 20.0).max(100.0);
                ui.set_min_width(hdr_w);
                ui.set_max_width(hdr_w);
                ui.allocate_ui_with_layout(
                    vec2(hdr_w, 20.0),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.set_min_height(20.0);
                        ui.set_max_height(20.0);
                        ui.spacing_mut().item_spacing.x = 6.;
                        let chev = if collapsed {
                            IconKind::ChevronRight
                        } else {
                            IconKind::ChevronDown
                        };
                        let chev_resp = widgets::icon_widget(ui, 12.0, chev, theme.text_3)
                            .interact(Sense::click());
                        let (c_ico, c_col) = component_icon(&comp.short_name, theme);
                        widgets::icon_widget(ui, 16.0, c_ico, c_col);

                        // Unity places the Enabled checkbox to the LEFT of the component title.
                        match group.enabled_state {
                            EnabledGroupState::Uniform(mut enabled) => {
                                if ui
                                    .checkbox(&mut enabled, "")
                                    .on_hover_text("Component enabled")
                                    .changed()
                                {
                                    send_component_enabled_all(
                                        bridge,
                                        &group.comp_ids,
                                        enabled,
                                        &comp.short_name,
                                    );
                                }
                            }
                            EnabledGroupState::Mixed => {
                                let mut enabled = false;
                                if widgets::checkbox_mixed(ui, theme, &mut enabled, true, "")
                                    .on_hover_text("Component enabled (mixed)")
                                    .changed()
                                {
                                    send_component_enabled_all(
                                        bridge,
                                        &group.comp_ids,
                                        enabled,
                                        &comp.short_name,
                                    );
                                }
                            }
                            EnabledGroupState::NotToggleable => {}
                        }

                        let title_max_w =
                            (ui.available_width() - if has_custom { 76. } else { 28. }).max(40.);
                        let title_resp = ui
                            .allocate_ui_with_layout(
                                vec2(title_max_w, 18.0),
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    ui.set_max_width(title_max_w);
                                    ui.add(
                                        egui::Label::new(
                                            crate::theme::heading(
                                                &property_drawers::pretty_prop_label(
                                                    &comp.short_name,
                                                ),
                                            )
                                            .color(theme.text),
                                        )
                                        .truncate()
                                        .sense(Sense::click()),
                                    )
                                },
                            )
                            .inner;
                        if chev_resp.clicked() || title_resp.clicked() {
                            toggle_collapse = true;
                        }

                        if has_custom {
                            ui.label(RichText::new("Custom").size(9.5).color(theme.sem_prefab));
                        }

                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let button =
                                widgets::icon_widget(ui, 16., IconKind::DotsVertical, theme.text_2)
                                    .interact(Sense::click());

                            egui::Popup::menu(&button).show(|ui| {
                                if ui.button("Reset").clicked() {
                                    action_reset = true;
                                    ui.close();
                                }
                                ui.separator();
                                if ui
                                    .add_enabled(
                                        comp.short_name != "Transform"
                                            && comp.short_name != "RectTransform",
                                        egui::Button::new("Remove Component"),
                                    )
                                    .clicked()
                                {
                                    action_remove = true;
                                    ui.close();
                                }
                                ui.separator();
                                if ui
                                    .add_enabled(can_move_up, egui::Button::new("Move Up"))
                                    .clicked()
                                {
                                    action_move_up = true;
                                    ui.close();
                                }
                                if ui
                                    .add_enabled(can_move_down, egui::Button::new("Move Down"))
                                    .clicked()
                                {
                                    action_move_down = true;
                                    ui.close();
                                }
                                ui.separator();
                                if ui.button("Copy Component").clicked() {
                                    action_copy = true;
                                    ui.close();
                                }
                                if ui
                                    .add_enabled(
                                        can_paste_as_new,
                                        egui::Button::new("Paste Component As New"),
                                    )
                                    .clicked()
                                {
                                    action_paste_as_new = true;
                                    ui.close();
                                }
                                if ui
                                    .add_enabled(
                                        can_paste_values,
                                        egui::Button::new("Paste Component Values"),
                                    )
                                    .clicked()
                                {
                                    action_paste_values = true;
                                    ui.close();
                                }
                                ui.separator();
                                if script_asset_path.is_some() && ui.button("Edit Script").clicked()
                                {
                                    action_edit_script = true;
                                    ui.close();
                                }
                                if ui.button("Find References In Scene").clicked() {
                                    action_find_refs = true;
                                    ui.close();
                                }
                                if is_prefab_instance {
                                    ui.separator();
                                    if ui.button("Apply Component to Prefab").clicked() {
                                        bridge.send_command(
                                            NativeGuiCommand::PrefabOverrideApply {
                                                id: go_id.into(),
                                                target_id: Some(comp_id.clone()),
                                                property_path: None,
                                            },
                                            "Apply Component Override",
                                            RefreshFlags::new(true, true, true),
                                        );
                                        ui.close();
                                    }
                                    if ui.button("Revert Component Overrides").clicked() {
                                        bridge.send_command(
                                            NativeGuiCommand::PrefabOverrideRevert {
                                                id: go_id.into(),
                                                target_id: Some(comp_id.clone()),
                                                property_path: None,
                                            },
                                            "Revert Component Override",
                                            RefreshFlags::new(true, true, false),
                                        );
                                        ui.close();
                                    }
                                }
                            });
                        });
                    },
                );
            });

        // Component Card Body
        if !collapsed {
            egui::Frame::NONE
                .inner_margin(Margin::symmetric(10, 6))
                .show(ui, |ui| {
                    let body_w = (card_inner_w - 20.0).max(100.0);
                    state.inspector_body_width = body_w;
                    ui.set_min_width(body_w);
                    ui.set_max_width(body_w);
                    ui.spacing_mut().item_spacing.y =
                        crate::theme::PROPERTY_PITCH - crate::theme::FIELD_HEIGHT;

                    if is_debug && let Some(meta) = state.inspected_component_meta.get(&comp_id) {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!("Instance ID: {}", meta.primary_instance_id))
                                    .size(10.0)
                                    .monospace()
                                    .color(theme.text_3),
                            );
                            ui.separator();
                            ui.label(
                                RichText::new(format!(
                                    "Local FileID: {}",
                                    meta.primary_local_file_id
                                ))
                                .size(10.0)
                                .monospace()
                                .color(theme.text_3),
                            );
                        });
                    }

                    if let Some(stream) = custom_gui {
                        if let Some(err) = &stream.error {
                            ui.colored_label(theme.sem_err, err);
                        }
                        let mut events = imgui_stream::render_gui_stream_with_textures(
                            ui,
                            theme,
                            &comp_id,
                            &stream.commands,
                            &mut state.inspector_custom_foldouts,
                            &state.custom_gui_texture_ids,
                        );
                        let extra_instance_ids: Vec<i32> = extra_comp_ids
                            .iter()
                            .filter_map(|cid| crate::bridge::parse_instance_id_from_handle(cid))
                            .collect();
                        property_drawers::handle_picker_event(
                            &mut events,
                            &mut state.object_picker,
                            bridge,
                            || crate::state::PickerTarget::Inspector {
                                go_id: go_id.to_string(),
                                comp_id: comp_id.clone(),
                                extra_instance_ids: extra_instance_ids.clone(),
                            },
                        );
                        if !events.is_empty() {
                            bridge.request_native(
                                crate::bridge::NativeGuiRequest::InspectorCustomGuiEvents {
                                    go_id: go_id.to_string(),
                                    instance_id: crate::bridge::parse_instance_id_from_handle(
                                        &comp_id,
                                    )
                                    .unwrap_or(0),
                                    extra_instance_ids,
                                    view_width: body_w,
                                    comp_id: comp_id.clone(),
                                    events,
                                },
                            );
                        }
                    } else if let Some(props) = state.inspected_component_props.get_mut(&comp_id) {
                        if props.is_empty() {
                            ui.label(
                                RichText::new("No serialized properties.")
                                    .size(10.5)
                                    .italics()
                                    .color(theme.text_3),
                            );
                        } else {
                            let target = PropTarget::Component {
                                go_id,
                                comp_id: &comp_id,
                                extra_comp_ids,
                                comp_type: &comp.type_name,
                                is_prefab_instance,
                            };
                            let used_builtin = !is_debug
                                && builtin_inspectors::try_draw_builtin_component_body(
                                    ui,
                                    theme,
                                    &comp.type_name,
                                    props,
                                    target,
                                    overridden_paths,
                                    available_layers,
                                    &mut state.object_picker,
                                    &mut state.active_live_drag,
                                    &mut state.editing_collider_comp_id,
                                    bridge,
                                );
                            if !used_builtin {
                                for prop in props.iter_mut() {
                                    if !is_debug
                                        && (prop.is_hidden_in_inspector
                                            || matches!(
                                                prop.name.as_str(),
                                                "m_Enabled" | "m_GameObject" | "m_Script"
                                            ))
                                    {
                                        continue;
                                    }
                                    property_drawers::draw_serialized_prop(
                                        ui,
                                        theme,
                                        prop,
                                        target,
                                        overridden_paths,
                                        available_layers,
                                        &mut state.object_picker,
                                        &mut state.active_live_drag,
                                        bridge,
                                    );
                                }
                            }
                        }
                    } else {
                        ui.label(
                            RichText::new("Loading properties...")
                                .size(10.5)
                                .color(theme.text_3),
                        );
                    }
                });
        }
    });

    if toggle_collapse {
        if collapsed {
            state.inspector_collapsed_comps.remove(&comp_id);
        } else {
            state.inspector_collapsed_comps.insert(comp_id.clone());
        }
    }

    if action_remove {
        if group.comp_ids.len() > 1 {
            bridge.send_command(
                NativeGuiCommand::UndoBeginGroup {
                    name: format!("Remove {}", comp.short_name),
                },
                "Begin Remove",
                RefreshFlags::NONE,
            );
            for cid in &group.comp_ids {
                bridge.send_command(
                    NativeGuiCommand::ComponentRemove { id: cid.clone() },
                    format!("Remove {}", comp.short_name),
                    RefreshFlags::NONE,
                );
            }
            bridge.send_command(
                NativeGuiCommand::UndoEndGroup { collapse: true },
                "End Remove",
                RefreshFlags::new(true, true, false),
            );
        } else {
            bridge.send_command(
                NativeGuiCommand::ComponentRemove { id: comp_id },
                format!("Remove {}", comp.short_name),
                RefreshFlags::new(true, true, false),
            );
        }
    } else if action_move_up {
        bridge.send_command(
            NativeGuiCommand::ComponentReorder {
                id: comp_id,
                direction: "up".into(),
            },
            format!("Move {} Up", comp.short_name),
            RefreshFlags::new(true, true, false),
        );
    } else if action_move_down {
        bridge.send_command(
            NativeGuiCommand::ComponentReorder {
                id: comp_id,
                direction: "down".into(),
            },
            format!("Move {} Down", comp.short_name),
            RefreshFlags::new(true, true, false),
        );
    } else if action_copy {
        if let Some(props) = state.inspected_component_props.get(&comp_id).cloned() {
            state.inspector_clipboard = Some((comp.type_name.clone(), props));
            state.inspector_clipboard_source_id = Some(comp_id);
            state.toast(format!("Copied {} values", comp.short_name));
        }
    } else if action_paste_as_new {
        if let Some((clip_type, clip_props)) = state.inspector_clipboard.clone() {
            let fallback_props: Vec<(String, Value)> = clip_props
                .into_iter()
                .filter(|p| {
                    !matches!(
                        p.name.as_str(),
                        "m_Script" | "m_GameObject" | "m_ObjectHideFlags"
                    )
                })
                .map(|p| (p.property_path, p.value))
                .collect();
            bridge.send_command(
                NativeGuiCommand::ComponentPasteAsNew {
                    game_object_ids: all_go_ids.to_vec(),
                    type_name: clip_type.clone(),
                    source_comp_id: state.inspector_clipboard_source_id.clone(),
                    fallback_props,
                },
                format!(
                    "Paste {} As New",
                    clip_type.rsplit('.').next().unwrap_or(&clip_type)
                ),
                RefreshFlags::new(true, true, false),
            );
            state.toast(format!(
                "Pasted {} as new component",
                clip_type.rsplit('.').next().unwrap_or(&clip_type)
            ));
        }
    } else if action_paste_values {
        if let Some((clip_type, clip_props)) = state.inspector_clipboard.clone()
            && clip_type == comp.type_name
        {
            bridge.send_command(
                NativeGuiCommand::UndoBeginGroup {
                    name: format!("Paste {} Values", comp.short_name),
                },
                "Begin Paste Values",
                RefreshFlags::NONE,
            );
            for prop in clip_props {
                if matches!(
                    prop.name.as_str(),
                    "m_Script" | "m_Enabled" | "m_GameObject" | "m_ObjectHideFlags"
                ) {
                    continue;
                }
                if group.comp_ids.len() > 1 {
                    bridge.send_command(
                        NativeGuiCommand::MultiPropertySet {
                            target_ids: group.comp_ids.clone(),
                            property_path: prop.property_path,
                            value: prop.value,
                            undo_group_name: None,
                        },
                        format!("Paste {}", comp.short_name),
                        RefreshFlags::NONE,
                    );
                } else {
                    bridge.send_command(
                        NativeGuiCommand::PropertySet {
                            target_id: comp_id.clone(),
                            property_path: prop.property_path,
                            value: prop.value,
                            undo_group_name: None,
                        },
                        format!("Paste {}", comp.short_name),
                        RefreshFlags::NONE,
                    );
                }
            }
            bridge.send_command(
                NativeGuiCommand::UndoEndGroup { collapse: true },
                "End Paste Values",
                RefreshFlags::new(false, true, false),
            );
            state.toast(format!("Pasted {} values", comp.short_name));
        }
    } else if action_reset {
        bridge.send_command(
            NativeGuiCommand::ComponentReset {
                comp_ids: group.comp_ids.clone(),
            },
            format!("Reset {}", comp.short_name),
            RefreshFlags::new(false, true, false),
        );
        state.toast(format!("Reset {}", comp.short_name));
    } else if action_find_refs {
        bridge.request_native(NativeGuiRequest::FindReferencesInScene {
            target_id: comp_id,
            label: comp.short_name.clone(),
        });
    } else if action_edit_script && let Some(script_path) = script_asset_path {
        handle_object_ping(
            state,
            ObjectPingRequest::AssetPath {
                path: script_path,
                name: format!("{}.cs", comp.short_name),
            },
        );
    }
}

fn send_component_enabled_all(
    bridge: &EditorBridge,
    comp_ids: &[String],
    enabled: bool,
    short_name: &str,
) {
    if comp_ids.len() == 1 {
        bridge.send_command(
            NativeGuiCommand::ComponentSetEnabled {
                id: comp_ids[0].clone(),
                enabled,
            },
            format!("Toggle {short_name}"),
            RefreshFlags::new(true, true, false),
        );
    } else {
        bridge.send_command(
            NativeGuiCommand::UndoBeginGroup {
                name: format!("Toggle {short_name}"),
            },
            "Begin Toggle",
            RefreshFlags::NONE,
        );
        for cid in comp_ids {
            bridge.send_command(
                NativeGuiCommand::ComponentSetEnabled {
                    id: cid.clone(),
                    enabled,
                },
                format!("Toggle {short_name}"),
                RefreshFlags::NONE,
            );
        }
        bridge.send_command(
            NativeGuiCommand::UndoEndGroup { collapse: true },
            "End Toggle",
            RefreshFlags::new(true, true, false),
        );
    }
}
