use unbound_runtime::cursor::{CursorImage, CursorWarp};
use winit::window::CursorGrabMode;

use crate::host_pointer::{PointerWindow, WarpOutcome, X11WarpOutcome};

use super::{cursor::*, headless::parse_env_flag_truthy, state::WindowState, types::Vec2};

fn picture(value: u8, hotspot: (u16, u16)) -> CursorImage {
    CursorImage {
        width: 2,
        height: 1,
        rgba: vec![value; 8],
        hotspot,
    }
}

#[test]
fn a_cursor_set_again_reuses_its_image() {
    let mut next = 0usize;
    let mut cache = CursorImages::<usize>::default();
    let first = cache
        .get_or_create(&picture(1, (0, 0)), |_| {
            next += 1;
            Ok(next)
        })
        .unwrap();
    let second = cache
        .get_or_create(&picture(1, (0, 0)), |_| {
            next += 1;
            Ok(next)
        })
        .unwrap();
    assert_eq!(first, second);
    assert_eq!(next, 1);
}

#[test]
fn another_hotspot_gets_its_own_image() {
    let mut next = 0usize;
    let mut cache = CursorImages::<usize>::default();
    let a = cache
        .get_or_create(&picture(1, (0, 0)), |_| {
            next += 1;
            Ok(next)
        })
        .unwrap();
    let b = cache
        .get_or_create(&picture(1, (1, 0)), |_| {
            next += 1;
            Ok(next)
        })
        .unwrap();
    assert_ne!(a, b);
}

#[test]
fn a_cycle_of_cursors_adds_no_image_after_its_first_round() {
    let mut next = 0usize;
    let mut cache = CursorImages::<usize>::default();
    for _round in 0..3 {
        for value in 0..40u8 {
            cache
                .get_or_create(&picture(value, (0, 0)), |_| {
                    next += 1;
                    Ok(next)
                })
                .unwrap();
        }
    }
    assert_eq!(next, 40);
}

fn test_window() -> WindowState {
    WindowState::new(640, 360, 1.0)
}

#[test]
fn unmeasured_family_uses_window_path_and_ignores_outside_warps() {
    let mut window = test_window();
    let mut warned = false;
    let mut mac_called = false;
    let mut linux_called = false;
    let mut last_set = None;

    // In-window warp goes through the window cursor position (top-left Y).
    let applied = warp_cursor_with(
        &mut window,
        PointerWindow::None,
        CursorWarp {
            position: [120.0, 80.0],
            mac_measured: true,
            linux_measured: true,
        },
        false,
        false,
        false,
        false,
        false,
        false,
        Vec2::ZERO,
        &mut warned,
        |x, y| last_set = Some((x, y)),
        |_, _, _, _| {
            mac_called = true;
            Some(Some(WarpOutcome {
                landed_pixels: (120.0, 280.0),
                quartz_jump: (0.0, 0.0),
            }))
        },
        |_, _, _, _, _| {
            linux_called = true;
            Some(Some(X11WarpOutcome {
                target_in_window: (120, 280),
                center_in_window: (320, 180),
                anchor_in_window: (320, 180),
            }))
        },
    );
    assert_eq!(applied, WarpAction::None);
    assert!(!mac_called && !linux_called);
    assert!(!warned);
    assert_eq!(last_set, Some((120.0, 280.0)));
    assert_eq!(
        window.physical_cursor_position(),
        Some(Vec2::new(120.0, 280.0))
    );

    // Outside-window warp is ignored and warns once; window cursor position stays unchanged.
    last_set = None;
    let applied_out = warp_cursor_with(
        &mut window,
        PointerWindow::None,
        CursorWarp {
            position: [-40.0, 80.0],
            mac_measured: true,
            linux_measured: true,
        },
        false,
        false,
        false,
        false,
        false,
        false,
        Vec2::ZERO,
        &mut warned,
        |x, y| last_set = Some((x, y)),
        |_, _, _, _| {
            mac_called = true;
            Some(Some(WarpOutcome {
                landed_pixels: (-40.0, 280.0),
                quartz_jump: (0.0, 0.0),
            }))
        },
        |_, _, _, _, _| {
            linux_called = true;
            Some(Some(X11WarpOutcome {
                target_in_window: (-40, 280),
                center_in_window: (320, 180),
                anchor_in_window: (320, 180),
            }))
        },
    );
    assert_eq!(applied_out, WarpAction::None);
    assert!(!mac_called && !linux_called);
    assert!(warned);
    assert_eq!(last_set, None);
    assert_eq!(
        window.physical_cursor_position(),
        Some(Vec2::new(120.0, 280.0))
    );
}

#[test]
fn measured_macos_path_warps_outside_window_and_forwards_lock_transition() {
    let mut window = test_window();
    let mut warned = false;
    let mut seen = None;

    let applied = warp_cursor_with(
        &mut window,
        PointerWindow::None,
        CursorWarp {
            position: [-40.0, 400.0],
            mac_measured: true,
            linux_measured: false,
        },
        true,
        false,
        false,
        false,
        true,
        false,
        Vec2::ZERO,
        &mut warned,
        |_, _| panic!("measured macOS warp should not use winit cursor position"),
        |x, y, was_locked, locked| {
            seen = Some((x, y, was_locked, locked));
            Some(Some(WarpOutcome {
                landed_pixels: (-40.0, -40.0),
                quartz_jump: (-120.0, -15.0),
            }))
        },
        |_, _, _, _, _| None,
    );
    assert_eq!(seen, Some((-40.0, 400.0, false, true)));
    assert_eq!(
        applied,
        WarpAction::MacApplied(WarpOutcome {
            landed_pixels: (-40.0, -40.0),
            quartz_jump: (-120.0, -15.0),
        })
    );
    assert!(!warned);
    // Never touches the window cursor position (which would re-associate a locked cursor on macOS).
    assert_eq!(window.physical_cursor_position(), None);
}

#[test]
fn measured_linux_x11_path_warps_outside_window_and_handles_lock_transitions() {
    let mut window = test_window();
    let mut warned = false;
    let mut seen = None;

    // Unlocked outside-window warp goes directly through X11 without warning or winit mutation.
    let unlocked = warp_cursor_with(
        &mut window,
        PointerWindow::None,
        CursorWarp {
            position: [-40.0, 80.0],
            mac_measured: false,
            linux_measured: true,
        },
        false,
        true,
        false,
        false,
        false,
        false,
        Vec2::new(120.0, 280.0),
        &mut warned,
        |_, _| panic!("measured X11 warp should not use winit cursor position"),
        |_, _, _, _| None,
        |x, y, w, h, locked| {
            seen = Some((x, y, w, h, locked));
            Some(Some(X11WarpOutcome {
                target_in_window: (-40, 280),
                center_in_window: (320, 180),
                anchor_in_window: (320, 180),
            }))
        },
    );
    assert_eq!(seen, Some((-40.0, 80.0, 640, 360, false)));
    assert_eq!(unlocked, WarpAction::None);
    assert!(!warned);
    assert_eq!(window.physical_cursor_position(), None);

    // Same-frame lock + warp computes delta from pre-lock cursor position (120, 280) to (220, 220).
    let same_frame_lock = warp_cursor_with(
        &mut window,
        PointerWindow::None,
        CursorWarp {
            position: [220.0, 140.0],
            mac_measured: false,
            linux_measured: true,
        },
        false,
        true,
        false,
        false,
        true,
        false,
        Vec2::new(120.0, 280.0),
        &mut warned,
        |_, _| panic!("measured X11 warp should not use winit cursor position"),
        |_, _, _, _| None,
        |_, _, _, _, locked| {
            assert!(locked);
            Some(Some(X11WarpOutcome {
                target_in_window: (220, 220),
                center_in_window: (320, 180),
                anchor_in_window: (320, 180),
            }))
        },
    );
    assert_eq!(
        same_frame_lock,
        WarpAction::LinuxLockedDelta {
            delta: Vec2::new(100.0, -60.0),
            anchor: Vec2::new(320.0, 180.0),
        }
    );

    // Settled locked outside-window warp computes delta from window center (320, 180) to (-30, 270)
    // and preserves the root-clamped anchor when the window center lies off-screen.
    let settled_locked = warp_cursor_with(
        &mut window,
        PointerWindow::None,
        CursorWarp {
            position: [-30.0, 90.0],
            mac_measured: false,
            linux_measured: true,
        },
        false,
        true,
        false,
        true,
        true,
        true,
        Vec2::new(320.0, 180.0),
        &mut warned,
        |_, _| panic!("measured X11 warp should not use winit cursor position"),
        |_, _, _, _| None,
        |_, _, _, _, locked| {
            assert!(locked);
            Some(Some(X11WarpOutcome {
                target_in_window: (-30, 270),
                center_in_window: (320, 180),
                anchor_in_window: (100, 180),
            }))
        },
    );
    assert_eq!(
        settled_locked,
        WarpAction::LinuxLockedDelta {
            delta: Vec2::new(-350.0, 90.0),
            anchor: Vec2::new(100.0, 180.0),
        }
    );
    assert!(!warned);

    // Same-frame unlock + outside-window warp on X11 returns LinuxDeferUnlock so the caller
    // synchronizes X11 pointer ungrab before warping.
    #[cfg(target_os = "linux")]
    {
        let deferred = warp_cursor_with(
            &mut window,
            PointerWindow::X11(42),
            CursorWarp {
                position: [-40.0, 80.0],
                mac_measured: false,
                linux_measured: true,
            },
            false,
            true,
            false,
            true,
            false,
            true,
            Vec2::new(320.0, 180.0),
            &mut warned,
            |_, _| panic!("same-frame unlock warp should use LinuxDeferUnlock"),
            |_, _, _, _| None,
            |_, _, _, _, _| panic!("same-frame unlock warp should return LinuxDeferUnlock"),
        );
        assert_eq!(
            deferred,
            WarpAction::LinuxDeferUnlock(DeferredX11Warp {
                window: PointerWindow::X11(42),
                x: -40.0,
                y: 80.0,
                width: 640,
                height: 360,
            })
        );
    }
}

#[test]
fn host_returning_none_falls_back_to_window_path() {
    let mut window = test_window();
    let mut warned = false;
    let mut last_set = None;

    let applied = warp_cursor_with(
        &mut window,
        PointerWindow::None,
        CursorWarp {
            position: [200.0, 100.0],
            mac_measured: true,
            linux_measured: true,
        },
        true,
        true,
        false,
        false,
        false,
        false,
        Vec2::ZERO,
        &mut warned,
        |x, y| last_set = Some((x, y)),
        |_, _, _, _| None,
        |_, _, _, _, _| None,
    );
    assert_eq!(applied, WarpAction::None);
    assert!(!warned);
    assert_eq!(last_set, Some((200.0, 260.0)));
    assert_eq!(
        window.physical_cursor_position(),
        Some(Vec2::new(200.0, 260.0))
    );
}

#[test]
fn locked_raw_motion_subtracts_quartz_warp_jump_once_including_zero_sum_and_zero_delta_events() {
    let mut pending = Some(Vec2::new(120.0, -15.0));

    // Frame with no motion events keeps pending jump until a host motion event arrives.
    assert_eq!(
        accumulate_locked_raw_motion(std::iter::empty(), false, true, &mut pending),
        Vec2::ZERO
    );
    assert_eq!(pending, Some(Vec2::new(120.0, -15.0)));

    // First motion event carries warp jump (120, -15) + physical motion (12, -7) = (132, -22).
    assert_eq!(
        accumulate_locked_raw_motion([Vec2::new(132.0, -22.0)], true, true, &mut pending),
        Vec2::new(12.0, -7.0)
    );
    assert_eq!(pending, None);

    // Subsequent motion events pass through unchanged.
    assert_eq!(
        accumulate_locked_raw_motion([Vec2::new(5.0, -3.0)], true, true, &mut pending),
        Vec2::new(5.0, -3.0)
    );

    // Zero-sum motion frame (+132, 0) followed by (-132, 0) with pending (+120, 0) warp jump:
    // consumes the warp correction on that frame and reports (-120, 0) physical motion,
    // leaving the following frame's motion untouched.
    pending = Some(Vec2::new(120.0, 0.0));
    assert_eq!(
        accumulate_locked_raw_motion(
            [Vec2::new(132.0, 0.0), Vec2::new(-132.0, 0.0)],
            true,
            true,
            &mut pending,
        ),
        Vec2::new(-120.0, 0.0)
    );
    assert_eq!(pending, None);
    assert_eq!(
        accumulate_locked_raw_motion([Vec2::new(5.0, -3.0)], true, true, &mut pending),
        Vec2::new(5.0, -3.0)
    );

    // Single zero-delta native NSEvent (physical motion cancelled the warp jump inside one
    // event, so winit dropped DeviceEvent::MouseMotion, while the AppKit monitor observed the
    // native event): consumes pending jump and reports the true physical motion (-120, 15),
    // leaving the next movement untouched.
    pending = Some(Vec2::new(120.0, -15.0));
    assert_eq!(
        accumulate_locked_raw_motion(std::iter::empty(), true, true, &mut pending),
        Vec2::new(-120.0, 15.0)
    );
    assert_eq!(pending, None);
    assert_eq!(
        accumulate_locked_raw_motion([Vec2::new(7.0, -4.0)], true, true, &mut pending),
        Vec2::new(7.0, -4.0)
    );

    // Unlocking clears any unconsumed pending warp jump.
    pending = Some(Vec2::new(50.0, 40.0));
    assert_eq!(
        accumulate_locked_raw_motion([Vec2::new(4.0, 2.0)], true, false, &mut pending),
        Vec2::new(4.0, 2.0)
    );
    assert_eq!(pending, None);
}

#[test]
fn linux_x11_locked_motion_computes_center_displacement_and_ignores_recenter() {
    let center = Vec2::new(600.0, 340.0);
    // No CursorMoved event this frame -> zero motion.
    assert_eq!(linux_x11_locked_motion(None, center), Vec2::ZERO);
    // Synthetic re-centering CursorMoved at exact center -> zero motion.
    assert_eq!(linux_x11_locked_motion(Some(center), center), Vec2::ZERO);
    // Relative motion (+15, -8) from center -> exact 1x displacement.
    assert_eq!(
        linux_x11_locked_motion(Some(Vec2::new(615.0, 332.0)), center),
        Vec2::new(15.0, -8.0)
    );
    // Negative X, positive Y displacement.
    assert_eq!(
        linux_x11_locked_motion(Some(Vec2::new(593.0, 344.0)), center),
        Vec2::new(-7.0, 4.0)
    );
    // Partially off-screen window whose center clamped to anchor (100, 180):
    // synthetic re-center at anchor produces zero phantom motion, real motion measures from anchor.
    let clamped_anchor = Vec2::new(100.0, 180.0);
    assert_eq!(
        linux_x11_locked_motion(Some(clamped_anchor), clamped_anchor),
        Vec2::ZERO
    );
    assert_eq!(
        linux_x11_locked_motion(Some(Vec2::new(115.0, 172.0)), clamped_anchor),
        Vec2::new(15.0, -8.0)
    );
}

#[test]
fn resolve_pointer_position_gates_unclamped_cursor_moved_to_measured_linux_x11() {
    // Unmeasured macOS (CursorMoved inside then CursorLeft -> window_cursor=None):
    // must fall through to AppKit unlocked host position instead of stale last_cursor_moved.
    assert_eq!(
        resolve_pointer_position(
            None,
            None,
            Some(Vec2::new(639.0, 100.0)),
            false,
            false,
            || Some((710.0, 100.0)),
        ),
        (Some(Vec2::new(710.0, 100.0)), true)
    );
    // Unmeasured Linux or Wayland (linux_x11_measured=false, no host fallback):
    // ignores unclamped last_cursor_moved and keeps pointer_known=false.
    assert_eq!(
        resolve_pointer_position(
            None,
            None,
            Some(Vec2::new(1550.0, 400.0)),
            false,
            false,
            || None,
        ),
        (None, false)
    );
    // Measured Linux X11: honors unclamped last_cursor_moved during outside-window drag.
    assert_eq!(
        resolve_pointer_position(
            None,
            None,
            Some(Vec2::new(1550.0, 400.0)),
            true,
            false,
            || None,
        ),
        (Some(Vec2::new(1550.0, 400.0)), true)
    );
    // Measured macOS live host_position always takes priority.
    assert_eq!(
        resolve_pointer_position(
            Some((-40.0, -40.0)),
            Some(Vec2::new(100.0, 100.0)),
            Some(Vec2::new(200.0, 200.0)),
            false,
            false,
            || None,
        ),
        (Some(Vec2::new(-40.0, -40.0)), true)
    );
}

#[test]
fn cursor_visible_hides_hardware_cursor_while_locked_on_measured_linux_x11() {
    let mk = |visible, lock| unbound_runtime::cursor::CursorState {
        visible,
        lock,
        image: None,
        warp: None,
    };
    assert!(cursor_visible(&mk(true, 0), true));
    assert!(!cursor_visible(&mk(false, 0), true));
    assert!(cursor_visible(&mk(true, 2), true));
    assert!(!cursor_visible(&mk(false, 1), true));
    // Unmeasured releases / Wayland keep cursor.visible directly.
    assert!(cursor_visible(&mk(true, 1), false));
    #[cfg(target_os = "linux")]
    assert!(!cursor_visible(&mk(true, 1), true));
    #[cfg(not(target_os = "linux"))]
    assert!(cursor_visible(&mk(true, 1), true));
}

#[test]
fn physical_cursor_position_rejects_out_of_bounds_and_post_resize_coordinates() {
    let mut window = test_window();
    assert_eq!(window.physical_cursor_position(), None);

    // Origin and interior coordinates are in bounds.
    window.set_physical_cursor_position(Some((0.0, 0.0)));
    assert_eq!(window.physical_cursor_position(), Some(Vec2::new(0.0, 0.0)));
    window.set_physical_cursor_position(Some((639.0, 359.0)));
    assert_eq!(
        window.physical_cursor_position(),
        Some(Vec2::new(639.0, 359.0))
    );

    // Upper boundary and outside-window / negative coordinates return None.
    for outside in [
        (640.0, 0.0),
        (0.0, 360.0),
        (-1.0, 100.0),
        (100.0, -0.5),
        (1550.0, 400.0),
    ] {
        window.set_physical_cursor_position(Some(outside));
        assert_eq!(
            window.physical_cursor_position(),
            None,
            "expected {outside:?} outside 640x360 to return None"
        );
    }

    // Shrinking the window invalidates a previously in-bounds stored cursor position.
    window.set_physical_cursor_position(Some((500.0, 300.0)));
    assert_eq!(
        window.physical_cursor_position(),
        Some(Vec2::new(500.0, 300.0))
    );
    window.physical_width = 320;
    window.physical_height = 240;
    assert_eq!(window.physical_cursor_position(), None);
}

#[test]
fn confined_grab_mode_matches_platform_and_compat_support() {
    assert_eq!(grab_mode(0, true, true), CursorGrabMode::None);
    assert_eq!(grab_mode(1, true, true), CursorGrabMode::Locked);
    assert_eq!(grab_mode(0, false, false), CursorGrabMode::None);
    assert_eq!(grab_mode(1, false, false), CursorGrabMode::Locked);
    // Unmeasured releases keep the existing Confined mapping everywhere.
    assert_eq!(grab_mode(2, false, false), CursorGrabMode::Confined);
    #[cfg(target_os = "macos")]
    assert_eq!(grab_mode(2, true, false), CursorGrabMode::None);
    #[cfg(target_os = "linux")]
    assert_eq!(grab_mode(2, false, true), CursorGrabMode::None);
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    assert_eq!(grab_mode(2, true, true), CursorGrabMode::Confined);
}

#[test]
fn unfocused_window_suppresses_cursor_grab_hide_and_warp() {
    let locked_hidden = unbound_runtime::cursor::CursorState {
        visible: false,
        lock: 1,
        image: None,
        warp: None,
    };
    let locked_visible = unbound_runtime::cursor::CursorState {
        visible: true,
        lock: 1,
        image: None,
        warp: None,
    };
    let unlocked_hidden = unbound_runtime::cursor::CursorState {
        visible: false,
        lock: 0,
        image: None,
        warp: None,
    };
    let unlocked_visible = unbound_runtime::cursor::CursorState {
        visible: true,
        lock: 0,
        image: None,
        warp: None,
    };

    // Unfocused window: effective grab is always None, OS cursor stays visible, and
    // cursor_released stays true for lock/hide requests so click-to-reacquire resumes once focused.
    assert!(!allows_os_cursor_control(false, false));
    assert_eq!(
        effective_grab_mode(1, false, false, false, false),
        CursorGrabMode::None
    );
    assert_eq!(
        effective_grab_mode(1, true, true, false, false),
        CursorGrabMode::None
    );
    assert_eq!(
        effective_grab_mode(2, false, false, false, false),
        CursorGrabMode::None
    );
    assert!(effective_cursor_visible(&locked_hidden, true, false, false));
    assert!(effective_cursor_visible(
        &locked_visible,
        true,
        false,
        false
    ));
    assert!(effective_cursor_visible(
        &unlocked_hidden,
        false,
        false,
        false
    ));
    assert!(cursor_released_after_apply(&locked_hidden, false, false));
    assert!(cursor_released_after_apply(&locked_visible, false, false));
    assert!(cursor_released_after_apply(&unlocked_hidden, false, false));
    assert!(!cursor_released_after_apply(
        &unlocked_visible,
        false,
        false
    ));

    // Unfocused window skips every OS warp path (winit, measured macOS, measured Linux X11,
    // and LinuxDeferUnlock) without mutating cursor position or warning state.
    let mut window = test_window();
    window.focused = false;
    let mut warned = false;
    let action = warp_cursor_with(
        &mut window,
        PointerWindow::None,
        CursorWarp {
            position: [120.0, 80.0],
            mac_measured: true,
            linux_measured: true,
        },
        true,
        true,
        false,
        false,
        true,
        false,
        Vec2::ZERO,
        &mut warned,
        |_, _| panic!("unfocused window must not call winit set_cursor_position"),
        |_, _, _, _| panic!("unfocused window must not call macOS host warp"),
        |_, _, _, _, _| panic!("unfocused window must not call Linux X11 host warp"),
    );
    assert_eq!(action, WarpAction::None);
    assert!(!warned);
    assert_eq!(window.physical_cursor_position(), None);

    #[cfg(target_os = "linux")]
    {
        let defer_action = warp_cursor_with(
            &mut window,
            PointerWindow::X11(42),
            CursorWarp {
                position: [-40.0, 80.0],
                mac_measured: false,
                linux_measured: true,
            },
            false,
            true,
            false,
            true,
            false,
            true,
            Vec2::new(320.0, 180.0),
            &mut warned,
            |_, _| panic!("unfocused window must not warp"),
            |_, _, _, _| panic!("unfocused window must not warp"),
            |_, _, _, _, _| panic!("unfocused window must not warp"),
        );
        assert_eq!(defer_action, WarpAction::None);
    }

    // Control: when focused (and opt-out disabled), grab/visibility/warp apply normally.
    assert!(allows_os_cursor_control(true, false));
    assert_eq!(
        effective_grab_mode(1, false, false, true, false),
        CursorGrabMode::Locked
    );
    assert_eq!(
        effective_grab_mode(2, false, false, true, false),
        CursorGrabMode::Confined
    );
    assert!(!effective_cursor_visible(
        &locked_hidden,
        false,
        true,
        false
    ));
    assert!(!effective_cursor_visible(
        &unlocked_hidden,
        false,
        true,
        false
    ));
    assert!(!cursor_released_after_apply(&locked_hidden, true, false));

    window.focused = true;
    let mut last_set = None;
    let focused_action = warp_cursor_with(
        &mut window,
        PointerWindow::None,
        CursorWarp {
            position: [120.0, 80.0],
            mac_measured: false,
            linux_measured: false,
        },
        false,
        false,
        false,
        false,
        false,
        false,
        Vec2::ZERO,
        &mut warned,
        |x, y| last_set = Some((x, y)),
        |_, _, _, _| None,
        |_, _, _, _, _| None,
    );
    assert_eq!(focused_action, WarpAction::None);
    assert_eq!(last_set, Some((120.0, 280.0)));
    assert_eq!(
        window.physical_cursor_position(),
        Some(Vec2::new(120.0, 280.0))
    );
}

#[test]
fn no_cursor_lock_opt_out_suppresses_grab_hide_and_warp_even_when_focused() {
    let locked_hidden = unbound_runtime::cursor::CursorState {
        visible: false,
        lock: 1,
        image: None,
        warp: None,
    };
    let unlocked_visible = unbound_runtime::cursor::CursorState {
        visible: true,
        lock: 0,
        image: None,
        warp: None,
    };

    assert!(!allows_os_cursor_control(true, true));
    assert_eq!(
        effective_grab_mode(1, false, false, true, true),
        CursorGrabMode::None
    );
    assert_eq!(
        effective_grab_mode(1, true, true, true, true),
        CursorGrabMode::None
    );
    assert_eq!(
        effective_grab_mode(2, false, false, true, true),
        CursorGrabMode::None
    );
    assert!(effective_cursor_visible(&locked_hidden, true, true, true));
    assert!(effective_cursor_visible(&locked_hidden, false, true, true));
    assert!(cursor_released_after_apply(&locked_hidden, true, true));
    assert!(!cursor_released_after_apply(&unlocked_visible, true, true));

    let mut window = test_window();
    assert!(window.focused);
    let mut warned = false;
    let action = warp_cursor_with(
        &mut window,
        PointerWindow::None,
        CursorWarp {
            position: [120.0, 80.0],
            mac_measured: true,
            linux_measured: true,
        },
        true,
        true,
        true,
        false,
        true,
        false,
        Vec2::ZERO,
        &mut warned,
        |_, _| panic!("UNBOUND_NO_CURSOR_LOCK must suppress winit set_cursor_position"),
        |_, _, _, _| panic!("UNBOUND_NO_CURSOR_LOCK must suppress macOS host warp"),
        |_, _, _, _, _| panic!("UNBOUND_NO_CURSOR_LOCK must suppress Linux X11 host warp"),
    );
    assert_eq!(action, WarpAction::None);
    assert!(!warned);
    assert_eq!(window.physical_cursor_position(), None);

    // Verify truthy/falsy parsing used by UNBOUND_NO_CURSOR_LOCK.
    for truthy in ["1", " 1 ", "true", "TRUE", "yes", "Yes"] {
        assert_eq!(parse_env_flag_truthy(truthy), Some(true), "for {truthy:?}");
    }
    for falsy in ["0", " 0 ", "false", "FALSE", "no", "No"] {
        assert_eq!(parse_env_flag_truthy(falsy), Some(false), "for {falsy:?}");
    }
    for other in ["", "  ", "2", "on"] {
        assert_eq!(parse_env_flag_truthy(other), None, "for {other:?}");
    }
}
