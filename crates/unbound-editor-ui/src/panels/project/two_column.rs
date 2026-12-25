//! Two-Column Project Browser layout: Favorites + collapsible folder tree sidebar and
//! virtualized asset grid/list view with inline expandable sub-assets.

use super::{
    FAV_MATERIALS, FAV_MODELS, FAV_PREFABS, FAV_SCENES, FAV_SCRIPTS, InlineRenameState, LIST_ROW_H,
    LIST_VIEW_THRESHOLD, ProjectAction, TILE_LABEL_H, TILE_PAD,
    actions::{
        can_move_asset_into, handle_asset_interactions, project_roots, reveal_menu_label,
        show_create_asset_menu, show_create_inline_bar, show_rename_inline_bar,
    },
    navigation::{
        navigate_project_sidebar_arrow, project_arrow_nav_allowed,
        try_navigate_project_content_arrows,
    },
    paint::{
        ProjectIconKind, paint_asset_icon, paint_dense_tile, paint_disclosure_triangle,
        paint_list_row, paint_sub_asset_list_row, paint_sub_asset_tile,
    },
};
use crate::{
    bridge::EditorBridge,
    state::{AssetEntry, EditorState, SubAssetEntry},
    theme::Theme,
    thumbnails::ThumbnailCache,
};
use egui::{CornerRadius, FontId, Key, Margin, Rect, Response, Sense, Stroke, Ui, pos2, vec2};
use std::collections::{BTreeMap, HashSet};

#[derive(Clone, Copy, Debug)]
pub(crate) enum ProjectDisplayItem<'a> {
    Main(&'a AssetEntry),
    SubAsset(&'a SubAssetEntry),
}

/// Zero-allocation fast path when no sub-assets are expanded; only materializes an inline
/// `Vec<ProjectDisplayItem>` when one or more assets have expanded sub-assets.
pub(super) enum ProjectDisplayList<'a> {
    Direct(&'a [AssetEntry]),
    Expanded(Vec<ProjectDisplayItem<'a>>),
}

impl<'a> ProjectDisplayList<'a> {
    pub(super) fn from_entries(
        entries: &'a [AssetEntry],
        expanded_sub_assets: &HashSet<String>,
        sub_assets_map: &'a std::collections::HashMap<String, Vec<SubAssetEntry>>,
    ) -> Self {
        if expanded_sub_assets.is_empty() {
            Self::Direct(entries)
        } else {
            Self::Expanded(build_project_display_items(
                entries,
                expanded_sub_assets,
                sub_assets_map,
            ))
        }
    }

    #[inline]
    pub(super) fn len(&self) -> usize {
        match self {
            Self::Direct(s) => s.len(),
            Self::Expanded(v) => v.len(),
        }
    }

    #[inline]
    pub(super) fn get(&self, idx: usize) -> ProjectDisplayItem<'a> {
        match self {
            Self::Direct(s) => ProjectDisplayItem::Main(&s[idx]),
            Self::Expanded(v) => v[idx],
        }
    }
}

pub(crate) fn build_project_display_items<'a>(
    entries: &'a [AssetEntry],
    expanded_sub_assets: &HashSet<String>,
    sub_assets_map: &'a std::collections::HashMap<String, Vec<SubAssetEntry>>,
) -> Vec<ProjectDisplayItem<'a>> {
    let mut out = Vec::with_capacity(entries.len());
    for entry in entries {
        out.push(ProjectDisplayItem::Main(entry));
        if entry.has_sub_assets
            && expanded_sub_assets.contains(&entry.path)
            && let Some(subs) = sub_assets_map.get(&entry.path)
        {
            for sub in subs {
                out.push(ProjectDisplayItem::SubAsset(sub));
            }
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
pub(super) fn show_two_column_body(
    ui: &mut Ui,
    theme: &Theme,
    state: &mut EditorState,
    bridge: &EditorBridge,
    visible_entries: &[AssetEntry],
    search_active: bool,
    create_target_folder: &str,
    active_drag: Option<&str>,
    pointer_released: bool,
    rename_state: &mut Option<InlineRenameState>,
    hovered_this_frame: &mut Option<String>,
    actions: &mut Vec<ProjectAction>,
    new_drag_asset: &mut Option<String>,
    new_drag_sub_asset: &mut Option<SubAssetEntry>,
    consumed_asset_drop: &mut bool,
) {
    // Left sidebar: Favorites + collapsible `Assets/` and `Packages/` folder tree.
    let sidebar = egui::Panel::left(ui.scope_id().with("project_sidebar"))
        .show_separator_line(false)
        .resizable(true)
        .default_size((ui.available_width() * 0.248).clamp(150., 300.))
        .min_size(120.0)
        .max_size(320.0)
        .frame(
            egui::Frame::NONE
                .fill(theme.panel)
                .inner_margin(Margin::symmetric(0, 5)),
        )
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .id_salt("project_sidebar_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;

                    let id = ui.make_persistent_id("project_favorites");
                    let mut open = ui.data(|d| d.get_temp::<bool>(id).unwrap_or_default());
                    if paint_sidebar_row(
                        ui,
                        theme,
                        0,
                        true,
                        open,
                        false,
                        false,
                        ProjectIconKind::Favorites,
                        "Favorites",
                    )
                    .clicked()
                    {
                        open = !open;
                        ui.data_mut(|d| d.insert_temp(id, open));
                    }
                    if open {
                        for (key, label, icon) in [
                            (FAV_MATERIALS, "All Materials", ProjectIconKind::Material),
                            (FAV_MODELS, "All Models", ProjectIconKind::Mesh),
                            (FAV_PREFABS, "All Prefabs", ProjectIconKind::Prefab),
                            (FAV_SCRIPTS, "All Scripts", ProjectIconKind::Script),
                            (FAV_SCENES, "All Scenes", ProjectIconKind::Scene),
                        ] {
                            let selected = state.project_current_folder == key;
                            let resp = paint_sidebar_row(
                                ui, theme, 0, false, false, selected, false, icon, label,
                            );
                            if resp.clicked() {
                                actions.push(ProjectAction::NavigateFolder(key.to_string()));
                            }
                        }

                        for fav_folder in &state.project_favorites {
                            let selected = state.project_current_folder == *fav_folder;
                            let label = fav_folder.rsplit('/').next().unwrap_or(fav_folder);
                            let resp = paint_sidebar_row(
                                ui,
                                theme,
                                0,
                                false,
                                false,
                                selected,
                                false,
                                ProjectIconKind::FolderFavorite,
                                label,
                            )
                            .on_hover_text(fav_folder);
                            if resp.hovered() {
                                *hovered_this_frame = Some(fav_folder.clone());
                            }
                            if resp.clicked() {
                                actions.push(ProjectAction::NavigateFolder(fav_folder.clone()));
                            }
                            resp.context_menu(|ui| {
                                if ui.button("Unpin from Favorites").clicked() {
                                    actions.push(ProjectAction::ToggleFavoriteFolder(
                                        fav_folder.clone(),
                                    ));
                                    ui.close();
                                }
                            });
                        }
                    }

                    let fav_set: HashSet<&str> =
                        state.project_favorites.iter().map(String::as_str).collect();
                    let folder_children = &state.project_folder_children;
                    let roots = project_roots(folder_children, &state.assets);
                    for root in roots {
                        draw_sidebar_folder_tree_node(
                            ui,
                            theme,
                            root,
                            0,
                            folder_children,
                            &state.project_expanded_folders,
                            &state.project_current_folder,
                            &fav_set,
                            active_drag,
                            pointer_released,
                            hovered_this_frame,
                            actions,
                            consumed_asset_drop,
                        );
                    }
                });
        });

    let edge = sidebar.response.rect;
    ui.painter().vline(
        edge.right(),
        edge.y_range(),
        Stroke::new(crate::theme::DIVIDER, theme.bg),
    );

    // Arrow-key navigation inside the Two-Column sidebar folder tree when hovered.
    let sidebar_hovered = ui
        .input(|i| i.pointer.hover_pos())
        .is_some_and(|p| edge.contains(p));
    let nav_allowed = project_arrow_nav_allowed(state, rename_state.is_some());
    if sidebar_hovered && nav_allowed && !ui.ctx().egui_wants_keyboard_input() {
        let (down, up, right, left, blocked_mod) = ui.input(|i| {
            (
                i.key_pressed(Key::ArrowDown),
                i.key_pressed(Key::ArrowUp),
                i.key_pressed(Key::ArrowRight),
                i.key_pressed(Key::ArrowLeft),
                i.modifiers.command || i.modifiers.ctrl || i.modifiers.alt,
            )
        });
        if !blocked_mod
            && (down || up || right || left)
            && let Some(act) = navigate_project_sidebar_arrow(
                &state.project_folder_children,
                &state.assets,
                &state.project_expanded_folders,
                &state.project_current_folder,
                down,
                up,
                right,
                left,
            )
        {
            actions.push(act);
        }
    }

    // Right content area: inline create/rename bars + grid/list view of visible assets.
    let is_list_mode = state.project_icon_size <= LIST_VIEW_THRESHOLD;
    egui::CentralPanel::default()
        .frame(
            egui::Frame::NONE
                .fill(theme.panel)
                .inner_margin(Margin::symmetric(10, 8)),
        )
        .show(ui, |ui| {
            if state.project_create_modal.is_some() {
                show_create_inline_bar(ui, theme, state, bridge, create_target_folder);
                ui.add_space(4.0);
            }
            if !is_list_mode && rename_state.is_some() {
                show_rename_inline_bar(ui, theme, rename_state, actions);
                ui.add_space(4.0);
            }

            let panel_rect = ui.available_rect_before_wrap();
            let scroll = egui::ScrollArea::vertical()
                .id_salt("project_content_scroll")
                .auto_shrink([false, false]);

            if visible_entries.is_empty() {
                scroll.show(ui, |ui| {
                    ui.add_space(24.0);
                    ui.vertical_centered(|ui| {
                        let msg = if search_active {
                            "No matching assets"
                        } else {
                            "This folder is empty"
                        };
                        ui.label(egui::RichText::new(msg).size(11.5).color(theme.text_3));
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
            } else if is_list_mode {
                let display_items = ProjectDisplayList::from_entries(
                    visible_entries,
                    &state.project_expanded_sub_assets,
                    &state.project_sub_assets,
                );
                let total_rows = display_items.len();
                let sel_path = state.selected_asset_path.as_deref();
                let sel_sub_id = state.selected_sub_asset.as_ref().map(|s| s.instance_id);
                let frame_no = state.project_frame_counter;
                if let Some(act) = try_navigate_project_content_arrows(
                    ui,
                    panel_rect,
                    state,
                    rename_state.is_some(),
                    &display_items,
                    1,
                    sel_path,
                    sel_sub_id,
                    search_active,
                ) {
                    actions.push(act);
                }
                ui.spacing_mut().item_spacing.y = 0.0;
                let scroll_out = scroll.show_rows(ui, LIST_ROW_H, total_rows, |ui, row_range| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for idx in row_range {
                        match display_items.get(idx) {
                            ProjectDisplayItem::Main(asset) => {
                                let is_selected =
                                    sel_path == Some(asset.path.as_str()) && sel_sub_id.is_none();
                                let is_drop_target = asset.is_folder
                                    && active_drag
                                        .is_some_and(|src| can_move_asset_into(src, &asset.path));
                                let sub_expanded =
                                    state.project_expanded_sub_assets.contains(&asset.path);
                                let (resp, expand_clicked) = paint_list_row(
                                    ui,
                                    theme,
                                    asset,
                                    idx,
                                    is_selected,
                                    search_active,
                                    is_drop_target,
                                    sub_expanded,
                                    rename_state,
                                    actions,
                                );
                                if expand_clicked {
                                    actions
                                        .push(ProjectAction::ToggleSubAssets(asset.path.clone()));
                                    continue;
                                }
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
                                        search_active,
                                        false,
                                        actions,
                                        new_drag_asset,
                                    );
                                }
                            }
                            ProjectDisplayItem::SubAsset(sub) => {
                                let is_selected = sel_sub_id == Some(sub.instance_id)
                                    && sel_path == Some(sub.asset_path.as_str());
                                let thumb = if ThumbnailCache::is_sub_asset_thumbnail_eligible(
                                    &sub.short_type,
                                ) {
                                    state.project_thumbnails.lookup_or_enqueue(
                                        &sub.asset_path,
                                        sub.instance_id,
                                        frame_no,
                                    )
                                } else {
                                    None
                                };
                                let resp = paint_sub_asset_list_row(
                                    ui,
                                    theme,
                                    sub,
                                    idx,
                                    is_selected,
                                    thumb,
                                );
                                if resp.hovered() {
                                    *hovered_this_frame =
                                        Some(format!("{} / {}", sub.asset_path, sub.name));
                                }
                                if resp.clicked() {
                                    actions.push(ProjectAction::SelectSubAsset(sub.clone()));
                                }
                                if resp.drag_started() {
                                    *new_drag_sub_asset = Some(sub.clone());
                                }
                            }
                        }
                    }
                });
                if state.project_thumbnails.has_pending_work() {
                    ui.ctx().request_repaint();
                }
                paint_project_empty_context_menu(
                    ui,
                    panel_rect,
                    (total_rows as f32) * LIST_ROW_H - scroll_out.state.clamped_offset().y,
                    "project_list_bg_ctx",
                    create_target_folder,
                    false,
                    actions,
                );
            } else {
                // Virtualized tight, dense icon tile grid with live GPU thumbnails and inline
                // expandable sub-assets (`>` button on sprite sheets, models/FBX, etc.).
                let display_items = ProjectDisplayList::from_entries(
                    visible_entries,
                    &state.project_expanded_sub_assets,
                    &state.project_sub_assets,
                );
                let s = state.project_icon_size;
                let gap = 5.0;
                let avail_w = (panel_rect.width() - 12.0).max(48.0);
                let base_tile_w = (s + 33.).clamp(48.0, avail_w);
                let cols = (((avail_w + gap) / (base_tile_w + gap)).floor() as usize).max(1);
                let max_col_w = (avail_w - gap * (cols.saturating_sub(1) as f32)) / cols as f32;
                let tile_w = base_tile_w.min(max_col_w).max(40.0);
                let tile_h = (s - 8.).max(24.) + TILE_LABEL_H + TILE_PAD * 2.0 + 13.;
                let num_rows = display_items.len().div_ceil(cols);
                let sel_path = state.selected_asset_path.as_deref();
                let sel_sub_id = state.selected_sub_asset.as_ref().map(|s| s.instance_id);
                let frame_no = state.project_frame_counter;

                if let Some(act) = try_navigate_project_content_arrows(
                    ui,
                    panel_rect,
                    state,
                    rename_state.is_some(),
                    &display_items,
                    cols,
                    sel_path,
                    sel_sub_id,
                    search_active,
                ) {
                    actions.push(act);
                }

                ui.spacing_mut().item_spacing = vec2(gap, gap);
                let scroll_out = scroll.show_rows(ui, tile_h, num_rows, |ui, row_range| {
                    ui.spacing_mut().item_spacing = vec2(gap, gap);
                    for row_idx in row_range {
                        let start = row_idx * cols;
                        let end = (start + cols).min(display_items.len());
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = gap;
                            for idx in start..end {
                                match display_items.get(idx) {
                                    ProjectDisplayItem::Main(asset) => {
                                        let is_selected = sel_path == Some(asset.path.as_str())
                                            && sel_sub_id.is_none();
                                        let is_drop_target = asset.is_folder
                                            && active_drag.is_some_and(|src| {
                                                can_move_asset_into(src, &asset.path)
                                            });
                                        let sub_expanded =
                                            state.project_expanded_sub_assets.contains(&asset.path);
                                        let thumb = if ThumbnailCache::is_thumbnail_eligible(
                                            &asset.asset_type,
                                            &asset.path,
                                            asset.is_folder,
                                        ) {
                                            state.project_thumbnails.lookup_or_enqueue(
                                                &asset.path,
                                                0,
                                                frame_no,
                                            )
                                        } else {
                                            None
                                        };
                                        let (resp, expand_clicked) = paint_dense_tile(
                                            ui,
                                            theme,
                                            asset,
                                            vec2(tile_w, tile_h),
                                            is_selected,
                                            is_drop_target,
                                            sub_expanded,
                                            thumb,
                                        );
                                        if expand_clicked {
                                            actions.push(ProjectAction::ToggleSubAssets(
                                                asset.path.clone(),
                                            ));
                                            continue;
                                        }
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
                                        handle_asset_interactions(
                                            &resp,
                                            asset,
                                            create_target_folder,
                                            &state.project_favorites,
                                            search_active,
                                            false,
                                            actions,
                                            new_drag_asset,
                                        );
                                    }
                                    ProjectDisplayItem::SubAsset(sub) => {
                                        let is_selected = sel_sub_id == Some(sub.instance_id)
                                            && sel_path == Some(sub.asset_path.as_str());
                                        let thumb =
                                            if ThumbnailCache::is_sub_asset_thumbnail_eligible(
                                                &sub.short_type,
                                            ) {
                                                state.project_thumbnails.lookup_or_enqueue(
                                                    &sub.asset_path,
                                                    sub.instance_id,
                                                    frame_no,
                                                )
                                            } else {
                                                None
                                            };
                                        let resp = paint_sub_asset_tile(
                                            ui,
                                            theme,
                                            sub,
                                            vec2(tile_w, tile_h),
                                            is_selected,
                                            thumb,
                                        );
                                        if resp.hovered() {
                                            *hovered_this_frame =
                                                Some(format!("{} / {}", sub.asset_path, sub.name));
                                        }
                                        if resp.clicked() {
                                            actions
                                                .push(ProjectAction::SelectSubAsset(sub.clone()));
                                        }
                                        if resp.drag_started() {
                                            *new_drag_sub_asset = Some(sub.clone());
                                        }
                                    }
                                }
                            }
                        });
                    }
                });
                if state.project_thumbnails.has_pending_work() {
                    ui.ctx().request_repaint();
                }
                let total_h = (num_rows as f32) * (tile_h + gap);
                paint_project_empty_context_menu(
                    ui,
                    panel_rect,
                    total_h - scroll_out.state.clamped_offset().y,
                    "project_grid_bg_ctx",
                    create_target_folder,
                    false,
                    actions,
                );
            }
        });
}

pub(super) fn paint_project_empty_context_menu(
    ui: &mut Ui,
    panel_rect: Rect,
    content_height_visible: f32,
    id_salt: &str,
    create_target_folder: &str,
    include_expand_collapse: bool,
    actions: &mut Vec<ProjectAction>,
) {
    let bottom_of_content = panel_rect.top() + content_height_visible.max(0.0);
    if bottom_of_content < panel_rect.bottom() - 2.0 {
        let empty_rect = Rect::from_min_max(
            pos2(panel_rect.left(), bottom_of_content.max(panel_rect.top())),
            panel_rect.max,
        );
        let bg_resp = ui.interact(empty_rect, ui.scope_id().with(id_salt), Sense::click());
        bg_resp.context_menu(|ui| {
            ui.menu_button("Create", |ui| {
                show_create_asset_menu(ui, create_target_folder, actions);
            });
            if include_expand_collapse {
                ui.separator();
                if ui.button("Expand All Folders").clicked() {
                    actions.push(ProjectAction::ExpandAllFolders);
                    ui.close();
                }
                if ui.button("Collapse All Folders").clicked() {
                    actions.push(ProjectAction::CollapseAllFolders);
                    ui.close();
                }
            }
            ui.separator();
            if ui.button("Refresh").clicked() {
                actions.push(ProjectAction::RefreshAssets);
                ui.close();
            }
        });
    }
}

pub(super) fn sidebar_indent(depth: usize) -> f32 {
    // Assets and Packages are section roots. Indent below their immediate children.
    9. + depth.saturating_sub(1) as f32 * 12.
}

#[allow(clippy::too_many_arguments)]
fn draw_sidebar_folder_tree_node(
    ui: &mut Ui,
    theme: &Theme,
    folder_path: &str,
    depth: usize,
    tree: &BTreeMap<String, Vec<String>>,
    expanded: &HashSet<String>,
    current_folder: &str,
    favorites: &HashSet<&str>,
    active_drag: Option<&str>,
    pointer_released: bool,
    hovered_this_frame: &mut Option<String>,
    actions: &mut Vec<ProjectAction>,
    consumed_asset_drop: &mut bool,
) {
    let children = tree.get(folder_path);
    let has_children = children.is_some_and(|c| !c.is_empty());
    let is_expanded = expanded.contains(folder_path);
    let is_selected = current_folder == folder_path;
    let is_drop_target = active_drag.is_some_and(|src| can_move_asset_into(src, folder_path));
    let label = folder_path.rsplit('/').next().unwrap_or(folder_path);
    let icon = ProjectIconKind::Folder;

    let (row_rect, resp) = paint_sidebar_row_with_rect(
        ui,
        theme,
        depth,
        has_children,
        is_expanded,
        is_selected,
        is_drop_target,
        icon,
        label,
    );
    let resp = resp.on_hover_text(folder_path);
    if resp.hovered() {
        *hovered_this_frame = Some(folder_path.to_string());
    }

    if is_drop_target && resp.hovered() && pointer_released {
        if let Some(src) = active_drag {
            actions.push(ProjectAction::MoveAsset {
                source_path: src.to_string(),
                target_folder: folder_path.to_string(),
            });
            *consumed_asset_drop = true;
        }
    }

    let indent = sidebar_indent(depth);
    let chev_rect = Rect::from_min_size(
        pos2(row_rect.left() + indent, row_rect.top()),
        vec2(14.0, row_rect.height()),
    );
    let chev_clicked = has_children
        && resp.clicked()
        && ui
            .input(|i| i.pointer.interact_pos())
            .is_some_and(|p| chev_rect.contains(p));

    if chev_clicked {
        actions.push(ProjectAction::ToggleFolderExpand(folder_path.to_string()));
    } else if resp.double_clicked() && has_children {
        actions.push(ProjectAction::ToggleFolderExpand(folder_path.to_string()));
        actions.push(ProjectAction::NavigateFolder(folder_path.to_string()));
    } else if resp.clicked() {
        actions.push(ProjectAction::NavigateFolder(folder_path.to_string()));
    }

    let is_fav = favorites.contains(folder_path);
    resp.context_menu(|ui| {
        ui.menu_button("Create", |ui| {
            show_create_asset_menu(ui, folder_path, actions);
        });
        ui.separator();
        if ui.button(reveal_menu_label()).clicked() {
            actions.push(ProjectAction::RevealInFileManager(folder_path.to_string()));
            ui.close();
        }
        if ui.button("Copy Path").clicked() {
            actions.push(ProjectAction::CopyPath(folder_path.to_string()));
            ui.close();
        }
        let fav_lbl = if is_fav {
            "Unpin from Favorites"
        } else {
            "Pin to Favorites"
        };
        if ui.button(fav_lbl).clicked() {
            actions.push(ProjectAction::ToggleFavoriteFolder(folder_path.to_string()));
            ui.close();
        }
    });

    if has_children
        && is_expanded
        && let Some(kids) = children
    {
        for child in kids {
            draw_sidebar_folder_tree_node(
                ui,
                theme,
                child,
                depth + 1,
                tree,
                expanded,
                current_folder,
                favorites,
                active_drag,
                pointer_released,
                hovered_this_frame,
                actions,
                consumed_asset_drop,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_sidebar_row(
    ui: &mut Ui,
    theme: &Theme,
    depth: usize,
    has_children: bool,
    is_expanded: bool,
    is_selected: bool,
    is_drop_target: bool,
    icon: ProjectIconKind,
    label: &str,
) -> Response {
    paint_sidebar_row_with_rect(
        ui,
        theme,
        depth,
        has_children,
        is_expanded,
        is_selected,
        is_drop_target,
        icon,
        label,
    )
    .1
}

#[allow(clippy::too_many_arguments)]
fn paint_sidebar_row_with_rect(
    ui: &mut Ui,
    theme: &Theme,
    depth: usize,
    has_children: bool,
    is_expanded: bool,
    is_selected: bool,
    is_drop_target: bool,
    icon: ProjectIconKind,
    label: &str,
) -> (Rect, Response) {
    let avail_w = ui.available_width().max(1.0);
    let (rect, resp) =
        ui.allocate_exact_size(vec2(avail_w, crate::theme::FIELD_HEIGHT), Sense::click());
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        if is_selected {
            painter.rect_filled(rect, CornerRadius::ZERO, theme.selected_strong);
        } else if resp.hovered() {
            painter.rect_filled(rect, CornerRadius::ZERO, theme.hover);
        }
        if is_drop_target && resp.hovered() {
            painter.rect_stroke(
                rect.shrink(1.0),
                CornerRadius::same(2),
                Stroke::new(1.5, theme.sem_prefab),
                egui::StrokeKind::Inside,
            );
        }

        let indent = sidebar_indent(depth);
        let chev_center = pos2(rect.left() + indent + 6.0, rect.center().y);
        if has_children {
            let tri_col = if resp.hovered() || is_selected {
                theme.text_2
            } else {
                theme.text_3
            };
            paint_disclosure_triangle(painter, chev_center, is_expanded, tri_col);
        }
        let icon_x = rect.left() + indent + 26.0;
        paint_asset_icon(
            painter,
            Rect::from_center_size(pos2(icon_x, rect.center().y), vec2(15.0, 15.0)),
            icon,
            theme,
        );

        let text_left = icon_x + 14.0;
        let text_rect = Rect::from_min_max(
            pos2(text_left, rect.top()),
            pos2((rect.right() - 6.0).max(text_left + 12.0), rect.bottom()),
        );
        let text_col = if is_selected {
            theme.selected_text()
        } else {
            theme.text
        };
        let galley = painter.layout_no_wrap(
            label.to_string(),
            FontId::proportional(crate::theme::LABEL_FONT),
            text_col,
        );
        painter.with_clip_rect(text_rect).galley(
            pos2(text_rect.left(), rect.center().y - galley.size().y * 0.5),
            galley,
            text_col,
        );
    }
    (rect, resp)
}
