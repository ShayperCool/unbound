//! Lighting Window (`RenderSettings`, `LightingSettings`, live GI Bake/Clear & Baked Lightmaps).

use super::{kv_row, panel_header, section_heading};
use crate::{
    bridge::{EditorBridge, NativeGuiCommand, NativeGuiRequest, RefreshFlags},
    state::EditorState,
    theme::Theme,
    widgets::{self, IconKind},
};
use egui::{Color32, Id, Margin, RichText, Stroke, Ui};
use serde_json::{Value, json};

pub fn show_lighting(ui: &mut Ui, state: &mut EditorState, bridge: &EditorBridge) {
    let theme = state.theme.clone();

    // Auto-fetch RenderSettings and LightingState once if not loaded yet
    let fetched_id = Id::NULL.with("lighting_initial_fetch");
    if state.render_settings_raw.is_null() || !state.lighting_state.loaded {
        let already = ui
            .ctx()
            .data_mut(|d| d.get_temp::<bool>(fetched_id).unwrap_or(false));
        if !already {
            ui.ctx().data_mut(|d| d.insert_temp(fetched_id, true));
            bridge.request_native(NativeGuiRequest::RenderSettings);
            bridge.request_native(NativeGuiRequest::LightingState);
        }
    }

    panel_header(ui, &theme, "Lighting", |ui| {
        for (idx, lbl) in [
            (0u8, "Scene"),
            (1u8, "Environment"),
            (2u8, "Baked Lightmaps"),
        ] {
            if widgets::toolbar_text_btn(
                ui,
                &theme,
                state.lighting_state.active_tab == idx,
                lbl,
                lbl,
            )
            .clicked()
            {
                state.lighting_state.active_tab = idx;
            }
        }
        if widgets::small_action(ui, &theme, widgets::IconKind::Refresh, "Refresh", false).clicked()
        {
            bridge.request_native(NativeGuiRequest::RenderSettings);
            bridge.request_native(NativeGuiRequest::LightingState);
        }
    });

    widgets::action_footer(ui, &theme, "lighting_actions", |ui| {
        if ui.button("Clear Baked Data").clicked() {
            bridge.send_command(
                NativeGuiCommand::LightingClear,
                "Clear Baked Lighting",
                RefreshFlags::NONE,
            );
            state.toast("Baked lighting cleared");
        }
        if ui
            .add(
                egui::Button::new(
                    RichText::new("Generate Lighting")
                        .strong()
                        .color(Color32::WHITE),
                )
                .fill(theme.sem_play)
                .corner_radius(theme.small_radius()),
            )
            .clicked()
        {
            state.status_bg_progress.active = true;
            state.status_bg_progress.determinate = false;
            state.status_bg_progress.fraction = 0.5;
            state.status_bg_progress.task_label = "Baking Lighting (GI)".into();
            state.status_bg_progress.detail_label = "Running Lightmapping.Bake()...".into();
            bridge.send_command(
                NativeGuiCommand::LightingBake,
                "Generate Lighting",
                RefreshFlags::NONE,
            );
        }
    });
    egui::ScrollArea::vertical()
        .id_salt("lighting_scroll")
        .show(ui, |ui| {
            egui::Frame::NONE
                .inner_margin(Margin::same(10))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 6.0;
                    match state.lighting_state.active_tab {
                        0 => show_lighting_scene_tab(ui, &theme, state, bridge),
                        1 => show_lighting_environment_tab(ui, &theme, state, bridge),
                        _ => show_lighting_baked_maps_tab(ui, &theme, state),
                    }
                });
        });
}

fn show_lighting_scene_tab(
    ui: &mut Ui,
    theme: &Theme,
    state: &mut EditorState,
    bridge: &EditorBridge,
) {
    ui.set_max_width(ui.available_width().min(720.));
    section_heading(ui, theme, "Global Illumination");

    let mut baked_gi = state.lighting_state.baked_gi;
    widgets::property_row(ui, theme, "Baked Global Illumination", false, |ui| {
        if ui.checkbox(&mut baked_gi, "").changed() {
            state.lighting_state.baked_gi = baked_gi;
            bridge.send_command(
                NativeGuiCommand::LightingSettingsSet {
                    baked_gi: Some(baked_gi),
                    realtime_gi: None,
                    lightmaps_mode: None,
                    lightmap_max_size: None,
                    lightmap_resolution: None,
                    max_bounces: None,
                    ambient_occlusion: None,
                },
                "Toggle Baked GI",
                RefreshFlags::NONE,
            );
        }
    });

    let mut realtime_gi = state.lighting_state.realtime_gi;
    widgets::property_row(ui, theme, "Realtime Global Illumination", false, |ui| {
        if ui.checkbox(&mut realtime_gi, "").changed() {
            state.lighting_state.realtime_gi = realtime_gi;
            bridge.send_command(
                NativeGuiCommand::LightingSettingsSet {
                    baked_gi: None,
                    realtime_gi: Some(realtime_gi),
                    lightmaps_mode: None,
                    lightmap_max_size: None,
                    lightmap_resolution: None,
                    max_bounces: None,
                    ambient_occlusion: None,
                },
                "Toggle Realtime GI",
                RefreshFlags::NONE,
            );
        }
    });

    ui.add_space(4.0);
    section_heading(ui, theme, "Lightmapping Settings");

    let cur_mode = state.lighting_state.lightmaps_mode.clone();
    widgets::property_row(ui, theme, "Directional Mode", false, |ui| {
        egui::ComboBox::from_id_salt("lighting_dir_mode")
            .selected_text(&cur_mode)
            .width(ui.available_width().max(130.0))
            .show_ui(ui, |ui| {
                for mode in ["NonDirectional", "CombinedDirectional"] {
                    if ui.selectable_label(cur_mode == mode, mode).clicked() {
                        state.lighting_state.lightmaps_mode = mode.into();
                        bridge.send_command(
                            NativeGuiCommand::LightingSettingsSet {
                                baked_gi: None,
                                realtime_gi: None,
                                lightmaps_mode: Some(mode.into()),
                                lightmap_max_size: None,
                                lightmap_resolution: None,
                                max_bounces: None,
                                ambient_occlusion: None,
                            },
                            "Set Directional Mode",
                            RefreshFlags::NONE,
                        );
                    }
                }
            });
    });

    let mut lm_res = state.lighting_state.lightmap_resolution;
    widgets::property_row(ui, theme, "Lightmap Resolution", false, |ui| {
        if ui
            .add(
                egui::DragValue::new(&mut lm_res)
                    .range(0.5..=200.0)
                    .speed(0.5)
                    .suffix(" texels/u")
                    .max_decimals(1),
            )
            .changed()
        {
            state.lighting_state.lightmap_resolution = lm_res;
            bridge.send_command(
                NativeGuiCommand::LightingSettingsSet {
                    baked_gi: None,
                    realtime_gi: None,
                    lightmaps_mode: None,
                    lightmap_max_size: None,
                    lightmap_resolution: Some(lm_res),
                    max_bounces: None,
                    ambient_occlusion: None,
                },
                "Set Lightmap Resolution",
                RefreshFlags::NONE,
            );
        }
    });

    let cur_max = state.lighting_state.lightmap_max_size;
    widgets::property_row(ui, theme, "Max Lightmap Size", false, |ui| {
        egui::ComboBox::from_id_salt("lighting_max_size")
            .selected_text(format!("{cur_max}"))
            .width(ui.available_width().max(110.0))
            .show_ui(ui, |ui| {
                for sz in [128, 256, 512, 1024, 2048, 4096] {
                    if ui
                        .selectable_label(cur_max == sz, format!("{sz}"))
                        .clicked()
                    {
                        state.lighting_state.lightmap_max_size = sz;
                        bridge.send_command(
                            NativeGuiCommand::LightingSettingsSet {
                                baked_gi: None,
                                realtime_gi: None,
                                lightmaps_mode: None,
                                lightmap_max_size: Some(sz),
                                lightmap_resolution: None,
                                max_bounces: None,
                                ambient_occlusion: None,
                            },
                            "Set Max Lightmap Size",
                            RefreshFlags::NONE,
                        );
                    }
                }
            });
    });

    let mut bounces = state.lighting_state.max_bounces.clamp(1, 8);
    widgets::property_row(ui, theme, "Max Bounces", false, |ui| {
        if ui.add(egui::Slider::new(&mut bounces, 1..=8)).changed() {
            state.lighting_state.max_bounces = bounces;
            bridge.send_command(
                NativeGuiCommand::LightingSettingsSet {
                    baked_gi: None,
                    realtime_gi: None,
                    lightmaps_mode: None,
                    lightmap_max_size: None,
                    lightmap_resolution: None,
                    max_bounces: Some(bounces),
                    ambient_occlusion: None,
                },
                "Set Max Bounces",
                RefreshFlags::NONE,
            );
        }
    });

    let mut ao = state.lighting_state.ambient_occlusion;
    widgets::property_row(ui, theme, "Ambient Occlusion", false, |ui| {
        if ui.checkbox(&mut ao, "").changed() {
            state.lighting_state.ambient_occlusion = ao;
            bridge.send_command(
                NativeGuiCommand::LightingSettingsSet {
                    baked_gi: None,
                    realtime_gi: None,
                    lightmaps_mode: None,
                    lightmap_max_size: None,
                    lightmap_resolution: None,
                    max_bounces: None,
                    ambient_occlusion: Some(ao),
                },
                "Toggle Ambient Occlusion",
                RefreshFlags::NONE,
            );
        }
    });

    ui.add_space(4.0);
    kv_row(
        ui,
        theme,
        "Active Lightmaps",
        &state.lighting_state.lightmap_count.to_string(),
    );
    kv_row(
        ui,
        theme,
        "Light Probes",
        &state.lighting_state.light_probe_count.to_string(),
    );
}

fn show_lighting_environment_tab(
    ui: &mut Ui,
    theme: &Theme,
    state: &mut EditorState,
    bridge: &EditorBridge,
) {
    let rs = state.render_settings_raw.clone();

    ui.set_max_width(ui.available_width().min(720.));
    section_heading(ui, theme, "Environment");

    // Skybox Material
    let cur_sky_path = rs
        .get("skybox")
        .and_then(|s| s.get("assetPath"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let cur_sky_name = rs
        .get("skybox")
        .and_then(|s| s.get("name"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("None (Material)");
    let mat_assets: Vec<String> = state
        .assets
        .iter()
        .filter(|a| !a.is_folder && a.path.to_ascii_lowercase().ends_with(".mat"))
        .map(|a| a.path.clone())
        .collect();

    widgets::property_row(ui, theme, "Skybox Material", false, |ui| {
        egui::ComboBox::from_id_salt("lighting_skybox_combo")
            .selected_text(cur_sky_name)
            .width(ui.available_width().max(120.0))
            .show_ui(ui, |ui| {
                if ui
                    .selectable_label(cur_sky_path.is_empty(), "None")
                    .clicked()
                {
                    apply_render_settings(state, bridge, json!({ "skybox": Value::Null }));
                }
                for mat in &mat_assets {
                    let label = mat.rsplit('/').next().unwrap_or(mat);
                    if ui
                        .selectable_label(cur_sky_path == mat, label)
                        .on_hover_text(mat)
                        .clicked()
                    {
                        apply_render_settings(state, bridge, json!({ "skybox": mat }));
                    }
                }
            });
    });

    // Sun Source
    let cur_sun_id = rs
        .get("sun")
        .and_then(|s| s.get("id"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let cur_sun_name = rs
        .get("sun")
        .and_then(|s| s.get("name"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("None (Light)");

    let scene_lights: Vec<(String, String)> = state
        .all_gameobjects_flat()
        .into_iter()
        .filter_map(|go| {
            go.components
                .iter()
                .find(|c| c.short_name == "Light")
                .map(|c| (c.id.clone(), go.name.clone()))
        })
        .collect();

    widgets::property_row(ui, theme, "Sun Source", false, |ui| {
        egui::ComboBox::from_id_salt("lighting_sun_combo")
            .selected_text(cur_sun_name)
            .width(ui.available_width().max(120.0))
            .show_ui(ui, |ui| {
                if ui.selectable_label(cur_sun_id.is_empty(), "None").clicked() {
                    apply_render_settings(state, bridge, json!({ "sun": Value::Null }));
                }
                for (comp_id, go_name) in &scene_lights {
                    if ui
                        .selectable_label(cur_sun_id == comp_id, go_name)
                        .clicked()
                    {
                        apply_render_settings(state, bridge, json!({ "sun": comp_id }));
                    }
                }
            });
    });

    let mut sub_shadow =
        parse_color_rgba(rs.get("subtractiveShadowColor"), [0.42, 0.48, 0.63, 1.0]);
    widgets::property_row(ui, theme, "Realtime Shadow Color", false, |ui| {
        if ui
            .color_edit_button_rgba_unmultiplied(&mut sub_shadow)
            .changed()
        {
            apply_render_settings(
                state,
                bridge,
                json!({ "subtractiveShadowColor": sub_shadow }),
            );
        }
    });

    ui.add_space(6.0);
    section_heading(ui, theme, "Environment Lighting");

    let ambient_mode = rs
        .get("ambientMode")
        .and_then(|v| v.as_str())
        .unwrap_or("Skybox");
    widgets::property_row(ui, theme, "Source", false, |ui| {
        egui::ComboBox::from_id_salt("lighting_ambient_mode")
            .selected_text(ambient_mode)
            .width(ui.available_width().max(120.0))
            .show_ui(ui, |ui| {
                for mode in ["Skybox", "Trilight", "Flat", "Custom"] {
                    if ui.selectable_label(ambient_mode == mode, mode).clicked() {
                        apply_render_settings(state, bridge, json!({ "ambientMode": mode }));
                    }
                }
            });
    });

    let mut ambient_intensity = rs
        .get("ambientIntensity")
        .and_then(|v| v.as_f64())
        .unwrap_or(1.0) as f32;
    widgets::property_row(ui, theme, "Intensity Multiplier", false, |ui| {
        if ui
            .add(egui::Slider::new(&mut ambient_intensity, 0.0..=8.0).max_decimals(2))
            .changed()
        {
            apply_render_settings(
                state,
                bridge,
                json!({ "ambientIntensity": ambient_intensity }),
            );
        }
    });

    if ambient_mode.eq_ignore_ascii_case("Trilight") {
        let mut sky = parse_color_rgba(rs.get("ambientSkyColor"), [0.21, 0.23, 0.26, 1.0]);
        widgets::property_row(ui, theme, "Sky Color", false, |ui| {
            if ui.color_edit_button_rgba_unmultiplied(&mut sky).changed() {
                apply_render_settings(state, bridge, json!({ "ambientSkyColor": sky }));
            }
        });
        let mut eq = parse_color_rgba(rs.get("ambientEquatorColor"), [0.11, 0.125, 0.133, 1.0]);
        widgets::property_row(ui, theme, "Equator Color", false, |ui| {
            if ui.color_edit_button_rgba_unmultiplied(&mut eq).changed() {
                apply_render_settings(state, bridge, json!({ "ambientEquatorColor": eq }));
            }
        });
        let mut gnd = parse_color_rgba(rs.get("ambientGroundColor"), [0.047, 0.043, 0.035, 1.0]);
        widgets::property_row(ui, theme, "Ground Color", false, |ui| {
            if ui.color_edit_button_rgba_unmultiplied(&mut gnd).changed() {
                apply_render_settings(state, bridge, json!({ "ambientGroundColor": gnd }));
            }
        });
    } else {
        let mut amb = parse_color_rgba(rs.get("ambientLight"), [0.21, 0.23, 0.26, 1.0]);
        widgets::property_row(ui, theme, "Ambient Color", false, |ui| {
            if ui.color_edit_button_rgba_unmultiplied(&mut amb).changed() {
                apply_render_settings(state, bridge, json!({ "ambientLight": amb }));
            }
        });
    }

    ui.add_space(4.0);
    section_heading(ui, theme, "Environment Reflections");

    let mut refl_intensity = rs
        .get("reflectionIntensity")
        .and_then(|v| v.as_f64())
        .unwrap_or(1.0) as f32;
    widgets::property_row(ui, theme, "Intensity Multiplier", false, |ui| {
        if ui
            .add(egui::Slider::new(&mut refl_intensity, 0.0..=1.0).max_decimals(2))
            .changed()
        {
            apply_render_settings(
                state,
                bridge,
                json!({ "reflectionIntensity": refl_intensity }),
            );
        }
    });

    let mut refl_bounces = rs
        .get("reflectionBounces")
        .and_then(|v| v.as_i64())
        .unwrap_or(1)
        .clamp(1, 5) as i32;
    widgets::property_row(ui, theme, "Bounces", false, |ui| {
        if ui
            .add(egui::Slider::new(&mut refl_bounces, 1..=5))
            .changed()
        {
            apply_render_settings(state, bridge, json!({ "reflectionBounces": refl_bounces }));
        }
    });

    // ── Other Settings (Fog) ──────────────────────────────────────────────────
    ui.add_space(6.0);
    section_heading(ui, theme, "Other Settings (Fog)");

    let mut fog_enabled = rs.get("fog").and_then(|v| v.as_bool()).unwrap_or(false);
    widgets::property_row(ui, theme, "Fog", false, |ui| {
        if ui.checkbox(&mut fog_enabled, "").changed() {
            apply_render_settings(state, bridge, json!({ "fog": fog_enabled }));
        }
    });

    ui.add_enabled_ui(fog_enabled, |ui| {
        let mut fog_color = parse_color_rgba(rs.get("fogColor"), [0.5, 0.5, 0.5, 1.0]);
        widgets::property_row(ui, theme, "Fog Color", false, |ui| {
            if ui
                .color_edit_button_rgba_unmultiplied(&mut fog_color)
                .changed()
            {
                apply_render_settings(state, bridge, json!({ "fogColor": fog_color }));
            }
        });

        let fog_mode = rs
            .get("fogMode")
            .and_then(|v| v.as_str())
            .unwrap_or("ExponentialSquared");
        widgets::property_row(ui, theme, "Fog Mode", false, |ui| {
            egui::ComboBox::from_id_salt("lighting_fog_mode")
                .selected_text(fog_mode)
                .width(ui.available_width().max(120.0))
                .show_ui(ui, |ui| {
                    for mode in ["Linear", "Exponential", "ExponentialSquared"] {
                        if ui.selectable_label(fog_mode == mode, mode).clicked() {
                            apply_render_settings(state, bridge, json!({ "fogMode": mode }));
                        }
                    }
                });
        });

        if fog_mode.eq_ignore_ascii_case("Linear") {
            let mut fog_start = rs
                .get("fogStartDistance")
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0) as f32;
            widgets::property_row(ui, theme, "Start", false, |ui| {
                if ui
                    .add(
                        egui::DragValue::new(&mut fog_start)
                            .speed(1.0)
                            .max_decimals(1),
                    )
                    .changed()
                {
                    apply_render_settings(state, bridge, json!({ "fogStartDistance": fog_start }));
                }
            });

            let mut fog_end = rs
                .get("fogEndDistance")
                .and_then(|v| v.as_f64())
                .unwrap_or(300.0) as f32;
            widgets::property_row(ui, theme, "End", false, |ui| {
                if ui
                    .add(
                        egui::DragValue::new(&mut fog_end)
                            .speed(1.0)
                            .max_decimals(1),
                    )
                    .changed()
                {
                    apply_render_settings(state, bridge, json!({ "fogEndDistance": fog_end }));
                }
            });
        } else {
            let mut fog_density = rs
                .get("fogDensity")
                .and_then(|v| v.as_f64())
                .unwrap_or(0.01) as f32;
            widgets::property_row(ui, theme, "Density", false, |ui| {
                if ui
                    .add(
                        egui::DragValue::new(&mut fog_density)
                            .range(0.0..=1.0)
                            .speed(0.001)
                            .max_decimals(4),
                    )
                    .changed()
                {
                    apply_render_settings(state, bridge, json!({ "fogDensity": fog_density }));
                }
            });
        }
    });
}

fn show_lighting_baked_maps_tab(ui: &mut Ui, theme: &Theme, state: &EditorState) {
    section_heading(ui, theme, "Baked Lightmaps & Probes");
    kv_row(
        ui,
        theme,
        "Lightmap Count",
        &state.lighting_state.lightmap_count.to_string(),
    );
    kv_row(
        ui,
        theme,
        "Light Probes",
        &state.lighting_state.light_probe_count.to_string(),
    );
    ui.add_space(6.0);

    if state.lighting_state.lightmaps.is_empty() {
        ui.label(
            RichText::new(
                "No baked lightmaps in active scenes. Click Generate Lighting in the Scene tab.",
            )
            .size(11.0)
            .color(theme.text_3),
        );
    } else {
        for lm in &state.lighting_state.lightmaps {
            egui::Frame::NONE
                .fill(theme.panel_alt)
                .stroke(Stroke::new(1., theme.border))
                .inner_margin(Margin::same(10))
                .corner_radius(3)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        widgets::icon_widget(ui, 20., IconKind::Texture, theme.sem_prefab);
                        ui.label(crate::theme::heading(&format!("Lightmap {}", lm.index)));
                        ui.monospace(format!("{} × {}", lm.width, lm.height));
                    });
                    ui.horizontal_wrapped(|ui| {
                        for (title, available) in [
                            ("Color", lm.has_color),
                            ("Directional", lm.has_dir),
                            ("Shadow mask", lm.has_shadow_mask),
                        ] {
                            let ink = if available {
                                theme.sem_ok
                            } else {
                                theme.text_3
                            };
                            ui.horizontal(|ui| {
                                widgets::icon_widget(
                                    ui,
                                    13.,
                                    if available {
                                        IconKind::Check
                                    } else {
                                        IconKind::Close
                                    },
                                    ink,
                                );
                                ui.label(RichText::new(title).size(12.).color(ink));
                            });
                        }
                    });
                });
        }
    }
}

fn apply_render_settings(state: &mut EditorState, bridge: &EditorBridge, payload: Value) {
    if let (Some(dst), Some(src)) = (
        state.render_settings_raw.as_object_mut(),
        payload.as_object(),
    ) {
        for (k, v) in src {
            if k != "skybox" && k != "sun" {
                dst.insert(k.clone(), v.clone());
            }
        }
    }
    bridge.send_command(
        NativeGuiCommand::RenderSettingsSet { patch: payload },
        "Update Render Settings",
        RefreshFlags::NONE,
    );
}

fn parse_color_rgba(v: Option<&Value>, fallback: [f32; 4]) -> [f32; 4] {
    let Some(v) = v else {
        return fallback;
    };
    if let Some(arr) = v.as_array()
        && arr.len() >= 3
    {
        return [
            arr[0].as_f64().unwrap_or(fallback[0] as f64) as f32,
            arr[1].as_f64().unwrap_or(fallback[1] as f64) as f32,
            arr[2].as_f64().unwrap_or(fallback[2] as f64) as f32,
            arr.get(3)
                .and_then(|x| x.as_f64())
                .unwrap_or(fallback[3] as f64) as f32,
        ];
    }
    if let Some(obj) = v.as_object() {
        return [
            obj.get("r")
                .and_then(|x| x.as_f64())
                .unwrap_or(fallback[0] as f64) as f32,
            obj.get("g")
                .and_then(|x| x.as_f64())
                .unwrap_or(fallback[1] as f64) as f32,
            obj.get("b")
                .and_then(|x| x.as_f64())
                .unwrap_or(fallback[2] as f64) as f32,
            obj.get("a")
                .and_then(|x| x.as_f64())
                .unwrap_or(fallback[3] as f64) as f32,
        ];
    }
    fallback
}
