use super::{
    EditorApp,
    modals::{
        show_background_tasks_popup, show_open_scene_modal, show_prefab_unsaved_exit_modal,
        show_quit_unsaved_confirm_modal, show_save_layout_modal, show_save_scene_as_modal,
    },
    tab_viewer::EditorTabViewer,
};
use crate::{
    bridge::{NativeGuiCommand, RefreshFlags, parse_instance_id_from_handle},
    layout::EditorTab,
    panels,
    state::ActiveViewportKind,
};
use egui_dock::DockArea;

impl EditorApp {
    pub(super) fn ui_frame(&mut self, raw_input: egui::RawInput) -> egui::FullOutput {
        // Snapshot the previous frame's live viewport geometry and hover state before clearing
        // main-owned viewport fields for this UI pass, so shortcut routing knows which viewport
        // the pointer is over without clobbering a Scene or Game viewport hosted in a secondary OS window.
        let prev_scene_rect_visible = self.state.scene_viewport_rect.is_some();
        let prev_scene_hovered = self.state.scene_viewport_hovered;
        let prev_game_hovered = self.state.game_viewport_hovered;

        let scene_in_main = self.layout.find_tab_window(&EditorTab::Scene) == Some(None);
        let game_in_main = self.layout.find_tab_window(&EditorTab::Game) == Some(None);
        if self.scene_viewport_window.is_none() || !self.layout.is_tab_visible(&EditorTab::Scene) {
            self.state.scene_viewport_rect = None;
            self.state.scene_viewport_hovered = false;
            if !self.layout.is_tab_visible(&EditorTab::Scene) {
                self.scene_viewport_window = None;
            }
        }
        if self.game_viewport_window.is_none() || !self.layout.is_tab_visible(&EditorTab::Game) {
            self.state.game_viewport_rect = None;
            self.state.game_viewport_hovered = false;
            if !self.layout.is_tab_visible(&EditorTab::Game) {
                self.game_viewport_window = None;
            }
        }

        let help_modal_open = self.ctx.data(|d| {
            d.get_temp::<bool>(egui::Id::NULL.with("unbound_help_shortcuts_modal"))
                .unwrap_or(false)
                || d.get_temp::<bool>(egui::Id::NULL.with("unbound_help_about_modal"))
                    .unwrap_or(false)
        });
        let had_modal_or_drag_before_ui = help_modal_open
            || self.prewarm_modal.should_display()
            || self.state.quick_search_open
            || self.state.add_component_open
            || self.state.object_picker.is_some()
            || self.state.pending_children_confirm.is_some()
            || self.state.pending_prefab_stage_exit.is_some()
            || self.state.pending_quit_confirm
            || self.state.save_scene_as_modal.is_some()
            || self.state.open_scene_modal_open
            || self.state.save_layout_modal.is_some()
            || self.state.status_progress_popup_open
            || self.state.project_create_modal.is_some()
            || self.state.hierarchy_rename.is_some()
            || self.state.hierarchy_drag_id.is_some()
            || self.state.project_drag_asset.is_some();

        let mut shortcut_actions = std::mem::take(&mut self.shortcut_actions_scratch);
        shortcut_actions.clear();
        let mut closed_custom_windows = Vec::new();
        let mut tabs_to_close = Vec::new();
        let mut tab_to_maximize = None;
        let mut dock_action = None;
        let mut unused_secondary_open = Vec::new();
        let mut main_wants_kb = false;
        let full_output = self.ctx.run_ui(raw_input, |ui| {
            let egui_ctx = ui.ctx().clone();
            // Keep all active secondary OS viewports alive in the shared `egui::Context` so their
            // widget state, scroll offsets, and hover/focus memory persist across main passes.
            for sec in &self.layout.secondary_windows {
                let vp_id = Self::secondary_viewport_id(sec.id);
                egui_ctx.show_viewport_deferred(vp_id, egui::ViewportBuilder::default(), |_, _| {});
            }
            let hier_focused = matches!(self.layout.hovered_tab, Some(EditorTab::Hierarchy));
            let scene_dragging = self.state.active_viewport_kind == ActiveViewportKind::Scene
                && self.state.viewport_pointer_dragging;
            let game_dragging = self.state.active_viewport_kind == ActiveViewportKind::Game
                && self.state.viewport_pointer_dragging;
            let scene_pointer_active = scene_dragging || (!game_dragging && prev_scene_hovered);
            let game_pointer_active = game_dragging || (!scene_dragging && prev_game_hovered);
            let scene_owns_play_shortcuts = self.state.status.is_playing
                && !self.state.cursor_locked
                && prev_scene_rect_visible
                && (scene_pointer_active
                    || (self.state.scene_viewport_focused && !game_pointer_active));
            let game_owns_input = self.state.status.is_playing
                && !scene_owns_play_shortcuts
                && (self.state.game_viewport_focused
                    || game_pointer_active
                    || self.state.active_viewport_kind == ActiveViewportKind::Game);
            if self.state.is_capturing_shortcut()
                && !self.layout.is_tab_visible(&EditorTab::ShortcutsManager)
            {
                self.state.shortcuts_ui.capturing = None;
            }
            if !self.prewarm_modal.should_display() && !self.state.is_capturing_shortcut() {
                self.state.shortcuts_compiled.collect_into(
                    &egui_ctx,
                    self.rmb_held,
                    hier_focused,
                    game_owns_input,
                    &mut shortcut_actions,
                );
            }

            panels::chrome::show_menu_bar(ui, &mut self.state, &mut self.layout, &self.bridge);
            panels::chrome::show_toolbar(ui, &mut self.state, &mut self.layout, &self.bridge);
            panels::chrome::show_package_upgrade_banner(ui, &mut self.state);
            panels::chrome::show_status_bar(ui, &mut self.state, &mut self.layout);

            let dock_style = self.state.theme.dock_style(ui.style());
            let main_can_pop_out = self.layout.maximized_tab.is_none()
                && self.layout.dock_state.iter_all_tabs().count() > 1;
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE.fill(self.state.theme.bg))
                .show(ui, |ui| {
                    let mut hovered_tab = None;
                    {
                        self.dock_targets.clear();
                        self.dock_targets
                            .extend(self.layout.dock_state.iter_leaves().filter_map(
                                |(path, leaf)| {
                                    leaf.tabs.get(leaf.active.0).map(|t| {
                                        (t.clone(), leaf.tabs.len(), path.surface.is_main())
                                    })
                                },
                            ));
                        let draggable = !self.lock_tabs;
                        let mut viewer = EditorTabViewer {
                            dock_action: &mut dock_action,
                            dock_targets: &self.dock_targets,
                            lock_tabs: &mut self.lock_tabs,
                            maximized: self.layout.maximized_tab.is_some(),
                            state: &mut self.state,
                            bridge: &self.bridge,
                            hovered_tab: &mut hovered_tab,
                            closed_custom_windows: &mut closed_custom_windows,
                            tabs_to_close: &mut tabs_to_close,
                            tab_to_maximize: &mut tab_to_maximize,
                            secondary_window_id: None,
                            can_pop_out: main_can_pop_out,
                            secondary_tab_count: 0,
                            pending_secondary_open_tabs: &mut unused_secondary_open,
                        };
                        DockArea::new(&mut self.layout.dock_state)
                            .style(dock_style)
                            .draggable_tabs(draggable)
                            .show_close_buttons(false)
                            .show_leaf_close_all_buttons(false)
                            .show_leaf_collapse_buttons(false)
                            .show_inside(ui, &mut viewer);
                    }
                    if hovered_tab.is_some() {
                        self.layout.hovered_tab = hovered_tab;
                        self.layout.hovered_window = None;
                    }
                });

            panels::property_drawers::show_object_picker_modal(
                &egui_ctx,
                &mut self.state,
                &self.bridge,
            );
            panels::search::show_modal(&egui_ctx, &mut self.state, &self.bridge);
            show_prefab_unsaved_exit_modal(&egui_ctx, &mut self.state, &self.bridge);
            show_quit_unsaved_confirm_modal(&egui_ctx, &mut self.state, &self.bridge);
            show_save_scene_as_modal(&egui_ctx, &mut self.state, &self.bridge);
            show_open_scene_modal(&egui_ctx, &mut self.state, &self.bridge);
            show_save_layout_modal(&egui_ctx, &mut self.state);
            show_background_tasks_popup(&egui_ctx, &mut self.state);
            self.prewarm_modal.show_modal(&egui_ctx, &self.state.theme);
            let pointer_down = egui_ctx.input(|i| i.pointer.any_down());
            panels::property_drawers::finish_live_drag_if_pointer_up(
                &mut self.state.active_live_drag,
                pointer_down,
                &self.bridge,
            );
            main_wants_kb = egui_ctx.egui_wants_keyboard_input();
        });

        self.window_wants_kb.insert(None, main_wants_kb);
        if scene_in_main && self.state.scene_viewport_rect.is_some() {
            self.scene_viewport_window = None;
            self.scene_viewport_ppp = full_output.pixels_per_point;
        }
        if game_in_main && self.state.game_viewport_rect.is_some() {
            self.game_viewport_window = None;
            self.game_viewport_ppp = full_output.pixels_per_point;
        }

        if let Some(action) = dock_action {
            self.layout.rearrange(action);
        }
        for tab in tabs_to_close {
            if let EditorTab::CustomWindow { window_id, .. } = &tab {
                closed_custom_windows.push(window_id.clone());
            }
            self.layout.close_tab(&tab);
        }
        if let Some(tab) = tab_to_maximize {
            self.layout.toggle_maximize_tab(tab);
        }

        // If only one viewport tab is currently visible across all windows, route to it automatically.
        match (
            self.state.scene_viewport_rect.is_some(),
            self.state.game_viewport_rect.is_some(),
        ) {
            (true, false) => self.state.active_viewport_kind = ActiveViewportKind::Scene,
            (false, true) => self.state.active_viewport_kind = ActiveViewportKind::Game,
            _ => {}
        }

        for wid in closed_custom_windows {
            if let Some(inst_id) = parse_instance_id_from_handle(&wid) {
                self.bridge.send_command(
                    NativeGuiCommand::CustomWindowClose {
                        window_id: wid.clone(),
                        instance_id: inst_id,
                    },
                    "Close EditorWindow",
                    RefreshFlags::NONE,
                );
            }
            self.state.custom_windows.retain(|w| w.window_id != wid);
        }

        self.execute_shortcuts(&shortcut_actions, had_modal_or_drag_before_ui);
        shortcut_actions.clear();
        self.shortcut_actions_scratch = shortcut_actions;
        self.apply_pending_layout_actions();

        full_output
    }

    /// Runs the immediate-mode `egui` pass for a popped-out secondary native OS window (`sec_id`),
    /// sharing `self.ctx`, `self.state`, `self.bridge`, and all GPU textures with the main window.
    pub(crate) fn secondary_ui_frame(
        &mut self,
        sec_id: u64,
        raw_input: egui::RawInput,
    ) -> Option<egui::FullOutput> {
        let sec_exists = self.layout.secondary_window(sec_id).is_some();
        if !sec_exists {
            return None;
        }
        let prev_scene_rect_visible = self.state.scene_viewport_rect.is_some();
        let prev_scene_hovered = self.state.scene_viewport_hovered;
        let prev_game_hovered = self.state.game_viewport_hovered;

        let scene_in_this = self.layout.find_tab_window(&EditorTab::Scene) == Some(Some(sec_id));
        let game_in_this = self.layout.find_tab_window(&EditorTab::Game) == Some(Some(sec_id));
        if self.scene_viewport_window == Some(sec_id) {
            self.state.scene_viewport_rect = None;
            self.state.scene_viewport_hovered = false;
        }
        if self.game_viewport_window == Some(sec_id) {
            self.state.game_viewport_rect = None;
            self.state.game_viewport_hovered = false;
        }

        let had_modal_or_drag_before_ui = self.prewarm_modal.should_display()
            || self.state.quick_search_open
            || self.state.add_component_open
            || self.state.object_picker.is_some()
            || self.state.pending_children_confirm.is_some()
            || self.state.pending_prefab_stage_exit.is_some()
            || self.state.pending_quit_confirm
            || self.state.save_scene_as_modal.is_some()
            || self.state.open_scene_modal_open
            || self.state.save_layout_modal.is_some()
            || self.state.project_create_modal.is_some()
            || self.state.hierarchy_rename.is_some()
            || self.state.hierarchy_drag_id.is_some()
            || self.state.project_drag_asset.is_some();

        let mut shortcut_actions = std::mem::take(&mut self.shortcut_actions_scratch);
        shortcut_actions.clear();
        let mut closed_custom_windows = Vec::new();
        let mut tabs_to_close = Vec::new();
        let mut tab_to_maximize = None;
        let mut dock_action = None;
        let mut pending_secondary_open_tabs = Vec::new();
        let mut sec_wants_kb = false;

        let full_output = self.ctx.run_ui(raw_input, |ui| {
            let egui_ctx = ui.ctx().clone();
            let hier_focused = matches!(self.layout.hovered_tab, Some(EditorTab::Hierarchy));
            let scene_dragging = self.state.active_viewport_kind == ActiveViewportKind::Scene
                && self.state.viewport_pointer_dragging;
            let game_dragging = self.state.active_viewport_kind == ActiveViewportKind::Game
                && self.state.viewport_pointer_dragging;
            let scene_pointer_active = scene_dragging || (!game_dragging && prev_scene_hovered);
            let game_pointer_active = game_dragging || (!scene_dragging && prev_game_hovered);
            let scene_owns_play_shortcuts = self.state.status.is_playing
                && !self.state.cursor_locked
                && prev_scene_rect_visible
                && (scene_pointer_active
                    || (self.state.scene_viewport_focused && !game_pointer_active));
            let game_owns_input = self.state.status.is_playing
                && !scene_owns_play_shortcuts
                && (self.state.game_viewport_focused
                    || game_pointer_active
                    || self.state.active_viewport_kind == ActiveViewportKind::Game);
            if self.state.is_capturing_shortcut()
                && !self.layout.is_tab_visible(&EditorTab::ShortcutsManager)
            {
                self.state.shortcuts_ui.capturing = None;
            }
            if !self.prewarm_modal.should_display() && !self.state.is_capturing_shortcut() {
                self.state.shortcuts_compiled.collect_into(
                    &egui_ctx,
                    self.rmb_held,
                    hier_focused,
                    game_owns_input,
                    &mut shortcut_actions,
                );
            }

            let dock_style = self.state.theme.dock_style(ui.style());
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE.fill(self.state.theme.bg))
                .show(ui, |ui| {
                    let mut hovered_tab = None;
                    if let Some(sec) = self
                        .layout
                        .secondary_windows
                        .iter_mut()
                        .find(|w| w.id == sec_id)
                    {
                        let sec_tab_count = sec.tab_count();
                        self.dock_targets.clear();
                        self.dock_targets
                            .extend(sec.dock_state.iter_leaves().filter_map(|(path, leaf)| {
                                leaf.tabs
                                    .get(leaf.active.0)
                                    .map(|t| (t.clone(), leaf.tabs.len(), path.surface.is_main()))
                            }));
                        let draggable = !self.lock_tabs;
                        let mut viewer = EditorTabViewer {
                            dock_action: &mut dock_action,
                            dock_targets: &self.dock_targets,
                            lock_tabs: &mut self.lock_tabs,
                            maximized: false,
                            state: &mut self.state,
                            bridge: &self.bridge,
                            hovered_tab: &mut hovered_tab,
                            closed_custom_windows: &mut closed_custom_windows,
                            tabs_to_close: &mut tabs_to_close,
                            tab_to_maximize: &mut tab_to_maximize,
                            secondary_window_id: Some(sec_id),
                            can_pop_out: sec_tab_count > 1,
                            secondary_tab_count: sec_tab_count,
                            pending_secondary_open_tabs: &mut pending_secondary_open_tabs,
                        };
                        DockArea::new(&mut sec.dock_state)
                            .id(egui::Id::NULL.with(("unbound_secondary_dock", sec_id)))
                            .style(dock_style)
                            .draggable_tabs(draggable)
                            .show_close_buttons(false)
                            .show_leaf_close_all_buttons(false)
                            .show_leaf_collapse_buttons(false)
                            .show_inside(ui, &mut viewer);
                    }
                    if hovered_tab.is_some() {
                        self.layout.hovered_tab = hovered_tab;
                        self.layout.hovered_window = Some(sec_id);
                    }
                });

            let pointer_down = egui_ctx.input(|i| i.pointer.any_down());
            panels::property_drawers::finish_live_drag_if_pointer_up(
                &mut self.state.active_live_drag,
                pointer_down,
                &self.bridge,
            );
            sec_wants_kb = egui_ctx.egui_wants_keyboard_input();
        });

        self.window_wants_kb.insert(Some(sec_id), sec_wants_kb);
        if scene_in_this && self.state.scene_viewport_rect.is_some() {
            self.scene_viewport_window = Some(sec_id);
            self.scene_viewport_ppp = full_output.pixels_per_point;
        }
        if game_in_this && self.state.game_viewport_rect.is_some() {
            self.game_viewport_window = Some(sec_id);
            self.game_viewport_ppp = full_output.pixels_per_point;
        }

        for tab in pending_secondary_open_tabs {
            let _ = self.layout.open_tab_in_secondary(sec_id, tab);
        }
        if let Some(action) = dock_action {
            self.layout.rearrange_secondary(sec_id, action);
        }
        for tab in tabs_to_close {
            if let EditorTab::CustomWindow { window_id, .. } = &tab {
                closed_custom_windows.push(window_id.clone());
            }
            self.layout.close_tab(&tab);
        }
        let _ = tab_to_maximize;

        match (
            self.state.scene_viewport_rect.is_some(),
            self.state.game_viewport_rect.is_some(),
        ) {
            (true, false) => self.state.active_viewport_kind = ActiveViewportKind::Scene,
            (false, true) => self.state.active_viewport_kind = ActiveViewportKind::Game,
            _ => {}
        }

        for wid in closed_custom_windows {
            if let Some(inst_id) = parse_instance_id_from_handle(&wid) {
                self.bridge.send_command(
                    NativeGuiCommand::CustomWindowClose {
                        window_id: wid.clone(),
                        instance_id: inst_id,
                    },
                    "Close EditorWindow",
                    RefreshFlags::NONE,
                );
            }
            self.state.custom_windows.retain(|w| w.window_id != wid);
        }

        self.execute_shortcuts(&shortcut_actions, had_modal_or_drag_before_ui);
        shortcut_actions.clear();
        self.shortcut_actions_scratch = shortcut_actions;
        self.apply_pending_layout_actions();

        Some(full_output)
    }
}
