//! Unity `6000.0.71f1`-parity dedicated built-in Component Inspectors (`RectTransform`, `Camera`,
//! `Light`, `MeshFilter`, `MeshRenderer`, `SkinnedMeshRenderer`, `Canvas`, `CanvasScaler`,
//! `Image`, `RawImage`, `BoxCollider`, `SphereCollider`, `CapsuleCollider`, `MeshCollider`,
//! `Rigidbody`, `AudioSource`, `SpriteRenderer`, and `Animator`).
//!
//! All edits emit strongly typed `NativeGuiCommand`s over binary FFI (zero JSON transport) and
//! render any additional or prefab-overridden fields at the bottom so no serialized data is hidden.

use crate::{
    bridge::{EditorBridge, NativeGuiCommand, RefreshFlags},
    panels::property_drawers::{self, PropTarget},
    state::{EditorState, LiveDragUndoState, ObjectPickerState, SerializedProp, TransformData},
    theme::{FIELD_FONT, FIELD_HEIGHT, LABEL_FONT, Theme},
    widgets::{self, DragChange, IconKind},
};
use egui::{Color32, CornerRadius, Margin, Rect, RichText, Sense, Stroke, Ui, pos2, vec2};
use serde_json::{Value, json};
use std::collections::HashSet;

// ─────────────────────────────────────────────────────────────────────────────────────────────────
// 1. RectTransform Inspector (replaces Transform card on UI GameObjects)
// ─────────────────────────────────────────────────────────────────────────────────────────────────

const HORIZ_NAMES: [&str; 4] = ["left", "center", "right", "stretch"];
const VERT_NAMES: [&str; 4] = ["top", "middle", "bottom", "stretch"];

const HORIZ_ANCHORS: [(f32, f32); 4] = [(0.0, 0.0), (0.5, 0.5), (1.0, 1.0), (0.0, 1.0)];
const VERT_ANCHORS: [(f32, f32); 4] = [(1.0, 1.0), (0.5, 0.5), (0.0, 0.0), (0.0, 1.0)];

const HORIZ_PIVOTS: [f32; 4] = [0.0, 0.5, 1.0, 0.5];
const VERT_PIVOTS: [f32; 4] = [1.0, 0.5, 0.0, 0.5];

fn approx_eq(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-4
}

fn classify_axis(min: f32, max: f32, table: [(f32, f32); 4]) -> Option<usize> {
    table
        .iter()
        .position(|&(t_min, t_max)| approx_eq(min, t_min) && approx_eq(max, t_max))
}

fn axis_label(
    min: f32,
    max: f32,
    table: [(f32, f32); 4],
    names: [&'static str; 4],
) -> &'static str {
    classify_axis(min, max, table)
        .map(|i| names[i])
        .unwrap_or("custom")
}

/// Converts Unity `RectTransform` (`anchoredPosition`, `sizeDelta`, `pivot`) into `Left`/`Right`
/// (`offsetMin.x`, `-offsetMax.x`) and `Top`/`Bottom` (`-offsetMax.y`, `offsetMin.y`) edge insets.
pub(crate) fn rect_offsets_from_anchored(
    anchored_pos: [f32; 2],
    size_delta: [f32; 2],
    pivot: [f32; 2],
) -> (f32, f32, f32, f32) {
    let left = anchored_pos[0] - size_delta[0] * pivot[0];
    let right = -(anchored_pos[0] + size_delta[0] * (1.0 - pivot[0]));
    let bottom = anchored_pos[1] - size_delta[1] * pivot[1];
    let top = -(anchored_pos[1] + size_delta[1] * (1.0 - pivot[1]));
    (left, right, top, bottom)
}

/// Inverse of `rect_offsets_from_anchored` for one axis: converts `(min_inset, max_inset)`
/// (i.e. `(left, right)` or `(bottom, top)`) back into `(anchored_pos, size_delta)`.
pub(crate) fn anchored_from_rect_offsets(min_inset: f32, max_inset: f32, pivot: f32) -> (f32, f32) {
    let offset_min = min_inset;
    let offset_max = -max_inset;
    let size_delta = offset_max - offset_min;
    let anchored_pos = offset_min + size_delta * pivot;
    (anchored_pos, size_delta)
}

fn find_vec2_prop(props: &[SerializedProp], name: &str, default: [f32; 2]) -> [f32; 2] {
    props
        .iter()
        .find(|p| p.name == name)
        .map(|p| {
            [
                p.value
                    .get("x")
                    .and_then(|v| v.as_f64())
                    .unwrap_or(default[0] as f64) as f32,
                p.value
                    .get("y")
                    .and_then(|v| v.as_f64())
                    .unwrap_or(default[1] as f64) as f32,
            ]
        })
        .unwrap_or(default)
}

fn set_vec2_prop(props: &mut [SerializedProp], name: &str, val: [f32; 2]) {
    if let Some(p) = props.iter_mut().find(|p| p.name == name) {
        p.value = json!({ "x": val[0], "y": val[1] });
    }
}

fn paint_anchor_preset_glyph(
    painter: &egui::Painter,
    rect: Rect,
    theme: &Theme,
    anchor_min: [f32; 2],
    anchor_max: [f32; 2],
    pivot: [f32; 2],
    show_pivot: bool,
) {
    let inset = rect.shrink(5.0);
    // Parent rect frame
    painter.rect(
        inset,
        CornerRadius::same(2),
        theme.input,
        Stroke::new(1.0, theme.border_strong),
        egui::StrokeKind::Inside,
    );

    let stretch_x = !approx_eq(anchor_min[0], anchor_max[0]);
    let stretch_y = !approx_eq(anchor_min[1], anchor_max[1]);

    // Map Unity Y (0=bottom, 1=top) to screen Y (top..bottom).
    let x0 = inset.left() + inset.width() * anchor_min[0].clamp(0.0, 1.0);
    let x1 = inset.left() + inset.width() * anchor_max[0].clamp(0.0, 1.0);
    let y0 = inset.bottom() - inset.height() * anchor_max[1].clamp(0.0, 1.0);
    let y1 = inset.bottom() - inset.height() * anchor_min[1].clamp(0.0, 1.0);

    let anchor_col = Color32::from_rgb(235, 92, 92);
    let stretch_col = theme.sem_prefab;

    // Crosshair guides
    if stretch_x {
        let mid_y = (y0 + y1) * 0.5;
        painter.line_segment(
            [
                pos2(inset.left() + 2.0, mid_y),
                pos2(inset.right() - 2.0, mid_y),
            ],
            Stroke::new(1.5, stretch_col),
        );
    } else {
        painter.line_segment(
            [pos2(x0, inset.top() + 1.0), pos2(x0, inset.bottom() - 1.0)],
            Stroke::new(1.0, anchor_col.linear_multiply(0.55)),
        );
    }

    if stretch_y {
        let mid_x = (x0 + x1) * 0.5;
        painter.line_segment(
            [
                pos2(mid_x, inset.top() + 2.0),
                pos2(mid_x, inset.bottom() - 2.0),
            ],
            Stroke::new(1.5, stretch_col),
        );
    } else {
        painter.line_segment(
            [pos2(inset.left() + 1.0, y0), pos2(inset.right() - 1.0, y0)],
            Stroke::new(1.0, anchor_col.linear_multiply(0.55)),
        );
    }

    // Inner child indicator box
    let child_rect = Rect::from_center_size(
        pos2((x0 + x1) * 0.5, (y0 + y1) * 0.5),
        vec2(
            if stretch_x {
                (x1 - x0 - 6.0).max(8.0)
            } else {
                9.0
            },
            if stretch_y {
                (y1 - y0 - 6.0).max(8.0)
            } else {
                9.0
            },
        ),
    )
    .intersect(inset.shrink(2.0));
    painter.rect(
        child_rect,
        CornerRadius::same(1),
        theme.elevated,
        Stroke::new(1.0, theme.text_2),
        egui::StrokeKind::Inside,
    );

    if show_pivot {
        let px = child_rect.left() + child_rect.width() * pivot[0].clamp(0.0, 1.0);
        let py = child_rect.bottom() - child_rect.height() * pivot[1].clamp(0.0, 1.0);
        painter.circle_filled(pos2(px, py), 2.5, Color32::from_rgb(245, 200, 70));
    } else if !stretch_x && !stretch_y {
        painter.circle_filled(pos2(x0, y0), 2.2, anchor_col);
    }
}

fn draw_compact_labeled_f32(
    ui: &mut Ui,
    theme: &Theme,
    label: &str,
    value: &mut f32,
    width: f32,
    speed: f64,
) -> DragChange {
    ui.allocate_ui_with_layout(
        vec2(width.max(48.0), FIELD_HEIGHT + 14.0),
        egui::Layout::top_down(egui::Align::Min),
        |ui| {
            ui.set_max_width(width.max(48.0));
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.add(
                egui::Label::new(RichText::new(label).size(10.5).color(theme.text_2)).truncate(),
            );
            let resp = widgets::scalar_drag_f32(ui, theme, value, speed, 2);
            DragChange::from_response(&resp)
        },
    )
    .inner
}

/// Renders Unity's `RectTransform` component card (replacing the standard `Transform` card on
/// UI GameObjects) with clickable 4×4 Anchor Presets popup, dynamic `Pos X/Y/Width/Height` vs
/// `Left/Right/Top/Bottom` fields, foldable `Anchors`, `Pivot`, `Rotation`, and `Scale`.
pub fn draw_rect_transform_card(
    ui: &mut Ui,
    state: &mut EditorState,
    bridge: &EditorBridge,
    go_id: &str,
    rect_comp_id: &str,
    is_prefab_instance: bool,
) {
    let theme = state.theme.clone();
    let collapse_key = rect_comp_id.to_string();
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

    let props_snapshot = state
        .inspected_component_props
        .get(rect_comp_id)
        .cloned()
        .unwrap_or_default();

    let mut anchor_min = find_vec2_prop(&props_snapshot, "m_AnchorMin", [0.5, 0.5]);
    let mut anchor_max = find_vec2_prop(&props_snapshot, "m_AnchorMax", [0.5, 0.5]);
    let mut anchored_pos = find_vec2_prop(&props_snapshot, "m_AnchoredPosition", [0.0, 0.0]);
    let mut size_delta = find_vec2_prop(&props_snapshot, "m_SizeDelta", [100.0, 100.0]);
    let mut pivot = find_vec2_prop(&props_snapshot, "m_Pivot", [0.5, 0.5]);

    let overridden_paths = if is_prefab_instance {
        state
            .inspected_prefab_overrides
            .as_ref()
            .filter(|o| o.go_id == go_id)
            .map(|o| o.overridden_paths.clone())
    } else {
        None
    };

    let anchors_overridden =
        property_drawers::is_path_overridden(overridden_paths.as_ref(), "m_AnchorMin")
            || property_drawers::is_path_overridden(overridden_paths.as_ref(), "m_AnchorMax");
    let pivot_overridden =
        property_drawers::is_path_overridden(overridden_paths.as_ref(), "m_Pivot");
    let rot_overridden =
        property_drawers::is_path_overridden(overridden_paths.as_ref(), "m_LocalRotation")
            || property_drawers::is_path_overridden(
                overridden_paths.as_ref(),
                "m_LocalEulerAnglesHint",
            );
    let scale_overridden =
        property_drawers::is_path_overridden(overridden_paths.as_ref(), "m_LocalScale");

    let mut toggle_collapse = false;
    let mut reset_rect = false;
    let mut preset_chosen: Option<([f32; 2], [f32; 2], Option<[f32; 2]>, bool)> = None;
    let mut anchored_change = DragChange::default();
    let mut size_change = DragChange::default();
    let mut anchor_min_change = DragChange::default();
    let mut anchor_max_change = DragChange::default();
    let mut pivot_change = DragChange::default();
    let mut pos_z_change = DragChange::default();
    let mut rot_change = DragChange::default();
    let mut scale_change = DragChange::default();

    let anchors_fold_id = egui::Id::NULL.with(("rect_anchors_fold", rect_comp_id));
    let mut anchors_open = ui.data_mut(|d| d.get_temp::<bool>(anchors_fold_id).unwrap_or(false));

    let card_avail_w = ui.available_width().max(120.0);
    egui::Frame::NONE.fill(theme.panel).show(ui, |ui| {
        ui.set_min_width(card_avail_w);
        ui.set_max_width(card_avail_w);
        ui.spacing_mut().item_spacing.y = 0.0;

        // Card Header
        egui::Frame::NONE
            .fill(theme.elevated)
            .inner_margin(Margin::symmetric(10, 4))
            .show(ui, |ui| {
                let hdr_w = (card_avail_w - 20.0).max(100.0);
                ui.set_min_width(hdr_w);
                ui.set_max_width(hdr_w);
                ui.allocate_ui_with_layout(
                    vec2(hdr_w, 20.0),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.set_min_height(20.0);
                        ui.set_max_height(20.0);
                        ui.spacing_mut().item_spacing.x = 7.0;
                    let chev = if collapsed {
                        IconKind::ChevronRight
                    } else {
                        IconKind::ChevronDown
                    };
                    let chev_resp =
                        widgets::icon_widget(ui, 12.0, chev, theme.text_3).interact(Sense::click());
                    widgets::icon_widget(ui, 16.0, IconKind::RectTool, theme.sem_prefab);
                    let title_resp = ui.add(
                        egui::Label::new(
                            crate::theme::heading("Rect Transform").color(theme.text),
                        )
                        .sense(Sense::click()),
                    );
                    if chev_resp.clicked() || title_resp.clicked() {
                        toggle_collapse = true;
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let button =
                            widgets::icon_widget(ui, 16.0, IconKind::DotsVertical, theme.text_2)
                                .interact(Sense::click())
                                .on_hover_text("RectTransform settings");
                        egui::Popup::menu(&button).show(|ui| {
                            if ui.button("Reset").clicked() {
                                reset_rect = true;
                                ui.close();
                            }
                        });
                    });
                });
            });

        if !collapsed {
            egui::Frame::NONE
                .inner_margin(Margin::symmetric(10, 6))
                .show(ui, |ui| {
                    let body_w = (card_avail_w - 20.0).max(120.0);
                    ui.set_min_width(body_w);
                    ui.set_max_width(body_w);
                    ui.spacing_mut().item_spacing.y = 6.0;

                    let stretch_x = !approx_eq(anchor_min[0], anchor_max[0]);
                    let stretch_y = !approx_eq(anchor_min[1], anchor_max[1]);
                    let (mut left, mut right, mut top, mut bottom) =
                        rect_offsets_from_anchored(anchored_pos, size_delta, pivot);

                    // Top section: [Anchor Preset Square] | [Pos X/Left | Pos Y/Top | Pos Z]
                    //                                     | [Width/Right | Height/Bottom]
                    let preset_col_w = 64.0;
                    let fields_w = (body_w - preset_col_w - 8.0).max(140.0);
                    let col_gap = 6.0;
                    let col_w = ((fields_w - col_gap * 2.0) / 3.0).floor().max(42.0);

                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;

                        // Left: Anchor Presets Square button + popup
                        ui.allocate_ui_with_layout(
                            vec2(preset_col_w, 76.0),
                            egui::Layout::top_down(egui::Align::Center),
                            |ui| {
                                ui.spacing_mut().item_spacing.y = 2.0;
                                let h_lbl = axis_label(
                                    anchor_min[0],
                                    anchor_max[0],
                                    HORIZ_ANCHORS,
                                    HORIZ_NAMES,
                                );
                                let v_lbl = axis_label(
                                    anchor_min[1],
                                    anchor_max[1],
                                    VERT_ANCHORS,
                                    VERT_NAMES,
                                );
                                ui.label(
                                    RichText::new(h_lbl).size(9.5).color(theme.text_3),
                                );
                                let (sq_rect, sq_resp) =
                                    ui.allocate_exact_size(vec2(48.0, 48.0), Sense::click());
                                let bg = if sq_resp.hovered() {
                                    theme.elevated
                                } else {
                                    theme.panel_alt
                                };
                                let border = if sq_resp.hovered() {
                                    theme.sem_prefab
                                } else {
                                    theme.border
                                };
                                ui.painter().rect(
                                    sq_rect,
                                    theme.small_radius(),
                                    bg,
                                    Stroke::new(1.0, border),
                                    egui::StrokeKind::Inside,
                                );
                                paint_anchor_preset_glyph(
                                    ui.painter(),
                                    sq_rect,
                                    &theme,
                                    anchor_min,
                                    anchor_max,
                                    pivot,
                                    false,
                                );
                                ui.label(
                                    RichText::new(v_lbl).size(9.5).color(theme.text_3),
                                );

                                let sq_resp = sq_resp.on_hover_text(
                                    "Anchor Presets (Shift: Also set pivot, Alt: Also set position)",
                                );
                                egui::Popup::menu(&sq_resp).show(|ui| {
                                    let mods = ui.input(|i| i.modifiers);
                                    let set_pivot = mods.shift;
                                    let set_pos = mods.alt;
                                    ui.set_min_width(214.0);
                                    ui.label(
                                        RichText::new("Anchor Presets")
                                            .size(11.5)
                                            .strong()
                                            .color(theme.text),
                                    );
                                    ui.label(
                                        RichText::new(format!(
                                            "Shift: Also set pivot{}   Alt: Also set position{}",
                                            if set_pivot { " [ON]" } else { "" },
                                            if set_pos { " [ON]" } else { "" },
                                        ))
                                        .size(9.5)
                                        .color(theme.text_3),
                                    );
                                    ui.separator();

                                    // Column header labels
                                    ui.horizontal(|ui| {
                                        ui.add_space(42.0);
                                        for h_name in HORIZ_NAMES {
                                            ui.allocate_ui_with_layout(
                                                vec2(38.0, 14.0),
                                                egui::Layout::centered_and_justified(
                                                    egui::Direction::LeftToRight,
                                                ),
                                                |ui| {
                                                    ui.label(
                                                        RichText::new(h_name)
                                                            .size(9.5)
                                                            .color(theme.text_3),
                                                    );
                                                },
                                            );
                                        }
                                    });

                                    for (vi, &v_name) in VERT_NAMES.iter().enumerate() {
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = 4.0;
                                            ui.allocate_ui_with_layout(
                                                vec2(38.0, 34.0),
                                                egui::Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    ui.label(
                                                        RichText::new(v_name)
                                                            .size(9.5)
                                                            .color(theme.text_3),
                                                    );
                                                },
                                            );
                                            for hi in 0..4 {
                                                let p_min = [HORIZ_ANCHORS[hi].0, VERT_ANCHORS[vi].0];
                                                let p_max = [HORIZ_ANCHORS[hi].1, VERT_ANCHORS[vi].1];
                                                let p_piv = [HORIZ_PIVOTS[hi], VERT_PIVOTS[vi]];
                                                let is_cur = approx_eq(anchor_min[0], p_min[0])
                                                    && approx_eq(anchor_min[1], p_min[1])
                                                    && approx_eq(anchor_max[0], p_max[0])
                                                    && approx_eq(anchor_max[1], p_max[1]);
                                                let (cell, resp) = ui.allocate_exact_size(
                                                    vec2(34.0, 34.0),
                                                    Sense::click(),
                                                );
                                                ui.painter().rect(
                                                    cell,
                                                    theme.small_radius(),
                                                    if is_cur {
                                                        theme.selected
                                                    } else if resp.hovered() {
                                                        theme.elevated
                                                    } else {
                                                        theme.panel
                                                    },
                                                    Stroke::new(
                                                        1.0,
                                                        if is_cur || resp.hovered() {
                                                            theme.sem_prefab
                                                        } else {
                                                            theme.border
                                                        },
                                                    ),
                                                    egui::StrokeKind::Inside,
                                                );
                                                paint_anchor_preset_glyph(
                                                    ui.painter(),
                                                    cell,
                                                    &theme,
                                                    p_min,
                                                    p_max,
                                                    p_piv,
                                                    set_pivot,
                                                );
                                                if resp
                                                    .on_hover_text(format!(
                                                        "{v_name} / {}",
                                                        HORIZ_NAMES[hi]
                                                    ))
                                                    .clicked()
                                                {
                                                    preset_chosen = Some((
                                                        p_min,
                                                        p_max,
                                                        set_pivot.then_some(p_piv),
                                                        set_pos,
                                                    ));
                                                    ui.close();
                                                }
                                            }
                                        });
                                    }
                                });
                            },
                        );

                        // Right: Dynamic 2-row RectTransform fields
                        ui.vertical(|ui| {
                            ui.set_min_width(fields_w);
                            ui.set_max_width(fields_w);
                            ui.spacing_mut().item_spacing.y = 4.0;

                            // Row 1: Pos X / Left | Pos Y / Top | Pos Z
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = col_gap;
                                if stretch_x {
                                    let ch = draw_compact_labeled_f32(
                                        ui, &theme, "Left", &mut left, col_w, 0.5,
                                    );
                                    if ch.changed || ch.stopped {
                                        let (ap, sd) =
                                            anchored_from_rect_offsets(left, right, pivot[0]);
                                        anchored_pos[0] = ap;
                                        size_delta[0] = sd;
                                        anchored_change = anchored_change.merge(ch);
                                        size_change = size_change.merge(ch);
                                    }
                                } else {
                                    let ch = draw_compact_labeled_f32(
                                        ui,
                                        &theme,
                                        "Pos X",
                                        &mut anchored_pos[0],
                                        col_w,
                                        0.5,
                                    );
                                    anchored_change = anchored_change.merge(ch);
                                }

                                if stretch_y {
                                    let ch = draw_compact_labeled_f32(
                                        ui, &theme, "Top", &mut top, col_w, 0.5,
                                    );
                                    if ch.changed || ch.stopped {
                                        let (ap, sd) =
                                            anchored_from_rect_offsets(bottom, top, pivot[1]);
                                        anchored_pos[1] = ap;
                                        size_delta[1] = sd;
                                        anchored_change = anchored_change.merge(ch);
                                        size_change = size_change.merge(ch);
                                    }
                                } else {
                                    let ch = draw_compact_labeled_f32(
                                        ui,
                                        &theme,
                                        "Pos Y",
                                        &mut anchored_pos[1],
                                        col_w,
                                        0.5,
                                    );
                                    anchored_change = anchored_change.merge(ch);
                                }

                                pos_z_change = draw_compact_labeled_f32(
                                    ui,
                                    &theme,
                                    "Pos Z",
                                    &mut tf.local_position[2],
                                    col_w,
                                    0.1,
                                );
                            });

                            // Row 2: Width / Right | Height / Bottom
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = col_gap;
                                if stretch_x {
                                    let ch = draw_compact_labeled_f32(
                                        ui, &theme, "Right", &mut right, col_w, 0.5,
                                    );
                                    if ch.changed || ch.stopped {
                                        let (ap, sd) =
                                            anchored_from_rect_offsets(left, right, pivot[0]);
                                        anchored_pos[0] = ap;
                                        size_delta[0] = sd;
                                        anchored_change = anchored_change.merge(ch);
                                        size_change = size_change.merge(ch);
                                    }
                                } else {
                                    let ch = draw_compact_labeled_f32(
                                        ui,
                                        &theme,
                                        "Width",
                                        &mut size_delta[0],
                                        col_w,
                                        0.5,
                                    );
                                    size_change = size_change.merge(ch);
                                }

                                if stretch_y {
                                    let ch = draw_compact_labeled_f32(
                                        ui, &theme, "Bottom", &mut bottom, col_w, 0.5,
                                    );
                                    if ch.changed || ch.stopped {
                                        let (ap, sd) =
                                            anchored_from_rect_offsets(bottom, top, pivot[1]);
                                        anchored_pos[1] = ap;
                                        size_delta[1] = sd;
                                        anchored_change = anchored_change.merge(ch);
                                        size_change = size_change.merge(ch);
                                    }
                                } else {
                                    let ch = draw_compact_labeled_f32(
                                        ui,
                                        &theme,
                                        "Height",
                                        &mut size_delta[1],
                                        col_w,
                                        0.5,
                                    );
                                    size_change = size_change.merge(ch);
                                }
                            });
                        });
                    });

                    // Foldable Anchors (Min / Max)
                    ui.spacing_mut().item_spacing.y =
                        crate::theme::PROPERTY_PITCH - FIELD_HEIGHT;
                    let hdr = ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        let ico = if anchors_open {
                            IconKind::ChevronDown
                        } else {
                            IconKind::ChevronRight
                        };
                        let chev = widgets::icon_widget(ui, 11.0, ico, theme.text_3)
                            .interact(Sense::click());
                        let lbl = ui.add(
                            egui::Label::new(
                                RichText::new("Anchors")
                                    .size(LABEL_FONT)
                                    .color(if anchors_overridden {
                                        theme.text
                                    } else {
                                        theme.text_2
                                    }),
                            )
                            .sense(Sense::click()),
                        );
                        chev.clicked() || lbl.clicked()
                    });
                    if hdr.inner {
                        anchors_open = !anchors_open;
                        ui.data_mut(|d| d.insert_temp(anchors_fold_id, anchors_open));
                    }
                    if anchors_open {
                        ui.indent(anchors_fold_id, |ui| {
                            widgets::property_row(
                                ui,
                                &theme,
                                "Min",
                                property_drawers::is_path_overridden(
                                    overridden_paths.as_ref(),
                                    "m_AnchorMin",
                                ),
                                |ui| {
                                    anchor_min_change = widgets::vec2_editor_drag(
                                        ui,
                                        &theme,
                                        &mut anchor_min,
                                        0.01,
                                    );
                                },
                            );
                            widgets::property_row(
                                ui,
                                &theme,
                                "Max",
                                property_drawers::is_path_overridden(
                                    overridden_paths.as_ref(),
                                    "m_AnchorMax",
                                ),
                                |ui| {
                                    anchor_max_change = widgets::vec2_editor_drag(
                                        ui,
                                        &theme,
                                        &mut anchor_max,
                                        0.01,
                                    );
                                },
                            );
                        });
                    }

                    // Pivot
                    widgets::property_row(ui, &theme, "Pivot", pivot_overridden, |ui| {
                        pivot_change = widgets::vec2_editor_drag(ui, &theme, &mut pivot, 0.01);
                    });

                    // Rotation
                    widgets::property_row(ui, &theme, "Rotation", rot_overridden, |ui| {
                        rot_change =
                            widgets::vec3_editor_drag(ui, &theme, &mut tf.local_euler_angles, 0.5);
                    });

                    // Scale
                    widgets::property_row(ui, &theme, "Scale", scale_overridden, |ui| {
                        scale_change =
                            widgets::vec3_editor_drag(ui, &theme, &mut tf.local_scale, 0.02);
                    });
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

    if reset_rect {
        let reset_min = [0.5, 0.5];
        let reset_max = [0.5, 0.5];
        let reset_pos = [0.0, 0.0];
        let reset_size = [100.0, 100.0];
        let reset_piv = [0.5, 0.5];
        bridge.send_command(
            NativeGuiCommand::UndoBeginGroup {
                name: "Reset RectTransform".into(),
            },
            "Begin Reset RectTransform",
            RefreshFlags::NONE,
        );
        for (path, v) in [
            ("m_AnchorMin", reset_min),
            ("m_AnchorMax", reset_max),
            ("m_AnchoredPosition", reset_pos),
            ("m_SizeDelta", reset_size),
            ("m_Pivot", reset_piv),
        ] {
            bridge.send_command(
                NativeGuiCommand::PropertySet {
                    target_id: rect_comp_id.to_string(),
                    property_path: path.into(),
                    value: json!({ "x": v[0], "y": v[1] }),
                    undo_group_name: None,
                },
                "Reset RectTransform",
                RefreshFlags::NONE,
            );
        }
        bridge.send_command(
            NativeGuiCommand::TransformSet {
                id: go_id.into(),
                space: "local".into(),
                position: None,
                local_position: Some([0.0, 0.0, 0.0]),
                euler_angles: None,
                local_euler_angles: Some([0.0, 0.0, 0.0]),
                local_scale: Some([1.0, 1.0, 1.0]),
                undo_group_name: None,
            },
            "Reset RectTransform",
            RefreshFlags::new(false, true, false),
        );
        bridge.send_command(
            NativeGuiCommand::UndoEndGroup { collapse: true },
            "End Reset RectTransform",
            RefreshFlags::NONE,
        );
        if let Some(props) = state.inspected_component_props.get_mut(rect_comp_id) {
            set_vec2_prop(props, "m_AnchorMin", reset_min);
            set_vec2_prop(props, "m_AnchorMax", reset_max);
            set_vec2_prop(props, "m_AnchoredPosition", reset_pos);
            set_vec2_prop(props, "m_SizeDelta", reset_size);
            set_vec2_prop(props, "m_Pivot", reset_piv);
        }
        tf.local_position = [0.0; 3];
        tf.local_euler_angles = [0.0; 3];
        tf.local_scale = [1.0; 3];
        state.inspected_transform = Some(tf);
        return;
    }

    if let Some((new_min, new_max, new_pivot, also_pos)) = preset_chosen {
        bridge.send_command(
            NativeGuiCommand::UndoBeginGroup {
                name: "Change Anchor Preset".into(),
            },
            "Begin Anchor Preset",
            RefreshFlags::NONE,
        );
        bridge.send_command(
            NativeGuiCommand::PropertySet {
                target_id: rect_comp_id.to_string(),
                property_path: "m_AnchorMin".into(),
                value: json!({ "x": new_min[0], "y": new_min[1] }),
                undo_group_name: None,
            },
            "Set Anchor Min",
            RefreshFlags::new(false, true, false),
        );
        bridge.send_command(
            NativeGuiCommand::PropertySet {
                target_id: rect_comp_id.to_string(),
                property_path: "m_AnchorMax".into(),
                value: json!({ "x": new_max[0], "y": new_max[1] }),
                undo_group_name: None,
            },
            "Set Anchor Max",
            RefreshFlags::new(false, true, false),
        );
        if let Some(piv) = new_pivot {
            bridge.send_command(
                NativeGuiCommand::PropertySet {
                    target_id: rect_comp_id.to_string(),
                    property_path: "m_Pivot".into(),
                    value: json!({ "x": piv[0], "y": piv[1] }),
                    undo_group_name: None,
                },
                "Set Pivot",
                RefreshFlags::new(false, true, false),
            );
        }
        if also_pos {
            let stretch_x_new = !approx_eq(new_min[0], new_max[0]);
            let stretch_y_new = !approx_eq(new_min[1], new_max[1]);
            let new_ap = [0.0f32, 0.0f32];
            let new_sd = [
                if stretch_x_new { 0.0 } else { size_delta[0] },
                if stretch_y_new { 0.0 } else { size_delta[1] },
            ];
            bridge.send_command(
                NativeGuiCommand::PropertySet {
                    target_id: rect_comp_id.to_string(),
                    property_path: "m_AnchoredPosition".into(),
                    value: json!({ "x": new_ap[0], "y": new_ap[1] }),
                    undo_group_name: None,
                },
                "Set Anchored Position",
                RefreshFlags::new(false, true, false),
            );
            if stretch_x_new || stretch_y_new {
                bridge.send_command(
                    NativeGuiCommand::PropertySet {
                        target_id: rect_comp_id.to_string(),
                        property_path: "m_SizeDelta".into(),
                        value: json!({ "x": new_sd[0], "y": new_sd[1] }),
                        undo_group_name: None,
                    },
                    "Set Size Delta",
                    RefreshFlags::new(false, true, false),
                );
            }
            if let Some(props) = state.inspected_component_props.get_mut(rect_comp_id) {
                set_vec2_prop(props, "m_AnchoredPosition", new_ap);
                if stretch_x_new || stretch_y_new {
                    set_vec2_prop(props, "m_SizeDelta", new_sd);
                }
            }
        }
        bridge.send_command(
            NativeGuiCommand::UndoEndGroup { collapse: true },
            "End Anchor Preset",
            RefreshFlags::new(false, true, false),
        );
        if let Some(props) = state.inspected_component_props.get_mut(rect_comp_id) {
            set_vec2_prop(props, "m_AnchorMin", new_min);
            set_vec2_prop(props, "m_AnchorMax", new_max);
            if let Some(piv) = new_pivot {
                set_vec2_prop(props, "m_Pivot", piv);
            }
        }
        return;
    }

    let commit_rect_vec2 =
        |path: &str, label: &str, v: [f32; 2], ch: DragChange, state: &mut EditorState| {
            if ch.changed || ch.stopped {
                if let Some(props) = state.inspected_component_props.get_mut(rect_comp_id) {
                    set_vec2_prop(props, path, v);
                }
                let key = format!("rect::{rect_comp_id}::{path}");
                property_drawers::commit_coalesced_edit(
                    &mut state.active_live_drag,
                    bridge,
                    &key,
                    label,
                    NativeGuiCommand::PropertySet {
                        target_id: rect_comp_id.to_string(),
                        property_path: path.into(),
                        value: json!({ "x": v[0], "y": v[1] }),
                        undo_group_name: None,
                    },
                    ch,
                    RefreshFlags::new(false, true, false),
                );
            }
        };

    if (anchored_change.changed || anchored_change.stopped)
        && (size_change.changed || size_change.stopped)
    {
        if let Some(props) = state.inspected_component_props.get_mut(rect_comp_id) {
            set_vec2_prop(props, "m_AnchoredPosition", anchored_pos);
            set_vec2_prop(props, "m_SizeDelta", size_delta);
        }
        let pair_ch = anchored_change.merge(size_change);
        let group_key = format!("rect::{rect_comp_id}::offsets");
        let key_ap = format!("rect::{rect_comp_id}::m_AnchoredPosition");
        let key_sd = format!("rect::{rect_comp_id}::m_SizeDelta");
        property_drawers::commit_coalesced_pair(
            &mut state.active_live_drag,
            bridge,
            &group_key,
            "Edit RectTransform Offsets",
            &key_ap,
            NativeGuiCommand::PropertySet {
                target_id: rect_comp_id.to_string(),
                property_path: "m_AnchoredPosition".into(),
                value: json!({ "x": anchored_pos[0], "y": anchored_pos[1] }),
                undo_group_name: None,
            },
            &key_sd,
            NativeGuiCommand::PropertySet {
                target_id: rect_comp_id.to_string(),
                property_path: "m_SizeDelta".into(),
                value: json!({ "x": size_delta[0], "y": size_delta[1] }),
                undo_group_name: None,
            },
            pair_ch,
            RefreshFlags::new(false, true, false),
        );
    } else {
        commit_rect_vec2(
            "m_AnchoredPosition",
            "Edit Anchored Position",
            anchored_pos,
            anchored_change,
            state,
        );
        commit_rect_vec2(
            "m_SizeDelta",
            "Edit Size Delta",
            size_delta,
            size_change,
            state,
        );
    }
    commit_rect_vec2(
        "m_AnchorMin",
        "Edit Anchor Min",
        anchor_min,
        anchor_min_change,
        state,
    );
    commit_rect_vec2(
        "m_AnchorMax",
        "Edit Anchor Max",
        anchor_max,
        anchor_max_change,
        state,
    );
    commit_rect_vec2("m_Pivot", "Edit Pivot", pivot, pivot_change, state);

    if pos_z_change.changed || pos_z_change.stopped {
        let key = format!("tf::pos::{go_id}");
        property_drawers::commit_coalesced_edit(
            &mut state.active_live_drag,
            bridge,
            &key,
            "Edit RectTransform Z",
            NativeGuiCommand::TransformSet {
                id: go_id.into(),
                space: "local".into(),
                position: None,
                local_position: Some(tf.local_position),
                euler_angles: None,
                local_euler_angles: None,
                local_scale: None,
                undo_group_name: Some("Edit RectTransform Z".into()),
            },
            pos_z_change,
            RefreshFlags::new(false, true, false),
        );
        state.inspected_transform = Some(tf);
    } else if rot_change.changed || rot_change.stopped {
        let key = format!("tf::rot::{go_id}");
        property_drawers::commit_coalesced_edit(
            &mut state.active_live_drag,
            bridge,
            &key,
            "Rotate RectTransform",
            NativeGuiCommand::TransformSet {
                id: go_id.into(),
                space: "local".into(),
                position: None,
                local_position: None,
                euler_angles: None,
                local_euler_angles: Some(tf.local_euler_angles),
                local_scale: None,
                undo_group_name: Some("Rotate RectTransform".into()),
            },
            rot_change,
            RefreshFlags::new(false, true, false),
        );
        state.inspected_transform = Some(tf);
    } else if scale_change.changed || scale_change.stopped {
        let key = format!("tf::scale::{go_id}");
        property_drawers::commit_coalesced_edit(
            &mut state.active_live_drag,
            bridge,
            &key,
            "Scale RectTransform",
            NativeGuiCommand::TransformSet {
                id: go_id.into(),
                space: "local".into(),
                position: None,
                local_position: None,
                euler_angles: None,
                local_euler_angles: None,
                local_scale: Some(tf.local_scale),
                undo_group_name: Some("Scale RectTransform".into()),
            },
            scale_change,
            RefreshFlags::new(false, true, false),
        );
        state.inspected_transform = Some(tf);
    }
}

// ─────────────────────────────────────────────────────────────────────────────────────────────────
// 2. Built-in Standard Component Inspector Layouts
// ─────────────────────────────────────────────────────────────────────────────────────────────────

struct BuiltinCtx<'a> {
    theme: &'a Theme,
    target: PropTarget<'a>,
    overridden: Option<&'a HashSet<String>>,
    layers: &'a [(i32, String)],
    picker: &'a mut Option<ObjectPickerState>,
    live_drag: &'a mut Option<LiveDragUndoState>,
    bridge: &'a EditorBridge,
    consumed: Vec<bool>,
}

impl<'a> BuiltinCtx<'a> {
    fn new(
        theme: &'a Theme,
        target: PropTarget<'a>,
        overridden: Option<&'a HashSet<String>>,
        layers: &'a [(i32, String)],
        picker: &'a mut Option<ObjectPickerState>,
        live_drag: &'a mut Option<LiveDragUndoState>,
        bridge: &'a EditorBridge,
        prop_len: usize,
    ) -> Self {
        Self {
            theme,
            target,
            overridden,
            layers,
            picker,
            live_drag,
            bridge,
            consumed: vec![false; prop_len],
        }
    }

    fn find_idx(&self, props: &[SerializedProp], name: &str) -> Option<usize> {
        props.iter().position(|p| p.name == name)
    }

    fn mark_internal_hidden(&mut self, props: &[SerializedProp], names: &[&str]) {
        for (i, p) in props.iter().enumerate() {
            if names.contains(&p.name.as_str()) {
                self.consumed[i] = true;
            }
        }
    }

    /// Marks mode-irrelevant fields hidden unless they carry an active Prefab Override so
    /// overridden properties are never silently concealed from the user.
    fn mark_hidden(&mut self, props: &[SerializedProp], names: &[&str]) {
        for (i, p) in props.iter().enumerate() {
            if names.contains(&p.name.as_str())
                && !property_drawers::is_path_overridden(self.overridden, &p.property_path)
            {
                self.consumed[i] = true;
            }
        }
    }

    fn draw(&mut self, ui: &mut Ui, props: &mut [SerializedProp], name: &str, label: Option<&str>) {
        let Some(idx) = self.find_idx(props, name) else {
            return;
        };
        if self.consumed[idx] {
            return;
        }
        self.consumed[idx] = true;
        property_drawers::draw_serialized_prop_with_label(
            ui,
            self.theme,
            &mut props[idx],
            label,
            self.target,
            self.overridden,
            self.layers,
            self.picker,
            self.live_drag,
            self.bridge,
        );
    }

    fn draw_any(
        &mut self,
        ui: &mut Ui,
        props: &mut [SerializedProp],
        names: &[&str],
        label: Option<&str>,
    ) {
        for &name in names {
            if self.find_idx(props, name).is_some() {
                self.draw(ui, props, name, label);
                return;
            }
        }
    }

    fn draw_float_slider(
        &mut self,
        ui: &mut Ui,
        props: &mut [SerializedProp],
        name: &str,
        label: &str,
        range: std::ops::RangeInclusive<f32>,
    ) {
        let Some(idx) = self.find_idx(props, name) else {
            return;
        };
        if self.consumed[idx] {
            return;
        }
        self.consumed[idx] = true;
        property_drawers::draw_float_slider_prop(
            ui,
            self.theme,
            &mut props[idx],
            label,
            range,
            self.target,
            self.overridden,
            self.live_drag,
            self.bridge,
        );
    }

    fn draw_int_slider(
        &mut self,
        ui: &mut Ui,
        props: &mut [SerializedProp],
        name: &str,
        label: &str,
        range: std::ops::RangeInclusive<i64>,
    ) {
        let Some(idx) = self.find_idx(props, name) else {
            return;
        };
        if self.consumed[idx] {
            return;
        }
        self.consumed[idx] = true;
        property_drawers::draw_int_slider_prop(
            ui,
            self.theme,
            &mut props[idx],
            label,
            range,
            self.target,
            self.overridden,
            self.live_drag,
            self.bridge,
        );
    }

    fn has_any_unconsumed(&self, props: &[SerializedProp], names: &[&str]) -> bool {
        names
            .iter()
            .any(|&n| self.find_idx(props, n).is_some_and(|i| !self.consumed[i]))
    }

    fn foldout(
        &mut self,
        ui: &mut Ui,
        key: &str,
        title: &str,
        default_open: bool,
        body: impl FnOnce(&mut Self, &mut Ui),
    ) {
        let fold_id = egui::Id::NULL.with(("builtin_fold", self.target.id_key(), key));
        let mut open = ui.data_mut(|d| d.get_temp::<bool>(fold_id).unwrap_or(default_open));
        let clicked = ui
            .horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let ico = if open {
                    IconKind::ChevronDown
                } else {
                    IconKind::ChevronRight
                };
                let chev =
                    widgets::icon_widget(ui, 11.0, ico, self.theme.text_3).interact(Sense::click());
                let lbl = ui.add(
                    egui::Label::new(
                        RichText::new(title)
                            .size(12.0)
                            .strong()
                            .color(self.theme.text),
                    )
                    .sense(Sense::click()),
                );
                chev.clicked() || lbl.clicked()
            })
            .inner;
        if clicked {
            open = !open;
            ui.data_mut(|d| d.insert_temp(fold_id, open));
        }
        if open {
            ui.indent(fold_id, |ui| {
                ui.spacing_mut().item_spacing.y = crate::theme::PROPERTY_PITCH - FIELD_HEIGHT;
                body(self, ui);
            });
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn foldout_section(
        &mut self,
        ui: &mut Ui,
        props: &mut [SerializedProp],
        key: &str,
        title: &str,
        default_open: bool,
        fields: &[&str],
        body: impl FnOnce(&mut Self, &mut Ui, &mut [SerializedProp]),
    ) {
        if !self.has_any_unconsumed(props, fields) {
            return;
        }
        self.foldout(ui, key, title, default_open, |ctx, ui| {
            body(ctx, ui, props);
        });
        // Mark all fields belonging to this foldout consumed even when collapsed so
        // `draw_remaining` never leaks collapsed foldout properties outside the section.
        self.mark_internal_hidden(props, fields);
    }

    fn draw_remaining(&mut self, ui: &mut Ui, props: &mut [SerializedProp]) {
        for (i, prop) in props.iter_mut().enumerate() {
            if self.consumed[i]
                || matches!(
                    prop.name.as_str(),
                    "m_Enabled" | "m_GameObject" | "m_Script"
                )
            {
                continue;
            }
            self.consumed[i] = true;
            property_drawers::draw_serialized_prop(
                ui,
                self.theme,
                prop,
                self.target,
                self.overridden,
                self.layers,
                self.picker,
                self.live_drag,
                self.bridge,
            );
        }
    }
}

fn prop_enum_name<'a>(props: &'a [SerializedProp], name: &str) -> &'a str {
    props
        .iter()
        .find(|p| p.name == name)
        .and_then(|p| {
            p.value
                .get("name")
                .and_then(|v| v.as_str())
                .or_else(|| p.value.as_str())
        })
        .unwrap_or("")
}

fn prop_enum_index(props: &[SerializedProp], name: &str) -> Option<i64> {
    props.iter().find(|p| p.name == name).and_then(|p| {
        p.value
            .get("index")
            .and_then(|v| v.as_i64())
            .or_else(|| p.value.get("value").and_then(|v| v.as_i64()))
            .or_else(|| p.value.as_i64())
    })
}

fn enum_matches(
    props: &[SerializedProp],
    prop_name: &str,
    expected_name: &str,
    expected_idx: i64,
) -> bool {
    let name = prop_enum_name(props, prop_name);
    if !name.is_empty() {
        name.eq_ignore_ascii_case(expected_name)
    } else {
        prop_enum_index(props, prop_name).unwrap_or(0) == expected_idx
    }
}

/// Complete list of Unity `6000.0` standard built-in component types with dedicated
/// Inspector bodies (in addition to `Transform` and `RectTransform` card drawers).
pub const STANDARD_BUILTIN_BODY_TYPES: &[&str] = &[
    "UnityEngine.MeshFilter",
    "UnityEngine.MeshRenderer",
    "UnityEngine.SkinnedMeshRenderer",
    "UnityEngine.Camera",
    "UnityEngine.Light",
    "UnityEngine.ReflectionProbe",
    "UnityEngine.LightProbeGroup",
    "UnityEngine.Animator",
    "UnityEngine.Animation",
    "UnityEngine.Rigidbody",
    "UnityEngine.Rigidbody2D",
    "UnityEngine.BoxCollider",
    "UnityEngine.SphereCollider",
    "UnityEngine.CapsuleCollider",
    "UnityEngine.MeshCollider",
    "UnityEngine.CharacterController",
    "UnityEngine.BoxCollider2D",
    "UnityEngine.CircleCollider2D",
    "UnityEngine.PolygonCollider2D",
    "UnityEngine.AudioSource",
    "UnityEngine.AudioListener",
    "UnityEngine.SpriteRenderer",
    "UnityEngine.LineRenderer",
    "UnityEngine.TrailRenderer",
    "UnityEngine.LODGroup",
    "UnityEngine.ParticleSystem",
    "UnityEngine.Canvas",
    "UnityEngine.UI.CanvasScaler",
    "UnityEngine.UI.GraphicRaycaster",
    "UnityEngine.UI.Image",
    "UnityEngine.UI.RawImage",
    "UnityEngine.UI.Text",
    "UnityEngine.UI.Button",
    "TMPro.TextMeshProUGUI",
    "TMPro.TextMeshPro",
    "TMPro.TMP_Text",
    "UnityEngine.AI.NavMeshAgent",
    "UnityEngine.Terrain",
];

fn resolve_builtin_short_name(comp_type: &str) -> Option<&'static str> {
    match comp_type {
        "UnityEngine.Camera" | "Camera" => Some("Camera"),
        "UnityEngine.Light" | "Light" => Some("Light"),
        "UnityEngine.ReflectionProbe" | "ReflectionProbe" => Some("ReflectionProbe"),
        "UnityEngine.LightProbeGroup" | "LightProbeGroup" => Some("LightProbeGroup"),
        "UnityEngine.MeshFilter" | "MeshFilter" => Some("MeshFilter"),
        "UnityEngine.MeshRenderer" | "MeshRenderer" => Some("MeshRenderer"),
        "UnityEngine.SkinnedMeshRenderer" | "SkinnedMeshRenderer" => Some("SkinnedMeshRenderer"),
        "UnityEngine.Canvas" | "Canvas" => Some("Canvas"),
        "UnityEngine.UI.CanvasScaler" | "CanvasScaler" => Some("CanvasScaler"),
        "UnityEngine.UI.GraphicRaycaster" | "GraphicRaycaster" => Some("GraphicRaycaster"),
        "UnityEngine.UI.Image" | "Image" => Some("Image"),
        "UnityEngine.UI.RawImage" | "RawImage" => Some("RawImage"),
        "UnityEngine.UI.Text" | "Text" => Some("Text"),
        "UnityEngine.UI.Button" | "Button" => Some("Button"),
        "TMPro.TextMeshProUGUI" | "TextMeshProUGUI" => Some("TextMeshProUGUI"),
        "TMPro.TextMeshPro" | "TextMeshPro" => Some("TextMeshPro"),
        "TMPro.TMP_Text" | "TMP_Text" => Some("TMP_Text"),
        "UnityEngine.BoxCollider" | "BoxCollider" => Some("BoxCollider"),
        "UnityEngine.SphereCollider" | "SphereCollider" => Some("SphereCollider"),
        "UnityEngine.CapsuleCollider" | "CapsuleCollider" => Some("CapsuleCollider"),
        "UnityEngine.MeshCollider" | "MeshCollider" => Some("MeshCollider"),
        "UnityEngine.CharacterController" | "CharacterController" => Some("CharacterController"),
        "UnityEngine.BoxCollider2D" | "BoxCollider2D" => Some("BoxCollider2D"),
        "UnityEngine.CircleCollider2D" | "CircleCollider2D" => Some("CircleCollider2D"),
        "UnityEngine.PolygonCollider2D" | "PolygonCollider2D" => Some("PolygonCollider2D"),
        "UnityEngine.Rigidbody" | "Rigidbody" => Some("Rigidbody"),
        "UnityEngine.Rigidbody2D" | "Rigidbody2D" => Some("Rigidbody2D"),
        "UnityEngine.AudioSource" | "AudioSource" => Some("AudioSource"),
        "UnityEngine.AudioListener" | "AudioListener" => Some("AudioListener"),
        "UnityEngine.SpriteRenderer" | "SpriteRenderer" => Some("SpriteRenderer"),
        "UnityEngine.LineRenderer" | "LineRenderer" => Some("LineRenderer"),
        "UnityEngine.TrailRenderer" | "TrailRenderer" => Some("TrailRenderer"),
        "UnityEngine.LODGroup" | "LODGroup" => Some("LODGroup"),
        "UnityEngine.ParticleSystem" | "ParticleSystem" => Some("ParticleSystem"),
        "UnityEngine.Animator" | "Animator" => Some("Animator"),
        "UnityEngine.Animation" | "Animation" => Some("Animation"),
        "UnityEngine.AI.NavMeshAgent" | "NavMeshAgent" => Some("NavMeshAgent"),
        "UnityEngine.Terrain" | "Terrain" => Some("Terrain"),
        _ => None,
    }
}

fn prop_bool(props: &[SerializedProp], name: &str) -> bool {
    props
        .iter()
        .find(|p| p.name == name)
        .and_then(|p| p.value.as_bool())
        .unwrap_or(false)
}

/// Attempts to draw a dedicated Unity `6000.0.71f1`-parity body for standard built-in components.
/// Returns `true` if handled, `false` to fall back to generic `SerializedProp` rendering.
#[allow(clippy::too_many_arguments)]
pub fn try_draw_builtin_component_body(
    ui: &mut Ui,
    theme: &Theme,
    comp_type: &str,
    props: &mut [SerializedProp],
    target: PropTarget<'_>,
    overridden: Option<&HashSet<String>>,
    available_layers: &[(i32, String)],
    object_picker: &mut Option<ObjectPickerState>,
    active_live_drag: &mut Option<LiveDragUndoState>,
    editing_collider_comp_id: &mut Option<String>,
    bridge: &EditorBridge,
) -> bool {
    let Some(short) = resolve_builtin_short_name(comp_type) else {
        return false;
    };

    let mut ctx = BuiltinCtx::new(
        theme,
        target,
        overridden,
        available_layers,
        object_picker,
        active_live_drag,
        bridge,
        props.len(),
    );
    ctx.mark_internal_hidden(props, &["m_Enabled", "m_GameObject", "m_Script"]);

    match short {
        "Camera" => draw_camera_body(ui, props, &mut ctx),
        "Light" => draw_light_body(ui, props, &mut ctx),
        "ReflectionProbe" => draw_reflection_probe_body(ui, props, &mut ctx),
        "LightProbeGroup" => draw_light_probe_group_body(ui, props, &mut ctx),
        "MeshFilter" => {
            ctx.draw(ui, props, "m_Mesh", Some("Mesh"));
            ctx.draw_remaining(ui, props);
        }
        "MeshRenderer" | "SkinnedMeshRenderer" => {
            draw_mesh_renderer_body(ui, props, &mut ctx, short == "SkinnedMeshRenderer");
        }
        "Canvas" => draw_canvas_body(ui, props, &mut ctx),
        "CanvasScaler" => draw_canvas_scaler_body(ui, props, &mut ctx),
        "GraphicRaycaster" => draw_graphic_raycaster_body(ui, props, &mut ctx),
        "Image" | "RawImage" => draw_image_body(ui, props, &mut ctx, short == "RawImage"),
        "Text" => draw_ui_text_body(ui, props, &mut ctx),
        "Button" => draw_ui_button_body(ui, props, &mut ctx),
        "TextMeshProUGUI" | "TextMeshPro" | "TMP_Text" => draw_tmp_text_body(ui, props, &mut ctx),
        "BoxCollider" | "SphereCollider" | "CapsuleCollider" | "MeshCollider" => {
            draw_collider_body(ui, props, &mut ctx, short, editing_collider_comp_id);
        }
        "CharacterController" => draw_character_controller_body(ui, props, &mut ctx),
        "BoxCollider2D" | "CircleCollider2D" | "PolygonCollider2D" => {
            draw_collider2d_body(ui, props, &mut ctx, short);
        }
        "Rigidbody" => draw_rigidbody_body(ui, props, &mut ctx),
        "Rigidbody2D" => draw_rigidbody2d_body(ui, props, &mut ctx),
        "AudioSource" => draw_audio_source_body(ui, props, &mut ctx),
        "AudioListener" => draw_audio_listener_body(ui, props, &mut ctx),
        "SpriteRenderer" => draw_sprite_renderer_body(ui, props, &mut ctx),
        "LineRenderer" => draw_line_renderer_body(ui, props, &mut ctx),
        "TrailRenderer" => draw_trail_renderer_body(ui, props, &mut ctx),
        "LODGroup" => draw_lod_group_body(ui, props, &mut ctx),
        "ParticleSystem" => draw_particle_system_body(ui, props, &mut ctx),
        "Animator" => draw_animator_body(ui, props, &mut ctx),
        "Animation" => draw_animation_body(ui, props, &mut ctx),
        "NavMeshAgent" => draw_nav_mesh_agent_body(ui, props, &mut ctx),
        "Terrain" => draw_terrain_body(ui, props, &mut ctx),
        _ => return false,
    }

    true
}

fn draw_camera_body(ui: &mut Ui, props: &mut [SerializedProp], ctx: &mut BuiltinCtx<'_>) {
    ctx.draw(ui, props, "m_ClearFlags", Some("Clear Flags"));
    ctx.draw(ui, props, "m_BackGroundColor", Some("Background"));
    ctx.draw(ui, props, "m_CullingMask", Some("Culling Mask"));

    // Unity Projection dropdown ("Perspective" / "Orthographic") mapped to `orthographic` bool.
    let mut is_ortho = prop_bool(props, "orthographic");
    if let Some(idx) = ctx.find_idx(props, "orthographic") {
        ctx.consumed[idx] = true;
        let overridden =
            property_drawers::is_path_overridden(ctx.overridden, &props[idx].property_path);
        let mut changed = false;
        widgets::property_row(ui, ctx.theme, "Projection", overridden, |ui| {
            let cur = if is_ortho {
                "Orthographic"
            } else {
                "Perspective"
            };
            widgets::field_combo(
                ui,
                ctx.theme,
                ("camera_projection", ctx.target.id_key()),
                cur,
            )
            .show_ui(ui, |ui| {
                if ui.selectable_label(!is_ortho, "Perspective").clicked() && is_ortho {
                    is_ortho = false;
                    changed = true;
                }
                if ui.selectable_label(is_ortho, "Orthographic").clicked() && !is_ortho {
                    is_ortho = true;
                    changed = true;
                }
            });
        });
        if changed {
            props[idx].value = Value::Bool(is_ortho);
            ctx.target.commit_value(
                ctx.bridge,
                &props[idx].property_path,
                Value::Bool(is_ortho),
                "Edit Projection",
            );
        }
    }

    if is_ortho {
        ctx.draw(ui, props, "orthographic size", Some("Size"));
        ctx.mark_hidden(props, &["field of view"]);
    } else {
        ctx.draw_float_slider(ui, props, "field of view", "Field of View", 1.0..=179.0);
        ctx.mark_hidden(props, &["orthographic size"]);
    }

    // Clipping Planes (Near / Far) grouped under Unity's "Clipping Planes" label.
    let near_idx = ctx.find_idx(props, "near clip plane");
    let far_idx = ctx.find_idx(props, "far clip plane");
    if let (Some(ni), Some(fi)) = (near_idx, far_idx) {
        ctx.consumed[ni] = true;
        ctx.consumed[fi] = true;
        let mut near_v = props[ni].value.as_f64().unwrap_or(0.3) as f32;
        let mut far_v = props[fi].value.as_f64().unwrap_or(1000.0) as f32;
        let ov = property_drawers::is_path_overridden(ctx.overridden, &props[ni].property_path)
            || property_drawers::is_path_overridden(ctx.overridden, &props[fi].property_path);
        let mut near_ch = DragChange::default();
        let mut far_ch = DragChange::default();
        widgets::property_row(ui, ctx.theme, "Clipping Planes", ov, |ui| {
            let val_w = ui.available_width().max(80.0);
            ui.vertical(|ui| {
                ui.set_min_width(val_w);
                ui.set_max_width(val_w);
                ui.spacing_mut().item_spacing.y = 3.0;
                ui.horizontal(|ui| {
                    ui.allocate_ui_with_layout(
                        vec2(34.0, FIELD_HEIGHT),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            ui.label(RichText::new("Near").size(11.0).color(ctx.theme.text_2));
                        },
                    );
                    near_ch = DragChange::from_response(&widgets::scalar_drag_f32(
                        ui,
                        ctx.theme,
                        &mut near_v,
                        0.01,
                        3,
                    ));
                });
                ui.horizontal(|ui| {
                    ui.allocate_ui_with_layout(
                        vec2(34.0, FIELD_HEIGHT),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            ui.label(RichText::new("Far").size(11.0).color(ctx.theme.text_2));
                        },
                    );
                    far_ch = DragChange::from_response(&widgets::scalar_drag_f32(
                        ui, ctx.theme, &mut far_v, 1.0, 2,
                    ));
                });
            });
        });
        if near_ch.changed || near_ch.stopped {
            near_v = near_v.max(0.01);
            props[ni].value = json!(near_v);
            ctx.target.commit_drag(
                ctx.live_drag,
                ctx.bridge,
                &props[ni].property_path,
                json!(near_v),
                "Edit Near Clip Plane",
                near_ch,
            );
        }
        if far_ch.changed || far_ch.stopped {
            far_v = far_v.max(near_v + 0.01);
            props[fi].value = json!(far_v);
            ctx.target.commit_drag(
                ctx.live_drag,
                ctx.bridge,
                &props[fi].property_path,
                json!(far_v),
                "Edit Far Clip Plane",
                far_ch,
            );
        }
    } else {
        ctx.draw(ui, props, "near clip plane", Some("Near"));
        ctx.draw(ui, props, "far clip plane", Some("Far"));
    }

    ctx.draw(ui, props, "m_NormalizedViewPortRect", Some("Viewport Rect"));
    ctx.draw(ui, props, "m_Depth", Some("Depth"));
    ctx.draw(ui, props, "m_RenderingPath", Some("Rendering Path"));
    ctx.draw(ui, props, "m_TargetTexture", Some("Target Texture"));
    ctx.draw(ui, props, "m_OcclusionCulling", Some("Occlusion Culling"));
    ctx.draw(ui, props, "m_HDR", Some("Allow HDR"));
    ctx.draw(ui, props, "m_AllowMSAA", Some("Allow MSAA"));
    ctx.draw(ui, props, "m_TargetDisplay", Some("Target Display"));
    ctx.draw_remaining(ui, props);
}

fn draw_light_body(ui: &mut Ui, props: &mut [SerializedProp], ctx: &mut BuiltinCtx<'_>) {
    let is_spot = enum_matches(props, "m_Type", "Spot", 0);
    let is_dir = enum_matches(props, "m_Type", "Directional", 1);
    let is_point = enum_matches(props, "m_Type", "Point", 2);

    ctx.draw(ui, props, "m_Type", Some("Type"));
    if is_spot || is_point {
        ctx.draw(ui, props, "m_Range", Some("Range"));
    } else {
        ctx.mark_hidden(props, &["m_Range"]);
    }
    if is_spot {
        ctx.draw_float_slider(ui, props, "m_SpotAngle", "Spot Angle", 1.0..=179.0);
        ctx.draw_float_slider(
            ui,
            props,
            "m_InnerSpotAngle",
            "Inner Spot Angle",
            0.0..=179.0,
        );
    } else if is_dir || is_point {
        ctx.mark_hidden(props, &["m_SpotAngle", "m_InnerSpotAngle"]);
    }

    ctx.draw(ui, props, "m_Color", Some("Color"));
    ctx.draw(ui, props, "m_Lightmapping", Some("Mode"));
    ctx.draw(ui, props, "m_Intensity", Some("Intensity"));
    ctx.draw(ui, props, "m_BounceIntensity", Some("Indirect Multiplier"));
    ctx.draw(ui, props, "m_Shadows", Some("Shadow Type"));
    ctx.draw(ui, props, "m_Cookie", Some("Cookie"));
    ctx.draw(ui, props, "m_DrawHalo", Some("Draw Halo"));
    ctx.draw(ui, props, "m_Flare", Some("Flare"));
    ctx.draw(ui, props, "m_RenderMode", Some("Render Mode"));
    ctx.draw(ui, props, "m_CullingMask", Some("Culling Mask"));
    ctx.draw_remaining(ui, props);
}

fn draw_renderer_common_sections(
    ui: &mut Ui,
    props: &mut [SerializedProp],
    ctx: &mut BuiltinCtx<'_>,
    is_skinned: bool,
) {
    // Unity places Materials (ReorderableList) prominently on all Renderer inspectors.
    ctx.draw(ui, props, "m_Materials", Some("Materials"));

    const LIGHTING_FIELDS: &[&str] = &[
        "m_CastShadows",
        "m_ReceiveShadows",
        "m_StaticShadowCaster",
        "m_ReceiveGI",
        "m_ScaleInLightmap",
        "m_StitchLightmapSeams",
    ];
    ctx.foldout_section(
        ui,
        props,
        "lighting",
        "Lighting",
        true,
        LIGHTING_FIELDS,
        |ctx, ui, props| {
            ctx.draw(ui, props, "m_CastShadows", Some("Cast Shadows"));
            ctx.draw(ui, props, "m_ReceiveShadows", Some("Receive Shadows"));
            ctx.draw(
                ui,
                props,
                "m_StaticShadowCaster",
                Some("Static Shadow Caster"),
            );
            ctx.draw(
                ui,
                props,
                "m_ReceiveGI",
                Some("Receive Global Illumination"),
            );
            ctx.draw(ui, props, "m_ScaleInLightmap", Some("Scale In Lightmap"));
            ctx.draw(ui, props, "m_StitchLightmapSeams", Some("Stitch Seams"));
        },
    );

    const PROBE_FIELDS: &[&str] = &[
        "m_LightProbeUsage",
        "m_ReflectionProbeUsage",
        "m_ProbeAnchor",
    ];
    ctx.foldout_section(
        ui,
        props,
        "probes",
        "Probes",
        false,
        PROBE_FIELDS,
        |ctx, ui, props| {
            ctx.draw(ui, props, "m_LightProbeUsage", Some("Light Probes"));
            ctx.draw(
                ui,
                props,
                "m_ReflectionProbeUsage",
                Some("Reflection Probes"),
            );
            ctx.draw(ui, props, "m_ProbeAnchor", Some("Anchor Override"));
        },
    );

    const EXTRA_FIELDS: &[&str] = &[
        "m_MotionVectors",
        "m_DynamicOccludee",
        "m_RenderingLayerMask",
        "m_SkinnedMotionVectors",
        "m_RendererPriority",
        "m_AdditionalVertexStreams",
        "m_SortingLayerID",
        "m_SortingOrder",
    ];
    ctx.foldout_section(
        ui,
        props,
        "additional",
        "Additional Settings",
        false,
        EXTRA_FIELDS,
        |ctx, ui, props| {
            ctx.draw(ui, props, "m_MotionVectors", Some("Motion Vectors"));
            ctx.draw(ui, props, "m_DynamicOccludee", Some("Dynamic Occlusion"));
            ctx.draw(
                ui,
                props,
                "m_RenderingLayerMask",
                Some("Rendering Layer Mask"),
            );
            if is_skinned {
                ctx.draw(
                    ui,
                    props,
                    "m_SkinnedMotionVectors",
                    Some("Skinned Motion Vectors"),
                );
            }
            ctx.draw(ui, props, "m_RendererPriority", Some("Renderer Priority"));
            ctx.draw(
                ui,
                props,
                "m_AdditionalVertexStreams",
                Some("Additional Vertex Streams"),
            );
            ctx.draw(ui, props, "m_SortingLayerID", Some("Sorting Layer"));
            ctx.draw(ui, props, "m_SortingOrder", Some("Order in Layer"));
        },
    );
}

fn draw_blend_shapes_section(ui: &mut Ui, props: &mut [SerializedProp], ctx: &mut BuiltinCtx<'_>) {
    let Some(idx) = ctx.find_idx(props, "m_BlendShapeWeights") else {
        return;
    };
    ctx.consumed[idx] = true;
    let weights_len = props[idx].value.as_array().map(Vec::len).unwrap_or(0);
    let title = if weights_len > 0 {
        format!("BlendShapes ({weights_len})")
    } else {
        "BlendShapes".to_string()
    };
    let mut updated_weights: Option<(Vec<f32>, DragChange)> = None;
    let ov = property_drawers::is_path_overridden(ctx.overridden, &props[idx].property_path);
    ctx.foldout(ui, "blendshapes", &title, weights_len > 0, |ctx, ui| {
        if let Some(arr) = props[idx].value.as_array() {
            if arr.is_empty() {
                ui.label(
                    RichText::new("No BlendShapes on mesh.")
                        .size(10.5)
                        .italics()
                        .color(ctx.theme.text_3),
                );
            } else {
                let mut vals: Vec<f32> = arr
                    .iter()
                    .map(|v| v.as_f64().unwrap_or(0.0) as f32)
                    .collect();
                let mut any_change = DragChange::default();
                for (i, w) in vals.iter_mut().enumerate() {
                    let row_lbl = format!("BlendShape {i}");
                    widgets::property_row(ui, ctx.theme, &row_lbl, ov, |ui| {
                        let resp = ui.add(egui::Slider::new(w, 0.0..=100.0));
                        any_change = any_change.merge(DragChange::from_response(&resp));
                    });
                }
                if any_change.changed || any_change.stopped {
                    updated_weights = Some((vals, any_change));
                }
            }
        }
    });
    if let Some((vals, ch)) = updated_weights {
        let json_arr = Value::Array(vals.into_iter().map(|v| json!(v)).collect());
        props[idx].value = json_arr.clone();
        ctx.target.commit_drag(
            ctx.live_drag,
            ctx.bridge,
            &props[idx].property_path,
            json_arr,
            "Edit BlendShape Weights",
            ch,
        );
    }
}

fn draw_mesh_renderer_body(
    ui: &mut Ui,
    props: &mut [SerializedProp],
    ctx: &mut BuiltinCtx<'_>,
    is_skinned: bool,
) {
    if is_skinned {
        // Unity 6000 SkinnedMeshRenderer layout order:
        // Bounds (Center + Extent), Quality, Update When Offscreen, Mesh, Root Bone,
        // BlendShapes, Materials, Lighting, Probes, Additional Settings.
        ctx.draw(ui, props, "m_AABB", Some("Bounds"));
        ctx.draw(ui, props, "m_Quality", Some("Quality"));
        ctx.draw(
            ui,
            props,
            "m_UpdateWhenOffscreen",
            Some("Update When Offscreen"),
        );
        ctx.draw(ui, props, "m_Mesh", Some("Mesh"));
        ctx.draw(ui, props, "m_RootBone", Some("Root Bone"));
        draw_blend_shapes_section(ui, props, ctx);
    }

    draw_renderer_common_sections(ui, props, ctx, is_skinned);
    ctx.draw_remaining(ui, props);
}

fn draw_canvas_body(ui: &mut Ui, props: &mut [SerializedProp], ctx: &mut BuiltinCtx<'_>) {
    let is_overlay = enum_matches(props, "m_RenderMode", "ScreenSpaceOverlay", 0);
    let is_cam = enum_matches(props, "m_RenderMode", "ScreenSpaceCamera", 1);
    let is_world = enum_matches(props, "m_RenderMode", "WorldSpace", 2);

    ctx.draw(ui, props, "m_RenderMode", Some("Render Mode"));
    if is_overlay {
        ctx.draw(ui, props, "m_PixelPerfect", Some("Pixel Perfect"));
        ctx.draw(ui, props, "m_OverrideSorting", Some("Override Sorting"));
        ctx.draw(ui, props, "m_SortingOrder", Some("Sort Order"));
        ctx.draw(ui, props, "m_TargetDisplay", Some("Target Display"));
        ctx.mark_hidden(props, &["m_Camera", "m_PlaneDistance", "m_SortingLayerID"]);
    } else if is_cam {
        ctx.draw(ui, props, "m_PixelPerfect", Some("Pixel Perfect"));
        ctx.draw(ui, props, "m_Camera", Some("Render Camera"));
        ctx.draw(ui, props, "m_PlaneDistance", Some("Plane Distance"));
        ctx.draw(ui, props, "m_OverrideSorting", Some("Override Sorting"));
        ctx.draw(ui, props, "m_SortingLayerID", Some("Sorting Layer"));
        ctx.draw(ui, props, "m_SortingOrder", Some("Order in Layer"));
        ctx.mark_hidden(props, &["m_TargetDisplay"]);
    } else if is_world {
        ctx.draw(ui, props, "m_Camera", Some("Event Camera"));
        ctx.draw(ui, props, "m_OverrideSorting", Some("Override Sorting"));
        ctx.draw(ui, props, "m_SortingLayerID", Some("Sorting Layer"));
        ctx.draw(ui, props, "m_SortingOrder", Some("Order in Layer"));
        ctx.mark_hidden(
            props,
            &["m_PixelPerfect", "m_PlaneDistance", "m_TargetDisplay"],
        );
    }
    ctx.draw(
        ui,
        props,
        "m_AdditionalShaderChannelsFlag",
        Some("Additional Shader Channels"),
    );
    ctx.draw_remaining(ui, props);
}

fn draw_canvas_scaler_body(ui: &mut Ui, props: &mut [SerializedProp], ctx: &mut BuiltinCtx<'_>) {
    let is_const_px = enum_matches(props, "m_UiScaleMode", "ConstantPixelSize", 0);
    let is_scale_screen = enum_matches(props, "m_UiScaleMode", "ScaleWithScreenSize", 1);
    let is_const_phys = enum_matches(props, "m_UiScaleMode", "ConstantPhysicalSize", 2);

    ctx.draw(ui, props, "m_UiScaleMode", Some("UI Scale Mode"));
    if is_const_px {
        ctx.draw(ui, props, "m_ScaleFactor", Some("Scale Factor"));
        ctx.mark_hidden(
            props,
            &[
                "m_ReferenceResolution",
                "m_ScreenMatchMode",
                "m_MatchWidthOrHeight",
                "m_PhysicalUnit",
                "m_FallbackScreenDPI",
                "m_DefaultSpriteDPI",
            ],
        );
    } else if is_scale_screen {
        ctx.draw(
            ui,
            props,
            "m_ReferenceResolution",
            Some("Reference Resolution"),
        );
        let is_match_wh = enum_matches(props, "m_ScreenMatchMode", "MatchWidthOrHeight", 0);
        ctx.draw(ui, props, "m_ScreenMatchMode", Some("Screen Match Mode"));
        if is_match_wh {
            ctx.draw_float_slider(ui, props, "m_MatchWidthOrHeight", "Match", 0.0..=1.0);
        } else {
            ctx.mark_hidden(props, &["m_MatchWidthOrHeight"]);
        }
        ctx.mark_hidden(
            props,
            &[
                "m_ScaleFactor",
                "m_PhysicalUnit",
                "m_FallbackScreenDPI",
                "m_DefaultSpriteDPI",
            ],
        );
    } else if is_const_phys {
        ctx.draw(ui, props, "m_PhysicalUnit", Some("Physical Unit"));
        ctx.draw(
            ui,
            props,
            "m_FallbackScreenDPI",
            Some("Fallback Screen DPI"),
        );
        ctx.draw(ui, props, "m_DefaultSpriteDPI", Some("Default Sprite DPI"));
        ctx.mark_hidden(
            props,
            &[
                "m_ScaleFactor",
                "m_ReferenceResolution",
                "m_ScreenMatchMode",
                "m_MatchWidthOrHeight",
            ],
        );
    }
    ctx.draw(
        ui,
        props,
        "m_ReferencePixelsPerUnit",
        Some("Reference Pixels Per Unit"),
    );
    ctx.draw_remaining(ui, props);
}

fn draw_image_body(
    ui: &mut Ui,
    props: &mut [SerializedProp],
    ctx: &mut BuiltinCtx<'_>,
    is_raw: bool,
) {
    if is_raw {
        ctx.draw(ui, props, "m_Texture", Some("Texture"));
    } else {
        ctx.draw(ui, props, "m_Sprite", Some("Source Image"));
    }
    ctx.draw(ui, props, "m_Color", Some("Color"));
    ctx.draw(ui, props, "m_Material", Some("Material"));
    ctx.draw(ui, props, "m_RaycastTarget", Some("Raycast Target"));
    ctx.draw(ui, props, "m_RaycastPadding", Some("Raycast Padding"));
    ctx.draw(ui, props, "m_Maskable", Some("Maskable"));

    if is_raw {
        ctx.draw(ui, props, "m_UVRect", Some("UV Rect"));
    } else {
        let is_simple = enum_matches(props, "m_Type", "Simple", 0);
        let is_sliced_or_tiled =
            enum_matches(props, "m_Type", "Sliced", 1) || enum_matches(props, "m_Type", "Tiled", 2);
        let is_filled = enum_matches(props, "m_Type", "Filled", 3);

        ctx.draw(ui, props, "m_Type", Some("Image Type"));
        if is_sliced_or_tiled {
            ctx.draw(ui, props, "m_FillCenter", Some("Fill Center"));
            ctx.draw(
                ui,
                props,
                "m_PixelsPerUnitMultiplier",
                Some("Pixels Per Unit Multiplier"),
            );
            ctx.mark_hidden(
                props,
                &[
                    "m_PreserveAspect",
                    "m_FillMethod",
                    "m_FillOrigin",
                    "m_FillAmount",
                    "m_FillClockwise",
                ],
            );
        } else if is_filled {
            ctx.draw(ui, props, "m_FillMethod", Some("Fill Method"));
            ctx.draw(ui, props, "m_FillOrigin", Some("Fill Origin"));
            ctx.draw_float_slider(ui, props, "m_FillAmount", "Fill Amount", 0.0..=1.0);
            ctx.draw(ui, props, "m_FillClockwise", Some("Clockwise"));
            ctx.draw(ui, props, "m_PreserveAspect", Some("Preserve Aspect"));
            ctx.mark_hidden(props, &["m_FillCenter", "m_PixelsPerUnitMultiplier"]);
        } else if is_simple {
            ctx.draw(ui, props, "m_PreserveAspect", Some("Preserve Aspect"));
            ctx.mark_hidden(
                props,
                &[
                    "m_FillCenter",
                    "m_FillMethod",
                    "m_FillOrigin",
                    "m_FillAmount",
                    "m_FillClockwise",
                    "m_PixelsPerUnitMultiplier",
                ],
            );
        }
    }

    // Unity's "Set Native Size" button on Image (when Sprite assigned) and RawImage (when Texture assigned).
    let asset_prop_name = if is_raw { "m_Texture" } else { "m_Sprite" };
    let has_media = props.iter().any(|p| {
        p.name == asset_prop_name
            && p.value
                .get("name")
                .and_then(|v| v.as_str())
                .is_some_and(|s| !s.is_empty())
    });
    if has_media {
        widgets::property_row(ui, ctx.theme, "", false, |ui| {
            if ui
                .add(
                    egui::Button::new(
                        RichText::new("Set Native Size")
                            .size(FIELD_FONT)
                            .color(ctx.theme.text),
                    )
                    .fill(ctx.theme.elevated)
                    .stroke(Stroke::new(1.0, ctx.theme.border))
                    .corner_radius(ctx.theme.small_radius()),
                )
                .on_hover_text("Reset RectTransform size to the native pixel dimensions")
                .clicked()
                && let PropTarget::Component { comp_id, .. } = ctx.target
            {
                ctx.bridge.send_command(
                    NativeGuiCommand::PropertySet {
                        target_id: comp_id.to_string(),
                        property_path: "__SetNativeSize".into(),
                        value: Value::Null,
                        undo_group_name: Some("Set Native Size".into()),
                    },
                    "Set Native Size",
                    RefreshFlags::new(false, true, false),
                );
            }
        });
    }
    ctx.draw_remaining(ui, props);
}

fn draw_collider_body(
    ui: &mut Ui,
    props: &mut [SerializedProp],
    ctx: &mut BuiltinCtx<'_>,
    short: &str,
    editing_collider_comp_id: &mut Option<String>,
) {
    // Unity's "Edit Collider" interactive Scene View handle toggle (Box/Sphere/Capsule).
    if matches!(short, "BoxCollider" | "SphereCollider" | "CapsuleCollider")
        && let PropTarget::Component {
            comp_id,
            extra_comp_ids,
            ..
        } = ctx.target
        && extra_comp_ids.is_empty()
    {
        let is_editing = editing_collider_comp_id.as_deref() == Some(comp_id);
        widgets::property_row(ui, ctx.theme, "Edit Collider", false, |ui| {
            let btn_fill = if is_editing {
                ctx.theme.sem_ok.linear_multiply(0.28)
            } else {
                ctx.theme.elevated
            };
            let btn_stroke = if is_editing {
                ctx.theme.sem_ok
            } else {
                ctx.theme.border
            };
            let btn = ui
                .add(
                    egui::Button::new(
                        RichText::new(if is_editing {
                            "Editing Bounds"
                        } else {
                            "Edit Bounds"
                        })
                        .size(FIELD_FONT)
                        .color(if is_editing {
                            ctx.theme.sem_ok
                        } else {
                            ctx.theme.text
                        }),
                    )
                    .fill(btn_fill)
                    .stroke(Stroke::new(1.0, btn_stroke))
                    .corner_radius(ctx.theme.small_radius()),
                )
                .on_hover_text("Toggle interactive face handles in Scene View (Alt = symmetric)");
            if btn.clicked() {
                let next = if is_editing {
                    None
                } else {
                    Some(comp_id.to_string())
                };
                *editing_collider_comp_id = next.clone();
                ctx.bridge.send_command(
                    NativeGuiCommand::ColliderEditSet { comp_id: next },
                    "Toggle Edit Collider",
                    RefreshFlags::NONE,
                );
            }
        });
    }

    if short == "MeshCollider" {
        ctx.draw(ui, props, "m_Convex", Some("Convex"));
    }
    ctx.draw(ui, props, "m_IsTrigger", Some("Is Trigger"));
    ctx.draw(ui, props, "m_ProvidesContacts", Some("Provides Contacts"));
    ctx.draw(ui, props, "m_Material", Some("Material"));
    match short {
        "BoxCollider" => {
            ctx.draw(ui, props, "m_Center", Some("Center"));
            ctx.draw(ui, props, "m_Size", Some("Size"));
        }
        "SphereCollider" => {
            ctx.draw(ui, props, "m_Center", Some("Center"));
            ctx.draw(ui, props, "m_Radius", Some("Radius"));
        }
        "CapsuleCollider" => {
            ctx.draw(ui, props, "m_Center", Some("Center"));
            ctx.draw(ui, props, "m_Radius", Some("Radius"));
            ctx.draw(ui, props, "m_Height", Some("Height"));
            ctx.draw(ui, props, "m_Direction", Some("Direction"));
        }
        "MeshCollider" => {
            ctx.draw(ui, props, "m_Mesh", Some("Mesh"));
        }
        _ => {}
    }

    const LAYER_FIELDS: &[&str] = &[
        "m_LayerOverridePriority",
        "m_IncludeLayers",
        "m_ExcludeLayers",
    ];
    ctx.foldout_section(
        ui,
        props,
        "layer_overrides",
        "Layer Overrides",
        false,
        LAYER_FIELDS,
        |ctx, ui, props| {
            ctx.draw(
                ui,
                props,
                "m_LayerOverridePriority",
                Some("Layer Override Priority"),
            );
            ctx.draw(ui, props, "m_IncludeLayers", Some("Include Layers"));
            ctx.draw(ui, props, "m_ExcludeLayers", Some("Exclude Layers"));
        },
    );
    ctx.draw_remaining(ui, props);
}

fn draw_rigidbody_body(ui: &mut Ui, props: &mut [SerializedProp], ctx: &mut BuiltinCtx<'_>) {
    ctx.draw(ui, props, "m_Mass", Some("Mass"));
    ctx.draw_any(
        ui,
        props,
        &["m_LinearDamping", "m_Drag"],
        Some("Linear Damping"),
    );
    ctx.draw_any(
        ui,
        props,
        &["m_AngularDamping", "m_AngularDrag"],
        Some("Angular Damping"),
    );
    ctx.draw(ui, props, "m_UseGravity", Some("Use Gravity"));
    ctx.draw(ui, props, "m_IsKinematic", Some("Is Kinematic"));
    ctx.draw(ui, props, "m_Interpolate", Some("Interpolate"));
    ctx.draw(
        ui,
        props,
        "m_CollisionDetection",
        Some("Collision Detection"),
    );

    // Unity Constraints foldout: Freeze Position X/Y/Z & Freeze Rotation X/Y/Z bitmask checkboxes.
    if let Some(idx) = ctx.find_idx(props, "m_Constraints") {
        ctx.consumed[idx] = true;
        let mut bits = props[idx].value.as_i64().unwrap_or(0) as i32;
        let ov = property_drawers::is_path_overridden(ctx.overridden, &props[idx].property_path);
        let mut changed = false;
        ctx.foldout(ui, "constraints", "Constraints", true, |ctx, ui| {
            widgets::property_row(ui, ctx.theme, "Freeze Position", ov, |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                for (lbl, bit) in [("X", 2), ("Y", 4), ("Z", 8)] {
                    let mut on = (bits & bit) != 0;
                    if ui
                        .checkbox(
                            &mut on,
                            RichText::new(lbl).size(FIELD_FONT).color(ctx.theme.text),
                        )
                        .changed()
                    {
                        if on {
                            bits |= bit;
                        } else {
                            bits &= !bit;
                        }
                        changed = true;
                    }
                }
            });
            widgets::property_row(ui, ctx.theme, "Freeze Rotation", ov, |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                for (lbl, bit) in [("X", 16), ("Y", 32), ("Z", 64)] {
                    let mut on = (bits & bit) != 0;
                    if ui
                        .checkbox(
                            &mut on,
                            RichText::new(lbl).size(FIELD_FONT).color(ctx.theme.text),
                        )
                        .changed()
                    {
                        if on {
                            bits |= bit;
                        } else {
                            bits &= !bit;
                        }
                        changed = true;
                    }
                }
            });
        });
        if changed {
            props[idx].value = json!(bits);
            ctx.target.commit_value(
                ctx.bridge,
                &props[idx].property_path,
                json!(bits),
                "Edit Constraints",
            );
        }
    }

    ctx.draw_remaining(ui, props);
}

fn draw_audio_source_body(ui: &mut Ui, props: &mut [SerializedProp], ctx: &mut BuiltinCtx<'_>) {
    // Unity 6 shows AudioResource (falling back to AudioClip when only m_audioClip is present).
    if ctx.find_idx(props, "m_Resource").is_some() {
        ctx.draw(ui, props, "m_Resource", Some("Audio Resource"));
        ctx.mark_hidden(props, &["m_audioClip"]);
    } else {
        ctx.draw(ui, props, "m_audioClip", Some("AudioClip"));
    }
    ctx.draw(ui, props, "OutputAudioMixerGroup", Some("Output"));
    ctx.draw(ui, props, "Mute", Some("Mute"));
    ctx.draw(ui, props, "BypassEffects", Some("Bypass Effects"));
    ctx.draw(
        ui,
        props,
        "BypassListenerEffects",
        Some("Bypass Listener Effects"),
    );
    ctx.draw(ui, props, "BypassReverbZones", Some("Bypass Reverb Zones"));
    ctx.draw(ui, props, "m_PlayOnAwake", Some("Play On Awake"));
    ctx.draw(ui, props, "Loop", Some("Loop"));

    ctx.draw_int_slider(ui, props, "Priority", "Priority", 0..=256);
    ctx.draw_float_slider(ui, props, "m_Volume", "Volume", 0.0..=1.0);
    ctx.draw_float_slider(ui, props, "m_Pitch", "Pitch", -3.0..=3.0);
    ctx.draw_float_slider(ui, props, "Pan2D", "Stereo Pan", -1.0..=1.0);
    ctx.draw_float_slider(ui, props, "m_SpatialBlend", "Spatial Blend", 0.0..=1.0);
    ctx.draw_float_slider(ui, props, "ReverbZoneMix", "Reverb Zone Mix", 0.0..=1.1);

    const SOUND_3D: &[&str] = &[
        "DopplerLevel",
        "Spread",
        "rolloffMode",
        "MinDistance",
        "MaxDistance",
    ];
    ctx.foldout_section(
        ui,
        props,
        "sound_3d",
        "3D Sound Settings",
        false,
        SOUND_3D,
        |ctx, ui, props| {
            ctx.draw_float_slider(ui, props, "DopplerLevel", "Doppler Level", 0.0..=5.0);
            ctx.draw_float_slider(ui, props, "Spread", "Spread", 0.0..=360.0);
            ctx.draw(ui, props, "rolloffMode", Some("Volume Rolloff"));
            ctx.draw(ui, props, "MinDistance", Some("Min Distance"));
            ctx.draw(ui, props, "MaxDistance", Some("Max Distance"));
        },
    );
    ctx.draw_remaining(ui, props);
}

fn draw_audio_listener_body(ui: &mut Ui, props: &mut [SerializedProp], ctx: &mut BuiltinCtx<'_>) {
    ctx.draw(
        ui,
        props,
        "m_VelocityUpdateMode",
        Some("Velocity Update Mode"),
    );
    ctx.draw_remaining(ui, props);
}

fn draw_sprite_renderer_body(ui: &mut Ui, props: &mut [SerializedProp], ctx: &mut BuiltinCtx<'_>) {
    ctx.draw(ui, props, "m_Sprite", Some("Sprite"));
    ctx.draw(ui, props, "m_Color", Some("Color"));

    // Unity inline Flip: [ ] X   [ ] Y row
    let fx_idx = ctx.find_idx(props, "m_FlipX");
    let fy_idx = ctx.find_idx(props, "m_FlipY");
    if let (Some(xi), Some(yi)) = (fx_idx, fy_idx) {
        ctx.consumed[xi] = true;
        ctx.consumed[yi] = true;
        let mut fx = props[xi].value.as_bool().unwrap_or(false);
        let mut fy = props[yi].value.as_bool().unwrap_or(false);
        let ov = property_drawers::is_path_overridden(ctx.overridden, &props[xi].property_path)
            || property_drawers::is_path_overridden(ctx.overridden, &props[yi].property_path);
        let mut fx_changed = false;
        let mut fy_changed = false;
        widgets::property_row(ui, ctx.theme, "Flip", ov, |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            fx_changed = ui
                .checkbox(
                    &mut fx,
                    RichText::new("X").size(FIELD_FONT).color(ctx.theme.text),
                )
                .changed();
            fy_changed = ui
                .checkbox(
                    &mut fy,
                    RichText::new("Y").size(FIELD_FONT).color(ctx.theme.text),
                )
                .changed();
        });
        if fx_changed {
            props[xi].value = Value::Bool(fx);
            ctx.target.commit_value(
                ctx.bridge,
                &props[xi].property_path,
                Value::Bool(fx),
                "Toggle Flip X",
            );
        }
        if fy_changed {
            props[yi].value = Value::Bool(fy);
            ctx.target.commit_value(
                ctx.bridge,
                &props[yi].property_path,
                Value::Bool(fy),
                "Toggle Flip Y",
            );
        }
    }

    let is_simple_draw = enum_matches(props, "m_DrawMode", "Simple", 0);
    ctx.draw(ui, props, "m_DrawMode", Some("Draw Mode"));
    if !is_simple_draw {
        ctx.draw(ui, props, "m_Size", Some("Size"));
    } else {
        ctx.mark_hidden(props, &["m_Size"]);
    }
    ctx.draw(ui, props, "m_MaskInteraction", Some("Mask Interaction"));
    ctx.draw(ui, props, "m_SpriteSortPoint", Some("Sprite Sort Point"));
    ctx.draw(ui, props, "m_Materials", Some("Materials"));

    const EXTRA: &[&str] = &[
        "m_SortingLayerID",
        "m_SortingOrder",
        "m_CastShadows",
        "m_ReceiveShadows",
        "m_RenderingLayerMask",
        "m_MotionVectors",
        "m_DynamicOccludee",
    ];
    ctx.foldout_section(
        ui,
        props,
        "additional",
        "Additional Settings",
        true,
        EXTRA,
        |ctx, ui, props| {
            ctx.draw(ui, props, "m_SortingLayerID", Some("Sorting Layer"));
            ctx.draw(ui, props, "m_SortingOrder", Some("Order in Layer"));
            ctx.draw(ui, props, "m_CastShadows", Some("Cast Shadows"));
            ctx.draw(ui, props, "m_ReceiveShadows", Some("Receive Shadows"));
            ctx.draw(
                ui,
                props,
                "m_RenderingLayerMask",
                Some("Rendering Layer Mask"),
            );
            ctx.draw(ui, props, "m_MotionVectors", Some("Motion Vectors"));
            ctx.draw(ui, props, "m_DynamicOccludee", Some("Dynamic Occlusion"));
        },
    );
    ctx.draw_remaining(ui, props);
}

fn draw_animator_body(ui: &mut Ui, props: &mut [SerializedProp], ctx: &mut BuiltinCtx<'_>) {
    ctx.draw(ui, props, "m_Controller", Some("Controller"));
    ctx.draw(ui, props, "m_Avatar", Some("Avatar"));
    ctx.draw(ui, props, "m_ApplyRootMotion", Some("Apply Root Motion"));
    ctx.draw(ui, props, "m_UpdateMode", Some("Update Mode"));
    ctx.draw(ui, props, "m_CullingMode", Some("Culling Mode"));

    const ADV: &[&str] = &[
        "m_AnimatePhysics",
        "m_KeepAnimatorStateOnDisable",
        "m_WriteDefaultValuesOnDisable",
    ];
    ctx.foldout_section(
        ui,
        props,
        "advanced",
        "Advanced",
        false,
        ADV,
        |ctx, ui, props| {
            for &f in ADV {
                ctx.draw(ui, props, f, None);
            }
        },
    );
    ctx.draw_remaining(ui, props);
}

fn draw_animation_body(ui: &mut Ui, props: &mut [SerializedProp], ctx: &mut BuiltinCtx<'_>) {
    ctx.draw(ui, props, "m_Animation", Some("Animation"));
    ctx.draw(ui, props, "m_Animations", Some("Animations"));
    ctx.draw(ui, props, "m_PlayAutomatically", Some("Play Automatically"));
    ctx.draw(ui, props, "m_AnimatePhysics", Some("Animate Physics"));
    ctx.draw(ui, props, "m_UpdateMode", Some("Update Mode"));
    ctx.draw(ui, props, "m_CullingType", Some("Culling Type"));
    ctx.draw_remaining(ui, props);
}

fn draw_reflection_probe_body(ui: &mut Ui, props: &mut [SerializedProp], ctx: &mut BuiltinCtx<'_>) {
    let is_realtime = enum_matches(props, "m_Mode", "Realtime", 1)
        || enum_matches(props, "m_Type", "Realtime", 1);
    let is_custom =
        enum_matches(props, "m_Mode", "Custom", 2) || enum_matches(props, "m_Type", "Custom", 2);

    ctx.draw_any(ui, props, &["m_Mode", "m_Type"], Some("Type"));
    if is_realtime {
        ctx.draw(ui, props, "m_RefreshMode", Some("Refresh Mode"));
        ctx.draw(ui, props, "m_TimeSlicingMode", Some("Time Slicing"));
    } else {
        ctx.mark_hidden(props, &["m_RefreshMode", "m_TimeSlicingMode"]);
    }
    if is_custom {
        ctx.draw(ui, props, "m_CustomBakedTexture", Some("Cubemap"));
    } else {
        ctx.mark_hidden(props, &["m_CustomBakedTexture"]);
    }

    const RUNTIME_FIELDS: &[&str] = &[
        "m_Importance",
        "m_IntensityMultiplier",
        "m_BoxProjection",
        "m_BlendDistance",
        "m_BoxSize",
        "m_BoxOffset",
    ];
    ctx.foldout_section(
        ui,
        props,
        "runtime",
        "Runtime Settings",
        true,
        RUNTIME_FIELDS,
        |ctx, ui, props| {
            ctx.draw(ui, props, "m_Importance", Some("Importance"));
            ctx.draw(ui, props, "m_IntensityMultiplier", Some("Intensity"));
            ctx.draw(ui, props, "m_BoxProjection", Some("Box Projection"));
            ctx.draw(ui, props, "m_BlendDistance", Some("Blend Distance"));
            ctx.draw(ui, props, "m_BoxSize", Some("Box Size"));
            ctx.draw(ui, props, "m_BoxOffset", Some("Box Offset"));
        },
    );

    const CAPTURE_FIELDS: &[&str] = &[
        "m_Resolution",
        "m_HDR",
        "m_ShadowDistance",
        "m_ClearFlags",
        "m_BackGroundColor",
        "m_CullingMask",
        "m_UseOcclusionCulling",
        "m_RenderDynamicObjects",
        "m_NearClip",
        "m_FarClip",
    ];
    ctx.foldout_section(
        ui,
        props,
        "capture",
        "Cubemap Capture Settings",
        true,
        CAPTURE_FIELDS,
        |ctx, ui, props| {
            ctx.draw(ui, props, "m_Resolution", Some("Resolution"));
            ctx.draw(ui, props, "m_HDR", Some("HDR"));
            ctx.draw(ui, props, "m_ShadowDistance", Some("Shadow Distance"));
            ctx.draw(ui, props, "m_ClearFlags", Some("Clear Flags"));
            ctx.draw(ui, props, "m_BackGroundColor", Some("Background"));
            ctx.draw(ui, props, "m_CullingMask", Some("Culling Mask"));
            ctx.draw(
                ui,
                props,
                "m_UseOcclusionCulling",
                Some("Use Occlusion Culling"),
            );
            ctx.draw(
                ui,
                props,
                "m_RenderDynamicObjects",
                Some("Render Dynamic Objects"),
            );
            ctx.draw(ui, props, "m_NearClip", Some("Clipping Planes Near"));
            ctx.draw(ui, props, "m_FarClip", Some("Clipping Planes Far"));
        },
    );
    ctx.draw_remaining(ui, props);
}

fn draw_light_probe_group_body(
    ui: &mut Ui,
    props: &mut [SerializedProp],
    ctx: &mut BuiltinCtx<'_>,
) {
    ctx.draw(ui, props, "m_Dering", Some("Dering"));
    ctx.draw(ui, props, "m_SourcePositions", Some("Probe Positions"));
    ctx.draw_remaining(ui, props);
}

fn draw_character_controller_body(
    ui: &mut Ui,
    props: &mut [SerializedProp],
    ctx: &mut BuiltinCtx<'_>,
) {
    ctx.draw(ui, props, "m_SlopeLimit", Some("Slope Limit"));
    ctx.draw(ui, props, "m_StepOffset", Some("Step Offset"));
    ctx.draw(ui, props, "m_SkinWidth", Some("Skin Width"));
    ctx.draw(ui, props, "m_MinMoveDistance", Some("Min Move Distance"));
    ctx.draw(ui, props, "m_Center", Some("Center"));
    ctx.draw(ui, props, "m_Radius", Some("Radius"));
    ctx.draw(ui, props, "m_Height", Some("Height"));

    const LAYER_FIELDS: &[&str] = &[
        "m_LayerOverridePriority",
        "m_IncludeLayers",
        "m_ExcludeLayers",
    ];
    ctx.foldout_section(
        ui,
        props,
        "layer_overrides",
        "Layer Overrides",
        false,
        LAYER_FIELDS,
        |ctx, ui, props| {
            ctx.draw(
                ui,
                props,
                "m_LayerOverridePriority",
                Some("Layer Override Priority"),
            );
            ctx.draw(ui, props, "m_IncludeLayers", Some("Include Layers"));
            ctx.draw(ui, props, "m_ExcludeLayers", Some("Exclude Layers"));
        },
    );
    ctx.draw_remaining(ui, props);
}

fn draw_rigidbody2d_body(ui: &mut Ui, props: &mut [SerializedProp], ctx: &mut BuiltinCtx<'_>) {
    let is_static = enum_matches(props, "m_BodyType", "Static", 2);
    let is_kinematic = enum_matches(props, "m_BodyType", "Kinematic", 1);

    ctx.draw(ui, props, "m_BodyType", Some("Body Type"));
    ctx.draw(ui, props, "m_Material", Some("Material"));
    ctx.draw(ui, props, "m_Simulated", Some("Simulated"));
    if !is_static && !is_kinematic {
        ctx.draw(ui, props, "m_UseAutoMass", Some("Use Auto Mass"));
        ctx.draw(ui, props, "m_Mass", Some("Mass"));
        ctx.draw_any(
            ui,
            props,
            &["m_LinearDamping", "m_LinearDrag"],
            Some("Linear Damping"),
        );
        ctx.draw_any(
            ui,
            props,
            &["m_AngularDamping", "m_AngularDrag"],
            Some("Angular Damping"),
        );
        ctx.draw(ui, props, "m_GravityScale", Some("Gravity Scale"));
    } else {
        ctx.mark_hidden(
            props,
            &[
                "m_UseAutoMass",
                "m_Mass",
                "m_LinearDamping",
                "m_LinearDrag",
                "m_AngularDamping",
                "m_AngularDrag",
                "m_GravityScale",
            ],
        );
    }
    if is_kinematic {
        ctx.draw(
            ui,
            props,
            "m_UseFullKinematicContacts",
            Some("Use Full Kinematic Contacts"),
        );
    } else {
        ctx.mark_hidden(props, &["m_UseFullKinematicContacts"]);
    }
    ctx.draw(
        ui,
        props,
        "m_CollisionDetection",
        Some("Collision Detection"),
    );
    ctx.draw(ui, props, "m_SleepingMode", Some("Sleeping Mode"));
    ctx.draw(ui, props, "m_Interpolate", Some("Interpolate"));

    // Unity 2D Constraints foldout: Freeze Position X/Y & Freeze Rotation Z.
    if let Some(idx) = ctx.find_idx(props, "m_Constraints") {
        ctx.consumed[idx] = true;
        let mut bits = props[idx].value.as_i64().unwrap_or(0) as i32;
        let ov = property_drawers::is_path_overridden(ctx.overridden, &props[idx].property_path);
        let mut changed = false;
        ctx.foldout(ui, "constraints2d", "Constraints", true, |ctx, ui| {
            widgets::property_row(ui, ctx.theme, "Freeze Position", ov, |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                for (lbl, bit) in [("X", 1), ("Y", 2)] {
                    let mut on = (bits & bit) != 0;
                    if ui
                        .checkbox(
                            &mut on,
                            RichText::new(lbl).size(FIELD_FONT).color(ctx.theme.text),
                        )
                        .changed()
                    {
                        if on {
                            bits |= bit;
                        } else {
                            bits &= !bit;
                        }
                        changed = true;
                    }
                }
            });
            widgets::property_row(ui, ctx.theme, "Freeze Rotation", ov, |ui| {
                let mut on = (bits & 4) != 0;
                if ui
                    .checkbox(
                        &mut on,
                        RichText::new("Z").size(FIELD_FONT).color(ctx.theme.text),
                    )
                    .changed()
                {
                    if on {
                        bits |= 4;
                    } else {
                        bits &= !4;
                    }
                    changed = true;
                }
            });
        });
        if changed {
            props[idx].value = json!(bits);
            ctx.target.commit_value(
                ctx.bridge,
                &props[idx].property_path,
                json!(bits),
                "Edit Constraints",
            );
        }
    }

    const LAYER_FIELDS: &[&str] = &["m_IncludeLayers", "m_ExcludeLayers"];
    ctx.foldout_section(
        ui,
        props,
        "layer_overrides",
        "Layer Overrides",
        false,
        LAYER_FIELDS,
        |ctx, ui, props| {
            ctx.draw(ui, props, "m_IncludeLayers", Some("Include Layers"));
            ctx.draw(ui, props, "m_ExcludeLayers", Some("Exclude Layers"));
        },
    );
    ctx.draw_remaining(ui, props);
}

fn draw_collider2d_body(
    ui: &mut Ui,
    props: &mut [SerializedProp],
    ctx: &mut BuiltinCtx<'_>,
    short: &str,
) {
    ctx.draw(ui, props, "m_Material", Some("Material"));
    ctx.draw(ui, props, "m_IsTrigger", Some("Is Trigger"));
    ctx.draw(ui, props, "m_UsedByEffector", Some("Used By Effector"));
    ctx.draw(
        ui,
        props,
        "m_CompositeOperation",
        Some("Composite Operation"),
    );
    ctx.draw(ui, props, "m_CompositeOrder", Some("Composite Order"));
    if matches!(short, "BoxCollider2D" | "PolygonCollider2D") {
        ctx.draw(ui, props, "m_AutoTiling", Some("Auto Tiling"));
    }
    ctx.draw(ui, props, "m_Offset", Some("Offset"));
    match short {
        "BoxCollider2D" => {
            ctx.draw(ui, props, "m_Size", Some("Size"));
            ctx.draw(ui, props, "m_EdgeRadius", Some("Edge Radius"));
        }
        "CircleCollider2D" => {
            ctx.draw(ui, props, "m_Radius", Some("Radius"));
        }
        "PolygonCollider2D" => {
            ctx.draw(ui, props, "m_UseDelaunayMesh", Some("Use Delaunay Mesh"));
            ctx.draw(ui, props, "m_Points", Some("Points"));
        }
        _ => {}
    }

    const LAYER_FIELDS: &[&str] = &[
        "m_LayerOverridePriority",
        "m_IncludeLayers",
        "m_ExcludeLayers",
    ];
    ctx.foldout_section(
        ui,
        props,
        "layer_overrides",
        "Layer Overrides",
        false,
        LAYER_FIELDS,
        |ctx, ui, props| {
            ctx.draw(
                ui,
                props,
                "m_LayerOverridePriority",
                Some("Layer Override Priority"),
            );
            ctx.draw(ui, props, "m_IncludeLayers", Some("Include Layers"));
            ctx.draw(ui, props, "m_ExcludeLayers", Some("Exclude Layers"));
        },
    );
    ctx.draw_remaining(ui, props);
}

fn draw_line_renderer_body(ui: &mut Ui, props: &mut [SerializedProp], ctx: &mut BuiltinCtx<'_>) {
    ctx.draw(ui, props, "m_Loop", Some("Loop"));
    ctx.draw(ui, props, "m_Positions", Some("Positions"));
    ctx.draw(ui, props, "m_WidthMultiplier", Some("Width"));
    ctx.draw(ui, props, "m_WidthCurve", Some("Width Curve"));
    ctx.draw(ui, props, "m_ColorGradient", Some("Color"));
    ctx.draw(ui, props, "m_StartColor", Some("Start Color"));
    ctx.draw(ui, props, "m_EndColor", Some("End Color"));
    ctx.draw(ui, props, "m_NumCornerVertices", Some("Corner Vertices"));
    ctx.draw(ui, props, "m_NumCapVertices", Some("End Cap Vertices"));
    ctx.draw(ui, props, "m_Alignment", Some("Alignment"));
    ctx.draw(ui, props, "m_TextureMode", Some("Texture Mode"));
    ctx.draw(ui, props, "m_TextureScale", Some("Texture Scale"));
    ctx.draw(ui, props, "m_ShadowBias", Some("Shadow Bias"));
    ctx.draw(
        ui,
        props,
        "m_GenerateLightingData",
        Some("Generate Lighting Data"),
    );
    ctx.draw(ui, props, "m_UseWorldSpace", Some("Use World Space"));
    ctx.draw(ui, props, "m_MaskInteraction", Some("Mask Interaction"));
    draw_renderer_common_sections(ui, props, ctx, false);
    ctx.draw_remaining(ui, props);
}

fn draw_trail_renderer_body(ui: &mut Ui, props: &mut [SerializedProp], ctx: &mut BuiltinCtx<'_>) {
    ctx.draw(ui, props, "m_Time", Some("Time"));
    ctx.draw(
        ui,
        props,
        "m_MinVertexDistance",
        Some("Min Vertex Distance"),
    );
    ctx.draw(ui, props, "m_Autodestruct", Some("Autodestruct"));
    ctx.draw(ui, props, "m_Emitting", Some("Emitting"));
    ctx.draw(ui, props, "m_WidthMultiplier", Some("Width"));
    ctx.draw(ui, props, "m_WidthCurve", Some("Width Curve"));
    ctx.draw(ui, props, "m_ColorGradient", Some("Color"));
    ctx.draw(ui, props, "m_StartColor", Some("Start Color"));
    ctx.draw(ui, props, "m_EndColor", Some("End Color"));
    ctx.draw(ui, props, "m_NumCornerVertices", Some("Corner Vertices"));
    ctx.draw(ui, props, "m_NumCapVertices", Some("End Cap Vertices"));
    ctx.draw(ui, props, "m_Alignment", Some("Alignment"));
    ctx.draw(ui, props, "m_TextureMode", Some("Texture Mode"));
    ctx.draw(ui, props, "m_TextureScale", Some("Texture Scale"));
    ctx.draw(ui, props, "m_ShadowBias", Some("Shadow Bias"));
    ctx.draw(
        ui,
        props,
        "m_GenerateLightingData",
        Some("Generate Lighting Data"),
    );
    ctx.draw(ui, props, "m_MaskInteraction", Some("Mask Interaction"));
    draw_renderer_common_sections(ui, props, ctx, false);
    ctx.draw_remaining(ui, props);
}

fn draw_lod_group_body(ui: &mut Ui, props: &mut [SerializedProp], ctx: &mut BuiltinCtx<'_>) {
    let is_cross_fade = enum_matches(props, "m_FadeMode", "CrossFade", 1);
    ctx.draw(ui, props, "m_FadeMode", Some("Fade Mode"));
    if is_cross_fade {
        ctx.draw(
            ui,
            props,
            "m_AnimateCrossFading",
            Some("Animate Cross-fading"),
        );
    } else {
        ctx.mark_hidden(props, &["m_AnimateCrossFading"]);
    }
    ctx.draw(ui, props, "m_LODs", Some("LODs"));
    ctx.draw_remaining(ui, props);
}

fn draw_particle_system_body(ui: &mut Ui, props: &mut [SerializedProp], ctx: &mut BuiltinCtx<'_>) {
    ctx.draw(ui, props, "lengthInSec", Some("Duration"));
    ctx.draw(ui, props, "looping", Some("Looping"));
    ctx.draw(ui, props, "prewarm", Some("Prewarm"));
    ctx.draw(ui, props, "startDelay", Some("Start Delay"));
    ctx.draw(ui, props, "startLifetime", Some("Start Lifetime"));
    ctx.draw(ui, props, "startSpeed", Some("Start Speed"));
    ctx.draw(ui, props, "startSize", Some("Start Size"));
    ctx.draw(ui, props, "startRotation", Some("Start Rotation"));
    ctx.draw(ui, props, "startColor", Some("Start Color"));
    ctx.draw(ui, props, "gravityModifier", Some("Gravity Modifier"));
    ctx.draw_any(
        ui,
        props,
        &["simulationSpace", "moveWithTransform"],
        Some("Simulation Space"),
    );
    ctx.draw(ui, props, "simulationSpeed", Some("Simulation Speed"));
    ctx.draw(ui, props, "scalingMode", Some("Scaling Mode"));
    ctx.draw(ui, props, "playOnAwake", Some("Play On Awake"));
    ctx.draw(ui, props, "maxParticles", Some("Max Particles"));
    ctx.draw(ui, props, "stopAction", Some("Stop Action"));
    ctx.draw(ui, props, "cullingMode", Some("Culling Mode"));

    const EMISSION_FIELDS: &[&str] = &[
        "EmissionModule.enabled",
        "m_EmissionEnabled",
        "EmissionModule.rateOverTime",
        "m_RateOverTime",
        "EmissionModule.rateOverDistance",
        "m_RateOverDistance",
    ];
    ctx.foldout_section(
        ui,
        props,
        "ps_emission",
        "Emission",
        true,
        EMISSION_FIELDS,
        |ctx, ui, props| {
            ctx.draw_any(
                ui,
                props,
                &["EmissionModule.enabled", "m_EmissionEnabled"],
                Some("Enabled"),
            );
            ctx.draw_any(
                ui,
                props,
                &["EmissionModule.rateOverTime", "m_RateOverTime"],
                Some("Rate over Time"),
            );
            ctx.draw_any(
                ui,
                props,
                &["EmissionModule.rateOverDistance", "m_RateOverDistance"],
                Some("Rate over Distance"),
            );
        },
    );

    const SHAPE_FIELDS: &[&str] = &[
        "ShapeModule.enabled",
        "m_ShapeEnabled",
        "ShapeModule.type",
        "m_ShapeType",
        "ShapeModule.radius",
        "m_ShapeRadius",
        "ShapeModule.angle",
        "m_ShapeAngle",
    ];
    ctx.foldout_section(
        ui,
        props,
        "ps_shape",
        "Shape",
        false,
        SHAPE_FIELDS,
        |ctx, ui, props| {
            ctx.draw_any(
                ui,
                props,
                &["ShapeModule.enabled", "m_ShapeEnabled"],
                Some("Enabled"),
            );
            ctx.draw_any(
                ui,
                props,
                &["ShapeModule.type", "m_ShapeType"],
                Some("Shape"),
            );
            ctx.draw_any(
                ui,
                props,
                &["ShapeModule.radius", "m_ShapeRadius"],
                Some("Radius"),
            );
            ctx.draw_any(
                ui,
                props,
                &["ShapeModule.angle", "m_ShapeAngle"],
                Some("Angle"),
            );
        },
    );
    ctx.draw_remaining(ui, props);
}

fn draw_graphic_raycaster_body(
    ui: &mut Ui,
    props: &mut [SerializedProp],
    ctx: &mut BuiltinCtx<'_>,
) {
    ctx.draw(
        ui,
        props,
        "m_IgnoreReversedGraphics",
        Some("Ignore Reversed Graphics"),
    );
    ctx.draw(ui, props, "m_BlockingObjects", Some("Blocking Objects"));
    ctx.draw(ui, props, "m_BlockingMask", Some("Blocking Mask"));
    ctx.draw_remaining(ui, props);
}

fn draw_ui_text_body(ui: &mut Ui, props: &mut [SerializedProp], ctx: &mut BuiltinCtx<'_>) {
    ctx.draw(ui, props, "m_Text", Some("Text"));
    ctx.draw(ui, props, "m_FontData", Some("Font Data"));
    ctx.draw(ui, props, "m_Font", Some("Font"));
    ctx.draw(ui, props, "m_FontStyle", Some("Font Style"));
    ctx.draw(ui, props, "m_FontSize", Some("Font Size"));
    ctx.draw(ui, props, "m_LineSpacing", Some("Line Spacing"));
    ctx.draw(ui, props, "m_RichText", Some("Rich Text"));
    ctx.draw(ui, props, "m_Alignment", Some("Alignment"));
    ctx.draw(ui, props, "m_AlignByGeometry", Some("Align By Geometry"));
    ctx.draw(
        ui,
        props,
        "m_HorizontalOverflow",
        Some("Horizontal Overflow"),
    );
    ctx.draw(ui, props, "m_VerticalOverflow", Some("Vertical Overflow"));
    ctx.draw(ui, props, "m_BestFit", Some("Best Fit"));
    ctx.draw(ui, props, "m_Color", Some("Color"));
    ctx.draw(ui, props, "m_Material", Some("Material"));
    ctx.draw(ui, props, "m_RaycastTarget", Some("Raycast Target"));
    ctx.draw(ui, props, "m_RaycastPadding", Some("Raycast Padding"));
    ctx.draw(ui, props, "m_Maskable", Some("Maskable"));
    ctx.draw_remaining(ui, props);
}

fn draw_ui_button_body(ui: &mut Ui, props: &mut [SerializedProp], ctx: &mut BuiltinCtx<'_>) {
    let is_color_tint = enum_matches(props, "m_Transition", "ColorTint", 1);
    let is_sprite_swap = enum_matches(props, "m_Transition", "SpriteSwap", 2);
    let is_animation = enum_matches(props, "m_Transition", "Animation", 3);

    ctx.draw(ui, props, "m_Interactable", Some("Interactable"));
    ctx.draw(ui, props, "m_Transition", Some("Transition"));
    if is_color_tint || is_sprite_swap {
        ctx.draw(ui, props, "m_TargetGraphic", Some("Target Graphic"));
    } else {
        ctx.mark_hidden(props, &["m_TargetGraphic"]);
    }
    if is_color_tint {
        ctx.draw(ui, props, "m_Colors", Some("Colors"));
        ctx.mark_hidden(props, &["m_SpriteState", "m_AnimationTriggers"]);
    } else if is_sprite_swap {
        ctx.draw(ui, props, "m_SpriteState", Some("Sprite State"));
        ctx.mark_hidden(props, &["m_Colors", "m_AnimationTriggers"]);
    } else if is_animation {
        ctx.draw(ui, props, "m_AnimationTriggers", Some("Animation Triggers"));
        ctx.mark_hidden(props, &["m_Colors", "m_SpriteState"]);
    } else {
        ctx.mark_hidden(props, &["m_Colors", "m_SpriteState", "m_AnimationTriggers"]);
    }
    ctx.draw(ui, props, "m_Navigation", Some("Navigation"));
    ctx.draw(ui, props, "m_OnClick", Some("On Click ()"));
    ctx.draw_remaining(ui, props);
}

fn draw_tmp_text_body(ui: &mut Ui, props: &mut [SerializedProp], ctx: &mut BuiltinCtx<'_>) {
    ctx.draw(ui, props, "m_text", Some("Text Input"));
    ctx.draw(ui, props, "m_fontAsset", Some("Font Asset"));
    ctx.draw(ui, props, "m_sharedMaterial", Some("Material Preset"));
    ctx.draw(ui, props, "m_fontStyle", Some("Font Style"));
    ctx.draw(ui, props, "m_fontSize", Some("Font Size"));
    ctx.draw(ui, props, "m_enableAutoSizing", Some("Auto Size"));
    ctx.draw(ui, props, "m_fontColor", Some("Vertex Color"));
    ctx.draw(ui, props, "m_enableVertexGradient", Some("Color Gradient"));
    ctx.draw(ui, props, "m_textAlignment", Some("Alignment"));
    ctx.draw(ui, props, "m_enableWordWrapping", Some("Wrapping"));
    ctx.draw(ui, props, "m_OverflowMode", Some("Overflow"));
    ctx.draw(ui, props, "m_HorizontalAlignment", Some("Horizontal"));
    ctx.draw(ui, props, "m_VerticalAlignment", Some("Vertical"));

    const EXTRA: &[&str] = &[
        "m_margin",
        "m_isRichText",
        "m_RaycastTarget",
        "m_RaycastPadding",
        "m_Maskable",
        "m_parseCtrlCharacters",
        "m_characterSpacing",
        "m_wordSpacing",
        "m_lineSpacing",
        "m_paragraphSpacing",
        "m_spriteAsset",
    ];
    ctx.foldout_section(
        ui,
        props,
        "tmp_extra",
        "Extra Settings",
        false,
        EXTRA,
        |ctx, ui, props| {
            ctx.draw(ui, props, "m_margin", Some("Margins"));
            ctx.draw(ui, props, "m_isRichText", Some("Rich Text"));
            ctx.draw(ui, props, "m_RaycastTarget", Some("Raycast Target"));
            ctx.draw(ui, props, "m_RaycastPadding", Some("Raycast Padding"));
            ctx.draw(ui, props, "m_Maskable", Some("Maskable"));
            ctx.draw(
                ui,
                props,
                "m_parseCtrlCharacters",
                Some("Parse Escape Characters"),
            );
            ctx.draw(ui, props, "m_characterSpacing", Some("Character Spacing"));
            ctx.draw(ui, props, "m_wordSpacing", Some("Word Spacing"));
            ctx.draw(ui, props, "m_lineSpacing", Some("Line Spacing"));
            ctx.draw(ui, props, "m_paragraphSpacing", Some("Paragraph Spacing"));
            ctx.draw(ui, props, "m_spriteAsset", Some("Sprite Asset"));
        },
    );
    ctx.draw_remaining(ui, props);
}

fn draw_nav_mesh_agent_body(ui: &mut Ui, props: &mut [SerializedProp], ctx: &mut BuiltinCtx<'_>) {
    ctx.draw(ui, props, "m_AgentTypeID", Some("Agent Type"));
    ctx.draw(ui, props, "m_BaseOffset", Some("Base Offset"));

    const STEERING: &[&str] = &[
        "m_Speed",
        "m_AngularSpeed",
        "m_Acceleration",
        "m_StoppingDistance",
        "m_AutoBraking",
    ];
    ctx.foldout_section(
        ui,
        props,
        "steering",
        "Steering",
        true,
        STEERING,
        |ctx, ui, props| {
            ctx.draw(ui, props, "m_Speed", Some("Speed"));
            ctx.draw(ui, props, "m_AngularSpeed", Some("Angular Speed"));
            ctx.draw(ui, props, "m_Acceleration", Some("Acceleration"));
            ctx.draw(ui, props, "m_StoppingDistance", Some("Stopping Distance"));
            ctx.draw(ui, props, "m_AutoBraking", Some("Auto Braking"));
        },
    );

    const AVOIDANCE: &[&str] = &[
        "m_Radius",
        "m_Height",
        "m_ObstacleAvoidanceType",
        "m_AvoidancePriority",
    ];
    ctx.foldout_section(
        ui,
        props,
        "avoidance",
        "Obstacle Avoidance",
        true,
        AVOIDANCE,
        |ctx, ui, props| {
            ctx.draw(ui, props, "m_Radius", Some("Radius"));
            ctx.draw(ui, props, "m_Height", Some("Height"));
            ctx.draw(ui, props, "m_ObstacleAvoidanceType", Some("Quality"));
            ctx.draw_int_slider(ui, props, "m_AvoidancePriority", "Priority", 0..=99);
        },
    );

    const PATHING: &[&str] = &[
        "m_AutoTraverseOffMeshLink",
        "m_AutoRepath",
        "m_WalkableMask",
        "m_AreaMask",
    ];
    ctx.foldout_section(
        ui,
        props,
        "pathfinding",
        "Path Finding",
        true,
        PATHING,
        |ctx, ui, props| {
            ctx.draw(
                ui,
                props,
                "m_AutoTraverseOffMeshLink",
                Some("Auto Traverse Off Mesh Link"),
            );
            ctx.draw(ui, props, "m_AutoRepath", Some("Auto Repath"));
            ctx.draw_any(
                ui,
                props,
                &["m_WalkableMask", "m_AreaMask"],
                Some("Area Mask"),
            );
        },
    );
    ctx.draw_remaining(ui, props);
}

fn draw_terrain_body(ui: &mut Ui, props: &mut [SerializedProp], ctx: &mut BuiltinCtx<'_>) {
    ctx.draw(ui, props, "m_TerrainData", Some("Terrain Data"));

    const BASIC: &[&str] = &[
        "m_GroupingID",
        "m_AllowAutoConnect",
        "m_DrawHeightmap",
        "m_DrawInstanced",
        "m_HeightmapPixelError",
        "m_SplatMapDistance",
        "m_BasemapDistance",
        "m_ShadowCastingMode",
        "m_MaterialTemplate",
    ];
    ctx.foldout_section(
        ui,
        props,
        "terrain_basic",
        "Basic Terrain",
        true,
        BASIC,
        |ctx, ui, props| {
            ctx.draw(ui, props, "m_GroupingID", Some("Grouping ID"));
            ctx.draw(ui, props, "m_AllowAutoConnect", Some("Auto Connect"));
            ctx.draw(ui, props, "m_DrawHeightmap", Some("Draw"));
            ctx.draw(ui, props, "m_DrawInstanced", Some("Draw Instanced"));
            ctx.draw(ui, props, "m_HeightmapPixelError", Some("Pixel Error"));
            ctx.draw_any(
                ui,
                props,
                &["m_SplatMapDistance", "m_BasemapDistance"],
                Some("Base Map Dist."),
            );
            ctx.draw(ui, props, "m_ShadowCastingMode", Some("Cast Shadows"));
            ctx.draw(ui, props, "m_MaterialTemplate", Some("Material"));
        },
    );

    const TREES: &[&str] = &[
        "m_DrawTreesAndFoliage",
        "m_DetailObjectDistance",
        "m_DetailObjectDensity",
        "m_TreeDistance",
        "m_TreeBillboardDistance",
        "m_TreeCrossFadeLength",
        "m_TreeMaximumFullLODCount",
        "m_BakeLightProbesForTrees",
    ];
    ctx.foldout_section(
        ui,
        props,
        "terrain_trees",
        "Tree & Detail Objects",
        false,
        TREES,
        |ctx, ui, props| {
            ctx.draw(ui, props, "m_DrawTreesAndFoliage", Some("Draw"));
            ctx.draw(ui, props, "m_DetailObjectDistance", Some("Detail Distance"));
            ctx.draw_float_slider(
                ui,
                props,
                "m_DetailObjectDensity",
                "Detail Density",
                0.0..=1.0,
            );
            ctx.draw(ui, props, "m_TreeDistance", Some("Tree Distance"));
            ctx.draw(
                ui,
                props,
                "m_TreeBillboardDistance",
                Some("Billboard Start"),
            );
            ctx.draw(ui, props, "m_TreeCrossFadeLength", Some("Fade Length"));
            ctx.draw(
                ui,
                props,
                "m_TreeMaximumFullLODCount",
                Some("Max Mesh Trees"),
            );
            ctx.draw(
                ui,
                props,
                "m_BakeLightProbesForTrees",
                Some("Bake Light Probes For Trees"),
            );
        },
    );
    ctx.draw_remaining(ui, props);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{bridge::EditorBridge, theme::ThemePreset};
    use std::sync::Arc;
    use unbound_mcp::SharedState;

    #[test]
    fn rect_transform_offsets_round_trip_matches_unity_equations() {
        for pivot in [[0.5, 0.5], [0.0, 1.0], [1.0, 0.0], [0.25, 0.75]] {
            let (left, right, top, bottom) = (12.0, 24.0, 8.0, 16.0);
            let (ap_x, sd_x) = anchored_from_rect_offsets(left, right, pivot[0]);
            let (ap_y, sd_y) = anchored_from_rect_offsets(bottom, top, pivot[1]);
            let (l2, r2, t2, b2) = rect_offsets_from_anchored([ap_x, ap_y], [sd_x, sd_y], pivot);
            assert!((l2 - left).abs() < 1e-4, "left mismatch: {l2} vs {left}");
            assert!((r2 - right).abs() < 1e-4, "right mismatch: {r2} vs {right}");
            assert!((t2 - top).abs() < 1e-4, "top mismatch: {t2} vs {top}");
            assert!(
                (b2 - bottom).abs() < 1e-4,
                "bottom mismatch: {b2} vs {bottom}"
            );
        }
    }

    #[test]
    fn builtin_type_matcher_does_not_hijack_user_namespaced_scripts() {
        assert_eq!(
            resolve_builtin_short_name("UnityEngine.Camera"),
            Some("Camera")
        );
        assert_eq!(
            resolve_builtin_short_name("UnityEngine.UI.Image"),
            Some("Image")
        );
        assert_eq!(
            resolve_builtin_short_name("UnityEngine.Terrain"),
            Some("Terrain")
        );
        assert_eq!(
            resolve_builtin_short_name("TMPro.TextMeshProUGUI"),
            Some("TextMeshProUGUI")
        );
        assert_eq!(resolve_builtin_short_name("MyGame.Camera"), None);
        assert_eq!(resolve_builtin_short_name("MyGame.UI.Image"), None);
        assert_eq!(resolve_builtin_short_name("MyGame.UI.Button"), None);
        assert_eq!(resolve_builtin_short_name("ThirdParty.Light"), None);
        assert_eq!(resolve_builtin_short_name("MyGame.Terrain"), None);
    }

    #[test]
    fn all_standard_builtin_components_have_dedicated_inspectors_and_render_cleanly() {
        let theme = Theme::from_preset(ThemePreset::Noir);
        let bridge = EditorBridge::new(Arc::new(SharedState::new()));
        let layers = vec![(0, "Default".to_string()), (5, "UI".to_string())];
        let ctx = egui::Context::default();

        for &comp_type in STANDARD_BUILTIN_BODY_TYPES {
            assert!(
                resolve_builtin_short_name(comp_type).is_some(),
                "missing dedicated inspector for {comp_type}"
            );
            let mut props = vec![
                SerializedProp {
                    property_path: "m_Enabled".into(),
                    name: "m_Enabled".into(),
                    property_type: "Boolean".into(),
                    type_name: "bool".into(),
                    value: json!(true),
                    ..Default::default()
                },
                SerializedProp {
                    property_path: "m_Speed".into(),
                    name: "m_Speed".into(),
                    property_type: "Float".into(),
                    type_name: "float".into(),
                    value: json!(3.5),
                    ..Default::default()
                },
            ];
            let mut picker = None;
            let mut live_drag = None;
            let mut edit_col = None;
            let mut handled = false;
            let raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(360.0, 600.0))),
                ..Default::default()
            };
            let mut out = ctx.run_ui(raw, |ui| {
                let target = PropTarget::Component {
                    go_id: "go:1:1",
                    comp_id: "comp:1:10",
                    extra_comp_ids: &[],
                    comp_type,
                    is_prefab_instance: false,
                };
                handled = try_draw_builtin_component_body(
                    ui,
                    &theme,
                    comp_type,
                    &mut props,
                    target,
                    None,
                    &layers,
                    &mut picker,
                    &mut live_drag,
                    &mut edit_col,
                    &bridge,
                );
            });
            out.textures_delta.clear();
            assert!(handled, "{comp_type} was not handled by builtin_inspectors");
        }
    }

    #[test]
    fn skinned_mesh_renderer_renders_unity_6000_fields_without_enum_fallbacks() {
        let theme = Theme::from_preset(ThemePreset::Noir);
        let bridge = EditorBridge::new(Arc::new(SharedState::new()));
        let layers = vec![(0, "Default".to_string())];
        let ctx = egui::Context::default();

        let mut props = vec![
            SerializedProp {
                property_path: "m_AABB".into(),
                name: "m_AABB".into(),
                property_type: "Bounds".into(),
                type_name: "Bounds".into(),
                value: json!({
                    "center": { "x": 0.0, "y": 1.0, "z": 0.0 },
                    "size": { "x": 1.0, "y": 2.0, "z": 1.0 }
                }),
                ..Default::default()
            },
            SerializedProp {
                property_path: "m_Quality".into(),
                name: "m_Quality".into(),
                property_type: "Enum".into(),
                type_name: "SkinQuality".into(),
                // Simulate raw enum without "name" to verify Value (4) fallback never happens
                value: json!({ "index": 3, "value": 4 }),
                ..Default::default()
            },
            SerializedProp {
                property_path: "m_UpdateWhenOffscreen".into(),
                name: "m_UpdateWhenOffscreen".into(),
                property_type: "Boolean".into(),
                type_name: "bool".into(),
                value: json!(true),
                ..Default::default()
            },
            SerializedProp {
                property_path: "m_Mesh".into(),
                name: "m_Mesh".into(),
                property_type: "ObjectReference".into(),
                type_name: "PPtr<$Mesh>".into(),
                value: json!({ "instanceId": 42, "name": "HeroRig" }),
                ..Default::default()
            },
            SerializedProp {
                property_path: "m_RootBone".into(),
                name: "m_RootBone".into(),
                property_type: "ObjectReference".into(),
                type_name: "PPtr<$Transform>".into(),
                value: json!({ "instanceId": 43, "name": "Hips" }),
                ..Default::default()
            },
            SerializedProp {
                property_path: "m_BlendShapeWeights".into(),
                name: "m_BlendShapeWeights".into(),
                property_type: "Array".into(),
                type_name: "float[]".into(),
                value: json!([25.0, 60.0]),
                ..Default::default()
            },
            SerializedProp {
                property_path: "m_Materials".into(),
                name: "m_Materials".into(),
                property_type: "Array".into(),
                type_name: "Material[]".into(),
                value: json!([{ "instanceId": 50, "name": "HeroMat", "assetPath": "Assets/Mats/HeroMat.mat" }]),
                ..Default::default()
            },
            SerializedProp {
                property_path: "m_CastShadows".into(),
                name: "m_CastShadows".into(),
                property_type: "Enum".into(),
                type_name: "ShadowCastingMode".into(),
                value: json!({ "index": 1, "value": 1, "name": "On" }),
                ..Default::default()
            },
            SerializedProp {
                property_path: "m_ReceiveShadows".into(),
                name: "m_ReceiveShadows".into(),
                property_type: "Boolean".into(),
                type_name: "bool".into(),
                value: json!(true),
                ..Default::default()
            },
            SerializedProp {
                property_path: "m_LightProbeUsage".into(),
                name: "m_LightProbeUsage".into(),
                property_type: "Enum".into(),
                type_name: "LightProbeUsage".into(),
                value: json!({ "index": 1, "value": 1 }),
                ..Default::default()
            },
            SerializedProp {
                property_path: "m_MotionVectors".into(),
                name: "m_MotionVectors".into(),
                property_type: "Enum".into(),
                type_name: "MotionVectorGenerationMode".into(),
                value: json!({ "index": 1, "value": 1 }),
                ..Default::default()
            },
            SerializedProp {
                property_path: "m_SkinnedMotionVectors".into(),
                name: "m_SkinnedMotionVectors".into(),
                property_type: "Boolean".into(),
                type_name: "bool".into(),
                value: json!(true),
                ..Default::default()
            },
        ];

        let mut picker = None;
        let mut live_drag = None;
        let mut edit_col = None;
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(360.0, 1200.0))),
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| {
            let target = PropTarget::Component {
                go_id: "go:1:1",
                comp_id: "comp:1:20",
                extra_comp_ids: &[],
                comp_type: "UnityEngine.SkinnedMeshRenderer",
                is_prefab_instance: false,
            };
            let handled = try_draw_builtin_component_body(
                ui,
                &theme,
                "UnityEngine.SkinnedMeshRenderer",
                &mut props,
                target,
                None,
                &layers,
                &mut picker,
                &mut live_drag,
                &mut edit_col,
                &bridge,
            );
            assert!(handled);
        });
        out.textures_delta.clear();

        let texts: Vec<String> = out
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some(t.galley.text().to_string()),
                _ => None,
            })
            .collect();

        for expected in [
            "Bounds",
            "Center",
            "Extent",
            "Quality",
            "Bone4",
            "Update When Offscreen",
            "Mesh",
            "Root Bone",
            "BlendShapes (2)",
            "Materials",
            "Lighting",
            "Probes",
            "Additional Settings",
        ] {
            assert!(
                texts.iter().any(|t| t == expected),
                "expected SkinnedMeshRenderer label `{expected}` in {texts:?}"
            );
        }
        assert!(
            !texts.iter().any(|t| t.starts_with("Value (")),
            "found raw enum fallback in SkinnedMeshRenderer: {texts:?}"
        );
        // Collapsed foldouts ("Probes", "Additional Settings") must NOT leak their fields outside.
        for leaked in [
            "Light Probe Usage",
            "Light Probes",
            "Motion Vectors",
            "Skinned Motion Vectors",
        ] {
            assert!(
                !texts.iter().any(|t| t == leaked),
                "collapsed foldout leaked field `{leaked}` into SkinnedMeshRenderer: {texts:?}"
            );
        }
    }

    #[test]
    fn managed_serialized_field_names_align_for_reflection_probe_particles_navmesh_terrain_and_2d_physics()
     {
        let theme = Theme::from_preset(ThemePreset::Noir);
        let bridge = EditorBridge::new(Arc::new(SharedState::new()));
        let layers = vec![(0, "Default".to_string())];

        let run_component = |comp_type: &str, mut props: Vec<SerializedProp>| -> Vec<String> {
            let ctx = egui::Context::default();
            let mut picker = None;
            let mut live_drag = None;
            let mut edit_col = None;
            let raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(360.0, 1600.0))),
                ..Default::default()
            };
            let mut out = ctx.run_ui(raw, |ui| {
                let target = PropTarget::Component {
                    go_id: "go:1:1",
                    comp_id: "comp:1:55",
                    extra_comp_ids: &[],
                    comp_type,
                    is_prefab_instance: false,
                };
                assert!(try_draw_builtin_component_body(
                    ui,
                    &theme,
                    comp_type,
                    &mut props,
                    target,
                    None,
                    &layers,
                    &mut picker,
                    &mut live_drag,
                    &mut edit_col,
                    &bridge,
                ));
            });
            out.textures_delta.clear();
            out.shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Text(t) => Some(t.galley.text().to_string()),
                    _ => None,
                })
                .collect()
        };

        // 1. ReflectionProbe with managed SerializedPropertyTree names (m_Type, m_RenderDynamicObjects)
        let rp_texts = run_component(
            "UnityEngine.ReflectionProbe",
            vec![
                SerializedProp {
                    property_path: "m_Type".into(),
                    name: "m_Type".into(),
                    property_type: "Enum".into(),
                    type_name: "ReflectionProbeMode".into(),
                    value: json!({ "index": 1, "value": 1, "name": "Realtime" }),
                    ..Default::default()
                },
                SerializedProp {
                    property_path: "m_RefreshMode".into(),
                    name: "m_RefreshMode".into(),
                    property_type: "Enum".into(),
                    type_name: "ReflectionProbeRefreshMode".into(),
                    value: json!({ "index": 0, "value": 0, "name": "OnAwake" }),
                    ..Default::default()
                },
                SerializedProp {
                    property_path: "m_RenderDynamicObjects".into(),
                    name: "m_RenderDynamicObjects".into(),
                    property_type: "Boolean".into(),
                    type_name: "bool".into(),
                    value: json!(true),
                    ..Default::default()
                },
            ],
        );
        for expected in ["Type", "Refresh Mode", "Render Dynamic Objects"] {
            assert!(
                rp_texts.iter().any(|t| t == expected),
                "ReflectionProbe missing `{expected}`: {rp_texts:?}"
            );
        }

        // 2. ParticleSystem with managed SerializedPropertyTree names
        let ps_texts = run_component(
            "UnityEngine.ParticleSystem",
            vec![
                SerializedProp {
                    property_path: "moveWithTransform".into(),
                    name: "moveWithTransform".into(),
                    property_type: "Enum".into(),
                    type_name: "ParticleSystemSimulationSpace".into(),
                    value: json!({ "value": 1 }),
                    ..Default::default()
                },
                SerializedProp {
                    property_path: "m_EmissionEnabled".into(),
                    name: "m_EmissionEnabled".into(),
                    property_type: "Boolean".into(),
                    type_name: "bool".into(),
                    value: json!(true),
                    ..Default::default()
                },
                SerializedProp {
                    property_path: "m_RateOverTime".into(),
                    name: "m_RateOverTime".into(),
                    property_type: "Float".into(),
                    type_name: "float".into(),
                    value: json!(12.0),
                    ..Default::default()
                },
                SerializedProp {
                    property_path: "m_RateOverDistance".into(),
                    name: "m_RateOverDistance".into(),
                    property_type: "Float".into(),
                    type_name: "float".into(),
                    value: json!(0.0),
                    ..Default::default()
                },
                SerializedProp {
                    property_path: "m_ShapeEnabled".into(),
                    name: "m_ShapeEnabled".into(),
                    property_type: "Boolean".into(),
                    type_name: "bool".into(),
                    value: json!(true),
                    ..Default::default()
                },
                SerializedProp {
                    property_path: "m_ShapeType".into(),
                    name: "m_ShapeType".into(),
                    property_type: "Enum".into(),
                    type_name: "ParticleSystemShapeType".into(),
                    value: json!({ "value": 4 }),
                    ..Default::default()
                },
                SerializedProp {
                    property_path: "m_ShapeRadius".into(),
                    name: "m_ShapeRadius".into(),
                    property_type: "Float".into(),
                    type_name: "float".into(),
                    value: json!(1.5),
                    ..Default::default()
                },
                SerializedProp {
                    property_path: "m_ShapeAngle".into(),
                    name: "m_ShapeAngle".into(),
                    property_type: "Float".into(),
                    type_name: "float".into(),
                    value: json!(25.0),
                    ..Default::default()
                },
            ],
        );
        for expected in [
            "Simulation Space",
            "World",
            "Emission",
            "Rate over Time",
            "Rate over Distance",
            "Shape",
        ] {
            assert!(
                ps_texts.iter().any(|t| t == expected),
                "ParticleSystem missing `{expected}`: {ps_texts:?}"
            );
        }
        // Shape foldout starts collapsed, so its managed fields MUST NOT leak outside!
        for leaked in ["Shape Enabled", "Shape Type", "Shape Radius", "Shape Angle"] {
            assert!(
                !ps_texts.iter().any(|t| t == leaked),
                "ParticleSystem collapsed Shape foldout leaked `{leaked}`: {ps_texts:?}"
            );
        }

        // 3. NavMeshAgent (m_AreaMask) & Terrain (m_BasemapDistance)
        let nma_texts = run_component(
            "UnityEngine.AI.NavMeshAgent",
            vec![SerializedProp {
                property_path: "m_AreaMask".into(),
                name: "m_AreaMask".into(),
                property_type: "Integer".into(),
                type_name: "int".into(),
                value: json!(-1),
                ..Default::default()
            }],
        );
        assert!(nma_texts.iter().any(|t| t == "Path Finding"));
        assert!(nma_texts.iter().any(|t| t == "Area Mask"));

        let ter_texts = run_component(
            "UnityEngine.Terrain",
            vec![SerializedProp {
                property_path: "m_BasemapDistance".into(),
                name: "m_BasemapDistance".into(),
                property_type: "Float".into(),
                type_name: "float".into(),
                value: json!(1000.0),
                ..Default::default()
            }],
        );
        assert!(ter_texts.iter().any(|t| t == "Basic Terrain"));
        assert!(ter_texts.iter().any(|t| t == "Base Map Dist."));

        // 4. Rigidbody2D hides m_UseFullKinematicContacts when Dynamic and shows it when Kinematic
        let rb2d_dyn = run_component(
            "UnityEngine.Rigidbody2D",
            vec![
                SerializedProp {
                    property_path: "m_BodyType".into(),
                    name: "m_BodyType".into(),
                    property_type: "Enum".into(),
                    type_name: "RigidbodyType2D".into(),
                    value: json!({ "index": 0, "value": 0, "name": "Dynamic" }),
                    ..Default::default()
                },
                SerializedProp {
                    property_path: "m_UseFullKinematicContacts".into(),
                    name: "m_UseFullKinematicContacts".into(),
                    property_type: "Boolean".into(),
                    type_name: "bool".into(),
                    value: json!(false),
                    ..Default::default()
                },
            ],
        );
        assert!(!rb2d_dyn.iter().any(|t| t == "Use Full Kinematic Contacts"));
        let rb2d_kin = run_component(
            "UnityEngine.Rigidbody2D",
            vec![
                SerializedProp {
                    property_path: "m_BodyType".into(),
                    name: "m_BodyType".into(),
                    property_type: "Enum".into(),
                    type_name: "RigidbodyType2D".into(),
                    value: json!({ "index": 1, "value": 1, "name": "Kinematic" }),
                    ..Default::default()
                },
                SerializedProp {
                    property_path: "m_UseFullKinematicContacts".into(),
                    name: "m_UseFullKinematicContacts".into(),
                    property_type: "Boolean".into(),
                    type_name: "bool".into(),
                    value: json!(true),
                    ..Default::default()
                },
            ],
        );
        assert!(rb2d_kin.iter().any(|t| t == "Use Full Kinematic Contacts"));

        // 5. BoxCollider2D places m_CompositeOrder next to m_CompositeOperation
        let col2d_texts = run_component(
            "UnityEngine.BoxCollider2D",
            vec![
                SerializedProp {
                    property_path: "m_CompositeOperation".into(),
                    name: "m_CompositeOperation".into(),
                    property_type: "Enum".into(),
                    type_name: "CompositeOperation".into(),
                    value: json!({ "index": 0, "value": 0, "name": "None" }),
                    ..Default::default()
                },
                SerializedProp {
                    property_path: "m_CompositeOrder".into(),
                    name: "m_CompositeOrder".into(),
                    property_type: "Integer".into(),
                    type_name: "int".into(),
                    value: json!(0),
                    ..Default::default()
                },
                SerializedProp {
                    property_path: "m_Offset".into(),
                    name: "m_Offset".into(),
                    property_type: "Vector2".into(),
                    type_name: "Vector2".into(),
                    value: json!({ "x": 0.0, "y": 0.0 }),
                    ..Default::default()
                },
            ],
        );
        let op_pos = col2d_texts
            .iter()
            .position(|t| t == "Composite Operation")
            .unwrap();
        let ord_pos = col2d_texts
            .iter()
            .position(|t| t == "Composite Order")
            .unwrap();
        let off_pos = col2d_texts.iter().position(|t| t == "Offset").unwrap();
        assert!(
            op_pos < ord_pos && ord_pos < off_pos,
            "Composite Order should appear between Composite Operation and Offset: {col2d_texts:?}"
        );
    }
}
