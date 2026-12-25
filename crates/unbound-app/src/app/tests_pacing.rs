use std::time::{Duration, Instant};
use unbound_runtime::FrameInput;
use winit::event_loop::ControlFlow;

use crate::render::{PresentMode, PresentOutcome};

use super::pacing::{
    EDITOR_IDLE_GRACE, EDITOR_IDLE_POLL_INTERVAL, EditorIdleInput, FramePacer,
    choose_event_loop_control_flow, desired_present_mode, editor_flags_for_frame,
    effective_vsync_count, is_editor_idle, post_present_frame_period,
    resolve_hardware_vsync_pacing, should_defer_step_for_pacer, should_run_post_present_pacer,
};

#[test]
fn editor_flags_pack_scene_view_input_and_vsync_override() {
    assert_eq!(editor_flags_for_frame(false, None), 0);
    assert_eq!(
        editor_flags_for_frame(true, None),
        FrameInput::EDITOR_FLAG_SCENE_VIEW_INPUT
    );
    assert_eq!(
        editor_flags_for_frame(false, Some(false)),
        FrameInput::EDITOR_FLAG_VSYNC_OVERRIDE
    );
    assert_eq!(
        editor_flags_for_frame(false, Some(true)),
        FrameInput::EDITOR_FLAG_VSYNC_OVERRIDE | FrameInput::EDITOR_FLAG_VSYNC_ENABLED
    );
    assert_eq!(
        editor_flags_for_frame(true, Some(true)),
        FrameInput::EDITOR_FLAG_SCENE_VIEW_INPUT
            | FrameInput::EDITOR_FLAG_VSYNC_OVERRIDE
            | FrameInput::EDITOR_FLAG_VSYNC_ENABLED
    );
}

#[test]
fn standalone_player_honors_quality_settings_vsync_count() {
    // Control: standalone `unbound run` has overlay_vsync == None and must still honor
    // QualitySettings.vSyncCount.
    assert_eq!(
        desired_present_mode(None, Some(true), PresentMode::AutoNoVsync),
        PresentMode::AutoVsync
    );
    assert_eq!(
        desired_present_mode(None, Some(false), PresentMode::AutoVsync),
        PresentMode::AutoNoVsync
    );
    assert_eq!(
        desired_present_mode(None, None, PresentMode::AutoVsync),
        PresentMode::AutoVsync
    );
    assert_eq!(
        desired_present_mode(None, None, PresentMode::AutoNoVsync),
        PresentMode::AutoNoVsync
    );
}

#[test]
fn editor_overlay_vsync_overrides_quality_settings() {
    // Game View VSync OFF (default in Unity 6000.0 Editor) overrides QualitySettings.vSyncCount = 1.
    assert_eq!(
        desired_present_mode(Some(false), Some(true), PresentMode::AutoVsync),
        PresentMode::AutoNoVsync
    );
    // Toggling Game View VSync ON overrides QualitySettings.vSyncCount = 0.
    assert_eq!(
        desired_present_mode(Some(true), Some(false), PresentMode::AutoNoVsync),
        PresentMode::AutoVsync
    );
    assert_eq!(
        desired_present_mode(Some(false), None, PresentMode::AutoVsync),
        PresentMode::AutoNoVsync
    );
    assert_eq!(
        desired_present_mode(Some(true), None, PresentMode::AutoNoVsync),
        PresentMode::AutoVsync
    );
}

#[test]
fn effective_vsync_count_separates_editor_override_from_standalone_quality_settings() {
    // Editor Game View VSync OFF overrides any QualitySettings.vSyncCount -> 0.
    assert_eq!(effective_vsync_count(Some(false), Some(1)), 0);
    assert_eq!(effective_vsync_count(Some(false), Some(2)), 0);
    assert_eq!(effective_vsync_count(Some(false), None), 0);

    // Editor Game View VSync ON overrides any QualitySettings.vSyncCount -> 1.
    assert_eq!(effective_vsync_count(Some(true), Some(0)), 1);
    assert_eq!(effective_vsync_count(Some(true), Some(2)), 1);
    assert_eq!(effective_vsync_count(Some(true), None), 1);

    // Control: standalone player (`None`) honors QualitySettings.vSyncCount directly.
    assert_eq!(effective_vsync_count(None, Some(0)), 0);
    assert_eq!(effective_vsync_count(None, Some(1)), 1);
    assert_eq!(effective_vsync_count(None, Some(2)), 2);
    assert_eq!(effective_vsync_count(None, Some(4)), 4);
    assert_eq!(effective_vsync_count(None, None), 1);
    assert_eq!(effective_vsync_count(None, Some(-2)), 0);
}

#[test]
fn post_present_frame_period_matches_unity_editor_and_standalone_contracts() {
    // VSync OFF (effective_vsync_count == 0): Application.targetFrameRate governs pacing.
    let p60 = post_present_frame_period(0, 60, 120.0, false).expect("60 FPS period");
    assert!((p60.as_secs_f64() - 1.0 / 60.0).abs() < 1e-6);
    // Even on a Fifo fallback surface, targetFrameRate=60 still requests 1/60s post-present.
    let p60_fifo = post_present_frame_period(0, 60, 120.0, true).expect("60 FPS Fifo period");
    assert!((p60_fifo.as_secs_f64() - 1.0 / 60.0).abs() < 1e-6);

    let p30 = post_present_frame_period(0, 30, 60.0, false).expect("30 FPS period");
    assert!((p30.as_secs_f64() - 1.0 / 30.0).abs() < 1e-6);

    // Uncapped when VSync OFF and targetFrameRate <= 0.
    assert_eq!(post_present_frame_period(0, -1, 120.0, false), None);
    assert_eq!(post_present_frame_period(0, 0, 60.0, false), None);

    // VSync ON (effective_vsync_count == 1): hardware VSync owns 1x refresh (ignores
    // targetFrameRate = 60, matching Unity 6000.0.71f1 Editor Game View VSync ON on 120 Hz).
    assert_eq!(post_present_frame_period(1, 60, 120.0, true), None);
    assert_eq!(post_present_frame_period(1, -1, 60.0, true), None);

    // Control: when VSync ON could not present with hardware VSync (e.g. occluded window),
    // software fallback paces to display refresh so the loop does not spin uncapped.
    let occluded_120 = post_present_frame_period(1, 60, 120.0, false).expect("120 Hz fallback");
    assert!((occluded_120.as_secs_f64() - 1.0 / 120.0).abs() < 1e-6);
    let occluded_60 = post_present_frame_period(1, -1, 60.0, false).expect("60 Hz fallback");
    assert!((occluded_60.as_secs_f64() - 1.0 / 60.0).abs() < 1e-6);
    let occluded_invalid =
        post_present_frame_period(1, -1, f64::NAN, false).expect("invalid Hz fallback");
    assert_eq!(occluded_invalid, Duration::from_secs_f64(1.0 / 60.0));

    // Standalone vSyncCount = 2 divides host refresh (2 / 120 * 0.95) and ignores targetFrameRate.
    let div2 = post_present_frame_period(2, 30, 120.0, true).expect("vSyncCount=2 period");
    assert!((div2.as_secs_f64() - 2.0 / 120.0 * 0.95).abs() < 1e-6);
}

#[test]
fn hardware_vsync_pacing_tolerates_single_in_flight_stale_skip_then_falls_back() {
    let mut stale_skips = 0u32;
    // Normal hardware VSync present resets stale count and lets Fifo own pacing.
    let hw = resolve_hardware_vsync_pacing(PresentOutcome::Presented, true, &mut stale_skips);
    assert!(hw);
    assert_eq!(stale_skips, 0);
    assert_eq!(post_present_frame_period(1, -1, 60.0, hw), None);

    // Single SkippedStale while the async render thread finishes the in-flight batch keeps
    // hardware VSync active so no spurious 16.67ms software sleep halves throughput.
    let hw_skip1 =
        resolve_hardware_vsync_pacing(PresentOutcome::SkippedStale, true, &mut stale_skips);
    assert!(hw_skip1);
    assert_eq!(stale_skips, 1);
    assert_eq!(post_present_frame_period(1, -1, 60.0, hw_skip1), None);

    // Consecutive SkippedStale (no new frame produced, e.g. paused/static) falls back to
    // software 1/refresh_hz WaitUntil pacing instead of spinning uncapped.
    let hw_skip2 =
        resolve_hardware_vsync_pacing(PresentOutcome::SkippedStale, true, &mut stale_skips);
    assert!(!hw_skip2);
    assert_eq!(stale_skips, 2);
    let fallback = post_present_frame_period(1, -1, 60.0, hw_skip2).expect("60 Hz fallback period");
    assert!((fallback.as_secs_f64() - 1.0 / 60.0).abs() < 1e-6);

    // Next Presented frame clears the stale streak and restores hardware VSync ownership.
    let hw_recover =
        resolve_hardware_vsync_pacing(PresentOutcome::Presented, true, &mut stale_skips);
    assert!(hw_recover);
    assert_eq!(stale_skips, 0);

    // NotPresented (minimized/occluded) clears stale streak and forces software fallback.
    let _ = resolve_hardware_vsync_pacing(PresentOutcome::SkippedStale, true, &mut stale_skips);
    assert_eq!(stale_skips, 1);
    let hw_occluded =
        resolve_hardware_vsync_pacing(PresentOutcome::NotPresented, true, &mut stale_skips);
    assert!(!hw_occluded);
    assert_eq!(stale_skips, 0);

    // Control: when hardware VSync is inactive (AutoNoVsync), SkippedStale never claims VSync.
    assert!(!resolve_hardware_vsync_pacing(
        PresentOutcome::SkippedStale,
        false,
        &mut stale_skips
    ));
}

#[test]
fn frame_pacer_accounts_for_swapchain_present_latency_without_drifting_to_41fps() {
    let mut pacer = FramePacer::default();
    let period = Duration::from_secs_f64(1.0 / 60.0); // 16.667 ms
    let cpu_work = Duration::from_micros(1_400); // 1.4 ms
    let present_wait = Duration::from_micros(8_333); // 8.33 ms (120 Hz Fifo / compositor)

    let base = Instant::now();
    let mut cursor = base;
    for frame in 0..10 {
        let step_start = cursor;
        let after_present = step_start + cpu_work + present_wait;
        let deadline = pacer
            .compute_deadline(step_start, after_present, Some(period))
            .expect("post-present sleep required to reach 16.667 ms");
        let sleep_dur = deadline.saturating_duration_since(after_present);
        let total_frame = deadline.saturating_duration_since(step_start);

        // Total frame interval stays locked at 16.667 ms (60.0 FPS), NOT 24.0 ms (41.6 FPS),
        // and sleep is only the remaining ~6.93 ms after subtracting both CPU work and present!
        assert!(
            (total_frame.as_secs_f64() - period.as_secs_f64()).abs() < 1e-5,
            "frame {frame}: total_frame={total_frame:?} expected {period:?}"
        );
        assert!(
            (sleep_dur.as_secs_f64() - (period - cpu_work - present_wait).as_secs_f64()).abs()
                < 1e-5,
            "frame {frame}: sleep_dur={sleep_dur:?}"
        );
        cursor = deadline;
    }

    // Control: 60 Hz Fifo surface where present already takes 16.70 ms >= 16.667 ms must sleep
    // 0 ms instead of double-waiting down to 30 FPS.
    let mut fifo60 = FramePacer::default();
    let mut t = base;
    let present_60hz = Duration::from_micros(16_700);
    for _ in 0..5 {
        let after = t + present_60hz;
        assert_eq!(fifo60.compute_deadline(t, after, Some(period)), None);
        t = after;
    }

    // Late-frame spike (28 ms) re-anchors without a catch-up burst on the following frame.
    let spike_start = cursor;
    let spike_end = spike_start + Duration::from_millis(28);
    assert_eq!(
        pacer.compute_deadline(spike_start, spike_end, Some(period)),
        None
    );
    let recovered = pacer
        .compute_deadline(spike_end, spike_end + cpu_work, Some(period))
        .expect("recovered frame sleeps to one period after spike_end");
    assert!(
        (recovered.saturating_duration_since(spike_end).as_secs_f64() - period.as_secs_f64()).abs()
            < 1e-5
    );

    // Switching to uncapped (`None`) resets schedule; switching to 30 FPS re-anchors cleanly.
    assert_eq!(pacer.compute_deadline(recovered, recovered, None), None);
    let p30 = Duration::from_secs_f64(1.0 / 30.0);
    let next30 = pacer
        .compute_deadline(recovered, recovered + cpu_work, Some(p30))
        .expect("30 FPS re-anchor");
    assert!(
        (next30.saturating_duration_since(recovered).as_secs_f64() - p30.as_secs_f64()).abs()
            < 1e-5
    );
}

#[test]
fn frame_pacer_wall_clock_hits_60fps_with_present_latency_and_excludes_sleep_from_cpu_main() {
    let mut pacer = FramePacer::default();
    let period = Duration::from_secs_f64(1.0 / 60.0);
    let mut max_cpu_ms = 0.0_f64;
    let start_all = Instant::now();
    let frames = 6;
    for _ in 0..frames {
        let step_start = Instant::now();
        // Simulate lightweight main-thread CPU work (~1 ms, no pacing sleep inside).
        let cpu_t0 = Instant::now();
        std::thread::sleep(Duration::from_millis(1));
        let cpu_ms = cpu_t0.elapsed().as_secs_f64() * 1000.0;
        max_cpu_ms = max_cpu_ms.max(cpu_ms);
        // Simulate swapchain present latency (~5 ms) AFTER CPU work and BEFORE pacer.
        std::thread::sleep(Duration::from_millis(5));
        pacer.pace(step_start, Some(period));
    }
    let avg_ms = start_all.elapsed().as_secs_f64() * 1000.0 / f64::from(frames);
    // Average frame time must stay near 16.67 ms (~60 FPS), not stack sleep + present (~22+ ms).
    assert!(
        (14.5..=21.0).contains(&avg_ms),
        "expected ~16.67 ms average frame period, got {avg_ms:.2} ms"
    );
    // CPU main excludes pacing sleep (~1 ms, well below the 16.67 ms frame period).
    assert!(
        max_cpu_ms < 10.0,
        "expected CPU main to exclude pacing sleep, got {max_cpu_ms:.2} ms"
    );
}

#[test]
fn post_present_pacer_gate_respects_secondary_windows_frozen_and_fixed_fps() {
    // Visible main or secondary OS window runs pacer when not frozen and wall-clock paced.
    assert!(should_run_post_present_pacer(false, false, true));
    // Control: all OS windows minimized, frozen capture frame, or --fixed-fps disables pacer.
    assert!(!should_run_post_present_pacer(true, false, true));
    assert!(!should_run_post_present_pacer(false, true, true));
    assert!(!should_run_post_present_pacer(false, false, false));
}

#[test]
fn frame_pacer_schedules_non_blocking_wait_until_deadlines_without_spinning() {
    let mut pacer = FramePacer::default();
    let period = Duration::from_secs_f64(1.0 / 60.0);
    let t0 = Instant::now();
    let after_step = t0 + Duration::from_millis(2);
    let deadline = pacer
        .schedule_next(t0, after_step, Some(period))
        .expect("60 FPS step should schedule a future WaitUntil deadline");

    // ControlFlow switches to WaitUntil(deadline) instead of Poll, and an early wake
    // (e.g. mouse move) defers step() until the deadline unless display is dirty or exiting.
    assert_eq!(
        choose_event_loop_control_flow(
            after_step,
            false,
            false,
            false,
            pacer.pending_deadline(after_step)
        ),
        ControlFlow::WaitUntil(deadline)
    );
    let mid = t0 + Duration::from_millis(8);
    assert_eq!(
        should_defer_step_for_pacer(pacer.pending_deadline(mid), false, false, false, false),
        Some(deadline)
    );
    assert!(!pacer.take_ready(mid));
    // Urgent resize/display_dirty or quit bypasses deferral immediately.
    assert_eq!(
        should_defer_step_for_pacer(pacer.pending_deadline(mid), true, false, false, false),
        None
    );
    assert_eq!(
        should_defer_step_for_pacer(pacer.pending_deadline(mid), false, true, false, false),
        None
    );

    // Once the deadline arrives (within slack), take_ready consumes it cleanly.
    assert!(pacer.take_ready(deadline));
    assert_eq!(pacer.pending_deadline(deadline), None);
}

#[test]
fn idle_editor_switches_control_flow_from_poll_to_wait_until() {
    let base_idle = EditorIdleInput {
        is_editor: true,
        play_state_flags: 0,
        has_active_inputs: false,
        display_dirty: false,
        frames_rendered: 30,
        has_frame_limit_or_capture: false,
        notify_hub_on_present: false,
        wall_clock_paced: true,
        since_last_activity: EDITOR_IDLE_GRACE,
    };
    assert!(is_editor_idle(base_idle));

    let now = Instant::now();
    assert_eq!(
        choose_event_loop_control_flow(now, false, false, true, None),
        ControlFlow::WaitUntil(now + EDITOR_IDLE_POLL_INTERVAL)
    );
    // Active player (non-editor) never enters Editor idle sleep.
    assert!(!is_editor_idle(EditorIdleInput {
        is_editor: false,
        ..base_idle
    }));
    // Recent user input / animation grace window keeps full responsiveness.
    assert!(!is_editor_idle(EditorIdleInput {
        since_last_activity: Duration::from_millis(100),
        ..base_idle
    }));
    // Active Play Mode or entering Play Mode never idles; paused Play Mode can idle.
    assert!(!is_editor_idle(EditorIdleInput {
        play_state_flags: unbound_runtime::FRAME_STATUS_PLAYING,
        ..base_idle
    }));
    assert!(!is_editor_idle(EditorIdleInput {
        play_state_flags: unbound_runtime::FRAME_STATUS_ENTERING_PLAY,
        ..base_idle
    }));
    assert!(is_editor_idle(EditorIdleInput {
        play_state_flags: unbound_runtime::FRAME_STATUS_PLAYING
            | unbound_runtime::FRAME_STATUS_PAUSED,
        ..base_idle
    }));
    // Held input, dirty display, startup warm-up, or capture runs never idle.
    assert!(!is_editor_idle(EditorIdleInput {
        has_active_inputs: true,
        ..base_idle
    }));
    assert!(!is_editor_idle(EditorIdleInput {
        display_dirty: true,
        ..base_idle
    }));
    assert!(!is_editor_idle(EditorIdleInput {
        frames_rendered: 5,
        ..base_idle
    }));
    assert!(!is_editor_idle(EditorIdleInput {
        has_frame_limit_or_capture: true,
        ..base_idle
    }));
}
