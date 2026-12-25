//! Audio Mixer Window (live `.mixer` groups, dB faders, Mute/Solo/Bypass, Snapshots & native VU meters).

use super::{kv_row, panel_header, section_heading};
use crate::{
    bridge::{EditorBridge, NativeGuiCommand, NativeGuiRequest, RefreshFlags},
    state::EditorState,
    theme::Theme,
    widgets::{self, IconKind},
};
use egui::{
    Align2, CornerRadius, FontId, Id, Margin, Rect, RichText, Sense, Stroke, Ui, pos2, vec2,
};

pub fn show_audio_mixer(ui: &mut Ui, state: &mut EditorState, bridge: &EditorBridge) {
    let theme = state.theme.clone();

    if !state.audio_mixer_state.loaded {
        let req_id = Id::NULL.with("audio_mixer_initial_fetch");
        let already = ui
            .ctx()
            .data_mut(|d| d.get_temp::<bool>(req_id).unwrap_or(false));
        if !already {
            ui.ctx().data_mut(|d| d.insert_temp(req_id, true));
            bridge.request_native(NativeGuiRequest::AudioMixerState);
        }
    }

    let mixers = &state.audio_mixer_state.mixers;
    let sel_idx = state
        .audio_mixer_state
        .selected_mixer_idx
        .min(mixers.len().saturating_sub(1));

    panel_header(ui, &theme, "Audio Mixer", |ui| {
        if !mixers.is_empty() {
            egui::ComboBox::from_id_salt("audio_mixer_select")
                .selected_text(&mixers[sel_idx].name)
                .width(140.0)
                .show_ui(ui, |ui| {
                    for (i, nm) in mixers.iter().enumerate() {
                        if ui.selectable_label(sel_idx == i, &nm.name).clicked() {
                            state.audio_mixer_state.selected_mixer_idx = i;
                        }
                    }
                });
        }
        if ui.small_button("Reset Master").clicked() {
            state.audio_mixer_state.master_volume_db = 0.0;
            state.audio_mixer_state.master_paused = false;
            bridge.send_command(
                NativeGuiCommand::AudioMixerMasterSet {
                    volume_db: Some(0.0),
                    paused: Some(false),
                },
                "Reset Master Audio",
                RefreshFlags::NONE,
            );
        }
        if ui.small_button("Refresh").clicked() {
            bridge.request_native(NativeGuiRequest::AudioMixerState);
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(
                RichText::new(format!(
                    "{} mixer(s) · {} AudioSources",
                    state.audio_mixer_state.mixers.len(),
                    state.audio_mixer_state.sources.len()
                ))
                .size(10.5)
                .color(theme.text_3),
            );
        });
    });

    let wide = ui.available_width() >= 930.;
    let selected_id = ui.scope_id().with(("mixer_group", sel_idx));
    let mut selected = ui
        .data(|d| d.get_temp::<usize>(selected_id))
        .filter(|&index| {
            state
                .audio_mixer_state
                .mixers
                .get(sel_idx)
                .is_some_and(|m| index < m.groups.len())
        })
        .unwrap_or(0);
    if wide {
        egui::Panel::left(ui.scope_id().with("mixers"))
            .exact_size(198.)
            .resizable(false)
            .frame(
                egui::Frame::NONE
                    .fill(theme.panel_alt)
                    .inner_margin(Margin::same(8)),
            )
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("mixer_tree")
                    .show(ui, |ui| {
                        section_heading(ui, &theme, "Mixers");
                        for (i, m) in state.audio_mixer_state.mixers.iter().enumerate() {
                            if crate::panels::build_profiles::nav_item(
                                ui,
                                &theme,
                                IconKind::Mixer,
                                &m.name,
                                i == sel_idx,
                            ) {
                                state.audio_mixer_state.selected_mixer_idx = i;
                            }
                        }
                        if let Some(m) = state.audio_mixer_state.mixers.get(sel_idx) {
                            section_heading(ui, &theme, "Groups");
                            for (i, g) in m.groups.iter().enumerate() {
                                if crate::panels::build_profiles::nav_item(
                                    ui,
                                    &theme,
                                    IconKind::Audio,
                                    &g.name,
                                    i == selected,
                                ) {
                                    selected = i;
                                    ui.data_mut(|d| d.insert_temp(selected_id, i));
                                }
                            }
                        }
                        mixer_snapshots(ui, &theme, state, bridge, sel_idx);
                    });
            });
        if let Some(g) = state
            .audio_mixer_state
            .mixers
            .get(sel_idx)
            .and_then(|m| m.groups.get(selected))
        {
            egui::Panel::right(ui.scope_id().with("mixer_inspector"))
                .exact_size(252.)
                .resizable(false)
                .frame(
                    egui::Frame::NONE
                        .fill(theme.panel_alt)
                        .inner_margin(Margin::same(10)),
                )
                .show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("group_info")
                        .show(ui, |ui| {
                            section_heading(ui, &theme, &g.name);
                            ui.label(&g.path);
                            kv_row(ui, &theme, "Volume", &format!("{:+.1} dB", g.volume_db));
                            kv_row(ui, &theme, "Pitch", &format!("{:.2}", g.pitch));
                            kv_row(ui, &theme, "Mute", if g.muted { "On" } else { "Off" });
                            kv_row(ui, &theme, "Solo", if g.solo { "On" } else { "Off" });
                            section_heading(ui, &theme, "Effects");
                            kv_row(
                                ui,
                                &theme,
                                "Bypass",
                                if g.bypass_effects { "On" } else { "Off" },
                            );
                        });
                });
        }
    }
    egui::ScrollArea::vertical()
        .id_salt("audio_mixer_scroll")
        .show(ui, |ui| {
            egui::Frame::NONE
                .inner_margin(Margin::same(10))
                .show(ui, |ui| {
                    section_heading(ui, &theme, "Groups");
                    if state.audio_mixer_state.mixers.is_empty() {
                        ui.weak("No mixer assets loaded. Master output is available.");
                    }

                    egui::ScrollArea::horizontal()
                        .id_salt("audio_mixer_strips")
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 10.0;

                                // Live Master Output Bus (AudioListener + native master peak meter)
                                let mut master_db = state.audio_mixer_state.master_volume_db;
                                let mut master_paused = state.audio_mixer_state.master_paused;
                                let m_pl = state.audio_mixer_state.master_peak_left;
                                let m_pr = state.audio_mixer_state.master_peak_right;
                                let mut master_changed = false;
                                egui::Frame::NONE
                                    .fill(theme.panel_alt)
                                    .stroke(Stroke::new(1.0, theme.border_strong))
                                    .corner_radius(theme.small_radius())
                                    .inner_margin(Margin::same(8))
                                    .show(ui, |ui| {
                                        ui.set_width(110.);
                                        ui.vertical_centered(|ui| {
                                            ui.label(
                                                RichText::new("Master Out")
                                                    .size(11.5)
                                                    .strong()
                                                    .color(theme.sem_prefab),
                                            );
                                            ui.add_space(4.0);
                                            ui.horizontal(|ui| {
                                                if vertical_db_fader(
                                                    ui,
                                                    &theme,
                                                    &mut master_db,
                                                    !master_paused,
                                                ) {
                                                    master_changed = true;
                                                }
                                                stereo_vu_meter(ui, &theme, m_pl, m_pr);
                                            });
                                            ui.add_space(4.0);
                                            ui.label(
                                                RichText::new(format!("{master_db:+.1} dB"))
                                                    .size(10.5)
                                                    .monospace()
                                                    .color(theme.text_2),
                                            );
                                            ui.add_space(4.0);
                                            if widgets::toolbar_text_btn(
                                                ui,
                                                &theme,
                                                master_paused,
                                                if master_paused { "Muted" } else { "Mute" },
                                                "Mute or unmute Master audio output",
                                            )
                                            .clicked()
                                            {
                                                master_paused = !master_paused;
                                                master_changed = true;
                                            }
                                        });
                                    });
                                if master_changed {
                                    state.audio_mixer_state.master_volume_db = master_db;
                                    state.audio_mixer_state.master_paused = master_paused;
                                    bridge.coalesce_command(
                                        "audio_master",
                                        NativeGuiCommand::AudioMixerMasterSet {
                                            volume_db: Some(master_db),
                                            paused: Some(master_paused),
                                        },
                                        "Update Master Audio",
                                        RefreshFlags::NONE,
                                    );
                                }

                                // Real AudioMixerAsset Groups
                                if let Some(mixer) = state.audio_mixer_state.mixers.get_mut(sel_idx)
                                {
                                    let mixer_path = &mixer.path;
                                    let mixer_name = &mixer.name;
                                    let any_solo = mixer.groups.iter().any(|g| g.solo);
                                    for (index, group) in mixer.groups.iter_mut().enumerate() {
                                        let effective_audible =
                                            !group.muted && (!any_solo || group.solo);
                                        let mut grp_changed = false;
                                        egui::Frame::NONE
                                            .fill(if wide && index == selected {
                                                theme.selected
                                            } else {
                                                theme.panel_alt
                                            })
                                            .stroke(Stroke::new(1.0, theme.border))
                                            .corner_radius(theme.small_radius())
                                            .inner_margin(Margin::same(8))
                                            .show(ui, |ui| {
                                                ui.set_width(110.);
                                                ui.vertical_centered(|ui| {
                                                    if ui
                                                        .add(
                                                            egui::Label::new(
                                                                crate::theme::heading(&group.name)
                                                                    .color(theme.text),
                                                            )
                                                            .truncate()
                                                            .sense(if wide {
                                                                Sense::click()
                                                            } else {
                                                                Sense::hover()
                                                            }),
                                                        )
                                                        .on_hover_text(&group.path)
                                                        .clicked()
                                                    {
                                                        selected = index;
                                                        ui.data_mut(|d| {
                                                            d.insert_temp(selected_id, index)
                                                        });
                                                    }
                                                    ui.add_space(4.0);
                                                    ui.horizontal(|ui| {
                                                        if vertical_db_fader(
                                                            ui,
                                                            &theme,
                                                            &mut group.volume_db,
                                                            effective_audible,
                                                        ) {
                                                            grp_changed = true;
                                                        }
                                                        stereo_vu_meter(
                                                            ui,
                                                            &theme,
                                                            group.peak_left,
                                                            group.peak_right,
                                                        );
                                                    });
                                                    ui.add_space(4.0);
                                                    ui.label(
                                                        RichText::new(format!(
                                                            "{:+.1} dB",
                                                            group.volume_db
                                                        ))
                                                        .size(10.5)
                                                        .monospace()
                                                        .color(if group.volume_db > 0.0 {
                                                            theme.sem_warn
                                                        } else {
                                                            theme.text_2
                                                        }),
                                                    );
                                                    ui.add_space(4.0);
                                                    ui.horizontal(|ui| {
                                                        ui.spacing_mut().item_spacing.x = 3.0;
                                                        if widgets::toolbar_text_btn(
                                                            ui,
                                                            &theme,
                                                            group.muted,
                                                            "M",
                                                            "Mute group",
                                                        )
                                                        .clicked()
                                                        {
                                                            group.muted = !group.muted;
                                                            grp_changed = true;
                                                        }
                                                        if widgets::toolbar_text_btn(
                                                            ui,
                                                            &theme,
                                                            group.solo,
                                                            "S",
                                                            "Solo group",
                                                        )
                                                        .clicked()
                                                        {
                                                            group.solo = !group.solo;
                                                            grp_changed = true;
                                                        }
                                                        if widgets::toolbar_text_btn(
                                                            ui,
                                                            &theme,
                                                            group.bypass_effects,
                                                            "B",
                                                            "Bypass audio effects",
                                                        )
                                                        .clicked()
                                                        {
                                                            group.bypass_effects =
                                                                !group.bypass_effects;
                                                            grp_changed = true;
                                                        }
                                                    });
                                                    ui.add_space(4.0);
                                                    ui.horizontal(|ui| {
                                                        ui.label(
                                                            RichText::new("Pitch")
                                                                .size(9.5)
                                                                .color(theme.text_3),
                                                        );
                                                        if ui
                                                            .add(
                                                                egui::DragValue::new(
                                                                    &mut group.pitch,
                                                                )
                                                                .range(0.1..=3.0)
                                                                .speed(0.02)
                                                                .max_decimals(2),
                                                            )
                                                            .changed()
                                                        {
                                                            grp_changed = true;
                                                        }
                                                    });
                                                });
                                            });
                                        if grp_changed {
                                            bridge.coalesce_command(
                                                format!(
                                                    "audio_grp::{}::{}",
                                                    mixer_name, group.path
                                                ),
                                                NativeGuiCommand::AudioMixerGroupSet {
                                                    mixer_path: mixer_path.clone(),
                                                    mixer_name: mixer_name.clone(),
                                                    group_path: group.path.clone(),
                                                    group_name: group.name.clone(),
                                                    volume_db: Some(group.volume_db),
                                                    pitch: Some(group.pitch),
                                                    muted: Some(group.muted),
                                                    solo: Some(group.solo),
                                                    bypass_effects: Some(group.bypass_effects),
                                                },
                                                format!("Edit Mixer Group {}", group.name),
                                                RefreshFlags::NONE,
                                            );
                                        }
                                    }
                                }
                            });
                        });

                    if !wide {
                        mixer_snapshots(ui, &theme, state, bridge, sel_idx);
                    }

                    // Live Scene AudioSources table
                    ui.add_space(12.0);
                    section_heading(ui, &theme, "Scene AudioSources");
                    let sources = &state.audio_mixer_state.sources;
                    if sources.is_empty() {
                        ui.label(
                            RichText::new("No AudioSource components found in open scenes.")
                                .size(11.0)
                                .color(theme.text_3),
                        );
                    } else {
                        egui::ScrollArea::horizontal()
                            .id_salt("audio_sources_scroll")
                            .show(ui, |ui| {
                                egui::Grid::new("audio_sources_grid")
                                    .num_columns(7)
                                    .striped(true)
                                    .spacing([12.0, 6.0])
                                    .show(ui, |ui| {
                                        for hdr in [
                                            "On",
                                            "GameObject",
                                            "Clip",
                                            "Group",
                                            "Vol",
                                            "Status",
                                            "Actions",
                                        ] {
                                            ui.label(
                                                crate::theme::heading(hdr)
                                                    .size(12.)
                                                    .color(theme.text_3),
                                            );
                                        }
                                        ui.end_row();
                                        for row in sources {
                                            let mut en = row.enabled;
                                            if ui.checkbox(&mut en, "").changed() {
                                                bridge.send_command(
                                                    NativeGuiCommand::ComponentSetEnabled {
                                                        id: row.comp_id.clone(),
                                                        enabled: en,
                                                    },
                                                    format!("Toggle AudioSource {}", row.go_name),
                                                    RefreshFlags::HIERARCHY_AND_INSPECTOR,
                                                );
                                            }
                                            let is_sel = state.active_selection_id.as_deref()
                                                == Some(&row.go_id);
                                            if ui.selectable_label(is_sel, &row.go_name).clicked() {
                                                state.active_selection_id = Some(row.go_id.clone());
                                                state.selected_ids = vec![row.go_id.clone()];
                                                bridge.send_command(
                                                    NativeGuiCommand::EditorSelectionSet {
                                                        clear: false,
                                                        ids: vec![row.go_id.clone()],
                                                        active_id: Some(row.go_id.clone()),
                                                    },
                                                    format!("Select {}", row.go_name),
                                                    RefreshFlags::INSPECTOR,
                                                );
                                            }
                                            ui.label(
                                                RichText::new(&row.clip_name)
                                                    .size(10.5)
                                                    .color(theme.text_2),
                                            );
                                            ui.label(
                                                RichText::new(&row.mixer_group)
                                                    .size(10.5)
                                                    .color(theme.text_3),
                                            );
                                            ui.label(
                                                RichText::new(format!("{:.2}", row.volume))
                                                    .size(10.5)
                                                    .monospace(),
                                            );
                                            ui.label(
                                                RichText::new(if row.is_playing {
                                                    "Playing"
                                                } else if row.mute {
                                                    "Muted"
                                                } else {
                                                    "Idle"
                                                })
                                                .size(10.0)
                                                .color(if row.is_playing {
                                                    theme.sem_ok
                                                } else {
                                                    theme.text_3
                                                }),
                                            );
                                            if ui.small_button("Focus").clicked() {
                                                bridge.send_command(
                                                    NativeGuiCommand::EditorCameraFocus {
                                                        target_id: Some(row.go_id.clone()),
                                                    },
                                                    format!("Focus {}", row.go_name),
                                                    RefreshFlags::NONE,
                                                );
                                            }
                                            ui.end_row();
                                        }
                                    });
                            });
                    }
                });
        });
}

fn mixer_snapshots(
    ui: &mut Ui,
    theme: &Theme,
    state: &EditorState,
    bridge: &EditorBridge,
    sel_idx: usize,
) {
    // Snapshots row (when a mixer asset has snapshots)
    if let Some(mixer) = state.audio_mixer_state.mixers.get(sel_idx)
        && !mixer.snapshots.is_empty()
    {
        ui.add_space(10.0);
        section_heading(ui, theme, "Snapshots");
        ui.horizontal_wrapped(|ui| {
            for snap in &mixer.snapshots {
                if widgets::toolbar_text_btn(
                    ui,
                    theme,
                    snap.active,
                    &snap.name,
                    "Transition immediately to this snapshot",
                )
                .clicked()
                {
                    bridge.send_command(
                        NativeGuiCommand::AudioMixerSnapshotSet {
                            mixer_path: mixer.path.clone(),
                            mixer_name: mixer.name.clone(),
                            snapshot: snap.name.clone(),
                            time: 0.2,
                        },
                        format!("Transition Snapshot {}", snap.name),
                        RefreshFlags::NONE,
                    );
                }
            }
        });
    }
}

const METER_HEIGHT: f32 = 184.;
fn db_fraction(db: f32) -> f32 {
    ((db + 80.) / 86.).clamp(0., 1.)
}

fn vertical_db_fader(ui: &mut Ui, theme: &Theme, db: &mut f32, audible: bool) -> bool {
    let min_db = -80.0_f32;
    let max_db = 6.0_f32;
    let prev = *db;
    let size = vec2(28., METER_HEIGHT);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click_and_drag());

    if resp.double_clicked() {
        *db = 0.0;
    } else if (resp.dragged() || resp.clicked())
        && let Some(pos) = resp.interact_pointer_pos()
    {
        let frac = ((rect.bottom() - 4. - pos.y) / (rect.height() - 8.)).clamp(0., 1.);
        *db = (min_db + frac * (max_db - min_db)).clamp(min_db, max_db);
    }

    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let track = Rect::from_center_size(rect.center(), vec2(8.0, rect.height() - 8.0));
        painter.rect(
            track,
            CornerRadius::same(3),
            theme.input,
            Stroke::new(1.0, theme.border),
            egui::StrokeKind::Inside,
        );

        let frac = db_fraction(*db);
        let fill_h = track.height() * frac;
        if fill_h > 1.0 {
            let fill_rect = Rect::from_min_max(
                pos2(track.left() + 1.0, track.bottom() - fill_h),
                pos2(track.right() - 1.0, track.bottom() - 1.0),
            );
            let fill_col = if !audible {
                theme.text_3
            } else if *db > 0.0 {
                theme.sem_err
            } else if *db > -6.0 {
                theme.sem_warn
            } else {
                theme.sem_y
            };
            painter.rect_filled(fill_rect, CornerRadius::same(2), fill_col);
        }

        let zero_frac = db_fraction(0.);
        let zero_y = track.bottom() - track.height() * zero_frac;
        painter.line_segment(
            [
                pos2(rect.left() + 2.0, zero_y),
                pos2(rect.right() - 2.0, zero_y),
            ],
            Stroke::new(1.0, theme.border_strong),
        );

        let thumb_y = track.bottom() - fill_h;
        let thumb = Rect::from_center_size(pos2(rect.center().x, thumb_y), vec2(22.0, 10.0));
        painter.rect(
            thumb,
            CornerRadius::same(3),
            if resp.hovered() || resp.dragged() {
                theme.text
            } else {
                theme.elevated
            },
            Stroke::new(1.0, theme.border_strong),
            egui::StrokeKind::Inside,
        );
        painter.hline(
            thumb.left() + 3.0..=thumb.right() - 3.,
            thumb.center().y,
            Stroke::new(1., theme.text_3),
        );
    }
    resp.on_hover_text("Drag to adjust volume (-80..+6 dB). Double-click to reset to 0 dB.");
    (*db - prev).abs() > 1e-4
}

fn stereo_vu_meter(ui: &mut Ui, theme: &Theme, peak_l: f32, peak_r: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(54., METER_HEIGHT), Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }
    let painter = ui.painter();
    let well = rect.with_max_x(rect.left() + 18.);
    painter.rect_filled(well, CornerRadius::same(2), theme.input);
    let inner = well.shrink2(vec2(2., 4.));
    for db in [0, -10, -20, -30, -40, -50, -60, -70] {
        let y = inner.bottom() - db_fraction(db as f32) * inner.height();
        painter.hline(
            well.right()..=well.right() + 4.,
            y,
            Stroke::new(1., theme.text_3),
        );
        painter.text(
            pos2(rect.right(), y),
            Align2::RIGHT_CENTER,
            db,
            FontId::monospace(11.),
            theme.text_3,
        );
    }
    let bar_w = (inner.width() - 2.0) * 0.5;
    for (ci, peak) in [peak_l, peak_r].iter().enumerate() {
        let db = if *peak > 1e-4 {
            20.0 * peak.log10()
        } else {
            -80.0
        };
        let frac = db_fraction(db);
        let h = inner.height() * frac;
        let x0 = inner.left() + ci as f32 * (bar_w + 2.0);
        if h > 1.0 {
            let col = if db > -1.0 {
                theme.sem_err
            } else if db > -9.0 {
                theme.sem_warn
            } else {
                theme.sem_ok
            };
            let mut y = inner.bottom();
            while y > inner.bottom() - h {
                painter.rect_filled(
                    Rect::from_min_max(
                        pos2(x0, (y - 4.).max(inner.bottom() - h)),
                        pos2(x0 + bar_w, y),
                    ),
                    0,
                    col,
                );
                y -= 5.;
            }
        }
    }
}
