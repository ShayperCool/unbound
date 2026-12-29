use std::{
    sync::{Arc, atomic::Ordering},
    time::Instant,
};
use unbound_runtime::{FrameInput, KeyEvent};
#[cfg(target_os = "linux")]
use winit::keyboard::{Key, KeyCode};
use winit::{
    event::Ime,
    event_loop::ActiveEventLoop,
    window::{CursorGrabMode, Window},
};

use crate::{host_ime, host_pen, host_pointer, input};

use super::{
    cursor::{
        accumulate_locked_raw_motion, allows_os_cursor_control, linux_x11_locked_motion,
        no_cursor_lock, resolve_pointer_position,
    },
    pacing::editor_flags_for_frame,
    state::{App, MOUSE_BUTTONS, PendingWindowEvent, WindowState},
    step::PostFrameContext,
    types::Vec2,
};

impl App {
    /// Runs one game frame and applies host window/cursor/IME/presentation changes. Returns `true`
    /// when the game or window asked to exit immediately.
    pub(super) fn drive(&mut self, event_loop: &ActiveEventLoop) -> bool {
        let just_pressed_escape = std::mem::take(&mut self.just_pressed_escape);
        let just_pressed_left_mouse = std::mem::take(&mut self.just_pressed_left_mouse);
        let scroll_events = std::mem::replace(&mut self.pending_scroll, Vec2::ZERO);

        if self.driver.stopped {
            self.pending_mouse_motion.clear();
            self.pending_events.clear();
            return true;
        }
        if let Some(limit) = self.settings.frames
            && self.driver.frames >= limit
        {
            self.pending_mouse_motion.clear();
            self.pending_events.clear();
            // Frozen on the last frame: request the screenshot once and wait for completion.
            if self.overlay.is_none()
                && self.settings.screenshot.is_some()
                && !self.settings.screenshot_requested
            {
                self.settings.screenshot_requested = true;
                let path = self.settings.screenshot.clone().unwrap();
                let saved = self.settings.saved.clone();
                self.captures
                    .request(path, move || saved.store(true, Ordering::SeqCst));
            }
            return false;
        }
        let Some(window) = self.window.clone() else {
            self.pending_mouse_motion.clear();
            self.pending_events.clear();
            return false;
        };
        let mut raw_motion_events = std::mem::take(&mut self.pending_mouse_motion);
        let mut window_events = std::mem::take(&mut self.pending_events);

        let now = Instant::now();
        let dt = self
            .driver
            .last
            .map_or(0.0, |last| (now - last).as_secs_f64());
        self.driver.last = Some(now);

        let mut set = input::KeySet::default();
        for key in self.pressed_keys.keys() {
            set.set(input::unity_key(*key));
        }
        #[cfg_attr(not(feature = "remote"), allow(unused_mut))]
        let mut mouse_buttons = self.pressed_mouse_buttons;
        for bit in 0..MOUSE_BUTTONS.len() {
            if mouse_buttons & (1 << bit) != 0 {
                set.set(input::MOUSE0 + bit as u16);
            }
        }
        self.driver.keys = set;
        #[cfg_attr(not(feature = "remote"), allow(unused_mut))]
        let mut scroll = scroll_events;

        self.driver.text.clear();
        self.driver.key_events.clear();
        #[cfg(target_os = "linux")]
        {
            let before = self.driver.key_events.len();
            crate::host_keyboard::configuration_events(&mut self.driver.key_events);
            if self.driver.key_events.len() != before {
                self.driver.dead_key_pending = false;
            }
        }
        let pointer_window = host_pointer::PointerWindow::of(&window);
        // The input method is the window's own; a remote session's viewers type elsewhere.
        // On macOS 6000.0 (tests/projects/macime), host IME composition and Carbon TIS input-source
        // selection are active. On Linux X11 6000.0 (tests/projects/linuxime), the host attaches
        // without warnings while compositionString stays empty and imeIsSelected stays false, and
        // committed XIM/compose text flows through normal text events. Wayland, other OSes, and
        // unmeasured release families keep legacy composition explicitly unsupported with a warning.
        #[cfg(feature = "remote")]
        let has_remote = self.settings.remote.is_some();
        #[cfg(not(feature = "remote"))]
        let has_remote = false;
        let mac_ime_active =
            cfg!(target_os = "macos") && self.settings.ime_supported && !has_remote;
        let linux_x11_ime_active = cfg!(target_os = "linux")
            && self.settings.ime_supported
            && !has_remote
            && pointer_window.is_x11();
        if mac_ime_active {
            host_ime::initialize();
            unbound_runtime::ime::attach(true);
            host_ime::poll_selected();
        } else if linux_x11_ime_active {
            unbound_runtime::ime::attach(true);
        } else {
            unbound_runtime::ime::attach(false);
        }
        if cfg!(target_os = "macos") && self.driver.mac_pen_measured && !has_remote {
            host_pen::ensure_monitor();
            host_pen::drain_into(pointer_window, &mut self.driver.pen_events);
        } else {
            self.driver.pen_events.clear();
        }

        // Key and mouse button changes in the order they happened: several may fall between two
        // frames (a click within a frame is a press and a release). Also capture the last
        // `CursorMoved` event in physical pixels so unclamped coordinates (such as X11 drags
        // outside the window, where `cursor_position` is `None`) and locked-cursor displacement
        // around window center are preserved.
        let mut last_cursor_moved: Option<Vec2> = None;
        for event in window_events.drain(..) {
            match event {
                PendingWindowEvent::CursorMoved(pos) => {
                    last_cursor_moved = Some(pos);
                }
                PendingWindowEvent::KeyboardInput {
                    key_code,
                    logical_key,
                    pressed,
                    text,
                } => {
                    let unity_key = key_code.map_or(0, input::unity_key);
                    let start = self.driver.text.len() as i32;
                    if pressed && let Some(text) = &text {
                        self.driver.text.push_str(text);
                    }
                    let text_length = self.driver.text.len() as i32 - start;
                    self.driver.key_events.push(KeyEvent {
                        key: i32::from(unity_key),
                        pressed: i32::from(pressed),
                        text_start: start,
                        text_length,
                    });
                    #[cfg(target_os = "linux")]
                    {
                        match key_code {
                            Some(KeyCode::ShiftLeft) => self.driver.shift_left_down = pressed,
                            Some(KeyCode::ShiftRight) => self.driver.shift_right_down = pressed,
                            _ => {}
                        }
                        if linux_x11_ime_active && pressed {
                            if matches!(logical_key, Key::Dead(_)) {
                                // A double dead-key press can commit a standalone accent with
                                // non-empty text; only leave `dead_key_pending` armed when no text
                                // was committed.
                                self.driver.dead_key_pending =
                                    text.as_deref().is_none_or(str::is_empty);
                            } else if !key_code.is_some_and(is_modifier_key)
                                && self.driver.dead_key_pending
                            {
                                self.driver.dead_key_pending = false;
                                if let Some(composed) = &text
                                    && !composed.is_empty()
                                {
                                    let shifted =
                                        self.driver.shift_left_down || self.driver.shift_right_down;
                                    if let Some(raw_ch) =
                                        crate::host_keyboard::uncomposed_char(unity_key, shifted)
                                    {
                                        let mut utf8 = [0u8; 4];
                                        let raw_str = raw_ch.encode_utf8(&mut utf8);
                                        if composed.as_str() != raw_str {
                                            let raw_start = self.driver.text.len() as i32;
                                            self.driver.text.push_str(raw_str);
                                            let raw_len = self.driver.text.len() as i32 - raw_start;
                                            self.driver.key_events.push(KeyEvent {
                                                key: KeyEvent::LEGACY_INPUT_OVERRIDE_KEY,
                                                pressed: 1,
                                                text_start: raw_start,
                                                text_length: raw_len,
                                            });
                                        }
                                    }
                                }
                            }
                        }
                    }
                    #[cfg(not(target_os = "linux"))]
                    let _ = logical_key;
                }
                PendingWindowEvent::MouseButton { bit, pressed } => {
                    let start = self.driver.text.len() as i32;
                    self.driver.key_events.push(KeyEvent {
                        key: i32::from(input::MOUSE0 + bit as u16),
                        pressed: i32::from(pressed),
                        text_start: start,
                        text_length: 0,
                    });
                }
                // Text the input method commits joins the frame's text (`Input.inputString`) and
                // comes as a text-only key event; the composition and whether it is enabled go to
                // `Input.compositionString` and `Input.imeIsSelected`.
                PendingWindowEvent::Ime(input) => {
                    use unbound_runtime::ime::{self, ImeEvent};
                    if linux_x11_ime_active {
                        // On Linux X11 6000.0 (tests/projects/linuxime), Input.compositionString
                        // stays empty and Input.imeIsSelected stays false; committed text from
                        // XIM/compose still reaches Input.inputString, IMGUI, UI Toolkit, and
                        // Input System.
                        if let Ime::Commit(value) = &input
                            && !value.is_empty()
                        {
                            #[cfg(target_os = "linux")]
                            {
                                self.driver.dead_key_pending = false;
                            }
                            let start = self.driver.text.len() as i32;
                            self.driver.text.push_str(value);
                            let text_length = self.driver.text.len() as i32 - start;
                            self.driver.key_events.push(KeyEvent {
                                key: 0,
                                pressed: 1,
                                text_start: start,
                                text_length,
                            });
                        }
                        continue;
                    }
                    let is_preedit = matches!(input, Ime::Preedit(..));
                    let is_commit = matches!(input, Ime::Commit(..));
                    let event = match &input {
                        Ime::Preedit(value, cursor) => ImeEvent::Preedit {
                            value,
                            cursor: *cursor,
                        },
                        Ime::Commit(value) => ImeEvent::Commit(value),
                        Ime::Enabled => ImeEvent::Enabled,
                        Ime::Disabled => ImeEvent::Disabled,
                    };
                    // On macOS, Carbon TIS (`host_ime`) drives `Input.imeIsSelected` independently
                    // of winit's `Ime::Enabled` / `Ime::Disabled` composition lifecycle.
                    let (added, composition_changed) =
                        ime::event_with_selection(event, &mut self.driver.text, !mac_ime_active);
                    // Composition changes emit a zero-character KeyDown event (matching Unity
                    // 6000.0.71f1 on macOS) so IMGUI and UI Toolkit text fields update their
                    // selection and composition preview.
                    if mac_ime_active && is_preedit && composition_changed {
                        let start = self.driver.text.len() as i32;
                        self.driver.key_events.push(KeyEvent {
                            key: KeyEvent::IME_COMPOSITION_KEY,
                            pressed: 1,
                            text_start: start,
                            text_length: 0,
                        });
                    }
                    // Committed text also comes as a text-only key event so IMGUI/uGUI/UI Toolkit
                    // text fields and the Input System receive it. On macOS 6000.0,
                    // NSTextInputClient insertText commits do not populate legacy Input.inputString
                    // (measured in tests/projects/macime).
                    if !added.is_empty() {
                        self.driver.key_events.push(KeyEvent {
                            key: if mac_ime_active {
                                KeyEvent::IME_COMMIT_KEY
                            } else {
                                0
                            },
                            pressed: 1,
                            text_start: added.start as i32,
                            text_length: added.len() as i32,
                        });
                    }
                    if mac_ime_active && is_commit {
                        host_ime::finish_external_commit(host_ime::ImeWindow::of(&window));
                    }
                }
                PendingWindowEvent::FocusLost => {
                    #[cfg(target_os = "linux")]
                    {
                        self.driver.dead_key_pending = false;
                        self.driver.shift_left_down = false;
                        self.driver.shift_right_down = false;
                    }
                }
            }
        }
        self.pending_events = window_events;

        // Resolve the active pointer/lock OS window (preferring a currently locked window, else
        // the window hosting the active viewport) so macOS pointer queries, X11 locked-cursor
        // recentering, and locked raw-motion suppression target popped-out Game/Scene windows.
        let active_pointer_winit = self
            .cursor_lock_window
            .or(self.active_viewport_window)
            .and_then(|id| self.secondary_id_to_winit.get(&id).copied())
            .filter(|wid| self.secondary_windows.contains_key(wid));
        let (active_pointer_win, active_pointer_state): (Arc<Window>, &WindowState) =
            if let Some(wid) = active_pointer_winit {
                let host = self.secondary_windows.get(&wid).expect("checked above");
                (host.window.clone(), &host.state)
            } else {
                (window.clone(), &self.window_state)
            };
        let active_pointer_window = host_pointer::PointerWindow::of(&active_pointer_win);

        // On measured macOS families (6000.0), query AppKit directly every frame so the pointer
        // tracks in-window, outside-window, post-warp (CGWarpMouseCursorPosition does not emit
        // NSEvents), and locked-cursor warps accurately (matches the macOS Unity 6000.0.71f1
        // Editor, tests/projects/initialpointer and tests/projects/inputplatform macos_warp.py).
        // Elsewhere, winit supplies the pointer while it is over the window, measured Linux X11
        // also accepts unclamped `CursorMoved` events delivered during X11 drags outside the
        // window, and AppKit supplies the unlocked pointer outside the window on unmeasured macOS.
        let no_cursor_lock = no_cursor_lock();
        let linux_x11_measured = cfg!(target_os = "linux")
            && self.driver.linux_warp_measured
            && active_pointer_window.is_x11();
        let cursor_locked = active_pointer_state.grab_mode == CursorGrabMode::Locked
            && allows_os_cursor_control(active_pointer_state.focused, no_cursor_lock);
        let host_position = if self.driver.mac_warp_measured {
            host_pointer::position(active_pointer_window)
        } else {
            None
        };
        #[cfg_attr(not(feature = "remote"), allow(unused_mut))]
        let (resolved_mouse, mut pointer_known) = resolve_pointer_position(
            host_position,
            active_pointer_state.physical_cursor_position(),
            last_cursor_moved,
            linux_x11_measured,
            cursor_locked,
            || host_pointer::position(active_pointer_window),
        );
        if let Some(pos) = resolved_mouse {
            self.driver.mouse = pos;
        }

        // The remote viewers' input joins the window's.
        #[cfg_attr(not(feature = "remote"), allow(unused_mut))]
        let mut watched = false;
        #[cfg(feature = "remote")]
        if let Some(session) = &self.settings.remote {
            watched = session.watching();
            let events = session.take_input();
            self.driver.remote.update(events);
            let size = Vec2::new(
                self.window_state.physical_width() as f32,
                self.window_state.physical_height() as f32,
            );
            if let Some(pointer) = self.driver.remote.pointer
                && (self.driver.remote.active || self.driver.remote.buttons != 0)
            {
                self.driver.mouse = pointer * size;
                pointer_known = true;
            }
            mouse_buttons |= self.driver.remote.buttons;
            for bit in 0..5 {
                if self.driver.remote.buttons & (1 << bit) != 0 {
                    self.driver.keys.set(input::MOUSE0 + bit as u16);
                }
            }
            for code in 0..512u16 {
                if self.driver.remote.keys.contains(code) {
                    self.driver.keys.set(code);
                }
            }
            scroll += self.driver.remote.scroll;
            let events = std::mem::take(&mut self.driver.remote.key_events);
            for (key, pressed, text) in &events {
                let start = self.driver.text.len() as i32;
                if let Some(c) = text {
                    self.driver.text.push(*c);
                }
                let text_length = self.driver.text.len() as i32 - start;
                self.driver.key_events.push(KeyEvent {
                    key: i32::from(*key),
                    pressed: i32::from(*pressed),
                    text_start: start,
                    text_length,
                });
            }
            self.driver.remote.key_events = events;
        }

        let motion_seq = host_pointer::native_mouse_motion_count();
        let saw_native_motion = motion_seq != self.driver.locked_warp_motion_seq;
        self.driver.locked_warp_motion_seq = motion_seq;
        let mut raw_motion = accumulate_locked_raw_motion(
            raw_motion_events.drain(..),
            saw_native_motion,
            cursor_locked,
            &mut self.driver.pending_locked_warp_jump,
        );
        self.pending_mouse_motion = raw_motion_events;
        let linux_x11_locked_active = linux_x11_measured && cursor_locked;
        if linux_x11_locked_active {
            let size = (
                active_pointer_state.physical_width(),
                active_pointer_state.physical_height(),
            );
            let (cx, cy) = host_pointer::x11_locked_center(size.0, size.1);
            let center = Vec2::new(cx as f32, cy as f32);
            let resized_while_locked = self.driver.linux_locked_engaged
                && self
                    .driver
                    .linux_locked_size
                    .is_some_and(|prev| prev != size);
            if resized_while_locked {
                if let Some((ax, ay)) =
                    host_pointer::x11_recenter(active_pointer_window, size.0, size.1)
                {
                    self.driver.linux_locked_anchor = Some(Vec2::new(ax as f32, ay as f32));
                }
                self.driver.linux_locked_size = Some(size);
                raw_motion = Vec2::ZERO;
            } else {
                let anchor = self.driver.linux_locked_anchor.unwrap_or(center);
                // Under X11 `XGrabPointer` + root `XI_RawMotion`, X.Org delivers duplicate
                // `XI_RawMotion` events (doubling `DeviceEvent::MouseMotion`). Measure locked
                // motion from `CursorMoved` displacement around the landed re-center anchor before
                // re-centering (matches the Linux X11 Unity 6000.0.71f1 Editor,
                // `tests/projects/inputplatform` `linux_warp.py`).
                let cursor_pos = last_cursor_moved.map(|fallback| {
                    active_pointer_state
                        .physical_cursor_position()
                        .unwrap_or(fallback)
                });
                let physical_motion = linux_x11_locked_motion(cursor_pos, anchor);
                raw_motion = physical_motion;
                if physical_motion != Vec2::ZERO {
                    self.driver.linux_locked_engaged = true;
                    self.driver.linux_locked_size = Some(size);
                    if let Some((ax, ay)) =
                        host_pointer::x11_recenter(active_pointer_window, size.0, size.1)
                    {
                        self.driver.linux_locked_anchor = Some(Vec2::new(ax as f32, ay as f32));
                    }
                }
            }
            if let Some(warp_delta) = self.driver.pending_linux_locked_warp_delta.take() {
                raw_motion += warp_delta;
                self.driver.linux_locked_engaged = true;
                self.driver.linux_locked_size = Some(size);
            }
            if self.driver.linux_locked_engaged {
                self.driver.mouse = center;
            }
        } else if !cursor_locked {
            self.driver.linux_locked_engaged = false;
            self.driver.linux_locked_anchor = None;
            self.driver.linux_locked_size = None;
            self.driver.pending_linux_locked_warp_delta = None;
        }

        let applied_warp = self.driver.applied_warp.take();
        let mut screen_width = self.window_state.physical_width() as i32;
        let mut screen_height = self.window_state.physical_height() as i32;
        let mut eff_mouse_x = self.driver.mouse.x;
        let mut eff_mouse_y = self.driver.mouse.y;
        let mut eff_scroll_x = scroll.x;
        let mut eff_scroll_y = scroll.y;
        let mut eff_mouse_buttons = mouse_buttons;
        let mut eff_keys_ptr = self.driver.keys.0.as_ptr();
        let mut eff_text_ptr = self.driver.text.as_ptr();
        let mut eff_text_len = self.driver.text.len() as i32;
        let mut eff_key_events_ptr = self.driver.key_events.as_ptr();
        let mut eff_key_event_count = self.driver.key_events.len() as i32;

        let mut pass_pointer_for_overlay = true;
        let mut scene_view_input_for_overlay = false;
        let mut overlay_vsync: Option<bool> = None;
        let any_window_cursor_locked = self.window_state.grab_mode == CursorGrabMode::Locked
            || self
                .secondary_windows
                .values()
                .any(|h| h.state.grab_mode == CursorGrabMode::Locked);
        let overlay_cursor_locked = any_window_cursor_locked && !self.driver.cursor_released;

        if let Some(overlay) = self.overlay.as_mut() {
            let routing = overlay.viewport_routing(&window);
            self.active_viewport_window = routing.viewport_window;
            overlay_vsync = routing.vsync_override;
            scene_view_input_for_overlay = routing.scene_view_input && !overlay_cursor_locked;
            if routing.quit_requested {
                self.driver.quit_requested = true;
            }
            if routing.viewport_size_px.0 >= 64 && routing.viewport_size_px.1 >= 64 {
                screen_width = routing.viewport_size_px.0 as i32;
                screen_height = routing.viewport_size_px.1 as i32;
            }
            let active_mouse = if let Some(sec_id) = routing.viewport_window
                && let Some(&winit_id) = self.secondary_id_to_winit.get(&sec_id)
                && let Some(host) = self.secondary_windows.get(&winit_id)
            {
                if active_pointer_winit == Some(winit_id) {
                    self.driver.mouse
                } else {
                    host.state.cursor_position.unwrap_or(self.driver.mouse)
                }
            } else {
                self.driver.mouse
            };
            pass_pointer_for_overlay = routing.pass_pointer_to_engine || overlay_cursor_locked;
            if pass_pointer_for_overlay {
                if let Some([vx, vy, vw, vh]) = routing.viewport_rect_px {
                    let sx = screen_width.max(1) as f32 / vw.max(1.0);
                    let sy = screen_height.max(1) as f32 / vh.max(1.0);
                    eff_mouse_x =
                        ((active_mouse.x - vx) * sx).clamp(0.0, screen_width.max(1) as f32);
                    eff_mouse_y =
                        ((active_mouse.y - vy) * sy).clamp(0.0, screen_height.max(1) as f32);
                }
            } else {
                eff_mouse_buttons = 0;
                raw_motion = Vec2::ZERO;
                for bit in 0..MOUSE_BUTTONS.len() {
                    let code = input::MOUSE0 + bit as u16;
                    self.driver.keys.0[(code >> 3) as usize] &= !(1u8 << (code & 7));
                }
                self.driver.key_events.retain(|ev| {
                    ev.key < i32::from(input::MOUSE0) || ev.key >= i32::from(input::MOUSE0) + 5
                });
                eff_key_events_ptr = self.driver.key_events.as_ptr();
                eff_key_event_count = self.driver.key_events.len() as i32;
            }
            if !routing.pass_scroll_to_engine && !overlay_cursor_locked {
                eff_scroll_x = 0.0;
                eff_scroll_y = 0.0;
            }
            if !routing.pass_keyboard_to_engine {
                eff_text_ptr = std::ptr::null();
                eff_text_len = 0;
                if !pass_pointer_for_overlay {
                    eff_keys_ptr = self.empty_keys.0.as_ptr();
                    eff_key_events_ptr = std::ptr::null();
                    eff_key_event_count = 0;
                } else {
                    self.mouse_only_keys = input::KeySet::default();
                    for bit in 0..MOUSE_BUTTONS.len() {
                        if eff_mouse_buttons & (1 << bit) != 0 {
                            self.mouse_only_keys.set(input::MOUSE0 + bit as u16);
                        }
                    }
                    eff_keys_ptr = self.mouse_only_keys.0.as_ptr();
                    self.driver.key_events.retain(|ev| {
                        ev.key >= i32::from(input::MOUSE0) && ev.key < i32::from(input::MOUSE0) + 5
                    });
                    eff_key_events_ptr = self.driver.key_events.as_ptr();
                    eff_key_event_count = self.driver.key_events.len() as i32;
                }
            }
        }

        let (eff_pen_ptr, eff_pen_count) = if pass_pointer_for_overlay {
            (
                self.driver.pen_events.as_ptr(),
                self.driver.pen_events.len() as i32,
            )
        } else {
            (std::ptr::null(), 0)
        };

        let input = FrameInput {
            real_delta_time: dt,
            screen_width,
            screen_height,
            mouse_x: eff_mouse_x,
            mouse_y: eff_mouse_y,
            scroll_x: eff_scroll_x,
            scroll_y: eff_scroll_y,
            mouse_buttons: eff_mouse_buttons,
            // A game played from a browser has the focus there; in multi-window Editor mode, any
            // focused Editor OS window keeps the session focused.
            focused: i32::from(
                self.window_state.focused
                    || self.secondary_windows.values().any(|h| h.state.focused)
                    || watched,
            ),
            keys: eff_keys_ptr,
            text: eff_text_ptr,
            text_length: eff_text_len,
            quit_requested: i32::from(self.driver.quit_requested),
            key_events: eff_key_events_ptr,
            key_event_count: eff_key_event_count,
            // Desktop windowed host paces frames after swapchain presentation in `App::step`
            // so `last_main_thread_ms` excludes sleep and present latency does not stack on top
            // of a pre-present sleep.
            paced: 0,
            raw_motion_x: raw_motion.x,
            raw_motion_y: raw_motion.y,
            raw_motion: if linux_x11_locked_active {
                FrameInput::RAW_MOTION_LINUX_X11_LOCKED
            } else {
                1
            },
            display_version: unbound_runtime::display::version(),
            ime_version: unbound_runtime::ime::version(),
            pointer_known: i32::from(pointer_known),
            warp_applied: i32::from(applied_warp.is_some()),
            warp_x: applied_warp.map_or(0.0, |p| p.x),
            warp_y: applied_warp.map_or(0.0, |p| p.y),
            pen_events: eff_pen_ptr,
            pen_event_count: eff_pen_count,
            editor_flags: editor_flags_for_frame(scene_view_input_for_overlay, overlay_vsync),
            fixed_step: 0.0,
        };
        self.last_overlay_vsync = overlay_vsync;
        let frame_start = Instant::now();
        let keep_going = self.driver.inner.frame(&input);
        self.settings.last_main_thread_ms = frame_start.elapsed().as_secs_f32() * 1000.0;
        if keep_going && self.driver.mac_pen_measured {
            host_pen::schedule_appkit_drain(pointer_window);
        }

        self.apply_post_frame_requests(
            event_loop,
            &window,
            PostFrameContext {
                overlay_vsync,
                just_pressed_escape,
                just_pressed_left_mouse,
                pass_pointer_for_overlay,
                no_cursor_lock,
                has_remote,
                mac_ime_active,
                #[cfg(target_os = "linux")]
                linux_x11_ime_active,
            },
        );
        !keep_going || self.driver.quit_requested
    }
}

#[cfg(target_os = "linux")]
fn is_modifier_key(key: KeyCode) -> bool {
    matches!(
        key,
        KeyCode::ShiftLeft
            | KeyCode::ShiftRight
            | KeyCode::ControlLeft
            | KeyCode::ControlRight
            | KeyCode::AltLeft
            | KeyCode::AltRight
            | KeyCode::SuperLeft
            | KeyCode::SuperRight
            | KeyCode::CapsLock
            | KeyCode::NumLock
    )
}
