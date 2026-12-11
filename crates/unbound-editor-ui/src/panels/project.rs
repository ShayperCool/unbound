//! Unity-style Project Browser supporting both `Two Column Layout` (Favorites + collapsible
//! `Assets/` & `Packages/` folder tree on the left, tight dense icon tile grid or compact list
//! view on the right with smooth icon size slider) and `One Column Layout` (full inline
//! folder+file tree explorer), plus Unity 6000.0 leaf-name + `t:<type>` token search and
//! inline search scope chips (`In All`, `In Assets`, `In Packages`, `In Current Folder`).

use crate::{
    bridge::{EditorBridge, RequestTag},
    layout::EditorTab,
    state::{AssetEntry, EditorState, ProjectBrowserLayout, ProjectSearchScope},
    theme::Theme,
    widgets,
};
use egui::{
    Align2, Color32, CornerRadius, FontId, Key, Margin, Pos2, Rect, Response, Sense, Stroke, Ui,
    pos2, vec2,
};
use serde_json::json;
use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
};

const LIST_VIEW_THRESHOLD: f32 = 22.0;
const TILE_PAD: f32 = 4.0;
const TILE_LABEL_H: f32 = 15.0;
const LIST_ROW_H: f32 = 21.0;
const ONE_COL_ROW_H: f32 = 20.0;
const ONE_COL_INDENT: f32 = 14.0;

const FAV_PREFABS: &str = "__fav::Prefab";
const FAV_MATERIALS: &str = "__fav::Material";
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
    search_scope: ProjectSearchScope,
    layout: ProjectBrowserLayout,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct ParsedSearchQuery {
    type_tokens: Vec<String>,
    label_tokens: Vec<String>,
    name_tokens: Vec<String>,
}

impl ParsedSearchQuery {
    fn parse(raw: &str) -> Self {
        let mut type_tokens = Vec::new();
        let mut label_tokens = Vec::new();
        let mut name_tokens = Vec::new();
        for token in raw.split_whitespace() {
            if token.len() >= 2 && token[..2].eq_ignore_ascii_case("t:") {
                let ty = token[2..].trim().to_ascii_lowercase();
                if !ty.is_empty() {
                    type_tokens.push(ty);
                }
            } else if token.len() >= 2 && token[..2].eq_ignore_ascii_case("l:") {
                let lbl = token[2..].trim().to_ascii_lowercase();
                if !lbl.is_empty() {
                    label_tokens.push(lbl);
                }
            } else {
                let lower = token.to_ascii_lowercase();
                if !lower.is_empty() {
                    name_tokens.push(lower);
                }
            }
        }
        Self {
            type_tokens,
            label_tokens,
            name_tokens,
        }
    }

    fn is_empty(&self) -> bool {
        self.type_tokens.is_empty() && self.label_tokens.is_empty() && self.name_tokens.is_empty()
    }
}

/// Cached pre-sorted folder/file adjacency for zero-scan O(visible) `OneColumn` tree drawing.
struct OneColumnTreeIndex {
    subfolders: BTreeMap<String, Vec<String>>,
    files: BTreeMap<String, Vec<AssetEntry>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ProjectIconKind {
    Folder,
    FolderOpen,
    FolderFavorite,
    Scene,
    Prefab,
    Script,
    Material,
    Texture,
    Audio,
    Shader,
    Mesh,
    Animation,
    Animator,
    Font,
    ScriptableObject,
    Asset,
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
    OpenAsset {
        asset: AssetEntry,
        from_search: bool,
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
    let mut consumed_asset_drop = false;

    // 1. Top subbar: `+` create menu, Refresh, breadcrumbs, Type filter, Search, Layout toggle, `...`.
    egui::Panel::top(ui.scope_id().with("project_subbar"))
        .exact_size(28.0)
        .frame(
            egui::Frame::NONE
                .fill(theme.chrome)
                .stroke(Stroke::new(1.0, theme.border))
                .inner_margin(Margin::symmetric(6, 3)),
        )
        .show(ui, |ui| {
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;

                // Create `+` menu
                ui.menu_button(
                    egui::RichText::new("+")
                        .size(13.0)
                        .strong()
                        .color(theme.text),
                    |ui| {
                        show_create_asset_menu(ui, &create_target_folder, &mut actions);
                    },
                )
                .response
                .on_hover_text("Create Asset");

                // Refresh button
                if ui
                    .add(
                        egui::Button::new(
                            egui::RichText::new("Refresh")
                                .size(11.0)
                                .color(theme.text_2),
                        )
                        .fill(theme.elevated)
                        .stroke(Stroke::new(1.0, theme.border))
                        .corner_radius(theme.small_radius()),
                    )
                    .on_hover_text("Refresh AssetDatabase")
                    .clicked()
                {
                    actions.push(ProjectAction::RefreshAssets);
                }

                // Right-aligned controls: `...` menu, 1-Col/2-Col toggle, Search box, Type filter
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;

                    // `...` overflow menu with One Column / Two Column radio items
                    ui.menu_button(
                        egui::RichText::new("...")
                            .size(11.5)
                            .strong()
                            .color(theme.text_2),
                        |ui| {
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
                        },
                    )
                    .response
                    .on_hover_text("Project Browser Options");

                    // Compact vector layout toggle button (1-Col / 2-Col)
                    if paint_layout_toggle_button(ui, &theme, state.project_layout).clicked() {
                        state.project_layout = match state.project_layout {
                            ProjectBrowserLayout::TwoColumn => ProjectBrowserLayout::OneColumn,
                            ProjectBrowserLayout::OneColumn => ProjectBrowserLayout::TwoColumn,
                        };
                    }

                    ui.allocate_ui_with_layout(
                        vec2(150.0, 20.0),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            widgets::search_field(
                                ui,
                                &theme,
                                &mut state.project_search,
                                "Search (e.g. t:Scene)...",
                            );
                        },
                    );

                    let current_type_label = if state.project_type_filter.is_empty() {
                        "All"
                    } else {
                        state.project_type_filter.as_str()
                    };
                    egui::ComboBox::from_id_salt(ui.scope_id().with("project_type_filter"))
                        .width(82.0)
                        .selected_text(
                            egui::RichText::new(current_type_label)
                                .size(11.0)
                                .color(theme.text),
                        )
                        .show_ui(ui, |ui| {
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
                        ui.spacing_mut().item_spacing.x = 2.0;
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

    let search_active =
        !state.project_search.trim().is_empty() || !state.project_type_filter.is_empty();

    // Cache visible/filtered assets, invalidating whenever assets, folder, query, type, scope, or layout changes.
    let cache_id = ui.scope_id().with("project_visible_cache_v2");
    let visible_entries: Arc<Vec<AssetEntry>> =
        if state.project_layout == ProjectBrowserLayout::OneColumn && !search_active {
            Arc::new(Vec::new())
        } else {
            let cache_key = VisibleAssetsCacheKey {
                assets_cache_version: state.assets_cache_version,
                current_folder: state.project_current_folder.clone(),
                search: state.project_search.clone(),
                type_filter: state.project_type_filter.clone(),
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

    // 2. Bottom bar: selected/hovered asset full relative path on left + icon size slider on right.
    egui::Panel::bottom(ui.scope_id().with("project_bottombar"))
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
                            if let Some(entry) = state.assets.iter().find(|a| a.path == p) {
                                classify_asset_icon(&entry.asset_type, &entry.path, entry.is_folder)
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
                        let (ic_rect, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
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

    // Manage asset drag state (order-independent with Hierarchy `.prefab` drop handling).
    if let Some(path) = new_drag_asset {
        state.project_drag_asset = Some(path);
    } else if consumed_asset_drop || (!pointer_down && !pointer_released) {
        state.project_drag_asset = None;
    }

    if let Some(drag_path) = state.project_drag_asset.as_deref()
        && let Some(pos) = ui.ctx().pointer_latest_pos()
    {
        let label = drag_path.rsplit('/').next().unwrap_or(drag_path);
        let drag_icon = state
            .assets
            .iter()
            .find(|a| a.path == drag_path)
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

#[allow(clippy::too_many_arguments)]
fn show_two_column_body(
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
    consumed_asset_drop: &mut bool,
) {
    // Left sidebar: Favorites + collapsible `Assets/` and `Packages/` folder tree.
    egui::Panel::left(ui.scope_id().with("project_sidebar"))
        .resizable(true)
        .default_size(168.0)
        .min_size(120.0)
        .max_size(320.0)
        .frame(
            egui::Frame::NONE
                .fill(theme.panel_alt)
                .stroke(Stroke::new(1.0, theme.border))
                .inner_margin(Margin::symmetric(0, 4)),
        )
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .id_salt("project_sidebar_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;

                    sidebar_section_header(ui, theme, "Favorites");

                    for (key, label, icon) in [
                        (FAV_PREFABS, "All Prefabs", ProjectIconKind::Prefab),
                        (FAV_MATERIALS, "All Materials", ProjectIconKind::Material),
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
                                actions
                                    .push(ProjectAction::ToggleFavoriteFolder(fav_folder.clone()));
                                ui.close();
                            }
                        });
                    }

                    ui.add_space(6.0);
                    ui.painter().line_segment(
                        [
                            pos2(ui.cursor().left() + 8.0, ui.cursor().top()),
                            pos2(
                                ui.cursor().left() + ui.available_width() - 8.0,
                                ui.cursor().top(),
                            ),
                        ],
                        Stroke::new(1.0, theme.border_subtle),
                    );
                    ui.add_space(4.0);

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

    // Right content area: inline create/rename bars + grid/list view of visible assets.
    let is_list_mode = state.project_icon_size <= LIST_VIEW_THRESHOLD;
    egui::CentralPanel::default()
        .frame(
            egui::Frame::NONE
                .fill(theme.panel)
                .inner_margin(Margin::same(4)),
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
            egui::ScrollArea::vertical()
                .id_salt("project_content_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    if visible_entries.is_empty() {
                        ui.add_space(24.0);
                        ui.vertical_centered(|ui| {
                            let msg = if search_active {
                                "No matching assets"
                            } else {
                                "This folder is empty"
                            };
                            ui.label(egui::RichText::new(msg).size(11.5).color(theme.text_3));
                        });
                    } else if is_list_mode {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        let sel_path = state.selected_asset_path.as_deref();
                        for (idx, asset) in visible_entries.iter().enumerate() {
                            let is_selected = sel_path == Some(asset.path.as_str());
                            let is_drop_target = asset.is_folder
                                && active_drag
                                    .is_some_and(|src| can_move_asset_into(src, &asset.path));
                            let resp = paint_list_row(
                                ui,
                                theme,
                                asset,
                                idx,
                                is_selected,
                                search_active,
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
                                    search_active,
                                    false,
                                    actions,
                                    new_drag_asset,
                                );
                            }
                        }
                    } else {
                        // Tight, dense icon tile grid with zero horizontal overflow.
                        let s = state.project_icon_size;
                        let gap = 4.0;
                        let avail_w = (ui.available_width() - 2.0).max(48.0);
                        let base_tile_w = (s + TILE_PAD * 2.0 + 8.0).clamp(52.0, avail_w);
                        let cols =
                            (((avail_w + gap) / (base_tile_w + gap)).floor() as usize).max(1);
                        let max_col_w =
                            (avail_w - gap * (cols.saturating_sub(1) as f32)) / cols as f32;
                        let tile_w = base_tile_w.min(max_col_w).max(40.0);
                        let tile_h = (s * 0.90).max(24.0) + TILE_LABEL_H + TILE_PAD * 2.0;
                        let sel_path = state.selected_asset_path.as_deref();

                        ui.spacing_mut().item_spacing = vec2(gap, gap);
                        for chunk in visible_entries.chunks(cols) {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = gap;
                                for asset in chunk {
                                    let is_selected = sel_path == Some(asset.path.as_str());
                                    let is_drop_target = asset.is_folder
                                        && active_drag.is_some_and(|src| {
                                            can_move_asset_into(src, &asset.path)
                                        });
                                    let resp = paint_dense_tile(
                                        ui,
                                        theme,
                                        asset,
                                        vec2(tile_w, tile_h),
                                        is_selected,
                                        is_drop_target,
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
                            });
                        }
                    }

                    // Background context menu below items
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
        });
}

#[allow(clippy::too_many_arguments)]
fn show_one_column_body(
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
            egui::ScrollArea::vertical()
                .id_salt("project_one_col_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;

                    if search_active {
                        if visible_entries.is_empty() {
                            ui.add_space(24.0);
                            ui.vertical_centered(|ui| {
                                ui.label(
                                    egui::RichText::new("No matching assets")
                                        .size(11.5)
                                        .color(theme.text_3),
                                );
                            });
                        } else {
                            let sel_path = state.selected_asset_path.as_deref();
                            for (idx, asset) in visible_entries.iter().enumerate() {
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
                        }
                    } else {
                        let roots = project_roots(&state.project_folder_children, &state.assets);
                        let mut ctx = OneColTreeCtx {
                            theme,
                            index,
                            expanded: &state.project_expanded_folders,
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
                        for root in roots {
                            draw_one_col_folder_node(ui, root, 0, &mut ctx);
                        }
                    }

                    // Background context menu below tree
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
                    });
                });
        });
}

struct OneColTreeCtx<'a> {
    theme: &'a Theme,
    index: &'a OneColumnTreeIndex,
    expanded: &'a HashSet<String>,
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

fn draw_one_col_folder_node<'a>(
    ui: &mut Ui,
    folder_path: &str,
    depth: usize,
    ctx: &mut OneColTreeCtx<'a>,
) {
    let index: &'a OneColumnTreeIndex = ctx.index;
    let child_folders: &'a [String] = index
        .subfolders
        .get(folder_path)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let child_files: &'a [AssetEntry] = index
        .files
        .get(folder_path)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let has_children = !child_folders.is_empty() || !child_files.is_empty();
    let is_expanded = ctx.expanded.contains(folder_path);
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

    if has_children && is_expanded {
        for sub in child_folders {
            draw_one_col_folder_node(ui, sub, depth + 1, ctx);
        }
        for file in child_files {
            draw_one_col_file_row(ui, file, depth + 1, ctx);
        }
    }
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

fn show_create_asset_menu(ui: &mut Ui, target_folder: &str, actions: &mut Vec<ProjectAction>) {
    for (label, kind) in [
        ("Folder", "folder"),
        ("C# Script", "script"),
        ("Material", "material"),
        ("Scene", "scene"),
    ] {
        if ui.button(label).clicked() {
            actions.push(ProjectAction::StartCreate {
                kind,
                folder: target_folder.to_string(),
            });
            ui.close();
        }
    }
}

fn show_create_inline_bar(
    ui: &mut Ui,
    theme: &Theme,
    state: &mut EditorState,
    bridge: &EditorBridge,
    target_folder: &str,
) {
    let mut commit = false;
    let mut cancel = false;
    let Some((kind, name)) = state.project_create_modal.as_mut() else {
        return;
    };
    let kind_label = match kind.as_str() {
        "folder" => "Folder",
        "script" => "C# Script",
        "material" => "Material",
        "scene" => "Scene",
        _ => "Asset",
    };

    egui::Frame::NONE
        .fill(theme.elevated)
        .stroke(Stroke::new(1.0, theme.sem_prefab))
        .corner_radius(theme.small_radius())
        .inner_margin(Margin::symmetric(8, 5))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(format!("New {kind_label} in {target_folder}/"))
                        .size(11.0)
                        .color(theme.text_2),
                );
                let te = ui.add(
                    egui::TextEdit::singleline(name)
                        .frame(egui::Frame::NONE)
                        .font(FontId::proportional(11.5))
                        .desired_width(170.0),
                );
                if !te.has_focus() {
                    te.request_focus();
                }
                if ui.input(|i| i.key_pressed(Key::Enter)) {
                    commit = true;
                }
                if ui.input(|i| i.key_pressed(Key::Escape)) {
                    cancel = true;
                }
                if ui.button("Create").clicked() {
                    commit = true;
                }
                if ui.button("Cancel").clicked() {
                    cancel = true;
                }
            });
        });

    if cancel {
        state.project_create_modal = None;
    } else if commit {
        if let Some((kind, raw_name)) = state.project_create_modal.take() {
            let trimmed = raw_name.trim();
            if !trimmed.is_empty() {
                submit_asset_create(&kind, target_folder, trimmed, state, bridge);
            }
        }
    }
}

fn show_rename_inline_bar(
    ui: &mut Ui,
    theme: &Theme,
    rename_state: &mut Option<InlineRenameState>,
    actions: &mut Vec<ProjectAction>,
) {
    let Some(rs) = rename_state.as_mut() else {
        return;
    };
    let mut commit = false;
    let mut cancel = false;
    let old_leaf = rs
        .source_path
        .rsplit('/')
        .next()
        .unwrap_or(&rs.source_path)
        .to_string();

    egui::Frame::NONE
        .fill(theme.elevated)
        .stroke(Stroke::new(1.0, theme.sem_prefab))
        .corner_radius(theme.small_radius())
        .inner_margin(Margin::symmetric(8, 5))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(format!("Rename {old_leaf}:"))
                        .size(11.0)
                        .color(theme.text_2),
                );
                let te = ui.add(
                    egui::TextEdit::singleline(&mut rs.draft_name)
                        .frame(egui::Frame::NONE)
                        .font(FontId::proportional(11.5))
                        .desired_width(180.0),
                );
                if !rs.focus_requested {
                    te.request_focus();
                    rs.focus_requested = true;
                }
                if ui.input(|i| i.key_pressed(Key::Enter)) {
                    commit = true;
                }
                if ui.input(|i| i.key_pressed(Key::Escape)) {
                    cancel = true;
                }
                if ui.button("Rename").clicked() {
                    commit = true;
                }
                if ui.button("Cancel").clicked() {
                    cancel = true;
                }
            });
        });

    if cancel {
        actions.push(ProjectAction::CancelRename);
    } else if commit {
        actions.push(ProjectAction::CommitRename {
            source_path: rs.source_path.clone(),
            new_name: rs.draft_name.clone(),
        });
    }
}

fn paint_inline_rename_editor(
    ui: &mut Ui,
    rect: Rect,
    rename_state: &mut Option<InlineRenameState>,
    actions: &mut Vec<ProjectAction>,
) {
    let Some(rs) = rename_state.as_mut() else {
        return;
    };
    let edit_id = ui.scope_id().with(("project_row_rename", &rs.source_path));
    let mut child_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect.shrink2(vec2(0.0, 1.0)))
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    let te = child_ui.add(
        egui::TextEdit::singleline(&mut rs.draft_name)
            .id(edit_id)
            .frame(egui::Frame::NONE)
            .font(FontId::proportional(11.5))
            .desired_width(rect.width().max(24.0)),
    );
    if !rs.focus_requested {
        te.request_focus();
        rs.focus_requested = true;
    }
    if ui.input(|i| i.key_pressed(Key::Escape)) {
        actions.push(ProjectAction::CancelRename);
    } else if ui.input(|i| i.key_pressed(Key::Enter)) || te.lost_focus() {
        actions.push(ProjectAction::CommitRename {
            source_path: rs.source_path.clone(),
            new_name: rs.draft_name.clone(),
        });
    }
}

fn submit_asset_create(
    kind: &str,
    folder: &str,
    name: &str,
    state: &mut EditorState,
    bridge: &EditorBridge,
) {
    match kind {
        "folder" => {
            let path = format!("{folder}/{name}");
            bridge.mutate(
                "asset_create",
                json!({ "kind": "folder", "path": path }),
                "Create Folder",
                false,
                false,
                true,
            );
            state.project_expanded_folders.insert(folder.to_string());
        }
        "script" => {
            let file_name = if name.ends_with(".cs") {
                name.to_string()
            } else {
                format!("{name}.cs")
            };
            let path = format!("{folder}/{file_name}");
            bridge.mutate(
                "asset_create",
                json!({ "kind": "script", "path": path }),
                "Create C# Script",
                false,
                false,
                true,
            );
        }
        "material" => {
            let file_name = if name.ends_with(".mat") {
                name.to_string()
            } else {
                format!("{name}.mat")
            };
            let path = format!("{folder}/{file_name}");
            bridge.mutate(
                "asset_create",
                json!({ "kind": "material", "path": path, "shader": "Standard" }),
                "Create Material",
                false,
                false,
                true,
            );
        }
        "scene" => {
            let file_name = if name.ends_with(".unity") {
                name.to_string()
            } else {
                format!("{name}.unity")
            };
            let path = format!("{folder}/{file_name}");
            let scene_yaml = "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!29 &1\nOcclusionCullingSettings:\n  m_ObjectHideFlags: 0\n";
            bridge.mutate(
                "asset_create",
                json!({ "kind": "text", "path": path, "contents": scene_yaml }),
                "Create Scene",
                false,
                false,
                true,
            );
        }
        _ => {}
    }
    state.toast(format!("Creating {name}..."));
}

fn show_breadcrumbs(
    ui: &mut Ui,
    theme: &Theme,
    current_folder: &str,
    actions: &mut Vec<ProjectAction>,
) {
    if current_folder.starts_with("__fav::") {
        ui.label(
            egui::RichText::new("Favorites")
                .size(11.0)
                .color(theme.text_3),
        );
        ui.label(egui::RichText::new("/").size(11.0).color(theme.text_3));
        ui.label(
            egui::RichText::new(favorite_display_name(current_folder))
                .size(11.0)
                .strong()
                .color(theme.text),
        );
        return;
    }

    let parts: Vec<&str> = current_folder
        .split('/')
        .filter(|s| !s.is_empty())
        .collect();
    let mut accum = String::new();
    for (idx, part) in parts.iter().enumerate() {
        if idx > 0 {
            ui.label(egui::RichText::new("/").size(10.5).color(theme.text_3));
            accum.push('/');
        }
        accum.push_str(part);
        let is_last = idx + 1 == parts.len();
        let text = if is_last {
            egui::RichText::new(*part)
                .size(11.0)
                .strong()
                .color(theme.text)
        } else {
            egui::RichText::new(*part).size(11.0).color(theme.text_2)
        };
        let resp = ui.add(egui::Button::new(text).frame(false));
        if resp.clicked() && !is_last {
            actions.push(ProjectAction::NavigateFolder(accum.clone()));
        }
    }
}

fn sidebar_section_header(ui: &mut Ui, theme: &Theme, title: &str) {
    let (rect, _) =
        ui.allocate_exact_size(vec2(ui.available_width().max(1.0), 20.0), Sense::hover());
    if ui.is_rect_visible(rect) {
        ui.painter().text(
            pos2(rect.left() + 10.0, rect.center().y),
            Align2::LEFT_CENTER,
            title,
            FontId::proportional(10.0),
            theme.text_3,
        );
    }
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
    let icon = if is_expanded || is_selected {
        ProjectIconKind::FolderOpen
    } else {
        ProjectIconKind::Folder
    };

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

    let indent = 6.0 + (depth as f32) * 12.0;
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
    let (rect, resp) = ui.allocate_exact_size(vec2(avail_w, 21.0), Sense::click());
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

        let indent = 6.0 + (depth as f32) * 12.0;
        let chev_center = pos2(rect.left() + indent + 6.0, rect.center().y);
        if has_children {
            let tri_col = if resp.hovered() || is_selected {
                theme.text_2
            } else {
                theme.text_3
            };
            paint_disclosure_triangle(painter, chev_center, is_expanded, tri_col);
        }
        let icon_x = if has_children || depth > 0 {
            rect.left() + indent + 21.0
        } else {
            rect.left() + 17.0
        };
        paint_asset_icon(
            painter,
            Rect::from_center_size(pos2(icon_x, rect.center().y), vec2(15.0, 15.0)),
            icon,
            theme,
        );

        let text_left = icon_x + 11.0;
        let text_rect = Rect::from_min_max(
            pos2(text_left, rect.top()),
            pos2((rect.right() - 6.0).max(text_left + 12.0), rect.bottom()),
        );
        let text_col = if is_selected {
            theme.text
        } else {
            theme.text_2
        };
        let galley =
            painter.layout_no_wrap(label.to_string(), FontId::proportional(11.0), text_col);
        painter.with_clip_rect(text_rect).galley(
            pos2(text_rect.left(), rect.center().y - galley.size().y * 0.5),
            galley,
            text_col,
        );
    }
    (rect, resp)
}

/// Paints a compact inline scope chip button (`In All`, `In Assets`, `In Packages`, `In Current Folder`).
fn paint_scope_chip(ui: &mut Ui, theme: &Theme, label: &str, active: bool) -> Response {
    let fg = if active { theme.text } else { theme.text_2 };
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), FontId::proportional(10.5), fg);
    let (rect, resp) = ui.allocate_exact_size(vec2(galley.size().x + 12.0, 18.0), Sense::click());
    if ui.is_rect_visible(rect) {
        let fill = if active {
            theme.selected_strong
        } else if resp.hovered() {
            theme.hover
        } else {
            Color32::TRANSPARENT
        };
        let stroke = if active {
            Stroke::new(1.0, theme.sem_prefab)
        } else if resp.hovered() {
            Stroke::new(1.0, theme.border_strong)
        } else {
            Stroke::new(1.0, theme.border)
        };
        ui.painter().rect(
            rect,
            CornerRadius::same(4),
            fill,
            stroke,
            egui::StrokeKind::Inside,
        );
        ui.painter().text(
            rect.center(),
            Align2::CENTER_CENTER,
            label,
            FontId::proportional(10.5),
            if active || resp.hovered() {
                theme.text
            } else {
                theme.text_2
            },
        );
    }
    resp
}

/// Paints a compact vector 1-Column / 2-Column layout toggle button in the Project subbar.
fn paint_layout_toggle_button(
    ui: &mut Ui,
    theme: &Theme,
    layout: ProjectBrowserLayout,
) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(26.0, 20.0), Sense::click());
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let fill = if resp.hovered() {
            theme.hover
        } else {
            theme.elevated
        };
        painter.rect(
            rect,
            theme.small_radius(),
            fill,
            Stroke::new(1.0, theme.border),
            egui::StrokeKind::Inside,
        );
        let fg = if resp.hovered() {
            theme.text
        } else {
            theme.text_2
        };
        let inner = rect.shrink2(vec2(5.0, 4.0));
        match layout {
            ProjectBrowserLayout::TwoColumn => {
                // Two-column schematic: narrow left tree pane + wider right grid pane.
                let split_x = inner.left() + inner.width() * 0.38;
                painter.rect_stroke(
                    inner,
                    CornerRadius::same(1),
                    Stroke::new(1.1, fg),
                    egui::StrokeKind::Inside,
                );
                painter.line_segment(
                    [pos2(split_x, inner.top()), pos2(split_x, inner.bottom())],
                    Stroke::new(1.1, fg),
                );
                // Two tiny tile dots on the right pane
                let rx = split_x + (inner.right() - split_x) * 0.5;
                painter.rect_filled(
                    Rect::from_center_size(pos2(rx, inner.center().y - 2.2), vec2(5.0, 2.2)),
                    CornerRadius::ZERO,
                    fg,
                );
                painter.rect_filled(
                    Rect::from_center_size(pos2(rx, inner.center().y + 2.2), vec2(5.0, 2.2)),
                    CornerRadius::ZERO,
                    fg,
                );
            }
            ProjectBrowserLayout::OneColumn => {
                // One-column schematic: full-width indented tree rows.
                painter.rect_stroke(
                    inner,
                    CornerRadius::same(1),
                    Stroke::new(1.1, fg),
                    egui::StrokeKind::Inside,
                );
                for (i, indent) in [(0, 2.0), (1, 4.5), (2, 4.5)] {
                    let y = inner.top() + 3.0 + (i as f32) * 3.0;
                    painter.line_segment(
                        [pos2(inner.left() + indent, y), pos2(inner.right() - 2.0, y)],
                        Stroke::new(1.1, fg),
                    );
                }
            }
        }
    }
    let tip = match layout {
        ProjectBrowserLayout::TwoColumn => "Two Column Layout (click for One Column)",
        ProjectBrowserLayout::OneColumn => "One Column Layout (click for Two Column)",
    };
    resp.on_hover_text(tip)
}

/// Paints a crisp filled vector disclosure triangle (no Unicode font glyphs).
fn paint_disclosure_triangle(
    painter: &egui::Painter,
    center: Pos2,
    expanded: bool,
    color: Color32,
) {
    let pts = if expanded {
        vec![
            pos2(center.x - 3.4, center.y - 1.8),
            pos2(center.x + 3.4, center.y - 1.8),
            pos2(center.x, center.y + 2.8),
        ]
    } else {
        vec![
            pos2(center.x - 1.8, center.y - 3.4),
            pos2(center.x + 2.8, center.y),
            pos2(center.x - 1.8, center.y + 3.4),
        ]
    };
    painter.add(egui::Shape::convex_polygon(pts, color, Stroke::NONE));
}

/// Paints a tight, dense Unity-style asset tile with crisp filled/tinted icon and single-line label.
fn paint_dense_tile(
    ui: &mut Ui,
    theme: &Theme,
    asset: &AssetEntry,
    size: egui::Vec2,
    is_selected: bool,
    is_drop_target: bool,
) -> Response {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click_and_drag());
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let radius = theme.small_radius();

        if is_selected {
            painter.rect(
                rect,
                radius,
                theme.selected_strong,
                Stroke::new(1.0, theme.sem_prefab),
                egui::StrokeKind::Inside,
            );
        } else if resp.hovered() {
            painter.rect_filled(rect, radius, theme.hover);
        }
        if is_drop_target && resp.hovered() {
            painter.rect_stroke(
                rect,
                radius,
                Stroke::new(1.5, theme.sem_prefab),
                egui::StrokeKind::Inside,
            );
        }

        let icon_kind = classify_asset_icon(&asset.asset_type, &asset.path, asset.is_folder);

        // Tight icon box (~74% of tile height) with compact padding.
        let icon_area_h = (rect.height() - TILE_LABEL_H - TILE_PAD * 2.0).max(16.0);
        let icon_side = icon_area_h.min(rect.width() - TILE_PAD * 2.0);
        let icon_center = pos2(rect.center().x, rect.top() + TILE_PAD + icon_area_h * 0.5);
        let icon_rect = Rect::from_center_size(icon_center, vec2(icon_side, icon_side));
        paint_asset_icon(painter, icon_rect, icon_kind, theme);

        // Crisp single-line truncated filename directly below icon.
        let label_rect = Rect::from_min_max(
            pos2(rect.left() + TILE_PAD, rect.bottom() - TILE_LABEL_H - 2.0),
            pos2(rect.right() - TILE_PAD, rect.bottom() - 2.0),
        );
        let label_text = display_asset_name(asset);
        let text_col = if is_selected {
            theme.text
        } else {
            theme.text_2
        };
        let truncated = truncate_single_line(
            painter,
            label_text,
            FontId::proportional(10.5),
            label_rect.width().max(12.0),
        );
        let galley = painter.layout_no_wrap(truncated, FontId::proportional(10.5), text_col);
        let tx = (label_rect.center().x - galley.size().x * 0.5).max(label_rect.left());
        let ty = label_rect.center().y - galley.size().y * 0.5;
        painter
            .with_clip_rect(label_rect)
            .galley(pos2(tx, ty), galley, text_col);
    }
    resp.on_hover_text(&asset.path)
}

/// Paints a compact 1-row list item when `project_icon_size <= 22.0` in Two Column layout.
#[allow(clippy::too_many_arguments)]
fn paint_list_row(
    ui: &mut Ui,
    theme: &Theme,
    asset: &AssetEntry,
    idx: usize,
    is_selected: bool,
    show_parent_path: bool,
    is_drop_target: bool,
    rename_state: &mut Option<InlineRenameState>,
    actions: &mut Vec<ProjectAction>,
) -> Response {
    let avail_w = ui.available_width().max(1.0);
    let (rect, resp) = ui.allocate_exact_size(vec2(avail_w, LIST_ROW_H), Sense::click_and_drag());
    let is_renaming = rename_state
        .as_ref()
        .is_some_and(|r| r.source_path == asset.path);

    if ui.is_rect_visible(rect) {
        let (text_left, text_right) = {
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

            let icon_kind = classify_asset_icon(&asset.asset_type, &asset.path, asset.is_folder);
            let icon_rect =
                Rect::from_center_size(pos2(rect.left() + 14.0, rect.center().y), vec2(15.0, 15.0));
            paint_asset_icon(painter, icon_rect, icon_kind, theme);

            let type_badge = if asset.is_folder {
                "Folder"
            } else {
                asset.short_type.as_str()
            };
            let type_galley = painter.layout_no_wrap(
                type_badge.to_string(),
                FontId::proportional(10.0),
                theme.text_3,
            );
            let type_x = (rect.right() - type_galley.size().x - 8.0).max(rect.left() + 80.0);
            painter.galley(
                pos2(type_x, rect.center().y - type_galley.size().y * 0.5),
                type_galley,
                theme.text_3,
            );

            let text_left = icon_rect.right() + 7.0;
            let text_right = (type_x - 8.0).max(text_left + 16.0);
            (text_left, text_right)
        };

        if is_renaming {
            let edit_rect =
                Rect::from_min_max(pos2(text_left, rect.top()), pos2(text_right, rect.bottom()));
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
            let mut name_clip_right = text_right;

            if show_parent_path && !asset.parent_folder.is_empty() {
                let avail_mid = text_right - text_left;
                let path_max_w =
                    (avail_mid - name_galley.size().x.min(avail_mid * 0.55) - 10.0).max(0.0);
                if path_max_w >= 48.0 {
                    let path_galley = painter.layout_no_wrap(
                        asset.parent_folder.clone(),
                        FontId::proportional(10.0),
                        theme.text_3,
                    );
                    let draw_w = path_galley.size().x.min(path_max_w);
                    let path_left = text_right - draw_w;
                    let path_rect = Rect::from_min_max(
                        pos2(path_left, rect.top()),
                        pos2(text_right, rect.bottom()),
                    );
                    let draw_x = if path_galley.size().x <= path_max_w {
                        path_left
                    } else {
                        text_right - path_galley.size().x
                    };
                    painter.with_clip_rect(path_rect).galley(
                        pos2(draw_x, rect.center().y - path_galley.size().y * 0.5),
                        path_galley,
                        theme.text_3,
                    );
                    name_clip_right = (path_left - 8.0).max(text_left + 16.0);
                }
            }

            let text_rect = Rect::from_min_max(
                pos2(text_left, rect.top()),
                pos2(name_clip_right, rect.bottom()),
            );
            painter.with_clip_rect(text_rect).galley(
                pos2(
                    text_rect.left(),
                    rect.center().y - name_galley.size().y * 0.5,
                ),
                name_galley,
                text_col,
            );
        }
    }
    resp.on_hover_text(&asset.path)
}

#[allow(clippy::too_many_arguments)]
fn handle_asset_interactions(
    resp: &Response,
    asset: &AssetEntry,
    create_folder: &str,
    favorites: &[String],
    from_search: bool,
    sync_parent_folder: bool,
    actions: &mut Vec<ProjectAction>,
    new_drag_asset: &mut Option<String>,
) {
    if resp.double_clicked() {
        actions.push(ProjectAction::OpenAsset {
            asset: asset.clone(),
            from_search,
        });
    } else if resp.clicked() {
        let sync_folder = if sync_parent_folder {
            if asset.is_folder {
                Some(asset.path.clone())
            } else if !asset.parent_folder.is_empty() {
                Some(asset.parent_folder.clone())
            } else {
                None
            }
        } else {
            None
        };
        actions.push(ProjectAction::SelectAsset {
            path: asset.path.clone(),
            sync_folder,
        });
    }

    if resp.drag_started() && !is_root_folder(&asset.path) {
        *new_drag_asset = Some(asset.path.clone());
    }

    show_asset_context_menu(resp, asset, create_folder, favorites, actions);
}

fn show_asset_context_menu(
    resp: &Response,
    asset: &AssetEntry,
    create_folder: &str,
    favorites: &[String],
    actions: &mut Vec<ProjectAction>,
) {
    let is_fav = asset.is_folder && favorites.iter().any(|f| f == &asset.path);
    let is_root = is_root_folder(&asset.path);
    resp.context_menu(|ui| {
        ui.menu_button("Create", |ui| {
            let folder = if asset.is_folder {
                asset.path.as_str()
            } else {
                create_folder
            };
            show_create_asset_menu(ui, folder, actions);
        });
        ui.separator();
        if ui.button("Show in Inspector").clicked() {
            actions.push(ProjectAction::ShowInInspector(asset.path.clone()));
            ui.close();
        }
        if ui.button(reveal_menu_label()).clicked() {
            actions.push(ProjectAction::RevealInFileManager(asset.path.clone()));
            ui.close();
        }
        if ui.button("Copy Path").clicked() {
            actions.push(ProjectAction::CopyPath(asset.path.clone()));
            ui.close();
        }
        ui.separator();
        if !is_root && ui.button("Rename").clicked() {
            actions.push(ProjectAction::BeginRename {
                path: asset.path.clone(),
                current_name: asset.name.clone(),
            });
            ui.close();
        }
        if asset.is_folder {
            let lbl = if is_fav {
                "Unpin from Favorites"
            } else {
                "Pin to Favorites"
            };
            if ui.button(lbl).clicked() {
                actions.push(ProjectAction::ToggleFavoriteFolder(asset.path.clone()));
                ui.close();
            }
        }
        if ui.button("Reimport").clicked() {
            actions.push(ProjectAction::Reimport(asset.path.clone()));
            ui.close();
        }
        if !asset.is_folder && ui.button("Duplicate").clicked() {
            actions.push(ProjectAction::Duplicate(asset.path.clone()));
            ui.close();
        }
        if !is_root {
            ui.separator();
            if ui.button("Delete").clicked() {
                actions.push(ProjectAction::Delete(asset.path.clone()));
                ui.close();
            }
        }
    });
}

fn apply_project_action(
    action: ProjectAction,
    ctx: &egui::Context,
    state: &mut EditorState,
    bridge: &EditorBridge,
    rename_state: &mut Option<InlineRenameState>,
) {
    match action {
        ProjectAction::NavigateFolder(folder) => {
            expand_ancestors(&folder, &mut state.project_expanded_folders);
            state.project_current_folder = folder;
        }
        ProjectAction::ToggleFolderExpand(folder) => {
            if !state.project_expanded_folders.remove(&folder) {
                state.project_expanded_folders.insert(folder);
            }
        }
        ProjectAction::ExpandAllFolders => {
            for folder in state.project_folder_children.keys() {
                state.project_expanded_folders.insert(folder.clone());
            }
        }
        ProjectAction::CollapseAllFolders => {
            state.project_expanded_folders.clear();
            state.project_expanded_folders.insert("Assets".to_string());
        }
        ProjectAction::ToggleFavoriteFolder(folder) => {
            if let Some(pos) = state.project_favorites.iter().position(|f| f == &folder) {
                state.project_favorites.remove(pos);
            } else {
                state.project_favorites.push(folder);
            }
        }
        ProjectAction::SelectAsset { path, sync_folder } => {
            if let Some(folder) = sync_folder {
                state.project_current_folder = folder;
            }
            select_asset_for_inspector(&path, state, bridge);
        }
        ProjectAction::OpenAsset { asset, from_search } => {
            if asset.is_folder {
                if from_search {
                    state.project_search.clear();
                    state.project_type_filter.clear();
                }
                expand_ancestors(&asset.path, &mut state.project_expanded_folders);
                state.project_expanded_folders.insert(asset.path.clone());
                state.project_current_folder = asset.path.clone();
                if state.project_layout == ProjectBrowserLayout::OneColumn {
                    select_asset_for_inspector(&asset.path, state, bridge);
                }
            } else {
                select_asset_for_inspector(&asset.path, state, bridge);
                let lower = asset.path.to_ascii_lowercase();
                if lower.ends_with(".unity") {
                    bridge.mutate(
                        "scene_open",
                        json!({ "path": asset.path, "mode": "Single" }),
                        "Open Scene",
                        true,
                        true,
                        false,
                    );
                } else if lower.ends_with(".prefab") {
                    bridge.mutate(
                        "prefab_edit_open",
                        json!({ "assetPath": asset.path }),
                        "Open Prefab",
                        true,
                        true,
                        false,
                    );
                } else if lower.ends_with(".anim") {
                    state.animation_clip_path = asset.path.clone();
                    bridge.request(
                        "animation_clip_get",
                        json!({ "path": asset.path }),
                        RequestTag::AnimationClip { path: asset.path },
                    );
                    state.open_tab(EditorTab::Animation);
                } else if lower.ends_with(".controller") {
                    state.animator_controller_path = asset.path.clone();
                    bridge.request(
                        "animator_controller_inspect",
                        json!({ "path": asset.path }),
                        RequestTag::AnimatorController { path: asset.path },
                    );
                    state.open_tab(EditorTab::Animator);
                } else if lower.ends_with(".cs")
                    || lower.ends_with(".shader")
                    || lower.ends_with(".hlsl")
                    || lower.ends_with(".compute")
                {
                    if let Some(full_path) = resolve_project_fs_path(state, &asset.path)
                        && full_path.exists()
                    {
                        open_external_asset_file(&full_path);
                        state.toast(format!("Opening {}...", asset.name));
                    } else {
                        state.open_tab(EditorTab::Inspector);
                    }
                }
            }
        }
        ProjectAction::StartCreate { kind, folder } => {
            if !folder.starts_with("__fav::") {
                state.project_current_folder = folder;
            }
            let default_name = match kind {
                "folder" => "NewFolder",
                "script" => "NewBehaviourScript",
                "material" => "NewMaterial",
                "scene" => "NewScene",
                _ => "NewAsset",
            };
            state.project_create_modal = Some((kind.to_string(), default_name.to_string()));
        }
        ProjectAction::BeginRename { path, current_name } => {
            if !is_root_folder(&path) {
                *rename_state = Some(InlineRenameState {
                    source_path: path,
                    draft_name: current_name,
                    focus_requested: false,
                });
            }
        }
        ProjectAction::CommitRename {
            source_path,
            new_name,
        } => {
            *rename_state = None;
            let trimmed = new_name.trim();
            if trimmed.is_empty()
                || trimmed == "."
                || trimmed == ".."
                || trimmed.contains('/')
                || trimmed.contains('\\')
                || is_root_folder(&source_path)
            {
                return;
            }
            let dest_path = match source_path.rsplit_once('/') {
                Some((parent, _)) => format!("{parent}/{trimmed}"),
                None => trimmed.to_string(),
            };
            if dest_path == source_path {
                return;
            }
            if state.selected_asset_path.as_deref() == Some(source_path.as_str()) {
                state.selected_asset_path = Some(dest_path.clone());
            }
            if state.project_current_folder == source_path {
                state.project_current_folder = dest_path.clone();
            }
            bridge.mutate(
                "asset_move",
                json!({ "sourcePath": source_path, "destPath": dest_path }),
                "Rename Asset",
                false,
                true,
                true,
            );
            state.toast(format!("Renaming to {trimmed}..."));
        }
        ProjectAction::CancelRename => {
            *rename_state = None;
        }
        ProjectAction::MoveAsset {
            source_path,
            target_folder,
        } => {
            if !can_move_asset_into(&source_path, &target_folder) {
                return;
            }
            let leaf = source_path.rsplit('/').next().unwrap_or(&source_path);
            let dest_path = format!("{target_folder}/{leaf}");
            if state.selected_asset_path.as_deref() == Some(source_path.as_str()) {
                state.selected_asset_path = Some(dest_path.clone());
            }
            state.project_expanded_folders.insert(target_folder);
            bridge.mutate(
                "asset_move",
                json!({ "sourcePath": source_path, "destPath": dest_path }),
                "Move Asset",
                false,
                true,
                true,
            );
            state.toast(format!("Moving {leaf}..."));
        }
        ProjectAction::CopyPath(path) => {
            ctx.copy_text(path.clone());
            state.toast(format!("Copied path: {path}"));
        }
        ProjectAction::RevealInFileManager(path) => {
            if let Some(full_path) = resolve_project_fs_path(state, &path)
                && full_path.exists()
            {
                reveal_asset_in_file_manager(&full_path);
            } else {
                state.toast(format!("Path not found on disk: {path}"));
            }
        }
        ProjectAction::RefreshAssets => {
            bridge.mutate(
                "asset_refresh",
                json!({}),
                "Refresh Assets",
                false,
                false,
                true,
            );
            state.toast("Refreshing AssetDatabase...");
        }
        ProjectAction::ShowInInspector(path) => {
            select_asset_for_inspector(&path, state, bridge);
            state.open_tab(EditorTab::Inspector);
        }
        ProjectAction::Reimport(path) => {
            bridge.mutate(
                "asset_reimport",
                json!({ "path": path }),
                "Reimport Asset",
                false,
                true,
                true,
            );
            state.toast("Reimporting asset...");
        }
        ProjectAction::Duplicate(path) => {
            let dest = make_copy_path(&path, &state.assets);
            bridge.mutate(
                "asset_copy",
                json!({ "sourcePath": path, "destPath": dest }),
                "Duplicate Asset",
                false,
                false,
                true,
            );
        }
        ProjectAction::Delete(path) => {
            if is_root_folder(&path) {
                return;
            }
            if state.selected_asset_path.as_deref() == Some(path.as_str()) {
                state.selected_asset_path = None;
            }
            bridge.mutate(
                "asset_delete",
                json!({ "path": path }),
                "Delete Asset",
                false,
                true,
                true,
            );
        }
    }
}

fn select_asset_for_inspector(path: &str, state: &mut EditorState, bridge: &EditorBridge) {
    state.selected_asset_path = Some(path.to_string());
    let had_go_selection = !state.selected_ids.is_empty() || state.active_selection_id.is_some();
    state.selected_ids.clear();
    state.active_selection_id = None;
    state.inspector_dirty = true;
    if had_go_selection {
        bridge.mutate(
            "editor_selection_set",
            json!({ "clear": true }),
            "Select Asset",
            false,
            true,
            false,
        );
    }
}

fn build_one_column_index(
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

fn collect_visible_assets(
    state: &EditorState,
    folder_tree: &BTreeMap<String, Vec<String>>,
) -> Vec<AssetEntry> {
    let parsed_query = ParsedSearchQuery::parse(&state.project_search);
    let fav_filter = if state.project_layout == ProjectBrowserLayout::TwoColumn {
        match state.project_current_folder.as_str() {
            FAV_PREFABS => Some("Prefab"),
            FAV_MATERIALS => Some("Material"),
            FAV_SCRIPTS => Some("Script"),
            FAV_SCENES => Some("Scene"),
            _ => None,
        }
    } else {
        None
    };
    let dropdown_type = if state.project_type_filter.is_empty() {
        None
    } else {
        Some(state.project_type_filter.as_str())
    };

    let search_bar_active = !parsed_query.is_empty() || dropdown_type.is_some();
    let global_mode = search_bar_active || fav_filter.is_some();

    let mut out: Vec<AssetEntry> = Vec::new();
    let mut seen_paths: HashSet<String> = HashSet::new();

    if global_mode {
        // When browsing a Favorites smart filter with no search bar active, search across all assets;
        // otherwise honor `state.project_search_scope`.
        let effective_scope = if search_bar_active {
            state.project_search_scope
        } else {
            ProjectSearchScope::All
        };
        let cur_scope_prefix = if effective_scope == ProjectSearchScope::CurrentFolder {
            let folder = effective_search_folder(&state.project_current_folder);
            format!("{folder}/")
        } else {
            String::new()
        };

        for asset in &state.assets {
            if is_root_folder(&asset.path) {
                continue;
            }
            if !path_matches_scope(&asset.path, effective_scope, &cur_scope_prefix) {
                continue;
            }
            if !asset_matches_search(asset, &parsed_query, fav_filter, dropdown_type) {
                continue;
            }
            if seen_paths.insert(asset.path.clone()) {
                out.push(asset.clone());
            }
        }

        // Also check inferred subfolders from `folder_tree` so folders not explicitly listed
        // in `state.assets` are still searchable by leaf folder name or `t:Folder`.
        for subfolders in folder_tree.values() {
            for sf in subfolders {
                if seen_paths.contains(sf) || is_root_folder(sf) {
                    continue;
                }
                if !path_matches_scope(sf, effective_scope, &cur_scope_prefix) {
                    continue;
                }
                let entry = synthetic_folder_entry(sf);
                if !asset_matches_search(&entry, &parsed_query, fav_filter, dropdown_type) {
                    continue;
                }
                if seen_paths.insert(entry.path.clone()) {
                    out.push(entry);
                }
            }
        }
    } else {
        let cur = state.project_current_folder.as_str();
        // Include inferred subfolders first so empty or implicit directories are always browsable.
        if let Some(subfolders) = folder_tree.get(cur) {
            for sf in subfolders {
                if seen_paths.insert(sf.clone()) {
                    out.push(synthetic_folder_entry(sf));
                }
            }
        }
        for asset in &state.assets {
            if asset.parent_folder == cur && seen_paths.insert(asset.path.clone()) {
                out.push(asset.clone());
            }
        }
    }

    out.sort_by(|a, b| {
        b.is_folder.cmp(&a.is_folder).then_with(|| {
            a.name
                .to_ascii_lowercase()
                .cmp(&b.name.to_ascii_lowercase())
                .then_with(|| a.path.cmp(&b.path))
        })
    });
    out
}

fn path_matches_scope(path: &str, scope: ProjectSearchScope, current_folder_prefix: &str) -> bool {
    match scope {
        ProjectSearchScope::All => true,
        ProjectSearchScope::Assets => path == "Assets" || path.starts_with("Assets/"),
        ProjectSearchScope::Packages => path == "Packages" || path.starts_with("Packages/"),
        ProjectSearchScope::CurrentFolder => path.starts_with(current_folder_prefix),
    }
}

/// Evaluates Unity 6000.0 Project Browser search rules:
/// - `t:<type>` tokens OR across multiple `t:` tokens (AND with any dropdown/favorite type filter)
/// - Name tokens ALL match ONLY against the leaf `asset.name` (never ancestor folder names in `asset.path`).
fn asset_matches_search(
    asset: &AssetEntry,
    query: &ParsedSearchQuery,
    fav_filter: Option<&str>,
    dropdown_type: Option<&str>,
) -> bool {
    if let Some(fav) = fav_filter
        && !asset_matches_type_token(asset, &fav.to_ascii_lowercase())
    {
        return false;
    }
    if let Some(dt) = dropdown_type
        && !asset_matches_type_token(asset, &dt.to_ascii_lowercase())
    {
        return false;
    }
    if !query.type_tokens.is_empty()
        && !query
            .type_tokens
            .iter()
            .any(|t| asset_matches_type_token(asset, t))
    {
        return false;
    }
    if !query.label_tokens.is_empty()
        && !query.label_tokens.iter().all(|lbl| {
            asset
                .labels
                .iter()
                .any(|al| al.to_ascii_lowercase().contains(lbl.as_str()))
        })
    {
        return false;
    }
    if !query.name_tokens.is_empty() {
        let lower_leaf = asset.name.to_ascii_lowercase();
        for tok in &query.name_tokens {
            if !lower_leaf.contains(tok.as_str()) {
                return false;
            }
        }
    }
    true
}

fn asset_extension_lower(path: &str) -> String {
    let leaf = path.rsplit('/').next().unwrap_or(path);
    match leaf.rsplit_once('.') {
        Some((_, ext)) if !ext.is_empty() => ext.to_ascii_lowercase(),
        _ => String::new(),
    }
}

fn asset_matches_type_token(asset: &AssetEntry, token_lower: &str) -> bool {
    if token_lower == "folder" || token_lower == "defaultasset" {
        return asset.is_folder;
    }
    if asset.is_folder {
        return false;
    }

    let ext = asset_extension_lower(&asset.path);
    let lower_type = asset.asset_type.to_ascii_lowercase();
    let lower_short = asset.short_type.to_ascii_lowercase();

    match token_lower {
        "scene" | "sceneasset" => {
            ext == "unity"
                || lower_type.contains("sceneasset")
                || lower_short == "sceneasset"
                || lower_short == "scene"
        }
        "prefab" => ext == "prefab" || lower_type.contains("prefab") || lower_short == "prefab",
        "material" | "mat" => {
            ext == "mat" || lower_type.contains("material") || lower_short == "material"
        }
        "script" | "monoscript" => {
            ext == "cs"
                || lower_type.contains("monoscript")
                || lower_short == "monoscript"
                || lower_short == "script"
        }
        "texture" | "texture2d" | "sprite" => {
            matches!(
                ext.as_str(),
                "png"
                    | "jpg"
                    | "jpeg"
                    | "tga"
                    | "psd"
                    | "exr"
                    | "bmp"
                    | "tif"
                    | "tiff"
                    | "hdr"
                    | "gif"
                    | "webp"
                    | "dds"
                    | "ktx"
            ) || lower_type.contains("texture")
                || lower_type.contains("sprite")
                || lower_short.contains("texture")
                || lower_short.contains("sprite")
        }
        "audio" | "audioclip" => {
            matches!(
                ext.as_str(),
                "wav" | "ogg" | "mp3" | "aif" | "aiff" | "flac" | "xm" | "mod" | "it" | "s3m"
            ) || lower_type.contains("audioclip")
                || lower_short.contains("audioclip")
                || lower_short == "audio"
        }
        "shader" => {
            matches!(
                ext.as_str(),
                "shader" | "hlsl" | "cginc" | "compute" | "shadergraph" | "shadersubgraph"
            ) || lower_type.contains("shader")
                || lower_short.contains("shader")
        }
        "mesh" | "model" => {
            matches!(
                ext.as_str(),
                "fbx" | "obj" | "glb" | "gltf" | "dae" | "3ds" | "blend" | "mesh"
            ) || lower_type.contains("mesh")
                || lower_type.contains("model")
                || lower_short == "mesh"
                || lower_short == "model"
        }
        "animationclip" => {
            ext == "anim" || lower_type.contains("animationclip") || lower_short == "animationclip"
        }
        "animatorcontroller" | "animator" => {
            ext == "controller"
                || ext == "overridecontroller"
                || lower_type.contains("animatorcontroller")
                || lower_short.contains("animatorcontroller")
        }
        "animation" => {
            ext == "anim"
                || ext == "controller"
                || ext == "overridecontroller"
                || lower_type.contains("animation")
                || lower_type.contains("animator")
        }
        "font" => {
            matches!(ext.as_str(), "ttf" | "otf" | "fnt" | "fontsettings")
                || lower_type.contains("font")
                || lower_short.contains("font")
        }
        "scriptableobject" => {
            ext == "asset"
                || lower_type.contains("scriptableobject")
                || lower_short.contains("scriptableobject")
        }
        other => lower_short == other || lower_short.contains(other) || lower_type.contains(other),
    }
}

fn classify_asset_icon(asset_type: &str, path: &str, is_folder: bool) -> ProjectIconKind {
    if is_folder {
        return ProjectIconKind::Folder;
    }
    let ext = asset_extension_lower(path);
    let lower_type = asset_type.to_ascii_lowercase();

    if ext == "unity" || lower_type.contains("sceneasset") {
        ProjectIconKind::Scene
    } else if ext == "prefab" || lower_type.contains("prefab") {
        ProjectIconKind::Prefab
    } else if ext == "cs" || lower_type.contains("monoscript") {
        ProjectIconKind::Script
    } else if ext == "mat" || lower_type.contains("material") {
        ProjectIconKind::Material
    } else if matches!(
        ext.as_str(),
        "png" | "jpg" | "jpeg" | "tga" | "psd" | "exr" | "bmp" | "tif" | "tiff" | "hdr" | "webp"
    ) || lower_type.contains("texture")
        || lower_type.contains("sprite")
    {
        ProjectIconKind::Texture
    } else if matches!(
        ext.as_str(),
        "wav" | "ogg" | "mp3" | "aif" | "aiff" | "flac"
    ) || lower_type.contains("audioclip")
    {
        ProjectIconKind::Audio
    } else if matches!(
        ext.as_str(),
        "shader" | "hlsl" | "cginc" | "compute" | "shadergraph" | "shadersubgraph"
    ) || lower_type.contains("shader")
    {
        ProjectIconKind::Shader
    } else if matches!(
        ext.as_str(),
        "fbx" | "obj" | "glb" | "gltf" | "dae" | "3ds" | "blend" | "mesh"
    ) || lower_type.contains("mesh")
    {
        ProjectIconKind::Mesh
    } else if ext == "anim" || lower_type.contains("animationclip") {
        ProjectIconKind::Animation
    } else if ext == "controller"
        || ext == "overridecontroller"
        || lower_type.contains("animatorcontroller")
    {
        ProjectIconKind::Animator
    } else if matches!(ext.as_str(), "ttf" | "otf" | "fnt" | "fontsettings")
        || lower_type.contains("font")
    {
        ProjectIconKind::Font
    } else if ext == "asset" || lower_type.contains("scriptableobject") {
        ProjectIconKind::ScriptableObject
    } else {
        ProjectIconKind::Asset
    }
}

/// Paints crisp filled/tinted asset icons directly with `egui::Painter`, cleanly proportioned
/// from 14px list/tree rows up to 96px grid tiles.
fn paint_asset_icon(painter: &egui::Painter, rect: Rect, kind: ProjectIconKind, theme: &Theme) {
    let c = rect.center();
    let side = rect.width().min(rect.height());
    let s = side * 0.5;
    let r_sm = CornerRadius::same((side * 0.11).clamp(1.0, 4.0).round() as u8);

    match kind {
        ProjectIconKind::Folder | ProjectIconKind::FolderOpen | ProjectIconKind::FolderFavorite => {
            let (base, back, hi, bevel) = if kind == ProjectIconKind::FolderFavorite {
                (
                    Color32::from_rgb(0xD9, 0x9B, 0x38),
                    Color32::from_rgb(0xB3, 0x7A, 0x22),
                    Color32::from_rgb(0xF2, 0xBF, 0x66),
                    Color32::from_rgb(0x8C, 0x5D, 0x16),
                )
            } else {
                (
                    Color32::from_rgb(0x7C, 0x8E, 0xA6),
                    Color32::from_rgb(0x5F, 0x71, 0x88),
                    Color32::from_rgb(0x9C, 0xAE, 0xC4),
                    Color32::from_rgb(0x4E, 0x5E, 0x73),
                )
            };
            let w = side * 0.88;
            let h = side * 0.72;
            let left = c.x - w * 0.5;
            let right = c.x + w * 0.5;
            let top = c.y - h * 0.5;
            let bottom = c.y + h * 0.5;

            let tab_r = CornerRadius {
                nw: (side * 0.10).clamp(1.0, 3.0).round() as u8,
                ne: (side * 0.10).clamp(1.0, 3.0).round() as u8,
                sw: 0,
                se: 0,
            };
            let tab = Rect::from_min_max(pos2(left, top), pos2(left + w * 0.44, top + h * 0.28));
            painter.rect_filled(tab, tab_r, back);

            let back_body = Rect::from_min_max(pos2(left, top + h * 0.16), pos2(right, bottom));
            painter.rect_filled(back_body, r_sm, back);

            if kind == ProjectIconKind::FolderOpen {
                let sheet = Rect::from_min_max(
                    pos2(left + w * 0.08, top + h * 0.22),
                    pos2(right - w * 0.08, top + h * 0.44),
                );
                painter.rect_filled(
                    sheet,
                    CornerRadius::same(1),
                    Color32::from_rgb(0xD5, 0xDF, 0xEC),
                );
            }

            let front_top = if kind == ProjectIconKind::FolderOpen {
                top + h * 0.34
            } else {
                top + h * 0.24
            };
            let front = Rect::from_min_max(pos2(left, front_top), pos2(right, bottom));
            painter.rect_filled(front, r_sm, base);

            // Subtle top highlight and darker bottom bevel for crisp solid readability.
            let hl_y = front_top + 1.0;
            painter.line_segment(
                [pos2(left + 1.5, hl_y), pos2(right - 1.5, hl_y)],
                Stroke::new((side * 0.04).clamp(0.8, 1.5), hi),
            );
            let bev_h = (h * 0.11).clamp(1.2, 3.0);
            let bevel_rect = Rect::from_min_max(pos2(left, bottom - bev_h), pos2(right, bottom));
            painter.rect_filled(
                bevel_rect,
                CornerRadius {
                    nw: 0,
                    ne: 0,
                    sw: r_sm.sw,
                    se: r_sm.se,
                },
                bevel,
            );
            painter.rect_stroke(
                front,
                r_sm,
                Stroke::new(0.8, bevel),
                egui::StrokeKind::Inside,
            );
        }

        ProjectIconKind::Scene => {
            // Crisp blue-cyan rounded badge with geometric mountain/cube emblem (`#3B82F6`).
            let badge = Rect::from_center_size(c, vec2(side * 0.82, side * 0.82));
            let base = Color32::from_rgb(0x3B, 0x82, 0xF6);
            let top_tint = Color32::from_rgb(0x60, 0xA5, 0xFA);
            let border = Color32::from_rgb(0x1D, 0x4E, 0xD8);
            painter.rect_filled(badge, r_sm, base);
            let upper = Rect::from_min_max(
                badge.min,
                pos2(badge.right(), badge.top() + badge.height() * 0.42),
            );
            painter.rect_filled(
                upper,
                CornerRadius {
                    nw: r_sm.nw,
                    ne: r_sm.ne,
                    sw: 0,
                    se: 0,
                },
                top_tint,
            );
            // Crisp geometric mountain peaks inside badge
            let m1 = vec![
                pos2(
                    badge.left() + badge.width() * 0.12,
                    badge.bottom() - badge.height() * 0.16,
                ),
                pos2(
                    badge.left() + badge.width() * 0.42,
                    badge.top() + badge.height() * 0.34,
                ),
                pos2(
                    badge.left() + badge.width() * 0.72,
                    badge.bottom() - badge.height() * 0.16,
                ),
            ];
            let m2 = vec![
                pos2(
                    badge.left() + badge.width() * 0.44,
                    badge.bottom() - badge.height() * 0.16,
                ),
                pos2(
                    badge.left() + badge.width() * 0.68,
                    badge.top() + badge.height() * 0.48,
                ),
                pos2(
                    badge.right() - badge.width() * 0.10,
                    badge.bottom() - badge.height() * 0.16,
                ),
            ];
            painter.add(egui::Shape::convex_polygon(
                m1,
                Color32::from_rgb(0xEF, 0xF6, 0xFF),
                Stroke::NONE,
            ));
            painter.add(egui::Shape::convex_polygon(
                m2,
                Color32::from_rgb(0xBF, 0xDB, 0xFE),
                Stroke::NONE,
            ));
            painter.circle_filled(
                pos2(
                    badge.right() - badge.width() * 0.26,
                    badge.top() + badge.height() * 0.26,
                ),
                (side * 0.08).clamp(1.2, 4.0),
                Color32::from_rgb(0xFF, 0xFF, 0xFF),
            );
            painter.rect_stroke(
                badge,
                r_sm,
                Stroke::new(0.9, border),
                egui::StrokeKind::Inside,
            );
        }

        ProjectIconKind::Prefab => {
            // Solid shaded 3D isometric cube in Unity Prefab blue (`#569CD6`).
            let top_pt = pos2(c.x, c.y - s * 0.84);
            let rt_pt = pos2(c.x + s * 0.76, c.y - s * 0.40);
            let rb_pt = pos2(c.x + s * 0.76, c.y + s * 0.42);
            let bot_pt = pos2(c.x, c.y + s * 0.84);
            let lb_pt = pos2(c.x - s * 0.76, c.y + s * 0.42);
            let lt_pt = pos2(c.x - s * 0.76, c.y - s * 0.40);
            let mid = pos2(c.x, c.y + s * 0.02);

            let top_col = Color32::from_rgb(0x7E, 0xC2, 0xF7);
            let left_col = Color32::from_rgb(0x56, 0x9C, 0xD6);
            let right_col = Color32::from_rgb(0x36, 0x73, 0xAB);
            let edge_col = Color32::from_rgb(0x24, 0x52, 0x7D);
            let ridge_col = Color32::from_rgb(0xB8, 0xE1, 0xFF);

            painter.add(egui::Shape::convex_polygon(
                vec![top_pt, rt_pt, mid, lt_pt],
                top_col,
                Stroke::NONE,
            ));
            painter.add(egui::Shape::convex_polygon(
                vec![lt_pt, mid, bot_pt, lb_pt],
                left_col,
                Stroke::NONE,
            ));
            painter.add(egui::Shape::convex_polygon(
                vec![mid, rt_pt, rb_pt, bot_pt],
                right_col,
                Stroke::NONE,
            ));
            let ridge_stroke = Stroke::new((side * 0.045).clamp(0.7, 1.4), ridge_col);
            painter.line_segment([mid, rt_pt], ridge_stroke);
            painter.line_segment([mid, lt_pt], ridge_stroke);
            painter.line_segment([mid, bot_pt], ridge_stroke);
            painter.add(egui::Shape::closed_line(
                vec![top_pt, rt_pt, rb_pt, bot_pt, lb_pt, lt_pt],
                Stroke::new((side * 0.05).clamp(0.8, 1.5), edge_col),
            ));
        }

        ProjectIconKind::Script => {
            // Filled rounded file badge with green-teal accent (`#30A46C`) and crisp `C#`.
            let doc = Rect::from_center_size(c, vec2(side * 0.76, side * 0.86));
            let accent = Color32::from_rgb(0x30, 0xA4, 0x6C);
            let body_fill = if theme.dark_mode {
                Color32::from_rgb(0x1B, 0x2A, 0x24)
            } else {
                Color32::from_rgb(0xEA, 0xF7, 0xF0)
            };
            let label_col = if theme.dark_mode {
                Color32::from_rgb(0x52, 0xD6, 0x97)
            } else {
                Color32::from_rgb(0x1C, 0x7A, 0x4C)
            };
            painter.rect_filled(doc, r_sm, body_fill);
            let header_h = (doc.height() * 0.22).clamp(2.5, 8.0);
            let header = Rect::from_min_max(doc.min, pos2(doc.right(), doc.top() + header_h));
            painter.rect_filled(
                header,
                CornerRadius {
                    nw: r_sm.nw,
                    ne: r_sm.ne,
                    sw: 0,
                    se: 0,
                },
                accent,
            );
            painter.rect_stroke(
                doc,
                r_sm,
                Stroke::new((side * 0.055).clamp(0.9, 1.5), accent),
                egui::StrokeKind::Inside,
            );
            painter.text(
                pos2(
                    doc.center().x,
                    doc.top() + header_h + (doc.height() - header_h) * 0.52,
                ),
                Align2::CENTER_CENTER,
                "C#",
                FontId::monospace((side * 0.36).clamp(7.5, 22.0)),
                label_col,
            );
        }

        ProjectIconKind::Material => {
            // Shaded 3D sphere with smooth lit core and specular highlight dot.
            let rad = s * 0.78;
            let base = Color32::from_rgb(0x63, 0x6E, 0x80);
            let lit = Color32::from_rgb(0x98, 0xA4, 0xB8);
            let border = Color32::from_rgb(0x3F, 0x47, 0x56);
            painter.circle_filled(c, rad, base);
            painter.circle_filled(pos2(c.x - rad * 0.16, c.y - rad * 0.16), rad * 0.68, lit);
            painter.circle_filled(
                pos2(c.x - rad * 0.30, c.y - rad * 0.30),
                (rad * 0.24).max(1.3),
                Color32::from_rgb(0xF5, 0xF8, 0xFC),
            );
            painter.circle_stroke(c, rad, Stroke::new((side * 0.05).clamp(0.8, 1.5), border));
        }

        ProjectIconKind::Texture => {
            // Crisp framed image card with sky, mountain silhouette, and sun.
            let card = Rect::from_center_size(c, vec2(side * 0.86, side * 0.76));
            let frame_col = if theme.dark_mode {
                Color32::from_rgb(0x28, 0x33, 0x42)
            } else {
                Color32::from_rgb(0xD8, 0xE2, 0xEE)
            };
            let border = Color32::from_rgb(0x52, 0x68, 0x85);
            painter.rect_filled(card, r_sm, frame_col);
            let inner = card.shrink((side * 0.07).clamp(1.2, 3.0));
            painter.rect_filled(
                inner,
                CornerRadius::same(1),
                Color32::from_rgb(0x38, 0x98, 0xD8),
            );

            let back_mtn = vec![
                pos2(inner.left(), inner.bottom()),
                pos2(
                    inner.left() + inner.width() * 0.34,
                    inner.top() + inner.height() * 0.36,
                ),
                pos2(inner.left() + inner.width() * 0.70, inner.bottom()),
            ];
            let front_mtn = vec![
                pos2(inner.left() + inner.width() * 0.36, inner.bottom()),
                pos2(
                    inner.left() + inner.width() * 0.70,
                    inner.top() + inner.height() * 0.26,
                ),
                pos2(inner.right(), inner.bottom()),
            ];
            painter.add(egui::Shape::convex_polygon(
                back_mtn,
                Color32::from_rgb(0x1D, 0x47, 0x6B),
                Stroke::NONE,
            ));
            painter.add(egui::Shape::convex_polygon(
                front_mtn,
                Color32::from_rgb(0x10, 0x2D, 0x47),
                Stroke::NONE,
            ));
            painter.circle_filled(
                pos2(
                    inner.left() + inner.width() * 0.26,
                    inner.top() + inner.height() * 0.28,
                ),
                (inner.height() * 0.14).max(1.2),
                Color32::from_rgb(0xFD, 0xE0, 0x47),
            );
            painter.rect_stroke(
                card,
                r_sm,
                Stroke::new((side * 0.05).clamp(0.8, 1.4), border),
                egui::StrokeKind::Inside,
            );
        }

        ProjectIconKind::Audio => {
            // Crisp warm-amber waveform bars (`#F5A623`).
            let amber = Color32::from_rgb(0xF5, 0xA6, 0x23);
            let hi = Color32::from_rgb(0xFC, 0xD3, 0x4D);
            let bg = Color32::from_rgba_unmultiplied(0xF5, 0xA6, 0x23, 34);
            let badge = Rect::from_center_size(c, vec2(side * 0.84, side * 0.78));
            painter.rect(
                badge,
                r_sm,
                bg,
                Stroke::new(
                    (side * 0.045).clamp(0.8, 1.3),
                    Color32::from_rgb(0xC2, 0x7D, 0x10),
                ),
                egui::StrokeKind::Inside,
            );
            let heights = [0.34f32, 0.72, 0.96, 0.58, 0.36];
            let count = heights.len() as f32;
            let usable_w = badge.width() * 0.74;
            let step = usable_w / count;
            let bar_w = (step * 0.58).max(1.6);
            let max_h = badge.height() * 0.70;
            let start_x = c.x - usable_w * 0.5 + step * 0.5;
            let bar_r = CornerRadius::same((bar_w * 0.4).clamp(1.0, 2.0).round() as u8);
            for (i, &frac) in heights.iter().enumerate() {
                let x = start_x + (i as f32) * step;
                let bh = (max_h * frac).max(2.5);
                let br = Rect::from_center_size(pos2(x, c.y), vec2(bar_w, bh));
                painter.rect_filled(br, bar_r, amber);
                let cap =
                    Rect::from_min_max(br.min, pos2(br.right(), br.top() + (bh * 0.25).max(1.0)));
                painter.rect_filled(cap, bar_r, hi);
            }
        }

        ProjectIconKind::Shader => {
            // Crisp faceted violet prism/diamond badge (`#A78BFA`).
            let top = pos2(c.x, c.y - s * 0.84);
            let right = pos2(c.x + s * 0.78, c.y);
            let bot = pos2(c.x, c.y + s * 0.84);
            let left = pos2(c.x - s * 0.78, c.y);
            painter.add(egui::Shape::convex_polygon(
                vec![top, c, left],
                Color32::from_rgb(0xC4, 0xB5, 0xFD),
                Stroke::NONE,
            ));
            painter.add(egui::Shape::convex_polygon(
                vec![top, right, c],
                Color32::from_rgb(0xA7, 0x8B, 0xFA),
                Stroke::NONE,
            ));
            painter.add(egui::Shape::convex_polygon(
                vec![left, c, bot],
                Color32::from_rgb(0x8B, 0x5C, 0xF6),
                Stroke::NONE,
            ));
            painter.add(egui::Shape::convex_polygon(
                vec![c, right, bot],
                Color32::from_rgb(0x6D, 0x28, 0xD9),
                Stroke::NONE,
            ));
            painter.add(egui::Shape::closed_line(
                vec![top, right, bot, left],
                Stroke::new(
                    (side * 0.05).clamp(0.8, 1.4),
                    Color32::from_rgb(0x5B, 0x21, 0xB6),
                ),
            ));
        }

        ProjectIconKind::Mesh => {
            // Filled faceted emerald low-poly pyramid/mesh icon.
            let apex = pos2(c.x, c.y - s * 0.80);
            let left = pos2(c.x - s * 0.78, c.y + s * 0.56);
            let right = pos2(c.x + s * 0.78, c.y + s * 0.56);
            let front = pos2(c.x, c.y + s * 0.76);
            painter.add(egui::Shape::convex_polygon(
                vec![apex, front, left],
                Color32::from_rgb(0x34, 0xD3, 0x99),
                Stroke::NONE,
            ));
            painter.add(egui::Shape::convex_polygon(
                vec![apex, right, front],
                Color32::from_rgb(0x10, 0xB9, 0x81),
                Stroke::NONE,
            ));
            painter.add(egui::Shape::closed_line(
                vec![apex, right, front, left],
                Stroke::new(
                    (side * 0.05).clamp(0.8, 1.4),
                    Color32::from_rgb(0x04, 0x78, 0x57),
                ),
            ));
            painter.line_segment(
                [apex, front],
                Stroke::new(
                    (side * 0.04).clamp(0.7, 1.2),
                    Color32::from_rgb(0xA7, 0xF3, 0xD0),
                ),
            );
        }

        ProjectIconKind::Animation => {
            let badge = Rect::from_center_size(c, vec2(side * 0.84, side * 0.78));
            let fill = if theme.dark_mode {
                Color32::from_rgb(0x1B, 0x27, 0x38)
            } else {
                Color32::from_rgb(0xE8, 0xF2, 0xFC)
            };
            let accent = Color32::from_rgb(0x38, 0xBD, 0xF8);
            painter.rect(
                badge,
                r_sm,
                fill,
                Stroke::new((side * 0.05).clamp(0.8, 1.4), accent),
                egui::StrokeKind::Inside,
            );
            let pts = vec![
                pos2(
                    badge.left() + badge.width() * 0.14,
                    badge.bottom() - badge.height() * 0.24,
                ),
                pos2(
                    badge.left() + badge.width() * 0.38,
                    badge.top() + badge.height() * 0.26,
                ),
                pos2(
                    badge.left() + badge.width() * 0.64,
                    badge.bottom() - badge.height() * 0.30,
                ),
                pos2(
                    badge.right() - badge.width() * 0.14,
                    badge.top() + badge.height() * 0.28,
                ),
            ];
            painter.add(egui::Shape::line(
                pts.clone(),
                Stroke::new((side * 0.075).clamp(1.1, 2.2), accent),
            ));
            for p in pts {
                painter.circle_filled(
                    p,
                    (side * 0.075).clamp(1.3, 3.0),
                    Color32::from_rgb(0xE0, 0xF2, 0xFE),
                );
            }
        }

        ProjectIconKind::Animator => {
            let badge = Rect::from_center_size(c, vec2(side * 0.84, side * 0.78));
            let fill = if theme.dark_mode {
                Color32::from_rgb(0x28, 0x24, 0x1E)
            } else {
                Color32::from_rgb(0xFC, 0xF3, 0xE6)
            };
            painter.rect(
                badge,
                r_sm,
                fill,
                Stroke::new(
                    (side * 0.05).clamp(0.8, 1.4),
                    Color32::from_rgb(0xD9, 0x77, 0x06),
                ),
                egui::StrokeKind::Inside,
            );
            let n1 = Rect::from_center_size(
                pos2(c.x - s * 0.28, c.y - s * 0.24),
                vec2(s * 0.56, s * 0.34),
            );
            let n2 = Rect::from_center_size(
                pos2(c.x + s * 0.28, c.y + s * 0.26),
                vec2(s * 0.56, s * 0.34),
            );
            painter.line_segment(
                [n1.center(), n2.center()],
                Stroke::new((side * 0.06).clamp(1.0, 1.8), theme.text_2),
            );
            painter.rect_filled(
                n1,
                CornerRadius::same(1),
                Color32::from_rgb(0xF5, 0x9E, 0x0B),
            );
            painter.rect_filled(
                n2,
                CornerRadius::same(1),
                Color32::from_rgb(0x38, 0xBD, 0xF8),
            );
        }

        ProjectIconKind::Font => {
            let doc = Rect::from_center_size(c, vec2(side * 0.76, side * 0.86));
            let fill = if theme.dark_mode {
                Color32::from_rgb(0x2A, 0x2C, 0x36)
            } else {
                Color32::from_rgb(0xF0, 0xF2, 0xF6)
            };
            painter.rect(
                doc,
                r_sm,
                fill,
                Stroke::new(
                    (side * 0.05).clamp(0.8, 1.4),
                    Color32::from_rgb(0x88, 0x92, 0xA6),
                ),
                egui::StrokeKind::Inside,
            );
            painter.text(
                c,
                Align2::CENTER_CENTER,
                "Aa",
                FontId::proportional((side * 0.40).clamp(8.0, 22.0)),
                if theme.dark_mode {
                    Color32::from_rgb(0xE6, 0xEA, 0xF2)
                } else {
                    Color32::from_rgb(0x24, 0x28, 0x33)
                },
            );
        }

        ProjectIconKind::ScriptableObject => {
            let doc = Rect::from_center_size(c, vec2(side * 0.76, side * 0.86));
            let fill = if theme.dark_mode {
                Color32::from_rgb(0x22, 0x28, 0x34)
            } else {
                Color32::from_rgb(0xEE, 0xF2, 0xF8)
            };
            let accent = Color32::from_rgb(0x64, 0x74, 0x8B);
            painter.rect(
                doc,
                r_sm,
                fill,
                Stroke::new((side * 0.05).clamp(0.8, 1.4), accent),
                egui::StrokeKind::Inside,
            );
            let hdr_h = (doc.height() * 0.24).clamp(2.5, 8.0);
            painter.rect_filled(
                Rect::from_min_max(doc.min, pos2(doc.right(), doc.top() + hdr_h)),
                CornerRadius {
                    nw: r_sm.nw,
                    ne: r_sm.ne,
                    sw: 0,
                    se: 0,
                },
                accent,
            );
            let line_col = Color32::from_rgb(0x94, 0xA3, 0xB8);
            for i in 0..3 {
                let y = doc.top() + hdr_h + (doc.height() - hdr_h) * (0.28 + (i as f32) * 0.24);
                let end_frac = if i == 2 { 0.62 } else { 0.82 };
                painter.line_segment(
                    [
                        pos2(doc.left() + doc.width() * 0.16, y),
                        pos2(doc.left() + doc.width() * end_frac, y),
                    ],
                    Stroke::new((side * 0.06).clamp(1.0, 2.0), line_col),
                );
            }
        }

        ProjectIconKind::Asset => {
            // Clean filled document card with folded top-right corner.
            let w = side * 0.74;
            let h = side * 0.86;
            let left = c.x - w * 0.5;
            let right = c.x + w * 0.5;
            let top = c.y - h * 0.5;
            let bottom = c.y + h * 0.5;
            let fold = (w * 0.30).clamp(3.0, 12.0);

            let body_fill = if theme.dark_mode {
                Color32::from_rgb(0x2B, 0x30, 0x3A)
            } else {
                Color32::from_rgb(0xF1, 0xF3, 0xF7)
            };
            let fold_fill = if theme.dark_mode {
                Color32::from_rgb(0x49, 0x52, 0x62)
            } else {
                Color32::from_rgb(0xCB, 0xD2, 0xDE)
            };
            let border = Color32::from_rgb(0x6D, 0x77, 0x8A);

            let body_pts = vec![
                pos2(left, top),
                pos2(right - fold, top),
                pos2(right, top + fold),
                pos2(right, bottom),
                pos2(left, bottom),
            ];
            painter.add(egui::Shape::convex_polygon(
                body_pts.clone(),
                body_fill,
                Stroke::NONE,
            ));
            let fold_pts = vec![
                pos2(right - fold, top),
                pos2(right, top + fold),
                pos2(right - fold, top + fold),
            ];
            painter.add(egui::Shape::convex_polygon(
                fold_pts,
                fold_fill,
                Stroke::NONE,
            ));
            painter.add(egui::Shape::closed_line(
                body_pts,
                Stroke::new((side * 0.05).clamp(0.8, 1.4), border),
            ));

            let line_col = if theme.dark_mode {
                Color32::from_rgb(0x7B, 0x85, 0x99)
            } else {
                Color32::from_rgb(0x88, 0x92, 0xA6)
            };
            let stroke = Stroke::new((side * 0.055).clamp(0.9, 1.8), line_col);
            painter.line_segment(
                [
                    pos2(left + w * 0.18, top + h * 0.50),
                    pos2(right - w * 0.18, top + h * 0.50),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    pos2(left + w * 0.18, top + h * 0.68),
                    pos2(right - w * 0.32, top + h * 0.68),
                ],
                stroke,
            );
        }
    }
}

fn display_asset_name(asset: &AssetEntry) -> &str {
    if asset.is_folder {
        return asset.name.as_str();
    }
    asset
        .name
        .rsplit_once('.')
        .map(|(stem, _)| {
            if stem.is_empty() {
                asset.name.as_str()
            } else {
                stem
            }
        })
        .unwrap_or(asset.name.as_str())
}

fn truncate_single_line(
    painter: &egui::Painter,
    text: &str,
    font: FontId,
    max_width: f32,
) -> String {
    if max_width <= 8.0 {
        return String::new();
    }
    let full = painter.layout_no_wrap(text.to_string(), font.clone(), Color32::WHITE);
    if full.size().x <= max_width {
        return text.to_string();
    }
    let ellipsis = "...";
    let mut lo = 0usize;
    let chars: Vec<char> = text.chars().collect();
    let mut hi = chars.len();
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        let mut candidate: String = chars[..mid].iter().collect();
        candidate.push_str(ellipsis);
        let g = painter.layout_no_wrap(candidate, font.clone(), Color32::WHITE);
        if g.size().x <= max_width {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    let mut out: String = chars[..lo].iter().collect();
    out.push_str(ellipsis);
    out
}

fn paint_asset_drag_ghost(
    ctx: &egui::Context,
    theme: &Theme,
    pos: Pos2,
    label: &str,
    icon: ProjectIconKind,
) {
    let painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Tooltip,
        egui::Id::NULL.with("project_asset_drag_ghost"),
    ));
    let galley = painter.layout_no_wrap(label.to_string(), FontId::proportional(11.0), theme.text);
    let size = vec2(galley.size().x + 30.0, 22.0);
    let rect = Rect::from_min_size(pos + vec2(12.0, 10.0), size);
    painter.rect(
        rect,
        CornerRadius::same(4),
        theme.elevated,
        Stroke::new(1.0, theme.sem_prefab),
        egui::StrokeKind::Inside,
    );
    paint_asset_icon(
        &painter,
        Rect::from_center_size(pos2(rect.left() + 12.0, rect.center().y), vec2(14.0, 14.0)),
        icon,
        theme,
    );
    painter.galley(
        pos2(rect.left() + 23.0, rect.center().y - galley.size().y * 0.5),
        galley,
        theme.text,
    );
}

fn project_roots(
    folder_children: &BTreeMap<String, Vec<String>>,
    assets: &[AssetEntry],
) -> Vec<&'static str> {
    if folder_children.contains_key("Packages")
        || assets.iter().any(|a| a.path.starts_with("Packages/"))
    {
        vec!["Assets", "Packages"]
    } else {
        vec!["Assets"]
    }
}

fn synthetic_folder_entry(path: &str) -> AssetEntry {
    let name = path.rsplit('/').next().unwrap_or(path).to_string();
    let parent_folder = path
        .rsplit_once('/')
        .map(|(p, _)| p.to_string())
        .unwrap_or_default();
    AssetEntry {
        path: path.to_string(),
        name,
        guid: String::new(),
        asset_type: "UnityEditor.DefaultAsset".into(),
        short_type: "Folder".into(),
        is_folder: true,
        parent_folder,
        labels: Vec::new(),
    }
}

fn is_root_folder(path: &str) -> bool {
    path == "Assets" || path == "Packages"
}

fn can_move_asset_into(source_path: &str, target_folder: &str) -> bool {
    if is_root_folder(source_path) || target_folder.is_empty() || source_path == target_folder {
        return false;
    }
    let current_parent = source_path.rsplit_once('/').map(|(p, _)| p).unwrap_or("");
    if current_parent == target_folder {
        return false;
    }
    if target_folder.len() > source_path.len()
        && target_folder.starts_with(source_path)
        && target_folder.as_bytes()[source_path.len()] == b'/'
    {
        return false;
    }
    true
}

fn effective_writable_folder(current: &str) -> String {
    if current.starts_with("Assets") {
        current.to_string()
    } else {
        "Assets".to_string()
    }
}

fn effective_search_folder(current: &str) -> &str {
    if current.starts_with("__fav::") || current.is_empty() {
        "Assets"
    } else {
        current
    }
}

fn favorite_display_name(folder: &str) -> &str {
    match folder {
        FAV_PREFABS => "All Prefabs",
        FAV_MATERIALS => "All Materials",
        FAV_SCRIPTS => "All Scripts",
        FAV_SCENES => "All Scenes",
        other => other,
    }
}

fn expand_ancestors(path: &str, expanded: &mut HashSet<String>) {
    if path.starts_with("__fav::") {
        return;
    }
    let mut cur = path;
    while let Some((parent, _)) = cur.rsplit_once('/') {
        expanded.insert(parent.to_string());
        cur = parent;
    }
}

fn resolve_project_fs_path(state: &EditorState, asset_path: &str) -> Option<PathBuf> {
    if state.status.project_path.is_empty() || asset_path.starts_with("__fav::") {
        return None;
    }
    Some(PathBuf::from(&state.status.project_path).join(asset_path))
}

fn reveal_menu_label() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        "Reveal in Finder"
    }
    #[cfg(target_os = "windows")]
    {
        "Show in Explorer"
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        "Reveal in File Manager"
    }
}

fn reveal_asset_in_file_manager(full_path: &Path) {
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open")
            .arg("-R")
            .arg(full_path)
            .spawn();
    }
    #[cfg(target_os = "linux")]
    {
        let target = if full_path.is_dir() {
            full_path
        } else {
            full_path.parent().unwrap_or(full_path)
        };
        let _ = std::process::Command::new("xdg-open").arg(target).spawn();
    }
    #[cfg(target_os = "windows")]
    {
        let _ = std::process::Command::new("explorer")
            .arg(format!("/select,{}", full_path.display()))
            .spawn();
    }
}

fn open_external_asset_file(full_path: &Path) {
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(full_path).spawn();
    }
    #[cfg(target_os = "linux")]
    {
        let _ = std::process::Command::new("xdg-open")
            .arg(full_path)
            .spawn();
    }
    #[cfg(target_os = "windows")]
    {
        let _ = std::process::Command::new("cmd")
            .args(["/C", "start", ""])
            .arg(full_path)
            .spawn();
    }
}

fn make_copy_path(source: &str, existing: &[AssetEntry]) -> String {
    let existing_set: HashSet<&str> = existing.iter().map(|a| a.path.as_str()).collect();
    let (dir, filename) = source
        .rsplit_once('/')
        .map(|(d, f)| (d, f))
        .unwrap_or(("Assets", source));
    let (stem, ext) = filename
        .rsplit_once('.')
        .map(|(s, e)| (s, Some(e)))
        .unwrap_or((filename, None));

    for idx in 1..1000 {
        let candidate = match ext {
            Some(e) => format!("{dir}/{stem} {idx}.{e}"),
            None => format!("{dir}/{stem} {idx}"),
        };
        if !existing_set.contains(candidate.as_str()) {
            return candidate;
        }
    }
    format!("{source}.copy")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::ThemePreset;

    fn make_entry(path: &str, asset_type: &str, is_folder: bool) -> AssetEntry {
        let name = path.rsplit('/').next().unwrap_or(path).to_string();
        let parent_folder = path
            .rsplit_once('/')
            .map(|(p, _)| p.to_string())
            .unwrap_or_default();
        let short_type = if is_folder {
            "Folder".into()
        } else {
            asset_type.rsplit('.').next().unwrap_or(asset_type).into()
        };
        AssetEntry {
            path: path.to_string(),
            name,
            guid: String::new(),
            asset_type: asset_type.to_string(),
            short_type,
            is_folder,
            parent_folder,
            labels: Vec::new(),
        }
    }

    fn build_folder_tree(assets: &[AssetEntry]) -> BTreeMap<String, Vec<String>> {
        let mut children: BTreeMap<String, std::collections::BTreeSet<String>> = BTreeMap::new();
        children.entry("Assets".into()).or_default();
        for a in assets {
            let folder = if a.is_folder {
                a.path.as_str()
            } else {
                a.parent_folder.as_str()
            };
            if folder.is_empty() {
                continue;
            }
            let mut cur = folder;
            loop {
                children.entry(cur.to_string()).or_default();
                if let Some((parent, _)) = cur.rsplit_once('/') {
                    children
                        .entry(parent.to_string())
                        .or_default()
                        .insert(cur.to_string());
                    cur = parent;
                } else {
                    break;
                }
            }
        }
        children
            .into_iter()
            .map(|(k, v)| (k, v.into_iter().collect()))
            .collect()
    }

    #[test]
    fn search_matches_only_leaf_name_not_ancestor_folders() {
        let mut state = EditorState::new(ThemePreset::Noir);
        state.assets = vec![
            make_entry(
                "Assets/_3DStealthGame/Animation",
                "UnityEditor.DefaultAsset",
                true,
            ),
            make_entry(
                "Assets/_3DStealthGame/Art",
                "UnityEditor.DefaultAsset",
                true,
            ),
            make_entry(
                "Assets/_3DStealthGame/Audio/Footstep.wav",
                "UnityEngine.AudioClip",
                false,
            ),
            make_entry(
                "Assets/_3DStealthGame/Scripts/GameEnding.cs",
                "UnityEditor.MonoScript",
                false,
            ),
            make_entry(
                "Assets/_3DStealthGame/Scenes/DemoScene.unity",
                "UnityEditor.SceneAsset",
                false,
            ),
        ];
        let tree = build_folder_tree(&state.assets);
        state.project_search = "Game".into();

        let results = collect_visible_assets(&state, &tree);
        let paths: Vec<&str> = results.iter().map(|a| a.path.as_str()).collect();
        assert_eq!(
            paths,
            vec![
                "Assets/_3DStealthGame",
                "Assets/_3DStealthGame/Scripts/GameEnding.cs"
            ]
        );
    }

    #[test]
    fn search_supports_type_tokens_and_combined_filters() {
        let mut state = EditorState::new(ThemePreset::Noir);
        state.assets = vec![
            make_entry(
                "Assets/Demo/DemoScene.unity",
                "UnityEditor.SceneAsset",
                false,
            ),
            make_entry(
                "Assets/Demo/MainScene.unity",
                "UnityEditor.SceneAsset",
                false,
            ),
            make_entry(
                "Assets/Demo/DemoHero.prefab",
                "UnityEngine.GameObject",
                false,
            ),
            make_entry("Assets/Demo/DemoMat.mat", "UnityEngine.Material", false),
            make_entry("Assets/Demo/DemoScript.cs", "UnityEditor.MonoScript", false),
            make_entry("Assets/Demo/DemoTex.png", "UnityEngine.Texture2D", false),
            make_entry("Assets/Demo/DemoShader.shader", "UnityEngine.Shader", false),
            make_entry("Assets/Demo/DemoClip.wav", "UnityEngine.AudioClip", false),
            make_entry("Assets/Demo/DemoModel.fbx", "UnityEngine.Mesh", false),
            make_entry(
                "Assets/Demo/DemoAnim.anim",
                "UnityEngine.AnimationClip",
                false,
            ),
            make_entry(
                "Assets/Demo/DemoCtrl.controller",
                "UnityEditor.Animations.AnimatorController",
                false,
            ),
            make_entry("Assets/Demo/DemoFont.ttf", "UnityEngine.Font", false),
            make_entry(
                "Assets/Demo/DemoData.asset",
                "UnityEngine.ScriptableObject",
                false,
            ),
        ];
        let tree = build_folder_tree(&state.assets);

        // Combined type + name token
        state.project_search = "t:Scene Demo".into();
        let res = collect_visible_assets(&state, &tree);
        assert_eq!(res.len(), 1);
        assert_eq!(res[0].path, "Assets/Demo/DemoScene.unity");

        // Multiple t: tokens OR together, AND with leaf name token
        state.project_search = "t:Scene t:Prefab Demo".into();
        let res = collect_visible_assets(&state, &tree);
        let paths: Vec<&str> = res.iter().map(|a| a.path.as_str()).collect();
        assert_eq!(
            paths,
            vec!["Assets/Demo/DemoHero.prefab", "Assets/Demo/DemoScene.unity"]
        );

        // t:Folder finds folders only
        state.project_search = "t:Folder".into();
        let res = collect_visible_assets(&state, &tree);
        assert_eq!(res.len(), 1);
        assert_eq!(res[0].path, "Assets/Demo");

        // All documented aliases match accurately
        for (query, expected) in [
            ("t:MonoScript", "Assets/Demo/DemoScript.cs"),
            ("t:Texture2D", "Assets/Demo/DemoTex.png"),
            ("t:Sprite", "Assets/Demo/DemoTex.png"),
            ("t:AudioClip", "Assets/Demo/DemoClip.wav"),
            ("t:Shader", "Assets/Demo/DemoShader.shader"),
            ("t:Model", "Assets/Demo/DemoModel.fbx"),
            ("t:AnimationClip", "Assets/Demo/DemoAnim.anim"),
            ("t:AnimatorController", "Assets/Demo/DemoCtrl.controller"),
            ("t:Font", "Assets/Demo/DemoFont.ttf"),
            ("t:ScriptableObject", "Assets/Demo/DemoData.asset"),
        ] {
            state.project_search = query.into();
            let res = collect_visible_assets(&state, &tree);
            assert_eq!(res.len(), 1, "query {query}");
            assert_eq!(res[0].path, expected, "query {query}");
        }
    }

    #[test]
    fn search_respects_all_four_scopes() {
        let mut state = EditorState::new(ThemePreset::Noir);
        state.assets = vec![
            make_entry("Assets/SubA/Hero.prefab", "UnityEngine.GameObject", false),
            make_entry(
                "Assets/SubB/HeroAlt.prefab",
                "UnityEngine.GameObject",
                false,
            ),
            make_entry(
                "Packages/com.foo/HeroPkg.prefab",
                "UnityEngine.GameObject",
                false,
            ),
        ];
        let tree = build_folder_tree(&state.assets);
        state.project_current_folder = "Assets/SubA".into();
        state.project_search = "Hero".into();

        state.project_search_scope = ProjectSearchScope::All;
        assert_eq!(collect_visible_assets(&state, &tree).len(), 3);

        state.project_search_scope = ProjectSearchScope::Assets;
        assert_eq!(collect_visible_assets(&state, &tree).len(), 2);

        state.project_search_scope = ProjectSearchScope::Packages;
        let pkg = collect_visible_assets(&state, &tree);
        assert_eq!(pkg.len(), 1);
        assert_eq!(pkg[0].path, "Packages/com.foo/HeroPkg.prefab");

        state.project_search_scope = ProjectSearchScope::CurrentFolder;
        let cur = collect_visible_assets(&state, &tree);
        assert_eq!(cur.len(), 1);
        assert_eq!(cur[0].path, "Assets/SubA/Hero.prefab");
    }
}
