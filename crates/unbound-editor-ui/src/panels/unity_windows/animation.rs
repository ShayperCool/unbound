//! Animation Window (clip data model, transport header, property rail, time ruler,
//! live Scene View `SampleAnimation` preview, and keyframe commit).

use super::{
    animation_views::{show_curves_view, show_dopesheet_view},
    panel_header,
};
use crate::{
    bridge::{EditorBridge, NativeGuiCommand, NativeGuiRequest, RefreshFlags},
    state::EditorState,
    widgets,
};
use egui::{Align2, CornerRadius, FontId, Id, Margin, RichText, Sense, Stroke, Ui, pos2, vec2};
use serde_json::{Value, json};
use std::time::Instant;

pub(super) enum KeyEdit {
    Add(f32, f32),
    Remove(usize),
    Update(usize, f32, f32),
}

pub(super) struct CurveItem {
    pub(super) original_keys: Vec<Value>,
    pub(super) relative_path: String,
    pub(super) component_type: String,
    pub(super) short_type: String,
    pub(super) property_name: String,
    pub(super) keys: Vec<(f32, f32)>,
}

#[derive(Default)]
pub(crate) struct ClipView {
    pub(super) path: String,
    pub(super) revision: u64,
    pub(super) curves: Vec<CurveItem>,
    pub(super) length: f32,
    pub(super) sample_rate: f32,
    pub(super) loop_time: bool,
}

impl ClipView {
    pub(crate) fn refresh(&mut self, path: String, clip_raw: &Value) {
        self.revision = self.revision.wrapping_add(1);
        self.path = if clip_raw.is_object() {
            path
        } else {
            String::new()
        };
        self.length = clip_raw["length"].as_f64().unwrap_or(1.) as f32;
        self.sample_rate = clip_raw["sampleRate"].as_f64().unwrap_or(60.) as f32;
        self.loop_time = clip_raw["loopTime"].as_bool().unwrap_or(true);
        self.curves = clip_raw
            .get("curves")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .map(|c| {
                        let keys = c
                            .get("keys")
                            .and_then(|k| k.as_array())
                            .map(|ka| {
                                ka.iter()
                                    .map(|kf| {
                                        (
                                            kf.get("time").and_then(|x| x.as_f64()).unwrap_or(0.0)
                                                as f32,
                                            kf.get("value").and_then(|x| x.as_f64()).unwrap_or(0.0)
                                                as f32,
                                        )
                                    })
                                    .collect()
                            })
                            .unwrap_or_default();
                        let comp = c
                            .get("componentType")
                            .and_then(|v| v.as_str())
                            .unwrap_or("Transform")
                            .to_string();
                        let short = c
                            .get("shortType")
                            .and_then(|v| v.as_str())
                            .filter(|s| !s.is_empty())
                            .map(str::to_string)
                            .unwrap_or_else(|| {
                                comp.rsplit('.').next().unwrap_or(&comp).to_string()
                            });
                        CurveItem {
                            original_keys: c["keys"].as_array().cloned().unwrap_or_default(),
                            relative_path: c
                                .get("relativePath")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string(),
                            component_type: comp,
                            short_type: short,
                            property_name: c
                                .get("propertyName")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string(),
                            keys,
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();
    }
}

pub fn show_animation(ui: &mut Ui, state: &mut EditorState, bridge: &EditorBridge) {
    let theme = state.theme.clone();

    let clips = state
        .assets
        .iter()
        .filter(|a| {
            !a.is_folder
                && a.path
                    .rsplit_once('.')
                    .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("anim"))
        })
        .map(|a| &a.path);
    if state.animation_clip_path.is_empty()
        && let Some(first) = clips.clone().next()
    {
        state.animation_clip_path = first.clone();
    }

    // Auto-fetch selected clip once when path changes
    let last_req_id = Id::NULL.with("anim_last_requested_path");
    let last_req: String = ui
        .ctx()
        .data_mut(|d| d.get_temp(last_req_id).unwrap_or_default());
    if !state.animation_clip_path.is_empty() && last_req != state.animation_clip_path {
        let path = state.animation_clip_path.clone();
        ui.ctx()
            .data_mut(|d| d.insert_temp(last_req_id, path.clone()));
        bridge.request_native(NativeGuiRequest::AnimationClipGet { path });
    }

    let clip_length = state.animation_clip.length.max(0.05);
    let sample_rate = state.animation_clip.sample_rate.max(1.);
    let loop_time_val = state.animation_clip.loop_time;

    let target_go_id = state.active_selection_id.clone().unwrap_or_default();
    let target_go_name = state
        .active_selection_id
        .as_deref()
        .and_then(|id| state.find_gameobject(id))
        .map(|g| g.name.clone())
        .unwrap_or_else(|| "No GameObject Selected".into());

    // Advance playhead when Playing in Animation preview
    let now = Instant::now();
    let dt = now
        .saturating_duration_since(state.animation_last_tick)
        .as_secs_f32()
        .min(0.1);
    state.animation_last_tick = now;
    let mut need_sample_preview = false;
    if state.animation_playing && !state.animation_clip_path.is_empty() {
        state.animation_preview_active = true;
        state.animation_playhead += dt;
        if state.animation_playhead > clip_length {
            if loop_time_val {
                state.animation_playhead %= clip_length;
            } else {
                state.animation_playhead = clip_length;
                state.animation_playing = false;
            }
        }
        need_sample_preview = true;
        ui.ctx().request_repaint();
    }

    panel_header(ui, &theme, "Animation", |ui| {
        // Preview toggle
        if widgets::pill_badge(
            ui,
            theme.sem_err_bg,
            theme.sem_err,
            theme.sem_err,
            if state.animation_preview_active {
                "Preview ON"
            } else {
                "Preview"
            },
            state.animation_preview_active,
        )
        .on_hover_text("Sample clip live on the selected GameObject in the Scene View")
        .clicked()
        {
            state.animation_preview_active = !state.animation_preview_active;
            if !state.animation_preview_active {
                state.animation_playing = false;
                bridge.send_command(
                    NativeGuiCommand::AnimationPreviewSample {
                        go_id: String::new(),
                        clip_path: String::new(),
                        time: 0.0,
                        active: false,
                    },
                    "Stop Animation Preview",
                    RefreshFlags::NONE,
                );
            } else {
                need_sample_preview = true;
            }
        }

        // Transport controls
        if ui.small_button("|<").on_hover_text("First frame").clicked() {
            state.animation_playhead = 0.0;
            if state.animation_preview_active {
                need_sample_preview = true;
            }
        }
        if widgets::toolbar_text_btn(
            ui,
            &theme,
            state.animation_playing,
            if state.animation_playing {
                "Pause"
            } else {
                "Play"
            },
            "Play/Pause live pose preview",
        )
        .clicked()
        {
            state.animation_playing = !state.animation_playing;
            if state.animation_playing {
                state.animation_preview_active = true;
                need_sample_preview = true;
            }
        }
        if ui.small_button(">|").on_hover_text("Last frame").clicked() {
            state.animation_playhead = clip_length;
            if state.animation_preview_active {
                need_sample_preview = true;
            }
        }

        let mut frame_num = (state.animation_playhead * sample_rate).round() as i32;
        if ui
            .add(
                egui::DragValue::new(&mut frame_num)
                    .range(0..=((clip_length * sample_rate).ceil() as i32).max(1))
                    .prefix("f:"),
            )
            .changed()
        {
            state.animation_playhead = (frame_num as f32 / sample_rate).clamp(0.0, clip_length);
            if state.animation_preview_active {
                need_sample_preview = true;
            }
        }

        ui.separator();
        let selected_label = if state.animation_clip_path.is_empty() {
            "Select .anim...".to_string()
        } else {
            state
                .animation_clip_path
                .rsplit('/')
                .next()
                .unwrap_or(&state.animation_clip_path)
                .to_string()
        };
        egui::ComboBox::from_id_salt("anim_clip_selector")
            .selected_text(selected_label)
            .width(150.0)
            .show_ui(ui, |ui| {
                for p in clips {
                    let lbl = p.rsplit('/').next().unwrap_or(p);
                    if ui
                        .selectable_label(state.animation_clip_path == *p, lbl)
                        .on_hover_text(p)
                        .clicked()
                    {
                        state.animation_clip_path = p.clone();
                        state.animation_selected_curve = 0;
                        state.animation_playhead = 0.0;
                        ui.ctx().data_mut(|d| d.insert_temp(last_req_id, p.clone()));
                        bridge
                            .request_native(NativeGuiRequest::AnimationClipGet { path: p.clone() });
                    }
                }
            });

        if state.animation_clip.path == state.animation_clip_path
            && !state.animation_clip_path.is_empty()
        {
            let mut loop_time = loop_time_val;
            if ui.checkbox(&mut loop_time, "Loop").changed() {
                let p = state.animation_clip_path.clone();
                bridge.send_command(
                    NativeGuiCommand::AnimationClipSetCurve {
                        path: p.clone(),
                        patch: json!({ "path": p, "loopTime": loop_time }),
                    },
                    "Set Clip Loop",
                    RefreshFlags::NONE,
                );
            }
        }

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if widgets::toolbar_text_btn(
                ui,
                &theme,
                state.animation_mode_curves,
                "Curves",
                "Curves view",
            )
            .clicked()
            {
                state.animation_mode_curves = true;
            }
            if widgets::toolbar_text_btn(
                ui,
                &theme,
                !state.animation_mode_curves,
                "Dopesheet",
                "Dopesheet view",
            )
            .clicked()
            {
                state.animation_mode_curves = false;
            }
            ui.label(
                RichText::new(format!("Target: {target_go_name}"))
                    .size(10.0)
                    .color(theme.text_3),
            );
        });
    });

    if state.animation_clip_path.is_empty() {
        ui.centered_and_justified(|ui| {
            ui.vertical_centered(|ui| {
                ui.label(
                    RichText::new("No .anim clips in this project yet.")
                        .size(12.0)
                        .color(theme.text_2),
                );
                ui.add_space(6.0);
                if ui.button("+ Create Sample AnimationClip").clicked() {
                    let path = "Assets/NewAnimation.anim".to_string();
                    state.animation_clip_path = path.clone();
                    bridge.send_command(
                        NativeGuiCommand::AnimationClipSetCurve {
                            path: path.clone(),
                            patch: json!({
                                "path": path,
                                "createIfMissing": true,
                                "componentType": "Transform",
                                "propertyName": "m_LocalPosition.y",
                                "keys": [
                                    { "time": 0.0, "value": 0.0 },
                                    { "time": 0.5, "value": 1.0 },
                                    { "time": 1.0, "value": 0.0 }
                                ]
                            }),
                        },
                        "Create AnimationClip",
                        RefreshFlags::ASSETS,
                    );
                    state.assets_dirty = true;
                }
            });
        });
        return;
    }

    if state.animation_clip.path != state.animation_clip_path {
        ui.weak("No data for the selected clip.");
        return;
    }
    if state.animation_selected_curve >= state.animation_clip.curves.len()
        && !state.animation_clip.curves.is_empty()
    {
        state.animation_selected_curve = 0;
    }

    let new_prop_id = Id::NULL.with("anim_new_curve_prop");
    let new_key_t_id = Id::NULL.with("anim_new_key_time");
    let new_key_v_id = Id::NULL.with("anim_new_key_val");
    let mut new_prop: String = ui.ctx().data_mut(|d| {
        d.get_temp(new_prop_id)
            .unwrap_or_else(|| "m_LocalPosition.y".to_string())
    });
    let mut new_key_t: f32 = ui
        .ctx()
        .data_mut(|d| d.get_temp(new_key_t_id).unwrap_or(0.5));
    let mut new_key_v: f32 = ui
        .ctx()
        .data_mut(|d| d.get_temp(new_key_v_id).unwrap_or(1.0));

    let mut commit_curve: Option<(usize, KeyEdit, &'static str)> = None;

    egui::ScrollArea::both()
        .id_salt("animation_tracks")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let width = ui.available_width().max(540.);
            let rail = (width * 0.31).clamp(226., 348.);
            let row_h = 26.;
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 1.;
                ui.allocate_ui_with_layout(
                    vec2(rail, 0.),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        ui.set_width(rail);
                        egui::Frame::NONE
                            .inner_margin(Margin::same(8))
                            .show(ui, |ui| {
                                ui.add_sized(
                                    [ui.available_width(), 24.],
                                    egui::Label::new(
                                        RichText::new(format!(
                                            "Properties ({}) · {:.2}s @ {:.0} fps",
                                            state.animation_clip.curves.len(),
                                            clip_length,
                                            sample_rate
                                        ))
                                        .strong(),
                                    )
                                    .truncate(),
                                );
                                ui.add_space(6.);
                                ui.spacing_mut().item_spacing.y = 0.;
                                for (i, c) in state.animation_clip.curves.iter().enumerate() {
                                    let sel = state.animation_selected_curve == i;
                                    let title = if c.relative_path.is_empty() {
                                        format!("{}.{}", c.short_type, c.property_name)
                                    } else {
                                        format!(
                                            "{}: {}.{}",
                                            c.relative_path, c.short_type, c.property_name
                                        )
                                    };
                                    if ui
                                        .add_sized(
                                            [ui.available_width(), row_h],
                                            egui::Button::selectable(sel, &title).truncate(),
                                        )
                                        .on_hover_text(format!("{} · {} keys", title, c.keys.len()))
                                        .clicked()
                                    {
                                        state.animation_selected_curve = i;
                                        state.animation_selected_key = None;
                                    }
                                }

                                ui.add_space(10.0);
                                ui.separator();
                                ui.label(
                                    RichText::new("Add Property Curve")
                                        .size(10.5)
                                        .color(theme.text_3),
                                );
                                ui.horizontal(|ui| {
                                    ui.add(
                                        egui::TextEdit::singleline(&mut new_prop)
                                            .desired_width(130.0)
                                            .hint_text("m_LocalPosition.x"),
                                    );
                                    if ui.small_button("+ Add").clicked()
                                        && !new_prop.trim().is_empty()
                                    {
                                        let p = state.animation_clip_path.clone();
                                        bridge.send_command(
                                            NativeGuiCommand::AnimationClipSetCurve {
                                                path: p.clone(),
                                                patch: json!({
                                                    "path": p,
                                                    "relativePath": "",
                                                    "componentType": "Transform",
                                                    "propertyName": new_prop.trim(),
                                                    "keys": [
                                                        { "time": 0.0, "value": 0.0 },
                                                        { "time": 1.0, "value": 1.0 }
                                                    ]
                                                }),
                                            },
                                            "Add Animation Curve",
                                            RefreshFlags::NONE,
                                        );
                                    }
                                });
                            });
                    },
                );

                // Right: Dopesheet OR Curves Editor
                ui.allocate_ui_with_layout(
                    vec2(width - rail - 1., 0.),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        ui.set_width(width - rail - 1.);
                        egui::Frame::NONE
                            .inner_margin(Margin::same(8))
                            .show(ui, |ui| {
                                // Interactive Time Ruler + Playhead Scrubber
                                let ruler_w = ui.available_width().max(180.0);
                                let (ruler_rect, ruler_resp) = ui.allocate_exact_size(
                                    vec2(ruler_w, 24.0),
                                    Sense::click_and_drag(),
                                );
                                let ruler_rect = ruler_rect.shrink2(vec2(6., 0.));
                                if (ruler_resp.clicked() || ruler_resp.dragged())
                                    && let Some(pos) = ruler_resp.interact_pointer_pos()
                                {
                                    let frac = ((pos.x - ruler_rect.left()) / ruler_rect.width())
                                        .clamp(0.0, 1.0);
                                    state.animation_playhead = frac * clip_length;
                                    state.animation_preview_active = true;
                                    need_sample_preview = true;
                                }
                                let ticks = ((ruler_rect.width() / 76.) as i32).clamp(2, 12) * 2;
                                let ph_x = ruler_rect.left()
                                    + (state.animation_playhead / clip_length).clamp(0., 1.)
                                        * ruler_rect.width();
                                if ui.is_rect_visible(ruler_rect) {
                                    let painter = ui.painter().with_clip_rect(ruler_rect);
                                    painter.rect_filled(
                                        ruler_rect,
                                        CornerRadius::same(3),
                                        theme.chrome,
                                    );

                                    for i in 0..=ticks {
                                        let frac = i as f32 / ticks as f32;
                                        let x = ruler_rect.left() + frac * ruler_rect.width();
                                        painter.line_segment(
                                            [
                                                pos2(x, ruler_rect.bottom() - 8.0),
                                                pos2(x, ruler_rect.bottom()),
                                            ],
                                            Stroke::new(1.0, theme.border_strong),
                                        );
                                        if i % 2 == 0 {
                                            painter.text(
                                                pos2(x, ruler_rect.top() + 8.0),
                                                if i == 0 {
                                                    Align2::LEFT_CENTER
                                                } else if i == ticks {
                                                    Align2::RIGHT_CENTER
                                                } else {
                                                    Align2::CENTER_CENTER
                                                },
                                                format!("{:.2}s", frac * clip_length),
                                                FontId::monospace(11.),
                                                theme.text_3,
                                            );
                                        }
                                    }

                                    painter.line_segment(
                                        [
                                            pos2(ph_x, ruler_rect.top()),
                                            pos2(ph_x, ruler_rect.bottom()),
                                        ],
                                        Stroke::new(1.5, theme.sem_prefab),
                                    );
                                    painter.circle_filled(
                                        pos2(ph_x, ruler_rect.bottom() - 5.),
                                        4.,
                                        theme.sem_prefab,
                                    );
                                }

                                ui.add_space(6.0);

                                if !state.animation_mode_curves {
                                    commit_curve = show_dopesheet_view(
                                        ui,
                                        &theme,
                                        state,
                                        ruler_w,
                                        row_h,
                                        ticks,
                                        clip_length,
                                        ph_x,
                                        new_key_v,
                                    );
                                } else {
                                    commit_curve = show_curves_view(
                                        ui,
                                        &theme,
                                        state,
                                        ruler_w,
                                        ruler_rect,
                                        ticks,
                                        clip_length,
                                        ph_x,
                                        &mut new_key_t,
                                        &mut new_key_v,
                                    );
                                }
                            });
                    },
                );
            });
        });
    if let Some((ci, edit, label)) = commit_curve
        && let Some(curve) = state.animation_clip.curves.get(ci)
    {
        state.animation_selected_key = None;
        let mut keys_json = curve.original_keys.clone();
        // Presence of a weight enables that handle on write, even when its value is zero.
        for key in &mut keys_json {
            if let Some(fields) = key.as_object_mut() {
                let mode = fields.remove("weightedMode");
                if !matches!(mode.as_ref().and_then(Value::as_str), Some("In" | "Both")) {
                    fields.remove("inWeight");
                }
                if !matches!(mode.as_ref().and_then(Value::as_str), Some("Out" | "Both")) {
                    fields.remove("outWeight");
                }
            }
        }
        match edit {
            KeyEdit::Add(t, v) => keys_json.push(json!({"time":t,"value":v})),
            KeyEdit::Update(i, t, v) => {
                keys_json[i]["time"] = json!(t);
                keys_json[i]["value"] = json!(v);
            }
            KeyEdit::Remove(i) => {
                keys_json.remove(i);
            }
        }
        keys_json.sort_by(|a, b| {
            a["time"]
                .as_f64()
                .unwrap_or_default()
                .total_cmp(&b["time"].as_f64().unwrap_or_default())
        });
        let p = state.animation_clip_path.clone();
        bridge.send_command(
            NativeGuiCommand::AnimationClipSetCurve {
                path: p.clone(),
                patch: json!({
                    "path": p,
                    "relativePath": curve.relative_path,
                    "componentType": curve.component_type,
                    "propertyName": curve.property_name,
                    "keys": keys_json,
                }),
            },
            label,
            RefreshFlags::NONE,
        );
        if state.animation_preview_active {
            need_sample_preview = true;
        }
    }

    if need_sample_preview && !target_go_id.is_empty() && !state.animation_clip_path.is_empty() {
        bridge.coalesce_command(
            "anim_preview_sample",
            NativeGuiCommand::AnimationPreviewSample {
                go_id: target_go_id,
                clip_path: state.animation_clip_path.clone(),
                time: state.animation_playhead,
                active: true,
            },
            "Sample Animation Preview",
            RefreshFlags::NONE,
        );
    }

    ui.ctx().data_mut(|d| {
        d.insert_temp(new_prop_id, new_prop);
        d.insert_temp(new_key_t_id, new_key_t);
        d.insert_temp(new_key_v_id, new_key_v);
    });
}
