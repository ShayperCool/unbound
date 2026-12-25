//! Shared painting, geometry, typography, texture, slider, and value-conversion helpers
//! for the IMGUI + UI Toolkit command stream renderer.

use super::{CustomGuiTextureKey, GuiCmd, GuiTextureRef};
use crate::theme::Theme;
use egui::{Color32, CornerRadius, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2};
use serde_json::Value;
use std::collections::HashMap;

pub(super) fn finite_rect(origin: Pos2, r: [f32; 4], min_w: f32, min_h: f32) -> Option<Rect> {
    if !r.iter().all(|v| v.is_finite()) {
        return None;
    }
    Some(Rect::from_min_size(
        origin + Vec2::new(r[0], r[1]),
        Vec2::new(r[2].max(min_w), r[3].max(min_h)),
    ))
}

pub(super) fn corner_radii_to_egui(radii: [f32; 4], zero_default: bool) -> CornerRadius {
    let any = radii.iter().any(|r| r.is_finite() && *r > 0.25);
    if !any {
        return if zero_default {
            CornerRadius::ZERO
        } else {
            CornerRadius::same(2)
        };
    }
    CornerRadius {
        nw: radii[0].clamp(0.0, 255.0).round() as u8,
        ne: radii[1].clamp(0.0, 255.0).round() as u8,
        se: radii[2].clamp(0.0, 255.0).round() as u8,
        sw: radii[3].clamp(0.0, 255.0).round() as u8,
    }
}

pub(super) fn effective_font_size(fs: f32, fallback: f32) -> f32 {
    if fs.is_finite() && fs >= 6.0 {
        fs.clamp(6.0, 72.0)
    } else {
        fallback
    }
}

pub(super) fn brighten_color32(c: Color32, delta: u8) -> Color32 {
    let a = c.a();
    Color32::from_rgba_premultiplied(
        c.r().saturating_add(delta).min(a),
        c.g().saturating_add(delta).min(a),
        c.b().saturating_add(delta).min(a),
        a,
    )
}

pub(super) fn paint_borders(
    painter: &egui::Painter,
    dst: Rect,
    radius: CornerRadius,
    cmd: &GuiCmd,
) {
    if let (Some(bw), Some(bc)) = (cmd.border_widths, cmd.border_colors) {
        let uniform_w = (bw[0] - bw[1]).abs() < 0.01
            && (bw[0] - bw[2]).abs() < 0.01
            && (bw[0] - bw[3]).abs() < 0.01;
        let uniform_c = bc[0] == bc[1] && bc[0] == bc[2] && bc[0] == bc[3];
        if uniform_w && uniform_c {
            let w = bw[0];
            let col = rgba_f32_to_color32(bc[0]);
            if w.is_finite() && w > 0.0 && col.a() > 0 {
                painter.rect_stroke(
                    dst,
                    radius,
                    Stroke::new(w.clamp(0.5, 12.0), col),
                    StrokeKind::Inside,
                );
            }
            return;
        }
        // Per-side borders: [top, right, bottom, left]
        let sides = [
            (
                bw[0],
                bc[0],
                Rect::from_min_size(
                    dst.min,
                    Vec2::new(dst.width(), bw[0].clamp(0.0, dst.height())),
                ),
            ),
            (
                bw[1],
                bc[1],
                Rect::from_min_size(
                    Pos2::new((dst.max.x - bw[1]).max(dst.min.x), dst.min.y),
                    Vec2::new(bw[1].clamp(0.0, dst.width()), dst.height()),
                ),
            ),
            (
                bw[2],
                bc[2],
                Rect::from_min_size(
                    Pos2::new(dst.min.x, (dst.max.y - bw[2]).max(dst.min.y)),
                    Vec2::new(dst.width(), bw[2].clamp(0.0, dst.height())),
                ),
            ),
            (
                bw[3],
                bc[3],
                Rect::from_min_size(
                    dst.min,
                    Vec2::new(bw[3].clamp(0.0, dst.width()), dst.height()),
                ),
            ),
        ];
        for (w, c, rect) in sides {
            let col = rgba_f32_to_color32(c);
            if w.is_finite() && w > 0.0 && col.a() > 0 && rect.width() > 0.0 && rect.height() > 0.0
            {
                painter.rect_filled(rect, CornerRadius::ZERO, col);
            }
        }
        return;
    }
    if let Some(sc) = cmd.stroke_color {
        let stroke_c = rgba_f32_to_color32(sc);
        if stroke_c.a() > 0 && cmd.thickness.is_finite() && cmd.thickness > 0.0 {
            painter.rect_stroke(
                dst,
                radius,
                Stroke::new(cmd.thickness.clamp(0.5, 12.0), stroke_c),
                StrokeKind::Inside,
            );
        }
    }
}

pub(super) fn normalize_ui_glyphs(s: &str) -> std::borrow::Cow<'_, str> {
    if s.is_ascii()
        || !s.chars().any(|c| {
            matches!(
                c,
                '\u{2715}' | '\u{2716}' | '\u{2717}' | '\u{2718}' | '\u{2A2F}'
            )
        })
    {
        return std::borrow::Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\u{2715}' | '\u{2716}' | '\u{2717}' | '\u{2718}' | '\u{2A2F}' => out.push('×'),
            _ => out.push(c),
        }
    }
    std::borrow::Cow::Owned(out)
}

pub(super) fn text_anchor_in_rect(dst: Rect, text_align: u8) -> (Pos2, egui::Align2) {
    let pad = 2.0f32.min(dst.width() * 0.1);
    match text_align {
        0 => (
            Pos2::new(dst.min.x + pad, dst.min.y + 1.0),
            egui::Align2::LEFT_TOP,
        ),
        1 => (
            Pos2::new(dst.center().x, dst.min.y + 1.0),
            egui::Align2::CENTER_TOP,
        ),
        2 => (
            Pos2::new(dst.max.x - pad, dst.min.y + 1.0),
            egui::Align2::RIGHT_TOP,
        ),
        4 => (dst.center(), egui::Align2::CENTER_CENTER),
        5 => (
            Pos2::new(dst.max.x - pad, dst.center().y),
            egui::Align2::RIGHT_CENTER,
        ),
        6 => (
            Pos2::new(dst.min.x + pad, dst.max.y - 1.0),
            egui::Align2::LEFT_BOTTOM,
        ),
        7 => (
            Pos2::new(dst.center().x, dst.max.y - 1.0),
            egui::Align2::CENTER_BOTTOM,
        ),
        8 => (
            Pos2::new(dst.max.x - pad, dst.max.y - 1.0),
            egui::Align2::RIGHT_BOTTOM,
        ),
        _ => (
            Pos2::new(dst.min.x + pad, dst.center().y),
            egui::Align2::LEFT_CENTER,
        ),
    }
}

pub(super) fn align_galley_in_rect(dst: Rect, size: Vec2, text_align: u8) -> Pos2 {
    let pad = 2.0;
    let x = match text_align % 3 {
        1 => dst.center().x - size.x * 0.5,
        2 => dst.max.x - pad - size.x,
        _ => dst.min.x + pad,
    };
    let y = match text_align / 3 {
        1 => dst.center().y - size.y * 0.5,
        2 => dst.max.y - 1.0 - size.y,
        _ => dst.min.y + 1.0,
    };
    Pos2::new(x.max(dst.min.x), y.max(dst.min.y))
}

pub(super) fn paint_positioned_field_label(
    painter: &egui::Painter,
    theme: &Theme,
    dst: Rect,
    current_clip: Rect,
    label: &str,
    font_size: f32,
    enabled: bool,
) -> Rect {
    if label.is_empty() || dst.width() < 48.0 {
        return dst;
    }
    let label_w = if dst.width() < 120.0 {
        (dst.width() * 0.36).clamp(24.0, 52.0)
    } else {
        (dst.width() * 0.42).clamp(52.0, 180.0)
    };
    let label_rect = Rect::from_min_size(dst.min, Vec2::new(label_w - 4.0, dst.height()));
    let clipped = painter.with_clip_rect(label_rect.intersect(current_clip));
    clipped.text(
        Pos2::new(label_rect.min.x + 2.0, dst.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        FontId::proportional(effective_font_size(font_size, 11.5)),
        if enabled { theme.text } else { theme.text_3 },
    );
    Rect::from_min_max(Pos2::new(dst.min.x + label_w, dst.min.y), dst.max)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn paint_min_max_slider_in_rect(
    ui: &mut Ui,
    painter: &egui::Painter,
    theme: &Theme,
    id_prefix: &str,
    cmd_id: &str,
    idx: usize,
    rect: Rect,
    clip: Rect,
    enabled: bool,
    lo_val: &mut f32,
    hi_val: &mut f32,
    min_lim: f32,
    max_lim: f32,
) -> bool {
    let min_lim = if min_lim.is_finite() { min_lim } else { 0.0 };
    let max_lim = if max_lim.is_finite() && max_lim > min_lim + 1e-4 {
        max_lim
    } else {
        min_lim + 1.0
    };
    let span = (max_lim - min_lim).max(1e-4);
    if !span.is_finite() {
        return false;
    }
    if !lo_val.is_finite() {
        *lo_val = min_lim;
    }
    if !hi_val.is_finite() {
        *hi_val = max_lim;
    }
    *lo_val = lo_val.clamp(min_lim, max_lim);
    *hi_val = hi_val.clamp(*lo_val, max_lim);
    let t0 = ((*lo_val - min_lim) / span).clamp(0.0, 1.0);
    let t1 = ((*hi_val - min_lim) / span).clamp(t0, 1.0);
    let track_h = 4.0;
    let track_rect = Rect::from_min_size(
        Pos2::new(rect.min.x + 4.0, rect.center().y - track_h * 0.5),
        Vec2::new((rect.width() - 8.0).max(8.0), track_h),
    );
    painter.rect_filled(track_rect, CornerRadius::same(2), theme.input);
    painter.rect_stroke(
        track_rect,
        CornerRadius::same(2),
        Stroke::new(1.0, theme.border),
        StrokeKind::Inside,
    );
    let x0 = track_rect.min.x + t0 * track_rect.width();
    let x1 = track_rect.min.x + t1 * track_rect.width();
    let fill_rect = Rect::from_min_max(
        Pos2::new(x0, rect.center().y - 4.0),
        Pos2::new(x1.max(x0 + 6.0), rect.center().y + 4.0),
    );
    let fill_col = if enabled {
        theme.selected_strong
    } else {
        theme.text_3
    };
    painter.rect_filled(fill_rect, CornerRadius::same(3), fill_col);
    painter.circle_filled(Pos2::new(x0, rect.center().y), 4.5, theme.text);
    painter.circle_filled(Pos2::new(x1, rect.center().y), 4.5, theme.text);

    let id = ui.make_persistent_id((id_prefix, "minmax", cmd_id, idx));
    let resp = ui.interact(
        rect.intersect(clip),
        id,
        if enabled {
            Sense::click_and_drag()
        } else {
            Sense::hover()
        },
    );
    if !resp.dragged() {
        ui.ctx().data_mut(|d| d.remove::<u8>(id));
    }
    if enabled
        && (resp.dragged() || resp.clicked())
        && let Some(pos) = resp.interact_pointer_pos()
    {
        let t = ((pos.x - track_rect.min.x) / track_rect.width().max(1.0)).clamp(0.0, 1.0);
        let v = (min_lim + t * span).clamp(min_lim, max_lim);
        let thumb: u8 = if resp.dragged()
            && let Some(active) = ui.ctx().data(|d| d.get_temp::<u8>(id))
        {
            active
        } else {
            let picked = if (*hi_val - *lo_val).abs() <= 1e-6 {
                if v > *hi_val { 1 } else { 0 }
            } else if (v - *lo_val).abs() <= (v - *hi_val).abs() {
                0
            } else {
                1
            };
            if resp.dragged() {
                ui.ctx().data_mut(|d| d.insert_temp(id, picked));
            }
            picked
        };
        if thumb == 0 {
            *lo_val = v.min(*hi_val);
        } else {
            *hi_val = v.max(*lo_val);
        }
        return true;
    }
    false
}

pub(super) fn paint_texture_in_rect(
    painter: &egui::Painter,
    theme: &Theme,
    dst: Rect,
    tex: &GuiTextureRef,
    textures: &HashMap<CustomGuiTextureKey, egui::TextureId>,
) {
    let uv = Rect::from_min_max(
        Pos2::new(tex.uv[0], tex.uv[1]),
        Pos2::new(tex.uv[2], tex.uv[3]),
    );
    let tint = rgba_f32_to_color32(tex.tint);
    if let Some(&egui_id) = textures.get(&tex.key()) {
        painter.image(egui_id, dst, uv, tint);
    } else if let Some(&egui_id) = textures.get(&(tex.handle, 0, tex.mip_level)) {
        painter.image(egui_id, dst, uv, tint);
    } else {
        // Subtle placeholder while the GPU blit completes on the next frame (never magenta).
        painter.rect_filled(dst, CornerRadius::same(2), theme.panel_alt);
        painter.rect_stroke(
            dst,
            CornerRadius::same(2),
            Stroke::new(1.0, theme.border),
            StrokeKind::Inside,
        );
    }
}

pub(super) fn rgba_f32_to_color32(c: [f32; 4]) -> Color32 {
    Color32::from_rgba_unmultiplied(
        (c[0].clamp(0.0, 1.0) * 255.0).round() as u8,
        (c[1].clamp(0.0, 1.0) * 255.0).round() as u8,
        (c[2].clamp(0.0, 1.0) * 255.0).round() as u8,
        (c[3].clamp(0.0, 1.0) * 255.0).round() as u8,
    )
}

pub(super) fn json_to_vec2(v: &Value) -> [f32; 2] {
    [
        v.get("x").and_then(|x| x.as_f64()).unwrap_or(0.0) as f32,
        v.get("y").and_then(|y| y.as_f64()).unwrap_or(0.0) as f32,
    ]
}

pub(super) fn json_to_vec3(v: &Value) -> [f32; 3] {
    [
        v.get("x").and_then(|x| x.as_f64()).unwrap_or(0.0) as f32,
        v.get("y").and_then(|y| y.as_f64()).unwrap_or(0.0) as f32,
        v.get("z").and_then(|z| z.as_f64()).unwrap_or(0.0) as f32,
    ]
}

pub(super) fn json_to_vec4(v: &Value) -> [f32; 4] {
    [
        v.get("x").and_then(|x| x.as_f64()).unwrap_or(0.0) as f32,
        v.get("y").and_then(|y| y.as_f64()).unwrap_or(0.0) as f32,
        v.get("z").and_then(|z| z.as_f64()).unwrap_or(0.0) as f32,
        v.get("w").and_then(|w| w.as_f64()).unwrap_or(0.0) as f32,
    ]
}

pub(super) fn json_to_rgba(v: &Value) -> [f32; 4] {
    [
        v.get("r").and_then(|x| x.as_f64()).unwrap_or(1.0) as f32,
        v.get("g").and_then(|x| x.as_f64()).unwrap_or(1.0) as f32,
        v.get("b").and_then(|x| x.as_f64()).unwrap_or(1.0) as f32,
        v.get("a").and_then(|x| x.as_f64()).unwrap_or(1.0) as f32,
    ]
}
