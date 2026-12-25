use crate::{
    bridge::{
        EditorBridge, EditorCameraPatch, NativeGuiCommand, NativeGuiRequest, RefreshFlags,
        parse_instance_id_from_handle,
    },
    imgui_stream,
    layout::{DockAction, EditorTab},
    panels,
    state::{ActiveViewportKind, EditorState},
};
use egui_dock::TabViewer;

pub(super) struct EditorTabViewer<'a> {
    pub(super) state: &'a mut EditorState,
    pub(super) bridge: &'a EditorBridge,
    pub(super) hovered_tab: &'a mut Option<EditorTab>,
    pub(super) closed_custom_windows: &'a mut Vec<String>,
    pub(super) tabs_to_close: &'a mut Vec<EditorTab>,
    pub(super) tab_to_maximize: &'a mut Option<EditorTab>,
    pub(super) dock_targets: &'a [(EditorTab, usize, bool)],
    pub(super) lock_tabs: &'a mut bool,
    pub(super) maximized: bool,
    pub(super) dock_action: &'a mut Option<DockAction>,
    pub(super) secondary_window_id: Option<u64>,
    pub(super) can_pop_out: bool,
    pub(super) secondary_tab_count: usize,
    pub(super) pending_secondary_open_tabs: &'a mut Vec<EditorTab>,
}

impl EditorTabViewer<'_> {
    fn window_menu(&mut self, ui: &mut egui::Ui, tab: &EditorTab) {
        use crate::layout::EditorTab::*;
        ui.set_min_width(182.);
        match tab {
            Inspector => {
                let mut lock = self.state.inspector_lock;
                if ui.checkbox(&mut lock, "Lock Inspector").changed() {
                    panels::inspector::toggle_lock(self.state);
                }
                if ui.button("Refresh Inspector").clicked() {
                    self.state.inspector_dirty = true;
                    ui.close();
                }
            }
            Project => panels::project::panel_menu(ui, self.state, self.bridge),
            Hierarchy => {
                if ui.button("Collapse All").clicked() {
                    if !self.state.hierarchy_expanded.is_empty() {
                        self.state.hierarchy_expanded.clear();
                        self.state.hierarchy_expanded_version =
                            self.state.hierarchy_expanded_version.wrapping_add(1);
                    }
                    ui.close();
                }
                if ui.button("Refresh Hierarchy").clicked() {
                    self.state.hierarchy_dirty = true;
                    ui.close();
                }
            }
            Scene => {
                if ui
                    .checkbox(&mut self.state.scene_show_grid, "Show grid")
                    .changed()
                {
                    self.bridge.send_command(
                        NativeGuiCommand::EditorCameraSet {
                            patch: Box::new(EditorCameraPatch {
                                show_grid: Some(self.state.scene_show_grid),
                                ..Default::default()
                            }),
                        },
                        "Toggle grid",
                        RefreshFlags::NONE,
                    );
                }
                if ui
                    .checkbox(&mut self.state.scene_show_gizmos, "Show gizmos")
                    .changed()
                {
                    self.bridge.send_command(
                        NativeGuiCommand::EditorCameraSet {
                            patch: Box::new(EditorCameraPatch {
                                show_gizmos: Some(self.state.scene_show_gizmos),
                                ..Default::default()
                            }),
                        },
                        "Toggle gizmos",
                        RefreshFlags::NONE,
                    );
                }
            }
            Game => {
                ui.checkbox(&mut self.state.game_show_stats, "Statistics");
            }
            Console => {
                ui.checkbox(&mut self.state.console_collapse, "Collapse");
                ui.checkbox(&mut self.state.console_clear_on_play, "Clear on Play");
            }
            _ => {}
        }
        ui.separator();
        if self.secondary_window_id.is_none() {
            if ui
                .button(if self.maximized {
                    "Restore"
                } else {
                    "Maximize"
                })
                .clicked()
            {
                *self.tab_to_maximize = Some(tab.clone());
                ui.close();
            }
        }
        ui.checkbox(self.lock_tabs, "Lock tabs")
            .on_hover_text("Prevent moving and closing tabs in this workspace");
        ui.add_enabled_ui(!*self.lock_tabs && !self.maximized, |ui| {
            if self.secondary_window_id.is_some() {
                if ui.button("Dock Back to Main Window").clicked() {
                    *self.dock_action = Some(DockAction::DockBackTab(tab.clone()));
                    ui.close();
                }
                if self.secondary_tab_count > 1 {
                    if ui.button("Dock All Back to Main Window").clicked() {
                        *self.dock_action = Some(DockAction::DockBackAll);
                        ui.close();
                    }
                    if ui.button("Pop Out to OS Window").clicked() {
                        *self.dock_action = Some(DockAction::PopOut(tab.clone()));
                        ui.close();
                    }
                }
                ui.separator();
            } else {
                let pop_btn = ui
                    .add_enabled(self.can_pop_out, egui::Button::new("Pop Out to OS Window"))
                    .on_disabled_hover_text("Keep at least one tab docked in the main window");
                if pop_btn.clicked() {
                    *self.dock_action = Some(DockAction::PopOut(tab.clone()));
                    ui.close();
                }
            }
            ui.menu_button("Dock with", |ui| {
                for (target, _, _) in self.dock_targets {
                    if target != tab && ui.button(target.title()).clicked() {
                        *self.dock_action = Some(DockAction::Join(tab.clone(), target.clone()));
                        ui.close();
                    }
                }
            });
            if self.dock_targets.iter().any(|(t, n, _)| t == tab && *n > 1) {
                ui.menu_button("Split", |ui| {
                    use egui_dock::Split::*;
                    for (title, side) in [
                        ("Left", Left),
                        ("Right", Right),
                        ("Above", Above),
                        ("Below", Below),
                    ] {
                        if ui.button(title).clicked() {
                            *self.dock_action = Some(DockAction::Split(tab.clone(), side));
                            ui.close();
                        }
                    }
                });
            }
            if self.secondary_window_id.is_none()
                && !self
                    .dock_targets
                    .iter()
                    .any(|(t, n, main)| t == tab && *n == 1 && !main)
                && ui.button("Float Inside Window").clicked()
            {
                let screen = ui.ctx().content_rect();
                let rect = egui::Rect::from_center_size(screen.center(), screen.size() * 0.62);
                *self.dock_action = Some(DockAction::Float(tab.clone(), rect));
                ui.close();
            }
            ui.menu_button("Add Tab", |ui| {
                for t in [
                    Hierarchy,
                    Scene,
                    Game,
                    Inspector,
                    Project,
                    Console,
                    Search,
                    Lighting,
                    Animator,
                    Profiler,
                    AudioMixer,
                    PackageManager,
                ] {
                    if ui.button(t.title()).clicked() {
                        if self.secondary_window_id.is_some() {
                            self.pending_secondary_open_tabs.push(t);
                        } else {
                            self.state.open_tab(t);
                        }
                        ui.close();
                    }
                }
            });
            if ui.button("Close Tab").clicked() {
                self.tabs_to_close.push(tab.clone());
                ui.close();
            }
        });
        ui.separator();
        if ui.button("Save Layout").clicked() {
            self.state.pending_save_layout = true;
            ui.close();
        }
        if ui.button("Preferences…").clicked() {
            self.state.open_tab(Preferences);
            ui.close();
        }
    }
}
impl TabViewer for EditorTabViewer<'_> {
    type Tab = EditorTab;

    fn id(&mut self, tab: &mut Self::Tab) -> egui::Id {
        egui::Id::NULL.with(tab.clone())
    }

    fn title(&mut self, tab: &mut Self::Tab) -> egui::WidgetText {
        let mut job = egui::text::LayoutJob::default();
        job.append(
            &tab.title(),
            28.,
            egui::TextFormat {
                font_id: egui::FontId::proportional(13.),
                color: egui::Color32::PLACEHOLDER,
                ..Default::default()
            },
        );
        job.into()
    }

    fn on_tab_button(&mut self, tab: &mut EditorTab, response: &egui::Response) {
        use crate::widgets::{IconKind as I, paint_icon};
        let icon = match tab {
            EditorTab::Hierarchy => I::Hierarchy,
            EditorTab::Scene => I::Scene,
            EditorTab::Game => I::Game,
            EditorTab::Inspector => I::Inspector,
            EditorTab::Project => I::Folder,
            EditorTab::Console => I::Console,
            EditorTab::Search => I::Search,
            EditorTab::Lighting => I::Light,
            EditorTab::LightExplorer => I::Bulb,
            EditorTab::Animation => I::Animation,
            EditorTab::Animator | EditorTab::AnimatorParameter => I::Animator,
            EditorTab::Profiler => I::Profiler,
            EditorTab::PhysicsDebugger => I::Gizmo,
            EditorTab::FrameDebugger => I::Layers,
            EditorTab::OcclusionCulling => I::Layers,
            EditorTab::Navigation => I::Navigation,
            EditorTab::AudioMixer => I::Mixer,
            EditorTab::ProjectSettings | EditorTab::Preferences | EditorTab::ShortcutsManager => {
                I::Settings
            }
            EditorTab::SceneValidator => I::Check,
            EditorTab::BuildSettings => I::Build,
            EditorTab::Progress => I::Progress,
            EditorTab::PackageManager => I::Package,
            EditorTab::CustomWindow { .. } => I::Layout,
        };
        // The dock supplies the tab button before laying out its active body.
        response.ctx.data_mut(|d| {
            d.insert_temp(
                self.id(tab).with("button"),
                (response.rect, response.interact_rect),
            )
        });
        let painter = response
            .ctx
            .layer_painter(response.layer_id)
            .with_clip_rect(response.interact_rect);
        let icon_rect = egui::Rect::from_center_size(
            response.rect.left_center() + egui::vec2(20., 0.),
            egui::vec2(16., 16.),
        );
        paint_icon(
            &painter,
            icon_rect,
            icon,
            if response.hovered() || self.dock_targets.iter().any(|(active, _, _)| active == tab) {
                self.state.theme.sem_prefab
            } else {
                self.state.theme.text_2
            },
        );
    }

    fn ui(&mut self, ui: &mut egui::Ui, tab: &mut Self::Tab) {
        let button = self.id(tab).with("button");
        if let Some((rect, clip)) = ui
            .ctx()
            .data(|d| d.get_temp::<(egui::Rect, egui::Rect)>(button))
        {
            let painter = ui.ctx().layer_painter(ui.layer_id()).with_clip_rect(clip);
            let accent = self.state.theme.sem_prefab;
            painter.rect_filled(
                egui::Rect::from_min_size(rect.min, egui::vec2(rect.width(), 2.)),
                0.,
                accent,
            );
        }
        // The right tab-bar gutter is reserved for this active window, even when tabs scroll.
        let bounds = ui.max_rect();
        let top = bounds.top() - 30.;
        let mut bar = egui::Rect::from_min_max(
            egui::pos2(bounds.right() - 27., top),
            egui::pos2(bounds.right() - 3., bounds.top()),
        );
        let inspector = matches!(tab, EditorTab::Inspector);
        let inline = inspector
            && self
                .dock_targets
                .iter()
                .any(|(t, n, _)| t == tab && *n == 1)
            && bounds.width() > 202.;
        if inline {
            bar.min.x -= 46.;
        }
        if self.secondary_window_id.is_some() {
            bar.min.x -= 24.;
        }
        let mut controls = ui.new_child(
            egui::UiBuilder::new()
                .id_salt(button)
                .max_rect(bar)
                .layout(egui::Layout::right_to_left(egui::Align::Center)),
        );
        controls.set_clip_rect(bar);
        controls.spacing_mut().item_spacing.x = 1.;
        let theme = self.state.theme.clone();
        crate::widgets::icon_menu(
            &mut controls,
            &theme,
            crate::widgets::IconKind::DotsVertical,
            "Window options",
            false,
            |ui| self.window_menu(ui, tab),
        );
        if self.secondary_window_id.is_some()
            && !*self.lock_tabs
            && crate::widgets::small_action(
                &mut controls,
                &theme,
                crate::widgets::IconKind::Layout,
                "Dock Back to Main Window",
                false,
            )
            .clicked()
        {
            *self.dock_action = Some(DockAction::DockBackTab(tab.clone()));
        }
        if inline {
            panels::inspector::header_controls(&mut controls, self.state);
        }
        if ui.rect_contains_pointer(ui.max_rect()) {
            *self.hovered_tab = Some(tab.clone());
        }
        match tab {
            EditorTab::Hierarchy => panels::hierarchy::show(ui, self.state, self.bridge),
            EditorTab::Scene => {
                panels::viewport::show_scene(ui, self.state, self.bridge);
                if (!self.state.viewport_pointer_dragging && self.state.scene_viewport_hovered)
                    || self.state.scene_viewport_focused
                {
                    self.state.active_viewport_kind = ActiveViewportKind::Scene;
                }
            }
            EditorTab::Game => {
                panels::viewport::show_game(ui, self.state, self.bridge);
                if (!self.state.viewport_pointer_dragging && self.state.game_viewport_hovered)
                    || self.state.game_viewport_focused
                {
                    self.state.active_viewport_kind = ActiveViewportKind::Game;
                }
            }
            EditorTab::Inspector => panels::inspector::show(ui, self.state, self.bridge),
            EditorTab::Project => panels::project::show(ui, self.state, self.bridge),
            EditorTab::Console => panels::console::show(ui, self.state, self.bridge),
            EditorTab::Search => panels::search::show_panel(ui, self.state, self.bridge),
            EditorTab::Lighting => {
                panels::unity_windows::show_lighting(ui, self.state, self.bridge)
            }
            EditorTab::LightExplorer => {
                panels::unity_windows::show_light_explorer(ui, self.state, self.bridge)
            }
            EditorTab::FrameDebugger => {
                panels::unity_windows::show_frame_debugger(ui, self.state, self.bridge)
            }
            EditorTab::OcclusionCulling => {
                panels::unity_windows::show_occlusion_culling(ui, self.state, self.bridge)
            }
            EditorTab::Animation => {
                panels::unity_windows::show_animation(ui, self.state, self.bridge)
            }
            EditorTab::AnimatorParameter => {
                panels::unity_windows::show_parameters(ui, self.state, self.bridge)
            }
            EditorTab::Animator => {
                panels::unity_windows::show_animator(ui, self.state, self.bridge)
            }
            EditorTab::AudioMixer => {
                panels::unity_windows::show_audio_mixer(ui, self.state, self.bridge)
            }
            EditorTab::Navigation => {
                panels::unity_windows::show_navigation(ui, self.state, self.bridge)
            }
            EditorTab::Profiler => {
                panels::unity_windows::show_profiler(ui, self.state, self.bridge)
            }
            EditorTab::PhysicsDebugger => {
                panels::unity_windows::show_physics_debugger(ui, self.state, self.bridge)
            }
            EditorTab::ProjectSettings => {
                panels::project_settings::show(ui, self.state, self.bridge)
            }
            EditorTab::Progress => panels::build_profiles::progress(ui, self.state),
            EditorTab::BuildSettings => panels::build_profiles::show(ui, self.state, self.bridge),
            EditorTab::PackageManager => {
                panels::build_packages_validator::show_package_manager(ui, self.state, self.bridge)
            }
            EditorTab::SceneValidator => {
                panels::build_packages_validator::show_scene_validator(ui, self.state, self.bridge)
            }
            EditorTab::Preferences => {
                panels::preferences::show_preferences(ui, self.state, self.bridge)
            }
            EditorTab::ShortcutsManager => {
                panels::preferences::show_shortcuts_manager(ui, self.state)
            }
            EditorTab::CustomWindow { window_id, .. } => {
                let id_owned = window_id.clone();
                let avail = ui.available_size();
                let cur_w = avail.x.clamp(200.0, 4096.0);
                let cur_h = avail.y.clamp(120.0, 4096.0);
                let mut resized_to = None;
                if let Some(entry_mut) = self
                    .state
                    .custom_windows
                    .iter_mut()
                    .find(|w| w.window_id == id_owned)
                {
                    if (entry_mut.last_size.0 - cur_w).abs() >= 2.0
                        || (entry_mut.last_size.1 - cur_h).abs() >= 2.0
                    {
                        entry_mut.last_size = (cur_w, cur_h);
                        resized_to = Some((cur_w, cur_h));
                    }
                }
                if let Some((rw, rh)) = resized_to
                    && let Some(inst_id) = parse_instance_id_from_handle(&id_owned)
                {
                    self.bridge
                        .request_native(NativeGuiRequest::CustomWindowRender {
                            window_id: id_owned.clone(),
                            instance_id: inst_id,
                            width: rw,
                            height: rh,
                        });
                }
                if let Some(entry) = self
                    .state
                    .custom_windows
                    .iter()
                    .find(|w| w.window_id == id_owned)
                    .cloned()
                {
                    let is_uitk_root = entry
                        .stream
                        .commands
                        .first()
                        .is_some_and(|c| c.kind == "canvas_begin" && c.id == "__uitk_root__");
                    let mut events = if is_uitk_root {
                        if let Some(err) = &entry.stream.error {
                            ui.colored_label(self.state.theme.sem_err, err);
                        }
                        imgui_stream::render_gui_stream_with_textures(
                            ui,
                            &self.state.theme,
                            &id_owned,
                            &entry.stream.commands,
                            &mut self.state.custom_window_foldouts,
                            &self.state.custom_gui_texture_ids,
                        )
                    } else {
                        let mut out_events = Vec::new();
                        egui::ScrollArea::vertical()
                            .id_salt(("custom_win_scroll", &id_owned))
                            .show(ui, |ui| {
                                egui::Frame::NONE.inner_margin(egui::Margin::same(6)).show(
                                    ui,
                                    |ui| {
                                        if let Some(err) = &entry.stream.error {
                                            ui.colored_label(self.state.theme.sem_err, err);
                                        }
                                        out_events = imgui_stream::render_gui_stream_with_textures(
                                            ui,
                                            &self.state.theme,
                                            &id_owned,
                                            &entry.stream.commands,
                                            &mut self.state.custom_window_foldouts,
                                            &self.state.custom_gui_texture_ids,
                                        );
                                    },
                                );
                            });
                        out_events
                    };
                    panels::property_drawers::handle_picker_event(
                        &mut events,
                        &mut self.state.object_picker,
                        self.bridge,
                        || crate::state::PickerTarget::Window(id_owned.clone()),
                    );
                    if !events.is_empty() {
                        self.bridge
                            .request_native(NativeGuiRequest::CustomWindowEvents {
                                instance_id: parse_instance_id_from_handle(&id_owned).unwrap_or(0),
                                window_id: id_owned.clone(),
                                width: cur_w,
                                height: cur_h,
                                events,
                            });
                    }
                } else {
                    ui.centered_and_justified(|ui| {
                        ui.label("Loading EditorWindow...");
                    });
                }
            }
        }
    }

    fn on_close(&mut self, tab: &mut Self::Tab) -> egui_dock::tab_viewer::OnCloseResponse {
        if let EditorTab::CustomWindow { window_id, .. } = tab {
            self.closed_custom_windows.push(window_id.clone());
        }
        egui_dock::tab_viewer::OnCloseResponse::Close
    }

    fn scroll_bars(&self, _tab: &Self::Tab) -> [bool; 2] {
        [false, false]
    }

    fn is_closeable(&self, _tab: &Self::Tab) -> bool {
        !*self.lock_tabs
    }
    fn context_menu(&mut self, ui: &mut egui::Ui, tab: &mut Self::Tab, _path: egui_dock::NodePath) {
        self.window_menu(ui, tab);
    }

    fn clear_background(&self, tab: &Self::Tab) -> bool {
        !matches!(tab, EditorTab::Scene | EditorTab::Game)
    }
}
