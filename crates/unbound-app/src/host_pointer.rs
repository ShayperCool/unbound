//! The system pointer's position relative to the game window, read from the window system when
//! winit has none (before the pointer first moves over the window, and while it is outside it), on
//! macOS: the macOS Editor's Input System reads the system cursor in the Game view's coordinates
//! from its second frame on, moved or not, also outside the view (Unity 6000.0.71f1,
//! tests/projects/initialpointer). The Linux Editor's mouse waits for the pointer to move, as winit
//! does, so there nothing is asked. Positions are the window's physical pixels from its top left,
//! not clamped.

/// The window a position or warp is asked for: its AppKit view (macOS) or X11 window ID (Linux).
#[derive(Clone, Copy)]
pub(crate) enum PointerWindow {
    #[cfg(target_os = "macos")]
    AppKit(*mut std::ffi::c_void),
    #[cfg(target_os = "linux")]
    X11(u32),
    #[allow(dead_code)]
    None,
}

impl PointerWindow {
    pub(crate) fn is_x11(self) -> bool {
        #[cfg(target_os = "linux")]
        {
            matches!(self, PointerWindow::X11(_))
        }
        #[cfg(not(target_os = "linux"))]
        {
            false
        }
    }

    pub(crate) fn of(window: &winit::window::Window) -> Self {
        use wgpu::rwh::HasWindowHandle as _;
        match window.window_handle().ok().map(|handle| handle.as_raw()) {
            #[cfg(target_os = "macos")]
            Some(wgpu::rwh::RawWindowHandle::AppKit(appkit)) => {
                PointerWindow::AppKit(appkit.ns_view.as_ptr())
            }
            #[cfg(target_os = "linux")]
            Some(wgpu::rwh::RawWindowHandle::Xlib(xlib)) if xlib.window != 0 => {
                PointerWindow::X11(xlib.window as u32)
            }
            #[cfg(target_os = "linux")]
            Some(wgpu::rwh::RawWindowHandle::Xcb(xcb)) => PointerWindow::X11(xcb.window.get()),
            _ => PointerWindow::None,
        }
    }
}

/// The pointer in the window's physical pixels from its top left, or None where it is not asked
/// (Linux, no window). Called on the main thread (AppKit).
pub(crate) fn position(window: PointerWindow) -> Option<(f64, f64)> {
    match window {
        #[cfg(target_os = "macos")]
        PointerWindow::AppKit(view) => appkit_position(view),
        #[cfg(target_os = "linux")]
        PointerWindow::X11(_) => None,
        PointerWindow::None => None,
    }
}

/// Result of a host-side macOS cursor warp.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct WarpOutcome {
    /// Post-warp cursor position in window physical pixels from the top left.
    pub(crate) landed_pixels: (f64, f64),
    /// Warp displacement `(new_qx - old_qx, new_qy - old_qy)` in Quartz display points (right and
    /// down), matching AppKit `NSEvent.deltaX`/`deltaY` coordinates.
    pub(crate) quartz_jump: (f64, f64),
}

/// Result of a host-side Linux X11 cursor warp.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct X11WarpOutcome {
    /// Target position in window physical pixels from the top left after X11 floor conversion and
    /// clamping to the X11 root screen bounds.
    pub(crate) target_in_window: (i32, i32),
    /// Window center `(width / 2, height / 2)` in window physical pixels from the top left.
    #[allow(dead_code)]
    pub(crate) center_in_window: (i32, i32),
    /// Actual root-clamped window-relative coordinate where the locked re-centering warp landed
    /// (equals `center_in_window` when the window center lies on-screen, or the nearest on-screen
    /// root coordinate when the window is partially off-screen).
    #[allow(dead_code)]
    pub(crate) anchor_in_window: (i32, i32),
}

/// Moves the system pointer to Unity's window coordinates (`x`, `y` in physical pixels from the
/// window's bottom left) on macOS via AppKit/CoreGraphics, allowing coordinates outside the window
/// (matches the macOS Unity 6000.0.71f1 Editor, `tests/projects/inputplatform` `macos_warp.py`).
/// When transitioning into `locked` on the same frame (`locked && !was_locked`), disassociates
/// mouse movement from the cursor before warping so Quartz warps while locked; when `locked` is
/// false, cancels Quartz's default local-event suppression interval via
/// `CGAssociateMouseAndMouseCursorPosition(true)`. Returns `None` on platforms that do not use
/// this path (Linux, no window). Called on the main thread (AppKit).
pub(crate) fn warp(
    window: PointerWindow,
    x: f64,
    y: f64,
    was_locked: bool,
    locked: bool,
) -> Option<Option<WarpOutcome>> {
    match window {
        #[cfg(target_os = "macos")]
        PointerWindow::AppKit(view) => Some(appkit_warp(view, x, y, was_locked, locked)),
        #[cfg(target_os = "linux")]
        PointerWindow::X11(_) => {
            let _ = (x, y, was_locked, locked);
            None
        }
        PointerWindow::None => {
            let _ = (x, y, was_locked, locked);
            None
        }
    }
}

/// Converts Unity window coordinates (`x`, `y` in physical pixels from the bottom left) to X11
/// window-relative integer pixels from the top left using floor rounding (matches the Linux X11
/// Unity 6000.0.71f1 Editor, `tests/projects/inputplatform` `linux_warp.py`).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn unity_pixels_to_x11_window_pixels(x: f64, y: f64, window_height: f64) -> (i32, i32) {
    let clamp_i32 = |v: f64| -> i32 {
        let floored = v.floor();
        if floored <= f64::from(i32::MIN) {
            i32::MIN
        } else if floored >= f64::from(i32::MAX) {
            i32::MAX
        } else {
            floored as i32
        }
    };
    (clamp_i32(x), clamp_i32(window_height - y))
}

/// Clamps a window-relative X11 target coordinate to the X11 root screen `[0, root_w-1] x [0, root_h-1]`,
/// returning the landed window-relative coordinate and the clamped root-screen coordinate.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn clamp_x11_target_to_root(
    dst_in_window: (i32, i32),
    window_root_origin: (i32, i32),
    root_size: (u16, u16),
) -> ((i32, i32), (i16, i16)) {
    let max_x = i64::from(root_size.0.saturating_sub(1));
    let max_y = i64::from(root_size.1.saturating_sub(1));
    let root_x = (i64::from(window_root_origin.0) + i64::from(dst_in_window.0)).clamp(0, max_x);
    let root_y = (i64::from(window_root_origin.1) + i64::from(dst_in_window.1)).clamp(0, max_y);
    let clamped_in_window = (
        (root_x - i64::from(window_root_origin.0)).clamp(i64::from(i32::MIN), i64::from(i32::MAX))
            as i32,
        (root_y - i64::from(window_root_origin.1)).clamp(i64::from(i32::MIN), i64::from(i32::MAX))
            as i32,
    );
    (clamped_in_window, (root_x as i16, root_y as i16))
}

/// Locked cursor center in window physical pixels from the top left.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn x11_locked_center(window_width: u32, window_height: u32) -> (i32, i32) {
    ((window_width / 2) as i32, (window_height / 2) as i32)
}

/// Moves the X11 pointer on Linux (matches the Linux X11 Unity 6000.0.71f1 Editor,
/// `tests/projects/inputplatform` `linux_warp.py`). When `locked` is false, warps the OS pointer to
/// the floored target (including outside-window targets, clamped only to the X11 root screen);
/// when `locked` is true, computes the root-clamped target while keeping the OS pointer centered in
/// the window. Returns `None` on Wayland or non-Linux platforms.
pub(crate) fn x11_warp(
    window: PointerWindow,
    x: f64,
    y: f64,
    window_width: u32,
    window_height: u32,
    locked: bool,
) -> Option<Option<X11WarpOutcome>> {
    match window {
        #[cfg(target_os = "linux")]
        PointerWindow::X11(window_id) => Some(x11_warp_impl(
            window_id,
            x,
            y,
            window_width,
            window_height,
            locked,
        )),
        _ => {
            let _ = (x, y, window_width, window_height, locked);
            None
        }
    }
}

/// Re-centers the X11 pointer at the window's locked center `(window_width / 2, window_height / 2)`.
pub(crate) fn x11_recenter(
    window: PointerWindow,
    window_width: u32,
    window_height: u32,
) -> Option<(i32, i32)> {
    match window {
        #[cfg(target_os = "linux")]
        PointerWindow::X11(window_id) => x11_recenter_impl(window_id, window_width, window_height),
        _ => {
            let _ = (window_width, window_height);
            None
        }
    }
}

#[cfg(target_os = "linux")]
static X11_CONNECTION: std::sync::Mutex<Option<(x11rb::rust_connection::RustConnection, usize)>> =
    std::sync::Mutex::new(None);

#[cfg(target_os = "linux")]
fn with_x11<T>(
    f: impl FnOnce(&x11rb::rust_connection::RustConnection, usize) -> anyhow::Result<T>,
) -> Option<T> {
    let mut guard = X11_CONNECTION.lock().unwrap();
    if guard.is_none() {
        match x11rb::connect(None) {
            Ok(conn) => *guard = Some(conn),
            Err(error) => {
                tracing::warn!("X11 pointer connection unavailable: {error:#}");
                return None;
            }
        }
    }
    let (conn, screen_num) = guard.as_ref()?;
    match f(conn, *screen_num) {
        Ok(value) => Some(value),
        Err(error) => {
            tracing::warn!("X11 pointer request failed: {error:#}");
            *guard = None;
            None
        }
    }
}

#[cfg(target_os = "linux")]
fn x11_warp_impl(
    window_id: u32,
    x: f64,
    y: f64,
    window_width: u32,
    window_height: u32,
    locked: bool,
) -> Option<X11WarpOutcome> {
    use x11rb::connection::Connection as _;
    use x11rb::protocol::xproto::ConnectionExt as _;

    with_x11(|conn, screen_num| {
        let screen = &conn.setup().roots[screen_num];
        let root = screen.root;
        let root_size = (screen.width_in_pixels, screen.height_in_pixels);
        let origin = conn.translate_coordinates(window_id, root, 0, 0)?.reply()?;
        let window_root_origin = (i32::from(origin.dst_x), i32::from(origin.dst_y));
        let dst_in_window = unity_pixels_to_x11_window_pixels(x, y, f64::from(window_height));
        let (target_in_window, target_root) =
            clamp_x11_target_to_root(dst_in_window, window_root_origin, root_size);
        let center_in_window = x11_locked_center(window_width, window_height);
        let (anchor_in_window, center_root) =
            clamp_x11_target_to_root(center_in_window, window_root_origin, root_size);
        let warp_root = if locked { center_root } else { target_root };
        conn.warp_pointer(x11rb::NONE, root, 0, 0, 0, 0, warp_root.0, warp_root.1)?;
        conn.flush()?;
        // Synchronize with the X server so the resulting MotionNotify/LeaveNotify reaches the
        // window's event queue before the next frame begins.
        let _ = conn.query_pointer(window_id)?.reply()?;
        Ok(X11WarpOutcome {
            target_in_window,
            center_in_window,
            anchor_in_window,
        })
    })
}

#[cfg(target_os = "linux")]
fn x11_recenter_impl(window_id: u32, window_width: u32, window_height: u32) -> Option<(i32, i32)> {
    use x11rb::connection::Connection as _;
    use x11rb::protocol::xproto::ConnectionExt as _;

    with_x11(|conn, screen_num| {
        let screen = &conn.setup().roots[screen_num];
        let root = screen.root;
        let root_size = (screen.width_in_pixels, screen.height_in_pixels);
        let origin = conn.translate_coordinates(window_id, root, 0, 0)?.reply()?;
        let window_root_origin = (i32::from(origin.dst_x), i32::from(origin.dst_y));
        let center = x11_locked_center(window_width, window_height);
        let (clamped_center, center_root) =
            clamp_x11_target_to_root(center, window_root_origin, root_size);
        conn.warp_pointer(x11rb::NONE, root, 0, 0, 0, 0, center_root.0, center_root.1)?;
        conn.flush()?;
        let _ = conn.query_pointer(window_id)?.reply()?;
        Ok(clamped_center)
    })
}

/// Applies a Quartz cursor warp with the required association state:
/// - `locked && !was_locked`: disassociate before warping (same-frame lock + warp)
/// - `locked && was_locked`: warp while already disassociated without re-associating
/// - `!locked`: warp, then re-associate (`true`) to cancel Quartz's local-event suppression interval
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn perform_quartz_warp(
    old_quartz: (f64, f64),
    target_quartz: (f64, f64),
    was_locked: bool,
    locked: bool,
    cg_warp: impl FnOnce(f64, f64) -> i32,
    mut cg_associate: impl FnMut(bool) -> i32,
    read_actual_quartz: impl FnOnce() -> (f64, f64),
) -> Result<(f64, f64), i32> {
    if locked && !was_locked {
        let status = cg_associate(false);
        if status != 0 {
            return Err(status);
        }
    }
    let status = cg_warp(target_quartz.0, target_quartz.1);
    if status != 0 {
        return Err(status);
    }
    if !locked {
        let _ = cg_associate(true);
    }
    let actual = read_actual_quartz();
    Ok((actual.0 - old_quartz.0, actual.1 - old_quartz.1))
}

/// A point in a view's coordinates (points; from the bottom left unless the view is flipped) as
/// physical pixels from the top left.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn view_point_to_pixels(
    x: f64,
    y: f64,
    view_height: f64,
    flipped: bool,
    scale: f64,
) -> (f64, f64) {
    let from_top = if flipped { y } else { view_height - y };
    (x * scale, from_top * scale)
}

/// A point in Unity's window coordinates (physical pixels from the bottom left) as a point in an
/// AppKit view's coordinates (points; from the bottom left unless the view is flipped).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn unity_pixels_to_view_point(
    x: f64,
    y: f64,
    view_height: f64,
    flipped: bool,
    scale: f64,
) -> (f64, f64) {
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let vx = x / scale;
    let from_bottom = y / scale;
    let vy = if flipped {
        view_height - from_bottom
    } else {
        from_bottom
    };
    (vx, vy)
}

/// AppKit global screen coordinates (points from the primary display's bottom left) as Quartz
/// global display coordinates (points from the primary display's top left).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn appkit_screen_to_quartz(
    screen_x: f64,
    screen_y: f64,
    main_display_height: f64,
) -> (f64, f64) {
    (screen_x, main_display_height - screen_y)
}

/// Number of native mouse-motion events (`MouseMoved` / `*MouseDragged`) observed by AppKit
/// on macOS, including events whose `deltaX`/`deltaY` are both zero (which winit drops before
/// emitting `DeviceEvent::MouseMotion`). Returns `0` on platforms that do not install a monitor.
pub(crate) fn native_mouse_motion_count() -> u64 {
    #[cfg(target_os = "macos")]
    {
        NATIVE_MOUSE_MOTION_COUNT.load(std::sync::atomic::Ordering::Relaxed)
    }
    #[cfg(not(target_os = "macos"))]
    {
        0
    }
}

#[cfg(target_os = "macos")]
static NATIVE_MOUSE_MOTION_COUNT: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);

#[cfg(target_os = "macos")]
fn ensure_mouse_motion_monitor() {
    use objc2::msg_send;
    use objc2::runtime::{AnyClass, AnyObject};
    use std::ffi::{c_char, c_void};
    use std::sync::Once;

    static INSTALL: Once = Once::new();
    INSTALL.call_once(|| {
        // NSEventTypeMouseMoved (5) | LeftMouseDragged (6) | RightMouseDragged (7) |
        // OtherMouseDragged (27) — the exact event types winit forwards as MouseMotion.
        const MOTION_MASK: u64 = (1u64 << 5) | (1u64 << 6) | (1u64 << 7) | (1u64 << 27);
        const BLOCK_IS_GLOBAL: i32 = 1 << 28;
        const BLOCK_HAS_SIGNATURE: i32 = 1 << 30;

        #[repr(C)]
        struct BlockDescriptor {
            reserved: usize,
            size: usize,
            signature: *const c_char,
        }
        unsafe impl Sync for BlockDescriptor {}

        #[repr(C)]
        struct GlobalBlock {
            isa: *const c_void,
            flags: i32,
            reserved: i32,
            invoke: unsafe extern "C" fn(*mut c_void, *mut AnyObject) -> *mut AnyObject,
            descriptor: *const BlockDescriptor,
        }
        unsafe impl Sync for GlobalBlock {}

        unsafe extern "C" {
            static _NSConcreteGlobalBlock: c_void;
        }

        unsafe extern "C" fn on_mouse_motion(
            _block: *mut c_void,
            event: *mut AnyObject,
        ) -> *mut AnyObject {
            NATIVE_MOUSE_MOTION_COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            event
        }

        static DESCRIPTOR: BlockDescriptor = BlockDescriptor {
            reserved: 0,
            size: std::mem::size_of::<GlobalBlock>(),
            signature: c"@16@?0@8".as_ptr(),
        };
        static BLOCK: GlobalBlock = GlobalBlock {
            isa: &raw const _NSConcreteGlobalBlock,
            flags: BLOCK_IS_GLOBAL | BLOCK_HAS_SIGNATURE,
            reserved: 0,
            invoke: on_mouse_motion,
            descriptor: &raw const DESCRIPTOR,
        };

        #[repr(transparent)]
        struct BlockPtr(*const c_void);

        unsafe impl objc2::encode::Encode for BlockPtr {
            const ENCODING: objc2::encode::Encoding = objc2::encode::Encoding::Block;
        }

        if let Some(event_class) = AnyClass::get(c"NSEvent") {
            let _: *mut AnyObject = unsafe {
                msg_send![
                    event_class,
                    addLocalMonitorForEventsMatchingMask: MOTION_MASK,
                    handler: BlockPtr((&raw const BLOCK).cast::<c_void>())
                ]
            };
        }
    });
}

#[cfg(target_os = "macos")]
fn appkit_warp(
    view: *mut std::ffi::c_void,
    x: f64,
    y: f64,
    was_locked: bool,
    locked: bool,
) -> Option<WarpOutcome> {
    use objc2::msg_send;
    use objc2::runtime::{AnyClass, AnyObject};
    use objc2_foundation::{NSPoint, NSRect, NSSize};

    ensure_mouse_motion_monitor();

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGPoint {
        x: f64,
        y: f64,
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGSize {
        width: f64,
        height: f64,
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGRect {
        origin: CGPoint,
        size: CGSize,
    }
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGMainDisplayID() -> u32;
        fn CGDisplayBounds(display: u32) -> CGRect;
        fn CGWarpMouseCursorPosition(new_cursor_position: CGPoint) -> i32;
        fn CGAssociateMouseAndMouseCursorPosition(connected: bool) -> i32;
    }

    let raw_view = view;
    let view = view.cast::<AnyObject>();
    if view.is_null() {
        return None;
    }
    objc2::rc::autoreleasepool(|_| {
        let window: *mut AnyObject = unsafe { msg_send![view, window] };
        if window.is_null() {
            return None;
        }
        static NS_EVENT: std::sync::OnceLock<Option<&'static AnyClass>> =
            std::sync::OnceLock::new();
        let event_class = (*NS_EVENT.get_or_init(|| AnyClass::get(c"NSEvent")))?;
        let main_height = unsafe { CGDisplayBounds(CGMainDisplayID()) }.size.height;
        let read_quartz = || {
            let pt: NSPoint = unsafe { msg_send![event_class, mouseLocation] };
            appkit_screen_to_quartz(pt.x, pt.y, main_height)
        };
        let old_quartz = read_quartz();

        let bounds: NSRect = unsafe { msg_send![view, bounds] };
        let flipped: bool = unsafe { msg_send![view, isFlipped] };
        let scale: f64 = unsafe { msg_send![window, backingScaleFactor] };
        let (vx, vy) = unity_pixels_to_view_point(x, y, bounds.size.height, flipped, scale);
        let none: *mut AnyObject = std::ptr::null_mut();
        let in_window: NSPoint =
            unsafe { msg_send![view, convertPoint: NSPoint::new(vx, vy), toView: none] };
        let screen_rect: NSRect = unsafe {
            msg_send![
                window,
                convertRectToScreen: NSRect::new(in_window, NSSize::new(1.0, 1.0))
            ]
        };
        let target_quartz =
            appkit_screen_to_quartz(screen_rect.origin.x, screen_rect.origin.y, main_height);
        let quartz_jump = match perform_quartz_warp(
            old_quartz,
            target_quartz,
            was_locked,
            locked,
            |qx, qy| unsafe { CGWarpMouseCursorPosition(CGPoint { x: qx, y: qy }) },
            |connected| unsafe { CGAssociateMouseAndMouseCursorPosition(connected) },
            read_quartz,
        ) {
            Ok(jump) => jump,
            Err(status) => {
                tracing::warn!(
                    "Mouse.WarpCursorPosition({x}, {y}): CGWarpMouseCursorPosition failed with status {status}"
                );
                return None;
            }
        };
        let landed_pixels =
            appkit_position(raw_view).unwrap_or((x, bounds.size.height * scale - y));
        Some(WarpOutcome {
            landed_pixels,
            quartz_jump,
        })
    })
}

#[cfg(target_os = "macos")]
fn appkit_position(view: *mut std::ffi::c_void) -> Option<(f64, f64)> {
    use objc2::msg_send;
    use objc2::runtime::{AnyClass, AnyObject};
    use objc2_foundation::{NSPoint, NSRect};
    let view = view.cast::<AnyObject>();
    if view.is_null() {
        return None;
    }
    objc2::rc::autoreleasepool(|_| {
        let window: *mut AnyObject = unsafe { msg_send![view, window] };
        if window.is_null() {
            return None;
        }
        // Looked up once: asked every frame while the pointer is outside the window.
        static NS_EVENT: std::sync::OnceLock<Option<&'static AnyClass>> =
            std::sync::OnceLock::new();
        let event_class = (*NS_EVENT.get_or_init(|| AnyClass::get(c"NSEvent")))?;
        let on_screen: NSPoint = unsafe { msg_send![event_class, mouseLocation] };
        let in_window: NSPoint = unsafe { msg_send![window, convertPointFromScreen: on_screen] };
        let none: *mut AnyObject = std::ptr::null_mut();
        let in_view: NSPoint = unsafe { msg_send![view, convertPoint: in_window, fromView: none] };
        let bounds: NSRect = unsafe { msg_send![view, bounds] };
        let flipped: bool = unsafe { msg_send![view, isFlipped] };
        let scale: f64 = unsafe { msg_send![window, backingScaleFactor] };
        Some(view_point_to_pixels(
            in_view.x,
            in_view.y,
            bounds.size.height,
            flipped,
            scale,
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::{
        appkit_screen_to_quartz, clamp_x11_target_to_root, perform_quartz_warp,
        unity_pixels_to_view_point, unity_pixels_to_x11_window_pixels, view_point_to_pixels,
        x11_locked_center,
    };

    #[test]
    fn x11_floor_conversion_and_root_clamping_match_measured_rules() {
        // Exact integer and fractional targets (positive and negative) floor in X11 top-left space.
        assert_eq!(
            unity_pixels_to_x11_window_pixels(120.0, 80.0, 360.0),
            (120, 280)
        );
        assert_eq!(
            unity_pixels_to_x11_window_pixels(180.1, 110.1, 360.0),
            (180, 249)
        );
        assert_eq!(
            unity_pixels_to_x11_window_pixels(180.9, 110.9, 360.0),
            (180, 249)
        );
        assert_eq!(
            unity_pixels_to_x11_window_pixels(-40.1, -30.1, 360.0),
            (-41, 390)
        );
        assert_eq!(
            unity_pixels_to_x11_window_pixels(-40.9, -30.9, 360.0),
            (-41, 390)
        );
        assert_eq!(
            unity_pixels_to_x11_window_pixels(680.0, 400.0, 360.0),
            (680, -40)
        );
        // Extreme finite coordinates saturate cleanly without wraparound.
        assert_eq!(
            unity_pixels_to_x11_window_pixels(1e20, -1e20, 360.0),
            (i32::MAX, i32::MAX)
        );
        assert_eq!(
            unity_pixels_to_x11_window_pixels(-1e20, 1e20, 360.0),
            (i32::MIN, i32::MIN)
        );

        // Root screen clamping allows outside-window coordinates within the desktop and clamps
        // targets beyond the root screen to [0, root_w-1] x [0, root_h-1].
        assert_eq!(
            clamp_x11_target_to_root((-40, 280), (300, 150), (1920, 1080)),
            ((-40, 280), (260, 430))
        );
        assert_eq!(
            clamp_x11_target_to_root((-500, 280), (300, 150), (1920, 1080)),
            ((-300, 280), (0, 430))
        );
        assert_eq!(
            clamp_x11_target_to_root((5000, 5000), (300, 150), (1920, 1080)),
            ((1619, 929), (1919, 1079))
        );
        assert_eq!(x11_locked_center(640, 360), (320, 180));
        assert_eq!(x11_locked_center(1200, 680), (600, 340));
    }

    #[test]
    fn view_points_become_pixels_from_the_top_left() {
        // An unflipped view 360 points high at a 2x backing scale.
        assert_eq!(
            view_point_to_pixels(10.0, 350.0, 360.0, false, 2.0),
            (20.0, 20.0)
        );
        // Outside the view (left of it and above it) the values go below 0, not clamped.
        assert_eq!(
            view_point_to_pixels(-5.0, 370.0, 360.0, false, 1.0),
            (-5.0, -10.0)
        );
        // A flipped view counts from the top already.
        assert_eq!(
            view_point_to_pixels(10.0, 30.0, 360.0, true, 2.0),
            (20.0, 60.0)
        );
    }

    #[test]
    fn unity_pixels_round_trip_through_view_points_at_1x_and_2x() {
        for (scale, flipped) in [(1.0, false), (1.0, true), (2.0, false), (2.0, true)] {
            let physical_height = 360.0;
            let view_height = physical_height / scale;
            for (ux, uy) in [
                (0.0, 0.0),
                (120.0, 80.0),
                (640.0, 360.0),
                (-40.0, 80.0),
                (120.0, -30.0),
                (680.0, 400.0),
            ] {
                let (vx, vy) = unity_pixels_to_view_point(ux, uy, view_height, flipped, scale);
                let (px, py_from_top) = view_point_to_pixels(vx, vy, view_height, flipped, scale);
                let py_unity = physical_height - py_from_top;
                assert!(
                    (px - ux).abs() < 1e-9 && (py_unity - uy).abs() < 1e-9,
                    "scale={scale} flipped={flipped} target=({ux},{uy}) -> view=({vx},{vy}) -> back=({px},{py_unity})"
                );
            }
        }
    }

    #[test]
    fn appkit_screen_y_flips_relative_to_primary_display_height() {
        // Primary display 1440pt tall: AppKit y=0 (bottom) maps to Quartz y=1440; y=1440 (top) -> 0.
        assert_eq!(appkit_screen_to_quartz(100.0, 0.0, 1440.0), (100.0, 1440.0));
        assert_eq!(appkit_screen_to_quartz(100.0, 1440.0, 1440.0), (100.0, 0.0));
        // Secondary display offset left/above primary keeps the same primary-height flip.
        assert_eq!(
            appkit_screen_to_quartz(-320.0, 1600.0, 1440.0),
            (-320.0, -160.0)
        );
    }

    #[test]
    fn quartz_warp_respects_unlocked_settled_locked_and_same_frame_lock_transitions() {
        let ops = std::cell::RefCell::new(Vec::new());
        let jump_unlocked = perform_quartz_warp(
            (100.0, 200.0),
            (250.0, 120.0),
            false,
            false,
            |_, _| {
                ops.borrow_mut().push("warp");
                0
            },
            |connected| {
                ops.borrow_mut()
                    .push(if connected { "assoc 1" } else { "assoc 0" });
                0
            },
            || (250.0, 120.0),
        )
        .unwrap();
        assert_eq!(jump_unlocked, (150.0, -80.0));
        assert_eq!(*ops.borrow(), vec!["warp", "assoc 1"]);

        // Same-frame transition unlocked -> locked disassociates BEFORE warping, never re-associates.
        ops.borrow_mut().clear();
        let jump_same_frame_lock = perform_quartz_warp(
            (250.0, 120.0),
            (210.0, 160.0),
            false,
            true,
            |_, _| {
                ops.borrow_mut().push("warp");
                0
            },
            |connected| {
                ops.borrow_mut()
                    .push(if connected { "assoc 1" } else { "assoc 0" });
                0
            },
            || (210.0, 160.0),
        )
        .unwrap();
        assert_eq!(jump_same_frame_lock, (-40.0, 40.0));
        assert_eq!(*ops.borrow(), vec!["assoc 0", "warp"]);

        // Settled locked warp does not touch association.
        ops.borrow_mut().clear();
        let jump_locked = perform_quartz_warp(
            (210.0, 160.0),
            (180.0, 300.0),
            true,
            true,
            |_, _| {
                ops.borrow_mut().push("warp");
                0
            },
            |connected| {
                ops.borrow_mut()
                    .push(if connected { "assoc 1" } else { "assoc 0" });
                0
            },
            || (180.0, 300.0),
        )
        .unwrap();
        assert_eq!(jump_locked, (-30.0, 140.0));
        assert_eq!(*ops.borrow(), vec!["warp"]);

        // Same-frame unlock + warp re-associates after warping (also cancelling suppression).
        ops.borrow_mut().clear();
        let jump_unlock = perform_quartz_warp(
            (180.0, 300.0),
            (120.0, 200.0),
            true,
            false,
            |_, _| {
                ops.borrow_mut().push("warp");
                0
            },
            |connected| {
                ops.borrow_mut()
                    .push(if connected { "assoc 1" } else { "assoc 0" });
                0
            },
            || (120.0, 200.0),
        )
        .unwrap();
        assert_eq!(jump_unlock, (-60.0, -100.0));
        assert_eq!(*ops.borrow(), vec!["warp", "assoc 1"]);

        // Failing warp or pre-warp disassociate aborts cleanly without trailing re-association.
        ops.borrow_mut().clear();
        let err = perform_quartz_warp(
            (0.0, 0.0),
            (10.0, 10.0),
            false,
            false,
            |_, _| -1,
            |connected| {
                ops.borrow_mut()
                    .push(if connected { "assoc 1" } else { "assoc 0" });
                0
            },
            || (10.0, 10.0),
        );
        assert_eq!(err, Err(-1));
        assert!(ops.borrow().is_empty());

        let err_disassoc = perform_quartz_warp(
            (0.0, 0.0),
            (10.0, 10.0),
            false,
            true,
            |_, _| {
                ops.borrow_mut().push("warp");
                0
            },
            |_| -2,
            || (10.0, 10.0),
        );
        assert_eq!(err_disassoc, Err(-2));
        assert!(ops.borrow().is_empty());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn mouse_motion_monitor_installs_with_valid_objc_block_signature() {
        // Exercises objc2's debug-build Objective-C type-encoding verification against AppKit's
        // live `+[NSEvent addLocalMonitorForEventsMatchingMask:handler:]` method signature (`@?`).
        super::ensure_mouse_motion_monitor();
        let _ = super::native_mouse_motion_count();
    }
}
