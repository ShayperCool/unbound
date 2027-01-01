use super::{EditSession, LazyRendererConfig, PendingOp, to_mcp_render_mode};
use anyhow::Result;
use serde_json::json;
use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};
use unbound_editor_ui::{EditorBridge, NativeGuiResponse};
use unbound_mcp::{McpCommand, McpServer, SessionPhase, ToolOutput};
use unbound_runtime::{
    FrameInput, Game, RenderMode,
    checkpoint::CheckpointStore,
    editor_gui_ffi::{BinOpWriter, GuiOpCode},
    watch::PendingChangeAccumulator,
};

impl EditSession {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        game: Game,
        mcp: McpServer,
        project_root: PathBuf,
        unbound_dir: PathBuf,
        target: String,
        watch: bool,
        width: i32,
        height: i32,
        headless_renderer: Option<unbound_app::HeadlessRenderer>,
        gui_bridge: Option<Arc<EditorBridge>>,
    ) -> Self {
        let is_windowed = !mcp.shared().snapshot().headless;
        let windowed_backend_kind = if unbound_app::software_gpu() {
            "software"
        } else {
            "gpu"
        };
        let checkpoints = CheckpointStore::new(&unbound_dir);
        let mut session = Self {
            game,
            mcp,
            project_root,
            unbound_dir,
            target,
            watch,
            pending_changes: PendingChangeAccumulator::new(),
            width,
            height,
            pending: None,
            should_quit: false,
            last_play_state_flags: 0,
            last_edit_mouse_buttons: 0,
            last_edit_interaction_sync: Instant::now() - Duration::from_secs(1),
            gui_undo_group_open: false,
            mcp_undo_group_open: false,
            gui_bridge,
            prewarm_progress: None,
            headless_renderer,
            lazy_renderer: None,
            render_mode: RenderMode::Always,
            virtual_wall_clock: false,
            virtual_clock_start_ticks: None,
            is_windowed,
            windowed_backend_kind,
            checkpoints,
        };
        session.sync_status_from_managed();
        session.sync_render_status_snapshot();
        session.set_phase(SessionPhase::Edit);
        session
    }

    /// Configures the session's initial [`RenderMode`] (`Always`, `OnDemand`, or `None`).
    pub fn with_render_mode(mut self, mode: RenderMode) -> Self {
        self.render_mode = mode;
        self.sync_render_status_snapshot();
        self
    }

    /// Records the session's initial opt-in virtual wall clock configuration (already applied at
    /// startup via [`unbound_runtime::GameOptions`]) and refreshes the MCP status snapshot.
    pub fn with_virtual_wall_clock(mut self, enabled: bool, start_utc_ticks: Option<i64>) -> Self {
        self.virtual_wall_clock = enabled;
        self.virtual_clock_start_ticks = start_utc_ticks;
        self.sync_render_status_snapshot();
        self
    }

    /// Attaches deferred offscreen renderer initialization data for lazy [`RenderMode::OnDemand`]
    /// rendering or mid-session switches to [`RenderMode::Always`].
    pub fn with_lazy_renderer(mut self, config: LazyRendererConfig) -> Self {
        self.lazy_renderer = Some(config);
        self
    }

    pub(super) fn renderer_initialized(&self) -> bool {
        self.is_windowed || self.headless_renderer.is_some()
    }

    pub(super) fn renderer_backend_kind(&self) -> Option<&'static str> {
        if let Some(renderer) = self.headless_renderer.as_ref() {
            Some(renderer.backend_kind())
        } else if self.is_windowed {
            Some(self.windowed_backend_kind)
        } else {
            None
        }
    }

    pub(super) fn current_skip_render_flags(&self) -> u32 {
        if self.render_mode.skips_frame_render() {
            FrameInput::EDITOR_FLAG_SKIP_RENDER
        } else {
            0
        }
    }

    pub(super) fn sync_render_status_snapshot(&self) {
        let render_mode = to_mcp_render_mode(self.render_mode);
        let fixed_fps = self.game.fixed_fps();
        let renderer_initialized = self.renderer_initialized();
        let renderer_backend = self.renderer_backend_kind().map(str::to_string);
        let gpu_frames_rendered = self.game.gpu_submitted_frames();
        let virtual_wall_clock = self.virtual_wall_clock;
        let virtual_clock_start = self
            .virtual_clock_start_ticks
            .map(unbound_mcp::format_utc_ticks_iso8601);
        let virtual_clock_utc_ticks = self.game.virtual_wall_clock_utc_ticks();
        self.mcp.shared().update_snapshot(|snap| {
            snap.render_mode = render_mode;
            snap.fixed_fps = fixed_fps;
            snap.renderer_initialized = renderer_initialized;
            snap.renderer_backend = renderer_backend;
            snap.gpu_frames_rendered = gpu_frames_rendered;
            snap.virtual_wall_clock = virtual_wall_clock;
            snap.virtual_clock_start = virtual_clock_start;
            snap.virtual_clock_utc_ticks = virtual_clock_utc_ticks;
        });
    }

    /// Ensures the offscreen renderer is initialized (lazily starting the GPU or CPU software
    /// fallback adapter and draining queued uploads on the first call). Returns
    /// `(just_initialized, backend_kind)`.
    pub(super) fn ensure_renderer_initialized(&mut self) -> Result<(bool, &'static str)> {
        if let Some(renderer) = self.headless_renderer.as_ref() {
            return Ok((false, renderer.backend_kind()));
        }
        if self.is_windowed {
            return Ok((false, self.windowed_backend_kind));
        }
        let Some(cfg) = self.lazy_renderer.take() else {
            anyhow::bail!("no graphics device or lazy renderer configuration is available");
        };
        match unbound_app::init_headless_renderer_lazy(
            &cfg.backend,
            &cfg.shader_roots,
            cfg.shader_compiler.clone(),
            cfg.metal_packed_measured,
            cfg.forced_device,
        ) {
            Ok(renderer) => {
                let kind = renderer.backend_kind();
                tracing::info!(
                    "lazily initialized offscreen renderer ({kind}: {})",
                    renderer.adapter_name()
                );
                self.headless_renderer = Some(renderer);
                self.sync_render_status_snapshot();
                Ok((true, kind))
            }
            Err(err) => {
                self.lazy_renderer = Some(cfg);
                Err(err)
            }
        }
    }

    /// Dynamically switches `render_mode` during an active session. Switching to
    /// [`RenderMode::Always`] lazily initializes the offscreen renderer if needed; switching to
    /// [`RenderMode::OnDemand`] or [`RenderMode::None`] defaults `fixed_fps` to 60 if unset.
    pub(super) fn set_render_mode(&mut self, mode: RenderMode) -> Result<bool> {
        let mut just_initialized = false;
        if mode == RenderMode::Always {
            let (init_now, _) = self.ensure_renderer_initialized()?;
            just_initialized = init_now;
        }
        self.render_mode = mode;
        if mode != RenderMode::Always && self.game.fixed_delta().is_none() {
            self.game.fix_frame_rate(60.0);
        }
        self.sync_render_status_snapshot();
        Ok(just_initialized)
    }

    /// Attaches the live background upfront prewarm progress handle so Play Mode entry, active
    /// Play frames, and script compilation pause background prewarming cleanly between work items
    /// and resume automatically when returning to Edit Mode.
    pub fn with_prewarm_progress(
        mut self,
        progress: Option<unbound_runtime::prewarm::PrewarmProgressHandle>,
    ) -> Self {
        self.prewarm_progress = progress;
        self.sync_prewarm_for_phase(self.mcp.shared().phase());
        self
    }

    pub(super) fn set_phase(&self, phase: SessionPhase) {
        self.mcp.shared().set_phase(phase);
        self.sync_prewarm_for_phase(phase);
    }

    fn sync_prewarm_for_phase(&self, phase: SessionPhase) {
        if let Some(prewarm) = &self.prewarm_progress {
            apply_prewarm_phase(prewarm, phase);
        }
    }

    /// Runs the interactive headless Edit-mode main loop until `session_close`, stdin EOF,
    /// a game quit request, or the optional `max_frames` limit is reached.
    /// When `screenshot` is provided, captures the final rendered offscreen GPU frame as a PNG
    /// before shutting down and flushing GPU caches.
    pub fn run_headless_loop(
        mut self,
        max_frames: Option<u32>,
        screenshot: Option<PathBuf>,
        mut overlay: Option<Box<dyn unbound_app::overlay::EditorOverlay>>,
    ) -> Result<()> {
        if screenshot.is_some() {
            if self.render_mode == RenderMode::None {
                self.finish_shutdown();
                anyhow::bail!(
                    "headless edit --screenshot cannot be used with --render-mode none (use --render-mode on-demand or always)"
                );
            }
            if self.headless_renderer.is_none() && self.lazy_renderer.is_none() {
                self.finish_shutdown();
                anyhow::bail!(
                    "headless edit --screenshot requires an initialized offscreen GPU renderer"
                );
            }
        }

        let mut stepped_frames: u32 = 0;
        let mut rendered_frames: u32 = 0;

        // Render/step one initial Edit frame so the scene and Edit camera are ready.
        if max_frames != Some(0) {
            let final_capture_frame = screenshot.is_some() && max_frames == Some(1);
            if final_capture_frame && let Err(err) = self.ensure_renderer_initialized() {
                self.finish_shutdown();
                return Err(err);
            }
            let frame_flags = if final_capture_frame {
                0
            } else {
                self.current_skip_render_flags()
            };
            if !self
                .game
                .step_headless_frame_with_flags(self.width, self.height, frame_flags)
            {
                self.should_quit = true;
            } else {
                stepped_frames = 1;
                if frame_flags == 0 {
                    rendered_frames = 1;
                }
                self.sync_status_from_managed();
                if let Some(bridge) = self.gui_bridge.as_ref() {
                    bridge.set_hierarchy_revision(unbound_runtime::hierarchy_revision());
                    bridge.set_has_custom_windows(unbound_runtime::has_custom_editor_windows());
                }
                if frame_flags == 0
                    && let (Some(renderer), Some(ov)) =
                        (self.headless_renderer.as_ref(), overlay.as_deref_mut())
                {
                    let _ = renderer.step_overlay_frame(
                        ov,
                        self.width.max(1) as u32,
                        self.height.max(1) as u32,
                    );
                }
            }
        }

        while !self.should_quit
            && !self.mcp.shared().is_shutdown_requested()
            && max_frames.is_none_or(|limit| stepped_frames < limit)
        {
            if self.pending.is_none() {
                let is_playing = matches!(
                    self.mcp.shared().phase(),
                    SessionPhase::Play | SessionPhase::Paused
                );
                if is_playing || max_frames.is_some() {
                    self.drain_commands();
                } else {
                    // In idle Edit mode, block briefly for immediate <1 ms MCP response with near-zero CPU.
                    if let Some(cmd) = self.mcp.recv_timeout(Duration::from_millis(16)) {
                        self.dispatch_queued_mcp_command(cmd);
                        self.drain_commands();
                    }
                }
            }

            if self.should_quit || self.mcp.shared().is_shutdown_requested() {
                break;
            }

            self.poll_watch_and_compile();

            let final_capture_frame =
                screenshot.is_some() && max_frames.is_some_and(|limit| stepped_frames + 1 == limit);
            if final_capture_frame && let Err(err) = self.ensure_renderer_initialized() {
                self.finish_shutdown();
                return Err(err);
            }
            let frame_flags = if final_capture_frame {
                0
            } else {
                self.current_skip_render_flags()
            };

            if !self
                .game
                .step_headless_frame_with_flags(self.width, self.height, frame_flags)
            {
                self.should_quit = true;
                break;
            }
            stepped_frames = stepped_frames.saturating_add(1);
            if frame_flags == 0 {
                rendered_frames = rendered_frames.saturating_add(1);
            }

            self.advance_pending_after_frame();
            self.sync_play_state_from_atomic();
            if let Some(bridge) = self.gui_bridge.as_ref() {
                bridge.set_hierarchy_revision(unbound_runtime::hierarchy_revision());
                bridge.set_has_custom_windows(unbound_runtime::has_custom_editor_windows());
            }
            if frame_flags == 0
                && let (Some(renderer), Some(ov)) =
                    (self.headless_renderer.as_ref(), overlay.as_deref_mut())
            {
                let _ = renderer.step_overlay_frame(
                    ov,
                    self.width.max(1) as u32,
                    self.height.max(1) as u32,
                );
            }
        }

        if overlay.is_some() {
            // Drain any final native GUI reads requested by the last UI frame before capture.
            self.drain_commands();
        }

        let capture_result = if let Some(path) = screenshot.as_deref() {
            if rendered_frames == 0 {
                Err(anyhow::anyhow!(
                    "no rendered frame available for headless screenshot (step at least 1 frame)"
                ))
            } else {
                match (self.headless_renderer.as_ref(), overlay.as_deref_mut()) {
                    (Some(renderer), Some(ov)) => renderer.capture_overlay_png(
                        ov,
                        self.width.max(1) as u32,
                        self.height.max(1) as u32,
                        path,
                    ),
                    (Some(renderer), None) => renderer.capture_png(
                        self.width.max(1) as u32,
                        self.height.max(1) as u32,
                        path,
                    ),
                    (None, _) => Err(anyhow::anyhow!(
                        "headless edit --screenshot requires an initialized offscreen GPU renderer"
                    )),
                }
            }
        } else {
            Ok(())
        };

        if let Some(mut ov) = overlay {
            ov.shutdown();
        }
        self.finish_shutdown();
        capture_result
    }

    fn finish_shutdown(&mut self) {
        self.set_phase(SessionPhase::ShuttingDown);
        if let Some(op) = self.pending.take() {
            let reply = match op {
                PendingOp::WaitFrames { reply, .. }
                | PendingOp::InputFrames { reply, .. }
                | PendingOp::WaitFor { reply, .. } => Some(reply),
                PendingOp::NativePlayStep { .. } => None,
            };
            if let Some(reply) = reply {
                let _ = reply.send(ToolOutput::Error {
                    code: "shutting_down".into(),
                    message: "Edit session shut down before the operation completed.".into(),
                    stack_trace: None,
                    phase: SessionPhase::ShuttingDown.as_str().into(),
                    details: None,
                });
            }
        }
        unbound_runtime::set_log_sink(None);
        self.game.shutdown();
        if let Some(renderer) = self.headless_renderer.as_mut() {
            renderer.flush_caches();
        }
        self.mcp.shutdown();
    }

    /// Atomically claims a queued [`McpCommand`] (`Pending -> Claimed`) before closing GUI Undo
    /// groups, invalidating editors, or invoking any handler. Already cancelled or expired
    /// commands are skipped cleanly without mutating scene or Undo state.
    fn dispatch_queued_mcp_command(&mut self, cmd: McpCommand) -> bool {
        if !claim_queued_mcp_command(&cmd) {
            return false;
        }
        if self.gui_undo_group_open {
            self.close_gui_undo_group();
        }
        if let Some(bridge) = self.gui_bridge.as_ref() {
            bridge.invalidate_editors(&cmd.tool);
        }
        self.track_mcp_undo_group(&cmd.tool);
        self.handle_command(cmd);
        true
    }

    fn drain_commands(&mut self) {
        while self.pending.is_none() && !self.should_quit {
            if let Some(cmd) = self.mcp.try_recv() {
                self.dispatch_queued_mcp_command(cmd);
                continue;
            }
            let Some(gui_cmd) = self
                .gui_bridge
                .as_ref()
                .and_then(|b| b.pop_native_command())
            else {
                break;
            };
            if self.mcp_undo_group_open {
                self.close_mcp_undo_group();
            }
            self.exec_native_gui_command(gui_cmd);
        }
        if !self.should_quit {
            self.drain_native_gui_reads();
        }
    }

    fn track_mcp_undo_group(&mut self, tool: &str) {
        match tool {
            "undo_begin_group" => self.mcp_undo_group_open = true,
            "undo_end_group" | "play_enter" | "play_stop" | "scene_new" | "scene_open" => {
                self.mcp_undo_group_open = false;
            }
            _ => {}
        }
    }

    fn close_gui_undo_group(&mut self) {
        self.gui_undo_group_open = false;
        if let Ok(ffi) = self.game.editor_gui_ffi() {
            let mut w = BinOpWriter::new();
            w.write_bool(true);
            let _ = ffi.execute_op(GuiOpCode::UndoEndGroup, &w.finish());
        }
    }

    fn close_mcp_undo_group(&mut self) {
        self.mcp_undo_group_open = false;
        let _ = self.exec_managed_raw("undo_end_group", json!({ "collapse": true }));
    }

    fn poll_watch_and_compile(&mut self) {
        if self.pending.is_some() || self.should_quit {
            return;
        }
        // Always ingest settled watcher events (when watch is enabled) and explicit script
        // compile/reload requests into the generation-tracked accumulator — NEVER discard them
        // while in Play or Paused mode.
        self.game
            .ingest_pending_changes(self.watch, &mut self.pending_changes);

        let can_apply = self.mcp.shared().phase() == SessionPhase::Edit;
        let actions = self.pending_changes.plan_edit_actions(can_apply);
        if !actions.refresh_assets && !actions.compile {
            return;
        }

        if actions.refresh_assets {
            if let Ok(ffi) = self.game.editor_gui_ffi() {
                let _ = ffi.execute_op(GuiOpCode::AssetRefresh, &[]);
            }
            if let Some(bridge) = self.gui_bridge.as_ref() {
                bridge.bump_asset_revision();
            }
            self.pending_changes.ack_assets(actions.snapshot);
        }

        if actions.compile {
            let _ = self.run_compile_and_reload(true, actions.force_reload);
        }
    }

    fn advance_pending_after_frame(&mut self) {
        let Some(op) = self.pending.take() else {
            return;
        };
        match op {
            PendingOp::WaitFrames {
                mut remaining,
                started_frame,
                reply,
            } => {
                remaining = remaining.saturating_sub(1);
                if remaining == 0 {
                    let current = self.game.frame_count();
                    self.sync_status_from_managed();
                    let _ = reply.send(ToolOutput::Json(json!({
                        "waitedFrames": current.saturating_sub(started_frame),
                        "frameCount": current,
                    })));
                } else {
                    self.pending = Some(PendingOp::WaitFrames {
                        remaining,
                        started_frame,
                        reply,
                    });
                }
            }
            PendingOp::InputFrames {
                mut remaining,
                summary,
                reply,
            } => {
                remaining = remaining.saturating_sub(1);
                if remaining == 0 {
                    self.sync_status_from_managed();
                    let _ = reply.send(ToolOutput::Json(summary));
                } else {
                    self.pending = Some(PendingOp::InputFrames {
                        remaining,
                        summary,
                        reply,
                    });
                }
            }
            PendingOp::NativePlayStep {
                mut remaining,
                label,
                refresh,
            } => {
                remaining = remaining.saturating_sub(1);
                if remaining == 0 {
                    self.sync_status_from_managed();
                    if let Some(bridge) = self.gui_bridge.as_ref() {
                        bridge.push_native_response(NativeGuiResponse::CommandApplied {
                            label,
                            refresh,
                            error: None,
                        });
                    }
                } else {
                    if let Ok(ffi) = self.game.editor_gui_ffi() {
                        let _ = ffi.execute_op(GuiOpCode::PlayStep, &[]);
                    }
                    self.pending = Some(PendingOp::NativePlayStep {
                        remaining,
                        label,
                        refresh,
                    });
                }
            }
            PendingOp::WaitFor {
                kind,
                args,
                after_console_seq,
                deadline,
                max_frames,
                mut frames_waited,
                reply,
            } => {
                frames_waited += 1;
                match self.evaluate_wait_for(&kind, &args, after_console_seq) {
                    Ok(Some(match_val)) => {
                        self.sync_status_from_managed();
                        let _ = reply.send(ToolOutput::Json(json!({
                            "matched": true,
                            "kind": kind,
                            "framesWaited": frames_waited,
                            "match": match_val,
                        })));
                    }
                    Ok(None) => {
                        if frames_waited >= max_frames || Instant::now() >= deadline {
                            let _ = reply.send(ToolOutput::Error {
                                code: "timeout".into(),
                                message: format!(
                                    "wait_for '{kind}' did not match within {frames_waited} frame(s)."
                                ),
                                stack_trace: None,
                                phase: self.mcp.shared().phase().as_str().into(),
                                details: Some(json!({ "framesWaited": frames_waited })),
                            });
                        } else {
                            self.pending = Some(PendingOp::WaitFor {
                                kind,
                                args,
                                after_console_seq,
                                deadline,
                                max_frames,
                                frames_waited,
                                reply,
                            });
                        }
                    }
                    Err(err_output) => {
                        let _ = reply.send(err_output);
                    }
                }
            }
        }
    }

    /// Zero-alloc per-frame check of the Play/Pause/EnteringPlay atomic bitmask reported by
    /// managed `Game.Frame`. Only updates `SharedState` and performs a full `mcp-status`
    /// snapshot refresh when a state transition actually occurred.
    fn sync_play_state_from_atomic(&mut self) {
        let current_flags = unbound_runtime::play_state_flags();
        if apply_atomic_play_state_transition(
            &mut self.last_play_state_flags,
            current_flags,
            self.should_quit,
            self.mcp.shared(),
        ) {
            self.sync_prewarm_for_phase(self.mcp.shared().phase());
            self.sync_status_from_managed();
        }
    }

    fn sync_navigation(&mut self) {
        let Some(motion) = self
            .game
            .editor_gui_ffi()
            .ok()
            .and_then(|ffi| ffi.read_camera_motion())
        else {
            // A pick, gizmo drag, shortcut or scene transition also changed the status.
            self.sync_status_from_managed();
            return;
        };
        self.mcp.shared().publish_camera_motion(
            camera_motion(motion),
            self.game.gpu_submitted_frames(),
            self.game.virtual_wall_clock_utc_ticks(),
        );
    }

    pub(super) fn sync_status_from_managed(&mut self) {
        let Ok(ffi) = self.game.editor_gui_ffi() else {
            return;
        };
        let Ok(status) = ffi.read_status() else {
            return;
        };
        let synced_flags = play_state_flags_from_managed_status(
            status.is_playing,
            status.is_paused,
            Some(status.phase.as_str()),
        );
        self.last_play_state_flags = synced_flags;
        let next_phase = phase_from_play_state_flags(synced_flags, self.should_quit);

        self.set_phase(next_phase);
        self.mcp.shared().update_snapshot(|snap| {
            snap.phase = next_phase;
            snap.mode = next_phase.as_str().to_string();
            snap.is_playing = status.is_playing;
            snap.is_paused = status.is_paused;
            snap.session_generation = status.session_generation;
            snap.open_scenes = status.open_scenes;
            snap.undo = status.undo;
            snap.editor_camera = status.editor_camera;
            snap.camera_motion = None;
            snap.selected_ids = status.selected_ids;
            snap.active_selection_id = status.active_selection_id;
            snap.editor_tool = status.editor_tool;
            snap.pivot_space = status.pivot_space;
            snap.prefab_stage_asset_path = status.prefab_stage_asset_path;
            snap.prefab_stage_read_only = status.prefab_stage_read_only;
            snap.prefab_stage_dirty = status.prefab_stage_dirty;
            snap.prefab_stage_in_context = status.prefab_stage_in_context;
            snap.prefab_stage_context_mode = status.prefab_stage_context_mode;
            snap.prefab_stage_auto_save = status.prefab_stage_auto_save;
            snap.stage_breadcrumbs = status
                .stage_breadcrumbs
                .into_iter()
                .map(|b| unbound_mcp::StageBreadcrumb {
                    name: b.name,
                    asset_path: b.asset_path,
                    is_prefab: b.is_prefab,
                    is_read_only: b.is_read_only,
                    is_in_context: b.is_in_context,
                    is_dirty: b.is_dirty,
                })
                .collect();
            snap.render_mode = to_mcp_render_mode(self.render_mode);
            snap.fixed_fps = self.game.fixed_fps();
            snap.renderer_initialized = self.renderer_initialized();
            snap.renderer_backend = self.renderer_backend_kind().map(str::to_string);
            snap.gpu_frames_rendered = self.game.gpu_submitted_frames();
            snap.virtual_wall_clock = self.virtual_wall_clock;
            snap.virtual_clock_start = self
                .virtual_clock_start_ticks
                .map(unbound_mcp::format_utc_ticks_iso8601);
            snap.virtual_clock_utc_ticks = self.game.virtual_wall_clock_utc_ticks();
        });
    }
}

pub(super) fn camera_motion(
    motion: unbound_runtime::editor_gui_ffi::NativeCameraMotion,
) -> unbound_mcp::state::CameraMotion {
    // Match SafeFinite on the complete binary status path.
    let finite = |v: f32| if v.is_finite() { v } else { 0.0 };
    unbound_mcp::state::CameraMotion {
        position: motion.position.map(finite),
        rotation: motion.rotation.map(finite),
        euler_angles: motion.euler_angles.map(finite),
        pivot: motion.pivot.map(finite),
        orthographic_size: finite(motion.orthographic_size),
        fly_speed: finite(motion.fly_speed),
        marquee_rect: motion.marquee_rect.map(finite),
        marquee_active: motion.marquee_active != 0,
    }
}

impl unbound_app::FrameDriver for EditSession {
    fn frame(&mut self, input: &FrameInput) -> bool {
        self.width = input.screen_width.max(1);
        self.height = input.screen_height.max(1);
        if self.should_quit || self.mcp.shared().is_shutdown_requested() {
            return false;
        }
        if self.pending.is_none() {
            self.drain_commands();
        }
        if self.should_quit || self.mcp.shared().is_shutdown_requested() {
            return false;
        }
        self.poll_watch_and_compile();
        let skip_flags = self.current_skip_render_flags();
        let frame_ok = if skip_flags != 0 {
            let mut modified = *input;
            modified.editor_flags |= skip_flags;
            self.game.frame(&modified)
        } else {
            self.game.frame(input)
        };
        if !frame_ok {
            self.should_quit = true;
            return false;
        }
        self.advance_pending_after_frame();
        self.sync_play_state_from_atomic();
        if let Some(bridge) = self.gui_bridge.as_ref() {
            bridge.set_hierarchy_revision(unbound_runtime::hierarchy_revision());
            bridge.set_has_custom_windows(unbound_runtime::has_custom_editor_windows());
        }

        // Keep GUI camera orientation gizmo, Scene View picking, and Inspector Transform in sync
        // with interactive Scene View navigation & 3D gizmo drags (both Edit Mode and Play Mode
        // when the Scene View owns input) — zero overhead when idle.
        let phase = self.mcp.shared().phase();
        let scene_nav_active = phase == SessionPhase::Edit
            || (phase == SessionPhase::Play
                && (input.editor_flags & FrameInput::EDITOR_FLAG_SCENE_VIEW_INPUT) != 0);
        if self.gui_bridge.is_some() && scene_nav_active {
            let buttons = input.mouse_buttons;
            let released = self.last_edit_mouse_buttons != 0 && buttons == 0;
            let active_nav =
                buttons != 0 || input.scroll_x.abs() > 1e-4 || input.scroll_y.abs() > 1e-4;
            if released
                || (active_nav
                    && self.last_edit_interaction_sync.elapsed() >= Duration::from_millis(33))
            {
                self.last_edit_interaction_sync = Instant::now();
                self.sync_navigation();
                if released && let Some(bridge) = self.gui_bridge.as_ref() {
                    bridge.bump_inspector_revision();
                }
            }
            self.last_edit_mouse_buttons = buttons;
        } else {
            self.last_edit_mouse_buttons = 0;
        }
        !self.should_quit && !self.mcp.shared().is_shutdown_requested()
    }

    fn shutdown(&mut self) {
        self.finish_shutdown();
    }

    fn is_wall_clock_paced(&self) -> bool {
        unbound_app::FrameDriver::is_wall_clock_paced(&self.game)
    }
}

/// Packs managed `mcp-status` fields into the same bitmask used by `Game.Frame`.
pub(super) fn play_state_flags_from_managed_status(
    is_playing: bool,
    is_paused: bool,
    phase_name: Option<&str>,
) -> u8 {
    let mut flags = 0u8;
    if is_playing {
        flags |= unbound_runtime::FRAME_STATUS_PLAYING;
    }
    if is_paused {
        flags |= unbound_runtime::FRAME_STATUS_PAUSED;
    }
    if phase_name == Some("EnteringPlay") {
        flags |= unbound_runtime::FRAME_STATUS_ENTERING_PLAY;
    }
    flags
}

/// Maps the zero-alloc `Game.Frame` Play/Pause/EnteringPlay bitmask to a [`SessionPhase`].
pub(super) fn phase_from_play_state_flags(flags: u8, should_quit: bool) -> SessionPhase {
    if should_quit {
        SessionPhase::ShuttingDown
    } else if (flags & unbound_runtime::FRAME_STATUS_ENTERING_PLAY) != 0 {
        SessionPhase::EnteringPlay
    } else if (flags & unbound_runtime::FRAME_STATUS_PLAYING) != 0 {
        if (flags & unbound_runtime::FRAME_STATUS_PAUSED) != 0 {
            SessionPhase::Paused
        } else {
            SessionPhase::Play
        }
    } else {
        SessionPhase::Edit
    }
}

/// Synchronizes the background upfront prewarm worker's pause/cancel state with [`SessionPhase`].
pub(super) fn apply_prewarm_phase(
    prewarm: &unbound_runtime::prewarm::PrewarmProgress,
    phase: SessionPhase,
) {
    match phase {
        SessionPhase::ShuttingDown => prewarm.cancel(),
        SessionPhase::EnteringPlay
        | SessionPhase::Play
        | SessionPhase::Paused
        | SessionPhase::ExitingPlay
        | SessionPhase::Compiling
        | SessionPhase::ReloadingDomain => prewarm.set_paused(true),
        SessionPhase::Starting | SessionPhase::Edit => prewarm.set_paused(false),
    }
}

/// Applies an atomic Play/Pause/EnteringPlay transition when `current_flags` differs from
/// `last_flags`. Returns `true` only on actual state changes so steady-state frames perform
/// zero JSON-FFI calls and zero allocations.
pub(super) fn apply_atomic_play_state_transition(
    last_flags: &mut u8,
    current_flags: u8,
    should_quit: bool,
    shared: &unbound_mcp::SharedState,
) -> bool {
    if current_flags == *last_flags {
        return false;
    }
    *last_flags = current_flags;
    shared.set_phase(phase_from_play_state_flags(current_flags, should_quit));
    true
}

/// Shared atomic `Pending -> Claimed` gate invoked before ANY queued MCP command executes in
/// both the idle headless loop (`recv_timeout`) and the main-loop `drain_commands` path.
pub(super) fn claim_queued_mcp_command(cmd: &McpCommand) -> bool {
    if let Err(state) = cmd.try_claim() {
        tracing::debug!(
            tool = %cmd.tool,
            session_id = %cmd.session_id(),
            request_id = ?cmd.request_id(),
            state = state.as_str(),
            "skipping already cancelled or expired queued MCP command"
        );
        return false;
    }
    true
}
