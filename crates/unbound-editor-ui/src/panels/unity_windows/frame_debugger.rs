//! Frame Debugger Window (live native Rust renderer pass/draw capture + interactive `1..N` draw stepper).

use super::{helpers::viewport_preview, kv_row, panel_header, section_heading, stat_tile};
use crate::{
    bridge::{EditorBridge, NativeGuiRequest},
    state::EditorState,
    widgets,
};
use egui::{Margin, RichText, Ui, vec2};
use unbound_runtime::frame_debugger;

pub fn show_frame_debugger(ui: &mut Ui, state: &mut EditorState, bridge: &EditorBridge) {
    let theme = state.theme.clone();
    let total_draws = state
        .frame_debugger_snapshot
        .as_ref()
        .map(|s| s.total_draws)
        .unwrap_or(0);

    panel_header(ui, &theme, "Frame Debugger", |ui| {
        let lbl = if state.frame_debugger_enabled {
            "Disable"
        } else {
            "Enable"
        };
        if widgets::toolbar_text_btn(
            ui,
            &theme,
            state.frame_debugger_enabled,
            lbl,
            "Enable or disable live native renderer Frame Debugger capture",
        )
        .clicked()
        {
            state.frame_debugger_enabled = !state.frame_debugger_enabled;
            frame_debugger::set_enabled(state.frame_debugger_enabled);
            if !state.frame_debugger_enabled {
                state.frame_debugger_step_limit = 0;
                frame_debugger::set_step_limit(0);
            } else {
                bridge.request_native(NativeGuiRequest::RuntimeStats);
            }
        }

        ui.separator();
        for (mode, label) in [(0u8, "Auto"), (1u8, "Scene"), (2u8, "Game")] {
            if widgets::toolbar_text_btn(
                ui,
                &theme,
                state.frame_debugger_target_mode == mode,
                label,
                "Target viewport for Frame Debugger draw-step slicing",
            )
            .clicked()
            {
                state.frame_debugger_target_mode = mode;
                frame_debugger::set_target_mode(mode);
            }
        }

        if state.frame_debugger_enabled && total_draws > 0 {
            ui.separator();
            let cur_step = if state.frame_debugger_step_limit == 0 {
                total_draws
            } else {
                state.frame_debugger_step_limit.clamp(1, total_draws)
            };
            if ui
                .small_button("<")
                .on_hover_text("Previous draw call")
                .clicked()
            {
                let next = cur_step.saturating_sub(1).max(1);
                state.frame_debugger_step_limit = next;
                state.frame_debugger_selected_event = Some(next);
                frame_debugger::set_step_limit(next);
            }
            let mut slider_val = cur_step;
            if ui
                .add(
                    egui::Slider::new(&mut slider_val, 1..=total_draws)
                        .show_value(false)
                        .clamping(egui::SliderClamping::Always),
                )
                .changed()
            {
                state.frame_debugger_step_limit = if slider_val >= total_draws {
                    0
                } else {
                    slider_val
                };
                state.frame_debugger_selected_event = Some(slider_val);
                frame_debugger::set_step_limit(state.frame_debugger_step_limit);
            }
            if ui
                .small_button(">")
                .on_hover_text("Next draw call")
                .clicked()
            {
                let next = (cur_step + 1).min(total_draws);
                state.frame_debugger_step_limit = if next >= total_draws { 0 } else { next };
                state.frame_debugger_selected_event = Some(next);
                frame_debugger::set_step_limit(state.frame_debugger_step_limit);
            }
            ui.label(
                RichText::new(format!("{cur_step}/{total_draws}"))
                    .size(10.5)
                    .monospace()
                    .color(theme.text),
            );
            if state.frame_debugger_step_limit != 0 && ui.small_button("All").clicked() {
                state.frame_debugger_step_limit = 0;
                frame_debugger::set_step_limit(0);
            }
        }
    });

    let snap = state.frame_debugger_snapshot.as_ref();
    let (draw_calls, executed_draws, set_pass, pass_count, triangles, vertices) =
        if let Some(ref s) = snap {
            (
                u64::from(s.total_draws),
                u64::from(s.executed_draws),
                u64::from(s.set_pass_calls),
                s.passes.len() as u64,
                s.total_triangles,
                s.total_vertices,
            )
        } else {
            let stats = &state.runtime_stats;
            (
                u64::from(stats.draw_calls),
                u64::from(stats.draw_calls),
                u64::from(stats.set_pass_calls),
                u64::from(state.native_render_stats.render_passes),
                stats.triangles,
                stats.vertices,
            )
        };

    // Top metric tiles
    egui::Frame::NONE
        .inner_margin(Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 6.0);
                stat_tile(
                    ui,
                    &theme,
                    "Total Draws",
                    &draw_calls.to_string(),
                    theme.sem_z,
                );
                stat_tile(
                    ui,
                    &theme,
                    "Rendered",
                    &executed_draws.to_string(),
                    theme.sem_ok,
                );
                stat_tile(ui, &theme, "SetPass", &set_pass.to_string(), theme.sem_y);
                stat_tile(
                    ui,
                    &theme,
                    "Passes",
                    &pass_count.to_string(),
                    theme.sem_prefab,
                );
                stat_tile(
                    ui,
                    &theme,
                    "Triangles",
                    &format_count(triangles),
                    theme.sem_warn,
                );
                stat_tile(ui, &theme, "Vertices", &format_count(vertices), theme.text);
            });
        });

    ui.separator();

    let Some(snap) = snap else {
        ui.centered_and_justified(|ui| {
            ui.label(
                RichText::new(if state.frame_debugger_enabled {
                    "Waiting for next rendered frame from GPU..."
                } else {
                    "Click Enable to capture live draw calls and step through rendering 1..N."
                })
                .size(12.0)
                .color(theme.text_3),
            );
        });
        return;
    };

    if state.frame_debugger_selected_event.is_none() && !snap.events.is_empty() {
        state.frame_debugger_selected_event = Some(snap.events.last().unwrap().event_index);
    }

    ui.columns(2, |cols| {
        // Left: Hierarchical RenderPass -> Shader -> Draw Event tree
        egui::ScrollArea::vertical()
            .id_salt("fd_passes_scroll")
            .show(&mut cols[0], |ui| {
                egui::Frame::NONE
                    .inner_margin(Margin::same(6))
                    .show(ui, |ui| {
                        for pass in &snap.passes {
                            let pass_hdr = format!(
                                "{}  ({} draws · {}x{} MSAA {}x)",
                                pass.label, pass.draw_count, pass.width, pass.height, pass.samples
                            );
                            egui::CollapsingHeader::new(
                                RichText::new(pass_hdr).size(11.0).strong().color(
                                    if pass.is_shadow_pass {
                                        theme.sem_warn
                                    } else {
                                        theme.text
                                    },
                                ),
                            )
                            .id_salt(("fd_pass", pass.pass_index))
                            .default_open(true)
                            .show(ui, |ui| {
                                // Capture events are ordered by pass. Use its contiguous range
                                // even when the step limit skipped rendering some draws.
                                let start = pass.first_event.saturating_sub(1) as usize;
                                let end = start
                                    .saturating_add(pass.draw_count as usize)
                                    .min(snap.events.len());
                                let pass_events = snap.events.get(start..end).unwrap_or_default();
                                if pass_events.is_empty() {
                                    ui.label(
                                        RichText::new("(Clear / no draw calls)")
                                            .size(10.0)
                                            .color(theme.text_3),
                                    );
                                    return;
                                }
                                for ev in pass_events {
                                    let is_sel =
                                        state.frame_debugger_selected_event == Some(ev.event_index);
                                    let culled_by_step = state.frame_debugger_step_limit > 0
                                        && ev.event_index > state.frame_debugger_step_limit;
                                    let short_shader = ev
                                        .shader_name
                                        .rsplit('/')
                                        .next()
                                        .unwrap_or(&ev.shader_name);
                                    let label = format!(
                                        "#{:<3} {} · {} ({} tris)",
                                        ev.event_index,
                                        short_shader,
                                        ev.pass_name,
                                        format_count(ev.triangle_count)
                                    );
                                    let col = if culled_by_step {
                                        theme.text_3
                                    } else if is_sel {
                                        theme.text
                                    } else {
                                        theme.text_2
                                    };
                                    let row = ui
                                        .add(
                                            egui::Button::selectable(
                                                is_sel,
                                                RichText::new(label)
                                                    .size(11.5)
                                                    .monospace()
                                                    .color(col),
                                            )
                                            .truncate(),
                                        )
                                        .on_hover_text(&ev.shader_name);
                                    if is_sel {
                                        let id = ui.scope_id().with("visible_draw");
                                        if ui.data_mut(|d| d.get_temp::<u32>(id))
                                            != Some(ev.event_index)
                                        {
                                            row.scroll_to_me(None);
                                            ui.data_mut(|d| d.insert_temp(id, ev.event_index));
                                        }
                                    }
                                    if row.clicked() {
                                        state.frame_debugger_selected_event = Some(ev.event_index);
                                        state.frame_debugger_step_limit =
                                            if ev.event_index >= snap.total_draws {
                                                0
                                            } else {
                                                ev.event_index
                                            };
                                        frame_debugger::set_step_limit(
                                            state.frame_debugger_step_limit,
                                        );
                                    }
                                }
                            });
                        }
                    });
            });

        // Right: Selected Draw Event Details
        egui::ScrollArea::vertical()
            .id_salt("fd_detail_scroll")
            .show(&mut cols[1], |ui| {
                egui::Frame::NONE
                    .inner_margin(Margin::same(10))
                    .show(ui, |ui| {
                        if snap.is_scene_view {
                            viewport_preview(
                                ui,
                                &theme,
                                state.scene_viewport_texture_id,
                                state.scene_viewport_texture_size,
                                "Scene viewport preview",
                            );
                        } else {
                            viewport_preview(
                                ui,
                                &theme,
                                state.game_viewport_texture_id,
                                state.game_viewport_texture_size,
                                "Game viewport preview",
                            );
                        }
                        let selected = state
                            .frame_debugger_selected_event
                            .and_then(|idx| snap.events.iter().find(|e| e.event_index == idx))
                            .or_else(|| snap.events.last());
                        let Some(ev) = selected else {
                            ui.label(
                                RichText::new("No draw calls in captured frame.")
                                    .size(11.5)
                                    .color(theme.text_3),
                            );
                            return;
                        };
                        section_heading(
                            ui,
                            &theme,
                            &format!("Draw Call #{} of {}", ev.event_index, snap.total_draws),
                        );
                        kv_row(ui, &theme, "Shader", &ev.shader_name);
                        kv_row(ui, &theme, "Pass", &ev.pass_name);
                        if !ev.light_mode.is_empty() {
                            kv_row(ui, &theme, "LightMode", &ev.light_mode);
                        }
                        kv_row(
                            ui,
                            &theme,
                            "Mesh Handle",
                            &format!("0x{:x} (submesh {})", ev.mesh_handle, ev.submesh),
                        );
                        kv_row(
                            ui,
                            &theme,
                            "Material Handle",
                            &format!("0x{:x}", ev.material_handle),
                        );
                        kv_row(
                            ui,
                            &theme,
                            "Geometry",
                            &format!(
                                "{} verts · {} indices · {} tris",
                                ev.vertex_count, ev.index_count, ev.triangle_count
                            ),
                        );
                        kv_row(
                            ui,
                            &theme,
                            "Instances / Topology",
                            &format!(
                                "{}x · {}",
                                ev.instances,
                                frame_debugger::topology_name(ev.topology)
                            ),
                        );
                        kv_row(
                            ui,
                            &theme,
                            "Viewport",
                            &format!(
                                "{:.0},{:.0}  {:.0}x{:.0}",
                                ev.viewport[0], ev.viewport[1], ev.viewport[2], ev.viewport[3]
                            ),
                        );

                        ui.add_space(6.0);
                        section_heading(ui, &theme, "Render State");
                        kv_row(ui, &theme, "Cull", frame_debugger::cull_name(ev.cull));
                        kv_row(
                            ui,
                            &theme,
                            "ZWrite / ZTest",
                            &format!(
                                "{} / {}",
                                if ev.zwrite { "On" } else { "Off" },
                                frame_debugger::ztest_name(ev.ztest)
                            ),
                        );
                        let blend_str = match ev.blend {
                            Some([src, dst, sa, da]) => format!(
                                "{} {} (A: {} {}) · Op {}",
                                frame_debugger::blend_factor_name(src),
                                frame_debugger::blend_factor_name(dst),
                                frame_debugger::blend_factor_name(sa),
                                frame_debugger::blend_factor_name(da),
                                frame_debugger::blend_op_name(ev.blend_op[0])
                            ),
                            None => "Off".to_string(),
                        };
                        kv_row(ui, &theme, "Blend", &blend_str);
                        kv_row(
                            ui,
                            &theme,
                            "ColorMask",
                            &frame_debugger::format_color_mask(ev.color_mask),
                        );
                        kv_row(
                            ui,
                            &theme,
                            "Stencil",
                            &if ev.stencil_enabled {
                                format!("Enabled (ref {})", ev.stencil_ref)
                            } else {
                                "Off".to_string()
                            },
                        );
                        if let Some(pass) = snap.passes.get(ev.pass_index as usize) {
                            ui.add_space(6.0);
                            section_heading(ui, &theme, "Render Target");
                            kv_row(ui, &theme, "Pass", &pass.label);
                            kv_row(
                                ui,
                                &theme,
                                "Color / Depth",
                                &format!("{} / {}", pass.color_format, pass.depth_format),
                            );
                        }
                    });
            });
    });
}

fn format_count(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.2}M", n as f64 / 1_000_000.0)
    } else if n >= 1_000 {
        format!("{:.1}k", n as f64 / 1_000.0)
    } else {
        n.to_string()
    }
}
