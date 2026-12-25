//! Positioned canvas & UI Toolkit root renderer: surface backdrop, clip stack,
//! non-interactive drawing primitives, display widgets, and nested IMGUI substreams.

use super::{
    CustomGuiTextureKey, GuiCmd, GuiEvent, canvas_controls, canvas_fields, flow,
    paint::{
        align_galley_in_rect, corner_radii_to_egui, effective_font_size, finite_rect, json_to_rgba,
        normalize_ui_glyphs, paint_borders, paint_positioned_field_label, paint_texture_in_rect,
        rgba_f32_to_color32, text_anchor_in_rect,
    },
    uitk_events,
};
use crate::theme::{LABEL_FONT, Theme};
use egui::{Color32, CornerRadius, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2};
use serde_json::Value;
use std::collections::HashMap;

pub(super) struct CanvasFrameState {
    pub(super) widget_consumed_pointer: bool,
    pub(super) text_widget_focused: bool,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn render_canvas(
    ui: &mut Ui,
    theme: &Theme,
    id_prefix: &str,
    begin_cmd: &GuiCmd,
    cmds: &[GuiCmd],
    idx: &mut usize,
    foldouts: &mut HashMap<String, bool>,
    textures: &HashMap<CustomGuiTextureKey, egui::TextureId>,
    events: &mut Vec<GuiEvent>,
) {
    let is_uitk_root = begin_cmd.id == "__uitk_root__";
    let is_uitk_inspector = begin_cmd.id == "__uitk_inspector__";
    let is_uitk = is_uitk_root || is_uitk_inspector;
    let avail = ui.available_size();
    let avail_w = if avail.x.is_finite() {
        let min_w = if is_uitk { 120.0 } else { 16.0 };
        avail.x.clamp(min_w, 4096.0)
    } else {
        800.0
    };
    let avail_h = if avail.y.is_finite() {
        let max_h = if is_uitk { 8192.0 } else { 2048.0 };
        avail.y.clamp(24.0, max_h)
    } else {
        320.0
    };
    let req_w = begin_cmd
        .rect
        .map(|r| r[2])
        .filter(|w| w.is_finite() && *w > 16.0)
        .map(|w| w.clamp(16.0, 4096.0))
        .unwrap_or(avail_w);
    let req_h = begin_cmd
        .rect
        .map(|r| r[3])
        .filter(|h| h.is_finite() && *h > 12.0)
        .map(|h| h.clamp(12.0, 8192.0))
        .unwrap_or(avail_h);
    let canvas_size = if is_uitk_root {
        Vec2::new(avail_w.max(req_w), avail_h.max(req_h))
    } else if is_uitk_inspector {
        Vec2::new(avail_w, req_h)
    } else {
        Vec2::new(req_w.min(avail_w), req_h)
    };
    let (canvas_rect, canvas_resp) = ui.allocate_exact_size(
        canvas_size,
        if is_uitk {
            Sense::click_and_drag()
        } else {
            Sense::hover()
        },
    );

    // Subtle canvas surface backdrop. An explicit transparent bg (alpha == 0) marks a promoted
    // mixed-layout IMGUI block that draws its own borders/fills directly over the Inspector card.
    let bg = begin_cmd.color.map(rgba_f32_to_color32);
    let base_painter = ui.painter().with_clip_rect(canvas_rect);
    let outer_radius = if is_uitk {
        CornerRadius::ZERO
    } else {
        CornerRadius::same(4)
    };
    if let Some(bg_col) = bg {
        if bg_col.a() > 0 {
            base_painter.rect_filled(canvas_rect, outer_radius, bg_col);
        }
    } else if !is_uitk_inspector {
        base_painter.rect_filled(canvas_rect, outer_radius, theme.panel);
    }
    let draw_outer_border = !is_uitk && bg.is_none_or(|c| c.a() > 0);
    if draw_outer_border {
        base_painter.rect_stroke(
            canvas_rect,
            outer_radius,
            Stroke::new(1.0, theme.border),
            StrokeKind::Inside,
        );
    }

    let origin = canvas_rect.min;
    let mut clip_stack: Vec<Rect> = vec![canvas_rect];
    let mut state = CanvasFrameState {
        widget_consumed_pointer: false,
        text_widget_focused: false,
    };
    let events_before = events.len();

    while *idx < cmds.len() {
        let cmd = &cmds[*idx];
        *idx += 1;
        if cmd.kind == "canvas_end" {
            break;
        }
        let cmd_idx = *idx;
        let current_clip = *clip_stack.last().unwrap_or(&canvas_rect);
        let painter = ui.painter().with_clip_rect(current_clip);

        match cmd.kind.as_str() {
            "clip_begin" => {
                if let Some(dst) = cmd.rect.and_then(|r| finite_rect(origin, r, 0.0, 0.0)) {
                    clip_stack.push(dst.intersect(current_clip));
                } else {
                    clip_stack.push(current_clip);
                }
            }
            "clip_end" => {
                if clip_stack.len() > 1 {
                    clip_stack.pop();
                }
            }
            "mesh" => {
                if let Some(gmesh) = cmd.mesh.as_ref()
                    && !gmesh.positions.is_empty()
                    && gmesh.indices.len() >= 3
                {
                    let vcount = gmesh.positions.len();
                    let mut emesh = egui::Mesh::default();
                    let mut valid_vert = vec![false; vcount];
                    emesh.vertices.reserve(vcount);
                    for i in 0..vcount {
                        let p = gmesh.positions[i];
                        let ok = p[0].is_finite() && p[1].is_finite();
                        valid_vert[i] = ok;
                        let pos = if ok {
                            origin + Vec2::new(p[0], p[1])
                        } else {
                            origin
                        };
                        let c = gmesh.colors.get(i).copied().unwrap_or([255, 255, 255, 255]);
                        emesh.vertices.push(egui::epaint::Vertex {
                            pos,
                            uv: egui::epaint::WHITE_UV,
                            color: Color32::from_rgba_unmultiplied(c[0], c[1], c[2], c[3]),
                        });
                    }
                    emesh.indices.reserve(gmesh.indices.len());
                    for tri in gmesh.indices.chunks_exact(3) {
                        let (i0, i1, i2) = (tri[0] as usize, tri[1] as usize, tri[2] as usize);
                        if i0 < vcount
                            && i1 < vcount
                            && i2 < vcount
                            && valid_vert[i0]
                            && valid_vert[i1]
                            && valid_vert[i2]
                        {
                            emesh.indices.push(tri[0]);
                            emesh.indices.push(tri[1]);
                            emesh.indices.push(tri[2]);
                        }
                    }
                    if !emesh.indices.is_empty() {
                        painter.add(egui::Shape::mesh(emesh));
                    }
                }
            }
            "texture" => {
                if let (Some(dst), Some(tex)) = (
                    cmd.rect.and_then(|r| finite_rect(origin, r, 0.0, 0.0)),
                    cmd.texture.as_ref(),
                ) && dst.width() > 0.5
                    && dst.height() > 0.5
                    && dst.intersects(current_clip)
                {
                    paint_texture_in_rect(&painter, theme, dst, tex, textures);
                }
            }
            "rect_fill" | "box" => {
                if let Some(dst) = cmd.rect.and_then(|r| finite_rect(origin, r, 0.0, 0.0))
                    && dst.width() > 0.0
                    && dst.height() > 0.0
                    && dst.intersects(current_clip)
                {
                    let radius = corner_radii_to_egui(cmd.corner_radii, is_uitk);
                    if let Some(c) = cmd.color {
                        let fill = rgba_f32_to_color32(c);
                        if fill.a() > 0 {
                            painter.rect_filled(dst, radius, fill);
                        }
                    } else if !is_uitk {
                        painter.rect_filled(dst, radius, theme.panel_alt);
                    }
                    paint_borders(&painter, dst, radius, cmd);
                    if !cmd.text.is_empty() {
                        painter.text(
                            dst.center(),
                            egui::Align2::CENTER_CENTER,
                            &cmd.text,
                            FontId::proportional(effective_font_size(cmd.font_size, LABEL_FONT)),
                            theme.text,
                        );
                    }
                }
            }
            "lines" => {
                let col = cmd.color.map(rgba_f32_to_color32).unwrap_or(Color32::WHITE);
                let thick = if cmd.thickness.is_finite() {
                    cmd.thickness.clamp(0.5, 16.0)
                } else {
                    1.0
                };
                let stroke = Stroke::new(thick, col);
                for pair in cmd.points.chunks_exact(2) {
                    let p0 = origin + Vec2::new(pair[0][0], pair[0][1]);
                    let p1 = origin + Vec2::new(pair[1][0], pair[1][1]);
                    painter.line_segment([p0, p1], stroke);
                }
            }
            "polyline" => {
                if cmd.points.len() >= 2 {
                    let col = cmd.color.map(rgba_f32_to_color32).unwrap_or(Color32::WHITE);
                    let thick = if cmd.thickness.is_finite() {
                        cmd.thickness.clamp(0.5, 16.0)
                    } else {
                        1.0
                    };
                    let stroke = Stroke::new(thick, col);
                    let pts: Vec<Pos2> = cmd
                        .points
                        .iter()
                        .filter(|p| p[0].is_finite() && p[1].is_finite())
                        .map(|p| origin + Vec2::new(p[0], p[1]))
                        .collect();
                    if pts.len() >= 2 {
                        painter.add(egui::Shape::line(pts, stroke));
                    }
                }
            }
            "label" => {
                if let Some(dst) = cmd.rect.and_then(|r| finite_rect(origin, r, 0.0, 0.0)) {
                    let text = if cmd.text.is_empty() {
                        &cmd.label
                    } else {
                        &cmd.text
                    };
                    if !text.is_empty()
                        && dst.width() > 0.5
                        && dst.height() > 0.5
                        && dst.intersects(current_clip)
                    {
                        let col = cmd.color.map(rgba_f32_to_color32).unwrap_or(if cmd.bold {
                            theme.text
                        } else {
                            theme.text_2
                        });
                        if col.a() > 0 {
                            let fsize = effective_font_size(
                                cmd.font_size,
                                if is_uitk { 12.0 } else { 11.0 },
                            );
                            let font = FontId::proportional(fsize);
                            let clip = if cmd.wrap {
                                dst.intersect(current_clip)
                            } else {
                                dst.expand2(Vec2::new(2.0, 1.0)).intersect(current_clip)
                            };
                            let clipped = ui.painter().with_clip_rect(clip);
                            let text_display = normalize_ui_glyphs(text);
                            if cmd.wrap
                                || (dst.width() > 36.0
                                    && dst.height() >= fsize * 2.1
                                    && text_display.len() > 16)
                            {
                                let galley = ui.fonts_mut(|f| {
                                    f.layout(
                                        text_display.into_owned(),
                                        font,
                                        col,
                                        (dst.width() - 4.0).max(16.0),
                                    )
                                });
                                let pos = align_galley_in_rect(dst, galley.size(), cmd.text_align);
                                clipped.galley(pos, galley, col);
                            } else {
                                let (pos, align) = text_anchor_in_rect(dst, cmd.text_align);
                                clipped.text(pos, align, text_display.as_ref(), font, col);
                            }
                        }
                    }
                }
            }
            "button" | "toolbar_button" | "dropdown_button" => {
                canvas_controls::render_canvas_button(
                    ui,
                    &painter,
                    theme,
                    id_prefix,
                    cmd,
                    cmd_idx,
                    origin,
                    current_clip,
                    textures,
                    &mut state,
                    events,
                );
            }
            "toggle" | "toolbar_toggle" => {
                canvas_controls::render_canvas_toggle(
                    ui,
                    &painter,
                    theme,
                    id_prefix,
                    cmd,
                    cmd_idx,
                    origin,
                    current_clip,
                    textures,
                    &mut state,
                    events,
                );
            }
            "foldout" => {
                canvas_controls::render_canvas_foldout(
                    ui,
                    &painter,
                    theme,
                    id_prefix,
                    cmd,
                    cmd_idx,
                    origin,
                    current_clip,
                    &mut state,
                    events,
                );
            }
            "text" | "text_area" | "search_field" => {
                canvas_controls::render_canvas_text(
                    ui,
                    &painter,
                    theme,
                    id_prefix,
                    cmd,
                    cmd_idx,
                    origin,
                    current_clip,
                    &mut state,
                    events,
                );
            }
            "float" | "double" | "int" | "long" => {
                canvas_controls::render_canvas_numeric(
                    ui,
                    &painter,
                    theme,
                    cmd,
                    origin,
                    current_clip,
                    &mut state,
                    events,
                );
            }
            "slider" | "int_slider" => {
                canvas_controls::render_canvas_slider(
                    ui,
                    &painter,
                    theme,
                    id_prefix,
                    cmd,
                    cmd_idx,
                    origin,
                    current_clip,
                    &mut state,
                    events,
                );
            }
            "color" => {
                canvas_fields::render_canvas_color(
                    ui,
                    &painter,
                    theme,
                    cmd,
                    origin,
                    current_clip,
                    &mut state,
                    events,
                );
            }
            "popup" | "enum_popup" | "mask" => {
                canvas_fields::render_canvas_popup_or_mask(
                    ui,
                    &painter,
                    theme,
                    id_prefix,
                    cmd,
                    cmd_idx,
                    origin,
                    current_clip,
                    &mut state,
                    events,
                );
            }
            "object_field" => {
                canvas_fields::render_canvas_object_field(
                    ui,
                    &painter,
                    theme,
                    cmd,
                    origin,
                    current_clip,
                    &mut state,
                    events,
                );
            }
            "curve" => {
                if let Some(dst) = cmd.rect.and_then(|r| finite_rect(origin, r, 36.0, 18.0)) {
                    if dst.intersects(current_clip) {
                        let input_rect = paint_positioned_field_label(
                            &painter,
                            theme,
                            dst,
                            current_clip,
                            &cmd.label,
                            cmd.font_size,
                            cmd.enabled,
                        );
                        painter.rect_filled(input_rect, CornerRadius::same(2), theme.input);
                        painter.rect_stroke(
                            input_rect,
                            CornerRadius::same(2),
                            Stroke::new(1.0, theme.border),
                            StrokeKind::Inside,
                        );
                        if cmd.points.len() >= 2 {
                            let col = cmd
                                .color
                                .map(rgba_f32_to_color32)
                                .unwrap_or(Color32::from_rgb(90, 220, 120));
                            let pts: Vec<Pos2> = cmd
                                .points
                                .iter()
                                .filter(|p| p[0].is_finite() && p[1].is_finite())
                                .map(|p| {
                                    Pos2::new(
                                        input_rect.min.x
                                            + p[0].clamp(0.0, 1.0) * input_rect.width(),
                                        input_rect.max.y
                                            - p[1].clamp(0.0, 1.0) * input_rect.height(),
                                    )
                                })
                                .collect();
                            if pts.len() >= 2 {
                                painter.add(egui::Shape::line(pts, Stroke::new(1.5, col)));
                            }
                        }
                    }
                }
            }
            "gradient" => {
                if let Some(dst) = cmd.rect.and_then(|r| finite_rect(origin, r, 36.0, 18.0)) {
                    if dst.intersects(current_clip) {
                        let input_rect = paint_positioned_field_label(
                            &painter,
                            theme,
                            dst,
                            current_clip,
                            &cmd.label,
                            cmd.font_size,
                            cmd.enabled,
                        );
                        let inner = input_rect.shrink(1.0);
                        if let Some(stops) = cmd.value.as_array()
                            && stops.len() >= 2
                        {
                            let mut mesh = egui::Mesh::default();
                            for (si, stop) in stops.iter().enumerate() {
                                let t = stop
                                    .get("t")
                                    .and_then(Value::as_f64)
                                    .filter(|v| v.is_finite())
                                    .unwrap_or(0.0)
                                    .clamp(0.0, 1.0) as f32;
                                let x = inner.min.x + t * inner.width();
                                let col = rgba_f32_to_color32(json_to_rgba(stop));
                                mesh.vertices.push(egui::epaint::Vertex {
                                    pos: Pos2::new(x, inner.min.y),
                                    uv: egui::epaint::WHITE_UV,
                                    color: col,
                                });
                                mesh.vertices.push(egui::epaint::Vertex {
                                    pos: Pos2::new(x, inner.max.y),
                                    uv: egui::epaint::WHITE_UV,
                                    color: col,
                                });
                                if si > 0 {
                                    let b = ((si - 1) * 2) as u32;
                                    mesh.indices.extend_from_slice(&[
                                        b,
                                        b + 2,
                                        b + 1,
                                        b + 1,
                                        b + 2,
                                        b + 3,
                                    ]);
                                }
                            }
                            painter.add(egui::Shape::mesh(mesh));
                        } else {
                            painter.rect_filled(inner, CornerRadius::same(2), theme.input);
                        }
                        painter.rect_stroke(
                            input_rect,
                            CornerRadius::same(2),
                            Stroke::new(1.0, theme.border),
                            StrokeKind::Inside,
                        );
                    }
                }
            }
            "progress_bar" => {
                if let Some(dst) = cmd.rect.and_then(|r| finite_rect(origin, r, 32.0, 14.0)) {
                    if dst.intersects(current_clip) {
                        let frac = cmd
                            .value
                            .as_f64()
                            .filter(|v| v.is_finite())
                            .unwrap_or(0.0)
                            .clamp(0.0, 1.0) as f32;
                        painter.rect_filled(dst, CornerRadius::same(3), theme.input);
                        if frac > 0.0 {
                            let fill_rect = Rect::from_min_size(
                                dst.min,
                                Vec2::new(dst.width() * frac, dst.height()),
                            );
                            let fill_col = cmd
                                .color
                                .map(rgba_f32_to_color32)
                                .unwrap_or(theme.selected_strong);
                            painter.rect_filled(fill_rect, CornerRadius::same(3), fill_col);
                        }
                        painter.rect_stroke(
                            dst,
                            CornerRadius::same(3),
                            Stroke::new(1.0, theme.border),
                            StrokeKind::Inside,
                        );
                        if !cmd.text.is_empty() {
                            painter.text(
                                dst.center(),
                                egui::Align2::CENTER_CENTER,
                                &cmd.text,
                                FontId::proportional(effective_font_size(cmd.font_size, 11.0)),
                                theme.text,
                            );
                        }
                    }
                }
            }
            "help_box" => {
                if let Some(dst) = cmd.rect.and_then(|r| finite_rect(origin, r, 32.0, 20.0)) {
                    if dst.intersects(current_clip) {
                        let (bg_col, border_col, icon_col, glyph) =
                            match cmd.message_type.as_deref().unwrap_or("info") {
                                "warning" => (
                                    Color32::from_rgba_unmultiplied(120, 92, 22, 68),
                                    theme.sem_warn,
                                    theme.sem_warn,
                                    "!",
                                ),
                                "error" => (
                                    Color32::from_rgba_unmultiplied(140, 38, 38, 80),
                                    theme.sem_err,
                                    theme.sem_err,
                                    "x",
                                ),
                                _ => (
                                    Color32::from_rgba_unmultiplied(70, 90, 120, 56),
                                    theme.border,
                                    theme.text_2,
                                    "i",
                                ),
                            };
                        painter.rect_filled(dst, CornerRadius::same(3), bg_col);
                        painter.rect_stroke(
                            dst,
                            CornerRadius::same(3),
                            Stroke::new(1.0, border_col),
                            StrokeKind::Inside,
                        );
                        let badge = Pos2::new(dst.min.x + 12.0, dst.center().y);
                        painter.circle_stroke(badge, 6.5, Stroke::new(1.2, icon_col));
                        painter.text(
                            badge,
                            egui::Align2::CENTER_CENTER,
                            glyph,
                            FontId::proportional(9.5),
                            icon_col,
                        );
                        let text_rect = Rect::from_min_max(
                            Pos2::new(dst.min.x + 24.0, dst.min.y + 3.0),
                            Pos2::new((dst.max.x - 5.0).max(dst.min.x + 28.0), dst.max.y - 3.0),
                        );
                        let clipped = ui
                            .painter()
                            .with_clip_rect(text_rect.intersect(current_clip));
                        let galley = ui.fonts_mut(|f| {
                            f.layout(
                                cmd.text.clone(),
                                FontId::proportional(effective_font_size(cmd.font_size, 11.0)),
                                theme.text,
                                text_rect.width().max(24.0),
                            )
                        });
                        clipped.galley(text_rect.min, galley, theme.text);
                    }
                }
            }
            "min_max_slider" => {
                canvas_fields::render_canvas_min_max_slider(
                    ui,
                    &painter,
                    theme,
                    id_prefix,
                    cmd,
                    cmd_idx,
                    origin,
                    current_clip,
                    &mut state,
                    events,
                );
            }
            "vector2" | "vector3" | "vector4" => {
                canvas_fields::render_canvas_vector(
                    ui,
                    &painter,
                    theme,
                    cmd,
                    origin,
                    current_clip,
                    &mut state,
                    events,
                );
            }
            "imgui_substream_begin" => {
                let end_idx = flow::find_matching_end(
                    cmds,
                    *idx,
                    "imgui_substream_begin",
                    "imgui_substream_end",
                );
                if let Some(dst) = cmd.rect.and_then(|r| finite_rect(origin, r, 16.0, 16.0)) {
                    let clipped_dst = dst.intersect(current_clip);
                    if dst.intersects(current_clip) {
                        if ui.rect_contains_pointer(clipped_dst) {
                            state.widget_consumed_pointer = true;
                        }
                        let mut child = ui.new_child(
                            egui::UiBuilder::new()
                                .max_rect(dst)
                                .layout(egui::Layout::top_down(egui::Align::LEFT)),
                        );
                        child.set_clip_rect(clipped_dst);
                        let mut sub_idx = *idx;
                        flow::render_slice(
                            &mut child,
                            theme,
                            id_prefix,
                            &cmds[..end_idx],
                            &mut sub_idx,
                            None,
                            foldouts,
                            textures,
                            events,
                        );
                    }
                }
                *idx = if end_idx < cmds.len() && cmds[end_idx].kind == "imgui_substream_end" {
                    end_idx + 1
                } else {
                    end_idx
                };
            }
            _ => {}
        }
    }

    // Forward real UI Toolkit pointer, wheel, drag, keyboard, and context-menu events into IPanel.
    if is_uitk {
        let suppress_pointer_buttons =
            state.widget_consumed_pointer || events.len() != events_before;
        uitk_events::collect_uitk_panel_events(
            ui,
            &canvas_resp,
            canvas_rect,
            origin,
            suppress_pointer_buttons,
            state.text_widget_focused,
            !is_uitk_inspector,
            events,
        );
    }
}
