//! One-Column Project Browser layout: pre-indexed flattened folder/file tree explorer
//! and inline search results list.

use super::{
    InlineRenameState, ONE_COL_INDENT, ONE_COL_ROW_H, ProjectAction,
    actions::{
        can_move_asset_into, handle_asset_interactions, is_root_folder, paint_inline_rename_editor,
        project_roots, show_asset_context_menu, show_create_asset_menu, show_create_inline_bar,
        synthetic_folder_entry,
    },
    navigation::{navigate_project_one_col_arrow, project_arrow_nav_allowed},
    paint::{ProjectIconKind, classify_asset_icon, paint_asset_icon, paint_disclosure_triangle},
    two_column::paint_project_empty_context_menu,
};
use crate::{
    bridge::EditorBridge,
    state::{AssetEntry, EditorState, SubAssetEntry},
    theme::Theme,
};
use egui::{CornerRadius, FontId, Key, Margin, Rect, Response, Sense, Stroke, Ui, pos2, vec2};
use std::collections::{BTreeMap, HashSet};

/// Cached pre-sorted folder/file adjacency for zero-scan O(visible) `OneColumn` tree drawing.
pub(crate) struct OneColumnTreeIndex {
    subfolders: BTreeMap<String, Vec<String>>,
    files: BTreeMap<String, Vec<AssetEntry>>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct OneColFlatKey {
    assets_cache_version: u64,
    expanded_version: u64,
    assets_len: usize,
    expanded_len: usize,
}

#[derive(Clone, Debug)]
pub(crate) enum OneColFlatRow {
    Folder {
        path: String,
        depth: usize,
        has_children: bool,
        is_expanded: bool,
    },
    File {
        entry: AssetEntry,
        depth: usize,
    },
}

/// Cached flattened row table for the One-Column Project tree, enabling O(visible) `show_rows`
/// rendering with zero per-frame tree traversal when unchanged.
#[derive(Default)]
pub(crate) struct OneColumnFlatCache {
    key: Option<OneColFlatKey>,
    pub(crate) rows: Vec<OneColFlatRow>,
    pub(crate) rebuild_count: u64,
}

impl OneColumnFlatCache {
    pub(crate) fn ensure_fresh(
        &mut self,
        index: &OneColumnTreeIndex,
        folder_children: &BTreeMap<String, Vec<String>>,
        assets: &[AssetEntry],
        assets_cache_version: u64,
        expanded: &HashSet<String>,
        expanded_version: u64,
    ) {
        let key = OneColFlatKey {
            assets_cache_version,
            expanded_version,
            assets_len: assets.len(),
            expanded_len: expanded.len(),
        };
        if self.key.as_ref() == Some(&key) {
            return;
        }
        self.rows.clear();
        let roots = project_roots(folder_children, assets);
        for root in roots {
            append_one_col_flat_rows(root, 0, index, expanded, &mut self.rows);
        }
        self.key = Some(key);
        self.rebuild_count = self.rebuild_count.wrapping_add(1);
    }
}

fn append_one_col_flat_rows(
    folder_path: &str,
    depth: usize,
    index: &OneColumnTreeIndex,
    expanded: &HashSet<String>,
    out: &mut Vec<OneColFlatRow>,
) {
    let child_folders = index
        .subfolders
        .get(folder_path)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let child_files = index
        .files
        .get(folder_path)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let has_children = !child_folders.is_empty() || !child_files.is_empty();
    let is_expanded = expanded.contains(folder_path);
    out.push(OneColFlatRow::Folder {
        path: folder_path.to_string(),
        depth,
        has_children,
        is_expanded,
    });
    if has_children && is_expanded {
        for sub in child_folders {
            append_one_col_flat_rows(sub, depth + 1, index, expanded, out);
        }
        for file in child_files {
            out.push(OneColFlatRow::File {
                entry: file.clone(),
                depth: depth + 1,
            });
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn show_one_column_body(
    ui: &mut Ui,
    theme: &Theme,
    state: &mut EditorState,
    bridge: &EditorBridge,
    index: &OneColumnTreeIndex,
    visible_entries: &[AssetEntry],
    search_active: bool,
    create_target_folder: &str,
    active_drag: Option<&str>,
    pointer_released: bool,
    rename_state: &mut Option<InlineRenameState>,
    hovered_this_frame: &mut Option<String>,
    actions: &mut Vec<ProjectAction>,
    new_drag_asset: &mut Option<String>,
    _new_drag_sub_asset: &mut Option<SubAssetEntry>,
    consumed_asset_drop: &mut bool,
) {
    egui::CentralPanel::default()
        .frame(
            egui::Frame::NONE
                .fill(theme.panel)
                .inner_margin(Margin::symmetric(0, 2)),
        )
        .show(ui, |ui| {
            if state.project_create_modal.is_some() {
                egui::Frame::NONE
                    .inner_margin(Margin::symmetric(4, 2))
                    .show(ui, |ui| {
                        show_create_inline_bar(ui, theme, state, bridge, create_target_folder);
                    });
                ui.add_space(2.0);
            }

            let panel_rect = ui.available_rect_before_wrap();
            let scroll = egui::ScrollArea::vertical()
                .id_salt("project_one_col_scroll")
                .auto_shrink([false, false]);

            if search_active {
                if visible_entries.is_empty() {
                    scroll.show(ui, |ui| {
                        ui.add_space(24.0);
                        ui.vertical_centered(|ui| {
                            ui.label(
                                egui::RichText::new("No matching assets")
                                    .size(11.5)
                                    .color(theme.text_3),
                            );
                        });
                        let rem_h = (panel_rect.bottom() - ui.cursor().top()).max(36.0);
                        let (_, bg_resp) = ui.allocate_exact_size(
                            vec2(ui.available_width().max(1.0), rem_h),
                            Sense::click(),
                        );
                        bg_resp.context_menu(|ui| {
                            ui.menu_button("Create", |ui| {
                                show_create_asset_menu(ui, create_target_folder, actions);
                            });
                            ui.separator();
                            if ui.button("Refresh").clicked() {
                                actions.push(ProjectAction::RefreshAssets);
                                ui.close();
                            }
                        });
                    });
                } else {
                    let total_rows = visible_entries.len();
                    let sel_path = state.selected_asset_path.as_deref();
                    ui.spacing_mut().item_spacing.y = 0.0;
                    let scroll_out =
                        scroll.show_rows(ui, ONE_COL_ROW_H, total_rows, |ui, row_range| {
                            ui.spacing_mut().item_spacing.y = 0.0;
                            for idx in row_range {
                                let asset = &visible_entries[idx];
                                let is_selected = sel_path == Some(asset.path.as_str());
                                let is_drop_target = asset.is_folder
                                    && active_drag
                                        .is_some_and(|src| can_move_asset_into(src, &asset.path));
                                let resp = paint_one_col_search_row(
                                    ui,
                                    theme,
                                    asset,
                                    idx,
                                    is_selected,
                                    is_drop_target,
                                    rename_state,
                                    actions,
                                );
                                if resp.hovered() {
                                    *hovered_this_frame = Some(asset.path.clone());
                                }
                                if is_drop_target && resp.hovered() && pointer_released {
                                    if let Some(src) = active_drag {
                                        actions.push(ProjectAction::MoveAsset {
                                            source_path: src.to_string(),
                                            target_folder: asset.path.clone(),
                                        });
                                        *consumed_asset_drop = true;
                                    }
                                }
                                let is_renaming = rename_state
                                    .as_ref()
                                    .is_some_and(|r| r.source_path == asset.path);
                                if !is_renaming {
                                    handle_asset_interactions(
                                        &resp,
                                        asset,
                                        create_target_folder,
                                        &state.project_favorites,
                                        true,
                                        true,
                                        actions,
                                        new_drag_asset,
                                    );
                                }
                            }
                        });
                    paint_project_empty_context_menu(
                        ui,
                        panel_rect,
                        (total_rows as f32) * ONE_COL_ROW_H - scroll_out.state.clamped_offset().y,
                        "project_one_col_search_bg_ctx",
                        create_target_folder,
                        true,
                        actions,
                    );
                }
            } else {
                state.project_one_col_cache.ensure_fresh(
                    index,
                    &state.project_folder_children,
                    &state.assets,
                    state.assets_cache_version,
                    &state.project_expanded_folders,
                    state.project_expanded_version,
                );
                let flat_rows = &state.project_one_col_cache.rows;
                let total_rows = flat_rows.len();
                let panel_hovered = ui
                    .input(|i| i.pointer.hover_pos())
                    .is_some_and(|p| panel_rect.contains(p));
                if panel_hovered
                    && project_arrow_nav_allowed(state, rename_state.is_some())
                    && !ui.ctx().egui_wants_keyboard_input()
                {
                    let (down, up, right, left, enter, blocked_mod) = ui.input(|i| {
                        (
                            i.key_pressed(Key::ArrowDown),
                            i.key_pressed(Key::ArrowUp),
                            i.key_pressed(Key::ArrowRight),
                            i.key_pressed(Key::ArrowLeft),
                            i.key_pressed(Key::Enter),
                            i.modifiers.command || i.modifiers.ctrl || i.modifiers.alt,
                        )
                    });
                    if !blocked_mod
                        && (down || up || right || left || enter)
                        && let Some(act) = navigate_project_one_col_arrow(
                            flat_rows,
                            state.selected_asset_path.as_deref(),
                            down,
                            up,
                            right,
                            left,
                            enter,
                        )
                    {
                        actions.push(act);
                    }
                }
                let mut ctx = OneColTreeCtx {
                    theme,
                    selected_path: state.selected_asset_path.as_deref(),
                    favorites: &state.project_favorites,
                    active_drag,
                    pointer_released,
                    rename_state,
                    hovered_this_frame,
                    actions,
                    new_drag_asset,
                    consumed_asset_drop,
                };
                ui.spacing_mut().item_spacing.y = 0.0;
                let scroll_out =
                    scroll.show_rows(ui, ONE_COL_ROW_H, total_rows, |ui, row_range| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        for row_idx in row_range {
                            match &flat_rows[row_idx] {
                                OneColFlatRow::Folder {
                                    path,
                                    depth,
                                    has_children,
                                    is_expanded,
                                } => {
                                    draw_one_col_folder_row(
                                        ui,
                                        path,
                                        *depth,
                                        *has_children,
                                        *is_expanded,
                                        &mut ctx,
                                    );
                                }
                                OneColFlatRow::File { entry, depth } => {
                                    draw_one_col_file_row(ui, entry, *depth, &mut ctx);
                                }
                            }
                        }
                    });
                paint_project_empty_context_menu(
                    ui,
                    panel_rect,
                    (total_rows as f32) * ONE_COL_ROW_H - scroll_out.state.clamped_offset().y,
                    "project_one_col_tree_bg_ctx",
                    create_target_folder,
                    true,
                    ctx.actions,
                );
            }
        });
}

struct OneColTreeCtx<'a> {
    theme: &'a Theme,
    selected_path: Option<&'a str>,
    favorites: &'a [String],
    active_drag: Option<&'a str>,
    pointer_released: bool,
    rename_state: &'a mut Option<InlineRenameState>,
    hovered_this_frame: &'a mut Option<String>,
    actions: &'a mut Vec<ProjectAction>,
    new_drag_asset: &'a mut Option<String>,
    consumed_asset_drop: &'a mut bool,
}

fn draw_one_col_folder_row(
    ui: &mut Ui,
    folder_path: &str,
    depth: usize,
    has_children: bool,
    is_expanded: bool,
    ctx: &mut OneColTreeCtx<'_>,
) {
    let is_selected = ctx.selected_path == Some(folder_path);
    let is_drop_target = ctx
        .active_drag
        .is_some_and(|src| can_move_asset_into(src, folder_path));
    let label = folder_path.rsplit('/').next().unwrap_or(folder_path);
    let icon = if is_expanded {
        ProjectIconKind::FolderOpen
    } else {
        ProjectIconKind::Folder
    };

    let avail_w = ui.available_width().max(1.0);
    let sense = if is_root_folder(folder_path) {
        Sense::click()
    } else {
        Sense::click_and_drag()
    };
    let (row_rect, resp) = ui.allocate_exact_size(vec2(avail_w, ONE_COL_ROW_H), sense);
    let indent = 6.0 + (depth as f32) * ONE_COL_INDENT;
    let tri_rect = Rect::from_min_size(
        pos2(row_rect.left() + indent, row_rect.top()),
        vec2(14.0, row_rect.height()),
    );
    let is_renaming = ctx
        .rename_state
        .as_ref()
        .is_some_and(|r| r.source_path == folder_path);

    if ui.is_rect_visible(row_rect) {
        let text_rect = {
            let painter = ui.painter();
            if is_selected {
                painter.rect_filled(row_rect, CornerRadius::ZERO, ctx.theme.selected_strong);
            } else if resp.hovered() {
                painter.rect_filled(row_rect, CornerRadius::ZERO, ctx.theme.hover);
            }
            if is_drop_target && resp.hovered() {
                painter.rect_stroke(
                    row_rect.shrink(1.0),
                    CornerRadius::same(2),
                    Stroke::new(1.5, ctx.theme.sem_prefab),
                    egui::StrokeKind::Inside,
                );
            }

            if has_children {
                let tri_col = if resp.hovered() || is_selected {
                    ctx.theme.text_2
                } else {
                    ctx.theme.text_3
                };
                paint_disclosure_triangle(painter, tri_rect.center(), is_expanded, tri_col);
            }

            let icon_rect = Rect::from_center_size(
                pos2(tri_rect.right() + 9.0, row_rect.center().y),
                vec2(16.0, 16.0),
            );
            paint_asset_icon(painter, icon_rect, icon, ctx.theme);

            let text_left = icon_rect.right() + 5.0;
            Rect::from_min_max(
                pos2(text_left, row_rect.top()),
                pos2(
                    (row_rect.right() - 6.0).max(text_left + 16.0),
                    row_rect.bottom(),
                ),
            )
        };

        if is_renaming {
            paint_inline_rename_editor(ui, text_rect, ctx.rename_state, ctx.actions);
        } else {
            let painter = ui.painter();
            let text_col = if is_selected {
                ctx.theme.text
            } else {
                ctx.theme.text_2
            };
            let galley =
                painter.layout_no_wrap(label.to_string(), FontId::proportional(11.5), text_col);
            painter.with_clip_rect(text_rect).galley(
                pos2(
                    text_rect.left(),
                    row_rect.center().y - galley.size().y * 0.5,
                ),
                galley,
                text_col,
            );
        }
    }

    let resp = resp.on_hover_text(folder_path);
    if resp.hovered() {
        *ctx.hovered_this_frame = Some(folder_path.to_string());
    }

    if is_drop_target && resp.hovered() && ctx.pointer_released {
        if let Some(src) = ctx.active_drag {
            ctx.actions.push(ProjectAction::MoveAsset {
                source_path: src.to_string(),
                target_folder: folder_path.to_string(),
            });
            *ctx.consumed_asset_drop = true;
        }
    }

    if !is_renaming {
        let tri_clicked = has_children
            && resp.clicked()
            && ui
                .input(|i| i.pointer.interact_pos())
                .is_some_and(|p| tri_rect.expand(2.0).contains(p));

        if tri_clicked {
            ctx.actions
                .push(ProjectAction::ToggleFolderExpand(folder_path.to_string()));
        } else if resp.double_clicked() {
            if has_children {
                ctx.actions
                    .push(ProjectAction::ToggleFolderExpand(folder_path.to_string()));
            }
            ctx.actions.push(ProjectAction::SelectAsset {
                path: folder_path.to_string(),
                sync_folder: Some(folder_path.to_string()),
            });
        } else if resp.clicked() {
            ctx.actions.push(ProjectAction::SelectAsset {
                path: folder_path.to_string(),
                sync_folder: Some(folder_path.to_string()),
            });
        }

        if !is_root_folder(folder_path) && resp.drag_started() {
            *ctx.new_drag_asset = Some(folder_path.to_string());
        }
    }

    let folder_entry = synthetic_folder_entry(folder_path);
    show_asset_context_menu(
        &resp,
        &folder_entry,
        folder_path,
        ctx.favorites,
        ctx.actions,
    );
}

fn draw_one_col_file_row(
    ui: &mut Ui,
    asset: &AssetEntry,
    depth: usize,
    ctx: &mut OneColTreeCtx<'_>,
) {
    let is_selected = ctx.selected_path == Some(asset.path.as_str());
    let avail_w = ui.available_width().max(1.0);
    let (row_rect, resp) =
        ui.allocate_exact_size(vec2(avail_w, ONE_COL_ROW_H), Sense::click_and_drag());
    let indent = 6.0 + (depth as f32) * ONE_COL_INDENT;
    let is_renaming = ctx
        .rename_state
        .as_ref()
        .is_some_and(|r| r.source_path == asset.path);

    if ui.is_rect_visible(row_rect) {
        let text_rect = {
            let painter = ui.painter();
            if is_selected {
                painter.rect_filled(row_rect, CornerRadius::ZERO, ctx.theme.selected_strong);
            } else if resp.hovered() {
                painter.rect_filled(row_rect, CornerRadius::ZERO, ctx.theme.hover);
            }

            // Align file icons neatly with sibling folder icons (leaving the 14px triangle column).
            let icon_rect = Rect::from_center_size(
                pos2(row_rect.left() + indent + 23.0, row_rect.center().y),
                vec2(16.0, 16.0),
            );
            let icon_kind = classify_asset_icon(&asset.asset_type, &asset.path, false);
            paint_asset_icon(painter, icon_rect, icon_kind, ctx.theme);

            let text_left = icon_rect.right() + 5.0;
            Rect::from_min_max(
                pos2(text_left, row_rect.top()),
                pos2(
                    (row_rect.right() - 6.0).max(text_left + 16.0),
                    row_rect.bottom(),
                ),
            )
        };

        if is_renaming {
            paint_inline_rename_editor(ui, text_rect, ctx.rename_state, ctx.actions);
        } else {
            let painter = ui.painter();
            let text_col = if is_selected {
                ctx.theme.text
            } else {
                ctx.theme.text_2
            };
            let galley =
                painter.layout_no_wrap(asset.name.clone(), FontId::proportional(11.5), text_col);
            painter.with_clip_rect(text_rect).galley(
                pos2(
                    text_rect.left(),
                    row_rect.center().y - galley.size().y * 0.5,
                ),
                galley,
                text_col,
            );
        }
    }

    let resp = resp.on_hover_text(&asset.path);
    if resp.hovered() {
        *ctx.hovered_this_frame = Some(asset.path.clone());
    }

    if !is_renaming {
        let parent_for_create = if asset.parent_folder.is_empty() {
            "Assets"
        } else {
            asset.parent_folder.as_str()
        };
        handle_asset_interactions(
            &resp,
            asset,
            parent_for_create,
            ctx.favorites,
            false,
            true,
            ctx.actions,
            ctx.new_drag_asset,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_one_col_search_row(
    ui: &mut Ui,
    theme: &Theme,
    asset: &AssetEntry,
    idx: usize,
    is_selected: bool,
    is_drop_target: bool,
    rename_state: &mut Option<InlineRenameState>,
    actions: &mut Vec<ProjectAction>,
) -> Response {
    let avail_w = ui.available_width().max(1.0);
    let (rect, resp) =
        ui.allocate_exact_size(vec2(avail_w, ONE_COL_ROW_H), Sense::click_and_drag());
    let is_renaming = rename_state
        .as_ref()
        .is_some_and(|r| r.source_path == asset.path);

    if ui.is_rect_visible(rect) {
        let (text_left, right_edge) = {
            let painter = ui.painter();
            if is_selected {
                painter.rect_filled(rect, CornerRadius::ZERO, theme.selected_strong);
            } else if resp.hovered() {
                painter.rect_filled(rect, CornerRadius::ZERO, theme.hover);
            } else if idx % 2 == 1 {
                painter.rect_filled(rect, CornerRadius::ZERO, theme.panel_alt);
            }
            if is_drop_target && resp.hovered() {
                painter.rect_stroke(
                    rect.shrink(1.0),
                    CornerRadius::same(2),
                    Stroke::new(1.5, theme.sem_prefab),
                    egui::StrokeKind::Inside,
                );
            }

            let icon_rect =
                Rect::from_center_size(pos2(rect.left() + 14.0, rect.center().y), vec2(16.0, 16.0));
            let icon_kind = classify_asset_icon(&asset.asset_type, &asset.path, asset.is_folder);
            paint_asset_icon(painter, icon_rect, icon_kind, theme);

            let text_left = icon_rect.right() + 6.0;
            let right_edge = (rect.right() - 8.0).max(text_left + 16.0);
            (text_left, right_edge)
        };

        if is_renaming {
            let edit_rect =
                Rect::from_min_max(pos2(text_left, rect.top()), pos2(right_edge, rect.bottom()));
            paint_inline_rename_editor(ui, edit_rect, rename_state, actions);
        } else {
            let painter = ui.painter();
            let text_col = if is_selected {
                theme.text
            } else {
                theme.text_2
            };
            let name_galley =
                painter.layout_no_wrap(asset.name.clone(), FontId::proportional(11.5), text_col);
            let name_w = name_galley.size().x;

            let avail_text_w = (right_edge - text_left).max(16.0);
            let parent_str = asset.parent_folder.as_str();
            let mut name_clip_right = right_edge;

            if !parent_str.is_empty() && avail_text_w > 110.0 {
                let path_max_w = (avail_text_w - name_w.min(avail_text_w * 0.55) - 12.0).max(0.0);
                if path_max_w >= 44.0 {
                    let path_galley = painter.layout_no_wrap(
                        parent_str.to_string(),
                        FontId::proportional(10.0),
                        theme.text_3,
                    );
                    let draw_w = path_galley.size().x.min(path_max_w);
                    let path_left = right_edge - draw_w;
                    let path_rect = Rect::from_min_max(
                        pos2(path_left, rect.top()),
                        pos2(right_edge, rect.bottom()),
                    );
                    let draw_x = if path_galley.size().x <= path_max_w {
                        path_left
                    } else {
                        // Right-align truncated parent path so the immediate parent folder stays visible.
                        right_edge - path_galley.size().x
                    };
                    painter.with_clip_rect(path_rect).galley(
                        pos2(draw_x, rect.center().y - path_galley.size().y * 0.5),
                        path_galley,
                        theme.text_3,
                    );
                    name_clip_right = (path_left - 8.0).max(text_left + 16.0);
                }
            }

            let name_rect = Rect::from_min_max(
                pos2(text_left, rect.top()),
                pos2(name_clip_right, rect.bottom()),
            );
            painter.with_clip_rect(name_rect).galley(
                pos2(text_left, rect.center().y - name_galley.size().y * 0.5),
                name_galley,
                text_col,
            );
        }
    }
    resp.on_hover_text(&asset.path)
}

pub(super) fn build_one_column_index(
    assets: &[AssetEntry],
    folder_children: &BTreeMap<String, Vec<String>>,
) -> OneColumnTreeIndex {
    let mut subfolders: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (parent, kids) in folder_children {
        let mut sorted = kids.clone();
        sorted.sort_by(|a, b| {
            let la = a.rsplit('/').next().unwrap_or(a).to_ascii_lowercase();
            let lb = b.rsplit('/').next().unwrap_or(b).to_ascii_lowercase();
            la.cmp(&lb).then_with(|| a.cmp(b))
        });
        subfolders.insert(parent.clone(), sorted);
    }

    let mut files: BTreeMap<String, Vec<AssetEntry>> = BTreeMap::new();
    for asset in assets {
        if asset.is_folder || asset.parent_folder.is_empty() {
            continue;
        }
        files
            .entry(asset.parent_folder.clone())
            .or_default()
            .push(asset.clone());
    }
    for list in files.values_mut() {
        list.sort_by(|a, b| {
            a.name
                .to_ascii_lowercase()
                .cmp(&b.name.to_ascii_lowercase())
                .then_with(|| a.name.cmp(&b.name))
        });
    }

    OneColumnTreeIndex { subfolders, files }
}
