//! Scene viewport 3D Orientation Gizmo and HUD overlays.

use crate::{bridge::EditorBridge, state::EditorState};
use egui::{Align2, Color32, CornerRadius, FontId, Pos2, Rect, Sense, Stroke, Ui, pos2, vec2};
use serde_json::json;

/// Renders the interactive Scene viewport overlays:
/// - Play Mode border and top-center status pill
/// - Top-left tool / pivot space / snap status pills
/// - Top-right 3D Orientation Gizmo with clickable axis snap handles and Persp/Iso toggle
pub fn paint_scene_overlays(
    ui: &mut Ui,
    vp_rect: Rect,
    state: &mut EditorState,
    bridge: &EditorBridge,
) {
    if vp_rect.width() < 32.0 || vp_rect.height() < 32.0 {
        return;
    }

    let theme = state.theme.clone();
    let painter = ui.painter().with_clip_rect(vp_rect);

    // 1. Subtle Play Mode viewport frame + top-center banner
    if state.status.is_playing {
        let play_border = Color32::from_rgba_unmultiplied(
            theme.sem_play.r(),
            theme.sem_play.g(),
            theme.sem_play.b(),
            190,
        );
        painter.rect_stroke(
            vp_rect.shrink(1.0),
            CornerRadius::ZERO,
            Stroke::new(2.0, play_border),
            egui::StrokeKind::Inside,
        );

        let banner_text = if state.status.is_paused {
            "PLAY MODE · PAUSED"
        } else {
            "PLAY MODE ACTIVE"
        };
        let galley = painter.layout_no_wrap(
            banner_text.to_string(),
            FontId::proportional(10.5),
            Color32::WHITE,
        );
        let pill_size = vec2(galley.size().x + 20.0, 20.0);
        let pill_rect =
            Rect::from_center_size(pos2(vp_rect.center().x, vp_rect.top() + 18.0), pill_size);
        let bg = Color32::from_rgba_unmultiplied(
            theme.sem_play.r(),
            theme.sem_play.g(),
            theme.sem_play.b(),
            215,
        );
        painter.rect(
            pill_rect,
            CornerRadius::same(10),
            bg,
            Stroke::new(1.0, Color32::from_white_alpha(70)),
            egui::StrokeKind::Inside,
        );
        painter.text(
            pill_rect.center(),
            Align2::CENTER_CENTER,
            banner_text,
            FontId::proportional(10.5),
            Color32::WHITE,
        );
    }

    // 2. Top-left translucent tool + space + optional snap pills
    let pill_bg = if theme.dark_mode {
        Color32::from_rgba_unmultiplied(12, 12, 15, 196)
    } else {
        Color32::from_rgba_unmultiplied(245, 245, 248, 220)
    };
    let pill_border = Color32::from_rgba_unmultiplied(
        theme.border_strong.r(),
        theme.border_strong.g(),
        theme.border_strong.b(),
        180,
    );

    let mut cursor_x = vp_rect.left() + 10.0;
    let pill_y = vp_rect.top() + 10.0;

    let tool_label = format!(
        "{} · {}",
        state.active_tool.display_name(),
        state.pivot_space.display_name()
    );
    cursor_x += paint_hud_pill(
        &painter,
        pos2(cursor_x, pill_y),
        &tool_label,
        pill_bg,
        pill_border,
        theme.text,
    ) + 6.0;

    if state.scene_snap_enabled {
        let snap_label = format!("Snap {:.2}", state.scene_snap_step);
        cursor_x += paint_hud_pill(
            &painter,
            pos2(cursor_x, pill_y),
            &snap_label,
            Color32::from_rgba_unmultiplied(
                theme.sem_prefab.r(),
                theme.sem_prefab.g(),
                theme.sem_prefab.b(),
                46,
            ),
            Color32::from_rgba_unmultiplied(
                theme.sem_prefab.r(),
                theme.sem_prefab.g(),
                theme.sem_prefab.b(),
                150,
            ),
            theme.sem_prefab,
        ) + 6.0;
    }

    if state.scene_2d_mode {
        let _ = paint_hud_pill(
            &painter,
            pos2(cursor_x, pill_y),
            "2D",
            pill_bg,
            pill_border,
            theme.text_2,
        );
    }

    // 3. Top-right interactive 3D Orientation Gizmo (only if viewport has room)
    if vp_rect.width() >= 140.0 && vp_rect.height() >= 130.0 {
        paint_orientation_gizmo(ui, &painter, vp_rect, state, bridge, pill_bg, pill_border);
    }
}

fn paint_hud_pill(
    painter: &egui::Painter,
    min: Pos2,
    text: &str,
    bg: Color32,
    border: Color32,
    fg: Color32,
) -> f32 {
    let galley = painter.layout_no_wrap(text.to_string(), FontId::proportional(10.5), fg);
    let w = galley.size().x + 14.0;
    let rect = Rect::from_min_size(min, vec2(w, 20.0));
    painter.rect(
        rect,
        CornerRadius::same(5),
        bg,
        Stroke::new(1.0, border),
        egui::StrokeKind::Inside,
    );
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        text,
        FontId::proportional(10.5),
        fg,
    );
    w
}

struct AxisHandle {
    label: &'static str,
    dir: [f32; 3],
    positive: bool,
    color: Color32,
    snap_euler: [f32; 3],
}

fn paint_orientation_gizmo(
    ui: &mut Ui,
    painter: &egui::Painter,
    vp_rect: Rect,
    state: &mut EditorState,
    bridge: &EditorBridge,
    pill_bg: Color32,
    pill_border: Color32,
) {
    let theme = &state.theme;
    let center = pos2(vp_rect.right() - 48.0, vp_rect.top() + 46.0);
    let arm_len = 25.0;
    let gizmo_bounds = Rect::from_center_size(pos2(center.x, center.y + 10.0), vec2(84.0, 102.0));

    // Prevent viewport mouse forwarding when interacting with the orientation gizmo.
    if ui.rect_contains_pointer(gizmo_bounds) {
        state.scene_viewport_hovered = false;
    }

    // Subtle translucent backdrop disc behind the gizmo for readability on bright scenes
    let disc_bg = if theme.dark_mode {
        Color32::from_rgba_unmultiplied(12, 12, 16, 128)
    } else {
        Color32::from_rgba_unmultiplied(242, 242, 246, 165)
    };
    painter.circle(
        center,
        36.0,
        disc_bg,
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(128, 128, 140, 52)),
    );

    let (cam_right, cam_up, cam_forward) = camera_basis_from_euler(state.scene_cam_euler);

    let handles = [
        AxisHandle {
            label: "X",
            dir: [1.0, 0.0, 0.0],
            positive: true,
            color: theme.sem_x,
            snap_euler: [0.0, -90.0, 0.0],
        },
        AxisHandle {
            label: "-X",
            dir: [-1.0, 0.0, 0.0],
            positive: false,
            color: Color32::from_rgb(138, 70, 74),
            snap_euler: [0.0, 90.0, 0.0],
        },
        AxisHandle {
            label: "Y",
            dir: [0.0, 1.0, 0.0],
            positive: true,
            color: theme.sem_y,
            snap_euler: [90.0, 0.0, 0.0],
        },
        AxisHandle {
            label: "-Y",
            dir: [0.0, -1.0, 0.0],
            positive: false,
            color: Color32::from_rgb(66, 120, 92),
            snap_euler: [-90.0, 0.0, 0.0],
        },
        AxisHandle {
            label: "Z",
            dir: [0.0, 0.0, 1.0],
            positive: true,
            color: theme.sem_z,
            snap_euler: [0.0, 180.0, 0.0],
        },
        AxisHandle {
            label: "-Z",
            dir: [0.0, 0.0, -1.0],
            positive: false,
            color: Color32::from_rgb(72, 102, 152),
            snap_euler: [0.0, 0.0, 0.0],
        },
    ];

    // Project every axis into camera space:
    // cx = right (+screen X), cy = up (-screen Y), cz = forward (+into screen, further away).
    struct Projected {
        idx: Option<usize>, // None = center cube
        screen_pos: Pos2,
        depth: f32,
    }

    let mut items = Vec::with_capacity(7);
    items.push(Projected {
        idx: None,
        screen_pos: center,
        depth: 0.0,
    });
    for (i, h) in handles.iter().enumerate() {
        let cx = dot3(h.dir, cam_right);
        let cy = dot3(h.dir, cam_up);
        let cz = dot3(h.dir, cam_forward);
        let pos = pos2(center.x + cx * arm_len, center.y - cy * arm_len);
        items.push(Projected {
            idx: Some(i),
            screen_pos: pos,
            depth: cz,
        });
    }

    // Painter's algorithm: largest depth (furthest into screen) drawn first, closest drawn last.
    items.sort_by(|a, b| {
        b.depth
            .partial_cmp(&a.depth)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    let pointer_pos = ui.input(|i| i.pointer.hover_pos());
    let mut hovered_axis: Option<usize> = None;
    // Pick the front-most handle under the pointer (iterate closest-first).
    if let Some(pp) = pointer_pos {
        for item in items.iter().rev() {
            if let Some(i) = item.idx {
                let hit_r = if handles[i].positive { 9.5 } else { 7.5 };
                if item.screen_pos.distance(pp) <= hit_r {
                    hovered_axis = Some(i);
                    break;
                }
            }
        }
    }

    // Draw sorted gizmo elements
    for item in &items {
        match item.idx {
            None => {
                // Center cube
                let cube_rect = Rect::from_center_size(center, vec2(11.0, 11.0));
                let cube_fill = if theme.dark_mode {
                    Color32::from_rgb(76, 78, 88)
                } else {
                    Color32::from_rgb(172, 174, 184)
                };
                painter.rect(
                    cube_rect,
                    CornerRadius::same(2),
                    cube_fill,
                    Stroke::new(1.0, theme.border_strong),
                    egui::StrokeKind::Inside,
                );
            }
            Some(i) => {
                let h = &handles[i];
                let is_hovered = hovered_axis == Some(i);
                let front_factor = ((-item.depth + 1.0) * 0.5).clamp(0.25, 1.0);
                let tip = item.screen_pos;

                if h.positive {
                    // Stem line from center to sphere/cone tip
                    let line_alpha = ((0.55 + 0.45 * front_factor) * 255.0).round() as u8;
                    let stem_col = Color32::from_rgba_unmultiplied(
                        h.color.r(),
                        h.color.g(),
                        h.color.b(),
                        line_alpha,
                    );
                    painter.line_segment([center, tip], Stroke::new(2.0, stem_col));

                    // Axis sphere tip
                    let radius = if is_hovered { 8.5 } else { 7.2 };
                    let fill = if is_hovered {
                        brighten(h.color, 26)
                    } else {
                        h.color
                    };
                    painter.circle(
                        tip,
                        radius,
                        fill,
                        Stroke::new(
                            if is_hovered { 1.4 } else { 0.8 },
                            Color32::from_white_alpha(if is_hovered { 210 } else { 85 }),
                        ),
                    );
                    painter.text(
                        tip,
                        Align2::CENTER_CENTER,
                        h.label,
                        FontId::proportional(9.0),
                        Color32::WHITE,
                    );
                } else {
                    // Negative axis subtle stub + muted sphere
                    let stub_alpha = if is_hovered { 210 } else { 110 };
                    let stub_col = Color32::from_rgba_unmultiplied(
                        h.color.r(),
                        h.color.g(),
                        h.color.b(),
                        stub_alpha,
                    );
                    painter.line_segment([center, tip], Stroke::new(1.2, stub_col));
                    let radius = if is_hovered { 6.5 } else { 4.8 };
                    painter.circle(
                        tip,
                        radius,
                        stub_col,
                        Stroke::new(
                            1.0,
                            if is_hovered {
                                Color32::WHITE
                            } else {
                                Color32::from_white_alpha(55)
                            },
                        ),
                    );
                    if is_hovered {
                        painter.text(
                            tip,
                            Align2::CENTER_CENTER,
                            h.label,
                            FontId::proportional(8.0),
                            Color32::WHITE,
                        );
                    }
                }
            }
        }
    }

    // Handle click on any axis handle
    let gizmo_hit_rect = Rect::from_center_size(center, vec2(74.0, 74.0));
    let gizmo_resp = ui.interact(
        gizmo_hit_rect,
        ui.scope_id().with("scene_orientation_gizmo"),
        Sense::click(),
    );
    if hovered_axis.is_some() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if gizmo_resp.clicked()
        && let Some(axis_idx) = hovered_axis
    {
        let h = &handles[axis_idx];
        let pivot = state.scene_cam_pivot;
        let dx = state.scene_cam_pos[0] - pivot[0];
        let dy = state.scene_cam_pos[1] - pivot[1];
        let dz = state.scene_cam_pos[2] - pivot[2];
        let dist = (dx * dx + dy * dy + dz * dz).sqrt().max(2.5);
        let new_pos = [
            pivot[0] + h.dir[0] * dist,
            pivot[1] + h.dir[1] * dist,
            pivot[2] + h.dir[2] * dist,
        ];
        state.scene_cam_pos = new_pos;
        state.scene_cam_euler = h.snap_euler;
        bridge.mutate(
            "editor_camera_set",
            json!({
                "position": new_pos,
                "eulerAngles": h.snap_euler,
            }),
            format!("Snap Camera {}", h.label),
            false,
            false,
            false,
        );
    }

    // Clickable Persp / Iso toggle label directly below the orientation gizmo
    let proj_rect = Rect::from_center_size(pos2(center.x, center.y + 44.0), vec2(52.0, 18.0));
    let proj_resp = ui.interact(
        proj_rect,
        ui.scope_id().with("scene_gizmo_proj_toggle"),
        Sense::click(),
    );
    if proj_resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let proj_label = if state.scene_orthographic {
        "Iso"
    } else {
        "Persp"
    };
    let proj_fill = if proj_resp.hovered() {
        theme.selected_strong
    } else {
        pill_bg
    };
    painter.rect(
        proj_rect,
        CornerRadius::same(4),
        proj_fill,
        Stroke::new(1.0, pill_border),
        egui::StrokeKind::Inside,
    );
    painter.text(
        proj_rect.center(),
        Align2::CENTER_CENTER,
        proj_label,
        FontId::proportional(10.0),
        if proj_resp.hovered() {
            theme.text
        } else {
            theme.text_2
        },
    );
    if proj_resp.clicked() {
        state.scene_orthographic = !state.scene_orthographic;
        if !state.scene_orthographic {
            state.scene_2d_mode = false;
        }
        bridge.mutate(
            "editor_camera_set",
            json!({ "orthographic": state.scene_orthographic }),
            "Toggle Projection",
            false,
            false,
            false,
        );
    }
    proj_resp.on_hover_text("Click to toggle Perspective / Isometric projection");
}

/// Computes Unity left-handed camera world basis `(right, up, forward)` from Euler angles `[pitch, yaw, roll]` in degrees.
fn camera_basis_from_euler(euler_deg: [f32; 3]) -> ([f32; 3], [f32; 3], [f32; 3]) {
    let (sp, cp) = euler_deg[0].to_radians().sin_cos();
    let (sy, cy) = euler_deg[1].to_radians().sin_cos();
    let (sr, cr) = euler_deg[2].to_radians().sin_cos();

    // Intrinsic ZXY rotation R = Ry(yaw) * Rx(pitch) * Rz(roll) in Unity's left-handed Y-up space.
    let right = [cy * cr + sy * sp * sr, cp * sr, -sy * cr + cy * sp * sr];
    let up = [-cy * sr + sy * sp * cr, cp * cr, sy * sr + cy * sp * cr];
    let forward = [sy * cp, -sp, cy * cp];
    (right, up, forward)
}

#[inline]
fn dot3(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

#[inline]
fn brighten(c: Color32, delta: u8) -> Color32 {
    Color32::from_rgb(
        c.r().saturating_add(delta),
        c.g().saturating_add(delta),
        c.b().saturating_add(delta),
    )
}
