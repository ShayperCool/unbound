use super::EditorApp;
use crate::{
    bridge::{EditorBridge, EditorCameraPatch, NativeGuiCommand, RefreshFlags},
    layout::EditorTab,
    shortcuts::ShortcutAction,
    state::{ActiveViewportKind, EditorState, PrefabStageExitAction},
};

impl EditorApp {
    pub(super) fn execute_shortcuts(
        &mut self,
        actions: &[ShortcutAction],
        had_modal_or_drag: bool,
    ) {
        for &action in actions {
            match action {
                ShortcutAction::SetTool(tool) => {
                    self.state.active_tool = tool;
                    self.bridge.send_command(
                        NativeGuiCommand::EditorToolSet {
                            tool: Some(tool.as_mcp_str().into()),
                            pivot_space: None,
                        },
                        "Set Tool",
                        RefreshFlags::NONE,
                    );
                }
                ShortcutAction::TogglePivotMode => {
                    self.state.pivot_mode = self.state.pivot_mode.toggle();
                    self.bridge.send_command(
                        NativeGuiCommand::EditorCameraSet {
                            patch: Box::new(EditorCameraPatch {
                                pivot_mode: Some(self.state.pivot_mode.as_mcp_str().into()),
                                ..Default::default()
                            }),
                        },
                        "Toggle Pivot Mode",
                        RefreshFlags::NONE,
                    );
                }
                ShortcutAction::TogglePivotSpace => {
                    self.state.pivot_space = self.state.pivot_space.toggle();
                    self.bridge.send_command(
                        NativeGuiCommand::EditorToolSet {
                            tool: None,
                            pivot_space: Some(self.state.pivot_space.as_mcp_str().into()),
                        },
                        "Toggle Pivot Space",
                        RefreshFlags::NONE,
                    );
                }
                ShortcutAction::Toggle2DMode => {
                    self.state.scene_2d_mode = !self.state.scene_2d_mode;
                    self.state.scene_orthographic = self.state.scene_2d_mode;
                    self.bridge.send_command(
                        NativeGuiCommand::EditorCameraSet {
                            patch: Box::new(EditorCameraPatch {
                                is_2d: Some(self.state.scene_2d_mode),
                                ..Default::default()
                            }),
                        },
                        if self.state.scene_2d_mode {
                            "Enable 2D View"
                        } else {
                            "Disable 2D View"
                        },
                        RefreshFlags::NONE,
                    );
                }
                ShortcutAction::FrameSelected => {
                    if let Some(id) = self.state.active_selection_id.clone() {
                        self.bridge.send_command(
                            NativeGuiCommand::EditorCameraFocus {
                                target_id: Some(id),
                            },
                            "Frame Selected",
                            RefreshFlags::NONE,
                        );
                    }
                }
                ShortcutAction::ToggleLockToSelected => {
                    self.state.scene_lock_to_selected = !self.state.scene_lock_to_selected;
                    self.bridge.send_command(
                        NativeGuiCommand::EditorCameraSet {
                            patch: Box::new(EditorCameraPatch {
                                lock_to_selected: Some(self.state.scene_lock_to_selected),
                                ..Default::default()
                            }),
                        },
                        if self.state.scene_lock_to_selected {
                            "Lock to Selected"
                        } else {
                            "Unlock from Selected"
                        },
                        RefreshFlags::NONE,
                    );
                }
                ShortcutAction::AlignWithView => {
                    trigger_align_with_view(&mut self.state, &self.bridge);
                }
                ShortcutAction::MoveToView => {
                    trigger_move_to_view(&mut self.state, &self.bridge);
                }
                ShortcutAction::ToggleGridSnapping => {
                    self.state.scene_snap_enabled = !self.state.scene_snap_enabled;
                    self.bridge.send_command(
                        NativeGuiCommand::EditorCameraSet {
                            patch: Box::new(EditorCameraPatch {
                                snap_enabled: Some(self.state.scene_snap_enabled),
                                ..Default::default()
                            }),
                        },
                        if self.state.scene_snap_enabled {
                            "Grid Snapping On"
                        } else {
                            "Grid Snapping Off"
                        },
                        RefreshFlags::NONE,
                    );
                }
                ShortcutAction::DecreaseGridSize => {
                    self.state.scene_snap_step =
                        (self.state.scene_snap_step * 0.5).clamp(0.0625, 64.0);
                    self.bridge.send_command(
                        NativeGuiCommand::EditorCameraSet {
                            patch: Box::new(EditorCameraPatch {
                                move_snap: Some(self.state.scene_snap_step),
                                ..Default::default()
                            }),
                        },
                        "Decrease Grid Size",
                        RefreshFlags::NONE,
                    );
                    self.state
                        .toast(format!("Grid size: {:.4}", self.state.scene_snap_step));
                }
                ShortcutAction::IncreaseGridSize => {
                    self.state.scene_snap_step =
                        (self.state.scene_snap_step * 2.0).clamp(0.0625, 64.0);
                    self.bridge.send_command(
                        NativeGuiCommand::EditorCameraSet {
                            patch: Box::new(EditorCameraPatch {
                                move_snap: Some(self.state.scene_snap_step),
                                ..Default::default()
                            }),
                        },
                        "Increase Grid Size",
                        RefreshFlags::NONE,
                    );
                    self.state
                        .toast(format!("Grid size: {:.4}", self.state.scene_snap_step));
                }
                ShortcutAction::PushGridToSelected => {
                    if self.state.active_selection_id.is_some() {
                        self.bridge.send_command(
                            NativeGuiCommand::EditorCameraSet {
                                patch: Box::new(EditorCameraPatch {
                                    push_grid_to_selected: Some(true),
                                    ..Default::default()
                                }),
                            },
                            "Push Grid to Selected",
                            RefreshFlags::NONE,
                        );
                        self.state.toast("Grid pushed to selected object");
                    }
                }
                ShortcutAction::ResetGrid => {
                    self.state.scene_grid_offset = [0.0, 0.0, 0.0];
                    self.state.scene_snap_step = 0.25;
                    self.bridge.send_command(
                        NativeGuiCommand::EditorCameraSet {
                            patch: Box::new(EditorCameraPatch {
                                grid_offset: Some([0.0, 0.0, 0.0]),
                                move_snap: Some(0.25),
                                ..Default::default()
                            }),
                        },
                        "Reset Grid",
                        RefreshFlags::NONE,
                    );
                    self.state.toast("Grid reset");
                }
                ShortcutAction::Undo => {
                    self.bridge.send_command(
                        NativeGuiCommand::Undo { steps: 1 },
                        "Undo",
                        RefreshFlags::new(true, true, false),
                    );
                }
                ShortcutAction::Redo => {
                    self.bridge.send_command(
                        NativeGuiCommand::Redo { steps: 1 },
                        "Redo",
                        RefreshFlags::new(true, true, false),
                    );
                }
                ShortcutAction::SaveScene => {
                    trigger_save_active_stage(&mut self.state, &self.bridge);
                }
                ShortcutAction::SaveSceneAs => {
                    self.state.save_scene_as_modal = Some(default_save_scene_path(&self.state));
                }
                ShortcutAction::NewScene => {
                    self.bridge.send_command(
                        NativeGuiCommand::SceneNew {
                            setup: "DefaultGameObjects".into(),
                            mode: "Single".into(),
                        },
                        "New Scene",
                        RefreshFlags::new(true, true, false),
                    );
                }
                ShortcutAction::OpenScene => {
                    self.state.open_scene_modal_open = true;
                    self.state.open_scene_modal_search.clear();
                }
                ShortcutAction::RefreshAssets => {
                    self.bridge.send_command(
                        NativeGuiCommand::AssetRefresh,
                        "Refresh Assets",
                        RefreshFlags::new(true, true, true),
                    );
                    self.state.toast("Refreshing assets...");
                }
                ShortcutAction::OpenPrefabInContext => {
                    if let Some(active_id) = self.state.active_selection_id.clone()
                        && let Some((node_id, asset_path)) =
                            self.state.find_gameobject(&active_id).and_then(|node| {
                                node.prefab_asset_path
                                    .as_ref()
                                    .filter(|p| p.to_ascii_lowercase().ends_with(".prefab"))
                                    .map(|p| (node.id.clone(), p.clone()))
                            })
                    {
                        request_prefab_stage_exit(
                            &mut self.state,
                            &self.bridge,
                            PrefabStageExitAction::OpenPrefab {
                                asset_path,
                                opened_from_instance_id: Some(node_id),
                                mode: 2,
                            },
                        );
                    }
                }
                ShortcutAction::ExitPrefabStage => {
                    let any_modal_or_drag = had_modal_or_drag
                        || self.state.quick_search_open
                        || self.state.add_component_open
                        || self.state.object_picker.is_some()
                        || self.state.pending_children_confirm.is_some()
                        || self.state.pending_prefab_stage_exit.is_some()
                        || self.state.save_scene_as_modal.is_some()
                        || self.state.open_scene_modal_open
                        || self.state.save_layout_modal.is_some()
                        || self.state.status_progress_popup_open
                        || self.state.project_create_modal.is_some()
                        || self.state.hierarchy_rename.is_some()
                        || self.state.hierarchy_drag_id.is_some()
                        || self.state.project_drag_asset.is_some();
                    if !any_modal_or_drag && self.state.status.prefab_stage_asset_path.is_some() {
                        request_prefab_stage_exit(
                            &mut self.state,
                            &self.bridge,
                            PrefabStageExitAction::CloseBack,
                        );
                    }
                }
                ShortcutAction::SelectAll => {
                    trigger_select_all_hierarchy(&mut self.state, &self.bridge);
                }
                ShortcutAction::DeselectAll => {
                    trigger_deselect_all(&mut self.state, &self.bridge);
                }
                ShortcutAction::ToggleActiveSelf => {
                    let ids: Vec<String> = if self.state.selected_ids.is_empty() {
                        self.state.active_selection_id.clone().into_iter().collect()
                    } else {
                        self.state.selected_ids.clone()
                    };
                    if let Some(first_id) = self
                        .state
                        .active_selection_id
                        .as_deref()
                        .or_else(|| ids.first().map(String::as_str))
                        && let Some(node) = self.state.find_gameobject(first_id)
                    {
                        let next_active = !node.active_self;
                        self.bridge.send_command(
                            NativeGuiCommand::MultiGameObjectModify {
                                ids,
                                name: None,
                                active: Some(next_active),
                                tag: None,
                                layer: None,
                                static_flags_set_mask: 0,
                                static_flags_clear_mask: 0,
                                apply_to_children: false,
                                undo_group_name: Some("Toggle Active".into()),
                            },
                            "Toggle Active",
                            RefreshFlags::new(true, true, false),
                        );
                    }
                }
                ShortcutAction::CopySelected => {
                    let ids: Vec<String> = if self.state.selected_ids.is_empty() {
                        self.state.active_selection_id.clone().into_iter().collect()
                    } else {
                        self.state.selected_ids.clone()
                    };
                    if !ids.is_empty() {
                        self.state.hierarchy_clipboard_count = ids.len();
                        self.bridge.send_command(
                            NativeGuiCommand::GameObjectCopyPaste {
                                action: 0,
                                ids,
                                target_parent_id: None,
                                target_scene: None,
                            },
                            "Copy",
                            RefreshFlags::NONE,
                        );
                    }
                }
                ShortcutAction::CutSelected => {
                    let ids: Vec<String> = if self.state.selected_ids.is_empty() {
                        self.state.active_selection_id.clone().into_iter().collect()
                    } else {
                        self.state.selected_ids.clone()
                    };
                    if !ids.is_empty() {
                        self.state.hierarchy_clipboard_count = ids.len();
                        self.bridge.send_command(
                            NativeGuiCommand::GameObjectCopyPaste {
                                action: 1,
                                ids,
                                target_parent_id: None,
                                target_scene: None,
                            },
                            "Cut",
                            RefreshFlags::new(true, true, false),
                        );
                    }
                }
                ShortcutAction::PasteSelected => {
                    if self.state.hierarchy_clipboard_count > 0 {
                        self.bridge.send_command(
                            NativeGuiCommand::GameObjectCopyPaste {
                                action: 2,
                                ids: Vec::new(),
                                target_parent_id: self.state.active_selection_id.clone(),
                                target_scene: None,
                            },
                            "Paste",
                            RefreshFlags::new(true, true, false),
                        );
                    }
                }
                ShortcutAction::DuplicateSelected => {
                    let ids: Vec<String> = if self.state.selected_ids.is_empty() {
                        self.state.active_selection_id.clone().into_iter().collect()
                    } else {
                        self.state.selected_ids.clone()
                    };
                    if !ids.is_empty() {
                        self.bridge.send_command(
                            NativeGuiCommand::GameObjectCopyPaste {
                                action: 4,
                                ids,
                                target_parent_id: None,
                                target_scene: None,
                            },
                            "Duplicate",
                            RefreshFlags::new(true, true, false),
                        );
                    }
                }
                ShortcutAction::ToggleVisibilitySelected => {
                    let ids: Vec<String> = if self.state.selected_ids.is_empty() {
                        self.state.active_selection_id.clone().into_iter().collect()
                    } else {
                        self.state.selected_ids.clone()
                    };
                    if !ids.is_empty() {
                        self.bridge.send_command(
                            NativeGuiCommand::SceneVisibilitySet {
                                action: 2, // Toggle
                                include_descendants: true,
                                ids,
                            },
                            "Toggle Visibility",
                            RefreshFlags::new(true, false, false),
                        );
                    }
                }
                ShortcutAction::ToggleIsolateSelected => {
                    let ids: Vec<String> = if self.state.selected_ids.is_empty() {
                        self.state.active_selection_id.clone().into_iter().collect()
                    } else {
                        self.state.selected_ids.clone()
                    };
                    if !ids.is_empty() {
                        self.bridge.send_command(
                            NativeGuiCommand::SceneVisibilitySet {
                                action: 3, // Isolate / toggle off when identical
                                include_descendants: true,
                                ids,
                            },
                            "Isolate Visibility",
                            RefreshFlags::new(true, false, false),
                        );
                    } else if self.state.hierarchy_stage_isolated {
                        self.bridge.send_command(
                            NativeGuiCommand::SceneVisibilitySet {
                                action: 4, // ExitIsolation
                                include_descendants: true,
                                ids: Vec::new(),
                            },
                            "Exit Isolation",
                            RefreshFlags::new(true, false, false),
                        );
                    }
                }
                ShortcutAction::TogglePickingSelected => {
                    let ids: Vec<String> = if self.state.selected_ids.is_empty() {
                        self.state.active_selection_id.clone().into_iter().collect()
                    } else {
                        self.state.selected_ids.clone()
                    };
                    if !ids.is_empty() {
                        self.bridge.send_command(
                            NativeGuiCommand::ScenePickingSet {
                                action: 2, // Toggle
                                include_descendants: true,
                                ids,
                            },
                            "Toggle Picking",
                            RefreshFlags::new(true, false, false),
                        );
                    }
                }
                ShortcutAction::DeleteSelected => {
                    for id in self.state.selected_ids.clone() {
                        self.bridge.send_command(
                            NativeGuiCommand::GameObjectDelete { id },
                            "Delete",
                            RefreshFlags::new(true, true, false),
                        );
                    }
                }
                ShortcutAction::RenameSelected => {
                    if let Some(id) = self.state.active_selection_id.clone()
                        && let Some(node) = self.state.find_gameobject(&id)
                    {
                        self.state.hierarchy_rename = Some((id, node.name.clone()));
                    }
                }
                ShortcutAction::CreateEmpty => {
                    self.bridge.send_command(
                        NativeGuiCommand::GameObjectCreate {
                            name: "GameObject".into(),
                            primitive: None,
                            parent_id: None,
                            scene: None,
                            position: None,
                            local_euler: None,
                            components: Vec::new(),
                            light_type: None,
                            select: true,
                            undo_group_name: None,
                        },
                        "Create Empty",
                        RefreshFlags::new(true, true, false),
                    );
                }
                ShortcutAction::CreateEmptyChild => {
                    let parent_id = self.state.active_selection_id.clone();
                    if let Some(pid) = parent_id.as_ref()
                        && self.state.hierarchy_expanded.insert(pid.clone())
                    {
                        self.state.hierarchy_expanded_version =
                            self.state.hierarchy_expanded_version.wrapping_add(1);
                    }
                    self.bridge.send_command(
                        NativeGuiCommand::GameObjectCreate {
                            name: "GameObject".into(),
                            primitive: None,
                            parent_id,
                            scene: None,
                            position: None,
                            local_euler: None,
                            components: Vec::new(),
                            light_type: None,
                            select: true,
                            undo_group_name: Some("Create Empty Child".into()),
                        },
                        "Create Empty Child",
                        RefreshFlags::new(true, true, false),
                    );
                }
                ShortcutAction::TogglePlay => {
                    if self.state.status.is_playing {
                        self.bridge.send_command(
                            NativeGuiCommand::PlayStop,
                            "Stop Play",
                            RefreshFlags::new(true, true, false),
                        );
                    } else {
                        request_prefab_stage_exit(
                            &mut self.state,
                            &self.bridge,
                            PrefabStageExitAction::PlayEnter,
                        );
                    }
                }
                ShortcutAction::TogglePause => {
                    if self.state.status.is_playing {
                        let cmd = if self.state.status.is_paused {
                            NativeGuiCommand::PlayResume
                        } else {
                            NativeGuiCommand::PlayPause
                        };
                        self.bridge
                            .send_command(cmd, "Toggle Pause", RefreshFlags::NONE);
                    }
                }
                ShortcutAction::StepFrame => {
                    if self.state.status.is_playing {
                        self.bridge.send_command(
                            NativeGuiCommand::PlayStep { frames: 1 },
                            "Step",
                            RefreshFlags::new(true, true, false),
                        );
                    }
                }
                ShortcutAction::MaximizeHoveredTab => {
                    self.layout.toggle_maximize_hovered();
                }
                ShortcutAction::OpenQuickSearch => {
                    self.state.quick_search_open = !self.state.quick_search_open;
                    self.state.quick_search_selected_idx = 0;
                }
                ShortcutAction::OpenPreferences => {
                    self.layout.focus_or_open(EditorTab::Preferences);
                }
                ShortcutAction::OpenShortcutsManager => {
                    self.layout.focus_or_open(EditorTab::ShortcutsManager);
                }
                ShortcutAction::ToggleSceneOverlays => {
                    self.state.scene_overlays.visible = !self.state.scene_overlays.visible;
                }
                ShortcutAction::FocusScene => {
                    self.layout.focus_or_open(EditorTab::Scene);
                    self.state.active_viewport_kind = ActiveViewportKind::Scene;
                    self.state.scene_viewport_focused = true;
                    self.state.game_viewport_focused = false;
                }
                ShortcutAction::FocusGame => {
                    self.layout.focus_or_open(EditorTab::Game);
                    self.state.active_viewport_kind = ActiveViewportKind::Game;
                    self.state.game_viewport_focused = true;
                    self.state.scene_viewport_focused = false;
                }
                ShortcutAction::FocusInspector => {
                    self.layout.focus_or_open(EditorTab::Inspector);
                }
                ShortcutAction::FocusHierarchy => {
                    self.layout.focus_or_open(EditorTab::Hierarchy);
                }
                ShortcutAction::FocusProject => {
                    self.layout.focus_or_open(EditorTab::Project);
                }
                ShortcutAction::FocusConsole => {
                    self.layout.focus_or_open(EditorTab::Console);
                }
                ShortcutAction::NextWindow => {
                    self.layout.cycle_window(false);
                }
                ShortcutAction::PreviousWindow => {
                    self.layout.cycle_window(true);
                }
                ShortcutAction::ExecuteDynamicMenu(idx) => {
                    if let Some(item) = self.state.dynamic_menus.get(idx)
                        && item.enabled
                    {
                        let path = item.path.clone();
                        self.bridge.send_command(
                            NativeGuiCommand::MenuExecute { path: path.clone() },
                            path,
                            RefreshFlags::new(true, true, true),
                        );
                    }
                }
            }
        }
    }
}

/// Saves the active Prefab Stage when inside one (matching Unity's `File > Save` and `Ctrl+S`),
/// or saves open Scenes when in Main Stage.
pub(crate) fn trigger_save_active_stage(state: &mut EditorState, bridge: &EditorBridge) {
    if let Some(prefab_path) = state.status.prefab_stage_asset_path.clone() {
        if state.status.prefab_stage_read_only {
            state.toast("Model asset is read-only and cannot be saved");
        } else {
            state.project_thumbnails.invalidate_path(&prefab_path);
            bridge.send_command(
                NativeGuiCommand::PrefabEditSave,
                "Save Prefab",
                RefreshFlags::new(true, true, true),
            );
            state.toast("Prefab saved");
        }
    } else {
        bridge.send_command(
            NativeGuiCommand::SceneSaveAll,
            "Save Scene",
            RefreshFlags::new(true, false, false),
        );
        state.toast("Scene saved");
    }
}

pub(crate) fn default_save_scene_path(state: &EditorState) -> String {
    if let Some(active) = state
        .scenes
        .iter()
        .find(|s| s.is_active && !s.path.is_empty())
    {
        active.path.clone()
    } else if let Some(first) = state.scenes.first() {
        if !first.path.is_empty() {
            first.path.clone()
        } else {
            let name = if first.name.is_empty() {
                "NewScene"
            } else {
                first.name.as_str()
            };
            format!("Assets/Scenes/{name}.unity")
        }
    } else {
        "Assets/Scenes/NewScene.unity".into()
    }
}

pub(crate) fn trigger_align_with_view(state: &mut EditorState, bridge: &EditorBridge) {
    if let Some(id) = state.active_selection_id.clone() {
        bridge.send_command(
            NativeGuiCommand::TransformSet {
                id,
                space: "world".into(),
                position: Some(state.scene_cam_pos),
                local_position: None,
                euler_angles: Some(state.scene_cam_euler),
                local_euler_angles: None,
                local_scale: None,
                undo_group_name: Some("Align With View".into()),
            },
            "Align With View",
            RefreshFlags::new(false, true, false),
        );
    }
}

pub(crate) fn trigger_move_to_view(state: &mut EditorState, bridge: &EditorBridge) {
    if let Some(id) = state.active_selection_id.clone() {
        bridge.send_command(
            NativeGuiCommand::TransformSet {
                id,
                space: "world".into(),
                position: Some(state.scene_cam_pivot),
                local_position: None,
                euler_angles: None,
                local_euler_angles: None,
                local_scale: None,
                undo_group_name: Some("Move To View".into()),
            },
            "Move To View",
            RefreshFlags::new(false, true, false),
        );
    }
}

pub(crate) fn trigger_select_all_hierarchy(state: &mut EditorState, bridge: &EditorBridge) {
    let mut ids = state.hierarchy_flat_cache.visible_ids.clone();
    if ids.is_empty() {
        fn collect_all(nodes: &[crate::state::GameObjectNode], out: &mut Vec<String>) {
            for n in nodes {
                out.push(n.id.clone());
                collect_all(&n.children, out);
            }
        }
        for scene in &state.scenes {
            collect_all(&scene.roots, &mut ids);
        }
    }
    if !ids.is_empty() {
        let active = ids.first().cloned();
        state.selected_ids = ids.clone();
        state.active_selection_id = active.clone();
        state.selected_asset_path = None;
        state.inspector_dirty = true;
        bridge.send_command(
            NativeGuiCommand::EditorSelectionSet {
                clear: false,
                ids,
                active_id: active,
            },
            "Select All",
            RefreshFlags::new(false, true, false),
        );
    }
}

pub(crate) fn trigger_deselect_all(state: &mut EditorState, bridge: &EditorBridge) {
    state.selected_ids.clear();
    state.active_selection_id = None;
    state.selected_asset_path = None;
    state.selected_sub_asset = None;
    state.inspector_dirty = true;
    bridge.send_command(
        NativeGuiCommand::EditorSelectionSet {
            clear: true,
            ids: Vec::new(),
            active_id: None,
        },
        "Deselect All",
        RefreshFlags::new(false, true, false),
    );
}

/// Returns the dirty editable prefab stage names that `action` will pop or replace.
pub(super) fn dirty_prefab_stages_closed_by(
    state: &EditorState,
    action: &PrefabStageExitAction,
) -> Vec<String> {
    if state.status.prefab_stage_asset_path.is_none() {
        return Vec::new();
    }
    let pushes_nested_in_context = matches!(
        action,
        PrefabStageExitAction::OpenPrefab {
            opened_from_instance_id: Some(_),
            mode: 2,
            ..
        }
    );
    if pushes_nested_in_context {
        return Vec::new();
    }
    let crumbs = &state.status.stage_breadcrumbs;
    if crumbs.len() > 1 {
        let start_idx = match action {
            PrefabStageExitAction::CloseBack => crumbs.len() - 1,
            PrefabStageExitAction::NavigateTo(index) => (*index as usize).saturating_add(1),
            PrefabStageExitAction::OpenPrefab { .. } | PrefabStageExitAction::PlayEnter => 1,
        };
        if start_idx < crumbs.len() {
            return crumbs[start_idx..]
                .iter()
                .filter(|b| b.is_prefab && !b.is_read_only && b.is_dirty)
                .map(|b| b.name.clone())
                .collect();
        }
        return Vec::new();
    }
    if !state.status.prefab_stage_read_only && state.status.prefab_stage_dirty {
        let name = state
            .status
            .prefab_stage_asset_path
            .as_deref()
            .and_then(|p| p.rsplit('/').next())
            .unwrap_or("Prefab")
            .to_string();
        return vec![name];
    }
    Vec::new()
}

/// Requests exiting, replacing, or navigating out of the active Prefab Stage.
/// Opening a nested prefab `InContext` pushes onto the stage stack without discarding the parent
/// stage, so it dispatches immediately; any stage-closing/replacing action that would discard one
/// or more dirty editable Prefab Stages while `Auto Save` is disabled opens the confirmation modal.
pub(crate) fn request_prefab_stage_exit(
    state: &mut EditorState,
    bridge: &EditorBridge,
    action: PrefabStageExitAction,
) {
    let needs_confirm = !state.status.prefab_stage_auto_save
        && !dirty_prefab_stages_closed_by(state, &action).is_empty();
    if needs_confirm {
        state.pending_prefab_stage_exit = Some(action);
        return;
    }
    dispatch_prefab_stage_exit(action, false, state, bridge);
}

pub(super) fn dispatch_prefab_stage_exit(
    action: PrefabStageExitAction,
    save_before_exit: bool,
    state: &mut EditorState,
    bridge: &EditorBridge,
) {
    match action {
        PrefabStageExitAction::CloseBack => {
            bridge.send_command(
                NativeGuiCommand::PrefabEditClose { save_before_exit },
                if save_before_exit {
                    "Save and Close Prefab Stage"
                } else {
                    "Close Prefab Stage"
                },
                RefreshFlags::new(true, true, save_before_exit),
            );
        }
        PrefabStageExitAction::NavigateTo(index) => {
            bridge.send_command(
                NativeGuiCommand::StageNavigateTo {
                    index,
                    save_before_exit,
                },
                if save_before_exit {
                    "Save and Navigate Stage"
                } else {
                    "Navigate Stage"
                },
                RefreshFlags::new(true, true, save_before_exit),
            );
        }
        PrefabStageExitAction::OpenPrefab {
            asset_path,
            opened_from_instance_id,
            mode,
        } => {
            let toast_msg = if mode == 2 && opened_from_instance_id.is_some() {
                format!("Opened {asset_path} in context")
            } else {
                format!("Opened {asset_path}")
            };
            bridge.send_command(
                NativeGuiCommand::PrefabEditOpen {
                    asset_path,
                    opened_from_instance_id,
                    mode,
                    save_current_before_open: save_before_exit,
                },
                if mode == 2 {
                    "Open Prefab In Context"
                } else {
                    "Open Prefab"
                },
                RefreshFlags::new(true, true, save_before_exit),
            );
            state.toast(toast_msg);
        }
        PrefabStageExitAction::PlayEnter => {
            if state.console_clear_on_play {
                let _ = bridge.shared().console_clear();
            }
            bridge.send_command(
                NativeGuiCommand::PlayEnter {
                    save_prefab_before_play: save_before_exit,
                },
                "Enter Play",
                RefreshFlags::new(true, true, save_before_exit),
            );
        }
    }
}
