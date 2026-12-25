//! Breadcrumb trail rendering and keyboard arrow/Enter navigation across the
//! Two-Column sidebar, One-Column tree, and Two-Column grid/list views.

use super::{
    ProjectAction,
    actions::{favorite_display_name, project_roots},
    one_column::OneColFlatRow,
    two_column::{ProjectDisplayItem, ProjectDisplayList},
};
use crate::{
    state::{AssetEntry, EditorState},
    theme::Theme,
    widgets,
};
use egui::{FontId, Key, Rect, Sense, Ui};
use std::collections::{BTreeMap, HashSet};

pub(super) fn breadcrumb_parents(parents: &str) -> impl Iterator<Item = (&str, &str)> + Clone {
    parents
        .match_indices('/')
        .map(|(end, _)| end)
        .chain(std::iter::once(parents.len()))
        .filter_map(|end| {
            let path = &parents[..end];
            let name = path.rsplit('/').next()?;
            (!name.is_empty()).then_some((name, path))
        })
}

pub(super) fn show_breadcrumbs(
    ui: &mut Ui,
    theme: &Theme,
    current_folder: &str,
    actions: &mut Vec<ProjectAction>,
) {
    let favorite = current_folder.starts_with("__fav::");
    let (parents, current) = if favorite {
        ("Favorites", favorite_display_name(current_folder))
    } else {
        current_folder
            .rsplit_once('/')
            .unwrap_or(("", current_folder))
    };
    let font = FontId::new(crate::theme::LABEL_FONT, crate::theme::heading_family());
    let width = ui.available_width();
    if width < 1. {
        return;
    }
    // Keep the leaf visible, even when the path must collapse into a menu.
    let leaf = ui
        .painter()
        .layout_no_wrap(current.into(), font, theme.text);
    let regular = FontId::proportional(crate::theme::LABEL_FONT);
    let gap = ui.spacing().item_spacing.x;
    let arrow = 12. + 2. * gap;
    let ancestors = breadcrumb_parents(parents);
    let needed = ancestors.clone().fold(leaf.size().x, |w, (part, _)| {
        w + arrow
            + ui.painter()
                .layout_no_wrap(part.into(), regular.clone(), theme.text)
                .size()
                .x
    });
    let separator = |ui: &mut Ui| {
        widgets::icon_widget(ui, 12., widgets::IconKind::ChevronRight, theme.text_2);
    };
    if needed <= width {
        for (part, path) in ancestors {
            let response = ui.add(
                egui::Label::new(
                    egui::RichText::new(part)
                        .font(regular.clone())
                        .color(theme.text),
                )
                .sense(if favorite {
                    Sense::hover()
                } else {
                    Sense::click()
                }),
            );
            if !favorite && response.clicked() {
                actions.push(ProjectAction::NavigateFolder(path.to_owned()));
            }
            separator(ui);
        }
    } else if !favorite && !parents.is_empty() && width >= 64. {
        widgets::icon_menu(
            ui,
            theme,
            widgets::IconKind::DotsVertical,
            "Parent folders",
            false,
            |ui| {
                for (part, path) in ancestors {
                    if ui.button(part).clicked() {
                        actions.push(ProjectAction::NavigateFolder(path.to_owned()));
                        ui.close();
                    }
                }
            },
        );
        separator(ui);
    }
    ui.add(egui::Label::new(crate::theme::heading(current).color(theme.text)).truncate())
        .on_hover_text(current_folder);
}

/// Returns whether Project Browser arrow-key / Enter navigation is permitted on this frame
/// (suppressed during inline rename, active modals, or Play Mode when Game View owns input).
pub(super) fn project_arrow_nav_allowed(state: &EditorState, renaming: bool) -> bool {
    let modal_open = state.project_create_modal.is_some()
        || state.quick_search_open
        || state.add_component_open
        || state.object_picker.is_some()
        || state.pending_children_confirm.is_some()
        || state.pending_prefab_stage_exit.is_some()
        || state.save_scene_as_modal.is_some()
        || state.open_scene_modal_open
        || state.save_layout_modal.is_some();
    let game_owns_input = state.status.is_playing && state.game_viewport_focused;
    !renaming && !modal_open && !game_owns_input
}

#[allow(clippy::too_many_arguments)]
pub(super) fn try_navigate_project_content_arrows(
    ui: &Ui,
    panel_rect: Rect,
    state: &EditorState,
    renaming: bool,
    display_items: &ProjectDisplayList<'_>,
    cols: usize,
    sel_path: Option<&str>,
    sel_sub_id: Option<i32>,
    search_active: bool,
) -> Option<ProjectAction> {
    let content_hovered = ui
        .input(|i| i.pointer.hover_pos())
        .is_some_and(|p| panel_rect.contains(p));
    if !content_hovered
        || !project_arrow_nav_allowed(state, renaming)
        || ui.ctx().egui_wants_keyboard_input()
    {
        return None;
    }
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
    if blocked_mod || !(down || up || right || left || enter) {
        return None;
    }
    navigate_project_items_arrow(
        display_items,
        cols,
        sel_path,
        sel_sub_id,
        &state.project_expanded_sub_assets,
        search_active,
        down,
        up,
        right,
        left,
        enter,
    )
}

/// Flattens visible sidebar folders in tree order for arrow-key navigation.
fn collect_visible_sidebar_folders(
    folder: &str,
    folder_children: &BTreeMap<String, Vec<String>>,
    expanded: &HashSet<String>,
    out: &mut Vec<(String, bool, bool)>,
) {
    let children = folder_children
        .get(folder)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let has_children = !children.is_empty();
    let is_expanded = expanded.contains(folder);
    out.push((folder.to_string(), has_children, is_expanded));
    if has_children && is_expanded {
        for child in children {
            collect_visible_sidebar_folders(child, folder_children, expanded, out);
        }
    }
}

/// Unity 6000.0 Project Browser Two-Column sidebar folder arrow-key navigation:
/// `Up`/`Down` moves between visible folders; `Right` expands collapsed folders or enters first
/// child; `Left` collapses expanded folders or jumps to parent folder.
#[allow(clippy::too_many_arguments)]
pub(super) fn navigate_project_sidebar_arrow(
    folder_children: &BTreeMap<String, Vec<String>>,
    assets: &[AssetEntry],
    expanded: &HashSet<String>,
    current_folder: &str,
    down: bool,
    up: bool,
    right: bool,
    left: bool,
) -> Option<ProjectAction> {
    let roots = project_roots(folder_children, assets);
    let mut flat = Vec::with_capacity(folder_children.len().max(4));
    for root in roots {
        collect_visible_sidebar_folders(root, folder_children, expanded, &mut flat);
    }
    if flat.is_empty() {
        return None;
    }
    let Some(cur_idx) = flat.iter().position(|(p, _, _)| p == current_folder) else {
        return Some(ProjectAction::NavigateFolder(flat[0].0.clone()));
    };
    if down {
        let next = (cur_idx + 1).min(flat.len() - 1);
        return Some(ProjectAction::NavigateFolder(flat[next].0.clone()));
    }
    if up {
        let prev = cur_idx.saturating_sub(1);
        return Some(ProjectAction::NavigateFolder(flat[prev].0.clone()));
    }
    let (cur_path, has_children, is_expanded) = &flat[cur_idx];
    if right {
        if *has_children && !*is_expanded {
            return Some(ProjectAction::ToggleFolderExpand(cur_path.clone()));
        }
        if *has_children && *is_expanded && cur_idx + 1 < flat.len() {
            return Some(ProjectAction::NavigateFolder(flat[cur_idx + 1].0.clone()));
        }
    } else if left {
        if *has_children && *is_expanded {
            return Some(ProjectAction::ToggleFolderExpand(cur_path.clone()));
        }
        if let Some((parent, _)) = cur_path.rsplit_once('/') {
            return Some(ProjectAction::NavigateFolder(parent.to_string()));
        }
    }
    None
}

/// Unity 6000.0 Project Browser One-Column tree arrow-key navigation (`Up`/`Down`/`Left`/`Right`/`Enter`).
pub(super) fn navigate_project_one_col_arrow(
    rows: &[OneColFlatRow],
    selected_path: Option<&str>,
    down: bool,
    up: bool,
    right: bool,
    left: bool,
    enter: bool,
) -> Option<ProjectAction> {
    if rows.is_empty() {
        return None;
    }
    fn row_path(r: &OneColFlatRow) -> &str {
        match r {
            OneColFlatRow::Folder { path, .. } => path.as_str(),
            OneColFlatRow::File { entry, .. } => entry.path.as_str(),
        }
    }
    let select_row = |r: &OneColFlatRow| -> ProjectAction {
        match r {
            OneColFlatRow::Folder { path, .. } => ProjectAction::SelectAsset {
                path: path.clone(),
                sync_folder: Some(path.clone()),
            },
            OneColFlatRow::File { entry, .. } => ProjectAction::SelectAsset {
                path: entry.path.clone(),
                sync_folder: Some(entry.parent_folder.clone()),
            },
        }
    };

    let Some(cur_path) = selected_path else {
        return Some(select_row(&rows[0]));
    };
    let Some(cur_idx) = rows.iter().position(|r| row_path(r) == cur_path) else {
        return Some(select_row(&rows[0]));
    };

    if down {
        let next = (cur_idx + 1).min(rows.len() - 1);
        return Some(select_row(&rows[next]));
    }
    if up {
        let prev = cur_idx.saturating_sub(1);
        return Some(select_row(&rows[prev]));
    }

    match &rows[cur_idx] {
        OneColFlatRow::Folder {
            path,
            has_children,
            is_expanded,
            ..
        } => {
            if right {
                if *has_children && !*is_expanded {
                    return Some(ProjectAction::ToggleFolderExpand(path.clone()));
                }
                if *has_children && *is_expanded && cur_idx + 1 < rows.len() {
                    return Some(select_row(&rows[cur_idx + 1]));
                }
            } else if left {
                if *has_children && *is_expanded {
                    return Some(ProjectAction::ToggleFolderExpand(path.clone()));
                }
                if let Some((parent, _)) = path.rsplit_once('/') {
                    return Some(ProjectAction::SelectAsset {
                        path: parent.to_string(),
                        sync_folder: Some(parent.to_string()),
                    });
                }
            } else if enter && *has_children {
                return Some(ProjectAction::ToggleFolderExpand(path.clone()));
            }
        }
        OneColFlatRow::File { entry, .. } => {
            if left && !entry.parent_folder.is_empty() {
                return Some(ProjectAction::SelectAsset {
                    path: entry.parent_folder.clone(),
                    sync_folder: Some(entry.parent_folder.clone()),
                });
            }
            if enter {
                return Some(ProjectAction::OpenAsset {
                    asset: entry.clone(),
                    from_search: false,
                });
            }
        }
    }
    None
}

/// Unity 6000.0 Project Browser Two-Column content pane arrow-key navigation (both list mode
/// `cols == 1` and dense icon grid `cols > 1`, including sub-asset expand/collapse on `Right`/`Left`).
#[allow(clippy::too_many_arguments)]
pub(super) fn navigate_project_items_arrow(
    items: &ProjectDisplayList<'_>,
    cols: usize,
    selected_path: Option<&str>,
    selected_sub_id: Option<i32>,
    expanded_sub_assets: &HashSet<String>,
    search_active: bool,
    down: bool,
    up: bool,
    right: bool,
    left: bool,
    enter: bool,
) -> Option<ProjectAction> {
    let len = items.len();
    if len == 0 {
        return None;
    }
    let cols = cols.max(1);
    let select_item = |item: ProjectDisplayItem<'_>| -> ProjectAction {
        match item {
            ProjectDisplayItem::Main(asset) => ProjectAction::SelectAsset {
                path: asset.path.clone(),
                sync_folder: None,
            },
            ProjectDisplayItem::SubAsset(sub) => ProjectAction::SelectSubAsset(sub.clone()),
        }
    };

    let cur_idx = (0..len).position(|i| match items.get(i) {
        ProjectDisplayItem::Main(asset) => {
            selected_sub_id.is_none() && selected_path == Some(asset.path.as_str())
        }
        ProjectDisplayItem::SubAsset(sub) => {
            selected_sub_id == Some(sub.instance_id)
                && selected_path == Some(sub.asset_path.as_str())
        }
    });

    let Some(idx) = cur_idx else {
        return Some(select_item(items.get(0)));
    };

    if enter {
        if let ProjectDisplayItem::Main(asset) = items.get(idx) {
            return Some(ProjectAction::OpenAsset {
                asset: asset.clone(),
                from_search: search_active,
            });
        }
        return None;
    }

    if cols == 1 {
        if down {
            return Some(select_item(items.get((idx + 1).min(len - 1))));
        }
        if up {
            return Some(select_item(items.get(idx.saturating_sub(1))));
        }
        if right {
            if let ProjectDisplayItem::Main(asset) = items.get(idx)
                && asset.has_sub_assets
                && !expanded_sub_assets.contains(&asset.path)
            {
                return Some(ProjectAction::ToggleSubAssets(asset.path.clone()));
            }
            if idx + 1 < len {
                return Some(select_item(items.get(idx + 1)));
            }
        } else if left {
            match items.get(idx) {
                ProjectDisplayItem::Main(asset)
                    if asset.has_sub_assets && expanded_sub_assets.contains(&asset.path) =>
                {
                    return Some(ProjectAction::ToggleSubAssets(asset.path.clone()));
                }
                ProjectDisplayItem::SubAsset(sub) => {
                    return Some(ProjectAction::SelectAsset {
                        path: sub.asset_path.clone(),
                        sync_folder: None,
                    });
                }
                _ => {}
            }
        }
    } else {
        let next = if right {
            (idx + 1).min(len - 1)
        } else if left {
            idx.saturating_sub(1)
        } else if down {
            (idx + cols).min(len - 1)
        } else if up {
            idx.saturating_sub(cols)
        } else {
            return None;
        };
        return Some(select_item(items.get(next)));
    }
    None
}
