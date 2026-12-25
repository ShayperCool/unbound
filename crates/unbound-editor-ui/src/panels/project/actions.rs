//! Project Browser action dispatch, context menus, inline create/rename bars,
//! asset interactions, and path/file-manager helpers.

use super::{
    FAV_MATERIALS, FAV_MODELS, FAV_PREFABS, FAV_SCENES, FAV_SCRIPTS, InlineRenameState,
    ProjectAction,
};
use crate::{
    bridge::{EditorBridge, NativeGuiCommand, NativeGuiRequest, RefreshFlags},
    layout::EditorTab,
    state::{AssetEntry, EditorState, ProjectBrowserLayout},
    theme::Theme,
};
use egui::{FontId, Key, Margin, Rect, Response, Stroke, Ui, vec2};
use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
};

pub(super) fn show_create_asset_menu(
    ui: &mut Ui,
    target_folder: &str,
    actions: &mut Vec<ProjectAction>,
) {
    if ui.button("Folder").clicked() {
        actions.push(ProjectAction::StartCreate {
            kind: "folder",
            folder: target_folder.to_string(),
        });
        ui.close();
    }
    ui.separator();
    if ui.button("C# Script").clicked() {
        actions.push(ProjectAction::StartCreate {
            kind: "script",
            folder: target_folder.to_string(),
        });
        ui.close();
    }
    ui.menu_button("Shader", |ui| {
        if ui.button("Standard Surface Shader").clicked() {
            actions.push(ProjectAction::StartCreate {
                kind: "shader",
                folder: target_folder.to_string(),
            });
            ui.close();
        }
        if ui.button("Unlit Shader").clicked() {
            actions.push(ProjectAction::StartCreate {
                kind: "unlitshader",
                folder: target_folder.to_string(),
            });
            ui.close();
        }
    });
    ui.separator();
    for (label, kind) in [
        ("Material", "material"),
        ("Prefab", "prefab"),
        ("Scene", "scene"),
        ("Animation Clip", "animationclip"),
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

pub(super) fn show_create_inline_bar(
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
        "shader" => "Standard Surface Shader",
        "unlitshader" => "Unlit Shader",
        "material" => "Material",
        "prefab" => "Prefab",
        "scene" => "Scene",
        "animationclip" => "Animation Clip",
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

pub(super) fn show_rename_inline_bar(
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

pub(super) fn paint_inline_rename_editor(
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
            bridge.send_command(
                NativeGuiCommand::AssetCreate {
                    kind: "folder".into(),
                    path,
                    shader: None,
                    contents: None,
                    type_name: None,
                },
                "Create Folder",
                RefreshFlags::new(false, false, true),
            );
            if state.project_expanded_folders.insert(folder.to_string()) {
                state.project_expanded_version = state.project_expanded_version.wrapping_add(1);
            }
        }
        "script" => {
            let file_name = if name.ends_with(".cs") {
                name.to_string()
            } else {
                format!("{name}.cs")
            };
            let path = format!("{folder}/{file_name}");
            bridge.send_command(
                NativeGuiCommand::AssetCreate {
                    kind: "script".into(),
                    path,
                    shader: None,
                    contents: None,
                    type_name: None,
                },
                "Create C# Script",
                RefreshFlags::new(false, false, true),
            );
        }
        "material" => {
            let file_name = if name.ends_with(".mat") {
                name.to_string()
            } else {
                format!("{name}.mat")
            };
            let path = format!("{folder}/{file_name}");
            bridge.send_command(
                NativeGuiCommand::AssetCreate {
                    kind: "material".into(),
                    path,
                    shader: Some("Standard".into()),
                    contents: None,
                    type_name: None,
                },
                "Create Material",
                RefreshFlags::new(false, false, true),
            );
        }
        "shader" | "unlitshader" => {
            let file_name = if name.ends_with(".shader") {
                name.to_string()
            } else {
                format!("{name}.shader")
            };
            let path = format!("{folder}/{file_name}");
            bridge.send_command(
                NativeGuiCommand::AssetCreate {
                    kind: kind.to_string(),
                    path,
                    shader: None,
                    contents: None,
                    type_name: None,
                },
                "Create Shader",
                RefreshFlags::new(false, false, true),
            );
        }
        "prefab" => {
            let file_name = if name.ends_with(".prefab") {
                name.to_string()
            } else {
                format!("{name}.prefab")
            };
            let path = format!("{folder}/{file_name}");
            bridge.send_command(
                NativeGuiCommand::AssetCreate {
                    kind: "prefab".into(),
                    path,
                    shader: None,
                    contents: None,
                    type_name: None,
                },
                "Create Prefab",
                RefreshFlags::new(false, false, true),
            );
        }
        "animationclip" => {
            let file_name = if name.ends_with(".anim") {
                name.to_string()
            } else {
                format!("{name}.anim")
            };
            let path = format!("{folder}/{file_name}");
            bridge.send_command(
                NativeGuiCommand::AssetCreate {
                    kind: "animationclip".into(),
                    path,
                    shader: None,
                    contents: None,
                    type_name: None,
                },
                "Create Animation Clip",
                RefreshFlags::new(false, false, true),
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
            bridge.send_command(
                NativeGuiCommand::AssetCreate {
                    kind: "text".into(),
                    path,
                    shader: None,
                    contents: Some(scene_yaml.into()),
                    type_name: None,
                },
                "Create Scene",
                RefreshFlags::new(false, false, true),
            );
        }
        _ => {}
    }
    state.toast(format!("Creating {name}..."));
}

#[allow(clippy::too_many_arguments)]
pub(super) fn handle_asset_interactions(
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

pub(super) fn show_asset_context_menu(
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
        if !asset.is_folder && ui.button("Open").clicked() {
            actions.push(ProjectAction::OpenAsset {
                asset: asset.clone(),
                from_search: false,
            });
            ui.close();
        }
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
        if !asset.is_folder && ui.button("Find References In Scene").clicked() {
            actions.push(ProjectAction::FindReferencesInScene {
                path: asset.path.clone(),
                name: asset.name.clone(),
            });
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
        if ui.button("Reimport All").clicked() {
            actions.push(ProjectAction::RefreshAssets);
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

pub(super) fn apply_project_action(
    action: ProjectAction,
    ctx: &egui::Context,
    state: &mut EditorState,
    bridge: &EditorBridge,
    rename_state: &mut Option<InlineRenameState>,
) {
    match action {
        ProjectAction::NavigateFolder(folder) => {
            expand_ancestors(&folder, &mut state.project_expanded_folders);
            state.project_expanded_version = state.project_expanded_version.wrapping_add(1);
            state.project_current_folder = folder;
        }
        ProjectAction::ToggleFolderExpand(folder) => {
            if !state.project_expanded_folders.remove(&folder) {
                state.project_expanded_folders.insert(folder);
            }
            state.project_expanded_version = state.project_expanded_version.wrapping_add(1);
        }
        ProjectAction::ExpandAllFolders => {
            for folder in state.project_folder_children.keys() {
                state.project_expanded_folders.insert(folder.clone());
            }
            state.project_expanded_version = state.project_expanded_version.wrapping_add(1);
        }
        ProjectAction::CollapseAllFolders => {
            state.project_expanded_folders.clear();
            state.project_expanded_folders.insert("Assets".to_string());
            state.project_expanded_version = state.project_expanded_version.wrapping_add(1);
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
            state.selected_sub_asset = None;
            select_asset_for_inspector(&path, state, bridge);
        }
        ProjectAction::SelectSubAsset(sub) => {
            let parent_path = sub.asset_path.clone();
            state.selected_sub_asset = Some(sub);
            select_asset_for_inspector(&parent_path, state, bridge);
        }
        ProjectAction::ToggleSubAssets(path) => {
            if !state.project_expanded_sub_assets.remove(&path) {
                state.project_expanded_sub_assets.insert(path.clone());
                if !state.project_sub_assets.contains_key(&path)
                    && state.project_sub_assets_in_flight.insert(path.clone())
                {
                    bridge.request_native(NativeGuiRequest::AssetSubAssetsGet { path });
                }
            }
        }
        ProjectAction::FindReferencesInScene { path, name } => {
            bridge.request_native(NativeGuiRequest::FindReferencesInScene {
                target_id: path,
                label: name,
            });
            state.open_tab(EditorTab::Inspector);
        }
        ProjectAction::OpenAsset { asset, from_search } => {
            if asset.is_folder {
                if from_search {
                    state.project_search.clear();
                    state.project_type_filter.clear();
                    state.project_label_filter.clear();
                }
                expand_ancestors(&asset.path, &mut state.project_expanded_folders);
                state.project_expanded_folders.insert(asset.path.clone());
                state.project_expanded_version = state.project_expanded_version.wrapping_add(1);
                state.project_current_folder = asset.path.clone();
                if state.project_layout == ProjectBrowserLayout::OneColumn {
                    select_asset_for_inspector(&asset.path, state, bridge);
                }
            } else {
                select_asset_for_inspector(&asset.path, state, bridge);
                let lower = asset.path.to_ascii_lowercase();
                if lower.ends_with(".unity") {
                    bridge.send_command(
                        NativeGuiCommand::SceneOpen {
                            path: asset.path,
                            mode: "Single".into(),
                        },
                        "Open Scene",
                        RefreshFlags::new(true, true, false),
                    );
                } else if lower.ends_with(".prefab") {
                    crate::app::request_prefab_stage_exit(
                        state,
                        bridge,
                        crate::state::PrefabStageExitAction::OpenPrefab {
                            asset_path: asset.path,
                            opened_from_instance_id: None,
                            mode: 1,
                        },
                    );
                } else if lower.ends_with(".anim") {
                    state.animation_clip_path = asset.path.clone();
                    bridge.request_native(NativeGuiRequest::AnimationClipGet { path: asset.path });
                    state.open_tab(EditorTab::Animation);
                } else if lower.ends_with(".controller") {
                    state.animator_controller_path = asset.path.clone();
                    bridge.request_native(NativeGuiRequest::AnimatorControllerInspect {
                        path: asset.path,
                    });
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
                "shader" => "NewSurfaceShader",
                "unlitshader" => "NewUnlitShader",
                "material" => "NewMaterial",
                "prefab" => "NewPrefab",
                "scene" => "NewScene",
                "animationclip" => "NewAnimation",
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
            state.project_thumbnails.invalidate_path(&source_path);
            state.project_sub_assets.remove(&source_path);
            bridge.send_command(
                NativeGuiCommand::AssetMove {
                    source_path,
                    dest_path,
                },
                "Rename Asset",
                RefreshFlags::new(false, true, true),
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
            let leaf = source_path
                .rsplit('/')
                .next()
                .unwrap_or(&source_path)
                .to_string();
            let dest_path = format!("{target_folder}/{leaf}");
            if state.selected_asset_path.as_deref() == Some(source_path.as_str()) {
                state.selected_asset_path = Some(dest_path.clone());
            }
            if state.project_expanded_folders.insert(target_folder) {
                state.project_expanded_version = state.project_expanded_version.wrapping_add(1);
            }
            state.project_thumbnails.invalidate_path(&source_path);
            state.project_sub_assets.remove(&source_path);
            state.project_sub_assets_in_flight.remove(&source_path);
            bridge.send_command(
                NativeGuiCommand::AssetMove {
                    source_path,
                    dest_path,
                },
                "Move Asset",
                RefreshFlags::new(false, true, true),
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
            state.project_thumbnails.invalidate_all();
            state.project_sub_assets.clear();
            state.project_sub_assets_in_flight.clear();
            bridge.send_command(
                NativeGuiCommand::AssetRefresh,
                "Refresh Assets",
                RefreshFlags::new(false, false, true),
            );
            state.toast("Refreshing AssetDatabase...");
        }
        ProjectAction::ShowInInspector(path) => {
            select_asset_for_inspector(&path, state, bridge);
            state.open_tab(EditorTab::Inspector);
        }
        ProjectAction::Reimport(path) => {
            state.project_thumbnails.invalidate_path(&path);
            state.project_sub_assets.remove(&path);
            state.project_sub_assets_in_flight.remove(&path);
            bridge.send_command(
                NativeGuiCommand::AssetReimport { path },
                "Reimport Asset",
                RefreshFlags::new(false, true, true),
            );
            state.toast("Reimporting asset...");
        }
        ProjectAction::Duplicate(path) => {
            let dest = make_copy_path(&path, &state.assets);
            bridge.send_command(
                NativeGuiCommand::AssetCopy {
                    source_path: path,
                    dest_path: dest,
                },
                "Duplicate Asset",
                RefreshFlags::new(false, false, true),
            );
        }
        ProjectAction::Delete(path) => {
            if is_root_folder(&path) {
                return;
            }
            if state.selected_asset_path.as_deref() == Some(path.as_str()) {
                state.selected_asset_path = None;
                state.selected_sub_asset = None;
            }
            state.project_thumbnails.invalidate_path(&path);
            state.project_sub_assets.remove(&path);
            state.project_expanded_sub_assets.remove(&path);
            bridge.send_command(
                NativeGuiCommand::AssetDelete { path },
                "Delete Asset",
                RefreshFlags::new(false, true, true),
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
        bridge.send_command(
            NativeGuiCommand::EditorSelectionSet {
                clear: true,
                ids: Vec::new(),
                active_id: None,
            },
            "Select Asset",
            RefreshFlags::new(false, true, false),
        );
    }
}

pub(super) fn project_roots(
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

pub(super) fn synthetic_folder_entry(path: &str) -> AssetEntry {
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
        has_sub_assets: false,
        parent_folder,
        labels: Vec::new(),
    }
}

pub(super) fn is_root_folder(path: &str) -> bool {
    path == "Assets" || path == "Packages"
}

pub(super) fn can_move_asset_into(source_path: &str, target_folder: &str) -> bool {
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

pub(super) fn effective_writable_folder(current: &str) -> String {
    if current.starts_with("Assets") {
        current.to_string()
    } else {
        "Assets".to_string()
    }
}

pub(super) fn effective_search_folder(current: &str) -> &str {
    if current.starts_with("__fav::") || current.is_empty() {
        "Assets"
    } else {
        current
    }
}

pub(super) fn favorite_display_name(folder: &str) -> &str {
    match folder {
        FAV_MATERIALS => "All Materials",
        FAV_MODELS => "All Models",
        FAV_PREFABS => "All Prefabs",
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

pub(super) fn reveal_menu_label() -> &'static str {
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
