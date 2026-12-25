use super::{
    EditorApp, can_populate_play_ui_cache, can_reuse_play_ui_cache, compute_viewport_routing_rect,
    render::PLAY_UI_CACHE_MAX_AGE,
};
use crate::{
    bridge::{NativeGuiCommand, RefreshFlags, parse_instance_id_from_handle},
    layout::{EditorTab, clamp_bounds_to_monitors},
};
use std::{
    sync::atomic::Ordering,
    time::{Duration, Instant},
};
use unbound_app::overlay::{
    EditorOverlay, HeadlessOverlayRenderContext, MonitorWorkArea, OverlayRenderContext,
    OverlayViewportRouting, SecondaryWindowCommand, SecondaryWindowGeometry, SecondaryWindowId,
    SecondaryWindowSpec, ViewportBlitter,
};
use winit::{event::WindowEvent, window::Window};

pub(super) struct SecondaryOsWindowState {
    pub(super) winit_state: egui_winit::State,
    pub(super) title: String,
    pub(super) last_ppp: f32,
    pub(super) focused: bool,
}

impl EditorApp {
    pub(crate) fn handle_secondary_window_state_event(
        &mut self,
        id: SecondaryWindowId,
        event: &WindowEvent,
    ) {
        if !matches!(event, WindowEvent::RedrawRequested) {
            self.play_ui_cache_dirty = true;
        }
        if let WindowEvent::Focused(focused) = event {
            if let Some(os_win) = self.secondary_os_windows.get_mut(&id.0) {
                os_win.focused = *focused;
            }
            if !*focused {
                self.rmb_held = false;
                if self.scene_viewport_window == Some(id.0) {
                    self.state.scene_viewport_hovered = false;
                }
                if self.game_viewport_window == Some(id.0) {
                    self.state.game_viewport_hovered = false;
                }
            }
        }
        if matches!(event, WindowEvent::CursorLeft { .. }) {
            if self.scene_viewport_window == Some(id.0) {
                self.state.scene_viewport_hovered = false;
            }
            if self.game_viewport_window == Some(id.0) {
                self.state.game_viewport_hovered = false;
            }
        }
        if let WindowEvent::Resized(size) = event
            && (size.width == 0 || size.height == 0)
        {
            if self.scene_viewport_window == Some(id.0) {
                self.state.scene_viewport_hovered = false;
                self.state.scene_viewport_rect = None;
            }
            if self.game_viewport_window == Some(id.0) {
                self.state.game_viewport_hovered = false;
                self.state.game_viewport_rect = None;
            }
        }
        if let WindowEvent::MouseInput {
            state,
            button: winit::event::MouseButton::Right,
            ..
        } = event
        {
            self.rmb_held = *state == winit::event::ElementState::Pressed;
        }
    }

    pub(super) fn effective_pixels_per_point(&self, window: &Window) -> f32 {
        let ctx_ppp = self.ctx.pixels_per_point();
        if ctx_ppp.is_finite() && ctx_ppp > 0.0 {
            ctx_ppp
        } else {
            let win_scale = window.scale_factor() as f32;
            if win_scale.is_finite() && win_scale > 0.0 {
                win_scale
            } else {
                1.0
            }
        }
    }

    pub(crate) fn secondary_viewport_id(sec_id: u64) -> egui::ViewportId {
        egui::ViewportId::from_hash_of(("unbound_secondary_window", sec_id))
    }
}

impl EditorOverlay for EditorApp {
    fn init(
        &mut self,
        window: &Window,
        device: &wgpu::Device,
        _queue: &wgpu::Queue,
        surface_format: wgpu::TextureFormat,
    ) {
        let viewport_id = self.ctx.viewport_id();
        let winit_state = egui_winit::State::new(
            self.ctx.clone(),
            viewport_id,
            window,
            Some(window.scale_factor() as f32),
            None,
            None,
        );
        let renderer = Self::renderer(device, surface_format);
        self.winit_state = Some(winit_state);
        self.renderer = Some(renderer);
        self.state.theme.apply_to_egui(&self.ctx);
        self.state.theme_dirty = false;
    }

    fn on_window_event(&mut self, window: &Window, event: &WindowEvent) -> bool {
        if !matches!(event, WindowEvent::RedrawRequested) {
            self.play_ui_cache_dirty = true;
        }
        if let WindowEvent::Focused(focused) = event {
            self.main_window_focused = *focused;
            if !*focused {
                self.rmb_held = false;
            }
        }
        if let WindowEvent::MouseInput {
            state,
            button: winit::event::MouseButton::Right,
            ..
        } = event
        {
            self.rmb_held = *state == winit::event::ElementState::Pressed;
        }
        if let Some(ws) = self.winit_state.as_mut() {
            let resp = ws.on_window_event(window, event);
            resp.consumed
        } else {
            false
        }
    }

    fn on_main_close_requested(&mut self) -> bool {
        if self.state.pending_quit_save_remaining > 0 {
            false
        } else if self.has_unsaved_changes() {
            self.state.pending_quit_confirm = true;
            self.play_ui_cache_dirty = true;
            false
        } else {
            true
        }
    }

    fn update_monitors(&mut self, monitors: &[MonitorWorkArea]) {
        self.monitors.clear();
        self.monitors.extend_from_slice(monitors);
    }

    fn drain_window_commands(&mut self, out: &mut Vec<SecondaryWindowCommand>) {
        // 1. Close OS windows that are no longer present in `layout.secondary_windows`
        //    (allocation-free in the common steady-state path when nothing is stale).
        let has_stale = self
            .secondary_os_windows
            .keys()
            .any(|id| self.layout.secondary_window(*id).is_none())
            || self
                .pending_secondary_opens
                .iter()
                .any(|id| self.layout.secondary_window(*id).is_none());
        if has_stale {
            let mut stale_ids: Vec<u64> = self
                .secondary_os_windows
                .keys()
                .copied()
                .filter(|id| self.layout.secondary_window(*id).is_none())
                .collect();
            for &id in &self.pending_secondary_opens {
                if self.layout.secondary_window(id).is_none() && !stale_ids.contains(&id) {
                    stale_ids.push(id);
                }
            }
            stale_ids.sort_unstable();
            for id in stale_ids {
                self.pending_secondary_opens.remove(&id);
                out.push(SecondaryWindowCommand::Close(SecondaryWindowId(id)));
            }
        }

        // 2. Open newly added secondary windows (clamping saved bounds against connected monitors)
        //    and sync dynamic window titles only when the active tab title actually changes.
        for sec in &mut self.layout.secondary_windows {
            if let Some(os_win) = self.secondary_os_windows.get_mut(&sec.id) {
                if !sec.matches_title(&os_win.title) {
                    let title = sec.title();
                    os_win.title = title.clone();
                    out.push(SecondaryWindowCommand::SetTitle {
                        id: SecondaryWindowId(sec.id),
                        title,
                    });
                }
            } else if self.pending_secondary_opens.insert(sec.id) {
                let title = sec.title();
                let clamped = clamp_bounds_to_monitors(&sec.bounds, &self.monitors);
                sec.bounds = clamped.clone();
                let outer_position_px = match (clamped.x, clamped.y) {
                    (Some(x), Some(y)) => Some((x, y)),
                    _ => None,
                };
                out.push(SecondaryWindowCommand::Open(SecondaryWindowSpec {
                    id: SecondaryWindowId(sec.id),
                    title,
                    outer_position_px,
                    inner_size_px: (clamped.width, clamped.height),
                    maximized: clamped.maximized,
                }));
            }
        }

        // 3. Raise/focus a secondary OS window when requested (e.g. Window menu / shortcut / Play).
        if let Some(focus_id) = self.layout.pending_focus_secondary.take()
            && self.secondary_os_windows.contains_key(&focus_id)
        {
            out.push(SecondaryWindowCommand::Focus(SecondaryWindowId(focus_id)));
        }
    }

    fn on_secondary_window_opened(
        &mut self,
        id: SecondaryWindowId,
        window: &Window,
        _device: &wgpu::Device,
        _queue: &wgpu::Queue,
        _surface_format: wgpu::TextureFormat,
    ) {
        self.pending_secondary_opens.remove(&id.0);
        let viewport_id = Self::secondary_viewport_id(id.0);
        let scale = window.scale_factor() as f32;
        let ppp = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
        let winit_state =
            egui_winit::State::new(self.ctx.clone(), viewport_id, window, Some(ppp), None, None);
        let title = self
            .layout
            .secondary_window(id.0)
            .map_or_else(|| "Unbound Editor".into(), |w| w.title());
        self.secondary_os_windows.insert(
            id.0,
            SecondaryOsWindowState {
                winit_state,
                title,
                last_ppp: ppp,
                focused: false,
            },
        );
        self.play_ui_cache = None;
        self.play_ui_cache_dirty = true;
    }

    fn on_secondary_window_event(
        &mut self,
        id: SecondaryWindowId,
        window: &Window,
        event: &WindowEvent,
    ) -> bool {
        self.handle_secondary_window_state_event(id, event);
        if let Some(os_win) = self.secondary_os_windows.get_mut(&id.0) {
            let scale = window.scale_factor() as f32;
            if scale.is_finite() && scale > 0.0 {
                os_win.last_ppp = scale;
            }
            os_win.winit_state.on_window_event(window, event).consumed
        } else {
            false
        }
    }

    fn on_secondary_window_geometry(&mut self, geometry: SecondaryWindowGeometry) {
        self.layout.update_secondary_geometry(&geometry);
    }

    fn on_secondary_window_close_requested(&mut self, id: SecondaryWindowId) -> bool {
        let closed_custom = self.layout.handle_secondary_window_closed(id.0);
        for wid in closed_custom {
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
        if self.scene_viewport_window == Some(id.0) {
            self.scene_viewport_window = None;
            self.state.scene_viewport_rect = None;
            self.state.scene_viewport_hovered = false;
        }
        if self.game_viewport_window == Some(id.0) {
            self.game_viewport_window = None;
            self.state.game_viewport_rect = None;
            self.state.game_viewport_hovered = false;
        }
        self.play_ui_cache = None;
        self.play_ui_cache_dirty = true;
        true
    }

    fn on_secondary_window_closed(&mut self, id: SecondaryWindowId) {
        self.secondary_os_windows.remove(&id.0);
        self.pending_secondary_opens.remove(&id.0);
        self.window_wants_kb.remove(&Some(id.0));
        if self.scene_viewport_window == Some(id.0) {
            self.scene_viewport_window = None;
            self.state.scene_viewport_rect = None;
            self.state.scene_viewport_hovered = false;
        }
        if self.game_viewport_window == Some(id.0) {
            self.game_viewport_window = None;
            self.state.game_viewport_rect = None;
            self.state.game_viewport_hovered = false;
        }
        self.play_ui_cache = None;
        self.play_ui_cache_dirty = true;
    }

    fn on_secondary_window_open_failed(&mut self, id: SecondaryWindowId, reason: &str) {
        let _ = self.layout.dock_back_window(id.0);
        self.on_secondary_window_closed(id);
        self.state.toast(format!(
            "Could not open pop-out window ({reason}); docked back to main window"
        ));
    }

    fn viewport_contains_point(
        &self,
        window: Option<SecondaryWindowId>,
        pos_px: Option<(f32, f32)>,
    ) -> bool {
        let Some((px, py)) = pos_px else {
            return false;
        };
        let target_win = window.map(|id| id.0);
        let fallback_ppp = {
            let p = self.ctx.pixels_per_point();
            if p.is_finite() && p > 0.0 { p } else { 1.0 }
        };
        let rect_contains = |rect: egui::Rect, ppp: f32| {
            let [vx, vy, vw, vh] = compute_viewport_routing_rect(rect, ppp).0;
            px >= vx && px <= vx + vw && py >= vy && py <= vy + vh
        };
        if self.scene_viewport_window == target_win
            && let Some(rect) = self.state.scene_viewport_rect
        {
            let ppp = if target_win.is_some()
                && self.scene_viewport_ppp.is_finite()
                && self.scene_viewport_ppp > 0.0
            {
                self.scene_viewport_ppp
            } else {
                fallback_ppp
            };
            if rect_contains(rect, ppp) {
                return true;
            }
        }
        if self.game_viewport_window == target_win
            && let Some(rect) = self.state.game_viewport_rect
        {
            let ppp = if target_win.is_some()
                && self.game_viewport_ppp.is_finite()
                && self.game_viewport_ppp > 0.0
            {
                self.game_viewport_ppp
            } else {
                fallback_ppp
            };
            if rect_contains(rect, ppp) {
                return true;
            }
        }
        false
    }

    fn render_secondary(
        &mut self,
        id: SecondaryWindowId,
        ctx: &OverlayRenderContext<'_>,
        blitter: &mut dyn ViewportBlitter,
    ) {
        if self.layout.secondary_window(id.0).is_none() {
            return;
        }
        self.state.native_render_stats = ctx.render_stats;
        self.state.native_game_stats = ctx.game_render_stats;
        self.state.cursor_locked = ctx.cursor_locked;
        if self.state.theme_dirty {
            self.state.theme.apply_to_egui(&self.ctx);
            self.state.theme_dirty = false;
            self.play_ui_cache_dirty = true;
        }

        let mut encoder = ctx
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("unbound editor secondary ui frame"),
            });
        // If the main window is minimized or skipped this step, ensure live GPU viewport,
        // preview, and thumbnail textures are still blitted once for this step.
        if self.last_gpu_blit_step != self.step_counter {
            self.update_shared_gpu_targets(ctx, blitter, &mut encoder);
            self.last_gpu_blit_step = self.step_counter;
        }

        let Some(raw_input) = self
            .secondary_os_windows
            .get_mut(&id.0)
            .map(|os_win| os_win.winit_state.take_egui_input(ctx.window))
        else {
            return;
        };
        let Some(mut full_output) = self.secondary_ui_frame(id.0, raw_input) else {
            return;
        };
        if let Some(os_win) = self.secondary_os_windows.get_mut(&id.0) {
            os_win.last_ppp = full_output.pixels_per_point;
            os_win.winit_state.handle_platform_output(
                ctx.window,
                std::mem::take(&mut full_output.platform_output),
            );
        }
        self.paint_frame(
            ctx.device,
            ctx.queue,
            encoder,
            ctx.target_view,
            ctx.target_size,
            full_output,
            None,
        );
    }

    fn initial_vsync_override(&self) -> Option<bool> {
        Some(self.effective_editor_vsync())
    }

    fn viewport_routing(&mut self, window: &Window) -> OverlayViewportRouting {
        // Advance the per-step counter unconditionally so secondary OS windows keep blitting live
        // GPU viewport targets even when the main Editor window is minimized or occluded.
        self.step_counter = self.step_counter.wrapping_add(1);
        // Record true engine-step frame timing once per step so Stats FPS is unaffected if
        // `present_with_overlay` skips a redundant AutoNoVsync swapchain blit on macOS Metal.
        self.record_engine_frame_timing(Instant::now());
        self.frame_timing_recorded_this_step = true;
        // Pump shared status & bridge requests BEFORE EditSession::frame() runs so Frame 1 and
        // occluded macOS Metal spaces populate Hierarchy/Project/Inspector without waiting for a
        // visible swapchain present.
        self.sync_from_shared_and_bridge(false);

        let ppp = self.effective_pixels_per_point(window);
        let sz = window.inner_size();
        self.compute_viewport_routing(ppp, (sz.width, sz.height))
    }

    fn render(&mut self, ctx: &OverlayRenderContext<'_>, blitter: &mut dyn ViewportBlitter) {
        let ui_start = Instant::now();
        self.state.native_render_stats = ctx.render_stats;
        self.state.native_game_stats = ctx.game_render_stats;
        self.state.cursor_locked = ctx.cursor_locked;
        // Post-frame sync: record frame timing only if `viewport_routing` did not already record
        // this step, and drain responses from the frame that just ran without re-dispatching
        // periodic bridge requests if `viewport_routing` already ran.
        let record_timing = !std::mem::take(&mut self.frame_timing_recorded_this_step);
        self.sync_shared_and_responses_inner(record_timing, false);
        if !self.pre_frame_dispatched {
            self.dispatch_bridge_requests();
        }
        self.pre_frame_dispatched = false;

        if self.state.theme_dirty {
            self.state.theme.apply_to_egui(&self.ctx);
            self.state.theme_dirty = false;
            self.play_ui_cache_dirty = true;
        }

        // 1. Blit separate Scene View, Game View, Asset Preview, and Project Browser Thumbnail
        //    GPU textures into persistent shared egui_wgpu targets (shared across main + secondary
        //    OS windows with zero texture duplication).
        let ppp = self.effective_pixels_per_point(ctx.window);
        let mut encoder = ctx
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("unbound editor ui frame"),
            });
        self.update_shared_gpu_targets(ctx, blitter, &mut encoder);
        self.last_gpu_blit_step = self.step_counter;

        // 2. Run immediate-mode egui pass, or reuse the cached Play Mode tessellation when idle
        //    so uncapped Play Mode avoids ~0.8 ms/frame of redundant egui layout + buffer uploads
        //    while still blitting and presenting the live Game View texture every frame.
        //    When secondary OS windows are open, the shared `egui_wgpu::Renderer` vertex/index
        //    buffers are updated per window, so skip the single-window tessellation cache.
        let Some(ws) = self.winit_state.as_mut() else {
            return;
        };
        let raw_input = ws.take_egui_input(ctx.window);
        let cache_key = self.build_play_ui_cache_key(ctx.target_size, ppp);
        let has_secondary_windows =
            self.layout.has_secondary_windows() || !self.secondary_os_windows.is_empty();
        let has_active_modal_or_overlay = has_secondary_windows
            || self.prewarm_modal.should_display()
            || !self.state.custom_windows.is_empty()
            || self.state.build_job.is_some()
            || self.state.status_bg_progress.active
            || self.state.status_progress_popup_open
            || !self.state.pending_open_tabs.is_empty()
            || self.state.pending_layout_preset.is_some()
            || self.state.pending_load_custom_layout.is_some()
            || self.state.pending_save_custom_layout.is_some()
            || self.state.pending_delete_custom_layout.is_some()
            || self.state.pending_save_layout
            || self.state.pending_reset_layout
            || self.state.pending_dock_all_windows
            || self.state.pending_quit_confirm
            || self.state.pending_quit_save_remaining > 0
            || self.state.quick_search_open
            || self.state.add_component_open
            || self.state.object_picker.is_some()
            || self.state.pending_children_confirm.is_some()
            || self.state.pending_prefab_stage_exit.is_some()
            || self.state.save_scene_as_modal.is_some()
            || self.state.open_scene_modal_open
            || self.state.save_layout_modal.is_some()
            || self.state.project_create_modal.is_some();
        let has_active_drag = self.state.viewport_pointer_dragging
            || self.state.active_live_drag.is_some()
            || self.rmb_held;
        let profiler_visible = self.layout.is_tab_visible(&EditorTab::Profiler);
        let reuse_cached = self.play_ui_cache.as_ref().is_some_and(|cache| {
            can_reuse_play_ui_cache(
                self.state.status.is_playing,
                !raw_input.events.is_empty(),
                self.play_ui_cache_dirty,
                cache.egui_requested_repaint,
                has_active_modal_or_overlay,
                has_active_drag,
                profiler_visible,
                cache.key == cache_key,
                ui_start.saturating_duration_since(cache.built_at),
            )
        });
        if reuse_cached {
            self.paint_cached_frame(ctx.queue, encoder, ctx.target_view);
        } else {
            let had_input_events = !raw_input.events.is_empty();
            let mut full_output = self.ui_frame(raw_input);
            if let Some(ws) = self.winit_state.as_mut() {
                ws.handle_platform_output(
                    ctx.window,
                    std::mem::take(&mut full_output.platform_output),
                );
            }
            let egui_requested_repaint = full_output
                .viewport_output
                .values()
                .any(|v| v.repaint_delay < PLAY_UI_CACHE_MAX_AGE);
            let post_key = self.build_play_ui_cache_key(ctx.target_size, ppp);
            let can_cache = can_populate_play_ui_cache(
                self.state.status.is_playing,
                had_input_events,
                has_active_modal_or_overlay,
                has_active_drag,
                profiler_visible,
                post_key == cache_key,
                !full_output.textures_delta.free.is_empty(),
            );
            let cache_out = if can_cache {
                Some((post_key, ui_start, egui_requested_repaint))
            } else {
                self.play_ui_cache = None;
                None
            };
            self.paint_frame(
                ctx.device,
                ctx.queue,
                encoder,
                ctx.target_view,
                ctx.target_size,
                full_output,
                cache_out,
            );
            self.play_ui_cache_dirty = false;
        }

        let ui_ms = ui_start.elapsed().as_secs_f32() * 1000.0;
        self.state.ui_ms_smoothed = self.state.ui_ms_smoothed * 0.9 + ui_ms * 0.1;
    }

    fn render_headless_frame(
        &mut self,
        ctx: &HeadlessOverlayRenderContext<'_>,
        blitter: &mut dyn ViewportBlitter,
    ) {
        if self.renderer.is_none() {
            self.renderer = Some(Self::renderer(ctx.device, ctx.target_format));
        }
        if self.state.theme_dirty {
            self.state.theme.apply_to_egui(&self.ctx);
            self.state.theme_dirty = false;
        }
        // In headless frame-stepped mode, frames run in milliseconds so expire the wall-clock
        // custom-window poll throttle whenever custom windows exist.
        if (self.bridge.has_custom_windows() || !self.state.custom_windows.is_empty())
            && !self.custom_windows_in_flight
        {
            self.state.last_custom_window_poll = Instant::now() - Duration::from_secs(1);
        }
        self.sync_shared_and_responses(true);
        self.dispatch_bridge_requests();

        let mut encoder = ctx
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("unbound editor headless ui frame"),
            });
        self.update_shared_gpu_targets_inner(
            ctx.device,
            1.0,
            ctx.target_size,
            ctx.has_scene_frame,
            ctx.scene_frame_size,
            ctx.has_game_frame,
            ctx.game_frame_size,
            blitter,
            &mut encoder,
        );
        self.last_gpu_blit_step = self.step_counter;

        let raw_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(ctx.target_size.0 as f32, ctx.target_size.1 as f32),
            )),
            ..Default::default()
        };
        let full_output = self.ui_frame(raw_input);
        self.paint_frame(
            ctx.device,
            ctx.queue,
            encoder,
            ctx.target_view,
            ctx.target_size,
            full_output,
            None,
        );
    }

    fn on_resize(&mut self, _width: u32, _height: u32) {
        self.play_ui_cache_dirty = true;
    }

    fn shutdown(&mut self) {
        self.play_ui_cache = None;
        self.secondary_os_windows.clear();
        self.pending_secondary_opens.clear();
        self.window_wants_kb.clear();
        self.prewarm_modal.cancel_if_active();
        if self.state.reopen_launcher_requested {
            self.reopen_launcher_flag.store(true, Ordering::SeqCst);
        }
        if self.persist_layout {
            let _ = self.layout.save_to_disk();
        }
        if let Some(renderer) = self.renderer.as_mut() {
            for (_, (target, _)) in self.custom_gui_textures.drain() {
                renderer.free_texture(&target.egui_id);
            }
        } else {
            self.custom_gui_textures.clear();
        }
        self.scene_viewport_target = None;
        self.game_viewport_target = None;
        self.asset_preview_target = None;
        self.state.custom_gui_texture_ids.clear();
        self.state.project_thumbnails.release_gpu();
        self.renderer = None;
        self.winit_state = None;
    }
}
