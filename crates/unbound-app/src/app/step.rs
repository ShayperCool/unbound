use std::{
    sync::{Arc, atomic::Ordering},
    time::Instant,
};
use winit::{
    dpi::{LogicalPosition, PhysicalSize},
    event_loop::ActiveEventLoop,
    window::{CursorGrabMode, Window},
};

use crate::{host_ime, host_pointer};

use super::{
    cursor::{
        WarpAction, allows_os_cursor_control, apply_cursor, cursor_released_after_apply,
        effective_cursor_visible, effective_grab_mode, release_window_cursor, set_cursor_visible,
        set_grab_mode, warp_cursor,
    },
    pacing::{
        desired_present_mode, effective_vsync_count, post_present_frame_period,
        resolve_hardware_vsync_pacing, should_run_post_present_pacer,
    },
    state::{App, WindowState},
    types::Vec2,
};

pub(super) struct PostFrameContext {
    pub(super) overlay_vsync: Option<bool>,
    pub(super) just_pressed_escape: bool,
    pub(super) just_pressed_left_mouse: bool,
    pub(super) pass_pointer_for_overlay: bool,
    pub(super) no_cursor_lock: bool,
    pub(super) has_remote: bool,
    pub(super) mac_ime_active: bool,
    #[cfg(target_os = "linux")]
    pub(super) linux_x11_ime_active: bool,
}

impl App {
    pub(super) fn step(&mut self, event_loop: &ActiveEventLoop) {
        let step_start = Instant::now();
        self.reconcile_pending_modifiers();
        if self.display_dirty {
            self.sync_overlay_monitors(event_loop);
        }
        self.publish_display(event_loop);
        self.process_overlay_window_commands(event_loop);
        let should_exit = self.drive(event_loop);
        let minimized =
            self.window_state.physical_width == 0 || self.window_state.physical_height == 0;
        let frozen = self
            .settings
            .frames
            .is_some_and(|limit| self.driver.frames >= limit);
        let mut presented_with_hardware_vsync = false;
        if let (Some(presenter), Some(window)) = (self.presenter.as_mut(), self.window.as_ref()) {
            if let Some(overlay) = self.overlay.as_mut() {
                let capture_path = if frozen
                    && self.settings.screenshot.is_some()
                    && !self.overlay_screenshot_saved
                {
                    self.driver.backend.flush();
                    self.settings.screenshot.as_deref()
                } else {
                    None
                };
                let cursor_locked = (self.window_state.grab_mode == CursorGrabMode::Locked
                    || self
                        .secondary_windows
                        .values()
                        .any(|h| h.state.grab_mode == CursorGrabMode::Locked))
                    && !self.driver.cursor_released;
                let pres_start =
                    unbound_runtime::stage_profile::is_first_frame_pending().then(Instant::now);
                let presented = presenter.present_with_overlay(
                    window,
                    minimized,
                    overlay.as_mut(),
                    capture_path,
                    self.settings.last_main_thread_ms,
                    cursor_locked,
                );
                if self.notify_hub_on_present && presented && self.error.is_none() {
                    self.notify_hub_on_present = false;
                    unbound_project::launcher::report_ready();
                }
                presented_with_hardware_vsync = presented && presenter.is_hardware_vsync_active();
                if let Some(start) = pres_start {
                    unbound_runtime::stage_profile::emit_first_frame_present(
                        start.elapsed().as_secs_f64() * 1000.0,
                    );
                } else {
                    unbound_runtime::stage_profile::maybe_emit_burst();
                }
                if capture_path.is_some() {
                    self.overlay_screenshot_saved = true;
                    self.settings.saved.store(true, Ordering::SeqCst);
                }
            } else if frozen
                && (self.settings.screenshot_requested
                    || self.settings.pending.load(Ordering::SeqCst) > 0)
            {
                presenter.poll_captures();
            } else {
                let pres_start =
                    unbound_runtime::stage_profile::is_first_frame_pending().then(Instant::now);
                let outcome = presenter.present(window, minimized);
                presented_with_hardware_vsync = resolve_hardware_vsync_pacing(
                    outcome,
                    presenter.is_hardware_vsync_active(),
                    &mut self.consecutive_stale_skips,
                );
                if let Some(start) = pres_start {
                    unbound_runtime::stage_profile::emit_first_frame_present(
                        start.elapsed().as_secs_f64() * 1000.0,
                    );
                } else {
                    unbound_runtime::stage_profile::maybe_emit_burst();
                }
            }
        }
        // Apply any secondary OS window open/close/title commands emitted during the main pass
        // before presenting secondary windows so newly popped-out windows render immediately.
        self.process_overlay_window_commands(event_loop);
        if !self.secondary_windows.is_empty() && self.presenter.is_some() && self.overlay.is_some()
        {
            let cursor_locked = (self.window_state.grab_mode == CursorGrabMode::Locked
                || self
                    .secondary_windows
                    .values()
                    .any(|h| h.state.grab_mode == CursorGrabMode::Locked))
                && !self.driver.cursor_released;
            let main_present_mode = self.window_state.present_mode;
            let main_thread_ms = self.settings.last_main_thread_ms;
            self.secondary_winit_ids_scratch.clear();
            self.secondary_winit_ids_scratch
                .extend(self.secondary_windows.keys().copied());
            self.secondary_winit_ids_scratch
                .sort_by_key(|wid| self.secondary_windows.get(wid).map_or(u64::MAX, |h| h.id.0));
            let mut ids = std::mem::take(&mut self.secondary_winit_ids_scratch);
            for winit_id in ids.drain(..) {
                let Some(host) = self.secondary_windows.get_mut(&winit_id) else {
                    continue;
                };
                let (Some(presenter), Some(overlay)) =
                    (self.presenter.as_mut(), self.overlay.as_mut())
                else {
                    break;
                };
                presenter.set_secondary_present_mode(&mut host.surface, main_present_mode);
                let sec_minimized =
                    host.state.physical_width == 0 || host.state.physical_height == 0;
                let sec_capture_path = if frozen
                    && !host.screenshot_saved
                    && let Some(dir) = self.secondary_screenshot_dir.as_ref()
                {
                    Some(dir.join(format!("secondary-{}.png", host.id.0)))
                } else {
                    None
                };
                let sec_presented = presenter.present_secondary_with_overlay(
                    host.id,
                    &host.window,
                    &mut host.surface,
                    sec_minimized,
                    overlay.as_mut(),
                    sec_capture_path.as_deref(),
                    main_thread_ms,
                    cursor_locked,
                );
                presented_with_hardware_vsync |=
                    sec_presented && host.surface.is_hardware_vsync_active();
                if sec_capture_path.is_some() {
                    host.screenshot_saved = true;
                }
            }
            self.secondary_winit_ids_scratch = ids;
            self.process_overlay_window_commands(event_loop);
        }
        if should_exit || self.is_run_finished() {
            self.exit_app(event_loop);
            return;
        }
        let all_secondary_minimized = self
            .secondary_windows
            .values()
            .all(|h| h.state.physical_width == 0 || h.state.physical_height == 0);
        let all_minimized = minimized && all_secondary_minimized;
        // Pace the frame AFTER presentation so:
        // - `last_main_thread_ms` (`CPU main`) measures only real main-thread CPU work, not sleep.
        // - Swapchain presentation time (including `Fifo` / compositor latency) is accounted for
        //   inside the frame period instead of stacking after a pre-present sleep.
        // Gate on `all_minimized` (matching `about_to_wait`) so a visible detached Game View window
        // stays paced even when the main Editor window is minimized.
        if should_run_post_present_pacer(
            all_minimized,
            frozen,
            self.driver.inner.is_wall_clock_paced(),
        ) {
            let effective_vsync = effective_vsync_count(
                self.last_overlay_vsync,
                unbound_runtime::presentation::vsync_count(),
            );
            let target_fps = unbound_runtime::presentation::target_frame_rate();
            let host_refresh_hz = unbound_runtime::display::host_refresh_hz();
            let period = post_present_frame_period(
                effective_vsync,
                target_fps,
                host_refresh_hz,
                presented_with_hardware_vsync,
            );
            // Schedule the next frame deadline for `about_to_wait`'s `ControlFlow::WaitUntil`
            // instead of blocking or spinning the `winit` event-loop thread inside `step()`.
            self.frame_pacer
                .schedule_next(step_start, Instant::now(), period);
        } else {
            self.frame_pacer.reset();
        }
    }

    pub(super) fn apply_post_frame_requests(
        &mut self,
        event_loop: &ActiveEventLoop,
        window: &Arc<Window>,
        ctx: PostFrameContext,
    ) {
        // Presentation follows the Editor Game View VSync override when running with an Editor
        // overlay, and falls back to the game's QualitySettings.vSyncCount in standalone Player runs.
        let mode = desired_present_mode(
            ctx.overlay_vsync,
            unbound_runtime::presentation::vsync(),
            self.window_state.present_mode,
        );
        if self.window_state.present_mode != mode {
            self.window_state.present_mode = mode;
            if let Some(presenter) = self.presenter.as_mut() {
                presenter.set_present_mode(mode);
            }
        }

        if let Some(req) =
            unbound_runtime::presentation::changed_resolution(&mut self.driver.resolution_seen)
            && self.overlay.is_none()
        {
            match req.fullscreen_mode {
                0 | 1 => {
                    window.set_fullscreen(Some(winit::window::Fullscreen::Borderless(None)));
                }
                2 => {
                    window.set_fullscreen(None);
                    window.set_maximized(true);
                }
                _ => {
                    window.set_fullscreen(None);
                    window.set_maximized(false);
                    if req.width > 0 && req.height > 0 {
                        let _ = window.request_inner_size(PhysicalSize::new(req.width, req.height));
                    }
                }
            }
        }

        // Apply cursor lock/visibility/image and warps on the window hosting the active viewport
        // (main Editor window or popped-out Game/Scene secondary OS window).
        let desired_cursor_target = self
            .active_viewport_window
            .filter(|id| self.secondary_id_to_winit.contains_key(id));
        if self.cursor_lock_window != desired_cursor_target {
            let mut released_grab = false;
            if let Some(prev_sec_id) = self.cursor_lock_window
                && let Some(&prev_wid) = self.secondary_id_to_winit.get(&prev_sec_id)
                && let Some(prev_host) = self.secondary_windows.get_mut(&prev_wid)
            {
                released_grab = release_window_cursor(&prev_host.window, &mut prev_host.state);
            } else if self.cursor_lock_window.is_none() {
                released_grab = release_window_cursor(window, &mut self.window_state);
            }
            if released_grab {
                self.reset_locked_cursor_driver_state(true);
            }
            self.cursor_lock_window = desired_cursor_target;
        }
        let cursor_target_winit = desired_cursor_target
            .and_then(|id| self.secondary_id_to_winit.get(&id).copied())
            .filter(|wid| self.secondary_windows.contains_key(wid));
        let (cursor_window, cursor_window_state): (Arc<Window>, &mut WindowState) =
            if let Some(wid) = cursor_target_winit {
                let host = self.secondary_windows.get_mut(&wid).expect("checked above");
                (host.window.clone(), &mut host.state)
            } else {
                (window.clone(), &mut self.window_state)
            };
        let cursor_pointer_window = host_pointer::PointerWindow::of(&cursor_window);
        let cursor_linux_x11_measured = cfg!(target_os = "linux")
            && self.driver.linux_warp_measured
            && cursor_pointer_window.is_x11();

        if let Some(mut cursor) = unbound_runtime::cursor::changed(&mut self.driver.cursor_seen) {
            let warp = cursor.warp.take();
            let was_locked = cursor_window_state.grab_mode == CursorGrabMode::Locked;
            // A warp alone leaves the applied lock, visibility and image (and a pointer Escape
            // gave back) as they are.
            if warp.is_none() || self.driver.cursor.as_ref() != Some(&cursor) {
                apply_cursor(
                    &cursor_window,
                    event_loop,
                    &cursor,
                    cursor_window_state,
                    self.driver.mac_warp_measured,
                    cursor_linux_x11_measured,
                    ctx.no_cursor_lock,
                    &mut self.driver.cursor_images,
                );
                self.driver.cursor_released = cursor_released_after_apply(
                    &cursor,
                    cursor_window_state.focused,
                    ctx.no_cursor_lock,
                );
            }
            self.driver.cursor = Some(cursor);
            let locked = cursor_window_state.grab_mode == CursorGrabMode::Locked;
            if !locked {
                self.driver.reset_locked_cursor_state(false);
            }
            if let Some(warp) = warp {
                let size = (
                    cursor_window_state.physical_width(),
                    cursor_window_state.physical_height(),
                );
                match warp_cursor(
                    &cursor_window,
                    cursor_window_state,
                    cursor_pointer_window,
                    warp,
                    self.driver.mac_warp_measured,
                    self.driver.linux_warp_measured,
                    ctx.no_cursor_lock,
                    was_locked,
                    locked,
                    self.driver.linux_locked_engaged,
                    self.driver.mouse,
                    &mut self.driver.warp_outside_warned,
                ) {
                    WarpAction::None => {}
                    WarpAction::MacApplied(outcome) => {
                        self.driver.applied_warp = Some(Vec2::new(
                            outcome.landed_pixels.0 as f32,
                            outcome.landed_pixels.1 as f32,
                        ));
                        if locked {
                            let jump = Vec2::new(
                                outcome.quartz_jump.0 as f32,
                                outcome.quartz_jump.1 as f32,
                            );
                            if jump != Vec2::ZERO {
                                let prev =
                                    self.driver.pending_locked_warp_jump.unwrap_or(Vec2::ZERO);
                                self.driver.pending_locked_warp_jump = Some(prev + jump);
                                self.driver.locked_warp_motion_seq =
                                    host_pointer::native_mouse_motion_count();
                            }
                        }
                    }
                    WarpAction::LinuxLockedDelta { delta, anchor } => {
                        let prev = self
                            .driver
                            .pending_linux_locked_warp_delta
                            .unwrap_or(Vec2::ZERO);
                        self.driver.pending_linux_locked_warp_delta = Some(prev + delta);
                        self.driver.linux_locked_engaged = true;
                        self.driver.linux_locked_anchor = Some(anchor);
                        self.driver.linux_locked_size = Some(size);
                    }
                    WarpAction::LinuxDeferUnlock(deferred) => {
                        // Ensure winit's X11 connection has completed `XUngrabPointer` on the
                        // server before warping over our separate X11 connection.
                        let _ = cursor_window.inner_position();
                        let _ = host_pointer::x11_warp(
                            deferred.window,
                            deferred.x,
                            deferred.y,
                            deferred.width,
                            deferred.height,
                            false,
                        );
                    }
                }
            } else if cursor_linux_x11_measured && locked && !was_locked {
                let size = (
                    cursor_window_state.physical_width(),
                    cursor_window_state.physical_height(),
                );
                if let Some((ax, ay)) =
                    host_pointer::x11_recenter(cursor_pointer_window, size.0, size.1)
                {
                    self.driver.linux_locked_anchor = Some(Vec2::new(ax as f32, ay as f32));
                }
                self.driver.linux_locked_engaged = true;
                self.driver.linux_locked_size = Some(size);
            }
        } else if let Some(cursor) = &self.driver.cursor
            && (cursor.lock != 0 || !cursor.visible)
        {
            // Escape gives the pointer back, a click in the window takes it again (the Editor's
            // game view does so).
            if !self.driver.cursor_released && ctx.just_pressed_escape {
                release_window_cursor(&cursor_window, cursor_window_state);
                self.driver.reset_locked_cursor_state(true);
            } else if self.driver.cursor_released
                && ctx.just_pressed_left_mouse
                && ctx.pass_pointer_for_overlay
                && allows_os_cursor_control(cursor_window_state.focused, ctx.no_cursor_lock)
            {
                let mode = effective_grab_mode(
                    cursor.lock,
                    self.driver.mac_warp_measured,
                    cursor_linux_x11_measured,
                    cursor_window_state.focused,
                    ctx.no_cursor_lock,
                );
                let visible = effective_cursor_visible(
                    cursor,
                    cursor_linux_x11_measured,
                    cursor_window_state.focused,
                    ctx.no_cursor_lock,
                );
                set_grab_mode(&cursor_window, cursor_window_state, mode);
                set_cursor_visible(&cursor_window, cursor_window_state, visible);
                self.driver.cursor_released = false;
                if cursor_linux_x11_measured
                    && cursor_window_state.grab_mode == CursorGrabMode::Locked
                {
                    let size = (
                        cursor_window_state.physical_width(),
                        cursor_window_state.physical_height(),
                    );
                    if let Some((ax, ay)) =
                        host_pointer::x11_recenter(cursor_pointer_window, size.0, size.1)
                    {
                        self.driver.linux_locked_anchor = Some(Vec2::new(ax as f32, ay as f32));
                    }
                    self.driver.linux_locked_engaged = true;
                    self.driver.linux_locked_size = Some(size);
                }
            }
        }

        // The game's IME request (`Input.imeCompositionMode`, `Input.compositionCursorPos` in
        // window pixels from the top left; winit places the input method's windows in the system's
        // logical pixels).
        if let Some(request) = unbound_runtime::ime::take_request()
            && !ctx.has_remote
        {
            let position =
                Vec2::from(request.position) / self.window_state.base_scale_factor as f32;
            // On Linux X11 without an external XIM server (unset / `@im=local` / `@im=none`),
            // leave winit's `ime_allowed` off so xkbcommon handles dead-key compose locally while
            // preserving physical key events for legacy `Input.inputString`
            // (tests/projects/linuxime). With a configured external XIM server, forward
            // `request.enabled` and `ime_position` to XIM.
            #[cfg(target_os = "linux")]
            let desired_enabled = if ctx.linux_x11_ime_active && !self.driver.linux_external_xim {
                false
            } else {
                request.enabled
            };
            #[cfg(not(target_os = "linux"))]
            let desired_enabled = request.enabled;
            if self.window_state.ime_enabled != desired_enabled {
                let disabling = self.window_state.ime_enabled && !desired_enabled;
                self.window_state.ime_enabled = desired_enabled;
                window.set_ime_allowed(desired_enabled);
                if disabling && ctx.mac_ime_active {
                    host_ime::discard_marked_text(host_ime::ImeWindow::of(window));
                }
            }
            if self.window_state.ime_position != position {
                self.window_state.ime_position = position;
                window.set_ime_cursor_area(
                    LogicalPosition::new(position.x, position.y),
                    PhysicalSize::new(10, 10),
                );
            }
        }

        self.driver.frames += 1;
        #[cfg(feature = "remote")]
        if let Some(session) = &self.settings.remote {
            crate::remote::capture(&self.captures, session, &self.settings.remote_capture);
        }
        let frame = self.driver.frames;
        for (_, path) in self
            .settings
            .snapshots
            .iter()
            .filter(|(at, _)| *at == frame)
        {
            let pending = self.settings.pending.clone();
            pending.fetch_add(1, Ordering::SeqCst);
            self.captures.request(path.clone(), move || {
                pending.fetch_sub(1, Ordering::SeqCst);
            });
        }
        if self.overlay.is_none()
            && let Some(limit) = self.settings.frames
            && self.driver.frames >= limit
            && self.settings.screenshot.is_some()
            && !self.settings.screenshot_requested
        {
            self.settings.screenshot_requested = true;
            let path = self.settings.screenshot.clone().unwrap();
            let saved = self.settings.saved.clone();
            self.captures
                .request(path, move || saved.store(true, Ordering::SeqCst));
        }
    }
}
