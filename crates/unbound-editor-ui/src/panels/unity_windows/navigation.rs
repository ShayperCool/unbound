//! Navigation Window (live NavMesh Bake / Clear / Object Flags / Areas / Scene Overlay).

use super::{kv_row, panel_header, section_heading};
use crate::{
    bridge::{EditorBridge, EditorCameraPatch, NativeGuiCommand, NativeGuiRequest, RefreshFlags},
    state::EditorState,
    theme::Theme,
    widgets::{self, IconKind},
};
use egui::{
    Align2, Color32, CornerRadius, FontId, Id, Margin, Rect, RichText, Sense, Stroke, Ui, pos2,
    vec2,
};

const STATIC_FLAG_NAVIGATION: u32 = 8;
const STATIC_FLAG_OFF_MESH_LINK: u32 = 32;

pub fn show_navigation(ui: &mut Ui, state: &mut EditorState, bridge: &EditorBridge) {
    let theme = state.theme.clone();

    if !state.nav_state.loaded {
        let req_id = Id::NULL.with("nav_initial_fetch");
        let already = ui
            .ctx()
            .data_mut(|d| d.get_temp::<bool>(req_id).unwrap_or(false));
        if !already {
            ui.ctx().data_mut(|d| d.insert_temp(req_id, true));
            bridge.request_native(NativeGuiRequest::NavMeshState);
        }
    }

    panel_header(ui, &theme, "Navigation", |ui| {
        for (idx, lbl) in [(0u8, "Bake"), (1u8, "Object"), (2u8, "Areas")] {
            if widgets::toolbar_text_btn(ui, &theme, state.nav_state.active_tab == idx, lbl, lbl)
                .clicked()
            {
                state.nav_state.active_tab = idx;
            }
        }
        ui.separator();
        let mut show_ov = state.nav_state.show_overlay;
        if ui
            .checkbox(&mut show_ov, "Show NavMesh")
            .on_hover_text("Render baked NavMesh wireframe overlay in Scene View")
            .changed()
        {
            state.nav_state.show_overlay = show_ov;
            bridge.send_command(
                NativeGuiCommand::EditorCameraSet {
                    patch: Box::new(EditorCameraPatch {
                        show_navmesh: Some(show_ov),
                        ..Default::default()
                    }),
                },
                "Toggle NavMesh Overlay",
                RefreshFlags::NONE,
            );
        }
        if widgets::small_action(ui, &theme, IconKind::Refresh, "Refresh", false).clicked() {
            bridge.request_native(NativeGuiRequest::NavMeshState);
        }
    });

    if state.nav_state.active_tab == 0 {
        widgets::action_footer(ui, &theme, "navigation_actions", |ui| {
            if ui.button("Clear").clicked() {
                bridge.send_command(
                    NativeGuiCommand::NavMeshClear,
                    "Clear NavMesh",
                    RefreshFlags::NONE,
                );
                state.toast("NavMesh cleared");
            }
            if ui
                .add(
                    egui::Button::new(RichText::new("Bake").strong().color(Color32::WHITE))
                        .fill(theme.sem_play)
                        .corner_radius(theme.small_radius()),
                )
                .clicked()
            {
                state.nav_state.show_overlay = true;
                bridge.send_command(
                    NativeGuiCommand::EditorCameraSet {
                        patch: Box::new(EditorCameraPatch {
                            show_navmesh: Some(true),
                            ..Default::default()
                        }),
                    },
                    "Show NavMesh Overlay",
                    RefreshFlags::NONE,
                );
                bridge.send_command(
                    NativeGuiCommand::NavMeshBake {
                        agent_radius: state.nav_agent_radius,
                        agent_height: state.nav_agent_height,
                        agent_slope: state.nav_max_slope,
                        agent_climb: state.nav_step_height,
                        static_only: state.nav_state.static_only,
                        collect_geometry: state.nav_state.collect_geometry,
                    },
                    "Bake NavMesh",
                    RefreshFlags::NONE,
                );
                state.toast("Baking NavMesh...");
            }
        });
    }
    egui::ScrollArea::vertical()
        .id_salt("navigation_scroll")
        .show(ui, |ui| {
            egui::Frame::NONE
                .inner_margin(Margin::same(10))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 6.0;
                    match state.nav_state.active_tab {
                        0 => show_navigation_bake_tab(ui, &theme, state),
                        1 => show_navigation_object_tab(ui, &theme, state, bridge),
                        _ => show_navigation_areas_tab(ui, &theme, state, bridge),
                    }
                });
        });
}

fn show_navigation_bake_tab(ui: &mut Ui, theme: &Theme, state: &mut EditorState) {
    ui.set_max_width(ui.available_width().min(680.));
    section_heading(ui, theme, "Baked Agent Size");

    paint_nav_agent_preview(
        ui,
        theme,
        state.nav_agent_radius,
        state.nav_agent_height,
        state.nav_max_slope,
        state.nav_step_height,
    );

    widgets::property_row(ui, theme, "Agent Radius", false, |ui| {
        ui.add(
            egui::DragValue::new(&mut state.nav_agent_radius)
                .range(0.05..=10.0)
                .speed(0.02)
                .max_decimals(2),
        );
    });
    widgets::property_row(ui, theme, "Agent Height", false, |ui| {
        ui.add(
            egui::DragValue::new(&mut state.nav_agent_height)
                .range(0.1..=20.0)
                .speed(0.05)
                .max_decimals(2),
        );
    });
    widgets::property_row(ui, theme, "Max Slope", false, |ui| {
        ui.add(
            egui::Slider::new(&mut state.nav_max_slope, 0.0..=60.0)
                .suffix("°")
                .max_decimals(1),
        );
    });
    widgets::property_row(ui, theme, "Step Height", false, |ui| {
        let max_step = (state.nav_agent_height * 0.95).max(0.1);
        state.nav_step_height = state.nav_step_height.clamp(0.0, max_step);
        ui.add(egui::Slider::new(&mut state.nav_step_height, 0.0..=max_step).max_decimals(2));
    });

    section_heading(ui, theme, "Geometry");
    widgets::property_row(ui, theme, "Use Geometry", false, |ui| {
        let cur_lbl = if state.nav_state.collect_geometry == 1 {
            "Physics Colliders"
        } else {
            "Render Meshes"
        };
        egui::ComboBox::from_id_salt("nav_geom_combo")
            .selected_text(cur_lbl)
            .width(ui.available_width().max(130.0))
            .show_ui(ui, |ui| {
                if ui
                    .selectable_label(state.nav_state.collect_geometry == 0, "Render Meshes")
                    .clicked()
                {
                    state.nav_state.collect_geometry = 0;
                }
                if ui
                    .selectable_label(state.nav_state.collect_geometry == 1, "Physics Colliders")
                    .clicked()
                {
                    state.nav_state.collect_geometry = 1;
                }
            });
    });

    widgets::property_row(ui, theme, "Navigation Static Only", false, |ui| {
        ui.checkbox(&mut state.nav_state.static_only, "");
    });

    ui.add_space(6.);
    section_heading(ui, theme, "Baked NavMesh");
    if state.nav_state.has_data {
        for (label, value) in [
            ("Tiles", state.nav_state.tile_count),
            ("Polygons", state.nav_state.polygon_count),
            ("Triangles", state.nav_state.triangle_count),
            ("Vertices", state.nav_state.vertex_count),
            ("Sources", state.nav_state.source_count),
        ] {
            kv_row(ui, theme, label, &value.to_string());
        }
    } else {
        ui.weak("No NavMesh");
    }
}

fn show_navigation_object_tab(
    ui: &mut Ui,
    theme: &Theme,
    state: &mut EditorState,
    bridge: &EditorBridge,
) {
    section_heading(ui, theme, "Selected GameObject Navigation Flags");
    let selected_ids = state.selected_ids.clone();
    if selected_ids.is_empty() {
        ui.label(
            RichText::new("Select one or more GameObjects to configure Navigation Static flags.")
                .size(11.0)
                .color(theme.text_3),
        );
        return;
    }

    let cur_mask = state
        .inspected_transform
        .as_ref()
        .map(|t| t.static_flags_and)
        .unwrap_or(0);
    let mut nav_static = (cur_mask & STATIC_FLAG_NAVIGATION) != 0;
    let mut off_mesh = (cur_mask & STATIC_FLAG_OFF_MESH_LINK) != 0;

    widgets::property_row(ui, theme, "Navigation Static", false, |ui| {
        if ui.checkbox(&mut nav_static, "").changed() {
            let (set_m, clr_m) = if nav_static {
                (STATIC_FLAG_NAVIGATION, 0)
            } else {
                (0, STATIC_FLAG_NAVIGATION)
            };
            bridge.send_command(
                NativeGuiCommand::MultiGameObjectModify {
                    ids: selected_ids.clone(),
                    name: None,
                    active: None,
                    tag: None,
                    layer: None,
                    static_flags_set_mask: set_m,
                    static_flags_clear_mask: clr_m,
                    apply_to_children: false,
                    undo_group_name: Some("Set Navigation Static".into()),
                },
                "Set Navigation Static",
                RefreshFlags::HIERARCHY_AND_INSPECTOR,
            );
        }
    });

    widgets::property_row(ui, theme, "Generate OffMeshLinks", false, |ui| {
        if ui.checkbox(&mut off_mesh, "").changed() {
            let (set_m, clr_m) = if off_mesh {
                (STATIC_FLAG_OFF_MESH_LINK, 0)
            } else {
                (0, STATIC_FLAG_OFF_MESH_LINK)
            };
            bridge.send_command(
                NativeGuiCommand::MultiGameObjectModify {
                    ids: selected_ids.clone(),
                    name: None,
                    active: None,
                    tag: None,
                    layer: None,
                    static_flags_set_mask: set_m,
                    static_flags_clear_mask: clr_m,
                    apply_to_children: false,
                    undo_group_name: Some("Set OffMeshLink Generation".into()),
                },
                "Set OffMeshLink Generation",
                RefreshFlags::HIERARCHY_AND_INSPECTOR,
            );
        }
    });

    let area_name = state
        .nav_state
        .areas
        .get(state.nav_selected_area)
        .map(|a| {
            if a.name.is_empty() {
                format!("Area {}", a.index)
            } else {
                a.name.clone()
            }
        })
        .unwrap_or_else(|| "Walkable".into());
    widgets::property_row(ui, theme, "Navigation Area", false, |ui| {
        egui::ComboBox::from_id_salt("nav_obj_area_combo")
            .selected_text(area_name)
            .width(ui.available_width().max(130.0))
            .show_ui(ui, |ui| {
                let areas = &state.nav_state.areas;
                for (i, a) in areas.iter().enumerate() {
                    if i >= 3 && a.name.is_empty() {
                        continue;
                    }
                    let lbl = if a.name.is_empty() {
                        format!("User {}", a.index)
                    } else {
                        a.name.clone()
                    };
                    if ui
                        .selectable_label(state.nav_selected_area == i, lbl)
                        .clicked()
                    {
                        state.nav_selected_area = i;
                    }
                }
            });
    });
}

fn show_navigation_areas_tab(
    ui: &mut Ui,
    theme: &Theme,
    state: &mut EditorState,
    bridge: &EditorBridge,
) {
    section_heading(ui, theme, "Navigation Areas (Cost Multiplier)");
    let areas = &mut state.nav_state.areas;

    egui::Grid::new("nav_areas_grid")
        .num_columns(3)
        .striped(true)
        .spacing([12.0, 4.0])
        .show(ui, |ui| {
            ui.label(RichText::new("Index").size(10.5).color(theme.text_3));
            ui.label(RichText::new("Name").size(10.5).color(theme.text_3));
            ui.label(RichText::new("Cost").size(10.5).color(theme.text_3));
            ui.end_row();

            for (idx, area) in areas.iter_mut().enumerate() {
                let label = if area.builtin {
                    format!("Built-in {}", area.index)
                } else {
                    format!("User {}", area.index)
                };
                if ui
                    .selectable_label(state.nav_selected_area == idx, label)
                    .clicked()
                {
                    state.nav_selected_area = idx;
                }
                let mut changed = false;
                if area.builtin {
                    ui.label(RichText::new(&area.name).size(11.0).color(theme.text));
                } else {
                    let name =
                        ui.add(egui::TextEdit::singleline(&mut area.name).desired_width(120.0));
                    let original = name.id.with("original");
                    if name.gained_focus() {
                        ui.data_mut(|d| d.insert_temp(original, area.name.clone()));
                    }
                    if name.lost_focus() {
                        changed = ui
                            .data_mut(|d| d.remove_temp::<String>(original))
                            .is_some_and(|s| s != area.name);
                    }
                }
                let cost = ui.add(
                    egui::DragValue::new(&mut area.cost)
                        .range(1.0..=1000.0)
                        .speed(0.1)
                        .update_while_editing(false)
                        .max_decimals(2),
                );
                changed |= cost.drag_stopped() || (cost.changed() && !cost.dragged());
                if changed {
                    bridge.send_command(
                        NativeGuiCommand::NavMeshSetArea {
                            index: area.index,
                            name: area.name.clone(),
                            cost: area.cost,
                        },
                        format!("Set Navigation Area {}", area.index),
                        RefreshFlags::NONE,
                    );
                }
                ui.end_row();
            }
        });
}

fn paint_nav_agent_preview(
    ui: &mut Ui,
    theme: &Theme,
    radius: f32,
    height: f32,
    max_slope: f32,
    step_height: f32,
) {
    let w = ui.available_width().max(180.0);
    let (rect, _) = ui.allocate_exact_size(vec2(w, 152.), Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }
    let painter = ui.painter();
    painter.rect(
        rect,
        CornerRadius::same(4),
        theme.input,
        Stroke::new(1.0, theme.border),
        egui::StrokeKind::Inside,
    );

    let floor_y = rect.bottom() - 24.0;
    painter.line_segment(
        [
            pos2(rect.left() + 10.0, floor_y),
            pos2(rect.right() - 10.0, floor_y),
        ],
        Stroke::new(1.0, theme.border_strong),
    );

    let px_h = (height * 48.0).clamp(36.0, 102.0);
    let px_w = (2. * radius * px_h / height.max(0.1)).clamp(16., (w * 0.24).min(68.));
    let cap_rect = Rect::from_min_size(
        pos2(rect.left() + w * 0.16 - px_w * 0.5, floor_y - px_h),
        vec2(px_w, px_h),
    );
    painter.rect(
        cap_rect,
        CornerRadius::same((px_w * 0.5) as u8),
        theme.sem_prefab_bg,
        Stroke::new(1.5, theme.sem_prefab),
        egui::StrokeKind::Inside,
    );

    painter.text(
        pos2(cap_rect.center().x, cap_rect.top() - 10.),
        Align2::CENTER_CENTER,
        format!("r {radius:.2} m"),
        FontId::monospace(11.),
        theme.sem_prefab,
    );
    let step_px = (step_height / height.max(0.1) * px_h).clamp(3.0, px_h * 0.6);
    let step_x = rect.left() + w * 0.46;
    painter.line_segment(
        [pos2(step_x, floor_y), pos2(step_x, floor_y - step_px)],
        Stroke::new(2.0, theme.sem_y),
    );
    painter.line_segment(
        [
            pos2(step_x, floor_y - step_px),
            pos2(step_x + 26.0, floor_y - step_px),
        ],
        Stroke::new(2.0, theme.sem_y),
    );

    let slope_x = rect.left() + w * 0.74;
    let slope_rad = max_slope.to_radians();
    let slope_len = (w * 0.22).min(94.);
    let slope_end = pos2(
        slope_x + slope_rad.cos() * slope_len,
        floor_y - slope_rad.sin() * slope_len,
    );
    painter.line_segment(
        [pos2(slope_x, floor_y), slope_end],
        Stroke::new(2.0, theme.sem_warn),
    );
    for (x, caption) in [
        (cap_rect.center().x, format!("{height:.2} m")),
        (step_x + 13., format!("{step_height:.2} m")),
        (slope_x + 16., format!("{max_slope:.0}°")),
    ] {
        painter.text(
            pos2(x, floor_y + 11.),
            Align2::CENTER_CENTER,
            caption,
            FontId::monospace(11.),
            theme.text_2,
        );
    }
}
