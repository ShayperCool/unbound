//! Unity-style Console panel with Clear/Collapse/Clear-on-Play/Error-Pause controls,
//! live semantic severity count pills, real Collapse grouping with count badges,
//! virtualized scrollable log list, and a resizable selectable monospace stack trace detail pane.

use crate::{
    bridge::EditorBridge,
    state::EditorState,
    theme::Theme,
    widgets::{self, IconKind},
};
use egui::{Align2, Color32, CornerRadius, FontId, Margin, Rect, Sense, Stroke, Ui, pos2, vec2};
use std::collections::HashMap;
use unbound_mcp::{ConsoleEntry, ConsoleLevel};

const LOG_ROW_H: f32 = 24.0;

struct DisplayLogRow<'a> {
    entry: &'a ConsoleEntry,
    count: usize,
}

pub fn show(ui: &mut Ui, state: &mut EditorState, bridge: &EditorBridge) {
    let theme = state.theme.clone();

    // 1. Top subbar: Clear, Collapse, Clear on Play, Error Pause, Search, right-aligned semantic count pills.
    egui::Panel::top(ui.scope_id().with("console_subbar"))
        .exact_size(28.0)
        .frame(
            egui::Frame::NONE
                .fill(theme.chrome)
                .stroke(Stroke::new(1.0, theme.border))
                .inner_margin(Margin::symmetric(6, 3)),
        )
        .show(ui, |ui| {
            let subbar_w = ui.available_width().max(1.0);
            ui.set_max_width(subbar_w);
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;

                if subbar_toggle_btn(ui, &theme, false, "Clear")
                    .on_hover_text("Clear Console")
                    .clicked()
                {
                    let _ = bridge.shared().console_clear();
                    state.console_entries.clear();
                    state.console_selected_seq = None;
                    state.console_counts = bridge.shared().console_counts();
                }

                if subbar_toggle_btn(ui, &theme, state.console_collapse, "Collapse")
                    .on_hover_text("Collapse identical log messages")
                    .clicked()
                {
                    state.console_collapse = !state.console_collapse;
                }

                if subbar_toggle_btn(ui, &theme, state.console_clear_on_play, "Clear on Play")
                    .on_hover_text("Clear Console when entering Play Mode")
                    .clicked()
                {
                    state.console_clear_on_play = !state.console_clear_on_play;
                }

                if subbar_toggle_btn(ui, &theme, state.console_error_pause, "Error Pause")
                    .on_hover_text("Pause Play Mode on Error or Exception")
                    .clicked()
                {
                    state.console_error_pause = !state.console_error_pause;
                }

                // Right-aligned toggleable Unity semantic pills + search field filling center.
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;

                    let err_total = state.console_counts.errors + state.console_counts.exceptions;
                    let err_text = format!("Err {}", format_count(err_total));
                    if widgets::pill_badge(
                        ui,
                        theme.sem_err_bg,
                        theme.sem_err,
                        theme.sem_err,
                        &err_text,
                        state.console_show_err,
                    )
                    .on_hover_text("Toggle Errors & Exceptions")
                    .clicked()
                    {
                        state.console_show_err = !state.console_show_err;
                    }

                    let warn_text = format!("Warn {}", format_count(state.console_counts.warnings));
                    if widgets::pill_badge(
                        ui,
                        theme.sem_warn_bg,
                        theme.sem_warn,
                        theme.sem_warn,
                        &warn_text,
                        state.console_show_warn,
                    )
                    .on_hover_text("Toggle Warnings")
                    .clicked()
                    {
                        state.console_show_warn = !state.console_show_warn;
                    }

                    let info_text = format!("Info {}", format_count(state.console_counts.logs));
                    if widgets::pill_badge(
                        ui,
                        theme.selected,
                        theme.text_2,
                        theme.border_strong,
                        &info_text,
                        state.console_show_info,
                    )
                    .on_hover_text("Toggle Info Logs")
                    .clicked()
                    {
                        state.console_show_info = !state.console_show_info;
                    }

                    // Search box fills remaining width cleanly without widening the pane.
                    let rem_w = ui.available_width();
                    if rem_w >= 72.0 {
                        ui.allocate_ui_with_layout(
                            vec2(rem_w, 20.0),
                            egui::Layout::left_to_right(egui::Align::Center),
                            |ui| {
                                ui.set_max_width(rem_w);
                                widgets::search_field(
                                    ui,
                                    &theme,
                                    &mut state.console_search,
                                    "Search",
                                );
                            },
                        );
                    }
                });
            });
        });

    // 2. Bottom resizable selectable stack trace detail pane.
    let selected_entry = state
        .console_selected_seq
        .and_then(|seq| state.console_entries.iter().find(|e| e.seq == seq))
        .cloned();

    let mut copy_toast = false;
    let mut clicked_frame: Option<(String, Option<u32>)> = None;
    egui::Panel::bottom(ui.scope_id().with("console_detail_pane"))
        .resizable(true)
        .default_size(112.0)
        .min_size(60.0)
        .max_size(340.0)
        .frame(
            egui::Frame::NONE
                .fill(theme.panel_alt)
                .stroke(Stroke::new(1.0, theme.border))
                .inner_margin(Margin::same(6)),
        )
        .show(ui, |ui| {
            if let Some(entry) = selected_entry.as_ref() {
                let (icon, color, level_label) = level_visuals(entry.level, &theme);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    widgets::icon_widget(ui, 13.0, icon, color);
                    ui.label(
                        egui::RichText::new(level_label)
                            .size(11.0)
                            .strong()
                            .color(color),
                    );
                    ui.label(
                        egui::RichText::new(format_timestamp(entry.timestamp_ms))
                            .font(FontId::monospace(10.5))
                            .color(theme.text_3),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add(
                                egui::Button::new(
                                    egui::RichText::new("Copy").size(10.5).color(theme.text),
                                )
                                .fill(theme.elevated)
                                .stroke(Stroke::new(1.0, theme.border))
                                .corner_radius(theme.small_radius()),
                            )
                            .clicked()
                        {
                            let mut full = entry.message.clone();
                            if let Some(st) = entry.stack_trace.as_deref()
                                && !st.trim().is_empty()
                            {
                                full.push('\n');
                                full.push_str(st);
                            }
                            ui.ctx().copy_text(full);
                            copy_toast = true;
                        }
                    });
                });

                ui.add_space(4.0);
                egui::ScrollArea::vertical()
                    .id_salt("console_detail_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let detail_w = ui.available_width().max(80.0);
                        ui.set_max_width(detail_w);
                        let mut msg_text = entry.message.clone();
                        ui.add(
                            egui::TextEdit::multiline(&mut msg_text)
                                .font(FontId::monospace(11.0))
                                .frame(egui::Frame::NONE)
                                .desired_width(detail_w)
                                .desired_rows(1)
                                .interactive(true),
                        );
                        if let Some(st) = entry.stack_trace.as_deref()
                            && !st.trim().is_empty()
                        {
                            ui.add_space(4.0);
                            ui.separator();
                            ui.add_space(2.0);
                            for line in st.lines() {
                                let trimmed = line.trim();
                                if trimmed.is_empty() {
                                    continue;
                                }
                                if let Some(frame) = parse_stack_frame_location(trimmed) {
                                    let resp = ui
                                        .add(
                                            egui::Label::new(
                                                egui::RichText::new(trimmed)
                                                    .font(FontId::monospace(10.5))
                                                    .color(theme.sem_prefab)
                                                    .underline(),
                                            )
                                            .wrap()
                                            .sense(Sense::click()),
                                        )
                                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                                        .on_hover_text(format!(
                                            "Open {}:{}\nClick to locate in Project Browser",
                                            frame.path,
                                            frame.line.unwrap_or(1)
                                        ));
                                    if resp.clicked() {
                                        clicked_frame = Some((frame.path, frame.line));
                                    }
                                } else {
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(trimmed)
                                                .font(FontId::monospace(10.5))
                                                .color(theme.text_2),
                                        )
                                        .wrap(),
                                    );
                                }
                            }
                        }
                    });
            } else {
                ui.centered_and_justified(|ui| {
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(
                                "Select a console entry to inspect details and stack trace",
                            )
                            .size(11.0)
                            .color(theme.text_3),
                        )
                        .wrap(),
                    );
                });
            }
        });

    if copy_toast {
        state.toast("Copied log entry to clipboard");
    }
    if let Some((path, line)) = clicked_frame {
        if let Some((parent, _)) = path.rsplit_once('/') {
            state.project_current_folder = parent.to_string();
            let mut cur = String::new();
            for seg in parent.split('/') {
                if !cur.is_empty() {
                    cur.push('/');
                }
                cur.push_str(seg);
                if state.project_expanded_folders.insert(cur.clone()) {
                    state.project_expanded_version = state.project_expanded_version.wrapping_add(1);
                }
            }
        }
        state.selected_asset_path = Some(path.clone());
        state.inspector_dirty = true;
        state.open_tab(crate::layout::EditorTab::Project);
        let loc = match line {
            Some(l) => format!("{path}:{l}"),
            None => path,
        };
        state.toast(format!("Located {loc}"));
    }

    // 3. Build filtered (and optionally collapsed) view of console entries.
    let query = state.console_search.trim().to_ascii_lowercase();
    let display_rows = build_display_rows(state, &query);

    // 4. Scrollable virtualized log list.
    let mut newly_selected: Option<u64> = None;
    let mut copied_row_text: Option<String> = None;

    egui::CentralPanel::default()
        .frame(
            egui::Frame::NONE
                .fill(theme.panel)
                .inner_margin(Margin::ZERO),
        )
        .show(ui, |ui| {
            if display_rows.is_empty() {
                ui.centered_and_justified(|ui| {
                    let hint = if state.console_entries.is_empty() {
                        "Console is empty"
                    } else {
                        "No entries match current filters"
                    };
                    ui.label(egui::RichText::new(hint).size(11.5).color(theme.text_3));
                });
                return;
            }

            egui::ScrollArea::vertical()
                .id_salt("console_log_scroll")
                .auto_shrink([false, false])
                .stick_to_bottom(true)
                .show_rows(ui, LOG_ROW_H, display_rows.len(), |ui, range| {
                    let list_w = ui.available_width().max(1.0);
                    ui.set_max_width(list_w);
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for idx in range {
                        let row = &display_rows[idx];
                        let is_selected = state.console_selected_seq == Some(row.entry.seq);
                        let resp = paint_log_row(
                            ui,
                            &theme,
                            row,
                            idx,
                            is_selected,
                            state.console_collapse,
                        );
                        if resp.clicked() {
                            newly_selected = Some(row.entry.seq);
                        }
                        if resp.double_clicked() {
                            newly_selected = Some(row.entry.seq);
                            let mut text = row.entry.message.clone();
                            if let Some(st) = row.entry.stack_trace.as_deref()
                                && !st.trim().is_empty()
                            {
                                text.push('\n');
                                text.push_str(st);
                            }
                            copied_row_text = Some(text);
                        }
                    }
                });
        });

    if let Some(seq) = newly_selected {
        state.console_selected_seq = Some(seq);
    }
    if let Some(text) = copied_row_text {
        ui.ctx().copy_text(text);
        state.toast("Copied log entry to clipboard");
    }
}

fn build_display_rows<'a>(state: &'a EditorState, query: &str) -> Vec<DisplayLogRow<'a>> {
    let mut rows: Vec<DisplayLogRow<'a>> = Vec::new();
    let mut collapse_index: HashMap<(ConsoleLevel, &'a str), usize> = if state.console_collapse {
        HashMap::with_capacity(state.console_entries.len().min(256))
    } else {
        HashMap::new()
    };

    for entry in &state.console_entries {
        if !level_visible(entry.level, state) {
            continue;
        }
        if !query.is_empty() {
            let msg_match = entry.message.to_ascii_lowercase().contains(query);
            let trace_match = entry
                .stack_trace
                .as_deref()
                .is_some_and(|st| st.to_ascii_lowercase().contains(query));
            if !msg_match && !trace_match {
                continue;
            }
        }

        if state.console_collapse {
            let key = (entry.level, entry.message.as_str());
            if let Some(&existing_idx) = collapse_index.get(&key) {
                rows[existing_idx].count += 1;
                rows[existing_idx].entry = entry;
            } else {
                collapse_index.insert(key, rows.len());
                rows.push(DisplayLogRow { entry, count: 1 });
            }
        } else {
            rows.push(DisplayLogRow { entry, count: 1 });
        }
    }
    rows
}

fn paint_log_row(
    ui: &mut Ui,
    theme: &Theme,
    row: &DisplayLogRow<'_>,
    idx: usize,
    is_selected: bool,
    collapse_mode: bool,
) -> egui::Response {
    let avail_w = ui.available_width().max(1.0);
    let (rect, resp) = ui.allocate_exact_size(vec2(avail_w, LOG_ROW_H), Sense::click());
    if ui.is_rect_visible(rect) {
        let row_clip = rect.intersect(ui.clip_rect());
        let painter = ui.painter().with_clip_rect(row_clip);
        if is_selected {
            painter.rect_filled(rect, CornerRadius::ZERO, theme.selected_strong);
        } else if resp.hovered() {
            painter.rect_filled(rect, CornerRadius::ZERO, theme.hover);
        } else if idx % 2 == 1 {
            painter.rect_filled(rect, CornerRadius::ZERO, theme.panel_alt);
        }

        let (icon, icon_col, _) = level_visuals(row.entry.level, theme);
        let icon_rect =
            Rect::from_center_size(pos2(rect.left() + 14.0, rect.center().y), vec2(13.0, 13.0));
        widgets::paint_icon(&painter, icon_rect, icon, icon_col);

        // Timestamp
        let ts = format_timestamp(row.entry.timestamp_ms);
        let ts_galley = painter.layout_no_wrap(ts, FontId::monospace(10.5), theme.text_3);
        let ts_x = icon_rect.right() + 7.0;
        painter.galley(
            pos2(ts_x, rect.center().y - ts_galley.size().y * 0.5),
            ts_galley.clone(),
            theme.text_3,
        );

        // Optional Collapse count pill badge on the right
        let mut right_edge = rect.right() - 8.0;
        if collapse_mode {
            let count_str = format_count(row.count);
            let pill_galley =
                painter.layout_no_wrap(count_str, FontId::monospace(10.0), theme.text);
            let pill_w = (pill_galley.size().x + 12.0).max(24.0);
            let pill_rect = Rect::from_center_size(
                pos2(right_edge - pill_w * 0.5, rect.center().y),
                vec2(pill_w, 16.0),
            );
            painter.rect(
                pill_rect,
                CornerRadius::same(8),
                theme.elevated,
                Stroke::new(1.0, theme.border_strong),
                egui::StrokeKind::Inside,
            );
            painter.galley(
                pos2(
                    pill_rect.center().x - pill_galley.size().x * 0.5,
                    pill_rect.center().y - pill_galley.size().y * 0.5,
                ),
                pill_galley,
                theme.text,
            );
            right_edge = pill_rect.left() - 6.0;
        }

        // First line of message, strictly truncated with ellipsis to available row width.
        let msg_left = ts_x + ts_galley.size().x + 7.0;
        let msg_w = (right_edge - msg_left).max(0.0);
        if msg_w >= 8.0 {
            let msg_rect = Rect::from_min_max(
                pos2(msg_left, rect.top()),
                pos2(msg_left + msg_w, rect.bottom()),
            );
            let first_line = row
                .entry
                .message
                .lines()
                .next()
                .unwrap_or(row.entry.message.as_str());
            let capped = truncate_str_bytes(first_line, 512);
            let msg_col = match row.entry.level {
                ConsoleLevel::Error | ConsoleLevel::Assert | ConsoleLevel::Exception => {
                    theme.sem_err
                }
                ConsoleLevel::Warning => theme.sem_warn,
                ConsoleLevel::Log => theme.text,
            };
            let mut job = egui::text::LayoutJob::single_section(
                capped.to_owned(),
                egui::TextFormat::simple(FontId::proportional(11.5), msg_col),
            );
            job.wrap = egui::text::TextWrapping {
                max_width: msg_w,
                max_rows: 1,
                break_anywhere: true,
                overflow_character: Some('…'),
            };
            let msg_galley = painter.layout_job(job);
            painter.with_clip_rect(msg_rect.intersect(row_clip)).galley(
                pos2(msg_rect.left(), rect.center().y - msg_galley.size().y * 0.5),
                msg_galley,
                msg_col,
            );
        }
    }
    resp
}

fn subbar_toggle_btn(ui: &mut Ui, theme: &Theme, active: bool, label: &str) -> egui::Response {
    let galley = ui.painter().layout_no_wrap(
        label.to_string(),
        FontId::proportional(11.0),
        if active { theme.text } else { theme.text_2 },
    );
    let (rect, resp) = ui.allocate_exact_size(vec2(galley.size().x + 14.0, 20.0), Sense::click());
    if ui.is_rect_visible(rect) {
        let fill = if active {
            theme.selected_strong
        } else if resp.hovered() {
            theme.hover
        } else {
            Color32::TRANSPARENT
        };
        let stroke = if active {
            Stroke::new(1.0, theme.border_strong)
        } else {
            Stroke::NONE
        };
        ui.painter().rect(
            rect,
            theme.small_radius(),
            fill,
            stroke,
            egui::StrokeKind::Inside,
        );
        ui.painter().text(
            rect.center(),
            Align2::CENTER_CENTER,
            label,
            FontId::proportional(11.0),
            if active || resp.hovered() {
                theme.text
            } else {
                theme.text_2
            },
        );
    }
    resp
}

fn level_visible(level: ConsoleLevel, state: &EditorState) -> bool {
    match level {
        ConsoleLevel::Log => state.console_show_info,
        ConsoleLevel::Warning => state.console_show_warn,
        ConsoleLevel::Error | ConsoleLevel::Assert | ConsoleLevel::Exception => {
            state.console_show_err
        }
    }
}

fn level_visuals(level: ConsoleLevel, theme: &Theme) -> (IconKind, Color32, &'static str) {
    match level {
        ConsoleLevel::Log => (IconKind::Info, theme.text_2, "Log"),
        ConsoleLevel::Warning => (IconKind::Warning, theme.sem_warn, "Warning"),
        ConsoleLevel::Error => (IconKind::Error, theme.sem_err, "Error"),
        ConsoleLevel::Assert => (IconKind::Error, theme.sem_err, "Assert"),
        ConsoleLevel::Exception => (IconKind::Error, theme.sem_err, "Exception"),
    }
}

fn format_count(n: usize) -> String {
    if n > 999 {
        "999+".into()
    } else {
        n.to_string()
    }
}

fn truncate_str_bytes(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

fn format_timestamp(timestamp_ms: u64) -> String {
    let total_secs = timestamp_ms / 1000;
    let hours = (total_secs / 3600) % 24;
    let mins = (total_secs / 60) % 60;
    let secs = total_secs % 60;
    format!("[{hours:02}:{mins:02}:{secs:02}]")
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct StackFrameLocation {
    path: String,
    line: Option<u32>,
}

/// Parses Unity / .NET stack trace lines containing `Assets/...` or `Packages/...` file paths
/// and optional `:line` numbers (e.g. `Foo:Bar () (at Assets/Scripts/Foo.cs:42)` or
/// `at Foo.Bar() in /abs/path/Assets/Scripts/Foo.cs:line 42`).
fn parse_stack_frame_location(line: &str) -> Option<StackFrameLocation> {
    let normalized = line.replace('\\', "/");
    let start = normalized
        .find("Assets/")
        .or_else(|| normalized.find("Packages/"))?;
    let tail = &normalized[start..];
    let end = tail
        .find(|c: char| c == ')' || c == ']' || c == '"' || c == '\'')
        .unwrap_or(tail.len());
    let slice = tail[..end].trim();
    if let Some((path_part, rest)) = slice.rsplit_once(':') {
        let line_digits = rest
            .trim()
            .strip_prefix("line ")
            .unwrap_or(rest.trim())
            .trim();
        if let Ok(num) = line_digits.parse::<u32>() {
            return Some(StackFrameLocation {
                path: path_part.trim().to_string(),
                line: Some(num),
            });
        }
    }
    if slice.ends_with(".cs") || slice.ends_with(".shader") || slice.ends_with(".hlsl") {
        return Some(StackFrameLocation {
            path: slice.to_string(),
            line: None,
        });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_unity_and_dotnet_stack_frames() {
        assert_eq!(
            parse_stack_frame_location(
                "PlayerController:Update () (at Assets/Scripts/PlayerController.cs:42)"
            ),
            Some(StackFrameLocation {
                path: "Assets/Scripts/PlayerController.cs".into(),
                line: Some(42),
            })
        );
        assert_eq!(
            parse_stack_frame_location(
                "   at Game.Enemy.Tick() in /home/dev/proj/Assets/Scripts/Enemy.cs:line 108"
            ),
            Some(StackFrameLocation {
                path: "Assets/Scripts/Enemy.cs".into(),
                line: Some(108),
            })
        );
        assert_eq!(
            parse_stack_frame_location("UnityEngine.Debug:Log (object)"),
            None
        );
    }
}
