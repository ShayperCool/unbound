//! Unity-style Project Browser supporting both `Two Column Layout` (Favorites + collapsible
//! `Assets/` & `Packages/` folder tree on the left, tight dense icon tile grid or compact list
//! view on the right with smooth icon size slider) and `One Column Layout` (full inline
//! folder+file tree explorer), plus Unity 6000.0 leaf-name + `t:<type>` token search and
//! inline search scope chips (`In All`, `In Assets`, `In Packages`, `In Current Folder`).

mod actions;
mod navigation;
mod one_column;
mod paint;
mod search;
mod two_column;

#[cfg(test)]
mod tests;

#[allow(unused_imports)]
pub(crate) use one_column::OneColFlatRow;
pub(crate) use one_column::{OneColumnFlatCache, OneColumnTreeIndex};
#[allow(unused_imports)]
pub(crate) use two_column::{ProjectDisplayItem, build_project_display_items};

use self::{
    actions::{
        apply_project_action, effective_search_folder, effective_writable_folder,
        favorite_display_name, is_root_folder, show_create_asset_menu,
    },
    navigation::show_breadcrumbs,
    one_column::{build_one_column_index, show_one_column_body},
    paint::{
        ProjectIconKind, classify_asset_icon, paint_asset_drag_ghost, paint_asset_icon,
        paint_layout_toggle_button, paint_scope_chip,
    },
    search::collect_visible_assets,
    two_column::show_two_column_body,
};
use crate::{
    bridge::EditorBridge,
    state::{AssetEntry, EditorState, ProjectBrowserLayout, ProjectSearchScope, SubAssetEntry},
    widgets,
};
use egui::{Key, Margin, Sense, Stroke, Ui, vec2};
use std::sync::Arc;

const LIST_VIEW_THRESHOLD: f32 = 22.0;
const TILE_PAD: f32 = 4.0;
const TILE_LABEL_H: f32 = 15.0;
const LIST_ROW_H: f32 = 21.0;
const ONE_COL_ROW_H: f32 = 20.0;
const ONE_COL_INDENT: f32 = 14.0;

const FAV_MATERIALS: &str = "__fav::Material";
const FAV_MODELS: &str = "__fav::Model";
const FAV_PREFABS: &str = "__fav::Prefab";
const FAV_SCRIPTS: &str = "__fav::Script";
const FAV_SCENES: &str = "__fav::Scene";

const TYPE_FILTERS: &[&str] = &[
    "All",
    "Prefab",
    "Scene",
    "Script",
    "Material",
    "Texture",
    "Audio",
    "Shader",
    "Mesh",
    "Animation",
    "Font",
    "ScriptableObject",
    "Folder",
];

#[derive(Clone, PartialEq, Eq)]
struct VisibleAssetsCacheKey {
    assets_cache_version: u64,
    current_folder: String,
    search: String,
    type_filter: String,
    label_filter: String,
    search_scope: ProjectSearchScope,
    layout: ProjectBrowserLayout,
}

#[derive(Clone, Debug)]
struct InlineRenameState {
    source_path: String,
    draft_name: String,
    focus_requested: bool,
}

enum ProjectAction {
    NavigateFolder(String),
    ToggleFolderExpand(String),
    ExpandAllFolders,
    CollapseAllFolders,
    ToggleFavoriteFolder(String),
    SelectAsset {
        path: String,
        sync_folder: Option<String>,
    },
    SelectSubAsset(SubAssetEntry),
    ToggleSubAssets(String),
    OpenAsset {
        asset: AssetEntry,
        from_search: bool,
    },
    FindReferencesInScene {
        path: String,
        name: String,
    },
    StartCreate {
        kind: &'static str,
        folder: String,
    },
    BeginRename {
        path: String,
        current_name: String,
    },
    CommitRename {
        source_path: String,
        new_name: String,
    },
    CancelRename,
    MoveAsset {
        source_path: String,
        target_folder: String,
    },
    CopyPath(String),
    RevealInFileManager(String),
    RefreshAssets,
    ShowInInspector(String),
    Reimport(String),
    Duplicate(String),
    Delete(String),
}

pub(crate) fn panel_menu(ui: &mut Ui, state: &mut EditorState, bridge: &EditorBridge) {
    let mut actions = Vec::new();
    ui.checkbox(&mut state.project_show_path, "Show path bar");
    if state.project_layout == ProjectBrowserLayout::TwoColumn {
        ui.add(egui::Slider::new(&mut state.project_icon_size, 16.0..=96.0).text("Icon size"));
    }
    ui.set_min_width(156.0);
    if ui
        .radio_value(
            &mut state.project_layout,
            ProjectBrowserLayout::OneColumn,
            "One Column Layout",
        )
        .clicked()
    {
        ui.close();
    }
    if ui
        .radio_value(
            &mut state.project_layout,
            ProjectBrowserLayout::TwoColumn,
            "Two Column Layout",
        )
        .clicked()
    {
        ui.close();
    }
    ui.separator();
    if ui.button("Expand All Folders").clicked() {
        actions.push(ProjectAction::ExpandAllFolders);
        ui.close();
    }
    if ui.button("Collapse All Folders").clicked() {
        actions.push(ProjectAction::CollapseAllFolders);
        ui.close();
    }
    ui.separator();
    if ui.button("Refresh").clicked() {
        actions.push(ProjectAction::RefreshAssets);
        ui.close();
    }

    for action in actions {
        apply_project_action(action, ui.ctx(), state, bridge, &mut None);
    }
}

pub fn show(ui: &mut Ui, state: &mut EditorState, bridge: &EditorBridge) {
    let theme = state.theme.clone();
    let mut actions: Vec<ProjectAction> = Vec::new();

    let rename_state_id = ui.scope_id().with("project_inline_rename");
    let mut rename_state: Option<InlineRenameState> =
        ui.data_mut(|d| d.get_temp::<InlineRenameState>(rename_state_id));

    let hovered_state_id = ui.scope_id().with("project_hovered_asset");
    let prev_hovered_asset: Option<String> =
        ui.data_mut(|d| d.get_temp::<String>(hovered_state_id));
    let mut hovered_this_frame: Option<String> = None;

    let pointer_down = ui.input(|i| i.pointer.primary_down());
    let pointer_released = ui.input(|i| i.pointer.primary_released());
    if ui.input(|i| i.key_pressed(Key::Escape)) {
        state.project_drag_asset = None;
        state.project_drag_sub_asset = None;
        state.project_create_modal = None;
        rename_state = None;
    }

    // F2 starts inline rename for the currently selected non-root asset.
    if rename_state.is_none()
        && state.project_create_modal.is_none()
        && !ui.ctx().egui_wants_keyboard_input()
        && ui.input(|i| i.key_pressed(Key::F2))
        && let Some(sel) = state.selected_asset_path.as_deref()
        && !is_root_folder(sel)
    {
        let leaf = sel.rsplit('/').next().unwrap_or(sel).to_string();
        rename_state = Some(InlineRenameState {
            source_path: sel.to_string(),
            draft_name: leaf,
            focus_requested: false,
        });
    }

    let create_target_folder = effective_writable_folder(&state.project_current_folder);
    let active_drag = state.project_drag_asset.clone();
    let mut new_drag_asset: Option<String> = None;
    let mut new_drag_sub_asset: Option<SubAssetEntry> = None;
    let mut consumed_asset_drop = false;

    // 1. Top subbar: `+` create menu, Refresh, breadcrumbs, Type filter, Search, Layout toggle, `...`.
    egui::Panel::top(ui.scope_id().with("project_subbar"))
        .show_separator_line(false)
        .exact_size(crate::theme::BAR_HEIGHT)
        .frame(
            egui::Frame::NONE
                .fill(theme.panel_alt)
                .inner_margin(Margin::symmetric(8, 3)),
        )
        .show(ui, |ui| {
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;

                // Create `+` menu
                widgets::icon_menu(ui, &theme, widgets::IconKind::Plus, "Create", true, |ui| {
                    show_create_asset_menu(ui, &create_target_folder, &mut actions);
                })
                .response
                .on_hover_text("Create Asset");

                let (rule, _) =
                    ui.allocate_exact_size(vec2(crate::theme::DIVIDER, 16.), Sense::hover());
                ui.painter().rect_filled(rule, 0., theme.border_strong);
                if widgets::small_action(
                    ui,
                    &theme,
                    widgets::IconKind::Refresh,
                    "Refresh AssetDatabase",
                    false,
                )
                .clicked()
                {
                    actions.push(ProjectAction::RefreshAssets);
                }

                // Right-aligned controls: `...` menu, 1-Col/2-Col toggle, Search box, Type filter
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;

                    // Compact vector layout toggle button (1-Col / 2-Col)
                    if paint_layout_toggle_button(ui, &theme, state.project_layout).clicked() {
                        state.project_layout = match state.project_layout {
                            ProjectBrowserLayout::TwoColumn => ProjectBrowserLayout::OneColumn,
                            ProjectBrowserLayout::OneColumn => ProjectBrowserLayout::TwoColumn,
                        };
                    }

                    ui.allocate_ui_with_layout(
                        vec2(
                            (ui.available_width() * 0.28).clamp(120., 240.),
                            crate::theme::FIELD_HEIGHT,
                        ),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            widgets::search_field(
                                ui,
                                &theme,
                                &mut state.project_search,
                                "Search Project",
                            );
                        },
                    )
                    .response
                    .on_hover_text("Filter by name, type (t:Material), or label (l:Label)");

                    // Search by Label (`l:`) dropdown
                    let current_label_text = if state.project_label_filter.is_empty() {
                        "l:".to_owned()
                    } else {
                        format!("l:{}", state.project_label_filter)
                    };
                    widgets::toolbar_menu(ui, &theme, None, &current_label_text, false, |ui| {
                        let mut known_labels: Vec<String> = state
                            .assets
                            .iter()
                            .flat_map(|a| a.labels.iter().cloned())
                            .collect();
                        known_labels.sort();
                        known_labels.dedup();
                        if ui
                            .selectable_label(state.project_label_filter.is_empty(), "All Labels")
                            .clicked()
                        {
                            state.project_label_filter.clear();
                            ui.close();
                        }
                        if known_labels.is_empty() {
                            ui.label(
                                egui::RichText::new("No asset labels")
                                    .size(10.5)
                                    .color(theme.text_3),
                            );
                        } else {
                            ui.separator();
                            for lbl in &known_labels {
                                let selected = state.project_label_filter == *lbl;
                                if ui.selectable_label(selected, lbl).clicked() {
                                    state.project_label_filter = lbl.clone();
                                    ui.close();
                                }
                            }
                        }
                    });

                    let current_type_label = if state.project_type_filter.is_empty() {
                        "All"
                    } else {
                        state.project_type_filter.as_str()
                    };
                    let current_type_label = current_type_label.to_owned();
                    widgets::toolbar_menu(ui, &theme, None, &current_type_label, false, |ui| {
                        for &tf in TYPE_FILTERS {
                            let stored = if tf == "All" { "" } else { tf };
                            let selected = state.project_type_filter == stored;
                            if ui.selectable_label(selected, tf).clicked() {
                                state.project_type_filter = stored.to_string();
                            }
                        }
                    });

                    // Remaining width on the left: clickable breadcrumbs
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 5.0;
                        let crumb_folder = if state.project_layout
                            == ProjectBrowserLayout::OneColumn
                            && state.project_current_folder.starts_with("__fav::")
                        {
                            "Assets"
                        } else {
                            state.project_current_folder.as_str()
                        };
                        show_breadcrumbs(ui, &theme, crumb_folder, &mut actions);
                    });
                });
            });
        });

    let search_active = !state.project_search.trim().is_empty()
        || !state.project_type_filter.is_empty()
        || !state.project_label_filter.is_empty();

    // Cache visible/filtered assets, invalidating whenever assets, folder, query, type, label, scope, or layout changes.
    let cache_id = ui.scope_id().with("project_visible_cache_v3");
    let visible_entries: Arc<Vec<AssetEntry>> =
        if state.project_layout == ProjectBrowserLayout::OneColumn && !search_active {
            Arc::new(Vec::new())
        } else {
            let cache_key = VisibleAssetsCacheKey {
                assets_cache_version: state.assets_cache_version,
                current_folder: state.project_current_folder.clone(),
                search: state.project_search.clone(),
                type_filter: state.project_type_filter.clone(),
                label_filter: state.project_label_filter.clone(),
                search_scope: state.project_search_scope,
                layout: state.project_layout,
            };
            ui.data_mut(|d| {
                if let Some((prev_key, cached)) =
                    d.get_temp::<(VisibleAssetsCacheKey, Arc<Vec<AssetEntry>>)>(cache_id)
                    && prev_key == cache_key
                {
                    return cached;
                }
                let fresh = Arc::new(collect_visible_assets(
                    state,
                    &state.project_folder_children,
                ));
                d.insert_temp(cache_id, (cache_key, fresh.clone()));
                fresh
            })
        };

    // 1b. Inline Unity-style Search Scope bar (shown whenever search or type filter is active).
    if search_active {
        egui::Panel::top(ui.scope_id().with("project_search_scope_bar"))
            .show_separator_line(false)
            .exact_size(24.0)
            .frame(
                egui::Frame::NONE
                    .fill(theme.panel_alt)
                    .stroke(Stroke::new(1.0, theme.border))
                    .inner_margin(Margin::symmetric(8, 2)),
            )
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    ui.label(
                        egui::RichText::new("Search:")
                            .size(10.5)
                            .color(theme.text_3),
                    );
                    let cur_scope_folder = effective_search_folder(&state.project_current_folder);
                    for scope in ProjectSearchScope::ALL {
                        let active = state.project_search_scope == scope;
                        let mut resp = paint_scope_chip(ui, &theme, scope.display_name(), active);
                        if scope == ProjectSearchScope::CurrentFolder {
                            resp = resp.on_hover_text(format!("Search inside {cur_scope_folder}/"));
                        }
                        if resp.clicked() {
                            state.project_search_scope = scope;
                        }
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        if ui
                            .add(
                                egui::Button::new(
                                    egui::RichText::new("Clear").size(10.0).color(theme.text_2),
                                )
                                .fill(theme.elevated)
                                .stroke(Stroke::new(1.0, theme.border))
                                .corner_radius(theme.small_radius()),
                            )
                            .clicked()
                        {
                            state.project_search.clear();
                            state.project_type_filter.clear();
                            state.project_label_filter.clear();
                        }
                        let n = visible_entries.len();
                        let count_label = if n == 1 {
                            "1 item".to_string()
                        } else {
                            format!("{n} items")
                        };
                        ui.label(
                            egui::RichText::new(count_label)
                                .size(10.0)
                                .color(theme.text_3),
                        );
                    });
                });
            });
    }

    // The optional path strip and icon sizing are controlled by the panel menu.
    if state.project_show_path {
        // 2. Bottom bar: selected/hovered asset full relative path on left + icon size slider on right.
        egui::Panel::bottom(ui.scope_id().with("project_bottombar"))
            .show_separator_line(false)
            .exact_size(24.0)
            .frame(
                egui::Frame::NONE
                    .fill(theme.chrome)
                    .stroke(Stroke::new(1.0, theme.border))
                    .inner_margin(Margin::symmetric(8, 2)),
            )
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        if state.project_layout == ProjectBrowserLayout::TwoColumn {
                            ui.spacing_mut().slider_width = 92.0;
                            ui.add(
                                egui::Slider::new(&mut state.project_icon_size, 16.0..=96.0)
                                    .show_value(false),
                            )
                            .on_hover_text("Icon size (<= 22 switches to compact list view)");

                            let mode_label = if state.project_icon_size <= LIST_VIEW_THRESHOLD {
                                "List"
                            } else {
                                "Grid"
                            };
                            ui.label(
                                egui::RichText::new(mode_label)
                                    .size(10.0)
                                    .color(theme.text_3),
                            );
                        } else {
                            let mode_label = if search_active { "Search" } else { "Tree" };
                            ui.label(
                                egui::RichText::new(mode_label)
                                    .size(10.0)
                                    .color(theme.text_3),
                            );
                        }

                        // Left side: hovered or selected asset's full relative path (with tooltip)
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            let active_path = prev_hovered_asset
                                .as_deref()
                                .or(state.selected_asset_path.as_deref());
                            let display_path = active_path.unwrap_or_else(|| {
                                favorite_display_name(&state.project_current_folder)
                            });
                            let icon_kind = if let Some(p) = active_path {
                                if let Some(entry) = state.find_asset_by_path(p) {
                                    classify_asset_icon(
                                        &entry.asset_type,
                                        &entry.path,
                                        entry.is_folder,
                                    )
                                } else if state.project_folder_children.contains_key(p)
                                    || is_root_folder(p)
                                {
                                    ProjectIconKind::Folder
                                } else {
                                    classify_asset_icon("", p, false)
                                }
                            } else {
                                ProjectIconKind::Folder
                            };
                            let (ic_rect, _) =
                                ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
                            if ui.is_rect_visible(ic_rect) {
                                paint_asset_icon(ui.painter(), ic_rect, icon_kind, &theme);
                            }
                            let text_col = if prev_hovered_asset.is_some() {
                                theme.text
                            } else {
                                theme.text_2
                            };
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(display_path).size(11.0).color(text_col),
                                )
                                .truncate(),
                            )
                            .on_hover_text(display_path);
                        });
                    });
                });
            });
    }
    // 3. Layout body: Two Column vs One Column.
    match state.project_layout {
        ProjectBrowserLayout::TwoColumn => {
            show_two_column_body(
                ui,
                &theme,
                state,
                bridge,
                &visible_entries,
                search_active,
                &create_target_folder,
                active_drag.as_deref(),
                pointer_released,
                &mut rename_state,
                &mut hovered_this_frame,
                &mut actions,
                &mut new_drag_asset,
                &mut new_drag_sub_asset,
                &mut consumed_asset_drop,
            );
        }
        ProjectBrowserLayout::OneColumn => {
            let tree_cache_id = ui.scope_id().with("project_one_col_index");
            let one_col_index: Arc<OneColumnTreeIndex> = ui.data_mut(|d| {
                if let Some((ver, cached)) =
                    d.get_temp::<(u64, Arc<OneColumnTreeIndex>)>(tree_cache_id)
                    && ver == state.assets_cache_version
                {
                    return cached;
                }
                let built = Arc::new(build_one_column_index(
                    &state.assets,
                    &state.project_folder_children,
                ));
                d.insert_temp(tree_cache_id, (state.assets_cache_version, built.clone()));
                built
            });

            show_one_column_body(
                ui,
                &theme,
                state,
                bridge,
                &one_col_index,
                &visible_entries,
                search_active,
                &create_target_folder,
                active_drag.as_deref(),
                pointer_released,
                &mut rename_state,
                &mut hovered_this_frame,
                &mut actions,
                &mut new_drag_asset,
                &mut new_drag_sub_asset,
                &mut consumed_asset_drop,
            );
        }
    }

    // Persist hovered asset path for the bottom bar (repaints immediately on change).
    if hovered_this_frame != prev_hovered_asset {
        ui.data_mut(|d| match &hovered_this_frame {
            Some(p) => {
                d.insert_temp(hovered_state_id, p.clone());
            }
            None => {
                d.remove::<String>(hovered_state_id);
            }
        });
        ui.ctx().request_repaint();
    }

    // Manage asset & sub-asset drag state (order-independent with Hierarchy/Inspector drop handling).
    if let Some(sub) = new_drag_sub_asset {
        state.project_drag_sub_asset = Some(sub);
        state.project_drag_asset = None;
    } else if let Some(path) = new_drag_asset {
        state.project_drag_asset = Some(path);
        state.project_drag_sub_asset = None;
    } else if consumed_asset_drop || (!pointer_down && !pointer_released) {
        state.project_drag_asset = None;
        state.project_drag_sub_asset = None;
    }

    if let Some(drag_sub) = state.project_drag_sub_asset.as_ref()
        && let Some(pos) = ui.ctx().pointer_latest_pos()
    {
        let drag_icon = classify_asset_icon(&drag_sub.type_name, &drag_sub.asset_path, false);
        let label = format!("{} ({})", drag_sub.name, drag_sub.short_type);
        paint_asset_drag_ghost(ui.ctx(), &theme, pos, &label, drag_icon);
    } else if let Some(drag_path) = state.project_drag_asset.as_deref()
        && let Some(pos) = ui.ctx().pointer_latest_pos()
    {
        let label = drag_path.rsplit('/').next().unwrap_or(drag_path);
        let drag_icon = state
            .find_asset_by_path(drag_path)
            .map(|a| classify_asset_icon(&a.asset_type, &a.path, a.is_folder))
            .unwrap_or_else(|| {
                if state.project_folder_children.contains_key(drag_path) {
                    ProjectIconKind::Folder
                } else {
                    classify_asset_icon("", drag_path, false)
                }
            });
        paint_asset_drag_ghost(ui.ctx(), &theme, pos, label, drag_icon);
    }

    // Apply collected actions.
    for action in actions {
        apply_project_action(action, ui.ctx(), state, bridge, &mut rename_state);
    }

    // Persist inline rename state in egui temp memory.
    ui.data_mut(|d| match rename_state {
        Some(rs) => {
            d.insert_temp(rename_state_id, rs);
        }
        None => {
            d.remove::<InlineRenameState>(rename_state_id);
        }
    });
}
