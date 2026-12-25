use std::sync::atomic::{AtomicBool, Ordering};
use winit::{dpi::PhysicalSize, event_loop::ActiveEventLoop, monitor::MonitorHandle};

use crate::{host_display, host_pointer};

use super::state::{App, PublishedMonitor};

/// Opens the host keymap before the managed keyboard is discovered.
pub fn initialize_keyboard() {
    #[cfg(target_os = "linux")]
    crate::host_keyboard::initialize();
}

/// Initializes host input-method state before the first frame runs (macOS and Linux X11).
pub fn initialize_ime() {
    #[cfg(target_os = "macos")]
    {
        crate::host_ime::initialize();
        unbound_runtime::ime::attach(true);
        crate::host_ime::poll_selected();
    }
    #[cfg(target_os = "linux")]
    {
        if crate::host_ime::is_x11_session() {
            unbound_runtime::ime::attach(true);
        }
    }
}

/// The window size the host gives a window asked for at `width` x `height` pixels: on macOS a
/// titled window's content is kept within the main screen's usable area, so a larger request
/// gets that; elsewhere the request itself. Called before the window opens, so scripts see the
/// window's size from the first callback (engine consistency: tests/projects/macdisplay's
/// oversized window).
pub fn fitted_window_size(width: i32, height: i32) -> (i32, i32) {
    match host_display::largest_window_content() {
        Some((largest_width, largest_height)) => {
            (width.min(largest_width), height.min(largest_height))
        }
        None => (width, height),
    }
}

/// Makes host display answers available to Awake/OnEnable before the window is created.
/// If no display can be queried, keep the explicit unavailable answer until window discovery.
pub fn initialize_display() {
    match host_display::snapshot(None, host_display::WindowView::default()) {
        Ok(display) => {
            unbound_runtime::display::publish(unbound_runtime::display::Display::Known(display));
            host_display::watch();
        }
        Err(error) => unbound_runtime::display::publish(
            unbound_runtime::display::Display::Unavailable(format!("{error:#}")),
        ),
    }
}

impl App {
    /// Publishes the display the window is on for `Screen.currentResolution` & co
    /// (`unbound_runtime::display`): the monitor the window system places the window on, else the
    /// primary monitor. These APIs describe the host desktop, including in a remote session.
    /// Republished when the window changes monitor or the monitor's description changes.
    pub(super) fn publish_display(&mut self, event_loop: &ActiveEventLoop) {
        use unbound_runtime::display::{self, Display, DisplaySnapshot};
        use wgpu::rwh::HasWindowHandle as _;
        let Some(window) = &self.window else {
            return;
        };
        let host_changed = host_display::changed();
        let is_x11 = host_pointer::PointerWindow::of(window).is_x11();
        let monitor_known = self
            .published_monitor
            .as_ref()
            .is_some_and(|published| published.handle.is_some());
        let poll_tick = self.display_poll_tick;
        self.display_poll_tick = self.display_poll_tick.wrapping_add(1);
        if !should_query_monitor(
            self.display_dirty,
            host_changed,
            is_x11,
            monitor_known,
            poll_tick,
        ) {
            return;
        }
        self.display_dirty = false;
        let found = window
            .current_monitor()
            .or_else(|| event_loop.primary_monitor());
        let key = PublishedMonitor {
            size: found.as_ref().map(|m| {
                let s = m.size();
                (s.width, s.height)
            }),
            refresh_rate_millihertz: found
                .as_ref()
                .and_then(MonitorHandle::refresh_rate_millihertz),
            handle: found,
        };
        if self.published_monitor.as_ref() == Some(&key) && !host_changed {
            return;
        }
        self.published_monitor = Some(key);
        let view = window
            .window_handle()
            .ok()
            .and_then(|handle| match handle.as_raw() {
                #[cfg(target_os = "macos")]
                wgpu::rwh::RawWindowHandle::AppKit(appkit) => Some(appkit.ns_view),
                _ => None,
            });
        let Some(monitor) = self
            .published_monitor
            .as_ref()
            .and_then(|published| published.handle.as_ref())
        else {
            // Before the window system reports its monitors, the window itself tells its screen
            // (macOS), so the display known at startup is not dropped.
            if view.is_some()
                && let Ok(snapshot) = host_display::snapshot(None, host_display::WindowView(view))
            {
                display::publish(Display::Known(snapshot));
                return;
            }
            display::publish(Display::Unavailable(
                "the window system reports no monitor".into(),
            ));
            return;
        };
        let monitor_name = monitor.name();
        match host_display::snapshot(monitor_name.as_deref(), host_display::WindowView(view)) {
            Ok(snapshot) => {
                host_display::watch();
                display::publish(Display::Known(snapshot));
                return;
            }
            Err(error) => tracing::warn!("Screen display details unavailable: {error:#}"),
        }
        let size = monitor.size();
        let refresh = monitor.refresh_rate_millihertz();
        let details = host_display::Details {
            refresh_numerator: refresh.unwrap_or(0),
            refresh_denominator: if refresh.is_some() { 1000 } else { 1 },
            ..Default::default()
        };
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        use std::hash::{Hash as _, Hasher as _};
        monitor_name.hash(&mut hasher);
        (size.width, size.height).hash(&mut hasher);
        let pos = monitor.position();
        (pos.x, pos.y).hash(&mut hasher);
        display::publish(Display::Known(DisplaySnapshot {
            dpi: details.dpi,
            info_refresh_numerator: details.refresh_numerator,
            info_refresh_denominator: details.refresh_denominator.max(1),
            work_area: details
                .work_area
                .unwrap_or([0, 0, size.width as i32, size.height as i32]),
            id: hasher.finish(),
            name: monitor_name,
            width: size.width,
            height: size.height,
            refresh_rate_millihertz: refresh,
            refresh_ratio: None,
            points: None,
            scale_factor: monitor.scale_factor(),
            modes: collect_monitor_video_modes(monitor, size, refresh),
        }));
    }
}

/// Enumerates a monitor's reported video modes, catching panics from winit's Windows backend
/// when a display driver (RDP, virtual display, headless, or Wine) returns a `DEVMODEW` without
/// all fields winit asserts on. Falls back to the monitor's current mode so startup never aborts.
fn collect_monitor_video_modes(
    monitor: &MonitorHandle,
    current_size: PhysicalSize<u32>,
    current_refresh: Option<u32>,
) -> Vec<unbound_runtime::display::DisplayMode> {
    collect_video_modes_guarded(
        || {
            monitor
                .video_modes()
                .map(|mode| {
                    let mode_size = mode.size();
                    unbound_runtime::display::DisplayMode {
                        width: mode_size.width,
                        height: mode_size.height,
                        refresh_rate_millihertz: mode.refresh_rate_millihertz(),
                        refresh_ratio: None,
                    }
                })
                .collect()
        },
        current_size.width,
        current_size.height,
        current_refresh,
    )
}

pub(super) fn collect_video_modes_guarded<F>(
    enumerate: F,
    fallback_width: u32,
    fallback_height: u32,
    fallback_refresh_millihertz: Option<u32>,
) -> Vec<unbound_runtime::display::DisplayMode>
where
    F: FnOnce() -> Vec<unbound_runtime::display::DisplayMode>,
{
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(enumerate)) {
        Ok(modes) => modes,
        Err(payload) => {
            static WARNED: AtomicBool = AtomicBool::new(false);
            if !WARNED.swap(true, Ordering::Relaxed) {
                let reason = payload
                    .downcast_ref::<&str>()
                    .copied()
                    .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
                    .unwrap_or("unknown panic");
                tracing::warn!(
                    "Monitor video mode enumeration panicked ({reason}); falling back to current monitor mode"
                );
            }
            if fallback_width > 0 && fallback_height > 0 {
                vec![unbound_runtime::display::DisplayMode {
                    width: fallback_width,
                    height: fallback_height,
                    refresh_rate_millihertz: fallback_refresh_millihertz.unwrap_or(0),
                    refresh_ratio: None,
                }]
            } else {
                Vec::new()
            }
        }
    }
}

/// How often (in frames) non-X11 window backends (Wayland, macOS) re-check `current_monitor()`,
/// matching `host_display`'s screen geometry polling cadence.
pub(super) const MONITOR_POLL_FRAMES: u32 = 30;

/// Whether `publish_display` should query `window.current_monitor()` on this frame.
/// X11 stays event-driven (`display_dirty || host_changed`); Wayland and macOS retry immediately
/// while no monitor handle has been discovered yet (Wayland reports a monitor only after the first
/// buffer commit) and periodically every [`MONITOR_POLL_FRAMES`] frames to catch monitor or
/// refresh-rate changes that do not emit a `WindowEvent`.
pub(super) fn should_query_monitor(
    display_dirty: bool,
    host_changed: bool,
    is_x11: bool,
    monitor_known: bool,
    poll_tick: u32,
) -> bool {
    if display_dirty || host_changed {
        return true;
    }
    if is_x11 {
        return false;
    }
    !monitor_known || poll_tick.is_multiple_of(MONITOR_POLL_FRAMES)
}
