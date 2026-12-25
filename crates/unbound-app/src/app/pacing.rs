use std::time::{Duration, Instant};
use unbound_runtime::FrameInput;
use winit::event_loop::ControlFlow;

use crate::render;

/// Packs Editor host per-frame flags for [`FrameInput::editor_flags`].
pub(super) fn editor_flags_for_frame(scene_view_input: bool, overlay_vsync: Option<bool>) -> u32 {
    let mut flags = 0;
    if scene_view_input {
        flags |= FrameInput::EDITOR_FLAG_SCENE_VIEW_INPUT;
    }
    if let Some(vsync) = overlay_vsync {
        flags |= FrameInput::EDITOR_FLAG_VSYNC_OVERRIDE;
        if vsync {
            flags |= FrameInput::EDITOR_FLAG_VSYNC_ENABLED;
        }
    }
    flags
}

/// Resolves the swapchain [`render::PresentMode`] from an optional Editor overlay override
/// and the runtime's `QualitySettings.vSyncCount` preference.
///
/// - Standalone `unbound run` (`overlay_vsync == None`) honors `runtime_vsync`
///   (`QualitySettings.vSyncCount`), preserving `current` when `runtime_vsync` is `None`.
/// - Editor GUI (`overlay_vsync == Some(vsync)`) follows the Editor Game View VSync toggle
///   (matching Unity 6000.0 Editor, where Game View VSync is independent of
///   `QualitySettings.vSyncCount` and defaults to OFF during Play Mode).
pub(super) fn desired_present_mode(
    overlay_vsync: Option<bool>,
    runtime_vsync: Option<bool>,
    current: render::PresentMode,
) -> render::PresentMode {
    match overlay_vsync.or(runtime_vsync) {
        Some(true) => render::PresentMode::AutoVsync,
        Some(false) => render::PresentMode::AutoNoVsync,
        None => current,
    }
}

/// Whether post-present wall-clock pacing runs on this step: disabled only when every OS window
/// is minimized (so `about_to_wait` sleeps via `ControlFlow::WaitUntil`), the `--frames` limit has
/// frozen stepping, or `--fixed-fps` disabled wall-clock pacing.
pub(crate) fn should_run_post_present_pacer(
    all_windows_minimized: bool,
    frozen: bool,
    wall_clock_paced: bool,
) -> bool {
    !all_windows_minimized && !frozen && wall_clock_paced
}

/// Resolves the effective VSync divisor for desktop frame pacing.
///
/// - Editor GUI (`overlay_vsync == Some(vsync)`) follows the Editor Game View VSync override
///   (`true` -> `1`, `false` -> `0`), matching Unity 6000.0.71f1 Editor where Game View VSync is
///   independent of `QualitySettings.vSyncCount`.
/// - Standalone players (`overlay_vsync == None`) honor `QualitySettings.vSyncCount` (defaulting
///   to `1` before the game reports a value).
pub(crate) fn effective_vsync_count(
    overlay_vsync: Option<bool>,
    runtime_vsync_count: Option<i32>,
) -> i32 {
    match overlay_vsync {
        Some(true) => 1,
        Some(false) => 0,
        None => runtime_vsync_count.unwrap_or(1).max(0),
    }
}

/// Computes the post-present software pacing period for desktop windowed hosts.
///
/// Matches Unity 6000.0.71f1:
/// - `effective_vsync_count == 0` (Game View VSync OFF in Editor Play Mode, or
///   `QualitySettings.vSyncCount == 0` in Standalone): `Application.targetFrameRate > 0` paces to
///   `1 / targetFrameRate`; `<= 0` runs uncapped (`None`).
/// - `effective_vsync_count == 1`: ignores `Application.targetFrameRate` and relies on hardware
///   swapchain VSync (`Fifo` / `FifoRelaxed`) when a synchronized present occurred (`None`), so
///   software sleep never fights VBlank or misses refresh deadlines. Falls back to
///   `1 / host_refresh_hz` only when presentation did not synchronize (e.g. occluded window).
/// - `effective_vsync_count >= 2` (Standalone `vSyncCount = 2..=4`): wakes 5% before the Nth
///   display refresh (`effective_vsync_count / host_refresh_hz * 0.95`) so the subsequent `Fifo`
///   present locks cleanly onto every Nth VBlank.
pub(crate) fn post_present_frame_period(
    effective_vsync_count: i32,
    target_frame_rate: i32,
    host_refresh_hz: f64,
    presented_with_hardware_vsync: bool,
) -> Option<Duration> {
    let refresh = if host_refresh_hz.is_finite() && host_refresh_hz >= 1.0 {
        host_refresh_hz
    } else {
        60.0
    };
    if effective_vsync_count <= 0 {
        return (target_frame_rate > 0)
            .then(|| Duration::from_secs_f64(1.0 / f64::from(target_frame_rate)));
    }
    if effective_vsync_count == 1 {
        if presented_with_hardware_vsync {
            return None;
        }
        return Some(Duration::from_secs_f64(1.0 / refresh));
    }
    Some(Duration::from_secs_f64(
        f64::from(effective_vsync_count) / refresh * 0.95,
    ))
}

/// Grace period after the last input, play-state change, or hierarchy edit before an idle Editor
/// drops from `ControlFlow::Poll` into low-power `ControlFlow::WaitUntil`, giving UI hover/fade
/// animations time to settle cleanly.
pub(super) const EDITOR_IDLE_GRACE: Duration = Duration::from_millis(500);
/// Background wake interval for an idle Editor so MCP/IPC requests and file watchers are still
/// serviced promptly while idle CPU usage stays near zero.
pub(super) const EDITOR_IDLE_POLL_INTERVAL: Duration = Duration::from_millis(100);
/// Release a `WaitUntil` pacer deadline when within this slack so minor OS timer jitter does not
/// trigger extra wakeups; `FramePacer::compute_deadline` anchors the next frame to `prev + period`
/// so long-term average FPS remains exact.
const FRAME_PACER_READY_SLACK: Duration = Duration::from_micros(250);

/// Snapshot of Editor liveness signals evaluated in `about_to_wait`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct EditorIdleInput {
    pub is_editor: bool,
    pub play_state_flags: u8,
    pub has_active_inputs: bool,
    pub display_dirty: bool,
    pub frames_rendered: u64,
    pub has_frame_limit_or_capture: bool,
    pub notify_hub_on_present: bool,
    pub wall_clock_paced: bool,
    pub since_last_activity: Duration,
}

/// Returns `true` when `unbound edit` is idle (not actively playing, no held/pending input, no
/// recent hierarchy/state changes, and past [`EDITOR_IDLE_GRACE`]) so `about_to_wait` can sleep
/// via `ControlFlow::WaitUntil` instead of burning CPU in `ControlFlow::Poll`.
pub(crate) fn is_editor_idle(input: EditorIdleInput) -> bool {
    if !input.is_editor {
        return false;
    }
    let play_active = (input.play_state_flags
        & (unbound_runtime::FRAME_STATUS_PLAYING | unbound_runtime::FRAME_STATUS_ENTERING_PLAY))
        != 0
        && (input.play_state_flags & unbound_runtime::FRAME_STATUS_PAUSED) == 0;
    if play_active
        || input.has_active_inputs
        || input.display_dirty
        || input.frames_rendered < 10
        || input.has_frame_limit_or_capture
        || input.notify_hub_on_present
        || !input.wall_clock_paced
    {
        return false;
    }
    input.since_last_activity >= EDITOR_IDLE_GRACE
}

/// Returns `Some(deadline)` when `about_to_wait` should defer `step()` until the scheduled
/// [`FramePacer`] deadline via `ControlFlow::WaitUntil` (still letting `winit` deliver OS input
/// events immediately without blocking the event loop). Urgent resize/close/capture states bypass
/// deferral so they execute immediately.
pub(crate) fn should_defer_step_for_pacer(
    pacer_deadline: Option<Instant>,
    display_dirty: bool,
    quit_requested: bool,
    minimized: bool,
    waiting_for_captures: bool,
) -> Option<Instant> {
    if display_dirty || quit_requested || minimized || waiting_for_captures {
        return None;
    }
    pacer_deadline
}

/// Selects the `winit` event-loop `ControlFlow` after `step()` finishes.
pub(crate) fn choose_event_loop_control_flow(
    now: Instant,
    waiting_for_captures: bool,
    minimized: bool,
    editor_idle: bool,
    pacer_deadline: Option<Instant>,
) -> ControlFlow {
    if waiting_for_captures {
        ControlFlow::WaitUntil(now + Duration::from_millis(2))
    } else if minimized {
        ControlFlow::WaitUntil(now + Duration::from_millis(16))
    } else if editor_idle {
        ControlFlow::WaitUntil(now + EDITOR_IDLE_POLL_INTERVAL)
    } else if let Some(deadline) = pacer_deadline {
        ControlFlow::WaitUntil(deadline)
    } else {
        ControlFlow::Poll
    }
}

/// Post-present wall-clock frame pacer for desktop windowed hosts.
///
/// Schedules deadlines consumed by `about_to_wait`'s `ControlFlow::WaitUntil` so the `winit`
/// event-loop thread never blocks in `thread::sleep` or burns CPU in a `yield_now()` spin loop.
#[derive(Debug, Default)]
pub(crate) struct FramePacer {
    next_frame_at: Option<Instant>,
    last_period: Option<Duration>,
    pending_deadline: Option<Instant>,
}

impl FramePacer {
    pub(crate) fn reset(&mut self) {
        self.next_frame_at = None;
        self.last_period = None;
        self.pending_deadline = None;
    }

    /// Computes the next frame deadline (if any) for a step that began at `step_start` and
    /// finished presentation at `now` under `period`.
    pub(crate) fn compute_deadline(
        &mut self,
        step_start: Instant,
        now: Instant,
        period: Option<Duration>,
    ) -> Option<Instant> {
        let Some(period) = period.filter(|p| !p.is_zero()) else {
            self.reset();
            return None;
        };
        let scheduled = if self.last_period == Some(period) {
            match self.next_frame_at {
                Some(prev) => prev + period,
                None => step_start + period,
            }
        } else {
            // Mode or target frame rate changed: anchor cleanly to this step's start.
            step_start + period
        };
        self.last_period = Some(period);
        if now >= scheduled {
            // A late frame (or a hardware-synced present whose period matched/exceeded `period`)
            // re-anchors to `now` rather than racing to catch up or stacking another full sleep.
            self.next_frame_at = Some(now);
            None
        } else {
            self.next_frame_at = Some(scheduled);
            Some(scheduled)
        }
    }

    /// Non-blocking: records the next frame deadline for `ControlFlow::WaitUntil` without sleeping
    /// or spinning the event-loop thread.
    pub(crate) fn schedule_next(
        &mut self,
        step_start: Instant,
        now: Instant,
        period: Option<Duration>,
    ) -> Option<Instant> {
        let deadline = self.compute_deadline(step_start, now, period);
        self.pending_deadline = deadline;
        deadline
    }

    /// Returns the active future deadline if more than [`FRAME_PACER_READY_SLACK`] remains.
    pub(crate) fn pending_deadline(&self, now: Instant) -> Option<Instant> {
        self.pending_deadline
            .filter(|&deadline| deadline.saturating_duration_since(now) > FRAME_PACER_READY_SLACK)
    }

    /// Consumes the pending deadline once `now` has reached it (within [`FRAME_PACER_READY_SLACK`]).
    pub(crate) fn take_ready(&mut self, now: Instant) -> bool {
        if self.pending_deadline(now).is_some() {
            return false;
        }
        self.pending_deadline = None;
        true
    }

    /// Blocking sleep fallback used by wall-clock tests without any `yield_now()` spin loop.
    #[cfg(test)]
    pub(crate) fn pace(&mut self, step_start: Instant, period: Option<Duration>) {
        let now = Instant::now();
        let Some(deadline) = self.schedule_next(step_start, now, period) else {
            return;
        };
        let wait = deadline.saturating_duration_since(now);
        if !wait.is_zero() {
            std::thread::sleep(wait);
        }
        self.pending_deadline = None;
    }
}

/// Resolves whether hardware VSync owns frame pacing for a standalone `Presenter::present` step.
///
/// With one in-flight frame on the async render thread, the step immediately after submitting a
/// batch can observe the previous `frame_id` (`SkippedStale`) before the render thread publishes
/// the new frame. Treating that single in-flight skip as hardware-VSync-paced prevents inserting
/// a software `1 / refresh_hz` wait before `Fifo` engages (which would halve throughput and
/// oscillate `dt`). Two or more consecutive stale skips mean no new frame is being produced, so
/// we fall back to software `1 / refresh_hz` `WaitUntil` pacing instead of spinning uncapped.
pub(super) fn resolve_hardware_vsync_pacing(
    outcome: render::PresentOutcome,
    hardware_vsync_active: bool,
    consecutive_stale_skips: &mut u32,
) -> bool {
    match outcome {
        render::PresentOutcome::Presented => {
            *consecutive_stale_skips = 0;
            hardware_vsync_active
        }
        render::PresentOutcome::SkippedStale => {
            *consecutive_stale_skips = consecutive_stale_skips.saturating_add(1);
            hardware_vsync_active && *consecutive_stale_skips == 1
        }
        render::PresentOutcome::NotPresented => {
            *consecutive_stale_skips = 0;
            false
        }
    }
}
