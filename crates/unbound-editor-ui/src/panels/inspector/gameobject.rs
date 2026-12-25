//! GameObject Inspector header (`StaticEditorFlags`, icon preset picker, Tag/Layer)
//! and component/material card orchestration.

use crate::{
    bridge::{EditorBridge, NativeGuiCommand, NativeGuiRequest, RefreshFlags},
    layout::EditorTab,
    panels::{builtin_inspectors, property_drawers},
    state::{EditorState, GameObjectNode, PendingChildrenConfirm, ProjectSettingsSection},
    theme::Theme,
    widgets::{self, IconKind},
};
use egui::{Color32, FontId, Margin, RichText, Sense, Stroke, Ui, pos2, vec2};
use std::collections::HashSet;

use super::{
    add_component::show_add_component_popup,
    asset::{collect_material_asset_paths, show_material_sub_inspector},
    component_card::{collect_shared_component_groups, show_component_card},
    prefab::{show_prefab_bar, show_prefab_stage_read_only_banner},
};

/// Unity `6000.0` `StaticEditorFlags` bitmask entries shown in the Inspector Static dropdown.
pub const STATIC_EDITOR_FLAGS: &[(&str, u32)] = &[
    ("Contribute GI", 1 << 0),
    ("Occluder Static", 1 << 1),
    ("Batching Static", 1 << 2),
    ("Occludee Static", 1 << 4),
    ("Reflection Probe Static", 1 << 6),
];

/// Mask covering all active Unity `6000.0` `StaticEditorFlags` bits.
pub const ALL_STATIC_EDITOR_FLAGS: u32 = (1 << 0) | (1 << 1) | (1 << 2) | (1 << 4) | (1 << 6);

/// Unity's 8 label / diamond icon palette colors (Gray, Blue, Teal, Green, Yellow, Orange, Red, Purple).
const OBJECT_ICON_COLORS: [(&str, Color32); 8] = [
    ("Gray", Color32::from_rgb(156, 163, 175)),
    ("Blue", Color32::from_rgb(59, 130, 246)),
    ("Teal", Color32::from_rgb(20, 184, 166)),
    ("Green", Color32::from_rgb(34, 197, 94)),
    ("Yellow", Color32::from_rgb(234, 179, 8)),
    ("Orange", Color32::from_rgb(249, 115, 22)),
    ("Red", Color32::from_rgb(239, 68, 68)),
    ("Purple", Color32::from_rgb(168, 85, 247)),
];

/// Computes `(set_mask, clear_mask)` when toggling a `StaticEditorFlags` bit across 1+ objects.
/// If the bit is currently set on ALL selected objects (`(and_mask & bit) != 0`), clears it;
/// otherwise (unset on all or mixed), sets it on all selected objects.
pub fn static_editor_flags_toggle_masks(and_mask: u32, _or_mask: u32, bit: u32) -> (u32, u32) {
    if (and_mask & bit) == bit {
        (0, bit)
    } else {
        (bit, 0)
    }
}

pub(super) fn show_gameobject_inspector(
    ui: &mut Ui,
    state: &mut EditorState,
    bridge: &EditorBridge,
    theme: &Theme,
    nodes: &[GameObjectNode],
    any_has_children: bool,
) {
    let node = &nodes[0];
    let go_id = node.id.clone();
    let all_go_ids: Vec<String> = nodes.iter().map(|n| n.id.clone()).collect();
    let extra_go_ids: &[String] = if all_go_ids.len() > 1 {
        &all_go_ids[1..]
    } else {
        &[]
    };
    let is_multi = nodes.len() > 1;

    let active_mixed = is_multi && nodes[1..].iter().any(|n| n.active_self != node.active_self);
    let name_mixed = is_multi && nodes[1..].iter().any(|n| n.name != node.name);
    let tag_mixed = is_multi && nodes[1..].iter().any(|n| n.tag != node.tag);
    let layer_mixed = is_multi && nodes[1..].iter().any(|n| n.layer != node.layer);

    let tf_snap = state
        .inspected_transform
        .as_ref()
        .filter(|t| t.go_id == go_id)
        .cloned();
    let (static_and, static_or, icon_preset_id) = if let Some(ref tf) = tf_snap {
        (tf.static_flags_and, tf.static_flags_or, tf.icon_preset_id)
    } else {
        let all_st = nodes.iter().all(|n| n.is_static);
        let any_st = nodes.iter().any(|n| n.is_static);
        (
            if all_st { ALL_STATIC_EDITOR_FLAGS } else { 0 },
            if any_st { ALL_STATIC_EDITOR_FLAGS } else { 0 },
            -1,
        )
    };
    let static_all_on = (static_and & ALL_STATIC_EDITOR_FLAGS) == ALL_STATIC_EDITOR_FLAGS;
    let static_any_on = (static_or & ALL_STATIC_EDITOR_FLAGS) != 0;
    let static_mixed = static_any_on && !static_all_on;

    // 1. GameObject Header
    let card_avail_w = ui.available_width().max(120.0);
    ui.painter().rect_filled(
        egui::Rect::from_min_size(
            ui.cursor().min,
            vec2(card_avail_w, crate::theme::BAR_HEIGHT),
        ),
        0.,
        theme.panel_alt,
    );
    egui::Frame::NONE
        .inner_margin(Margin {
            bottom: 4,
            ..Margin::symmetric(10, 6)
        })
        .show(ui, |ui| {
            let inner_w = (card_avail_w - 20.0).max(100.0);
            ui.set_min_width(inner_w);
            ui.set_max_width(inner_w);
            ui.spacing_mut().item_spacing.y = 6.0;
            ui.spacing_mut().button_padding.y = 2.;

            // Row 1: Icon selector | Active checkbox | Name field | Static checkbox + StaticEditorFlags dropdown
            ui.horizontal(|ui| {
                ui.set_max_width(inner_w);
                ui.spacing_mut().item_spacing.x = 5.0;

                // Clickable Object Icon selector
                let (ico, ico_col) = if icon_preset_id >= 0 && icon_preset_id < 16 {
                    let col = OBJECT_ICON_COLORS[(icon_preset_id as usize) % 8].1;
                    (IconKind::Cube, col)
                } else if node.is_prefab_instance {
                    (IconKind::Prefab, theme.sem_prefab)
                } else {
                    (IconKind::Cube, theme.text_2)
                };
                let icon_btn = widgets::icon_widget(ui, 21.0, ico, ico_col)
                    .interact(Sense::click())
                    .on_hover_text("Select GameObject Icon");
                if icon_preset_id >= 0 && icon_preset_id < 16 {
                    let badge_r = egui::Rect::from_min_size(
                        icon_btn.rect.right_bottom() - vec2(7.0, 7.0),
                        vec2(6.0, 6.0),
                    );
                    ui.painter().circle_filled(
                        badge_r.center(),
                        3.0,
                        OBJECT_ICON_COLORS[(icon_preset_id as usize) % 8].1,
                    );
                }
                egui::Popup::menu(&icon_btn).show(|ui| {
                    ui.set_min_width(180.0);
                    ui.label(
                        RichText::new("Select Icon")
                            .size(10.5)
                            .strong()
                            .color(theme.text_2),
                    );
                    ui.add_space(4.0);
                    if ui
                        .selectable_label(icon_preset_id == -1, "None (Default)")
                        .clicked()
                    {
                        bridge.send_command(
                            NativeGuiCommand::ObjectIconSet {
                                target_ids: all_go_ids.clone(),
                                preset_id: -1,
                                asset_path: None,
                            },
                            "Clear Object Icon",
                            RefreshFlags::new(false, true, false),
                        );
                        ui.close();
                    }
                    ui.separator();
                    ui.label(RichText::new("Label Icons").size(9.5).color(theme.text_3));
                    ui.horizontal_wrapped(|ui| {
                        for (idx, (cname, col)) in OBJECT_ICON_COLORS.iter().enumerate() {
                            let (r, resp) =
                                ui.allocate_exact_size(vec2(18.0, 14.0), Sense::click());
                            ui.painter().rect_filled(r, 3.0, *col);
                            if icon_preset_id == idx as i32 {
                                ui.painter().rect_stroke(
                                    r,
                                    3.0,
                                    Stroke::new(1.5, Color32::WHITE),
                                    egui::StrokeKind::Inside,
                                );
                            }
                            if resp.on_hover_text(format!("{cname} Label")).clicked() {
                                bridge.send_command(
                                    NativeGuiCommand::ObjectIconSet {
                                        target_ids: all_go_ids.clone(),
                                        preset_id: idx as i32,
                                        asset_path: None,
                                    },
                                    "Set Object Icon",
                                    RefreshFlags::new(false, true, false),
                                );
                                ui.close();
                            }
                        }
                    });
                    ui.add_space(4.0);
                    ui.label(RichText::new("Diamond Icons").size(9.5).color(theme.text_3));
                    ui.horizontal_wrapped(|ui| {
                        for (idx, (cname, col)) in OBJECT_ICON_COLORS.iter().enumerate() {
                            let preset = (idx + 8) as i32;
                            let (r, resp) =
                                ui.allocate_exact_size(vec2(16.0, 16.0), Sense::click());
                            let c = r.center();
                            let pts = vec![
                                pos2(c.x, r.top() + 1.0),
                                pos2(r.right() - 1.0, c.y),
                                pos2(c.x, r.bottom() - 1.0),
                                pos2(r.left() + 1.0, c.y),
                            ];
                            ui.painter().add(egui::Shape::convex_polygon(
                                pts,
                                *col,
                                if icon_preset_id == preset {
                                    Stroke::new(1.2, Color32::WHITE)
                                } else {
                                    Stroke::NONE
                                },
                            ));
                            if resp.on_hover_text(format!("{cname} Diamond")).clicked() {
                                bridge.send_command(
                                    NativeGuiCommand::ObjectIconSet {
                                        target_ids: all_go_ids.clone(),
                                        preset_id: preset,
                                        asset_path: None,
                                    },
                                    "Set Object Icon",
                                    RefreshFlags::new(false, true, false),
                                );
                                ui.close();
                            }
                        }
                    });
                });

                // Active checkbox (mixed-value capable)
                let mut active = node.active_self;
                if widgets::checkbox_mixed(ui, theme, &mut active, active_mixed, "")
                    .on_hover_text("Active Self")
                    .changed()
                {
                    bridge.send_command(
                        NativeGuiCommand::MultiGameObjectModify {
                            ids: all_go_ids.clone(),
                            name: None,
                            active: Some(active),
                            tag: None,
                            layer: None,
                            static_flags_set_mask: 0,
                            static_flags_clear_mask: 0,
                            apply_to_children: false,
                            undo_group_name: Some("Toggle Active".into()),
                        },
                        "Toggle Active",
                        RefreshFlags::new(true, true, false),
                    );
                }

                // Name field (multi-object shows "N GameObjects" hint when names differ)
                let edit_key = if is_multi {
                    format!(
                        "multi:{}:{}:{}:{}",
                        nodes.len(),
                        go_id,
                        name_mixed as u8,
                        if name_mixed { "" } else { node.name.as_str() }
                    )
                } else {
                    format!("{}:{}", go_id, node.name)
                };
                let name_edit_id = ui.make_persistent_id(("inspector_go_name", &go_id));
                let is_name_focused = ui.memory(|m| m.has_focus(name_edit_id));
                let needs_sync = !is_name_focused
                    && state
                        .inspector_name_edit
                        .as_ref()
                        .is_none_or(|(id, _)| id != &edit_key);
                if needs_sync {
                    state.inspector_name_edit = Some((
                        edit_key,
                        if name_mixed {
                            String::new()
                        } else {
                            node.name.clone()
                        },
                    ));
                }
                if let Some((_, ref mut name_buf)) = state.inspector_name_edit {
                    let name_w = (ui.available_width() - 80.0).max(40.0);
                    let mut edit = egui::TextEdit::singleline(name_buf)
                        .id(name_edit_id)
                        .desired_width(name_w)
                        .clip_text(true)
                        .font(FontId::proportional(12.0));
                    if name_mixed {
                        edit = edit.hint_text(format!("— ({} GameObjects)", nodes.len()));
                    }
                    let resp = ui.add(edit);
                    let enter = resp.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if (resp.lost_focus() || enter)
                        && !name_buf.trim().is_empty()
                        && (name_mixed || name_buf.trim() != node.name)
                    {
                        let trimmed = name_buf.trim().to_string();
                        bridge.send_command(
                            NativeGuiCommand::MultiGameObjectModify {
                                ids: all_go_ids.clone(),
                                name: Some(trimmed),
                                active: None,
                                tag: None,
                                layer: None,
                                static_flags_set_mask: 0,
                                static_flags_clear_mask: 0,
                                apply_to_children: false,
                                undo_group_name: Some("Rename GameObject".into()),
                            },
                            "Rename GameObject",
                            RefreshFlags::new(true, true, false),
                        );
                    }
                }

                // Static checkbox + StaticEditorFlags split dropdown
                let mut is_static = static_all_on;
                if widgets::checkbox_mixed(ui, theme, &mut is_static, static_mixed, "Static")
                    .on_hover_text("Toggle all StaticEditorFlags")
                    .changed()
                {
                    let (set_mask, clear_mask) = if is_static {
                        (i32::MAX as u32, 0)
                    } else {
                        (0, u32::MAX)
                    };
                    if any_has_children {
                        state.pending_children_confirm =
                            Some(PendingChildrenConfirm::StaticFlags {
                                go_ids: all_go_ids.clone(),
                                set_mask,
                                clear_mask,
                                label: "Static Flags".into(),
                            });
                    } else {
                        bridge.send_command(
                            NativeGuiCommand::MultiGameObjectModify {
                                ids: all_go_ids.clone(),
                                name: None,
                                active: None,
                                tag: None,
                                layer: None,
                                static_flags_set_mask: set_mask,
                                static_flags_clear_mask: clear_mask,
                                apply_to_children: false,
                                undo_group_name: Some("Toggle Static".into()),
                            },
                            "Toggle Static",
                            RefreshFlags::new(true, true, false),
                        );
                    }
                }

                let flags_btn = widgets::icon_widget(ui, 13.0, IconKind::ChevronDown, theme.text_2)
                    .interact(Sense::click())
                    .on_hover_text("StaticEditorFlags");
                egui::Popup::menu(&flags_btn).show(|ui| {
                    ui.set_min_width(170.0);
                    let mut chosen: Option<(u32, u32, String)> = None;
                    if ui.selectable_label(!static_any_on, "Nothing").clicked() {
                        chosen = Some((0, u32::MAX, "Static Flags".into()));
                        ui.close();
                    }
                    if ui.selectable_label(static_all_on, "Everything").clicked() {
                        chosen = Some((i32::MAX as u32, 0, "Static Flags".into()));
                        ui.close();
                    }
                    ui.separator();
                    for &(flag_name, bit) in STATIC_EDITOR_FLAGS {
                        let all_set = (static_and & bit) == bit;
                        let any_set = (static_or & bit) != 0;
                        let mut val = all_set;
                        if widgets::checkbox_mixed(
                            ui,
                            theme,
                            &mut val,
                            any_set && !all_set,
                            flag_name,
                        )
                        .changed()
                        {
                            let (sm, cm) =
                                static_editor_flags_toggle_masks(static_and, static_or, bit);
                            chosen = Some((sm, cm, flag_name.into()));
                        }
                    }
                    if let Some((set_mask, clear_mask, lbl)) = chosen {
                        if any_has_children {
                            state.pending_children_confirm =
                                Some(PendingChildrenConfirm::StaticFlags {
                                    go_ids: all_go_ids.clone(),
                                    set_mask,
                                    clear_mask,
                                    label: lbl,
                                });
                        } else {
                            bridge.send_command(
                                NativeGuiCommand::MultiGameObjectModify {
                                    ids: all_go_ids.clone(),
                                    name: None,
                                    active: None,
                                    tag: None,
                                    layer: None,
                                    static_flags_set_mask: set_mask,
                                    static_flags_clear_mask: clear_mask,
                                    apply_to_children: false,
                                    undo_group_name: Some(format!("Change {lbl}")),
                                },
                                format!("Change {lbl}"),
                                RefreshFlags::new(true, true, false),
                            );
                        }
                    }
                });
            });

            // Row 2: Tag dropdown (+ Add Tag...) | Layer dropdown (+ Add Layer...)
            let tags = collect_all_tags(state);
            let layers = state.available_layers();
            let cur_layer_name = if layer_mixed {
                "—".to_string()
            } else {
                state.layer_name(node.layer)
            };
            let cur_tag_label = if tag_mixed { "—" } else { node.tag.as_str() };

            ui.horizontal(|ui| {
                ui.set_max_width(inner_w);
                ui.spacing_mut().item_spacing.x = 7.;
                let layer_w = ui
                    .painter()
                    .layout_no_wrap(
                        "Layer".into(),
                        FontId::proportional(crate::theme::LABEL_FONT),
                        theme.text_2,
                    )
                    .size()
                    .x;
                ui.label(
                    RichText::new("Tag")
                        .size(crate::theme::LABEL_FONT)
                        .color(theme.text),
                );
                let combo_w = ((ui.available_width() - layer_w - 2. * ui.spacing().item_spacing.x)
                    * 0.5)
                    .floor()
                    .max(48.);
                egui::ComboBox::from_id_salt(("insp_tag", &go_id))
                    .icon(widgets::combo_arrow)
                    .selected_text(crate::theme::field_text(cur_tag_label, theme))
                    .width(combo_w)
                    .truncate()
                    .show_ui(ui, |ui| {
                        for tag in &tags {
                            if ui
                                .selectable_label(!tag_mixed && &node.tag == tag, tag)
                                .clicked()
                                && (tag_mixed || &node.tag != tag)
                            {
                                bridge.send_command(
                                    NativeGuiCommand::MultiGameObjectModify {
                                        ids: all_go_ids.clone(),
                                        name: None,
                                        active: None,
                                        tag: Some(tag.clone()),
                                        layer: None,
                                        static_flags_set_mask: 0,
                                        static_flags_clear_mask: 0,
                                        apply_to_children: false,
                                        undo_group_name: Some("Change Tag".into()),
                                    },
                                    "Change Tag",
                                    RefreshFlags::new(true, true, false),
                                );
                            }
                        }
                        ui.separator();
                        if ui.selectable_label(false, "Add Tag...").clicked() {
                            state.settings_active_section = ProjectSettingsSection::TagsAndLayers;
                            state.open_tab(EditorTab::ProjectSettings);
                        }
                    });

                ui.label(
                    RichText::new("Layer")
                        .size(crate::theme::LABEL_FONT)
                        .color(theme.text),
                );
                egui::ComboBox::from_id_salt(("insp_layer", &go_id))
                    .icon(widgets::combo_arrow)
                    .selected_text(crate::theme::field_text(&cur_layer_name, theme))
                    .width(ui.available_width())
                    .truncate()
                    .show_ui(ui, |ui| {
                        for &(idx, ref lname) in &layers {
                            if ui
                                .selectable_label(
                                    !layer_mixed && node.layer == idx,
                                    format!("{idx}: {lname}"),
                                )
                                .clicked()
                                && (layer_mixed || node.layer != idx)
                            {
                                if any_has_children {
                                    state.pending_children_confirm =
                                        Some(PendingChildrenConfirm::Layer {
                                            go_ids: all_go_ids.clone(),
                                            layer: idx,
                                            layer_name: lname.clone(),
                                        });
                                } else {
                                    bridge.send_command(
                                        NativeGuiCommand::MultiGameObjectModify {
                                            ids: all_go_ids.clone(),
                                            name: None,
                                            active: None,
                                            tag: None,
                                            layer: Some(idx),
                                            static_flags_set_mask: 0,
                                            static_flags_clear_mask: 0,
                                            apply_to_children: false,
                                            undo_group_name: Some("Change Layer".into()),
                                        },
                                        "Change Layer",
                                        RefreshFlags::new(true, true, false),
                                    );
                                }
                            }
                        }
                        ui.separator();
                        if ui.selectable_label(false, "Add Layer...").clicked() {
                            state.settings_active_section = ProjectSettingsSection::TagsAndLayers;
                            state.open_tab(EditorTab::ProjectSettings);
                        }
                    });
            });

            if is_multi {
                ui.label(
                    RichText::new(format!(
                        "Multi-object editing {} GameObjects — differing fields show \"—\"",
                        nodes.len()
                    ))
                    .size(10.0)
                    .color(theme.text_3),
                );
            }

            if state.inspector_debug_mode {
                let (inst_id, file_id) = tf_snap
                    .as_ref()
                    .map(|t| (t.primary_instance_id, t.primary_local_file_id))
                    .unwrap_or((node.instance_id as i32, 0));
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("Instance ID: {inst_id}"))
                            .size(10.0)
                            .monospace()
                            .color(theme.text_3),
                    );
                    ui.separator();
                    ui.label(
                        RichText::new(format!("Local FileID: {file_id}"))
                            .size(10.0)
                            .monospace()
                            .color(theme.text_3),
                    );
                });
            }
        });

    // 2. Prefab Stage Read-Only Model Asset Banner OR Prefab Instance Bar (single-object)
    if let Some(stage_path) = state.status.prefab_stage_asset_path.clone()
        && state.status.prefab_stage_read_only
    {
        show_prefab_stage_read_only_banner(ui, state, bridge, theme, &stage_path);
    } else if !is_multi && node.is_prefab_instance {
        show_prefab_bar(ui, state, bridge, theme, node);
    }

    let is_read_only_stage =
        state.status.prefab_stage_asset_path.is_some() && state.status.prefab_stage_read_only;
    let is_in_context_root = state.status.prefab_stage_asset_path.is_some()
        && state.status.prefab_stage_in_context
        && state
            .scenes
            .first()
            .and_then(|s| s.roots.first())
            .is_some_and(|r| r.id == go_id);

    ui.add_enabled_ui(!is_read_only_stage, |ui| {
        if is_in_context_root {
            egui::Frame::NONE
                .fill(theme.sem_prefab_bg)
                .stroke(Stroke::new(1.0, theme.sem_prefab.linear_multiply(0.35)))
                .corner_radius(theme.small_radius())
                .inner_margin(Margin::symmetric(8, 4))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(
                            "In-Context Mode: root Transform is positioned at the scene instance.",
                        )
                        .size(10.5)
                        .color(theme.text_2),
                    );
                });
        }

        // 3. Transform / RectTransform Card
        let shared_groups = collect_shared_component_groups(nodes);
        ui.add_enabled_ui(!is_in_context_root, |ui| {
            let rect_transform_comp_id = if !is_multi {
                node.components
                    .iter()
                    .find(|c| c.short_name == "RectTransform")
                    .map(|c| c.id.as_str())
            } else {
                None
            };
            if let Some(rect_id) = rect_transform_comp_id
                && !state.inspector_debug_mode
            {
                builtin_inspectors::draw_rect_transform_card(
                    ui,
                    state,
                    bridge,
                    &go_id,
                    rect_id,
                    node.is_prefab_instance,
                );
            } else if !state.inspector_debug_mode {
                let transform_comp_id = node
                    .components
                    .iter()
                    .find(|c| c.short_name == "Transform")
                    .map(|c| c.id.as_str());
                property_drawers::draw_transform_card(
                    ui,
                    state,
                    bridge,
                    &go_id,
                    extra_go_ids,
                    transform_comp_id,
                    node.is_prefab_instance && !is_multi,
                );
            }
        });

        // 4. Component Cards (shared components across all selected GameObjects)
        let overridden_paths: Option<HashSet<String>> = if !is_multi && node.is_prefab_instance {
            state
                .inspected_prefab_overrides
                .as_ref()
                .filter(|o| o.go_id == go_id)
                .map(|o| o.overridden_paths.clone())
        } else {
            None
        };
        let available_layers = state.available_layers();
        let total_comps = node.components.len();
        let mut renderer_material_paths: Vec<String> = Vec::new();

        for group in &shared_groups {
            let comp = group.primary;
            if !state.inspector_debug_mode
                && (comp.short_name == "Transform" || comp.short_name == "RectTransform")
            {
                continue;
            }
            // Collect assigned .mat paths from Renderer components for sub-inspectors.
            if matches!(
                comp.short_name.as_str(),
                "MeshRenderer"
                    | "SkinnedMeshRenderer"
                    | "LineRenderer"
                    | "TrailRenderer"
                    | "SpriteRenderer"
            ) && let Some(props) = state.inspected_component_props.get(&comp.id)
            {
                collect_material_asset_paths(props, &mut renderer_material_paths);
            }
            show_component_card(
                ui,
                state,
                bridge,
                theme,
                &go_id,
                &all_go_ids,
                node.is_prefab_instance && !is_multi,
                group,
                total_comps,
                overridden_paths.as_ref(),
                &available_layers,
            );
        }

        // 5. Add Component Button & Anchored TypeCache Fuzzy Popup
        ui.add_space(14.);
        let add_btn_w = (ui.available_width() - 16.0).clamp(100.0, 206.0);
        ui.vertical_centered(|ui| {
            let btn_resp = ui.add_sized(
                vec2(add_btn_w, 30.0),
                widgets::action_button(theme, "Add Component"),
            );
            state.add_component_btn_rect = Some(btn_resp.rect);
            if btn_resp.clicked() {
                state.add_component_open = !state.add_component_open;
                if state.add_component_open {
                    state.add_component_search.clear();
                    state.add_component_category_stack.clear();
                    state.add_component_selected_idx = 0;
                    state.add_component_anchor =
                        Some(pos2(btn_resp.rect.left(), btn_resp.rect.bottom() + 4.0));
                    // Always request the catalog on open; C# caches it by GameDomain.Generation,
                    // ensuring post-domain-reload scripts are never stale.
                    bridge.request_native(NativeGuiRequest::ComponentCatalog);
                }
            }
        });

        // 6. Expandable Material Sub-Inspectors (Unity places Material cards at bottom of Renderer)
        if !renderer_material_paths.is_empty() {
            ui.add_space(10.0);
            for mat_path in &renderer_material_paths {
                show_material_sub_inspector(ui, state, bridge, theme, mat_path, &available_layers);
            }
        }
    });

    if state.add_component_open {
        show_add_component_popup(ui, state, bridge, theme, &all_go_ids);
    }
}

fn collect_all_tags(state: &EditorState) -> Vec<String> {
    if let Some(arr) = state
        .tags_layers_raw
        .get("tags")
        .and_then(|t| t.get("all"))
        .and_then(|v| v.as_array())
    {
        let tags: Vec<String> = arr
            .iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect();
        if !tags.is_empty() {
            return tags;
        }
    }
    state.available_tags()
}
