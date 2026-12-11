//! Shared mobile input queues (multi-touch, hardware keys), target frame rate, display cutout
//! and `Screen.safeArea` coordinate transforms for Android and iOS.

use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Mutex, OnceLock};

pub const MAX_IOS_TOUCHES: usize = 16;
pub const MAX_IOS_CUTOUTS: usize = 4;
pub const MAX_ANDROID_CUTOUTS: usize = 8;

/// A display cutout rectangle in Unity bottom-left pixel coordinates.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CutoutRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// Blittable touch event matching Android's `AndroidTouchEvent` C-ABI layout.
/// `phase`: 0=Began, 1=Moved, 2=Stationary, 3=Ended, 4=Canceled (`UnityEngine.TouchPhase`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct MobileTouchEvent {
    pub finger_id: i32,
    pub phase: i32,
    pub x: f32,
    pub y: f32,
}

/// Blittable full touch point matching iOS's `IosTouchPoint` C-ABI layout.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct MobileTouchPoint {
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

/// Fixed-capacity snapshot of active touch points for a single frame (zero heap allocation).
#[derive(Debug, Clone, Copy)]
pub struct TouchFrame {
    pub points: [MobileTouchPoint; MAX_IOS_TOUCHES],
    pub count: usize,
}

impl Default for TouchFrame {
    fn default() -> Self {
        Self {
            points: [MobileTouchPoint::default(); MAX_IOS_TOUCHES],
            count: 0,
        }
    }
}

impl TouchFrame {
    pub fn from_slice(touches: &[MobileTouchPoint]) -> Self {
        let mut frame = Self::default();
        let n = touches.len().min(MAX_IOS_TOUCHES);
        frame.points[..n].copy_from_slice(&touches[..n]);
        frame.count = n;
        frame
    }

    pub fn as_slice(&self) -> &[MobileTouchPoint] {
        &self.points[..self.count]
    }
}

/// Blittable hardware key event (`key_code` matches `UnityEngine.KeyCode`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MobileKeyEvent {
    pub key_code: i32,
    pub pressed: i32,
}

static TOUCH_QUEUE: OnceLock<Mutex<Vec<MobileTouchEvent>>> = OnceLock::new();
static KEY_QUEUE: OnceLock<Mutex<Vec<MobileKeyEvent>>> = OnceLock::new();
static TARGET_FRAME_RATE: AtomicI32 = AtomicI32::new(-1);
static BACK_BUTTON_LEAVES_APP: AtomicBool = AtomicBool::new(false);

fn touch_queue() -> &'static Mutex<Vec<MobileTouchEvent>> {
    TOUCH_QUEUE.get_or_init(|| Mutex::new(Vec::with_capacity(16)))
}

fn key_queue() -> &'static Mutex<Vec<MobileKeyEvent>> {
    KEY_QUEUE.get_or_init(|| Mutex::new(Vec::with_capacity(16)))
}

pub fn push_touch_event(finger_id: i32, phase: i32, x: f32, y: f32) {
    if let Ok(mut q) = touch_queue().lock() {
        q.push(MobileTouchEvent {
            finger_id,
            phase,
            x,
            y,
        });
    }
}

/// Drains up to `out.len()` queued touch events into `out`, returning the count written.
pub fn poll_touch_events(out: &mut [MobileTouchEvent]) -> usize {
    if out.is_empty() {
        return 0;
    }
    let Ok(mut q) = touch_queue().lock() else {
        return 0;
    };
    let n = q.len().min(out.len());
    if n > 0 {
        out[..n].copy_from_slice(&q[..n]);
        q.drain(..n);
    }
    n
}

pub fn push_key_event(key_code: i32, pressed: bool) {
    if key_code <= 0 {
        return;
    }
    if let Ok(mut q) = key_queue().lock() {
        q.push(MobileKeyEvent {
            key_code,
            pressed: i32::from(pressed),
        });
    }
}

/// Drains up to `out.len()` queued hardware key events into `out`, returning the count written.
pub fn poll_key_events(out: &mut [MobileKeyEvent]) -> usize {
    if out.is_empty() {
        return 0;
    }
    let Ok(mut q) = key_queue().lock() else {
        return 0;
    };
    let n = q.len().min(out.len());
    if n > 0 {
        out[..n].copy_from_slice(&q[..n]);
        q.drain(..n);
    }
    n
}

pub fn target_frame_rate() -> i32 {
    TARGET_FRAME_RATE.load(Ordering::Relaxed)
}

pub fn set_target_frame_rate(fps: i32) {
    TARGET_FRAME_RATE.store(fps, Ordering::Relaxed);
}

pub fn back_button_leaves_app() -> bool {
    BACK_BUTTON_LEAVES_APP.load(Ordering::Relaxed)
}

pub fn set_back_button_leaves_app(leaves: bool) {
    BACK_BUTTON_LEAVES_APP.store(leaves, Ordering::Relaxed);
}

/// Converts Android top-left pixel insets `(left, top, right, bottom)` and top-left display cutout
/// bounding rects `(left, top, right, bottom)` into Unity bottom-left screen pixel coordinates.
pub fn compute_android_safe_area_and_cutouts(
    screen_w: i32,
    screen_h: i32,
    inset_left: i32,
    inset_top: i32,
    inset_right: i32,
    inset_bottom: i32,
    raw_cutouts_ltrb: &[[i32; 4]],
) -> ([f32; 4], [CutoutRect; MAX_ANDROID_CUTOUTS], usize) {
    let w = screen_w.max(1);
    let h = screen_h.max(1);
    let left = inset_left.clamp(0, w);
    let right = inset_right.clamp(0, w);
    let top = inset_top.clamp(0, h);
    let bottom = inset_bottom.clamp(0, h);
    let safe_w = w.saturating_sub(left).saturating_sub(right);
    let safe_h = h.saturating_sub(top).saturating_sub(bottom);
    let safe_area = if safe_w > 0 && safe_h > 0 {
        [left as f32, bottom as f32, safe_w as f32, safe_h as f32]
    } else {
        [0.0, 0.0, w as f32, h as f32]
    };

    let mut cutouts = [CutoutRect::default(); MAX_ANDROID_CUTOUTS];
    let mut count = 0usize;
    for &[cl, ct, cr, cb] in raw_cutouts_ltrb {
        if count >= MAX_ANDROID_CUTOUTS {
            break;
        }
        let l = cl.clamp(0, w);
        let r = cr.clamp(0, w);
        let t = ct.clamp(0, h);
        let b = cb.clamp(0, h);
        if r > l && b > t {
            cutouts[count] = CutoutRect {
                x: l as f32,
                y: (h - b) as f32,
                width: (r - l) as f32,
                height: (b - t) as f32,
            };
            count += 1;
        }
    }
    (safe_area, cutouts, count)
}

/// Converts UIKit safe-area insets (in points, top-left origin) scaled by `nativeScale` into Unity
/// bottom-left pixel `safeArea` `[x, y, width, height]` and hardware sensor-housing `cutouts`.
#[allow(clippy::too_many_arguments)]
pub fn compute_ios_safe_area_and_cutouts(
    screen_w: i32,
    screen_h: i32,
    inset_left_pt: f32,
    inset_top_pt: f32,
    inset_right_pt: f32,
    inset_bottom_pt: f32,
    scale: f32,
    screen_orientation: i32,
) -> ([f32; 4], [CutoutRect; MAX_IOS_CUTOUTS], usize) {
    let w = screen_w.max(1) as f32;
    let h = screen_h.max(1) as f32;
    let s = if scale > 0.0 && scale.is_finite() {
        scale
    } else {
        1.0
    };
    let clean_pt = |v: f32| if v.is_finite() { v.max(0.0) } else { 0.0 };
    let left_pt = clean_pt(inset_left_pt);
    let top_pt = clean_pt(inset_top_pt);
    let right_pt = clean_pt(inset_right_pt);
    let bottom_pt = clean_pt(inset_bottom_pt);

    let left_px = (left_pt * s).clamp(0.0, w);
    let right_px = (right_pt * s).clamp(0.0, w);
    let top_px = (top_pt * s).clamp(0.0, h);
    let bottom_px = (bottom_pt * s).clamp(0.0, h);
    let safe_w = (w - left_px - right_px).max(0.0);
    let safe_h = (h - top_px - bottom_px).max(0.0);
    let safe_area = if safe_w > 0.0 && safe_h > 0.0 {
        [left_px, bottom_px, safe_w, safe_h]
    } else {
        [0.0, 0.0, w, h]
    };

    const CUTOUT_THRESHOLD_PT: f32 = 44.0;
    let mut cutouts = [CutoutRect::default(); MAX_IOS_CUTOUTS];
    let mut count = 0usize;
    match screen_orientation {
        1 => {
            if top_pt >= CUTOUT_THRESHOLD_PT && top_px > 0.0 {
                cutouts[count] = CutoutRect {
                    x: 0.0,
                    y: (h - top_px).max(0.0),
                    width: w,
                    height: top_px,
                };
                count += 1;
            }
        }
        2 => {
            if bottom_pt >= CUTOUT_THRESHOLD_PT && bottom_px > 0.0 {
                cutouts[count] = CutoutRect {
                    x: 0.0,
                    y: 0.0,
                    width: w,
                    height: bottom_px,
                };
                count += 1;
            }
        }
        3 => {
            if left_pt >= CUTOUT_THRESHOLD_PT && left_px > 0.0 {
                cutouts[count] = CutoutRect {
                    x: 0.0,
                    y: 0.0,
                    width: left_px,
                    height: h,
                };
                count += 1;
            }
        }
        4 => {
            if right_pt >= CUTOUT_THRESHOLD_PT && right_px > 0.0 {
                cutouts[count] = CutoutRect {
                    x: (w - right_px).max(0.0),
                    y: 0.0,
                    width: right_px,
                    height: h,
                };
                count += 1;
            }
        }
        _ => {
            if top_pt >= CUTOUT_THRESHOLD_PT && top_px > 0.0 {
                cutouts[count] = CutoutRect {
                    x: 0.0,
                    y: (h - top_px).max(0.0),
                    width: w,
                    height: top_px,
                };
                count += 1;
            } else if left_pt >= CUTOUT_THRESHOLD_PT && left_px > 0.0 {
                cutouts[count] = CutoutRect {
                    x: 0.0,
                    y: 0.0,
                    width: left_px,
                    height: h,
                };
                count += 1;
            } else if right_pt >= CUTOUT_THRESHOLD_PT && right_px > 0.0 {
                cutouts[count] = CutoutRect {
                    x: (w - right_px).max(0.0),
                    y: 0.0,
                    width: right_px,
                    height: h,
                };
                count += 1;
            }
        }
    }
    (safe_area, cutouts, count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn android_safe_area_and_cutout_flip_top_left_to_bottom_left() {
        let (safe, cutouts, count) =
            compute_android_safe_area_and_cutouts(1080, 2400, 0, 100, 0, 60, &[[440, 0, 640, 100]]);
        assert_eq!(safe, [0.0, 60.0, 1080.0, 2240.0]);
        assert_eq!(count, 1);
        assert_eq!(
            cutouts[0],
            CutoutRect {
                x: 440.0,
                y: 2300.0,
                width: 200.0,
                height: 100.0,
            }
        );
    }

    #[test]
    fn ios_safe_area_reports_sensor_housing_cutout_only_on_matching_edge() {
        let (safe, cutouts, count) = compute_ios_safe_area_and_cutouts(
            1179, 2556, 0.0, 59.0, 0.0, 34.0, 3.0, 1, // Portrait
        );
        assert_eq!(safe, [0.0, 102.0, 1179.0, 2277.0]);
        assert_eq!(count, 1);
        assert_eq!(cutouts[0].y, 2556.0 - 177.0);
        assert_eq!(cutouts[0].height, 177.0);
    }
}
