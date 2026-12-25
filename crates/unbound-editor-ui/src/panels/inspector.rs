//! Unity-style Inspector panel supporting single & multi-object GameObject headers,
//! Normal/Debug mode, `StaticEditorFlags` bitmask dropdown, icon preset picker, Prefab
//! instance bars & overrides, collapsible Component cards with Unity-ordered headers,
//! true `ComponentReset`, `Paste Component As New`, `Find References In Scene`,
//! C# `[CustomEditor]` IMGUI/UI Toolkit streams, Material sub-inspectors, real
//! `TypeCache`-backed fuzzy `Add Component` anchored popup, and Asset inspection.

mod add_component;
mod asset;
mod component_card;
mod gameobject;
mod prefab;
#[cfg(test)]
mod tests;

pub use add_component::{PopupKeyAction, fuzzy_score_component, step_popup_keyboard_nav};
pub(crate) use component_card::collect_shared_component_groups;
pub use gameobject::{
    ALL_STATIC_EDITOR_FLAGS, STATIC_EDITOR_FLAGS, static_editor_flags_toggle_masks,
};

use crate::{
    bridge::{EditorBridge, NativeGuiCommand, RefreshFlags},
    layout::EditorTab,
    panels::property_drawers::{self, InspectorDragPayload, ObjectPingRequest},
    state::{ComponentSummary, EditorState, GameObjectNode, PendingChildrenConfirm},
    theme::Theme,
    widgets::{self, IconKind},
};
use egui::{Color32, Margin, RichText, Stroke, Ui, vec2};
use std::time::Instant;

/// Tri-state enabled value across a multi-object shared component group.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EnabledGroupState {
    NotToggleable,
    Uniform(bool),
    Mixed,
}

/// Shared component aligned across 1 or more selected GameObjects.
pub(crate) struct SharedComponentGroup<'a> {
    pub primary: &'a ComponentSummary,
    pub primary_index: usize,
    pub comp_ids: Vec<String>,
    pub enabled_state: EnabledGroupState,
}

pub(crate) fn toggle_lock(state: &mut EditorState) {
    state.inspector_locked_id = if state.inspector_lock {
        None
    } else {
        state.effective_inspected_go_id().map(str::to_owned)
    };
    state.inspector_lock = state.inspector_locked_id.is_some();
    state.inspector_dirty = true;
}

pub(crate) fn header_controls(ui: &mut Ui, state: &mut EditorState) {
    let theme = state.theme.clone();
    if state.inspector_debug_mode {
        widgets::pill_badge(
            ui,
            theme.sem_warn.linear_multiply(0.22),
            theme.sem_warn,
            theme.sem_warn.linear_multiply(0.55),
            "Debug",
            true,
        );
    }
    if widgets::small_action(
        ui,
        &theme,
        if state.inspector_lock {
            IconKind::Lock
        } else {
            IconKind::Unlock
        },
        "Lock Inspector to selection",
        state.inspector_lock,
    )
    .clicked()
    {
        toggle_lock(state);
    }
    if widgets::small_action(ui, &theme, IconKind::Refresh, "Refresh Inspector", false).clicked() {
        state.inspector_dirty = true;
    }
    let menu_btn = widgets::small_action(
        ui,
        &theme,
        IconKind::DotsVertical,
        "Inspector Mode (Normal / Debug)",
        state.inspector_debug_mode,
    );
    egui::Popup::menu(&menu_btn).show(|ui| {
        if ui
            .selectable_label(!state.inspector_debug_mode, "Normal")
            .clicked()
        {
            if state.inspector_debug_mode {
                state.inspector_debug_mode = false;
                state.inspector_dirty = true;
            }
            ui.close();
        }
        if ui
            .selectable_label(state.inspector_debug_mode, "Debug")
            .clicked()
        {
            if !state.inspector_debug_mode {
                state.inspector_debug_mode = true;
                state.inspector_dirty = true;
            }
            ui.close();
        }
    });
}

pub fn show(ui: &mut Ui, state: &mut EditorState, bridge: &EditorBridge) {
    let theme = state.theme.clone();

    // Expose active Hierarchy / Project drag payload to ObjectField drawers for this frame.
    let drag_payload = if let Some(ref drag_id) = state.hierarchy_drag_id {
        state
            .find_gameobject(drag_id)
            .map(|go| InspectorDragPayload::HierarchyObject {
                id: go.id.clone(),
                name: go.name.clone(),
                component_short_names: go.components.iter().map(|c| c.short_name.clone()).collect(),
                component_full_names: go.components.iter().map(|c| c.type_name.clone()).collect(),
            })
    } else if let Some(ref sub) = state.project_drag_sub_asset {
        Some(InspectorDragPayload::ProjectSubAsset {
            object_id: sub.object_id.clone(),
            path: sub.asset_path.clone(),
            name: sub.name.clone(),
            asset_type: sub.type_name.clone(),
            short_type: sub.short_type.clone(),
        })
    } else if let Some(ref drag_path) = state.project_drag_asset {
        let (asset_type, short_type) = state
            .find_asset_by_path(drag_path)
            .map(|a| (a.asset_type.clone(), a.short_type.clone()))
            .unwrap_or_else(|| ("Object".into(), "Object".into()));
        Some(InspectorDragPayload::ProjectAsset {
            path: drag_path.clone(),
            asset_type,
            short_type,
        })
    } else {
        None
    };
    property_drawers::set_frame_drag_payload(ui.ctx(), drag_payload);

    let mut any_has_children = false;
    let inspected_gos: Vec<GameObjectNode> = state
        .effective_inspected_go_ids()
        .iter()
        .filter_map(|id| {
            let node = state.find_gameobject(id)?;
            any_has_children |= !node.children.is_empty();
            Some(node.clone_shallow())
        })
        .collect();

    let preview_asset_path = if inspected_gos.is_empty() {
        state
            .selected_asset_path
            .as_ref()
            .filter(|p| super::preview_pane::asset_has_preview_pane(state, p))
            .cloned()
    } else {
        None
    };

    let avail_total_h = ui.available_height().max(220.0);
    let scroll_max_h = if preview_asset_path.is_some() {
        let reserved = if state.asset_preview.expanded {
            let max_pv = (avail_total_h - 140.0).clamp(
                crate::state::AssetPreviewState::MIN_HEIGHT,
                crate::state::AssetPreviewState::MAX_HEIGHT,
            );
            state
                .asset_preview
                .height
                .clamp(crate::state::AssetPreviewState::MIN_HEIGHT, max_pv)
                + 8.0
        } else {
            32.0
        };
        (avail_total_h - reserved).max(110.0)
    } else {
        avail_total_h
    };

    let staged = inspected_gos.is_empty()
        && state
            .selected_asset_path
            .as_deref()
            .is_some_and(|path| super::asset_inspectors::has_staged_settings(state, path));
    let mut scroll = egui::ScrollArea::vertical()
        .id_salt("inspector_main_scroll")
        .auto_shrink([false, false]);
    if staged {
        scroll = scroll.max_height((scroll_max_h - 42.).max(60.));
    } else if preview_asset_path.is_some() {
        scroll = scroll.max_height(scroll_max_h);
    }

    scroll.show(ui, |ui| {
        let avail_w = ui.available_width().max(120.0);
        ui.set_max_width(avail_w);
        egui::Frame::NONE.inner_margin(Margin::ZERO).show(ui, |ui| {
            let inner_w = avail_w;
            ui.set_min_width(inner_w);
            ui.set_max_width(inner_w);
            ui.spacing_mut().item_spacing.y = 4.0;
            if !inspected_gos.is_empty() {
                gameobject::show_gameobject_inspector(
                    ui,
                    state,
                    bridge,
                    &theme,
                    &inspected_gos,
                    any_has_children,
                );
            } else if let Some(asset_path) = state.selected_asset_path.clone() {
                asset::show_asset_inspector(ui, state, bridge, &theme, &asset_path);
            } else {
                ui.add_space(36.0);
                ui.vertical_centered(|ui| {
                    widgets::icon_widget(ui, 28.0, IconKind::Cube, theme.text_3);
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new("Nothing Selected")
                            .size(12.5)
                            .strong()
                            .color(theme.text_2),
                    );
                    ui.add(
                        egui::Label::new(
                            RichText::new(
                                "Select a GameObject in Hierarchy or an Asset in Project.",
                            )
                            .size(11.0)
                            .color(theme.text_3),
                        )
                        .wrap(),
                    );
                });
            }

            // Inline Find References In Scene results card (if active)
            show_find_references_card(ui, state, bridge, &theme);
        });
    });

    if staged
        && let Some(path) = state.selected_asset_path.clone()
        && super::asset_inspectors::has_staged_settings(state, &path)
    {
        super::asset_inspectors::show_revert_apply_bar(ui, state, bridge, &theme, &path);
    }
    // Resizable Live GPU Bottom Preview Pane docked at the bottom of the Inspector.
    if let Some(asset_path) = preview_asset_path {
        super::preview_pane::show(ui, state, bridge, &theme, &asset_path, avail_total_h);
    }

    // Process ObjectField ping clicks and drop consumption.
    let (ping_req, drop_consumed) = property_drawers::take_frame_object_field_events(ui.ctx());
    if drop_consumed {
        state.project_drag_asset = None;
        state.project_drag_sub_asset = None;
        state.hierarchy_drag_id = None;
    }
    if let Some(ping) = ping_req {
        handle_object_ping(state, ping);
    }

    // Recursive children confirmation modal (Layer / StaticEditorFlags)
    show_children_confirm_modal(ui.ctx(), state, bridge, &theme);
}

pub(super) fn handle_object_ping(state: &mut EditorState, ping: ObjectPingRequest) {
    match ping {
        ObjectPingRequest::AssetPath { path, name } => {
            if let Some((parent, _)) = path.rsplit_once('/') {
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
            state.project_ping_path = Some((path.clone(), Instant::now()));
            state.open_tab(EditorTab::Project);
            state.toast(format!("Pinged {name}"));
        }
        ObjectPingRequest::SceneInstance { instance_id, name } => {
            let target_go_id = state
                .all_gameobjects_flat()
                .into_iter()
                .find(|go| {
                    go.instance_id == instance_id
                        || go.components.iter().any(|c| {
                            crate::bridge::parse_instance_id_from_handle(&c.id)
                                == Some(instance_id as i32)
                        })
                })
                .map(|go| go.id.clone());
            if let Some(go_id) = target_go_id {
                state.reveal_in_hierarchy(&go_id);
                state.hierarchy_ping_id = Some((go_id, Instant::now()));
                state.open_tab(EditorTab::Hierarchy);
                state.toast(format!("Pinged {name}"));
            }
        }
    }
}

fn show_find_references_card(
    ui: &mut Ui,
    state: &mut EditorState,
    bridge: &EditorBridge,
    theme: &Theme,
) {
    let Some((label, matches)) = state.inspector_find_refs_results.clone() else {
        return;
    };
    let mut close = false;
    let mut select_id: Option<String> = None;

    ui.add_space(6.0);
    egui::Frame::NONE
        .fill(theme.elevated)
        .stroke(Stroke::new(1.0, theme.sem_prefab.linear_multiply(0.5)))
        .corner_radius(theme.small_radius())
        .inner_margin(Margin::same(8))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("References to {label} ({})", matches.len()))
                        .size(11.0)
                        .strong()
                        .color(theme.sem_prefab),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("×").clicked() {
                        close = true;
                    }
                });
            });
            ui.separator();
            for m in &matches {
                if ui
                    .add(
                        egui::Button::new(
                            RichText::new(format!(
                                "{}  ({}.{})",
                                m.path, m.component_name, m.property_path
                            ))
                            .size(10.5)
                            .color(theme.text),
                        )
                        .frame(false),
                    )
                    .clicked()
                {
                    select_id = Some(m.id.clone());
                }
            }
        });

    if close {
        state.inspector_find_refs_results = None;
    }
    if let Some(id) = select_id {
        state.reveal_in_hierarchy(&id);
        state.selected_ids = vec![id.clone()];
        state.active_selection_id = Some(id.clone());
        bridge.send_command(
            NativeGuiCommand::EditorSelectionSet {
                clear: false,
                ids: vec![id],
                active_id: None,
            },
            "Select Referencing Object",
            RefreshFlags::new(false, true, false),
        );
    }
}

fn show_children_confirm_modal(
    ctx: &egui::Context,
    state: &mut EditorState,
    bridge: &EditorBridge,
    theme: &Theme,
) {
    let Some(pending) = state.pending_children_confirm.clone() else {
        return;
    };
    let (title, body) = match &pending {
        PendingChildrenConfirm::Layer { layer_name, .. } => (
            "Change Layer",
            format!("Do you want to set layer to {layer_name} for all child objects as well?"),
        ),
        PendingChildrenConfirm::StaticFlags { label, .. } => (
            "Change Static Flags",
            format!("Do you want to update {label} for all child objects as well?"),
        ),
    };

    let mut decision: Option<Option<bool>> = None;
    egui::Window::new(title)
        .id(egui::Id::NULL.with("unbound_children_confirm_modal"))
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, vec2(0.0, 0.0))
        .show(ctx, |ui| {
            ui.set_max_width(340.0);
            ui.label(RichText::new(&body).size(11.5).color(theme.text));
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui.button("Yes, change children").clicked() {
                    decision = Some(Some(true));
                }
                if ui.button("No, this object only").clicked() {
                    decision = Some(Some(false));
                }
                if ui.button("Cancel").clicked() {
                    decision = Some(None);
                }
            });
        });

    if let Some(choice) = decision {
        state.pending_children_confirm = None;
        if let Some(apply_to_children) = choice {
            match pending {
                PendingChildrenConfirm::Layer { go_ids, layer, .. } => {
                    bridge.send_command(
                        NativeGuiCommand::MultiGameObjectModify {
                            ids: go_ids,
                            name: None,
                            active: None,
                            tag: None,
                            layer: Some(layer),
                            static_flags_set_mask: 0,
                            static_flags_clear_mask: 0,
                            apply_to_children,
                            undo_group_name: Some("Change Layer".into()),
                        },
                        "Change Layer",
                        RefreshFlags::new(true, true, false),
                    );
                }
                PendingChildrenConfirm::StaticFlags {
                    go_ids,
                    set_mask,
                    clear_mask,
                    label,
                } => {
                    bridge.send_command(
                        NativeGuiCommand::MultiGameObjectModify {
                            ids: go_ids,
                            name: None,
                            active: None,
                            tag: None,
                            layer: None,
                            static_flags_set_mask: set_mask,
                            static_flags_clear_mask: clear_mask,
                            apply_to_children,
                            undo_group_name: Some(format!("Change {label}")),
                        },
                        format!("Change {label}"),
                        RefreshFlags::new(true, true, false),
                    );
                }
            }
        }
    }
}

pub(super) fn component_icon(short_name: &str, theme: &Theme) -> (IconKind, Color32) {
    let lower = short_name.to_ascii_lowercase();
    if lower == "transform" {
        (IconKind::TransformTool, theme.sem_prefab)
    } else if lower.contains("camera") {
        (IconKind::Camera, theme.sem_prefab)
    } else if lower.contains("light") {
        (IconKind::Light, theme.sem_warn)
    } else if lower.contains("audio") {
        (IconKind::Audio, theme.sem_prefab)
    } else if lower.contains("animator") {
        (IconKind::Animator, theme.sem_prefab)
    } else if lower.contains("animation") {
        (IconKind::Animation, theme.sem_prefab)
    } else if lower.contains("mesh") || lower.contains("renderer") {
        (IconKind::Mesh, theme.sem_y)
    } else if lower.contains("collider") {
        (IconKind::Gizmo, theme.sem_prefab)
    } else if lower.contains("rigidbody") || lower.contains("joint") {
        (IconKind::Cube, theme.sem_prefab)
    } else if lower.contains("canvas")
        || lower.contains("image")
        || lower.contains("button")
        || lower.contains("text")
        || lower.contains("rect")
    {
        (IconKind::RectTool, theme.sem_prefab)
    } else {
        (IconKind::Script, theme.sem_ok)
    }
}
