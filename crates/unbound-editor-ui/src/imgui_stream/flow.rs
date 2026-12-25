//! Flow-layout container traversal for `GuiCmd` streams (groups, toolbars, splits,
//! popups, scroll areas, disabled scopes, and foldouts).

use super::{CustomGuiTextureKey, GuiCmd, GuiEvent, canvas, leaf};
use crate::{
    theme::{LABEL_FONT, Theme},
    widgets::{self, IconKind},
};
use egui::{CornerRadius, RichText, Sense, Stroke, Ui};
use serde_json::Value;
use std::collections::HashMap;

#[allow(clippy::too_many_arguments)]
pub(super) fn render_slice(
    ui: &mut Ui,
    theme: &Theme,
    id_prefix: &str,
    cmds: &[GuiCmd],
    idx: &mut usize,
    stop_kind: Option<&str>,
    foldouts: &mut HashMap<String, bool>,
    textures: &HashMap<CustomGuiTextureKey, egui::TextureId>,
    events: &mut Vec<GuiEvent>,
) {
    while *idx < cmds.len() {
        let cmd = &cmds[*idx];
        if let Some(stop) = stop_kind
            && cmd.kind == stop
        {
            *idx += 1;
            return;
        }
        *idx += 1;

        match cmd.kind.as_str() {
            "horizontal_begin" => {
                ui.horizontal(|ui| {
                    render_slice(
                        ui,
                        theme,
                        id_prefix,
                        cmds,
                        idx,
                        Some("horizontal_end"),
                        foldouts,
                        textures,
                        events,
                    );
                });
            }
            "toolbar_begin" => {
                egui::Frame::NONE
                    .fill(theme.panel_alt)
                    .stroke(Stroke::new(1.0, theme.border))
                    .corner_radius(CornerRadius::same(4))
                    .inner_margin(egui::Margin::symmetric(6, 3))
                    .show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            render_slice(
                                ui,
                                theme,
                                id_prefix,
                                cmds,
                                idx,
                                Some("toolbar_end"),
                                foldouts,
                                textures,
                                events,
                            );
                        });
                    });
            }
            "popup_card_begin" => {
                egui::Frame::NONE
                    .fill(theme.panel_alt)
                    .stroke(Stroke::new(1.0, theme.border))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(egui::Margin::same(8))
                    .show(ui, |ui| {
                        if !cmd.label.is_empty() {
                            ui.label(
                                RichText::new(&cmd.label)
                                    .size(LABEL_FONT)
                                    .strong()
                                    .color(theme.text),
                            );
                            ui.separator();
                        }
                        render_slice(
                            ui,
                            theme,
                            id_prefix,
                            cmds,
                            idx,
                            Some("popup_card_end"),
                            foldouts,
                            textures,
                            events,
                        );
                    });
            }
            "split_begin" => {
                let vertical = cmd.value.as_bool().unwrap_or(true);
                let start = *idx;
                let end = find_matching_end(cmds, start, "split_begin", "split_end");
                let mut pane_ranges: Vec<(usize, usize)> = Vec::new();
                let mut cur = start;
                let mut depth = 0usize;
                for i in start..end {
                    match cmds[i].kind.as_str() {
                        "split_begin" => depth += 1,
                        "split_end" => depth = depth.saturating_sub(1),
                        "split_pane" if depth == 0 => {
                            pane_ranges.push((cur, i));
                            cur = i + 1;
                        }
                        _ => {}
                    }
                }
                pane_ranges.push((cur, end));
                if vertical || pane_ranges.len() <= 1 {
                    for (pi, (p_start, p_end)) in pane_ranges.iter().enumerate() {
                        if pi > 0 {
                            ui.separator();
                        }
                        let mut sub_idx = *p_start;
                        render_slice(
                            ui,
                            theme,
                            id_prefix,
                            &cmds[..*p_end],
                            &mut sub_idx,
                            None,
                            foldouts,
                            textures,
                            events,
                        );
                    }
                } else {
                    let count = pane_ranges.len();
                    ui.columns(count, |cols| {
                        for (pi, (p_start, p_end)) in pane_ranges.iter().enumerate() {
                            let mut sub_idx = *p_start;
                            render_slice(
                                &mut cols[pi],
                                theme,
                                id_prefix,
                                &cmds[..*p_end],
                                &mut sub_idx,
                                None,
                                foldouts,
                                textures,
                                events,
                            );
                        }
                    });
                }
                *idx = if end < cmds.len() && cmds[end].kind == "split_end" {
                    end + 1
                } else {
                    end
                };
            }
            "canvas_begin" => {
                canvas::render_canvas(
                    ui, theme, id_prefix, cmd, cmds, idx, foldouts, textures, events,
                );
            }
            "box_begin" => {
                egui::Frame::NONE
                    .fill(theme.panel_alt)
                    .stroke(Stroke::new(1.0, theme.border))
                    .corner_radius(CornerRadius::same(4))
                    .inner_margin(egui::Margin::symmetric(6, 5))
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width().max(64.0));
                        render_slice(
                            ui,
                            theme,
                            id_prefix,
                            cmds,
                            idx,
                            Some("box_end"),
                            foldouts,
                            textures,
                            events,
                        );
                    });
            }
            "vertical_begin" => {
                ui.vertical(|ui| {
                    render_slice(
                        ui,
                        theme,
                        id_prefix,
                        cmds,
                        idx,
                        Some("vertical_end"),
                        foldouts,
                        textures,
                        events,
                    );
                });
            }
            "scroll_begin" => {
                let scroll_id = format!("{id_prefix}::scroll::{}", cmd.id);
                let max_h = cmd
                    .rect
                    .map(|r| r[3])
                    .filter(|h| h.is_finite())
                    .map(|h| h.clamp(80.0, 640.0))
                    .unwrap_or(260.0);
                egui::ScrollArea::vertical()
                    .id_salt(scroll_id)
                    .max_height(max_h)
                    .show(ui, |ui| {
                        render_slice(
                            ui,
                            theme,
                            id_prefix,
                            cmds,
                            idx,
                            Some("scroll_end"),
                            foldouts,
                            textures,
                            events,
                        );
                    });
            }
            "disabled_begin" => {
                let disabled = cmd.value.as_bool().unwrap_or(true);
                ui.add_enabled_ui(!disabled, |ui| {
                    render_slice(
                        ui,
                        theme,
                        id_prefix,
                        cmds,
                        idx,
                        Some("disabled_end"),
                        foldouts,
                        textures,
                        events,
                    );
                });
            }
            "foldout_begin" => {
                let key = format!("{id_prefix}::{}", cmd.id);
                let mut open = *foldouts
                    .entry(key.clone())
                    .or_insert_with(|| cmd.value.as_bool().unwrap_or(true));
                let header = ui.horizontal(|ui| {
                    let ico = if open {
                        IconKind::ChevronDown
                    } else {
                        IconKind::ChevronRight
                    };
                    widgets::icon_widget(ui, 12.0, ico, theme.text_3);
                    ui.add(
                        egui::Label::new(
                            RichText::new(&cmd.label)
                                .size(LABEL_FONT)
                                .strong()
                                .color(theme.text),
                        )
                        .sense(Sense::click()),
                    )
                });
                if header.inner.clicked() {
                    open = !open;
                    foldouts.insert(key, open);
                    events.push(GuiEvent {
                        control_id: cmd.id.clone(),
                        kind: "change".into(),
                        value: Value::Bool(open),
                    });
                }
                if open {
                    ui.indent(&cmd.id, |ui| {
                        render_slice(
                            ui,
                            theme,
                            id_prefix,
                            cmds,
                            idx,
                            Some("foldout_end"),
                            foldouts,
                            textures,
                            events,
                        );
                    });
                } else {
                    skip_until(cmds, idx, "foldout_begin", "foldout_end");
                }
            }
            "horizontal_end" | "vertical_end" | "box_end" | "scroll_end" | "disabled_end"
            | "foldout_end" | "toolbar_end" | "popup_card_end" | "split_pane" | "split_end"
            | "canvas_end" | "clip_begin" | "clip_end" => {}
            _ => {
                let row = ui.push_id((&cmd.id, *idx), |ui| {
                    if !cmd.enabled {
                        ui.disable();
                    }
                    leaf::render_leaf(ui, theme, id_prefix, cmd, textures, events);
                });
                if !cmd.tooltip.is_empty() {
                    row.response.on_hover_text(&cmd.tooltip);
                }
            }
        }
    }
}

pub(super) fn find_matching_end(
    cmds: &[GuiCmd],
    start: usize,
    open_kind: &str,
    close_kind: &str,
) -> usize {
    let mut depth = 1usize;
    let mut i = start;
    while i < cmds.len() {
        let k = cmds[i].kind.as_str();
        if k == open_kind {
            depth += 1;
        } else if k == close_kind {
            depth -= 1;
            if depth == 0 {
                return i;
            }
        }
        i += 1;
    }
    cmds.len()
}

fn skip_until(cmds: &[GuiCmd], idx: &mut usize, open_kind: &str, close_kind: &str) {
    let mut depth = 1usize;
    while *idx < cmds.len() && depth > 0 {
        let k = cmds[*idx].kind.as_str();
        *idx += 1;
        if k == open_kind {
            depth += 1;
        } else if k == close_kind {
            depth -= 1;
        }
    }
}
