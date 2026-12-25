use std::{collections::HashMap, sync::OnceLock};
use winit::{
    dpi::PhysicalPosition,
    event_loop::ActiveEventLoop,
    window::{Cursor, CursorGrabMode, CursorIcon, CustomCursor, Window},
};

use crate::host_pointer;

use super::{headless::env_flag_truthy, state::WindowState, types::Vec2};

static NO_CURSOR_LOCK: OnceLock<bool> = OnceLock::new();

/// Whether `UNBOUND_NO_CURSOR_LOCK` (`1`/`true`/`yes`) suppresses OS-level cursor grabbing,
/// hiding, and warping (cached once per process so per-frame paths do zero env lookups).
pub(super) fn no_cursor_lock() -> bool {
    *NO_CURSOR_LOCK.get_or_init(|| env_flag_truthy("UNBOUND_NO_CURSOR_LOCK") == Some(true))
}

/// Unlocked Linux X11 warp applied immediately after ungrabbing the pointer when
/// `Cursor.lockState` unlocks on the same frame as `Mouse.WarpCursorPosition`.
#[derive(Clone, Copy)]
pub(super) struct DeferredX11Warp {
    pub(super) window: host_pointer::PointerWindow,
    pub(super) x: f64,
    pub(super) y: f64,
    pub(super) width: u32,
    pub(super) height: u32,
}

impl std::fmt::Debug for DeferredX11Warp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeferredX11Warp")
            .field("x", &self.x)
            .field("y", &self.y)
            .field("width", &self.width)
            .field("height", &self.height)
            .finish()
    }
}

impl PartialEq for DeferredX11Warp {
    fn eq(&self, other: &Self) -> bool {
        self.x == other.x
            && self.y == other.y
            && self.width == other.width
            && self.height == other.height
    }
}

fn attempt_grab(window: &Window, mode: CursorGrabMode) -> Result<(), winit::error::ExternalError> {
    match mode {
        CursorGrabMode::None => window.set_cursor_grab(CursorGrabMode::None),
        CursorGrabMode::Confined => window
            .set_cursor_grab(CursorGrabMode::Confined)
            .or_else(|_| window.set_cursor_grab(CursorGrabMode::None)),
        CursorGrabMode::Locked => window
            .set_cursor_grab(CursorGrabMode::Locked)
            .or_else(|_| window.set_cursor_grab(CursorGrabMode::Confined)),
    }
}

pub(super) fn set_grab_mode(window: &Window, state: &mut WindowState, mode: CursorGrabMode) {
    if state.grab_mode == mode {
        return;
    }
    if let Err(error) = attempt_grab(window, mode) {
        tracing::warn!("could not set cursor grab mode {mode:?}: {error}");
    } else {
        state.grab_mode = mode;
    }
}

pub(super) fn set_cursor_visible(window: &Window, state: &mut WindowState, visible: bool) {
    if state.cursor_visible != visible {
        window.set_cursor_visible(visible);
        state.cursor_visible = visible;
    }
}

pub(super) fn release_window_cursor(window: &Window, state: &mut WindowState) -> bool {
    let had_grab = state.grab_mode != CursorGrabMode::None;
    let was_hidden = !state.cursor_visible;
    if had_grab {
        set_grab_mode(window, state, CursorGrabMode::None);
    }
    if was_hidden {
        set_cursor_visible(window, state, true);
    }
    had_grab || was_hidden
}

/// Whether the host window may apply OS-level cursor grabbing, hiding, or warping: requires the
/// window to be focused and `UNBOUND_NO_CURSOR_LOCK` to be off.
pub(super) fn allows_os_cursor_control(focused: bool, no_cursor_lock: bool) -> bool {
    focused && !no_cursor_lock
}

/// Hardware cursor visibility: per Unity 6000.0 `CursorLockMode.Locked` documentation, a locked
/// cursor is hidden regardless of `Cursor.visible`; applied on measured Linux X11 6000.0 while
/// unmeasured releases and Wayland retain `cursor.visible`.
pub(super) fn cursor_visible(
    cursor: &unbound_runtime::cursor::CursorState,
    linux_x11_measured: bool,
) -> bool {
    cursor.visible && !(cfg!(target_os = "linux") && linux_x11_measured && cursor.lock == 1)
}

/// Effective OS cursor visibility: keeps the OS cursor visible while the window is unfocused or
/// `UNBOUND_NO_CURSOR_LOCK` is enabled.
pub(super) fn effective_cursor_visible(
    cursor: &unbound_runtime::cursor::CursorState,
    linux_x11_measured: bool,
    focused: bool,
    no_cursor_lock: bool,
) -> bool {
    if !allows_os_cursor_control(focused, no_cursor_lock) {
        return true;
    }
    cursor_visible(cursor, linux_x11_measured)
}

/// Effective OS grab mode: suppresses OS grabbing (`CursorGrabMode::None`) while the window is
/// unfocused or `UNBOUND_NO_CURSOR_LOCK` is enabled.
pub(super) fn effective_grab_mode(
    lock: i32,
    mac_warp_measured: bool,
    linux_warp_measured: bool,
    focused: bool,
    no_cursor_lock: bool,
) -> CursorGrabMode {
    if !allows_os_cursor_control(focused, no_cursor_lock) {
        return CursorGrabMode::None;
    }
    grab_mode(lock, mac_warp_measured, linux_warp_measured)
}

/// Whether `Driver::cursor_released` remains true after recording `cursor`: true when OS cursor
/// control is suppressed (unfocused window or `UNBOUND_NO_CURSOR_LOCK`) and the script asked for
/// a cursor lock or hidden cursor, so click-to-reacquire resumes once focused.
pub(super) fn cursor_released_after_apply(
    cursor: &unbound_runtime::cursor::CursorState,
    focused: bool,
    no_cursor_lock: bool,
) -> bool {
    !allows_os_cursor_control(focused, no_cursor_lock) && (cursor.lock != 0 || !cursor.visible)
}

/// Unity's `CursorLockMode` as a grab mode. On measured macOS (`mac_warp_measured`) and Linux X11
/// (`linux_warp_measured`) Editor Play mode families, cursor confinement is unsupported (Unity
/// 6000.0 `Cursor.lockState`: standalone Windows/Linux players only), so `Confined` maps to
/// `CursorGrabMode::None`; unmeasured releases retain `CursorGrabMode::Confined`.
pub(super) fn grab_mode(
    lock: i32,
    mac_warp_measured: bool,
    linux_warp_measured: bool,
) -> CursorGrabMode {
    match lock {
        1 => CursorGrabMode::Locked,
        2 => {
            #[cfg(target_os = "macos")]
            if mac_warp_measured {
                return CursorGrabMode::None;
            }
            #[cfg(target_os = "linux")]
            if linux_warp_measured {
                return CursorGrabMode::None;
            }
            let _ = (mac_warp_measured, linux_warp_measured);
            CursorGrabMode::Confined
        }
        _ => CursorGrabMode::None,
    }
}

/// The game's cursor on the window: Unity's lock modes as grab modes (X11 confines a locked
/// cursor: its raw motion still reaches the game), the visibility, the image and its hotspot.
#[allow(clippy::too_many_arguments)]
pub(super) fn apply_cursor(
    window: &Window,
    event_loop: &ActiveEventLoop,
    cursor: &unbound_runtime::cursor::CursorState,
    window_state: &mut WindowState,
    mac_warp_measured: bool,
    linux_warp_measured: bool,
    no_cursor_lock: bool,
    cursor_images: &mut CursorImages,
) {
    let focused = window_state.focused;
    set_grab_mode(
        window,
        window_state,
        effective_grab_mode(
            cursor.lock,
            mac_warp_measured,
            linux_warp_measured,
            focused,
            no_cursor_lock,
        ),
    );
    set_cursor_visible(
        window,
        window_state,
        effective_cursor_visible(cursor, linux_warp_measured, focused, no_cursor_lock),
    );
    let icon: Cursor = match &cursor.image {
        None => CursorIcon::Default.into(),
        Some(image) => match cursor_images.get_or_create(image, |img| {
            let width = u16::try_from(img.width)
                .map_err(|_| format!("cursor width {} exceeds u16::MAX", img.width))?;
            let height = u16::try_from(img.height)
                .map_err(|_| format!("cursor height {} exceeds u16::MAX", img.height))?;
            let source = CustomCursor::from_rgba(
                img.rgba.clone(),
                width,
                height,
                img.hotspot.0,
                img.hotspot.1,
            )
            .map_err(|e| e.to_string())?;
            Ok(event_loop.create_custom_cursor(source))
        }) {
            Ok(custom) => custom.into(),
            Err(error) => {
                tracing::warn!("invalid custom cursor image: {error}");
                CursorIcon::Default.into()
            }
        },
    };
    window.set_cursor(icon);
}

/// One system cursor per distinct cursor image (picture and hotspot): a cursor set again (a
/// texture cursor hovered again, an animated cursor's frames cycled) reuses its handle, so the
/// cache holds one entry per distinct cursor and does not grow when cursors repeat.
pub(super) struct CursorImages<T = CustomCursor> {
    images: HashMap<unbound_runtime::cursor::CursorImage, T>,
}

impl<T> Default for CursorImages<T> {
    fn default() -> Self {
        Self {
            images: HashMap::new(),
        }
    }
}

impl<T: Clone> CursorImages<T> {
    pub(super) fn get_or_create(
        &mut self,
        image: &unbound_runtime::cursor::CursorImage,
        create: impl FnOnce(&unbound_runtime::cursor::CursorImage) -> Result<T, String>,
    ) -> Result<T, String> {
        if let Some(existing) = self.images.get(image) {
            return Ok(existing.clone());
        }
        let created = create(image)?;
        self.images.insert(image.clone(), created.clone());
        Ok(created)
    }
}

/// Sums a frame's raw mouse-motion events and removes a macOS Quartz warp-induced displacement
/// once when at least one motion event arrives while locked — whether reported via winit's
/// `DeviceEvent::MouseMotion` stream (including multi-event zero-sum frames) or observed directly
/// on macOS AppKit via `saw_native_motion` (a single zero-delta `NSEvent` dropped by winit) —
/// preserving any genuine physical mouse motion in the frame.
pub(super) fn accumulate_locked_raw_motion(
    events: impl IntoIterator<Item = Vec2>,
    saw_native_motion: bool,
    locked: bool,
    pending_warp_jump: &mut Option<Vec2>,
) -> Vec2 {
    let mut delta = Vec2::ZERO;
    let mut saw_event = saw_native_motion;
    for event_delta in events {
        delta += event_delta;
        saw_event = true;
    }
    if !locked {
        *pending_warp_jump = None;
        return delta;
    }
    if saw_event && let Some(jump) = pending_warp_jump.take() {
        return delta - jump;
    }
    delta
}

/// Resolves the frame's pointer position and whether the host currently knows it:
/// 1. Measured macOS live AppKit query (`host_position`),
/// 2. Winit's in-window cursor position (`window_cursor`),
/// 3. On measured Linux X11 only, unclamped `CursorMoved` (e.g. X11 implicit button-grab drag
///    outside the window where `window_cursor` is `None`),
/// 4. Unlocked host fallback (`unlocked_host_position`, AppKit on unmeasured macOS).
pub(super) fn resolve_pointer_position(
    host_position: Option<(f64, f64)>,
    window_cursor: Option<Vec2>,
    last_cursor_moved: Option<Vec2>,
    linux_x11_measured: bool,
    cursor_locked: bool,
    unlocked_host_position: impl FnOnce() -> Option<(f64, f64)>,
) -> (Option<Vec2>, bool) {
    if let Some((x, y)) = host_position {
        (Some(Vec2::new(x as f32, y as f32)), true)
    } else if let Some(position) = window_cursor {
        (Some(position), true)
    } else if linux_x11_measured && let Some(position) = last_cursor_moved {
        (Some(position), true)
    } else if !cursor_locked && let Some((x, y)) = unlocked_host_position() {
        (Some(Vec2::new(x as f32, y as f32)), true)
    } else {
        (None, false)
    }
}

/// Computes locked physical mouse motion on Linux X11 from the frame's last `CursorMoved` position
/// relative to the landed re-center anchor, returning `Vec2::ZERO` when no motion event arrived or
/// when the event is the synthetic re-centering warp at `anchor`.
pub(super) fn linux_x11_locked_motion(cursor_moved: Option<Vec2>, anchor: Vec2) -> Vec2 {
    match cursor_moved {
        Some(pos) => pos - anchor,
        None => Vec2::ZERO,
    }
}

/// Host-side outcome of applying a `Mouse.WarpCursorPosition` request.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum WarpAction {
    None,
    MacApplied(host_pointer::WarpOutcome),
    LinuxLockedDelta { delta: Vec2, anchor: Vec2 },
    LinuxDeferUnlock(DeferredX11Warp),
}

/// `Mouse.WarpCursorPosition`: Unity's screen coordinates (window pixels from the bottom left).
/// On measured macOS families (`mac_warp_measured && warp.mac_measured`), warps directly through
/// AppKit/CoreGraphics so coordinates outside the window and locked cursors are honored without
/// re-associating a locked cursor (disassociating first on a same-frame lock + warp, and
/// cancelling Quartz's local-event suppression on unlocked warps), returning the host-confirmed
/// post-warp position and Quartz displacement. On measured Linux X11 families
/// (`linux_warp_measured && warp.linux_measured`), warps directly through X11 with floor
/// coordinates (including outside-window targets without warning), synchronizes pointer ungrab
/// on a same-frame unlock before warping, and computes the root-clamped delta while keeping a
/// locked cursor centered. Elsewhere (Wayland and unmeasured release families), winit moves the
/// system's cursor only to a position inside the window; one outside is reported (once) and not
/// applied.
#[allow(clippy::too_many_arguments)]
pub(super) fn warp_cursor(
    window: &Window,
    window_state: &mut WindowState,
    pointer_window: host_pointer::PointerWindow,
    warp: unbound_runtime::cursor::CursorWarp,
    mac_warp_measured: bool,
    linux_warp_measured: bool,
    no_cursor_lock: bool,
    was_locked: bool,
    locked: bool,
    linux_locked_engaged: bool,
    current_mouse: Vec2,
    warned: &mut bool,
) -> WarpAction {
    warp_cursor_with(
        window_state,
        pointer_window,
        warp,
        mac_warp_measured,
        linux_warp_measured,
        no_cursor_lock,
        was_locked,
        locked,
        linux_locked_engaged,
        current_mouse,
        warned,
        |x, y| {
            if let Err(error) = window.set_cursor_position(PhysicalPosition::new(x, y)) {
                tracing::error!("could not set cursor position: {error}");
            }
        },
        |x, y, was_locked, locked| host_pointer::warp(pointer_window, x, y, was_locked, locked),
        |x, y, width, height, locked| {
            host_pointer::x11_warp(pointer_window, x, y, width, height, locked)
        },
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn warp_cursor_with(
    window: &mut WindowState,
    pointer_window: host_pointer::PointerWindow,
    warp: unbound_runtime::cursor::CursorWarp,
    mac_warp_measured: bool,
    linux_warp_measured: bool,
    no_cursor_lock: bool,
    was_locked: bool,
    locked: bool,
    linux_locked_engaged: bool,
    current_mouse: Vec2,
    warned: &mut bool,
    set_window_cursor: impl FnOnce(f64, f64),
    mac_host_warp: impl FnOnce(f64, f64, bool, bool) -> Option<Option<host_pointer::WarpOutcome>>,
    linux_host_warp: impl FnOnce(
        f64,
        f64,
        u32,
        u32,
        bool,
    ) -> Option<Option<host_pointer::X11WarpOutcome>>,
) -> WarpAction {
    if !allows_os_cursor_control(window.focused, no_cursor_lock) {
        return WarpAction::None;
    }
    let [x, y] = warp.position;
    if mac_warp_measured && warp.mac_measured {
        match mac_host_warp(x, y, was_locked, locked) {
            Some(Some(outcome)) => return WarpAction::MacApplied(outcome),
            Some(None) => return WarpAction::None,
            None => {}
        }
    }
    if linux_warp_measured && warp.linux_measured {
        let width = window.physical_width();
        let height = window.physical_height();
        if !locked && was_locked && pointer_window.is_x11() {
            return WarpAction::LinuxDeferUnlock(DeferredX11Warp {
                window: pointer_window,
                x,
                y,
                width,
                height,
            });
        }
        match linux_host_warp(x, y, width, height, locked) {
            Some(Some(outcome)) => {
                if locked {
                    let origin = if was_locked && linux_locked_engaged {
                        outcome.center_in_window
                    } else {
                        (
                            current_mouse.x.floor() as i32,
                            current_mouse.y.floor() as i32,
                        )
                    };
                    let delta = Vec2::new(
                        (outcome.target_in_window.0 - origin.0) as f32,
                        (outcome.target_in_window.1 - origin.1) as f32,
                    );
                    let anchor = Vec2::new(
                        outcome.anchor_in_window.0 as f32,
                        outcome.anchor_in_window.1 as f32,
                    );
                    return WarpAction::LinuxLockedDelta { delta, anchor };
                }
                return WarpAction::None;
            }
            Some(None) => return WarpAction::None,
            None => {}
        }
    }
    let width = f64::from(window.physical_width());
    let height = f64::from(window.physical_height());
    let target = (x, height - y);
    if target.0 >= 0.0 && target.1 >= 0.0 && target.0 < width && target.1 < height {
        window.set_physical_cursor_position(Some(target));
        set_window_cursor(target.0, target.1);
    } else if !*warned {
        *warned = true;
        tracing::warn!(
            "Mouse.WarpCursorPosition({x}, {y}) lies outside the {width}x{height} window: \
             Unbound moves the cursor only within the window, this warp and later ones outside it are ignored"
        );
    }
    WarpAction::None
}
