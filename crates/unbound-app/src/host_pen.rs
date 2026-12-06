//! macOS AppKit tablet proximity and point event capture for the Input System `Pen` device
//! (matches the Unity 6000.0.71f1 macOS Editor, `tests/projects/gamepad` `macos_pen.py`).
//!
//! Installs a single AppKit local event monitor once on measured macOS releases so both real
//! tablet events and posted `NSEvent`s (`NSEventTypeTabletProximity`, `NSEventTypeTabletPoint`,
//! and mouse events carrying `NSEventSubtypeTabletPoint` / `NSEventSubtypeTabletProximity`) are
//! captured without interfering with AppKit/winit event delivery. On non-macOS targets all entry
//! points are no-ops.

use crate::host_pointer::PointerWindow;
use unbound_runtime::PenEvent;

/// `NSPointingDeviceTypeEraser` in AppKit (`NSEvent.h`).
const NS_POINTING_DEVICE_TYPE_ERASER: u64 = 3;

/// Builds a managed-ready proximity [`PenEvent`].
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn make_proximity_event(entering: bool, pointing_device_type: u64) -> PenEvent {
    PenEvent {
        kind: PenEvent::KIND_PROXIMITY,
        flags: u32::from(entering),
        extra: i32::from(pointing_device_type == NS_POINTING_DEVICE_TYPE_ERASER),
        ..Default::default()
    }
}

/// Builds a managed-ready tablet point [`PenEvent`] from window-relative top-left physical pixels
/// and AppKit tablet fields (matches the Unity 6000.0.71f1 macOS Editor: `delta` scaled by
/// `(0.25, -0.25)`, `tilt.y` negated, `twist = rotation / 360.0`).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn make_point_event(
    pos: (f64, f64),
    delta: (f64, f64),
    tilt: (f64, f64),
    pressure: f32,
    rotation_deg: f32,
    button_mask: u64,
) -> PenEvent {
    PenEvent {
        kind: PenEvent::KIND_POINT,
        flags: button_mask as u32,
        extra: 0,
        pos_x: pos.0 as f32,
        pos_y: pos.1 as f32,
        delta_x: (delta.0 * 0.25) as f32,
        delta_y: (delta.1 * -0.25) as f32,
        tilt_x: tilt.0 as f32,
        tilt_y: -(tilt.1 as f32),
        pressure,
        twist: rotation_deg / 360.0,
    }
}

/// Installs the macOS AppKit tablet event monitor once. Must be called on the main thread.
pub(crate) fn ensure_monitor() {
    #[cfg(target_os = "macos")]
    macos::ensure_monitor();
}

/// Drains captured tablet events into `out`, converting Cocoa screen points into the window's
/// physical pixels from the top left. Allocation-free when no tablet events arrived.
pub(crate) fn drain_into(window: PointerWindow, out: &mut Vec<PenEvent>) {
    out.clear();
    #[cfg(target_os = "macos")]
    macos::drain_into(window, out);
    #[cfg(not(target_os = "macos"))]
    let _ = window;
}

#[cfg(target_os = "macos")]
mod macos {
    use super::{make_point_event, make_proximity_event};
    use crate::host_pointer::{PointerWindow, view_point_to_pixels};
    use objc2::msg_send;
    use objc2::runtime::{AnyClass, AnyObject};
    use objc2_foundation::{NSPoint, NSRect, NSSize};
    use std::ffi::{c_char, c_void};
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::{Mutex, Once, OnceLock};
    use unbound_runtime::PenEvent;

    const MAX_QUEUED_EVENTS: usize = 256;

    const NS_EVENT_TYPE_LEFT_MOUSE_DOWN: u64 = 1;
    const NS_EVENT_TYPE_LEFT_MOUSE_UP: u64 = 2;
    const NS_EVENT_TYPE_RIGHT_MOUSE_DOWN: u64 = 3;
    const NS_EVENT_TYPE_RIGHT_MOUSE_UP: u64 = 4;
    const NS_EVENT_TYPE_MOUSE_MOVED: u64 = 5;
    const NS_EVENT_TYPE_LEFT_MOUSE_DRAGGED: u64 = 6;
    const NS_EVENT_TYPE_RIGHT_MOUSE_DRAGGED: u64 = 7;
    const NS_EVENT_TYPE_TABLET_POINT: u64 = 23;
    const NS_EVENT_TYPE_TABLET_PROXIMITY: u64 = 24;
    const NS_EVENT_TYPE_OTHER_MOUSE_DOWN: u64 = 25;
    const NS_EVENT_TYPE_OTHER_MOUSE_UP: u64 = 26;
    const NS_EVENT_TYPE_OTHER_MOUSE_DRAGGED: u64 = 27;

    const NS_EVENT_SUBTYPE_TABLET_POINT: i16 = 1;
    const NS_EVENT_SUBTYPE_TABLET_PROXIMITY: i16 = 2;

    #[derive(Clone, Copy)]
    enum RawPenEvent {
        Proximity {
            entering: bool,
            pointing_device_type: u64,
        },
        Point {
            screen_x: f64,
            screen_y: f64,
            delta_x: f64,
            delta_y: f64,
            tilt_x: f64,
            tilt_y: f64,
            pressure: f32,
            rotation: f32,
            button_mask: u64,
        },
    }

    static HAS_EVENTS: AtomicBool = AtomicBool::new(false);
    static CAPTURE_SEQ: AtomicU64 = AtomicU64::new(0);
    static QUEUE: OnceLock<Mutex<Vec<RawPenEvent>>> = OnceLock::new();

    fn queue() -> &'static Mutex<Vec<RawPenEvent>> {
        QUEUE.get_or_init(|| Mutex::new(Vec::with_capacity(16)))
    }

    fn push_event(event: RawPenEvent) {
        if let Ok(mut q) = queue().lock() {
            if q.len() < MAX_QUEUED_EVENTS {
                q.push(event);
                HAS_EVENTS.store(true, Ordering::Release);
            }
        }
        CAPTURE_SEQ.fetch_add(1, Ordering::Relaxed);
    }

    /// Pumps queued AppKit tablet events (`TabletProximity`, `TabletPoint`, and `MouseMoved`
    /// carrying tablet point/proximity subtypes) that may sit in `NSApplication`'s event queue
    /// while winit's `ControlFlow::Poll` runloop timer spins. Uses a private runloop mode (neither
    /// `NSDefaultRunLoopMode` nor `NSRunLoopCommonModes`) so `nextEventMatchingMask:` can never
    /// execute winit's runloop observers, timers, or queued event closures re-entrantly.
    fn pump_pending_tablet_events() {
        static NS_APP_CLASS: OnceLock<Option<&'static AnyClass>> = OnceLock::new();
        static PRIVATE_MODE: OnceLock<usize> = OnceLock::new();
        let Some(app_class) = *NS_APP_CLASS.get_or_init(|| AnyClass::get(c"NSApplication")) else {
            return;
        };
        let ns_app: *mut AnyObject = unsafe { msg_send![app_class, sharedApplication] };
        if ns_app.is_null() {
            return;
        }
        let mode = *PRIVATE_MODE.get_or_init(|| {
            let Some(ns_string) = AnyClass::get(c"NSString") else {
                return 0;
            };
            let s: *mut AnyObject = unsafe {
                msg_send![ns_string, stringWithUTF8String: c"UnboundPenEventMode".as_ptr()]
            };
            if s.is_null() {
                return 0;
            }
            let retained: *mut AnyObject = unsafe { msg_send![s, retain] };
            retained as usize
        }) as *mut AnyObject;
        if mode.is_null() {
            return;
        }
        const TABLET_DIRECT_MASK: u64 =
            (1u64 << NS_EVENT_TYPE_TABLET_POINT) | (1u64 << NS_EVENT_TYPE_TABLET_PROXIMITY);
        const MOUSE_MOVED_MASK: u64 = 1u64 << NS_EVENT_TYPE_MOUSE_MOVED;
        const COMBINED_MASK: u64 = TABLET_DIRECT_MASK | MOUSE_MOVED_MASK;
        let nil_date: *mut AnyObject = std::ptr::null_mut();

        // Drain tablet events in strict queue order while leaving regular MouseMoved events
        // untouched for winit. If a regular MouseMoved sits at the head of the queue, fall
        // through to drain any direct tablet events behind it.
        let mut saw_regular_mouse_move = false;
        for _ in 0..MAX_QUEUED_EVENTS {
            let peek: *mut AnyObject = unsafe {
                msg_send![
                    ns_app,
                    nextEventMatchingMask: COMBINED_MASK,
                    untilDate: nil_date,
                    inMode: mode,
                    dequeue: false
                ]
            };
            if peek.is_null() {
                break;
            }
            let ev_type: u64 = unsafe { msg_send![peek, type] };
            let dequeue_mask = if ev_type == NS_EVENT_TYPE_TABLET_POINT
                || ev_type == NS_EVENT_TYPE_TABLET_PROXIMITY
            {
                TABLET_DIRECT_MASK
            } else {
                let subtype: i16 = unsafe { msg_send![peek, subtype] };
                if subtype != NS_EVENT_SUBTYPE_TABLET_POINT
                    && subtype != NS_EVENT_SUBTYPE_TABLET_PROXIMITY
                {
                    saw_regular_mouse_move = true;
                    break;
                }
                MOUSE_MOVED_MASK
            };
            let before = CAPTURE_SEQ.load(Ordering::Relaxed);
            let ev: *mut AnyObject = unsafe {
                msg_send![
                    ns_app,
                    nextEventMatchingMask: dequeue_mask,
                    untilDate: nil_date,
                    inMode: mode,
                    dequeue: true
                ]
            };
            if ev.is_null() {
                break;
            }
            if CAPTURE_SEQ.load(Ordering::Relaxed) == before {
                unsafe { capture_ns_event(ev) };
            }
        }

        if saw_regular_mouse_move {
            for _ in 0..MAX_QUEUED_EVENTS {
                let before = CAPTURE_SEQ.load(Ordering::Relaxed);
                let ev: *mut AnyObject = unsafe {
                    msg_send![
                        ns_app,
                        nextEventMatchingMask: TABLET_DIRECT_MASK,
                        untilDate: nil_date,
                        inMode: mode,
                        dequeue: true
                    ]
                };
                if ev.is_null() {
                    break;
                }
                if CAPTURE_SEQ.load(Ordering::Relaxed) == before {
                    unsafe { capture_ns_event(ev) };
                }
            }
        }
    }

    unsafe fn capture_ns_event(event: *mut AnyObject) {
        if event.is_null() {
            return;
        }
        let ev_type: u64 = unsafe { msg_send![event, type] };
        let subtype: i16 =
            if ev_type == NS_EVENT_TYPE_TABLET_PROXIMITY || ev_type == NS_EVENT_TYPE_TABLET_POINT {
                0
            } else {
                unsafe { msg_send![event, subtype] }
            };
        let is_proximity = ev_type == NS_EVENT_TYPE_TABLET_PROXIMITY
            || subtype == NS_EVENT_SUBTYPE_TABLET_PROXIMITY;
        if is_proximity {
            let entering: bool = unsafe { msg_send![event, isEnteringProximity] };
            let pointing_device_type: u64 = unsafe { msg_send![event, pointingDeviceType] };
            push_event(RawPenEvent::Proximity {
                entering,
                pointing_device_type,
            });
            return;
        }

        let is_point =
            ev_type == NS_EVENT_TYPE_TABLET_POINT || subtype == NS_EVENT_SUBTYPE_TABLET_POINT;
        if !is_point {
            return;
        }

        let loc: NSPoint = unsafe { msg_send![event, locationInWindow] };
        let ev_win: *mut AnyObject = unsafe { msg_send![event, window] };
        let screen_pt = if !ev_win.is_null() {
            let rect: NSRect = unsafe {
                msg_send![
                    ev_win,
                    convertRectToScreen: NSRect::new(loc, NSSize::new(1.0, 1.0))
                ]
            };
            rect.origin
        } else {
            loc
        };

        // AppKit throws NSInternalInconsistencyException if deltaX/deltaY are queried on a
        // standalone NSEventTypeTabletPoint; only mouse events with tablet-point subtype carry them.
        let (delta_x, delta_y) = if ev_type == NS_EVENT_TYPE_TABLET_POINT {
            (0.0, 0.0)
        } else {
            let dx: f64 = unsafe { msg_send![event, deltaX] };
            let dy: f64 = unsafe { msg_send![event, deltaY] };
            (dx, dy)
        };
        let pressure: f32 = unsafe { msg_send![event, pressure] };
        let rotation: f32 = unsafe { msg_send![event, rotation] };
        let tilt: NSPoint = unsafe { msg_send![event, tilt] };
        let button_mask: u64 = unsafe { msg_send![event, buttonMask] };

        push_event(RawPenEvent::Point {
            screen_x: screen_pt.x,
            screen_y: screen_pt.y,
            delta_x,
            delta_y,
            tilt_x: tilt.x,
            tilt_y: tilt.y,
            pressure,
            rotation,
            button_mask,
        });
    }

    pub(super) fn ensure_monitor() {
        static INSTALL: Once = Once::new();
        INSTALL.call_once(|| {
            const MASK: u64 = (1u64 << NS_EVENT_TYPE_LEFT_MOUSE_DOWN)
                | (1u64 << NS_EVENT_TYPE_LEFT_MOUSE_UP)
                | (1u64 << NS_EVENT_TYPE_RIGHT_MOUSE_DOWN)
                | (1u64 << NS_EVENT_TYPE_RIGHT_MOUSE_UP)
                | (1u64 << NS_EVENT_TYPE_MOUSE_MOVED)
                | (1u64 << NS_EVENT_TYPE_LEFT_MOUSE_DRAGGED)
                | (1u64 << NS_EVENT_TYPE_RIGHT_MOUSE_DRAGGED)
                | (1u64 << NS_EVENT_TYPE_TABLET_POINT)
                | (1u64 << NS_EVENT_TYPE_TABLET_PROXIMITY)
                | (1u64 << NS_EVENT_TYPE_OTHER_MOUSE_DOWN)
                | (1u64 << NS_EVENT_TYPE_OTHER_MOUSE_UP)
                | (1u64 << NS_EVENT_TYPE_OTHER_MOUSE_DRAGGED);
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

            unsafe extern "C" fn on_event(
                _block: *mut c_void,
                event: *mut AnyObject,
            ) -> *mut AnyObject {
                unsafe { capture_ns_event(event) };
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
                invoke: on_event,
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
                        addLocalMonitorForEventsMatchingMask: MASK,
                        handler: BlockPtr((&raw const BLOCK).cast::<c_void>())
                    ]
                };
            }
        });
    }

    unsafe extern "C" {
        fn pthread_main_np() -> std::ffi::c_int;
    }

    pub(super) fn drain_into(window: PointerWindow, out: &mut Vec<PenEvent>) {
        let view = match window {
            PointerWindow::AppKit(ptr) => ptr.cast::<AnyObject>(),
            PointerWindow::None => std::ptr::null_mut(),
        };
        if !view.is_null() && unsafe { pthread_main_np() } != 0 {
            objc2::rc::autoreleasepool(|_| pump_pending_tablet_events());
        }
        if !HAS_EVENTS.load(Ordering::Acquire) {
            return;
        }
        let mut raw = [RawPenEvent::Proximity {
            entering: false,
            pointing_device_type: 0,
        }; MAX_QUEUED_EVENTS];
        let count = {
            let Ok(mut q) = queue().lock() else {
                return;
            };
            let n = q.len().min(MAX_QUEUED_EVENTS);
            raw[..n].copy_from_slice(&q[..n]);
            q.clear();
            HAS_EVENTS.store(false, Ordering::Release);
            n
        };
        if count == 0 {
            return;
        }
        objc2::rc::autoreleasepool(|_| {
            let (ns_window, bounds_height, flipped, scale) = if !view.is_null() {
                let w: *mut AnyObject = unsafe { msg_send![view, window] };
                if !w.is_null() {
                    let bounds: NSRect = unsafe { msg_send![view, bounds] };
                    let flipped: bool = unsafe { msg_send![view, isFlipped] };
                    let scale: f64 = unsafe { msg_send![w, backingScaleFactor] };
                    (w, bounds.size.height, flipped, scale)
                } else {
                    (std::ptr::null_mut(), 0.0, false, 1.0)
                }
            } else {
                (std::ptr::null_mut(), 0.0, false, 1.0)
            };

            for ev in &raw[..count] {
                match *ev {
                    RawPenEvent::Proximity {
                        entering,
                        pointing_device_type,
                    } => {
                        out.push(make_proximity_event(entering, pointing_device_type));
                    }
                    RawPenEvent::Point {
                        screen_x,
                        screen_y,
                        delta_x,
                        delta_y,
                        tilt_x,
                        tilt_y,
                        pressure,
                        rotation,
                        button_mask,
                    } => {
                        let pos = if !ns_window.is_null() {
                            let on_screen = NSPoint::new(screen_x, screen_y);
                            let in_window: NSPoint =
                                unsafe { msg_send![ns_window, convertPointFromScreen: on_screen] };
                            let none: *mut AnyObject = std::ptr::null_mut();
                            let in_view: NSPoint =
                                unsafe { msg_send![view, convertPoint: in_window, fromView: none] };
                            view_point_to_pixels(
                                in_view.x,
                                in_view.y,
                                bounds_height,
                                flipped,
                                scale,
                            )
                        } else {
                            (screen_x, screen_y)
                        };
                        out.push(make_point_event(
                            pos,
                            (delta_x, delta_y),
                            (tilt_x, tilt_y),
                            pressure,
                            rotation,
                            button_mask,
                        ));
                    }
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proximity_event_tracks_enter_and_eraser_device_type() {
        let enter_pen = make_proximity_event(true, 1);
        assert_eq!(enter_pen.kind, PenEvent::KIND_PROXIMITY);
        assert_eq!(enter_pen.flags, 1);
        assert_eq!(enter_pen.extra, 0);

        let enter_eraser = make_proximity_event(true, NS_POINTING_DEVICE_TYPE_ERASER);
        assert_eq!(enter_eraser.kind, PenEvent::KIND_PROXIMITY);
        assert_eq!(enter_eraser.flags, 1);
        assert_eq!(enter_eraser.extra, 1);

        let leave_eraser = make_proximity_event(false, NS_POINTING_DEVICE_TYPE_ERASER);
        assert_eq!(leave_eraser.kind, PenEvent::KIND_PROXIMITY);
        assert_eq!(leave_eraser.flags, 0);
        assert_eq!(leave_eraser.extra, 1);
    }

    #[test]
    fn point_event_scales_delta_negates_tilt_y_and_normalizes_twist() {
        let ev = make_point_event((320.0, 180.0), (8.0, -4.0), (0.25, -0.5), 0.75, 90.0, 7);
        assert_eq!(ev.kind, PenEvent::KIND_POINT);
        assert_eq!(ev.flags, 7);
        assert_eq!(ev.extra, 0);
        assert_eq!(ev.pos_x, 320.0);
        assert_eq!(ev.pos_y, 180.0);
        assert_eq!(ev.delta_x, 2.0);
        assert_eq!(ev.delta_y, 1.0);
        assert_eq!(ev.tilt_x, 0.25);
        assert_eq!(ev.tilt_y, 0.5);
        assert_eq!(ev.pressure, 0.75);
        assert_eq!(ev.twist, 0.25);
    }

    #[test]
    fn drain_clears_output_without_events() {
        let mut out = vec![make_proximity_event(true, 1)];
        drain_into(PointerWindow::None, &mut out);
        assert!(out.is_empty());
    }
}
