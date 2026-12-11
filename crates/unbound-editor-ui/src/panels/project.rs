//! Unity-style two-column Project Browser with Favorites, collapsible `Assets/` & `Packages/`
//! folder tree, breadcrumbs, type filter, search, tight dense icon tiles (~72% icon fill with
//! 4px padding and crisp 1-line truncated label), and a Unity-style icon size slider
//! (`16.0..=96.0`) that smoothly switches to a compact 1-row list view when `<= 22.0`.

use crate::{
    bridge::{EditorBridge, RequestTag},
    layout::EditorTab,
    state::{AssetEntry, EditorState},
    theme::Theme,
    widgets::{self, IconKind},
};
use egui::{
    Align2, Color32, CornerRadius, FontId, Key, Margin, Pos2, Rect, Response, Sense, Stroke, Ui,
    pos2, vec2,
};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet, HashSet};

const LIST_VIEW_THRESHOLD: f32 = 22.0;
const TILE_PAD: f32 = 4.0;
const TILE_LABEL_H: f32 = 15.0;
const LIST_ROW_H: f32 = 21.0;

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
    "Mesh",
    "Animation",
];

enum ProjectAction {
    NavigateFolder(String),
    ToggleFolderExpand(String),
    ToggleFavoriteFolder(String),
    SelectAsset(String),
    OpenAsset(AssetEntry),
    StartCreate { kind: &'static str, folder: String },
    RefreshAssets,
    ShowInInspector(String),
    Reimport(String),
    Duplicate(String),
    Delete(String),
}

pub fn show(ui: &mut Ui, state: &mut EditorState, bridge: &EditorBridge) {
    let theme = state.theme.clone();
    let mut actions: Vec<ProjectAction> = Vec::new();

    let pointer_down = ui.input(|i| i.pointer.primary_down());
    let pointer_released = ui.input(|i| i.pointer.primary_released());
    if ui.input(|i| i.key_pressed(Key::Escape)) {
        state.project_drag_asset = None;
        state.project_create_modal = None;
    }

    let create_target_folder = effective_writable_folder(&state.project_current_folder);

    // 1. Top subbar: `+` create menu, Refresh, clickable breadcrumbs, Type filter combo, search box.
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

                // Right-aligned search box & type filter combo
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 5.0;

                    ui.allocate_ui_with_layout(
                        vec2(148.0, 20.0),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            widgets::search_field(
                                ui,
                                &theme,
                                &mut state.project_search,
                                "Search Assets...",
                            );
                        },
                    );

                    let current_type_label = if state.project_type_filter.is_empty() {
                        "All"
                    } else {
                        state.project_type_filter.as_str()
                    };
                    egui::ComboBox::from_id_salt(ui.scope_id().with("project_type_filter"))
                        .width(86.0)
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
                        show_breadcrumbs(ui, &theme, &state.project_current_folder, &mut actions);
                    });
                });
            });
        });

    // 2. Bottom bar: selected asset path on left + smooth Unity icon size slider (`16..=96`) on right.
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
                // Right side: Unity-style icon size slider
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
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

                    // Left side: selected asset path (or current folder)
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        let display_path =
                            state.selected_asset_path.as_deref().unwrap_or_else(|| {
                                favorite_display_name(&state.project_current_folder)
                            });
                        let (ic, col) = if let Some(sel_path) = state.selected_asset_path.as_deref()
                        {
                            if let Some(entry) = state.assets.iter().find(|a| a.path == sel_path) {
                                widgets::asset_icon_and_color(
                                    &entry.asset_type,
                                    &entry.path,
                                    entry.is_folder,
                                    &theme,
                                )
                            } else {
                                widgets::asset_icon_and_color("", sel_path, false, &theme)
                            }
                        } else {
                            (IconKind::Folder, theme.text_2)
                        };
                        widgets::icon_widget(ui, 12.0, ic, col);
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(display_path)
                                    .size(11.0)
                                    .color(theme.text_2),
                            )
                            .truncate(),
                        );
                    });
                });
            });
        });

    // Build folder hierarchy from cached assets (includes inferred intermediate folders).
    let folder_children = build_folder_tree(&state.assets);

    // 3. Left sidebar: Favorites + collapsible `Assets/` and `Packages/` folder tree.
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

                    sidebar_section_header(ui, &theme, "Favorites");

                    for (key, label, icon, color) in [
                        (
                            FAV_PREFABS,
                            "All Prefabs",
                            IconKind::Prefab,
                            theme.sem_prefab,
                        ),
                        (
                            FAV_MATERIALS,
                            "All Materials",
                            IconKind::Material,
                            theme.text,
                        ),
                        (FAV_SCRIPTS, "All Scripts", IconKind::Script, theme.text_2),
                        (FAV_SCENES, "All Scenes", IconKind::Scene, theme.text),
                    ] {
                        let selected = state.project_current_folder == key;
                        let resp = paint_sidebar_row(
                            ui, &theme, 0, false, false, selected, icon, color, label,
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
                            &theme,
                            0,
                            false,
                            false,
                            selected,
                            IconKind::Folder,
                            theme.sem_warn,
                            label,
                        )
                        .on_hover_text(fav_folder);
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

                    // Root trees: Assets & Packages
                    let fav_set: HashSet<&str> =
                        state.project_favorites.iter().map(String::as_str).collect();
                    let roots = if folder_children.contains_key("Packages")
                        || state.assets.iter().any(|a| a.path.starts_with("Packages/"))
                    {
                        vec!["Assets", "Packages"]
                    } else {
                        vec!["Assets"]
                    };
                    for root in roots {
                        draw_folder_tree_node(
                            ui,
                            &theme,
                            root,
                            0,
                            &folder_children,
                            &state.project_expanded_folders,
                            &state.project_current_folder,
                            &fav_set,
                            &mut actions,
                        );
                    }
                });
        });

    // 4. Right content area: inline create prompt (if open) + grid/list view of visible assets.
    let visible_entries = collect_visible_assets(state, &folder_children);
    let mut new_drag_asset: Option<String> = None;

    egui::CentralPanel::default()
        .frame(
            egui::Frame::NONE
                .fill(theme.panel)
                .inner_margin(Margin::same(4)),
        )
        .show(ui, |ui| {
            // Optional inline Create Asset prompt
            if state.project_create_modal.is_some() {
                show_create_inline_bar(ui, &theme, state, bridge, &create_target_folder);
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
                            let msg = if !state.project_search.trim().is_empty()
                                || !state.project_type_filter.is_empty()
                            {
                                "No matching assets"
                            } else {
                                "This folder is empty"
                            };
                            ui.label(egui::RichText::new(msg).size(11.5).color(theme.text_3));
                        });
                    } else if state.project_icon_size <= LIST_VIEW_THRESHOLD {
                        // Compact 1-row list view
                        ui.spacing_mut().item_spacing.y = 0.0;
                        let sel_path = state.selected_asset_path.as_deref();
                        for (idx, asset) in visible_entries.iter().enumerate() {
                            let is_selected = sel_path == Some(asset.path.as_str());
                            let resp = paint_list_row(ui, &theme, asset, idx, is_selected);
                            handle_asset_interactions(
                                &resp,
                                asset,
                                &create_target_folder,
                                &state.project_favorites,
                                &mut actions,
                                &mut new_drag_asset,
                            );
                        }
                    } else {
                        // Tight, dense icon tile grid (~72% icon fill, 4px padding, crisp 1-line truncated label)
                        let s = state.project_icon_size;
                        let gap = 4.0;
                        let tile_w = (s + TILE_PAD * 2.0 + 10.0).max(54.0);
                        let tile_h = s + TILE_LABEL_H + TILE_PAD * 2.0;
                        let avail_w = ui.available_width().max(tile_w);
                        let cols = (((avail_w + gap) / (tile_w + gap)).floor() as usize).max(1);
                        let sel_path = state.selected_asset_path.as_deref();

                        ui.spacing_mut().item_spacing = vec2(gap, gap);
                        for chunk in visible_entries.chunks(cols) {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = gap;
                                for asset in chunk {
                                    let is_selected = sel_path == Some(asset.path.as_str());
                                    let resp = paint_dense_tile(
                                        ui,
                                        &theme,
                                        asset,
                                        vec2(tile_w, tile_h),
                                        is_selected,
                                    );
                                    handle_asset_interactions(
                                        &resp,
                                        asset,
                                        &create_target_folder,
                                        &state.project_favorites,
                                        &mut actions,
                                        &mut new_drag_asset,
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
                            show_create_asset_menu(ui, &create_target_folder, &mut actions);
                        });
                        ui.separator();
                        if ui.button("Refresh").clicked() {
                            actions.push(ProjectAction::RefreshAssets);
                            ui.close();
                        }
                    });
                });
        });

    // Manage `.prefab` drag state (order-independent with Hierarchy drop handling).
    if let Some(path) = new_drag_asset {
        state.project_drag_asset = Some(path);
    } else if !pointer_down && !pointer_released {
        state.project_drag_asset = None;
    }

    if let Some(drag_path) = state.project_drag_asset.as_deref()
        && let Some(pos) = ui.ctx().pointer_latest_pos()
    {
        let label = drag_path.rsplit('/').next().unwrap_or(drag_path);
        paint_prefab_drag_ghost(ui.ctx(), &theme, pos, label);
    }

    for action in actions {
        apply_project_action(action, state, bridge);
    }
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
fn draw_folder_tree_node(
    ui: &mut Ui,
    theme: &Theme,
    folder_path: &str,
    depth: usize,
    tree: &BTreeMap<String, BTreeSet<String>>,
    expanded: &HashSet<String>,
    current_folder: &str,
    favorites: &HashSet<&str>,
    actions: &mut Vec<ProjectAction>,
) {
    let children = tree.get(folder_path);
    let has_children = children.is_some_and(|c| !c.is_empty());
    let is_expanded = expanded.contains(folder_path);
    let is_selected = current_folder == folder_path;
    let label = folder_path.rsplit('/').next().unwrap_or(folder_path);
    let icon = if is_expanded || is_selected {
        IconKind::FolderOpen
    } else {
        IconKind::Folder
    };

    let (row_rect, resp) = paint_sidebar_row_with_rect(
        ui,
        theme,
        depth,
        has_children,
        is_expanded,
        is_selected,
        icon,
        if is_selected {
            theme.text
        } else {
            theme.text_2
        },
        label,
    );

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
            draw_folder_tree_node(
                ui,
                theme,
                child,
                depth + 1,
                tree,
                expanded,
                current_folder,
                favorites,
                actions,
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
    icon: IconKind,
    icon_color: Color32,
    label: &str,
) -> Response {
    paint_sidebar_row_with_rect(
        ui,
        theme,
        depth,
        has_children,
        is_expanded,
        is_selected,
        icon,
        icon_color,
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
    icon: IconKind,
    icon_color: Color32,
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

        let indent = 6.0 + (depth as f32) * 12.0;
        let chev_center = pos2(rect.left() + indent + 6.0, rect.center().y);
        if has_children {
            widgets::paint_icon(
                painter,
                Rect::from_center_size(chev_center, vec2(9.0, 9.0)),
                if is_expanded {
                    IconKind::ChevronDown
                } else {
                    IconKind::ChevronRight
                },
                theme.text_3,
            );
        }
        let icon_x = if has_children || depth > 0 {
            rect.left() + indent + 20.0
        } else {
            rect.left() + 16.0
        };
        widgets::paint_icon(
            painter,
            Rect::from_center_size(pos2(icon_x, rect.center().y), vec2(12.0, 12.0)),
            icon,
            icon_color,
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

/// Paints a tight, dense Unity-style asset tile:
/// - `4px` outer padding
/// - Vector icon cleanly fills ~72% of the tile height
/// - Crisp 1-line truncated filename directly below
fn paint_dense_tile(
    ui: &mut Ui,
    theme: &Theme,
    asset: &AssetEntry,
    size: egui::Vec2,
    is_selected: bool,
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

        let (icon, icon_color) =
            widgets::asset_icon_and_color(&asset.asset_type, &asset.path, asset.is_folder, theme);

        // Tight icon box (~72% of tile height) with 4px top/side padding.
        let icon_area_h = (rect.height() - TILE_LABEL_H - TILE_PAD * 2.0).max(16.0);
        let icon_side = icon_area_h.min(rect.width() - TILE_PAD * 2.0);
        let icon_center = pos2(rect.center().x, rect.top() + TILE_PAD + icon_area_h * 0.5);
        let icon_rect = Rect::from_center_size(icon_center, vec2(icon_side, icon_side));
        widgets::paint_icon(painter, icon_rect, icon, icon_color);

        // Crisp 1-line truncated filename directly below icon.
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

/// Paints a compact 1-row list item when `project_icon_size <= 22.0`.
fn paint_list_row(
    ui: &mut Ui,
    theme: &Theme,
    asset: &AssetEntry,
    idx: usize,
    is_selected: bool,
) -> Response {
    let avail_w = ui.available_width().max(1.0);
    let (rect, resp) = ui.allocate_exact_size(vec2(avail_w, LIST_ROW_H), Sense::click_and_drag());
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        if is_selected {
            painter.rect_filled(rect, CornerRadius::ZERO, theme.selected_strong);
        } else if resp.hovered() {
            painter.rect_filled(rect, CornerRadius::ZERO, theme.hover);
        } else if idx % 2 == 1 {
            painter.rect_filled(rect, CornerRadius::ZERO, theme.panel_alt);
        }

        let (icon, icon_color) =
            widgets::asset_icon_and_color(&asset.asset_type, &asset.path, asset.is_folder, theme);
        let icon_rect =
            Rect::from_center_size(pos2(rect.left() + 13.0, rect.center().y), vec2(13.0, 13.0));
        widgets::paint_icon(painter, icon_rect, icon, icon_color);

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
        let text_rect = Rect::from_min_max(
            pos2(text_left, rect.top()),
            pos2((type_x - 8.0).max(text_left + 16.0), rect.bottom()),
        );
        let text_col = if is_selected {
            theme.text
        } else {
            theme.text_2
        };
        let galley =
            painter.layout_no_wrap(asset.name.clone(), FontId::proportional(11.5), text_col);
        painter.with_clip_rect(text_rect).galley(
            pos2(text_rect.left(), rect.center().y - galley.size().y * 0.5),
            galley,
            text_col,
        );
    }
    resp.on_hover_text(&asset.path)
}

fn handle_asset_interactions(
    resp: &Response,
    asset: &AssetEntry,
    create_folder: &str,
    favorites: &[String],
    actions: &mut Vec<ProjectAction>,
    new_drag_asset: &mut Option<String>,
) {
    if resp.double_clicked() {
        actions.push(ProjectAction::OpenAsset(asset.clone()));
    } else if resp.clicked() {
        actions.push(ProjectAction::SelectAsset(asset.path.clone()));
    }

    if resp.drag_started() && asset.path.to_ascii_lowercase().ends_with(".prefab") {
        *new_drag_asset = Some(asset.path.clone());
    }

    let is_fav = asset.is_folder && favorites.iter().any(|f| f == &asset.path);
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
        ui.separator();
        if ui.button("Delete").clicked() {
            actions.push(ProjectAction::Delete(asset.path.clone()));
            ui.close();
        }
    });
}

fn apply_project_action(action: ProjectAction, state: &mut EditorState, bridge: &EditorBridge) {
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
        ProjectAction::ToggleFavoriteFolder(folder) => {
            if let Some(pos) = state.project_favorites.iter().position(|f| f == &folder) {
                state.project_favorites.remove(pos);
            } else {
                state.project_favorites.push(folder);
            }
        }
        ProjectAction::SelectAsset(path) => {
            select_asset_for_inspector(&path, state, bridge);
        }
        ProjectAction::OpenAsset(asset) => {
            if asset.is_folder {
                expand_ancestors(&asset.path, &mut state.project_expanded_folders);
                state.project_current_folder = asset.path;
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

fn build_folder_tree(assets: &[AssetEntry]) -> BTreeMap<String, BTreeSet<String>> {
    let mut tree: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    tree.entry("Assets".into()).or_default();

    for asset in assets {
        let folder_path = if asset.is_folder {
            asset.path.as_str()
        } else {
            asset.parent_folder.as_str()
        };
        if folder_path.is_empty() {
            continue;
        }
        let mut cur = folder_path;
        loop {
            tree.entry(cur.to_string()).or_default();
            if let Some((parent, _)) = cur.rsplit_once('/') {
                tree.entry(parent.to_string())
                    .or_default()
                    .insert(cur.to_string());
                cur = parent;
            } else {
                break;
            }
        }
    }
    tree
}

fn collect_visible_assets(
    state: &EditorState,
    folder_tree: &BTreeMap<String, BTreeSet<String>>,
) -> Vec<AssetEntry> {
    let query = state.project_search.trim().to_ascii_lowercase();
    let fav_filter = match state.project_current_folder.as_str() {
        FAV_PREFABS => Some("Prefab"),
        FAV_MATERIALS => Some("Material"),
        FAV_SCRIPTS => Some("Script"),
        FAV_SCENES => Some("Scene"),
        _ => None,
    };
    let active_type = fav_filter.or_else(|| {
        if state.project_type_filter.is_empty() {
            None
        } else {
            Some(state.project_type_filter.as_str())
        }
    });

    let global_mode = !query.is_empty() || active_type.is_some();

    let mut out: Vec<AssetEntry> = Vec::new();
    let mut seen_paths: HashSet<String> = HashSet::new();

    if global_mode {
        for asset in &state.assets {
            if let Some(tf) = active_type {
                if asset.is_folder || !asset_matches_type(asset, tf) {
                    continue;
                }
            }
            if !query.is_empty()
                && !asset.name.to_ascii_lowercase().contains(&query)
                && !asset.path.to_ascii_lowercase().contains(&query)
                && !asset.short_type.to_ascii_lowercase().contains(&query)
            {
                continue;
            }
            if seen_paths.insert(asset.path.clone()) {
                out.push(asset.clone());
            }
        }
    } else {
        let cur = state.project_current_folder.as_str();
        // Include inferred subfolders first so empty or implicit directories are always browsable.
        if let Some(subfolders) = folder_tree.get(cur) {
            for sf in subfolders {
                if seen_paths.insert(sf.clone()) {
                    let name = sf.rsplit('/').next().unwrap_or(sf).to_string();
                    out.push(AssetEntry {
                        path: sf.clone(),
                        name,
                        guid: String::new(),
                        asset_type: "UnityEditor.DefaultAsset".into(),
                        short_type: "Folder".into(),
                        is_folder: true,
                        parent_folder: cur.to_string(),
                    });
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
        })
    });
    out
}

fn asset_matches_type(asset: &AssetEntry, filter: &str) -> bool {
    let lower_path = asset.path.to_ascii_lowercase();
    let lower_type = asset.asset_type.to_ascii_lowercase();
    match filter {
        "Prefab" => lower_path.ends_with(".prefab") || lower_type.contains("prefab"),
        "Scene" => lower_path.ends_with(".unity") || lower_type.contains("sceneasset"),
        "Script" => lower_path.ends_with(".cs") || lower_type.contains("monoscript"),
        "Material" => lower_path.ends_with(".mat") || lower_type.contains("material"),
        "Texture" => {
            lower_path.ends_with(".png")
                || lower_path.ends_with(".jpg")
                || lower_path.ends_with(".jpeg")
                || lower_path.ends_with(".tga")
                || lower_path.ends_with(".psd")
                || lower_path.ends_with(".exr")
                || lower_type.contains("texture")
                || lower_type.contains("sprite")
        }
        "Audio" => {
            lower_path.ends_with(".wav")
                || lower_path.ends_with(".ogg")
                || lower_path.ends_with(".mp3")
                || lower_type.contains("audioclip")
        }
        "Mesh" => {
            lower_path.ends_with(".fbx")
                || lower_path.ends_with(".obj")
                || lower_path.ends_with(".glb")
                || lower_path.ends_with(".gltf")
                || lower_type.contains("mesh")
        }
        "Animation" => {
            lower_path.ends_with(".anim")
                || lower_path.ends_with(".controller")
                || lower_type.contains("animation")
                || lower_type.contains("animator")
        }
        _ => true,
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

fn paint_prefab_drag_ghost(ctx: &egui::Context, theme: &Theme, pos: Pos2, label: &str) {
    let painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Tooltip,
        egui::Id::NULL.with("project_prefab_drag_ghost"),
    ));
    let galley = painter.layout_no_wrap(label.to_string(), FontId::proportional(11.0), theme.text);
    let size = vec2(galley.size().x + 28.0, 22.0);
    let rect = Rect::from_min_size(pos + vec2(12.0, 10.0), size);
    painter.rect(
        rect,
        CornerRadius::same(4),
        theme.elevated,
        Stroke::new(1.0, theme.sem_prefab),
        egui::StrokeKind::Inside,
    );
    widgets::paint_icon(
        &painter,
        Rect::from_center_size(pos2(rect.left() + 11.0, rect.center().y), vec2(12.0, 12.0)),
        IconKind::Prefab,
        theme.sem_prefab,
    );
    painter.galley(
        pos2(rect.left() + 21.0, rect.center().y - galley.size().y * 0.5),
        galley,
        theme.text,
    );
}

fn effective_writable_folder(current: &str) -> String {
    if current.starts_with("Assets") {
        current.to_string()
    } else {
        "Assets".to_string()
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
