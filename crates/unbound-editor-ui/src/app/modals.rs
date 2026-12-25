use super::{
    SAVE_PREFAB_QUIT_LABEL, SAVE_SCENES_QUIT_LABEL,
    actions::{dirty_prefab_stages_closed_by, dispatch_prefab_stage_exit},
};
use crate::{
    bridge::{EditorBridge, NativeGuiCommand, RefreshFlags},
    layout::EditorTab,
    state::EditorState,
};

pub(super) fn show_quit_unsaved_confirm_modal(
    ctx: &egui::Context,
    state: &mut EditorState,
    bridge: &EditorBridge,
) {
    if !state.pending_quit_confirm {
        return;
    }
    let theme = state.theme.clone();
    let mut close_modal = false;
    egui::Window::new("Unsaved Changes")
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
        .default_width(360.0)
        .show(ctx, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            ui.label(
                egui::RichText::new("Save changes before closing the Editor?")
                    .size(12.5)
                    .strong()
                    .color(theme.text),
            );
            ui.label(
                egui::RichText::new(
                    "Your unsaved scene or prefab edits will be lost if you quit without saving.",
                )
                .size(11.0)
                .color(theme.text_2),
            );
            ui.separator();
            ui.horizontal(|ui| {
                if ui
                    .add(
                        egui::Button::new(
                            egui::RichText::new("Don't Save")
                                .size(11.5)
                                .color(theme.text),
                        )
                        .fill(theme.panel)
                        .stroke(egui::Stroke::new(1.0, theme.border)),
                    )
                    .clicked()
                {
                    state.quit_requested = true;
                    close_modal = true;
                }
                if ui
                    .add(
                        egui::Button::new(
                            egui::RichText::new("Cancel").size(11.5).color(theme.text),
                        )
                        .fill(theme.panel)
                        .stroke(egui::Stroke::new(1.0, theme.border)),
                    )
                    .clicked()
                {
                    close_modal = true;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add(
                            egui::Button::new(
                                egui::RichText::new("Save & Quit")
                                    .size(11.5)
                                    .strong()
                                    .color(theme.selected_text()),
                            )
                            .fill(theme.sem_prefab),
                        )
                        .clicked()
                    {
                        let mut save_cmds = 0u32;
                        if state.status.prefab_stage_dirty && !state.status.prefab_stage_read_only {
                            bridge.send_command(
                                NativeGuiCommand::PrefabEditSave,
                                SAVE_PREFAB_QUIT_LABEL,
                                RefreshFlags::NONE,
                            );
                            save_cmds += 1;
                        }
                        if state.scenes.iter().any(|s| s.is_dirty) {
                            bridge.send_command(
                                NativeGuiCommand::SceneSaveAll,
                                SAVE_SCENES_QUIT_LABEL,
                                RefreshFlags::NONE,
                            );
                            save_cmds += 1;
                        }
                        if save_cmds == 0 {
                            state.quit_requested = true;
                        } else {
                            state.pending_quit_save_remaining = save_cmds;
                            state.pending_quit_save_failed = false;
                        }
                        close_modal = true;
                    }
                });
            });
        });
    if close_modal {
        state.pending_quit_confirm = false;
    }
}

pub(super) fn show_prefab_unsaved_exit_modal(
    ctx: &egui::Context,
    state: &mut EditorState,
    bridge: &EditorBridge,
) {
    let Some(action) = state.pending_prefab_stage_exit.clone() else {
        return;
    };
    let dirty_names = dirty_prefab_stages_closed_by(state, &action);
    if dirty_names.is_empty() {
        state.pending_prefab_stage_exit = None;
        return;
    }
    let theme = state.theme.clone();
    let stage_name = dirty_names.join(", ");

    let mut close_modal = false;
    egui::Window::new("Unsaved Prefab Changes")
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
        .default_width(360.0)
        .show(ctx, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            ui.label(
                egui::RichText::new(format!("Save changes to '{stage_name}' before leaving?"))
                    .size(12.5)
                    .strong()
                    .color(theme.text),
            );
            ui.label(
                egui::RichText::new(
                    "Auto Save is off. Your changes will be lost if you don't save them.",
                )
                .size(11.0)
                .color(theme.text_2),
            );
            ui.separator();
            ui.horizontal(|ui| {
                if ui
                    .add(
                        egui::Button::new(
                            egui::RichText::new("Don't Save")
                                .size(11.5)
                                .color(theme.text),
                        )
                        .fill(theme.panel)
                        .stroke(egui::Stroke::new(1.0, theme.border)),
                    )
                    .clicked()
                {
                    dispatch_prefab_stage_exit(action.clone(), false, state, bridge);
                    close_modal = true;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add(
                            egui::Button::new(
                                egui::RichText::new("Save")
                                    .size(11.5)
                                    .strong()
                                    .color(theme.selected_text()),
                            )
                            .fill(theme.sem_prefab),
                        )
                        .clicked()
                    {
                        dispatch_prefab_stage_exit(action.clone(), true, state, bridge);
                        state.toast(format!("Saved {stage_name}"));
                        close_modal = true;
                    }
                    if ui.button("Cancel").clicked() {
                        close_modal = true;
                    }
                });
            });
        });

    if close_modal {
        state.pending_prefab_stage_exit = None;
    }
}

pub(super) fn show_save_scene_as_modal(
    ctx: &egui::Context,
    state: &mut EditorState,
    bridge: &EditorBridge,
) {
    let Some(mut path_buf) = state.save_scene_as_modal.clone() else {
        return;
    };
    let mut close = false;
    let mut commit = false;
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        close = true;
    }
    egui::Window::new("Save Scene As")
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
        .show(ctx, |ui| {
            ui.set_min_width(360.0);
            ui.label("Scene asset path (must end with .unity):");
            ui.add_space(4.0);
            let resp = ui.add(
                egui::TextEdit::singleline(&mut path_buf)
                    .desired_width(340.0)
                    .hint_text("Assets/Scenes/NewScene.unity"),
            );
            let valid = !path_buf.trim().is_empty();
            if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && valid {
                commit = true;
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add_enabled(valid, egui::Button::new("Save")).clicked() {
                        commit = true;
                    }
                    if ui.button("Cancel").clicked() {
                        close = true;
                    }
                });
            });
        });

    if commit {
        let mut clean = path_buf.trim().replace('\\', "/");
        if !clean.starts_with("Assets/") {
            clean = format!("Assets/{}", clean.trim_start_matches('/'));
        }
        if !clean.to_ascii_lowercase().ends_with(".unity") {
            clean.push_str(".unity");
        }
        bridge.send_command(
            NativeGuiCommand::SceneSave {
                scene: None,
                path: Some(clean.clone()),
            },
            "Save Scene As",
            RefreshFlags::new(true, false, true),
        );
        state.toast(format!("Saved scene to {clean}"));
        state.save_scene_as_modal = None;
    } else if close {
        state.save_scene_as_modal = None;
    } else {
        state.save_scene_as_modal = Some(path_buf);
    }
}

pub(super) fn show_open_scene_modal(
    ctx: &egui::Context,
    state: &mut EditorState,
    bridge: &EditorBridge,
) {
    if !state.open_scene_modal_open {
        return;
    }
    let mut open = state.open_scene_modal_open;
    let mut chosen: Option<String> = None;
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        open = false;
    }
    egui::Window::new("Open Scene")
        .collapsible(false)
        .resizable(true)
        .default_width(380.0)
        .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
        .open(&mut open)
        .show(ctx, |ui| {
            ui.add(
                egui::TextEdit::singleline(&mut state.open_scene_modal_search)
                    .desired_width(f32::INFINITY)
                    .hint_text("Filter scenes..."),
            );
            ui.add_space(6.0);
            let q = state.open_scene_modal_search.trim().to_ascii_lowercase();
            let mut found = 0usize;
            egui::ScrollArea::vertical()
                .max_height(260.0)
                .show(ui, |ui| {
                    for asset in &state.assets {
                        if asset.is_folder || !asset.path.to_ascii_lowercase().ends_with(".unity") {
                            continue;
                        }
                        if !q.is_empty() && !asset.path.to_ascii_lowercase().contains(&q) {
                            continue;
                        }
                        found += 1;
                        if ui.selectable_label(false, &asset.path).clicked() {
                            chosen = Some(asset.path.clone());
                        }
                    }
                    if found == 0 {
                        ui.label(
                            egui::RichText::new("No .unity scenes match").color(state.theme.text_3),
                        );
                    }
                });
        });

    if let Some(path) = chosen {
        bridge.send_command(
            NativeGuiCommand::SceneOpen {
                path: path.clone(),
                mode: "Single".into(),
            },
            format!("Open {path}"),
            RefreshFlags::new(true, true, false),
        );
        state.open_scene_modal_open = false;
    } else {
        state.open_scene_modal_open = open;
    }
}

pub(super) fn show_save_layout_modal(ctx: &egui::Context, state: &mut EditorState) {
    let Some(mut name_buf) = state.save_layout_modal.clone() else {
        return;
    };
    let mut close = false;
    let mut commit = false;
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        close = true;
    }
    let valid = crate::layout::EditorDockLayout::sanitize_layout_name(&name_buf).is_some();
    egui::Window::new("Save Layout")
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
        .show(ctx, |ui| {
            ui.set_min_width(300.0);
            ui.label("Custom layout name:");
            ui.add_space(4.0);
            let resp = ui.add(
                egui::TextEdit::singleline(&mut name_buf)
                    .desired_width(280.0)
                    .hint_text("My Layout"),
            );
            if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && valid {
                commit = true;
            }
            if !name_buf.trim().is_empty() && !valid {
                ui.colored_label(
                    state.theme.sem_warn,
                    "Avoid path characters or built-in preset names.",
                );
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add_enabled(valid, egui::Button::new("Save")).clicked() {
                        commit = true;
                    }
                    if ui.button("Cancel").clicked() {
                        close = true;
                    }
                });
            });
        });

    if commit {
        state.pending_save_custom_layout = Some(name_buf);
        state.save_layout_modal = None;
    } else if close {
        state.save_layout_modal = None;
    } else {
        state.save_layout_modal = Some(name_buf);
    }
}

pub(super) fn show_background_tasks_popup(ctx: &egui::Context, state: &mut EditorState) {
    if !state.status_progress_popup_open {
        return;
    }
    let mut open = state.status_progress_popup_open;
    let mut open_progress_tab = false;
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        open = false;
    }
    egui::Window::new("Background Tasks")
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::RIGHT_BOTTOM, egui::vec2(-12.0, -30.0))
        .open(&mut open)
        .show(ctx, |ui| {
            ui.set_min_width(280.0);
            let bg = &state.status_bg_progress;
            if !bg.active {
                ui.label(
                    egui::RichText::new("No background tasks running.").color(state.theme.text_3),
                );
            } else {
                ui.label(egui::RichText::new(&bg.task_label).strong());
                if bg.determinate {
                    ui.add(egui::ProgressBar::new(bg.fraction).show_percentage());
                } else {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("In progress...");
                    });
                }
                if !bg.detail_label.is_empty() {
                    ui.label(
                        egui::RichText::new(&bg.detail_label)
                            .size(11.0)
                            .color(state.theme.text_2),
                    );
                }
            }
            ui.separator();
            if ui.button("Open Progress Window").clicked() {
                open_progress_tab = true;
            }
        });
    if open_progress_tab {
        state.open_tab(EditorTab::Progress);
        open = false;
    }
    state.status_progress_popup_open = open;
}
