use std::{sync::Arc, time::Instant};
use winit::{
    dpi::{LogicalSize, PhysicalPosition, PhysicalSize},
    event::{ElementState, MouseScrollDelta, WindowEvent},
    event_loop::ActiveEventLoop,
    keyboard::{KeyCode, PhysicalKey},
    window::{Window, WindowId},
};

use crate::{overlay, render};

use super::{
    cursor::release_window_cursor,
    state::{App, MOUSE_BUTTONS, PendingWindowEvent, SecondaryWindowHost, WindowState},
    types::Vec2,
};

impl App {
    pub(super) fn sync_overlay_monitors(&mut self, event_loop: &ActiveEventLoop) {
        let Some(overlay) = self.overlay.as_mut() else {
            return;
        };
        let push_monitor = |out: &mut Vec<overlay::MonitorWorkArea>,
                            monitor: &winit::monitor::MonitorHandle| {
            let pos = monitor.position();
            let size = monitor.size();
            let scale = monitor.scale_factor();
            let scale_millis = if scale.is_finite() && scale > 0.0 {
                (scale * 1000.0).round().clamp(500.0, 8000.0) as u32
            } else {
                1000
            };
            out.push(overlay::MonitorWorkArea {
                name: monitor.name(),
                position_px: (pos.x, pos.y),
                size_px: (size.width, size.height),
                scale_factor_millis: scale_millis,
            });
        };
        self.monitors_scratch.clear();
        // Keep the primary monitor at index 0 so layout bounds clamping always falls back to the
        // OS primary display when a secondary monitor is disconnected.
        let primary = event_loop.primary_monitor();
        if let Some(ref primary_mon) = primary {
            push_monitor(&mut self.monitors_scratch, primary_mon);
        }
        for monitor in event_loop.available_monitors() {
            if primary.as_ref().is_some_and(|p| p == &monitor) {
                continue;
            }
            push_monitor(&mut self.monitors_scratch, &monitor);
        }
        overlay.update_monitors(&self.monitors_scratch);
    }

    fn secondary_geometry(
        id: overlay::SecondaryWindowId,
        window: &Window,
    ) -> overlay::SecondaryWindowGeometry {
        let inner = window.inner_size();
        let outer = window.outer_position().ok().map(|p| (p.x, p.y));
        let monitor_name = window.current_monitor().and_then(|m| m.name());
        overlay::SecondaryWindowGeometry {
            id,
            outer_position_px: outer,
            inner_size_px: (inner.width, inner.height),
            maximized: window.is_maximized(),
            monitor_name,
        }
    }

    fn open_secondary_window(
        &mut self,
        event_loop: &ActiveEventLoop,
        spec: overlay::SecondaryWindowSpec,
    ) {
        if self.secondary_id_to_winit.contains_key(&spec.id) {
            return;
        }
        let Some(presenter) = self.presenter.as_ref() else {
            return;
        };
        let requested_w = spec.inner_size_px.0.max(320);
        let requested_h = spec.inner_size_px.1.max(240);
        let transparent =
            render::device::backends(unbound_runtime::graphics_device::get()) == wgpu::Backends::GL;
        let mut attrs = Window::default_attributes()
            .with_title(spec.title.as_str())
            .with_inner_size(PhysicalSize::new(requested_w, requested_h))
            .with_min_inner_size(LogicalSize::new(320.0, 240.0))
            .with_resizable(true)
            .with_transparent(transparent)
            .with_maximized(spec.maximized);
        if let Some((x, y)) = spec.outer_position_px {
            attrs = attrs.with_position(PhysicalPosition::new(x, y));
        }
        let window = match event_loop.create_window(attrs) {
            Ok(w) => Arc::new(w),
            Err(err) => {
                let reason = format!("creating OS window failed: {err}");
                tracing::error!(
                    id = spec.id.0,
                    title = %spec.title,
                    "failed to create secondary Editor OS window: {err}"
                );
                if let Some(overlay) = self.overlay.as_mut() {
                    overlay.on_secondary_window_open_failed(spec.id, &reason);
                }
                return;
            }
        };
        let size = window.inner_size();
        let width = if size.width > 0 {
            size.width
        } else {
            requested_w
        };
        let height = if size.height > 0 {
            size.height
        } else {
            requested_h
        };
        let surface = match presenter.create_secondary_surface(
            &self.resources.instance,
            window.clone(),
            (width, height),
        ) {
            Ok(s) => s,
            Err(err) => {
                let reason = format!("{err:#}");
                tracing::error!(
                    id = spec.id.0,
                    "failed to create wgpu surface for secondary Editor OS window: {reason}"
                );
                drop(window);
                if let Some(overlay) = self.overlay.as_mut() {
                    overlay.on_secondary_window_open_failed(spec.id, &reason);
                }
                return;
            }
        };
        let overlay_format = surface.overlay_format();
        if let Some(overlay) = self.overlay.as_mut() {
            overlay.on_secondary_window_opened(
                spec.id,
                &window,
                presenter.device(),
                presenter.queue(),
                overlay_format,
            );
            overlay.on_secondary_window_geometry(Self::secondary_geometry(spec.id, &window));
        }
        let winit_id = window.id();
        let mut state = WindowState::new(width, height, window.scale_factor());
        state.present_mode = self.window_state.present_mode;
        self.secondary_id_to_winit.insert(spec.id, winit_id);
        self.secondary_windows.insert(
            winit_id,
            SecondaryWindowHost {
                id: spec.id,
                window,
                state,
                surface,
                screenshot_saved: false,
            },
        );
    }

    fn close_secondary_window(&mut self, id: overlay::SecondaryWindowId) {
        let Some(winit_id) = self.secondary_id_to_winit.remove(&id) else {
            return;
        };
        if self.active_viewport_window == Some(id) {
            self.active_viewport_window = None;
        }
        let was_cursor_lock_window = self.cursor_lock_window == Some(id);
        if was_cursor_lock_window {
            self.cursor_lock_window = None;
        }
        if let Some(host) = self.secondary_windows.remove(&winit_id) {
            let SecondaryWindowHost {
                window,
                mut state,
                surface,
                ..
            } = host;
            let released = release_window_cursor(&window, &mut state);
            if released || was_cursor_lock_window {
                let mark_released = released
                    || self
                        .driver
                        .cursor
                        .as_ref()
                        .is_some_and(|c| c.lock != 0 || !c.visible);
                self.reset_locked_cursor_driver_state(mark_released);
            }
            if let Some(overlay) = self.overlay.as_mut() {
                overlay.on_secondary_window_closed(id);
            }
            drop(surface);
            drop(window);
        }
        if let Some(main_win) = self.window.as_ref() {
            main_win.focus_window();
        }
    }

    pub(super) fn process_overlay_window_commands(&mut self, event_loop: &ActiveEventLoop) {
        let Some(overlay) = self.overlay.as_mut() else {
            return;
        };
        self.window_commands_scratch.clear();
        overlay.drain_window_commands(&mut self.window_commands_scratch);
        if !self.window_commands_scratch.is_empty() {
            self.last_activity_at = Instant::now();
        }
        if self.window_commands_scratch.is_empty() {
            return;
        }
        let mut commands = std::mem::take(&mut self.window_commands_scratch);
        for cmd in commands.drain(..) {
            match cmd {
                overlay::SecondaryWindowCommand::Open(spec) => {
                    self.open_secondary_window(event_loop, spec);
                }
                overlay::SecondaryWindowCommand::Close(id) => {
                    self.close_secondary_window(id);
                }
                overlay::SecondaryWindowCommand::Focus(id) => {
                    if let Some(&winit_id) = self.secondary_id_to_winit.get(&id)
                        && let Some(host) = self.secondary_windows.get(&winit_id)
                    {
                        host.window.focus_window();
                    }
                }
                overlay::SecondaryWindowCommand::SetTitle { id, title } => {
                    if let Some(&winit_id) = self.secondary_id_to_winit.get(&id)
                        && let Some(host) = self.secondary_windows.get(&winit_id)
                    {
                        host.window.set_title(&title);
                    }
                }
            }
        }
        self.window_commands_scratch = commands;
    }

    pub(super) fn handle_secondary_window_event(
        &mut self,
        window_id: WindowId,
        event: WindowEvent,
    ) {
        let Some((sec_id, sec_window)) = self
            .secondary_windows
            .get(&window_id)
            .map(|h| (h.id, h.window.clone()))
        else {
            return;
        };
        if let Some(overlay) = self.overlay.as_mut() {
            let _ = overlay.on_secondary_window_event(sec_id, &sec_window, &event);
        }
        match event {
            WindowEvent::CloseRequested => {
                let allow_close = self
                    .overlay
                    .as_mut()
                    .map_or(true, |o| o.on_secondary_window_close_requested(sec_id));
                if allow_close {
                    self.close_secondary_window(sec_id);
                }
            }
            WindowEvent::Moved(_) => {
                if let Some(overlay) = self.overlay.as_mut() {
                    overlay.on_secondary_window_geometry(Self::secondary_geometry(
                        sec_id,
                        &sec_window,
                    ));
                }
            }
            WindowEvent::Resized(size) => {
                if let Some(host) = self.secondary_windows.get_mut(&window_id) {
                    host.state.physical_width = size.width;
                    host.state.physical_height = size.height;
                    host.surface.resize(size.width, size.height);
                }
                if let Some(overlay) = self.overlay.as_mut() {
                    overlay.on_secondary_window_geometry(Self::secondary_geometry(
                        sec_id,
                        &sec_window,
                    ));
                }
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                if let Some(host) = self.secondary_windows.get_mut(&window_id)
                    && scale_factor.is_finite()
                    && scale_factor > 0.0
                {
                    host.state.base_scale_factor = scale_factor;
                }
                if let Some(overlay) = self.overlay.as_mut() {
                    overlay.on_secondary_window_geometry(Self::secondary_geometry(
                        sec_id,
                        &sec_window,
                    ));
                }
            }
            WindowEvent::Focused(focused) => {
                let mut released = false;
                if let Some(host) = self.secondary_windows.get_mut(&window_id) {
                    host.state.focused = focused;
                    if !focused {
                        released = release_window_cursor(&host.window, &mut host.state);
                    }
                }
                if !focused {
                    let sec_wants_lock_or_hide = self.cursor_lock_window == Some(sec_id)
                        && self
                            .driver
                            .cursor
                            .as_ref()
                            .is_some_and(|c| c.lock != 0 || !c.visible);
                    if released || sec_wants_lock_or_hide {
                        self.reset_locked_cursor_driver_state(true);
                    }
                    self.pending_modifiers = None;
                    for (key_code, logical_key) in self.pressed_keys.drain() {
                        self.pending_events.push(PendingWindowEvent::KeyboardInput {
                            key_code: Some(key_code),
                            logical_key,
                            pressed: false,
                            text: None,
                        });
                    }
                    self.pending_events.push(PendingWindowEvent::FocusLost);
                }
            }
            WindowEvent::Occluded(occluded) => {
                if let Some(host) = self.secondary_windows.get_mut(&window_id) {
                    host.surface.on_occluded(occluded);
                }
            }
            WindowEvent::KeyboardInput {
                event,
                is_synthetic: false,
                ..
            } => {
                let pressed = event.state == ElementState::Pressed;
                let key_code = match event.physical_key {
                    PhysicalKey::Code(code) => Some(code),
                    PhysicalKey::Unidentified(_) => None,
                };
                if let Some(code) = key_code {
                    if pressed {
                        if code == KeyCode::Escape && !self.pressed_keys.contains_key(&code) {
                            self.just_pressed_escape = true;
                        }
                        self.pressed_keys.insert(code, event.logical_key.clone());
                    } else {
                        self.pressed_keys.remove(&code);
                    }
                }
                self.pending_events.push(PendingWindowEvent::KeyboardInput {
                    key_code,
                    logical_key: event.logical_key,
                    pressed,
                    text: event.text.map(|t| t.to_string()),
                });
            }
            WindowEvent::ModifiersChanged(mods) => {
                self.pending_modifiers = Some(mods);
            }
            WindowEvent::CursorMoved { position, .. } => {
                let pos = Vec2::new(position.x as f32, position.y as f32);
                if let Some(host) = self.secondary_windows.get_mut(&window_id) {
                    host.state.cursor_position = Some(pos);
                }
                if self.active_viewport_window == Some(sec_id) {
                    self.pending_events
                        .push(PendingWindowEvent::CursorMoved(pos));
                }
            }
            WindowEvent::CursorLeft { .. } => {
                if let Some(host) = self.secondary_windows.get_mut(&window_id) {
                    host.state.cursor_position = None;
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let Some(bit) = MOUSE_BUTTONS.iter().position(|b| *b == button) else {
                    return;
                };
                let pressed = state == ElementState::Pressed;
                let is_active_window = self.active_viewport_window == Some(sec_id);
                let sec_cursor_pos = self
                    .secondary_windows
                    .get(&window_id)
                    .and_then(|h| h.state.cursor_position);
                let accept_press = pressed
                    && (is_active_window
                        || self.overlay.as_ref().is_some_and(|o| {
                            let pos = sec_cursor_pos.map(|p| (p.x, p.y));
                            o.viewport_contains_point(Some(sec_id), pos)
                        }));
                let accept_release = !pressed
                    && (is_active_window || (self.pressed_mouse_buttons & (1 << bit)) != 0);
                if accept_press || accept_release {
                    if accept_press && !is_active_window {
                        self.active_viewport_window = Some(sec_id);
                        if let Some(pos) = sec_cursor_pos {
                            self.pending_events
                                .push(PendingWindowEvent::CursorMoved(pos));
                        }
                    }
                    if pressed {
                        if bit == 0 && self.pressed_mouse_buttons & 1 == 0 {
                            self.just_pressed_left_mouse = true;
                        }
                        self.pressed_mouse_buttons |= 1 << bit;
                    } else {
                        self.pressed_mouse_buttons &= !(1 << bit);
                    }
                    self.pending_events
                        .push(PendingWindowEvent::MouseButton { bit, pressed });
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                if self.active_viewport_window == Some(sec_id) {
                    let (x, y) = match delta {
                        MouseScrollDelta::LineDelta(x, y) => (x, y),
                        MouseScrollDelta::PixelDelta(p) => (p.x as f32 / 16.0, p.y as f32 / 16.0),
                    };
                    self.pending_scroll += Vec2::new(x, y);
                }
            }
            WindowEvent::Ime(ime) => {
                self.pending_events.push(PendingWindowEvent::Ime(ime));
            }
            _ => {}
        }
    }
}
