//! macOS AppKit tablet proximity and point event capture for the Input System `Pen` device
//! (matches the Unity 6000.0.71f1 macOS Editor, `tests/projects/gamepad` `macos_pen.py`).
//!
//! Installs a single AppKit local event monitor once on measured macOS releases so both real
//! tablet events and posted `NSEvent`s (`NSEventTypeTabletProximity`, `NSEventTypeTabletPoint`,
//! and mouse events carrying `NSEventSubtypeTabletPoint` / `NSEventSubtypeTabletProximity`) are
//! captured in strict AppKit dispatch order without interfering with normal AppKit/winit event
//! delivery. On non-macOS targets all entry points are no-ops.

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
/// physical pixels from the top left. Allocation-free on steady-state and idle frames.
pub(crate) fn drain_into(window: PointerWindow, out: &mut Vec<PenEvent>) {
    out.clear();
    #[cfg(target_os = "macos")]
    macos::drain_into(window, out);
    #[cfg(not(target_os = "macos"))]
    let _ = window;
}

/// Schedules a main-runloop pass between frames so `NSApplication`'s queued events (including
/// in-process `postEvent:atStart:` tablet events) are dequeued and dispatched through
/// `-[NSApplication sendEvent:]` in strict FIFO order while winit's `ControlFlow::Poll` timer
/// is active, rather than sitting behind the timer or being removed/reordered out of band.
pub(crate) fn schedule_appkit_drain(window: PointerWindow) {
    #[cfg(target_os = "macos")]
    macos::schedule_appkit_drain(window);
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
    use std::cell::RefCell;
    use std::ffi::{c_char, c_void};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Mutex, Once, OnceLock};
    use unbound_runtime::PenEvent;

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
    pub(super) enum RawPenEvent {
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
    static DRAIN_SCHEDULED: AtomicBool = AtomicBool::new(false);
    static QUEUE: OnceLock<Mutex<Vec<RawPenEvent>>> = OnceLock::new();

    thread_local! {
        static DRAIN_SCRATCH: RefCell<Vec<RawPenEvent>> = RefCell::new(Vec::with_capacity(16));
    }

    fn queue() -> &'static Mutex<Vec<RawPenEvent>> {
        QUEUE.get_or_init(|| Mutex::new(Vec::with_capacity(16)))
    }

    pub(super) fn push_event(event: RawPenEvent) {
        if let Ok(mut q) = queue().lock() {
            q.push(event);
            HAS_EVENTS.store(true, Ordering::Release);
        }
    }

    unsafe extern "C" {
        static _NSConcreteGlobalBlock: c_void;
        static kCFRunLoopDefaultMode: *const c_void;
        fn pthread_main_np() -> std::ffi::c_int;
        fn CFRunLoopGetMain() -> *mut c_void;
        fn CFRunLoopPerformBlock(rl: *mut c_void, mode: *const c_void, block: *const c_void);
        fn CFRunLoopWakeUp(rl: *mut c_void);
    }

    const BLOCK_IS_GLOBAL: i32 = 1 << 28;
    const BLOCK_HAS_SIGNATURE: i32 = 1 << 30;

    #[repr(C)]
    struct BlockDescriptor {
        reserved: usize,
        size: usize,
        signature: *const c_char,
    }
    unsafe impl Sync for BlockDescriptor {}

    fn drain_appkit_events_in_order() {
        DRAIN_SCHEDULED.store(false, Ordering::Release);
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
        const NS_EVENT_MASK_ANY: u64 = u64::MAX;
        const MAX_EVENTS_PER_PASS: usize = 4096;
        let nil_date: *mut AnyObject = std::ptr::null_mut();

        objc2::rc::autoreleasepool(|_| {
            for _ in 0..MAX_EVENTS_PER_PASS {
                let running: bool = unsafe { msg_send![ns_app, isRunning] };
                if !running {
                    break;
                }
                let ev: *mut AnyObject = unsafe {
                    msg_send![
                        ns_app,
                        nextEventMatchingMask: NS_EVENT_MASK_ANY,
                        untilDate: nil_date,
                        inMode: mode,
                        dequeue: true
                    ]
                };
                if ev.is_null() {
                    break;
                }
                let _: () = unsafe { msg_send![ns_app, sendEvent: ev] };
            }
        });
    }

    /// Schedules a zero-allocation `GlobalBlock` on the main runloop's default mode so all queued
    /// AppKit events are dequeued and forwarded to `-[NSApplication sendEvent:]` in strict FIFO
    /// order between frames (outside winit's `BeforeWaiting` handler).
    pub(super) fn schedule_appkit_drain(window: PointerWindow) {
        let has_view = matches!(window, PointerWindow::AppKit(ptr) if !ptr.is_null());
        if !has_view || unsafe { pthread_main_np() } == 0 {
            return;
        }
        if DRAIN_SCHEDULED.swap(true, Ordering::AcqRel) {
            return;
        }

        #[repr(C)]
        struct VoidGlobalBlock {
            isa: *const c_void,
            flags: i32,
            reserved: i32,
            invoke: unsafe extern "C" fn(*mut c_void),
            descriptor: *const BlockDescriptor,
        }
        unsafe impl Sync for VoidGlobalBlock {}

        unsafe extern "C" fn invoke_drain(_block: *mut c_void) {
            drain_appkit_events_in_order();
        }

        static DESCRIPTOR: BlockDescriptor = BlockDescriptor {
            reserved: 0,
            size: std::mem::size_of::<VoidGlobalBlock>(),
            signature: c"v8@?0".as_ptr(),
        };
        static BLOCK: VoidGlobalBlock = VoidGlobalBlock {
            isa: &raw const _NSConcreteGlobalBlock,
            flags: BLOCK_IS_GLOBAL | BLOCK_HAS_SIGNATURE,
            reserved: 0,
            invoke: invoke_drain,
            descriptor: &raw const DESCRIPTOR,
        };

        unsafe {
            let rl = CFRunLoopGetMain();
            if rl.is_null() {
                DRAIN_SCHEDULED.store(false, Ordering::Release);
                return;
            }
            CFRunLoopPerformBlock(
                rl,
                kCFRunLoopDefaultMode,
                (&raw const BLOCK).cast::<c_void>(),
            );
            CFRunLoopWakeUp(rl);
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
            #[repr(C)]
            struct GlobalBlock {
                isa: *const c_void,
                flags: i32,
                reserved: i32,
                invoke: unsafe extern "C" fn(*mut c_void, *mut AnyObject) -> *mut AnyObject,
                descriptor: *const BlockDescriptor,
            }
            unsafe impl Sync for GlobalBlock {}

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

    pub(super) fn drain_into(window: PointerWindow, out: &mut Vec<PenEvent>) {
        if !HAS_EVENTS.load(Ordering::Acquire) {
            return;
        }
        let view = match window {
            PointerWindow::AppKit(ptr) => ptr.cast::<AnyObject>(),
            PointerWindow::None => std::ptr::null_mut(),
        };
        DRAIN_SCRATCH.with(|cell| {
            let mut scratch = cell.borrow_mut();
            scratch.clear();
            {
                let Ok(mut q) = queue().lock() else {
                    return;
                };
                std::mem::swap(&mut *q, &mut *scratch);
                HAS_EVENTS.store(false, Ordering::Release);
            }
            if scratch.is_empty() {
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

                out.reserve(scratch.len());
                for ev in scratch.iter() {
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
                                let in_window: NSPoint = unsafe {
                                    msg_send![ns_window, convertPointFromScreen: on_screen]
                                };
                                let none: *mut AnyObject = std::ptr::null_mut();
                                let in_view: NSPoint = unsafe {
                                    msg_send![view, convertPoint: in_window, fromView: none]
                                };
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
            scratch.clear();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    static TEST_QUEUE_LOCK: Mutex<()> = Mutex::new(());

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
        let _guard = TEST_QUEUE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut clear = Vec::new();
        drain_into(PointerWindow::None, &mut clear);
        let mut out = vec![make_proximity_event(true, 1)];
        drain_into(PointerWindow::None, &mut out);
        assert!(out.is_empty());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn queue_grows_beyond_256_without_dropping_trailing_transitions() {
        let _guard = TEST_QUEUE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut drain = Vec::new();
        drain_into(PointerWindow::None, &mut drain);
        for i in 0..398 {
            macos::push_event(macos::RawPenEvent::Point {
                screen_x: i as f64,
                screen_y: 10.0,
                delta_x: 0.0,
                delta_y: 0.0,
                tilt_x: 0.0,
                tilt_y: 0.0,
                pressure: 0.5,
                rotation: 0.0,
                button_mask: 1,
            });
        }
        macos::push_event(macos::RawPenEvent::Point {
            screen_x: 398.0,
            screen_y: 10.0,
            delta_x: 0.0,
            delta_y: 0.0,
            tilt_x: 0.0,
            tilt_y: 0.0,
            pressure: 0.0,
            rotation: 0.0,
            button_mask: 0,
        });
        macos::push_event(macos::RawPenEvent::Proximity {
            entering: false,
            pointing_device_type: 1,
        });

        drain_into(PointerWindow::None, &mut drain);
        assert_eq!(drain.len(), 400);
        assert_eq!(drain[0].pos_x, 0.0);
        assert_eq!(drain[397].pos_x, 397.0);
        assert_eq!(drain[398].kind, PenEvent::KIND_POINT);
        assert_eq!(drain[398].flags, 0);
        assert_eq!(drain[399].kind, PenEvent::KIND_PROXIMITY);
        assert_eq!(drain[399].flags, 0);
    }
}
