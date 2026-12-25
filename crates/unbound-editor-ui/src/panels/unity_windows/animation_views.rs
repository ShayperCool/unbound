//! Animation Window Dopesheet and Curves editor views plus curve painting helpers.

use super::{
    animation::{CurveItem, KeyEdit},
    section_heading,
};
use crate::{state::EditorState, theme::Theme};
use egui::{Color32, CornerRadius, Rect, RichText, Sense, Stroke, Ui, pos2, vec2};

fn edit_key_number(ui: &mut Ui, value: &mut f32, time: bool) -> bool {
    let id = ui.next_auto_id().with("draft");
    let start = *value;
    let pending = ui.data(|d| d.get_temp::<f32>(id));
    let mut draft = pending.unwrap_or(start);
    let mut drag = egui::DragValue::new(&mut draft)
        .speed(if time { 0.02 } else { 0.05 })
        .max_decimals(3)
        .update_while_editing(false);
    if time {
        drag = drag.range(0.0..=3600.);
    }
    let response = ui.add(drag);
    if response.dragged() {
        ui.data_mut(|d| d.insert_temp(id, draft));
        return false;
    }
    if pending.is_some() {
        ui.data_mut(|d| d.remove::<f32>(id));
    }
    if (response.changed() || response.drag_stopped()) && draft != start {
        *value = draft;
        return true;
    }
    false
}

fn binding_color(theme: &Theme, property: &str) -> Color32 {
    match property.rsplit_once('.').map(|(_, axis)| axis) {
        Some("x") => theme.sem_err,
        Some("y") => theme.sem_ok,
        Some("z") => theme.sem_prefab,
        _ => theme.text,
    }
}

// Related vector components share time and value axes. Leave unrelated
// tracks out, even if they have the same property on a different transform.
fn paint_binding_curves(
    painter: &egui::Painter,
    inner: Rect,
    theme: &Theme,
    length: f32,
    curves: &[CurveItem],
    selected: &CurveItem,
) {
    let vector = |name: &str| {
        name.rsplit_once('.')
            .is_some_and(|(_, axis)| matches!(axis, "x" | "y" | "z" | "w"))
    };
    let channels = curves.iter().filter(|c| {
        std::ptr::eq(*c, selected)
            || (c.relative_path == selected.relative_path
                && c.component_type == selected.component_type
                && vector(&selected.property_name)
                && vector(&c.property_name)
                && c.property_name.rsplit_once('.').map(|v| v.0)
                    == selected.property_name.rsplit_once('.').map(|v| v.0))
    });
    let peak = channels
        .clone()
        .flat_map(|c| &c.keys)
        .filter_map(|&(_, v)| v.is_finite().then_some(v.abs()))
        .fold(0.001f32, f32::max);
    for track in channels {
        let active = std::ptr::eq(track, selected);
        let ink = binding_color(theme, &track.property_name);
        let mut previous = None;
        for &(time, value) in &track.keys {
            if !time.is_finite() || !value.is_finite() {
                previous = None;
                continue;
            }
            let point = pos2(
                inner.left() + inner.width() * (time / length).clamp(0., 1.),
                inner.center().y - inner.height() * 0.5 * (value / peak),
            );
            if let Some(start) = previous {
                painter.line_segment(
                    [start, point],
                    Stroke::new(if active { 1.75 } else { 1. }, ink),
                );
            }
            painter.circle_filled(point, if active { 3.5 } else { 2.5 }, ink);
            previous = Some(point);
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn show_dopesheet_view(
    ui: &mut Ui,
    theme: &Theme,
    state: &mut EditorState,
    ruler_w: f32,
    row_h: f32,
    ticks: i32,
    clip_length: f32,
    ph_x: f32,
    new_key_v: f32,
) -> Option<(usize, KeyEdit, &'static str)> {
    // ── Dopesheet View ───────────────────────────────────────
    let curves = &state.animation_clip.curves;
    let revision = state.animation_clip.revision;
    let mut commit_curve: Option<(usize, KeyEdit, &'static str)> = None;

    let sheet_h = (curves.len().max(1) as f32 * row_h + 12.0).max(96.0);
    let (sheet_rect, sheet_resp) =
        ui.allocate_exact_size(vec2(ruler_w, sheet_h), Sense::click_and_drag());
    let painter = ui.painter().with_clip_rect(sheet_rect);
    let sheet_rect = sheet_rect.shrink2(vec2(6., 0.));
    painter.rect(
        sheet_rect,
        CornerRadius::same(4),
        theme.input,
        Stroke::new(1.0, theme.border),
        egui::StrokeKind::Inside,
    );

    for tick in 1..ticks {
        painter.vline(
            sheet_rect.left() + sheet_rect.width() * tick as f32 / ticks as f32,
            sheet_rect.y_range(),
            Stroke::new(1., theme.border_subtle),
        );
    }
    for (ci, curve) in curves.iter().enumerate() {
        let y0 = sheet_rect.top() + ci as f32 * row_h;
        let cy = y0 + row_h * 0.5;
        if ci == state.animation_selected_curve {
            painter.rect_filled(
                Rect::from_min_size(
                    pos2(sheet_rect.left() + 1.0, y0),
                    vec2(sheet_rect.width() - 2.0, row_h),
                ),
                CornerRadius::ZERO,
                Color32::from_rgba_unmultiplied(
                    theme.sem_prefab.r(),
                    theme.sem_prefab.g(),
                    theme.sem_prefab.b(),
                    28,
                ),
            );
        }
        painter.line_segment(
            [
                pos2(sheet_rect.left(), y0 + row_h),
                pos2(sheet_rect.right(), y0 + row_h),
            ],
            Stroke::new(0.5, theme.border_subtle),
        );
        for (ki, (t, _)) in curve.keys.iter().enumerate() {
            let kx = sheet_rect.left() + (*t / clip_length).clamp(0.0, 1.0) * sheet_rect.width();
            let is_sel = state.animation_selected_key == Some((ci, ki));
            let r = 4.5_f32;
            let diamond = vec![
                pos2(kx, cy - r),
                pos2(kx + r, cy),
                pos2(kx, cy + r),
                pos2(kx - r, cy),
            ];
            painter.add(egui::Shape::convex_polygon(
                diamond,
                if is_sel {
                    theme.sem_warn
                } else {
                    binding_color(theme, &curve.property_name)
                },
                Stroke::new(1.0, theme.input),
            ));
        }
    }

    // Playhead vertical bar over dopesheet

    painter.line_segment(
        [
            pos2(ph_x, sheet_rect.top()),
            pos2(ph_x, sheet_rect.bottom()),
        ],
        Stroke::new(1.5, theme.sem_prefab),
    );

    // Use the pressed diamond throughout a gesture, even after crossing other keys.
    let hit = |p: egui::Pos2| {
        let row = ((p.y - sheet_rect.top()) / row_h).floor() as usize;
        let cy = sheet_rect.top() + (row as f32 + 0.5) * row_h;
        if (p.y - cy).abs() > 8. {
            return None;
        }
        curves
            .get(row)?
            .keys
            .iter()
            .position(|(t, _)| {
                let x = sheet_rect.left() + (*t / clip_length).clamp(0., 1.) * sheet_rect.width();
                (p.x - x).abs() <= 7.
            })
            .map(|index| (row, index))
    };
    let at = |p: egui::Pos2| {
        ((p.x - sheet_rect.left()) / sheet_rect.width()).clamp(0., 1.) * clip_length
    };
    let drag_id = sheet_resp.id.with(revision);
    if sheet_resp.drag_started() {
        let pressed = ui.input(|i| i.pointer.press_origin()).and_then(hit);
        state.animation_selected_key = pressed;
        ui.data_mut(|d| d.insert_temp(drag_id, pressed));
    }
    if sheet_resp.drag_stopped() {
        let pressed = ui
            .data_mut(|d| d.remove_temp::<Option<(usize, usize)>>(drag_id))
            .flatten();
        if let Some((ci, ki)) = pressed
            && let Some(pp) = sheet_resp.interact_pointer_pos()
        {
            let keys = KeyEdit::Update(ki, at(pp), curves[ci].keys[ki].1);
            commit_curve = Some((ci, keys, "Move Animation Keyframe"));
        }
    } else if sheet_resp.clicked()
        && let Some(pp) = sheet_resp.interact_pointer_pos()
    {
        let pressed = hit(pp);
        state.animation_selected_key = pressed;
        if let Some((ci, _)) = pressed {
            state.animation_selected_curve = ci;
        } else if sheet_resp.double_clicked() {
            let ci = ((pp.y - sheet_rect.top()) / row_h).floor() as usize;
            if ci < curves.len() {
                state.animation_selected_curve = ci;
                let keys = KeyEdit::Add(at(pp), new_key_v);
                commit_curve = Some((ci, keys, "Insert Animation Keyframe"));
            }
        }
    }

    ui.add_space(6.0);
    ui.horizontal(|ui| {
        if ui.small_button("+ Add Key at Playhead").clicked()
            && state.animation_selected_curve < curves.len()
        {
            let keys = KeyEdit::Add(state.animation_playhead, new_key_v);
            commit_curve = Some((
                state.animation_selected_curve,
                keys,
                "Add Animation Keyframe",
            ));
        }
        if let Some((ci, ki)) = state.animation_selected_key
            && let Some(curve) = curves.get(ci)
            && curve.keys.len() > 1
            && ki < curve.keys.len()
            && ui.small_button("Delete Selected Key").clicked()
        {
            let keys = KeyEdit::Remove(ki);
            state.animation_selected_key = None;
            commit_curve = Some((ci, keys, "Delete Animation Keyframe"));
        }
    });

    commit_curve
}

#[allow(clippy::too_many_arguments)]
pub(super) fn show_curves_view(
    ui: &mut Ui,
    theme: &Theme,
    state: &EditorState,
    ruler_w: f32,
    ruler_rect: Rect,
    ticks: i32,
    clip_length: f32,
    ph_x: f32,
    new_key_t: &mut f32,
    new_key_v: &mut f32,
) -> Option<(usize, KeyEdit, &'static str)> {
    // ── Curves View ──────────────────────────────────────────
    let curves = &state.animation_clip.curves;
    let revision = state.animation_clip.revision;
    let Some(curve) = curves.get(state.animation_selected_curve) else {
        ui.label(
            RichText::new("Select or add a curve to edit keyframes.")
                .size(11.5)
                .color(theme.text_3),
        );
        return None;
    };

    section_heading(
        ui,
        theme,
        &format!("{}.{}", curve.short_type, curve.property_name),
    );

    let (chart, _) = ui.allocate_exact_size(vec2(ruler_w, 300.), Sense::hover());
    if ui.is_rect_visible(chart) {
        let painter = ui.painter().with_clip_rect(chart);
        painter.rect_filled(chart, 3, theme.bg);
        for tick in 0..=ticks {
            let x = ruler_rect.left() + ruler_rect.width() * tick as f32 / ticks as f32;
            painter.vline(x, chart.y_range(), Stroke::new(1., theme.border_subtle));
        }
        let inner = chart.shrink2(vec2(6., 12.));
        for tick in 0..=8 {
            painter.hline(
                inner.x_range(),
                inner.top() + inner.height() * tick as f32 / 8.,
                Stroke::new(
                    1.,
                    if tick == 4 {
                        theme.border_strong
                    } else {
                        theme.border_subtle
                    },
                ),
            );
        }
        paint_binding_curves(&painter, inner, theme, clip_length, curves, curve);
        painter.vline(ph_x, chart.y_range(), Stroke::new(1.5, theme.sem_prefab));
    }
    ui.add_space(8.0);

    let mut edit = None;
    let mut remove_idx: Option<usize> = None;

    egui::Grid::new(("anim_keys_grid", revision, state.animation_selected_curve))
        .num_columns(4)
        .striped(true)
        .spacing([12.0, 6.0])
        .show(ui, |ui| {
            ui.label(RichText::new("#").size(10.5).color(theme.text_3));
            ui.label(RichText::new("Time (s)").size(10.5).color(theme.text_3));
            ui.label(RichText::new("Value").size(10.5).color(theme.text_3));
            ui.label("");
            ui.end_row();

            for (k_idx, &(mut t, mut v)) in curve.keys.iter().enumerate() {
                ui.label(
                    RichText::new(format!("{k_idx}"))
                        .size(10.5)
                        .monospace()
                        .color(theme.text_3),
                );
                let time_changed = edit_key_number(ui, &mut t, true);
                let value_changed = edit_key_number(ui, &mut v, false);
                if time_changed || value_changed {
                    edit = Some(KeyEdit::Update(k_idx, t, v));
                }
                if ui.small_button("x").clicked() {
                    remove_idx = Some(k_idx);
                }
                ui.end_row();
            }
        });

    if let Some(ri) = remove_idx
        && curve.keys.len() > 1
    {
        edit = Some(KeyEdit::Remove(ri));
    }

    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.label(RichText::new("t:").size(10.5).color(theme.text_3));
        ui.add(
            egui::DragValue::new(new_key_t)
                .range(0.0..=3600.0)
                .speed(0.05)
                .max_decimals(2),
        );
        ui.label(RichText::new("v:").size(10.5).color(theme.text_3));
        ui.add(egui::DragValue::new(new_key_v).speed(0.1).max_decimals(2));
        if ui.small_button("+ Add Key").clicked() {
            edit = Some(KeyEdit::Add(*new_key_t, *new_key_v));
        }
    });

    edit.map(|edit| {
        (
            state.animation_selected_curve,
            edit,
            "Edit Animation Keyframes",
        )
    })
}
