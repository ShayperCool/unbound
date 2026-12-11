//! Interactive Scene and Game viewports with compact subbars, prefab drag-drop,
//! aspect-ratio letterboxing, live Game stats overlay, and 3D orientation gizmo.

use crate::{
    bridge::EditorBridge,
    panels::gizmo_overlay,
    state::{EditorState, GameAspect, SceneShadingMode},
    widgets::{self, IconKind},
};
use egui::{
    Align2, Color32, CornerRadius, FontId, Margin, Rect, RichText, Sense, Stroke, Ui, pos2, vec2,
};
use serde_json::json;

/// Renders the Scene viewport tab with its compact subbar, live GPU image, prefab drop zone,
/// and 3D orientation gizmo overlay.
pub fn show_scene(ui: &mut Ui, state: &mut EditorState, bridge: &EditorBridge) {
    let theme = state.theme.clone();

    // 1. Compact Scene Subbar
    egui::Frame::NONE
        .fill(theme.chrome)
        .stroke(Stroke::new(1.0, theme.border))
        .inner_margin(Margin::symmetric(8, 3))
        .show(ui, |ui| {
            ui.set_min_height(22.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;

                // Shading mode dropdown
                egui::ComboBox::from_id_salt("scene_shading_combo")
                    .selected_text(
                        RichText::new(state.scene_shading.display_name())
                            .size(11.0)
                            .color(theme.text),
                    )
                    .width(104.0)
                    .show_ui(ui, |ui| {
                        for mode in [
                            SceneShadingMode::Shaded,
                            SceneShadingMode::Wireframe,
                            SceneShadingMode::ShadedWireframe,
                        ] {
                            ui.selectable_value(
                                &mut state.scene_shading,
                                mode,
                                mode.display_name(),
                            );
                        }
                    });

                ui.separator();

                // 2D mode toggle
                if widgets::toolbar_text_btn(
                    ui,
                    &theme,
                    state.scene_2d_mode,
                    "2D",
                    "Toggle 2D orthographic front view",
                )
                .clicked()
                {
                    state.scene_2d_mode = !state.scene_2d_mode;
                    if state.scene_2d_mode {
                        state.scene_orthographic = true;
                        let pivot = state.scene_cam_pivot;
                        let dx = state.scene_cam_pos[0] - pivot[0];
                        let dy = state.scene_cam_pos[1] - pivot[1];
                        let dz = state.scene_cam_pos[2] - pivot[2];
                        let dist = (dx * dx + dy * dy + dz * dz).sqrt().max(8.0);
                        let new_pos = [pivot[0], pivot[1], pivot[2] - dist];
                        let new_euler = [0.0, 0.0, 0.0];
                        state.scene_cam_pos = new_pos;
                        state.scene_cam_euler = new_euler;
                        bridge.mutate(
                            "editor_camera_set",
                            json!({
                                "orthographic": true,
                                "position": new_pos,
                                "eulerAngles": new_euler,
                            }),
                            "Enable 2D View",
                            false,
                            false,
                            false,
                        );
                    } else {
                        state.scene_orthographic = false;
                        bridge.mutate(
                            "editor_camera_set",
                            json!({ "orthographic": false }),
                            "Disable 2D View",
                            false,
                            false,
                            false,
                        );
                    }
                }

                // Grid toggle
                if widgets::toolbar_icon_btn(
                    ui,
                    &theme,
                    state.scene_show_grid,
                    false,
                    IconKind::Grid,
                    "Toggle Scene grid",
                )
                .clicked()
                {
                    state.scene_show_grid = !state.scene_show_grid;
                    bridge.mutate(
                        "editor_camera_set",
                        json!({ "showGrid": state.scene_show_grid }),
                        "Toggle Grid",
                        false,
                        false,
                        false,
                    );
                }

                // Gizmos toggle
                if widgets::toolbar_icon_btn(
                    ui,
                    &theme,
                    state.scene_show_gizmos,
                    false,
                    IconKind::Gizmo,
                    "Toggle Scene gizmos",
                )
                .clicked()
                {
                    state.scene_show_gizmos = !state.scene_show_gizmos;
                    bridge.mutate(
                        "editor_camera_set",
                        json!({ "showGizmos": state.scene_show_gizmos }),
                        "Toggle Gizmos",
                        false,
                        false,
                        false,
                    );
                }

                // Scene Camera settings popup
                ui.menu_button(
                    RichText::new("Camera ▾").size(11.0).color(theme.text_2),
                    |ui| {
                        ui.set_min_width(210.0);
                        ui.label(
                            RichText::new("Scene Camera")
                                .size(11.5)
                                .strong()
                                .color(theme.text),
                        );
                        ui.separator();

                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("Field of View")
                                    .size(11.0)
                                    .color(theme.text_2),
                            );
                            if ui
                                .add(
                                    egui::Slider::new(&mut state.scene_fov, 15.0..=120.0)
                                        .suffix("°")
                                        .max_decimals(0),
                                )
                                .changed()
                            {
                                bridge.mutate(
                                    "editor_camera_set",
                                    json!({ "fov": state.scene_fov }),
                                    "Set Camera FOV",
                                    false,
                                    false,
                                    false,
                                );
                            }
                        });

                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Fly Speed").size(11.0).color(theme.text_2));
                            ui.add(
                                egui::Slider::new(&mut state.scene_fly_speed, 0.5..=40.0)
                                    .max_decimals(1),
                            );
                        });

                        if ui
                            .checkbox(&mut state.scene_orthographic, "Orthographic")
                            .changed()
                        {
                            if !state.scene_orthographic {
                                state.scene_2d_mode = false;
                            }
                            bridge.mutate(
                                "editor_camera_set",
                                json!({ "orthographic": state.scene_orthographic }),
                                "Toggle Orthographic",
                                false,
                                false,
                                false,
                            );
                        }

                        ui.separator();
                        ui.horizontal(|ui| {
                            ui.checkbox(&mut state.scene_snap_enabled, "Grid Snap");
                            ui.add_enabled(
                                state.scene_snap_enabled,
                                egui::DragValue::new(&mut state.scene_snap_step)
                                    .range(0.05..=10.0)
                                    .speed(0.05)
                                    .max_decimals(2),
                            );
                        });

                        ui.checkbox(
                            &mut state.scene_lock_to_selected,
                            "Lock to Selected (Shift+F)",
                        );

                        ui.separator();
                        if ui.button("Reset Camera").clicked() {
                            state.scene_cam_pos = [0.0, 5.0, -10.0];
                            state.scene_cam_euler = [20.0, 0.0, 0.0];
                            state.scene_fov = 60.0;
                            state.scene_orthographic = false;
                            state.scene_2d_mode = false;
                            bridge.mutate(
                                "editor_camera_set",
                                json!({
                                    "position": state.scene_cam_pos,
                                    "eulerAngles": state.scene_cam_euler,
                                    "fov": state.scene_fov,
                                    "orthographic": false,
                                }),
                                "Reset Camera",
                                false,
                                false,
                                false,
                            );
                            ui.close();
                        }
                    },
                );

                // Right-aligned projection & FOV indicator
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let proj = if state.scene_orthographic {
                        "Iso"
                    } else {
                        "Persp"
                    };
                    ui.label(
                        RichText::new(format!("{proj} · FOV {:.0}°", state.scene_fov))
                            .size(10.5)
                            .monospace()
                            .color(theme.text_3),
                    );
                });
            });
        });

    // 2. Live Scene Viewport Canvas
    let vp_rect = ui.available_rect_before_wrap();
    let resp = ui.allocate_rect(vp_rect, Sense::click_and_drag());

    ui.painter()
        .rect_filled(vp_rect, CornerRadius::ZERO, Color32::from_rgb(8, 8, 10));

    if let Some(tex_id) = state.viewport_texture_id {
        egui::Image::new((tex_id, vp_rect.size())).paint_at(ui, vp_rect);
    } else {
        paint_empty_viewport(
            ui,
            vp_rect,
            &theme,
            "Scene View",
            "Waiting for GPU frame...",
        );
    }

    // Record viewport geometry & input routing state
    let pointer_in_vp = ui.rect_contains_pointer(vp_rect);
    let any_mouse_down = ui.input(|i| i.pointer.any_down());
    state.scene_viewport_rect = Some(vp_rect);
    state.scene_viewport_hovered = pointer_in_vp;
    if resp.clicked()
        || resp.drag_started()
        || (pointer_in_vp && ui.input(|i| i.pointer.any_pressed()))
    {
        state.scene_viewport_focused = true;
        state.game_viewport_focused = false;
    }
    if resp.dragged() || (pointer_in_vp && any_mouse_down) {
        state.viewport_pointer_dragging = true;
    } else if !any_mouse_down {
        state.viewport_pointer_dragging = false;
    }

    // 3. Prefab drag-and-drop from Project Browser directly into the Scene
    let dragging_prefab = state
        .project_drag_asset
        .as_deref()
        .filter(|p| p.to_ascii_lowercase().ends_with(".prefab"))
        .map(str::to_string);
    if let Some(prefab_path) = dragging_prefab
        && pointer_in_vp
    {
        let drop_fill = Color32::from_rgba_unmultiplied(
            theme.sem_prefab.r(),
            theme.sem_prefab.g(),
            theme.sem_prefab.b(),
            28,
        );
        ui.painter().rect(
            vp_rect.shrink(2.0),
            CornerRadius::same(4),
            drop_fill,
            Stroke::new(2.0, theme.sem_prefab),
            egui::StrokeKind::Inside,
        );

        let name = prefab_path.rsplit('/').next().unwrap_or(&prefab_path);
        let label = format!("Drop to instantiate {name}");
        let galley =
            ui.painter()
                .layout_no_wrap(label.clone(), FontId::proportional(12.0), Color32::WHITE);
        let badge = Rect::from_center_size(vp_rect.center(), galley.size() + vec2(24.0, 12.0));
        ui.painter().rect(
            badge,
            CornerRadius::same(6),
            Color32::from_rgba_unmultiplied(12, 14, 20, 220),
            Stroke::new(1.0, theme.sem_prefab),
            egui::StrokeKind::Inside,
        );
        ui.painter().text(
            badge.center(),
            Align2::CENTER_CENTER,
            label,
            FontId::proportional(12.0),
            Color32::WHITE,
        );

        if ui.input(|i| i.pointer.any_released()) {
            state.project_drag_asset = None;
            bridge.mutate(
                "prefab_instantiate",
                json!({
                    "assetPath": prefab_path,
                    "position": state.scene_cam_pivot,
                }),
                format!("Instantiate {name}"),
                true,
                true,
                false,
            );
            state.toast(format!("Instantiated {name}"));
        }
    }

    // 4. Orientation Gizmo & HUD Overlays (also clears scene_viewport_hovered if pointer is on gizmo)
    gizmo_overlay::paint_scene_overlays(ui, vp_rect, state, bridge);
}

/// Renders the Game viewport tab with aspect-ratio fitting/letterboxing, scale slider,
/// audio mute toggle, and optional Unity-style translucent Stats card.
pub fn show_game(ui: &mut Ui, state: &mut EditorState, _bridge: &EditorBridge) {
    let theme = state.theme.clone();

    // 1. Compact Game Subbar
    egui::Frame::NONE
        .fill(theme.chrome)
        .stroke(Stroke::new(1.0, theme.border))
        .inner_margin(Margin::symmetric(8, 3))
        .show(ui, |ui| {
            ui.set_min_height(22.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;

                // Aspect dropdown
                egui::ComboBox::from_id_salt("game_aspect_combo")
                    .selected_text(
                        RichText::new(state.game_aspect.display_name())
                            .size(11.0)
                            .color(theme.text),
                    )
                    .width(96.0)
                    .show_ui(ui, |ui| {
                        for aspect in GameAspect::ALL {
                            ui.selectable_value(
                                &mut state.game_aspect,
                                aspect,
                                aspect.display_name(),
                            );
                        }
                    });

                ui.separator();

                // Scale slider
                ui.label(RichText::new("Scale").size(11.0).color(theme.text_2));
                ui.add(
                    egui::Slider::new(&mut state.game_scale, 0.5..=2.0)
                        .suffix("x")
                        .max_decimals(2),
                );

                // Right-aligned Mute Audio & Stats toggles
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if widgets::toolbar_text_btn(
                        ui,
                        &theme,
                        state.game_show_stats,
                        "Stats",
                        "Toggle live Game view statistics overlay",
                    )
                    .clicked()
                    {
                        state.game_show_stats = !state.game_show_stats;
                    }

                    if widgets::toolbar_text_btn(
                        ui,
                        &theme,
                        state.game_mute_audio,
                        "Mute Audio",
                        "Mute Game view audio output",
                    )
                    .clicked()
                    {
                        state.game_mute_audio = !state.game_mute_audio;
                    }
                });
            });
        });

    // 2. Game Canvas with clean #08080A letterboxing
    let avail_rect = ui.available_rect_before_wrap();
    let resp = ui.allocate_rect(avail_rect, Sense::click_and_drag());

    ui.painter()
        .rect_filled(avail_rect, CornerRadius::ZERO, Color32::from_rgb(8, 8, 10));

    let target_rect = compute_game_rect(avail_rect, state.game_aspect, state.game_scale);
    let clipped_painter = ui.painter().with_clip_rect(avail_rect);

    if let Some(tex_id) = state.viewport_texture_id {
        clipped_painter.image(
            tex_id,
            target_rect,
            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
            Color32::WHITE,
        );
    } else {
        let subtitle = if state.status.is_playing {
            "Waiting for camera output..."
        } else {
            "Press Play to run simulation"
        };
        paint_empty_viewport(
            ui,
            target_rect.intersect(avail_rect),
            &theme,
            "Game View",
            subtitle,
        );
    }

    // Subtle hairline border around letterboxed frame when fixed aspect or scaled < 1.0
    if state.game_aspect != GameAspect::Free || (state.game_scale - 1.0).abs() > 0.01 {
        clipped_painter.rect_stroke(
            target_rect,
            CornerRadius::ZERO,
            Stroke::new(1.0, theme.border),
            egui::StrokeKind::Outside,
        );
    }

    // Play Mode subtle accent border
    if state.status.is_playing {
        let play_border = Color32::from_rgba_unmultiplied(
            theme.sem_play.r(),
            theme.sem_play.g(),
            theme.sem_play.b(),
            175,
        );
        clipped_painter.rect_stroke(
            avail_rect.shrink(1.0),
            CornerRadius::ZERO,
            Stroke::new(2.0, play_border),
            egui::StrokeKind::Inside,
        );
    }

    // Record routing state
    let pointer_in_vp = ui.rect_contains_pointer(avail_rect);
    let any_mouse_down = ui.input(|i| i.pointer.any_down());
    state.game_viewport_rect = Some(target_rect.intersect(avail_rect));
    state.game_viewport_hovered = pointer_in_vp;
    if resp.clicked()
        || resp.drag_started()
        || (pointer_in_vp && ui.input(|i| i.pointer.any_pressed()))
    {
        state.game_viewport_focused = true;
        state.scene_viewport_focused = false;
    }
    if resp.dragged() || (pointer_in_vp && any_mouse_down) {
        state.viewport_pointer_dragging = true;
    } else if !any_mouse_down {
        state.viewport_pointer_dragging = false;
    }

    // 3. Optional Unity-style Translucent Stats Overlay
    if state.game_show_stats {
        paint_game_stats_overlay(ui, avail_rect, target_rect, state);
    }
}

fn compute_game_rect(avail: Rect, aspect: GameAspect, scale: f32) -> Rect {
    let clamped_scale = scale.clamp(0.5, 2.0);
    let base_size = if let Some(ratio) = aspect.ratio() {
        let avail_w = avail.width().max(1.0);
        let avail_h = avail.height().max(1.0);
        if avail_w / avail_h > ratio {
            vec2(avail_h * ratio, avail_h)
        } else {
            vec2(avail_w, avail_w / ratio)
        }
    } else {
        avail.size()
    };
    Rect::from_center_size(avail.center(), base_size * clamped_scale)
}

fn paint_empty_viewport(
    ui: &Ui,
    rect: Rect,
    theme: &crate::theme::Theme,
    title: &str,
    subtitle: &str,
) {
    if rect.width() < 60.0 || rect.height() < 40.0 {
        return;
    }
    let c = rect.center();
    let icon_rect = Rect::from_center_size(pos2(c.x, c.y - 18.0), vec2(26.0, 26.0));
    widgets::paint_icon(ui.painter(), icon_rect, IconKind::Cube, theme.text_3);
    ui.painter().text(
        pos2(c.x, c.y + 8.0),
        Align2::CENTER_CENTER,
        title,
        FontId::proportional(13.0),
        theme.text_2,
    );
    ui.painter().text(
        pos2(c.x, c.y + 26.0),
        Align2::CENTER_CENTER,
        subtitle,
        FontId::proportional(11.0),
        theme.text_3,
    );
}

fn paint_game_stats_overlay(ui: &Ui, avail_rect: Rect, target_rect: Rect, state: &EditorState) {
    let card_w = 216.0;
    let card_h = 152.0;
    if avail_rect.width() < card_w + 20.0 || avail_rect.height() < card_h + 20.0 {
        return;
    }

    let theme = &state.theme;
    let card = Rect::from_min_size(
        pos2(avail_rect.right() - card_w - 10.0, avail_rect.top() + 10.0),
        vec2(card_w, card_h),
    );
    let painter = ui.painter().with_clip_rect(avail_rect);

    let bg = Color32::from_rgba_unmultiplied(12, 13, 18, 212);
    let border = Color32::from_rgba_unmultiplied(
        theme.border_strong.r(),
        theme.border_strong.g(),
        theme.border_strong.b(),
        200,
    );
    painter.rect(
        card,
        CornerRadius::same(6),
        bg,
        Stroke::new(1.0, border),
        egui::StrokeKind::Inside,
    );

    // Header
    painter.text(
        pos2(card.left() + 10.0, card.top() + 13.0),
        Align2::LEFT_CENTER,
        "Statistics",
        FontId::proportional(11.5),
        Color32::from_rgb(240, 242, 248),
    );
    painter.line_segment(
        [
            pos2(card.left() + 8.0, card.top() + 24.0),
            pos2(card.right() - 8.0, card.top() + 24.0),
        ],
        Stroke::new(1.0, Color32::from_white_alpha(28)),
    );

    let stats = &state.runtime_stats_raw;
    let draw_calls = stats
        .get("rendering")
        .and_then(|r| r.get("drawCalls"))
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let set_pass = stats
        .get("rendering")
        .and_then(|r| r.get("setPassCalls"))
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let triangles = stats
        .get("rendering")
        .and_then(|r| r.get("triangles"))
        .and_then(|v| v.as_u64())
        .unwrap_or(0);

    let rows = [
        ("FPS", format!("{:.1}", state.fps_smoothed)),
        ("Frame", format!("{:.2} ms", state.frame_ms_smoothed)),
        ("UI", format!("{:.2} ms", state.ui_ms_smoothed)),
        ("Draw Calls", draw_calls.to_string()),
        ("SetPass", set_pass.to_string()),
        ("Triangles", format_compact_count(triangles)),
        (
            "Screen",
            format!(
                "{}x{}",
                target_rect.width().round() as u32,
                target_rect.height().round() as u32
            ),
        ),
    ];

    let mut y = card.top() + 36.0;
    for (k, v) in rows {
        painter.text(
            pos2(card.left() + 10.0, y),
            Align2::LEFT_CENTER,
            k,
            FontId::proportional(10.5),
            Color32::from_rgb(165, 170, 184),
        );
        painter.text(
            pos2(card.right() - 10.0, y),
            Align2::RIGHT_CENTER,
            v,
            FontId::monospace(10.5),
            Color32::from_rgb(238, 240, 246),
        );
        y += 16.0;
    }
}

fn format_compact_count(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.2}M", n as f64 / 1_000_000.0)
    } else if n >= 1_000 {
        format!("{:.1}k", n as f64 / 1_000.0)
    } else {
        n.to_string()
    }
}
