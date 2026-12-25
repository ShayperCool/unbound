use std::{sync::Arc, time::Instant};
use winit::{
    application::ApplicationHandler,
    dpi::{LogicalSize, PhysicalSize},
    event::{DeviceEvent, DeviceId, ElementState, MouseScrollDelta, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow},
    keyboard::{Key, KeyCode, ModifiersKeyState, NamedKey, PhysicalKey},
    window::{Window, WindowId},
};

use crate::render;

use super::{
    cursor::release_window_cursor,
    pacing::{choose_event_loop_control_flow, desired_present_mode, should_defer_step_for_pacer},
    state::{App, MOUSE_BUTTONS, PendingWindowEvent, WindowState},
    types::Vec2,
};

/// Typical X11 window-manager decoration margins in logical pixels (e.g. GNOME/Mutter titlebar is
/// ~37px, KDE Breeze ~36-44px). When a requested non-overlay player window fits inside
/// `_NET_WORKAREA` without decorations, yet adding decorations would overflow the work area,
/// X11/XWayland window managers clamp the resizable client area down (e.g. `540x960` -> `540x923`
/// on a `1920x1080` GNOME desktop whose work area is `1920x960`). Dropping server-side decorations
/// preserves the exact requested client pixel dimensions inside the visible work area.
#[cfg(any(target_os = "linux", test))]
const X11_DECORATION_HEIGHT_RESERVE_LOGICAL: f64 = 48.0;
#[cfg(any(target_os = "linux", test))]
const X11_DECORATION_WIDTH_RESERVE_LOGICAL: f64 = 16.0;

#[cfg(any(target_os = "linux", test))]
pub(super) fn x11_window_needs_borderless(
    requested_width: u32,
    requested_height: u32,
    work_area: [i32; 4],
    scale_factor: f64,
) -> bool {
    let work_w = work_area[2].max(0) as u32;
    let work_h = work_area[3].max(0) as u32;
    if work_w == 0 || work_h == 0 {
        return false;
    }
    let scale = if scale_factor.is_finite() && scale_factor > 0.0 {
        scale_factor
    } else {
        1.0
    };
    let width_reserve = (X11_DECORATION_WIDTH_RESERVE_LOGICAL * scale).ceil() as u32;
    let height_reserve = (X11_DECORATION_HEIGHT_RESERVE_LOGICAL * scale).ceil() as u32;
    let fits_undecorated = requested_width <= work_w && requested_height <= work_h;
    let overflows_decorated = requested_width.saturating_add(width_reserve) > work_w
        || requested_height.saturating_add(height_reserve) > work_h;
    fits_undecorated && overflows_decorated
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.exiting || self.window.is_some() {
            return;
        }
        // Unity's screen sizes are pixels (`Screen.width`, `Screen.SetResolution`), so is the
        // size the run asks for: on a display that scales its windows (a HiDPI Mac, 2x) the
        // window has that many pixels, not that many points.
        let requested_width = self.settings.width.max(1);
        let requested_height = self.settings.height.max(1);
        // The OpenGL backend's window surfaces take its EGL config's visual, 32-bit with alpha:
        // winit makes a window of that visual when it may be transparent (the present writes
        // opaque alpha).
        let transparent =
            render::device::backends(unbound_runtime::graphics_device::get()) == wgpu::Backends::GL;
        // Any size the run asks for (`--size`, `Screen.SetResolution`): keep the minimum size
        // constraint at 1x1 so X11 size hints never clamp small windows up.
        let mut attrs = Window::default_attributes()
            .with_title(self.settings.title.as_str())
            .with_inner_size(PhysicalSize::new(requested_width, requested_height))
            .with_min_inner_size(LogicalSize::new(1.0, 1.0))
            .with_resizable(self.settings.resizable)
            .with_transparent(transparent);
        if let Some((iw, ih, rgba)) = self.settings.window_icon.as_ref()
            && let Ok(icon) = winit::window::Icon::from_rgba(rgba.clone(), *iw, *ih)
        {
            attrs = attrs.with_window_icon(Some(icon));
        }
        if let Some(fs_mode) = self.settings.fullscreen_mode {
            match fs_mode {
                0 | 1 => {
                    attrs =
                        attrs.with_fullscreen(Some(winit::window::Fullscreen::Borderless(None)));
                }
                2 => {
                    attrs = attrs.with_maximized(true);
                }
                _ => {}
            }
        }
        #[cfg(target_os = "linux")]
        if self.overlay.is_none()
            && crate::host_ime::is_x11_session()
            && let Ok(display) =
                crate::host_display::snapshot(None, crate::host_display::WindowView::default())
        {
            let scale = event_loop
                .primary_monitor()
                .or_else(|| event_loop.available_monitors().next())
                .map(|m| m.scale_factor())
                .unwrap_or(1.0);
            if x11_window_needs_borderless(
                requested_width,
                requested_height,
                display.work_area,
                scale,
            ) {
                attrs = attrs.with_decorations(false);
            }
        }
        let window = match event_loop.create_window(attrs) {
            Ok(window) => Arc::new(window),
            Err(error) => {
                self.error = Some(anyhow::anyhow!("creating window: {error}"));
                self.exit_app(event_loop);
                return;
            }
        };
        let size = window.inner_size();
        let width = if size.width > 0 {
            size.width
        } else {
            requested_width
        };
        let height = if size.height > 0 {
            size.height
        } else {
            requested_height
        };
        self.window_state = WindowState::new(width, height, window.scale_factor());
        let overlay_initial_vsync = self
            .overlay
            .as_ref()
            .and_then(|o| o.initial_vsync_override());
        let initial_present_mode = desired_present_mode(
            overlay_initial_vsync,
            unbound_runtime::presentation::vsync(),
            render::PresentMode::AutoVsync,
        );
        self.window_state.present_mode = initial_present_mode;
        match render::Presenter::new(
            window.clone(),
            &self.resources,
            self.captures.clone(),
            (width, height),
            initial_present_mode,
        ) {
            Ok(presenter) => {
                if let Some(overlay) = self.overlay.as_mut() {
                    overlay.init(
                        &window,
                        presenter.device(),
                        presenter.queue(),
                        presenter.overlay_format(),
                    );
                }
                self.presenter = Some(presenter);
                self.window = Some(window);
                self.sync_overlay_monitors(event_loop);
                self.process_overlay_window_commands(event_loop);
            }
            Err(error) => {
                self.error = Some(error);
                self.exit_app(event_loop);
            }
        }
    }

    fn window_event(
        &mut self,
        _event_loop: &ActiveEventLoop,
        window_id: WindowId,
        event: WindowEvent,
    ) {
        if self.exiting {
            return;
        }
        self.last_activity_at = Instant::now();
        let Some(window) = self.window.clone() else {
            return;
        };
        if window.id() != window_id {
            self.handle_secondary_window_event(window_id, event);
            return;
        }
        if let Some(overlay) = self.overlay.as_mut() {
            let _ = overlay.on_window_event(&window, &event);
        }
        match event {
            WindowEvent::CloseRequested => {
                let allow_close = self
                    .overlay
                    .as_mut()
                    .map_or(true, |o| o.on_main_close_requested());
                if allow_close {
                    self.driver.quit_requested = true;
                }
            }
            WindowEvent::Moved(_) => {
                self.display_dirty = true;
            }
            WindowEvent::Resized(size) => {
                self.window_state.physical_width = size.width;
                self.window_state.physical_height = size.height;
                self.display_dirty = true;
                if let Some(presenter) = self.presenter.as_mut() {
                    presenter.resize(size.width, size.height);
                }
                if let Some(overlay) = self.overlay.as_mut() {
                    overlay.on_resize(size.width, size.height);
                }
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                if scale_factor.is_finite() && scale_factor > 0.0 {
                    self.window_state.base_scale_factor = scale_factor;
                }
                self.display_dirty = true;
            }
            WindowEvent::Focused(focused) => {
                self.window_state.focused = focused;
                if !focused {
                    let released = release_window_cursor(&window, &mut self.window_state);
                    let main_wants_lock_or_hide = self.cursor_lock_window.is_none()
                        && self
                            .driver
                            .cursor
                            .as_ref()
                            .is_some_and(|c| c.lock != 0 || !c.visible);
                    if released || main_wants_lock_or_hide {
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
                if let Some(presenter) = self.presenter.as_mut() {
                    presenter.on_occluded(occluded);
                }
            }
            WindowEvent::RedrawRequested => {
                if let Some(presenter) = self.presenter.as_mut() {
                    presenter.request_redraw();
                }
            }
            WindowEvent::KeyboardInput {
                event,
                // Ignore platform-specific synthetic key events on focus changes; focus-loss
                // releases are synthesized consistently from `pressed_keys` above.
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
                self.window_state.cursor_position = Some(pos);
                if self.active_viewport_window.is_none() {
                    self.pending_events
                        .push(PendingWindowEvent::CursorMoved(pos));
                }
            }
            WindowEvent::CursorLeft { .. } => {
                self.window_state.cursor_position = None;
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let Some(bit) = MOUSE_BUTTONS.iter().position(|b| *b == button) else {
                    return;
                };
                let pressed = state == ElementState::Pressed;
                let is_active_window = self.active_viewport_window.is_none();
                let accept_press = pressed
                    && (is_active_window
                        || self.overlay.as_ref().is_some_and(|o| {
                            let pos = self.window_state.cursor_position.map(|p| (p.x, p.y));
                            o.viewport_contains_point(None, pos)
                        }));
                let accept_release = !pressed
                    && (is_active_window || (self.pressed_mouse_buttons & (1 << bit)) != 0);
                if accept_press || accept_release {
                    if accept_press && !is_active_window {
                        self.active_viewport_window = None;
                        if let Some(pos) = self.window_state.cursor_position {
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
                if self.active_viewport_window.is_none() {
                    let (x, y) = match delta {
                        MouseScrollDelta::LineDelta(x, y) => (x, y),
                        // Unity reports wheel notches; a notch is ~16 pixels of smooth scrolling.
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

    fn device_event(
        &mut self,
        _event_loop: &ActiveEventLoop,
        _device_id: DeviceId,
        event: DeviceEvent,
    ) {
        if self.exiting {
            return;
        }
        if let DeviceEvent::MouseMotion { delta: (x, y) } = event {
            self.last_activity_at = Instant::now();
            self.pending_mouse_motion
                .push(Vec2::new(x as f32, y as f32));
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if self.exiting || self.window.is_none() {
            return;
        }
        let minimized = self.all_windows_minimized();
        let waiting_for_captures = self
            .settings
            .frames
            .is_some_and(|limit| self.driver.frames >= limit);
        let now = Instant::now();
        if let Some(deadline) = should_defer_step_for_pacer(
            self.frame_pacer.pending_deadline(now),
            self.display_dirty,
            self.driver.quit_requested,
            minimized,
            waiting_for_captures,
        ) {
            event_loop.set_control_flow(ControlFlow::WaitUntil(deadline));
            return;
        }
        let _ = self.frame_pacer.take_ready(now);
        self.step(event_loop);
        if self.exiting {
            return;
        }
        let minimized = self.all_windows_minimized();
        let waiting_for_captures = self
            .settings
            .frames
            .is_some_and(|limit| self.driver.frames >= limit);
        let after_step = Instant::now();
        let editor_idle = self.check_editor_idle(after_step);
        if editor_idle {
            self.frame_pacer.reset();
        }
        let pacer_deadline = self.frame_pacer.pending_deadline(after_step);
        event_loop.set_control_flow(choose_event_loop_control_flow(
            after_step,
            waiting_for_captures,
            minimized,
            editor_idle,
            pacer_deadline,
        ));
    }

    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        self.exiting = true;
        self.driver.stop();
        self.release_window_resources();
    }
}

impl App {
    /// Reconciles `WindowEvent::ModifiersChanged` against `pressed_keys`, synthesizing key
    /// press/release events for modifier transitions the OS consumed without delivering a key
    /// event (e.g. macOS shortcut chords or focus return with a modifier already held).
    pub(super) fn reconcile_pending_modifiers(&mut self) {
        let Some(mods) = self.pending_modifiers.take() else {
            return;
        };
        let state = mods.state();
        for (key_codes, logical_key, group_pressed) in [
            (
                [
                    (KeyCode::SuperLeft, mods.lsuper_state()),
                    (KeyCode::SuperRight, mods.rsuper_state()),
                ],
                Key::Named(NamedKey::Super),
                state.super_key(),
            ),
            (
                [
                    (KeyCode::ControlLeft, mods.lcontrol_state()),
                    (KeyCode::ControlRight, mods.rcontrol_state()),
                ],
                Key::Named(NamedKey::Control),
                state.control_key(),
            ),
            (
                [
                    (KeyCode::AltLeft, mods.lalt_state()),
                    (KeyCode::AltRight, mods.ralt_state()),
                ],
                Key::Named(NamedKey::Alt),
                state.alt_key(),
            ),
            (
                [
                    (KeyCode::ShiftLeft, mods.lshift_state()),
                    (KeyCode::ShiftRight, mods.rshift_state()),
                ],
                Key::Named(NamedKey::Shift),
                state.shift_key(),
            ),
        ] {
            let any_group_keycode_pressed = key_codes
                .iter()
                .any(|(_, s)| *s == ModifiersKeyState::Pressed);
            for (key_code, key_state) in key_codes {
                let recorded = self.pressed_keys.contains_key(&key_code);
                let known_released = !group_pressed
                    || (key_state == ModifiersKeyState::Unknown && any_group_keycode_pressed);
                if key_state == ModifiersKeyState::Pressed && !recorded {
                    self.pressed_keys.insert(key_code, logical_key.clone());
                    self.pending_events.push(PendingWindowEvent::KeyboardInput {
                        key_code: Some(key_code),
                        logical_key: logical_key.clone(),
                        pressed: true,
                        text: None,
                    });
                } else if recorded && known_released {
                    let Some(removed_logical) = self.pressed_keys.remove(&key_code) else {
                        continue;
                    };
                    self.pending_events.push(PendingWindowEvent::KeyboardInput {
                        key_code: Some(key_code),
                        logical_key: removed_logical,
                        pressed: false,
                        text: None,
                    });
                }
            }
        }
    }
}
