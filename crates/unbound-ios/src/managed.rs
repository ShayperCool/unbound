//! Bridge between `libunbound_ios.a` and the NativeAOT managed host (`libunbound_managed.a`),
//! plus live iOS display metrics, touch snapshots, and `os_log`/`NSLog` routing.
use std::collections::VecDeque;
use std::ffi::{CString, c_char};
use std::sync::{Mutex, OnceLock};

/// Blittable device & screen metrics passed from `UnityAppController.mm` to `Unbound.IosHost`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct IosDeviceMetrics {
    pub system_version_utf8: *const c_char,
    pub machine_model_utf8: *const c_char,
    pub vendor_identifier_utf8: *const c_char,
    pub low_power_mode: i32,
    pub ios_app_on_mac: i32,
    pub runs_on_simulator: i32,
    pub screen_width: i32,
    pub screen_height: i32,
    pub screen_dpi: f32,
    pub safe_area_x: f32,
    pub safe_area_y: f32,
    pub safe_area_width: f32,
    pub safe_area_height: f32,
    pub screen_orientation: i32,
}

/// Blittable single touch point matching `Unbound.IosHost.IosTouchPoint`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct IosTouchPoint {
    pub finger_id: i32,
    pub pos_x: f32,
    pub pos_y: f32,
    pub raw_pos_x: f32,
    pub raw_pos_y: f32,
    pub delta_x: f32,
    pub delta_y: f32,
    pub delta_time: f32,
    pub tap_count: i32,
    pub phase: i32,
    pub pressure: f32,
    pub max_pressure: f32,
    pub radius: f32,
    pub radius_variance: f32,
    pub touch_type: i32,
}

/// Blittable per-frame screen/power/touch state matching `Unbound.IosHost.IosFrameState`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct IosFrameState {
    pub screen_width: i32,
    pub screen_height: i32,
    pub screen_dpi: f32,
    pub safe_area_x: f32,
    pub safe_area_y: f32,
    pub safe_area_width: f32,
    pub safe_area_height: f32,
    pub screen_orientation: i32,
    pub low_power_mode: i32,
    pub touches: *const IosTouchPoint,
    pub touch_count: i32,
}

pub type ManagedBootFn = unsafe extern "C" fn(
    *const c_char,
    *const c_char,
    *const c_char,
    *const IosDeviceMetrics,
) -> i32;
pub type ManagedTickFn = unsafe extern "C" fn(f64, *const IosFrameState) -> i32;
pub type ManagedSendMessageFn =
    unsafe extern "C" fn(*const c_char, *const c_char, *const c_char) -> i32;
pub type ManagedLifecycleFn = unsafe extern "C" fn(i32, *const c_char);
pub type ManagedShutdownFn = unsafe extern "C" fn();
pub type NativeLogSinkFn = unsafe extern "C" fn(i32, *const c_char);

/// Function pointer table registered by `UnityAppController.mm` when `libunbound_managed.a` is linked.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct IosManagedHooks {
    pub boot: Option<ManagedBootFn>,
    pub tick: Option<ManagedTickFn>,
    pub send_message: Option<ManagedSendMessageFn>,
    pub lifecycle: Option<ManagedLifecycleFn>,
    pub shutdown: Option<ManagedShutdownFn>,
}

#[derive(Debug, Clone)]
struct FrameSnapshot {
    screen_width: i32,
    screen_height: i32,
    screen_dpi: f32,
    safe_area_x: f32,
    safe_area_y: f32,
    safe_area_width: f32,
    safe_area_height: f32,
    screen_orientation: i32,
    low_power_mode: i32,
    touches: Vec<IosTouchPoint>,
}

impl Default for FrameSnapshot {
    fn default() -> Self {
        Self {
            screen_width: 1179,
            screen_height: 2556,
            screen_dpi: 460.0,
            safe_area_x: 0.0,
            safe_area_y: 0.0,
            safe_area_width: 1179.0,
            safe_area_height: 2556.0,
            screen_orientation: 1, // Portrait
            low_power_mode: 0,
            touches: Vec::new(),
        }
    }
}

struct ManagedBridgeState {
    hooks: IosManagedHooks,
    booted: bool,
    native_log_sink: Option<NativeLogSinkFn>,
    snapshot: FrameSnapshot,
    pending_touch_frames: VecDeque<Vec<IosTouchPoint>>,
}

impl Default for ManagedBridgeState {
    fn default() -> Self {
        Self {
            hooks: IosManagedHooks::default(),
            booted: false,
            native_log_sink: None,
            snapshot: FrameSnapshot::default(),
            pending_touch_frames: VecDeque::new(),
        }
    }
}

static BRIDGE: OnceLock<Mutex<ManagedBridgeState>> = OnceLock::new();

fn bridge() -> &'static Mutex<ManagedBridgeState> {
    BRIDGE.get_or_init(|| Mutex::new(ManagedBridgeState::default()))
}

/// Registers an Objective-C/iOS `os_log`/`NSLog` sink for native & managed log lines.
pub fn set_native_log_sink(sink: Option<NativeLogSinkFn>) {
    let mut state = bridge()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    state.native_log_sink = sink;
}

/// Emits a line to the registered iOS `os_log`/`NSLog` sink if installed.
pub fn emit_native_log(level: i32, text: &str) {
    let sink = bridge()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .native_log_sink;
    if let Some(cb) = sink
        && let Ok(cstr) = CString::new(text.replace('\0', " "))
    {
        unsafe { cb(level, cstr.as_ptr()) };
    }
}

/// Registers the NativeAOT managed runtime hooks.
pub fn register_hooks(hooks: IosManagedHooks) {
    let mut state = bridge()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    state.hooks = hooks;
}

/// Returns `true` if managed hooks have been registered and booted.
pub fn is_booted() -> bool {
    bridge()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .booted
}

/// Boots the registered NativeAOT managed runtime.
///
/// # Safety
/// Pointer arguments must be valid NUL-terminated UTF-8 strings (or null) and `metrics` must be
/// valid if non-null.
pub unsafe fn boot_managed(
    data_dir: *const c_char,
    docs_dir: *const c_char,
    cache_dir: *const c_char,
    metrics: *const IosDeviceMetrics,
) -> i32 {
    let boot_fn = {
        let mut state = bridge()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !metrics.is_null() {
            let m = unsafe { *metrics };
            if m.screen_width > 0 && m.screen_height > 0 {
                state.snapshot.screen_width = m.screen_width;
                state.snapshot.screen_height = m.screen_height;
            }
            if m.screen_dpi > 0.0 {
                state.snapshot.screen_dpi = m.screen_dpi;
            }
            if m.safe_area_width > 0.0 && m.safe_area_height > 0.0 {
                state.snapshot.safe_area_x = m.safe_area_x;
                state.snapshot.safe_area_y = m.safe_area_y;
                state.snapshot.safe_area_width = m.safe_area_width;
                state.snapshot.safe_area_height = m.safe_area_height;
            }
            state.snapshot.screen_orientation = m.screen_orientation;
            state.snapshot.low_power_mode = m.low_power_mode;
        }
        state.hooks.boot
    };

    let Some(boot) = boot_fn else {
        return 0;
    };

    let rc = unsafe { boot(data_dir, docs_dir, cache_dir, metrics) };
    if rc == 0 {
        let mut state = bridge()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.booted = true;
    }
    rc
}

/// Updates cached display metrics from `UnityAppController`.
#[allow(clippy::too_many_arguments)]
pub fn update_display_metrics(
    width: i32,
    height: i32,
    dpi: f32,
    safe_x: f32,
    safe_y: f32,
    safe_w: f32,
    safe_h: f32,
    orientation: i32,
    low_power_mode: i32,
) {
    let mut state = bridge()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if width > 0 && height > 0 {
        state.snapshot.screen_width = width;
        state.snapshot.screen_height = height;
    }
    if dpi > 0.0 {
        state.snapshot.screen_dpi = dpi;
    }
    if safe_w > 0.0 && safe_h > 0.0 {
        state.snapshot.safe_area_x = safe_x;
        state.snapshot.safe_area_y = safe_y;
        state.snapshot.safe_area_width = safe_w;
        state.snapshot.safe_area_height = safe_h;
    }
    if orientation != 0 {
        state.snapshot.screen_orientation = orientation;
    }
    state.snapshot.low_power_mode = low_power_mode;
}

/// Queues or updates the active touches snapshot.
///
/// If UIKit delivers both `Began` (0) and `Ended`/`Canceled` (3/4) before the next `CADisplayLink`
/// tick (common for fast taps), both snapshots are queued in order so Unity's `EventSystem` always
/// observes `TouchPhase.Began` on one frame and `TouchPhase.Ended` on the next frame.
pub fn set_touches(touches: &[IosTouchPoint]) {
    let mut state = bridge()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let has_edge = |list: &[IosTouchPoint]| {
        list.iter()
            .any(|t| t.phase == 0 || t.phase == 3 || t.phase == 4)
    };
    let push_new = match state.pending_touch_frames.back() {
        Some(last) => (has_edge(last) || has_edge(touches)) && state.pending_touch_frames.len() < 8,
        None => true,
    };
    if push_new {
        state.pending_touch_frames.push_back(touches.to_vec());
    } else if let Some(last) = state.pending_touch_frames.back_mut() {
        *last = touches.to_vec();
    }
}

/// Advances the managed runtime by one frame (`Start`, `FixedUpdate`, `Update`, `Coroutines`, `LateUpdate`).
pub fn tick_managed(delta_time: f64) -> i32 {
    let (tick_fn, snapshot) = {
        let mut state = bridge()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !state.booted {
            return 0;
        }
        let tick = state.hooks.tick;
        if let Some(next_touches) = state.pending_touch_frames.pop_front() {
            state.snapshot.touches = next_touches;
        }
        let snap = state.snapshot.clone();
        // Ended (3) and Canceled (4) touches live for a single frame in Unity; Began (0) / Moved (1)
        // transition to Stationary (2) with zero delta on subsequent frames until UIKit sends an update.
        state
            .snapshot
            .touches
            .retain(|t| t.phase != 3 && t.phase != 4);
        for t in &mut state.snapshot.touches {
            if t.phase == 0 || t.phase == 1 {
                t.phase = 2;
                t.delta_x = 0.0;
                t.delta_y = 0.0;
            }
        }
        (tick, snap)
    };

    let Some(tick) = tick_fn else {
        return 0;
    };

    let frame = IosFrameState {
        screen_width: snapshot.screen_width,
        screen_height: snapshot.screen_height,
        screen_dpi: snapshot.screen_dpi,
        safe_area_x: snapshot.safe_area_x,
        safe_area_y: snapshot.safe_area_y,
        safe_area_width: snapshot.safe_area_width,
        safe_area_height: snapshot.safe_area_height,
        screen_orientation: snapshot.screen_orientation,
        low_power_mode: snapshot.low_power_mode,
        touches: if snapshot.touches.is_empty() {
            std::ptr::null()
        } else {
            snapshot.touches.as_ptr()
        },
        touch_count: snapshot.touches.len() as i32,
    };

    unsafe { tick(delta_time, &frame) }
}

/// Dispatches a `UnitySendMessage(obj, method, msg)` item into the managed runtime.
pub fn dispatch_send_message(obj: &str, method: &str, msg: &str) -> bool {
    let send_fn = {
        let state = bridge()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !state.booted {
            return false;
        }
        state.hooks.send_message
    };
    let Some(cb) = send_fn else {
        return false;
    };
    if let (Ok(c_obj), Ok(c_method), Ok(c_msg)) =
        (CString::new(obj), CString::new(method), CString::new(msg))
    {
        unsafe { cb(c_obj.as_ptr(), c_method.as_ptr(), c_msg.as_ptr()) != 0 }
    } else {
        false
    }
}

/// Forwards a `UIApplicationDelegate` lifecycle event into the managed runtime.
pub fn dispatch_lifecycle(code: i32, payload: Option<&str>) {
    let lifecycle_fn = {
        let state = bridge()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !state.booted {
            return;
        }
        state.hooks.lifecycle
    };
    let Some(cb) = lifecycle_fn else {
        return;
    };
    match payload.and_then(|s| CString::new(s).ok()) {
        Some(cstr) => unsafe { cb(code, cstr.as_ptr()) },
        None => unsafe { cb(code, std::ptr::null()) },
    }
}

/// Shuts down the managed runtime (`OnApplicationQuit`).
pub fn shutdown_managed() {
    let shutdown_fn = {
        let mut state = bridge()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !state.booted {
            return;
        }
        state.booted = false;
        state.pending_touch_frames.clear();
        state.snapshot.touches.clear();
        state.hooks.shutdown
    };
    if let Some(cb) = shutdown_fn {
        unsafe { cb() };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CStr;
    use std::sync::atomic::{AtomicI32, Ordering};

    static TEST_LOCK: Mutex<()> = Mutex::new(());
    static BOOT_CALLS: AtomicI32 = AtomicI32::new(0);
    static TICK_CALLS: AtomicI32 = AtomicI32::new(0);
    static MSG_CALLS: AtomicI32 = AtomicI32::new(0);
    static SHUTDOWN_CALLS: AtomicI32 = AtomicI32::new(0);

    unsafe extern "C" fn fake_boot(
        _data: *const c_char,
        _docs: *const c_char,
        _cache: *const c_char,
        _metrics: *const IosDeviceMetrics,
    ) -> i32 {
        BOOT_CALLS.fetch_add(1, Ordering::SeqCst);
        0
    }

    unsafe extern "C" fn fake_tick(_dt: f64, frame: *const IosFrameState) -> i32 {
        let f = unsafe { &*frame };
        assert_eq!(f.screen_width, 1179);
        assert_eq!(f.touch_count, 1);
        TICK_CALLS.fetch_add(1, Ordering::SeqCst);
        0
    }

    unsafe extern "C" fn fake_send(
        obj: *const c_char,
        method: *const c_char,
        msg: *const c_char,
    ) -> i32 {
        let o = unsafe { CStr::from_ptr(obj) }.to_str().unwrap();
        let m = unsafe { CStr::from_ptr(method) }.to_str().unwrap();
        let p = unsafe { CStr::from_ptr(msg) }.to_str().unwrap();
        assert_eq!(o, "Bootstrap");
        assert_eq!(m, "OnNativeCallback");
        assert_eq!(p, "ok_from_objc");
        MSG_CALLS.fetch_add(1, Ordering::SeqCst);
        1
    }

    unsafe extern "C" fn fake_shutdown() {
        SHUTDOWN_CALLS.fetch_add(1, Ordering::SeqCst);
    }

    #[test]
    fn managed_hooks_boot_tick_send_and_shutdown() {
        let _guard = TEST_LOCK.lock().unwrap();
        BOOT_CALLS.store(0, Ordering::SeqCst);
        TICK_CALLS.store(0, Ordering::SeqCst);
        MSG_CALLS.store(0, Ordering::SeqCst);
        SHUTDOWN_CALLS.store(0, Ordering::SeqCst);

        register_hooks(IosManagedHooks {
            boot: Some(fake_boot),
            tick: Some(fake_tick),
            send_message: Some(fake_send),
            lifecycle: None,
            shutdown: Some(fake_shutdown),
        });
        unsafe {
            assert_eq!(
                boot_managed(
                    c"/tmp/Data".as_ptr(),
                    c"/tmp/Docs".as_ptr(),
                    c"/tmp/Cache".as_ptr(),
                    std::ptr::null(),
                ),
                0
            );
        }
        assert!(is_booted());
        update_display_metrics(1179, 2556, 460.0, 0.0, 102.0, 1179.0, 2277.0, 1, 0);
        set_touches(&[IosTouchPoint {
            finger_id: 1,
            pos_x: 100.0,
            pos_y: 200.0,
            phase: 3, // Ended: delivered once, then cleared.
            ..Default::default()
        }]);
        assert_eq!(tick_managed(1.0 / 60.0), 0);
        assert!(dispatch_send_message(
            "Bootstrap",
            "OnNativeCallback",
            "ok_from_objc"
        ));
        shutdown_managed();
        assert!(!is_booted());
        assert_eq!(BOOT_CALLS.load(Ordering::SeqCst), 1);
        assert_eq!(TICK_CALLS.load(Ordering::SeqCst), 1);
        assert_eq!(MSG_CALLS.load(Ordering::SeqCst), 1);
        assert_eq!(SHUTDOWN_CALLS.load(Ordering::SeqCst), 1);
    }

    static OBSERVED_PHASES: Mutex<Vec<i32>> = Mutex::new(Vec::new());

    unsafe extern "C" fn record_touch_phase_tick(_dt: f64, frame: *const IosFrameState) -> i32 {
        let f = unsafe { &*frame };
        let mut phases = OBSERVED_PHASES.lock().unwrap();
        if f.touch_count == 0 {
            phases.push(-1);
        } else {
            let slice = unsafe { std::slice::from_raw_parts(f.touches, f.touch_count as usize) };
            phases.push(slice[0].phase);
        }
        0
    }

    #[test]
    fn quick_tap_preserves_began_and_ended_across_consecutive_ticks() {
        let _guard = TEST_LOCK.lock().unwrap();
        OBSERVED_PHASES.lock().unwrap().clear();

        register_hooks(IosManagedHooks {
            boot: Some(fake_boot),
            tick: Some(record_touch_phase_tick),
            send_message: None,
            lifecycle: None,
            shutdown: Some(fake_shutdown),
        });
        unsafe {
            assert_eq!(
                boot_managed(
                    c"/tmp/Data".as_ptr(),
                    c"/tmp/Docs".as_ptr(),
                    c"/tmp/Cache".as_ptr(),
                    std::ptr::null(),
                ),
                0
            );
        }

        // Simulate a fast UIKit tap where touchesBegan (0) and touchesEnded (3) arrive
        // before the next CADisplayLink frame tick.
        set_touches(&[IosTouchPoint {
            finger_id: 7,
            pos_x: 320.0,
            pos_y: 480.0,
            phase: 0, // Began
            ..Default::default()
        }]);
        set_touches(&[IosTouchPoint {
            finger_id: 7,
            pos_x: 320.0,
            pos_y: 480.0,
            phase: 3, // Ended
            ..Default::default()
        }]);

        assert_eq!(tick_managed(1.0 / 60.0), 0);
        assert_eq!(tick_managed(1.0 / 60.0), 0);
        assert_eq!(tick_managed(1.0 / 60.0), 0);

        let phases = OBSERVED_PHASES.lock().unwrap().clone();
        assert_eq!(phases, vec![0, 3, -1]);

        shutdown_managed();
    }
}
