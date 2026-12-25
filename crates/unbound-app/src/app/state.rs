use anyhow::{Context, Result};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Instant,
};
use winit::{
    event::{Ime, Modifiers, MouseButton},
    event_loop::{ActiveEventLoop, EventLoop},
    keyboard::{Key, KeyCode},
    monitor::MonitorHandle,
    window::{CursorGrabMode, Window, WindowId},
};

use crate::{backend::GpuBackend, input, overlay, render};

use super::{
    cursor::CursorImages,
    headless::publish_gpu_mobile_texture_bypass,
    pacing::{EditorIdleInput, FramePacer, is_editor_idle},
    types::{AppOptions, FrameDriver, Vec2},
};

/// Tracked primary-window geometry, focus, cursor, and IME state.
pub(super) struct WindowState {
    pub(super) physical_width: u32,
    pub(super) physical_height: u32,
    pub(super) base_scale_factor: f64,
    pub(super) focused: bool,
    pub(super) cursor_position: Option<Vec2>,
    pub(super) grab_mode: CursorGrabMode,
    pub(super) cursor_visible: bool,
    pub(super) ime_enabled: bool,
    pub(super) ime_position: Vec2,
    pub(super) present_mode: render::PresentMode,
}

impl WindowState {
    pub(super) fn new(width: u32, height: u32, scale_factor: f64) -> Self {
        Self {
            physical_width: width,
            physical_height: height,
            base_scale_factor: if scale_factor.is_finite() && scale_factor > 0.0 {
                scale_factor
            } else {
                1.0
            },
            focused: true,
            cursor_position: None,
            grab_mode: CursorGrabMode::None,
            cursor_visible: true,
            ime_enabled: false,
            ime_position: Vec2::ZERO,
            present_mode: render::PresentMode::AutoVsync,
        }
    }

    pub(super) fn physical_width(&self) -> u32 {
        self.physical_width
    }

    pub(super) fn physical_height(&self) -> u32 {
        self.physical_height
    }

    pub(super) fn physical_cursor_position(&self) -> Option<Vec2> {
        self.cursor_position.filter(|pos| {
            pos.x >= 0.0
                && pos.y >= 0.0
                && pos.x < self.physical_width as f32
                && pos.y < self.physical_height as f32
        })
    }

    pub(super) fn set_physical_cursor_position(&mut self, pos: Option<(f64, f64)>) {
        self.cursor_position = pos.map(|(x, y)| Vec2::new(x as f32, y as f32));
    }
}

/// Buffered per-frame window events processed in chronological order inside [`App::drive`].
pub(super) enum PendingWindowEvent {
    CursorMoved(Vec2),
    KeyboardInput {
        key_code: Option<KeyCode>,
        logical_key: Key,
        pressed: bool,
        text: Option<String>,
    },
    MouseButton {
        bit: usize,
        pressed: bool,
    },
    Ime(Ime),
    FocusLost,
}

pub(super) struct Driver {
    pub(super) inner: Box<dyn FrameDriver>,
    pub(super) backend: Arc<GpuBackend>,
    pub(super) last: Option<Instant>,
    pub(super) frames: u32,
    pub(super) stopped: bool,
    pub(super) keys: input::KeySet,
    pub(super) text: String,
    pub(super) key_events: Vec<unbound_runtime::KeyEvent>,
    pub(super) pen_events: Vec<unbound_runtime::PenEvent>,
    pub(super) mouse: Vec2,
    pub(super) quit_requested: bool,
    #[cfg(feature = "remote")]
    pub(super) remote: crate::remote::RemoteInput,
    /// The game's cursor request last applied (`unbound_runtime::cursor`).
    pub(super) cursor_seen: u64,
    /// The game's screen resolution/fullscreen request last applied (`unbound_runtime::presentation`).
    pub(super) resolution_seen: u64,
    /// The game's cursor, and whether Escape gave the pointer back (as the Editor does; a click
    /// in the window takes it again).
    pub(super) cursor: Option<unbound_runtime::cursor::CursorState>,
    pub(super) cursor_released: bool,
    /// The images of the cursors set so far ([`CursorImages`]).
    pub(super) cursor_images: CursorImages,
    /// Whether a warp outside the window was reported (once).
    pub(super) warp_outside_warned: bool,
    /// True when the project's Unity release family has measured macOS cursor-warp behaviour.
    pub(super) mac_warp_measured: bool,
    /// True when the project's Unity release family has measured macOS Input System `Pen` behaviour.
    pub(super) mac_pen_measured: bool,
    /// True when the project's Unity release family has measured Linux X11 cursor-warp behaviour.
    pub(super) linux_warp_measured: bool,
    /// Post-warp cursor position (window physical pixels from the top left) confirmed by the host
    /// after applying a measured warp at the end of the previous frame; delivered once on the next
    /// frame's `FrameInput` so input backends exclude the warp jump while keeping physical motion.
    pub(super) applied_warp: Option<Vec2>,
    /// Cumulative Quartz display-point jump `(new_qx - old_qx, new_qy - old_qy)` from locked macOS
    /// warps since the last raw mouse motion event; subtracted once from the first locked motion
    /// event frame so Quartz's warp-induced delta jump is excluded while keeping real motion.
    pub(super) pending_locked_warp_jump: Option<Vec2>,
    /// Native AppKit mouse-motion event counter snapshot taken on the last frame or locked warp,
    /// used to detect single zero-delta native motion events dropped by winit before delivery.
    pub(super) locked_warp_motion_seq: u64,
    /// True once a locked Linux X11 cursor has observed motion or a warp and centered in the view.
    pub(super) linux_locked_engaged: bool,
    /// Actual root-clamped window-relative anchor where the locked Linux X11 cursor was last
    /// re-centered (prevents phantom deltas when a window's center lies off-screen).
    pub(super) linux_locked_anchor: Option<Vec2>,
    /// Last physical window size observed while Linux X11 locked cursor was engaged, so a window
    /// resize while locked re-centers without emitting phantom displacement.
    pub(super) linux_locked_size: Option<(u32, u32)>,
    /// Pending Linux X11 locked-warp delta (right and down in window pixels) to deliver on the next
    /// frame as raw motion while the locked cursor stays centered.
    pub(super) pending_linux_locked_warp_delta: Option<Vec2>,
    /// True after an X11 dead-key press on Linux 6000.0 so the next composed key press can attach
    /// its uncomposed XKB character for legacy `Input.inputString`.
    #[cfg(target_os = "linux")]
    pub(super) dead_key_pending: bool,
    /// Chronological in-frame left/right Shift state for Linux X11 dead-key uncomposed lookup
    /// (preserves exact Shift state even when Shift is pressed and released in the same frame).
    #[cfg(target_os = "linux")]
    pub(super) shift_left_down: bool,
    #[cfg(target_os = "linux")]
    pub(super) shift_right_down: bool,
    /// True when `XMODIFIERS` configures an external XIM server that is actively registered on
    /// the current X11 display (`XIM_SERVERS` + live selection owner).
    #[cfg(target_os = "linux")]
    pub(super) linux_external_xim: bool,
}

impl Driver {
    pub(super) fn reset_locked_cursor_state(&mut self, mark_released: bool) {
        self.pending_locked_warp_jump = None;
        self.linux_locked_engaged = false;
        self.linux_locked_anchor = None;
        self.linux_locked_size = None;
        self.pending_linux_locked_warp_delta = None;
        if mark_released {
            self.cursor_released = true;
        }
    }

    pub(super) fn stop(&mut self) {
        if !self.stopped {
            self.stopped = true;
            self.backend.flush();
            self.inner.shutdown();
            self.backend.flush();
        }
    }
}

impl Drop for Driver {
    fn drop(&mut self) {
        self.stop();
    }
}

pub(super) struct RunSettings {
    pub(super) title: String,
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) screenshot: Option<PathBuf>,
    pub(super) frames: Option<u32>,
    pub(super) screenshot_requested: bool,
    /// Set by the screenshot callback once the file is written.
    pub(super) saved: Arc<AtomicBool>,
    pub(super) snapshots: Vec<(u32, PathBuf)>,
    /// Snapshots requested but not yet written; the run waits for them before exiting.
    pub(super) pending: Arc<AtomicUsize>,
    pub(super) fullscreen_mode: Option<u8>,
    pub(super) resizable: bool,
    pub(super) window_icon: Option<(u32, u32, Vec<u8>)>,
    #[cfg(feature = "remote")]
    pub(super) remote: Option<Arc<unbound_remote::Session>>,
    /// A frame for the remote session being captured.
    #[cfg(feature = "remote")]
    pub(super) remote_capture: crate::remote::CaptureState,
    pub(super) ime_supported: bool,
    pub(super) last_main_thread_ms: f32,
}

#[derive(PartialEq)]
pub(super) struct PublishedMonitor {
    pub(super) handle: Option<MonitorHandle>,
    pub(super) size: Option<(u32, u32)>,
    pub(super) refresh_rate_millihertz: Option<u32>,
}

/// The window's mouse buttons in `FrameInput::mouse_buttons` bit order (Unity's `Mouse0` on).
pub(super) const MOUSE_BUTTONS: [MouseButton; 5] = [
    MouseButton::Left,
    MouseButton::Right,
    MouseButton::Middle,
    MouseButton::Back,
    MouseButton::Forward,
];

/// Live native OS secondary Editor window paired with its swapchain surface and input state.
pub(super) struct SecondaryWindowHost {
    pub(super) id: overlay::SecondaryWindowId,
    // Declare `surface` before `window` so even implicit drop order (e.g. panic unwinds) tears
    // down the wgpu swapchain surface before its backing winit window.
    pub(super) surface: render::SecondaryWindowSurface,
    pub(super) window: Arc<Window>,
    pub(super) state: WindowState,
    pub(super) screenshot_saved: bool,
}

pub(super) struct App {
    pub(super) resources: render::device::RenderResources,
    pub(super) captures: render::WindowCaptures,
    pub(super) window: Option<Arc<Window>>,
    pub(super) window_state: WindowState,
    pub(super) presenter: Option<render::Presenter>,
    pub(super) overlay: Option<Box<dyn overlay::EditorOverlay>>,
    pub(super) overlay_screenshot_saved: bool,
    pub(super) notify_hub_on_present: bool,
    pub(super) secondary_screenshot_dir: Option<PathBuf>,
    pub(super) secondary_windows: HashMap<WindowId, SecondaryWindowHost>,
    pub(super) secondary_id_to_winit: HashMap<overlay::SecondaryWindowId, WindowId>,
    pub(super) window_commands_scratch: Vec<overlay::SecondaryWindowCommand>,
    pub(super) monitors_scratch: Vec<overlay::MonitorWorkArea>,
    pub(super) secondary_winit_ids_scratch: Vec<WindowId>,
    pub(super) active_viewport_window: Option<overlay::SecondaryWindowId>,
    pub(super) cursor_lock_window: Option<overlay::SecondaryWindowId>,
    pub(super) empty_keys: input::KeySet,
    pub(super) mouse_only_keys: input::KeySet,
    pub(super) driver: Driver,
    pub(super) settings: RunSettings,
    pub(super) pressed_keys: HashMap<KeyCode, Key>,
    pub(super) pressed_mouse_buttons: u32,
    pub(super) just_pressed_escape: bool,
    pub(super) just_pressed_left_mouse: bool,
    pub(super) pending_modifiers: Option<Modifiers>,
    pub(super) pending_scroll: Vec2,
    pub(super) pending_mouse_motion: Vec<Vec2>,
    pub(super) pending_events: Vec<PendingWindowEvent>,
    pub(super) display_dirty: bool,
    pub(super) display_poll_tick: u32,
    pub(super) published_monitor: Option<PublishedMonitor>,
    /// Most recent Editor overlay VSync override observed during `drive()`.
    pub(super) last_overlay_vsync: Option<bool>,
    /// Consecutive standalone `Presenter::present` steps skipped due to an unchanged `frame_id`.
    pub(super) consecutive_stale_skips: u32,
    /// Post-present frame pacer scheduling `ControlFlow::WaitUntil` deadlines without blocking
    /// or spinning the `winit` event-loop thread.
    pub(super) frame_pacer: FramePacer,
    /// Last timestamp of user input, window event, play-state change, or hierarchy mutation so
    /// an idle Editor drops out of `ControlFlow::Poll` into low-power `ControlFlow::WaitUntil`.
    pub(super) last_activity_at: Instant,
    pub(super) last_hierarchy_rev: u64,
    pub(super) last_play_state_flags: u8,
    pub(super) caches_flushed: bool,
    pub(super) exiting: bool,
    pub(super) error: Option<anyhow::Error>,
}

/// Runs the windowed app until the game quits or the window closes. `backend` must be the
/// backend the driver's frames submit to.
pub fn run(
    driver: Box<dyn FrameDriver>,
    backend: Arc<GpuBackend>,
    options: AppOptions,
) -> Result<()> {
    run_internal(driver, backend, options, None).map(|_| ())
}

/// Runs the windowed app and returns the exit code requested by `Application.Quit(exitCode)`
/// (or `0` when the window closes normally).
pub fn run_returning_exit_code(
    driver: Box<dyn FrameDriver>,
    backend: Arc<GpuBackend>,
    options: AppOptions,
) -> Result<i32> {
    run_internal(driver, backend, options, None)
}

/// Runs the windowed app with a native GPU [`overlay::EditorOverlay`] wrapping and embedding
/// the live engine viewport (used by interactive `unbound edit`).
pub fn run_with_overlay(
    driver: Box<dyn FrameDriver>,
    backend: Arc<GpuBackend>,
    options: AppOptions,
    overlay: Box<dyn overlay::EditorOverlay>,
) -> Result<()> {
    run_internal(driver, backend, options, Some(overlay)).map(|_| ())
}

fn run_internal(
    driver: Box<dyn FrameDriver>,
    backend: Arc<GpuBackend>,
    options: AppOptions,
    overlay: Option<Box<dyn overlay::EditorOverlay>>,
) -> Result<i32> {
    #[cfg(target_os = "macos")]
    let _activity = crate::macos_activity::AppNapGuard::begin();
    let resources = render::device::take_started(unbound_runtime::graphics_device::get());
    publish_gpu_mobile_texture_bypass(resources.device.features());
    backend.set_gpu_upload_flusher(
        resources.device.clone(),
        resources.queue.clone(),
        resources.adapter_info.backend,
    );
    let deterministic_capture =
        options.frames.is_some() || options.screenshot.is_some() || !options.snapshots.is_empty();
    backend.set_deterministic_readback_poll(deterministic_capture);
    let interactive_editor = overlay.is_some() && !deterministic_capture;
    unbound_render::async_shader_config::set_session_allows_async(interactive_editor);
    let captures = render::install_renderer_with_precompiled(
        &resources,
        &backend,
        &options.shader_roots,
        options.shader_compiler.clone(),
        options.precompiled_shaders.clone(),
        options.metal_packed_measured,
    );
    let event_loop = EventLoop::new().context("creating window event loop")?;
    let mut app = App {
        resources,
        captures,
        window: None,
        window_state: WindowState::new(options.width.max(1), options.height.max(1), 1.0),
        presenter: None,
        overlay,
        overlay_screenshot_saved: false,
        notify_hub_on_present: unbound_project::launcher::launched_from_hub(),
        secondary_screenshot_dir: std::env::var_os("UNBOUND_EDIT_SECONDARY_SCREENSHOT_DIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from),
        secondary_windows: HashMap::new(),
        secondary_id_to_winit: HashMap::new(),
        window_commands_scratch: Vec::new(),
        monitors_scratch: Vec::new(),
        secondary_winit_ids_scratch: Vec::new(),
        active_viewport_window: None,
        cursor_lock_window: None,
        empty_keys: input::KeySet::default(),
        mouse_only_keys: input::KeySet::default(),
        driver: Driver {
            inner: driver,
            backend,
            last: None,
            frames: 0,
            stopped: false,
            keys: input::KeySet::default(),
            text: String::new(),
            key_events: Vec::new(),
            pen_events: Vec::new(),
            mouse: Vec2::ZERO,
            quit_requested: false,
            #[cfg(feature = "remote")]
            remote: crate::remote::RemoteInput::default(),
            cursor_seen: 0,
            resolution_seen: 0,
            cursor: None,
            cursor_released: false,
            cursor_images: CursorImages::default(),
            warp_outside_warned: false,
            mac_warp_measured: options.mac_warp_measured,
            mac_pen_measured: options.mac_pen_measured,
            linux_warp_measured: options.linux_warp_measured,
            applied_warp: None,
            pending_locked_warp_jump: None,
            locked_warp_motion_seq: 0,
            linux_locked_engaged: false,
            linux_locked_anchor: None,
            linux_locked_size: None,
            pending_linux_locked_warp_delta: None,
            #[cfg(target_os = "linux")]
            dead_key_pending: false,
            #[cfg(target_os = "linux")]
            shift_left_down: false,
            #[cfg(target_os = "linux")]
            shift_right_down: false,
            #[cfg(target_os = "linux")]
            linux_external_xim: crate::host_ime::has_active_external_xim(),
        },
        settings: RunSettings {
            title: options.title,
            width: options.width,
            height: options.height,
            screenshot: options.screenshot,
            frames: options.frames,
            screenshot_requested: false,
            saved: Arc::new(AtomicBool::new(false)),
            snapshots: options.snapshots,
            pending: Arc::new(AtomicUsize::new(0)),
            fullscreen_mode: options.fullscreen_mode,
            resizable: options.resizable,
            window_icon: options.window_icon,
            #[cfg(feature = "remote")]
            remote: options.remote,
            #[cfg(feature = "remote")]
            remote_capture: Default::default(),
            ime_supported: options.ime_supported,
            last_main_thread_ms: 0.0,
        },
        pressed_keys: HashMap::new(),
        pressed_mouse_buttons: 0,
        just_pressed_escape: false,
        just_pressed_left_mouse: false,
        pending_modifiers: None,
        pending_scroll: Vec2::ZERO,
        pending_mouse_motion: Vec::new(),
        pending_events: Vec::new(),
        display_dirty: true,
        display_poll_tick: 0,
        published_monitor: None,
        last_overlay_vsync: None,
        consecutive_stale_skips: 0,
        frame_pacer: FramePacer::default(),
        last_activity_at: Instant::now(),
        last_hierarchy_rev: unbound_runtime::hierarchy_revision(),
        last_play_state_flags: unbound_runtime::play_state_flags(),
        caches_flushed: false,
        exiting: false,
        error: None,
    };
    let run_result = event_loop.run_app(&mut app);
    app.release_window_resources();
    let exit_code = app.driver.inner.exit_code().unwrap_or(0);
    run_result.context("running window event loop")?;
    if let Some(error) = app.error.take() {
        return Err(error);
    }
    Ok(exit_code)
}

impl App {
    pub(super) fn all_windows_minimized(&self) -> bool {
        let main_minimized =
            self.window_state.physical_width == 0 || self.window_state.physical_height == 0;
        let all_secondary_minimized = self
            .secondary_windows
            .values()
            .all(|h| h.state.physical_width == 0 || h.state.physical_height == 0);
        main_minimized && all_secondary_minimized
    }

    pub(super) fn check_editor_idle(&mut self, now: Instant) -> bool {
        if self.overlay.is_none() {
            return false;
        }
        let hierarchy_rev = unbound_runtime::hierarchy_revision();
        let play_flags = unbound_runtime::play_state_flags();
        if hierarchy_rev != self.last_hierarchy_rev || play_flags != self.last_play_state_flags {
            self.last_hierarchy_rev = hierarchy_rev;
            self.last_play_state_flags = play_flags;
            self.last_activity_at = now;
        }
        let has_active_inputs = !self.pressed_keys.is_empty()
            || self.pressed_mouse_buttons != 0
            || !self.pending_events.is_empty()
            || !self.pending_mouse_motion.is_empty()
            || self.pending_scroll != Vec2::ZERO
            || self.driver.quit_requested;
        let has_frame_limit_or_capture = self.settings.frames.is_some()
            || self.settings.screenshot.is_some()
            || self.settings.pending.load(Ordering::Relaxed) > 0;
        is_editor_idle(EditorIdleInput {
            is_editor: true,
            play_state_flags: play_flags,
            has_active_inputs,
            display_dirty: self.display_dirty,
            frames_rendered: u64::from(self.driver.frames),
            has_frame_limit_or_capture,
            notify_hub_on_present: self.notify_hub_on_present,
            wall_clock_paced: self.driver.inner.is_wall_clock_paced(),
            since_last_activity: now.saturating_duration_since(self.last_activity_at),
        })
    }

    pub(super) fn release_window_resources(&mut self) {
        // Always drop secondary wgpu surfaces before their winit windows (and before the main
        // overlay/presenter/window) on the main thread so Vulkan/Metal/EGL teardown is clean.
        let secondary_hosts: Vec<SecondaryWindowHost> =
            self.secondary_windows.drain().map(|(_, h)| h).collect();
        self.secondary_id_to_winit.clear();
        for host in secondary_hosts {
            let SecondaryWindowHost {
                id,
                window,
                surface,
                ..
            } = host;
            if let Some(overlay) = self.overlay.as_mut() {
                overlay.on_secondary_window_closed(id);
            }
            drop(surface);
            drop(window);
        }
        if let Some(mut overlay) = self.overlay.take() {
            overlay.shutdown();
        }
        if !self.caches_flushed {
            self.driver.backend.flush();
        }
        // Drop the wgpu Surface before the winit Window, both on the main thread (macOS hangs if
        // a window is dropped on another thread or after the event loop tears down).
        let had_presenter = self.presenter.take().is_some();
        if !self.caches_flushed && !had_presenter {
            #[cfg(target_os = "macos")]
            render::metal_pso_cache::flush_device(&self.resources.device);
            if let Some(cache) = self.resources.pipeline_cache.as_ref() {
                cache.flush_shutdown();
            }
        }
        self.caches_flushed = true;
        self.window = None;
    }

    pub(super) fn reset_locked_cursor_driver_state(&mut self, mark_released: bool) {
        self.driver.reset_locked_cursor_state(mark_released);
    }

    pub(super) fn exit_app(&mut self, event_loop: &ActiveEventLoop) {
        self.exiting = true;
        self.driver.stop();
        // Defer overlay/presenter/window teardown to `ApplicationHandler::exiting()` so the winit
        // window is not destroyed synchronously inside an active event-loop callback.
        event_loop.exit();
    }

    pub(super) fn is_run_finished(&self) -> bool {
        let Some(limit) = self.settings.frames else {
            return false;
        };
        let done = if self.settings.screenshot.is_some() {
            self.settings.saved.load(Ordering::SeqCst)
        } else {
            self.driver.frames >= limit
        };
        done && self.settings.pending.load(Ordering::SeqCst) == 0
    }
}
