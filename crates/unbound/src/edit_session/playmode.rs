use super::EditSession;
use serde_json::{Value, json};
use std::{sync::mpsc::SyncSender, time::Instant};
use unbound_mcp::{ConsoleLevel, SessionPhase, ToolOutput};
use unbound_runtime::{FrameInput, RenderMode};

impl EditSession {
    pub(super) fn apply_optional_sim_config(
        &mut self,
        args: &Value,
    ) -> std::result::Result<bool, ToolOutput> {
        // Phase 1: parse and validate every parameter before mutating any session state or lazily
        // initializing the offscreen renderer, so an invalid argument never leaves partial state.
        let parsed_mode =
            if let Some(mode_val) = args.get("render_mode").or_else(|| args.get("renderMode")) {
                let Some(mode_str) = mode_val.as_str() else {
                    return Err(self.error_out(
                    "invalid_argument",
                    "Parameter 'render_mode' must be a string ('always', 'on_demand', or 'none').",
                ));
                };
                Some(
                    RenderMode::parse(mode_str)
                        .map_err(|msg| self.error_out("invalid_argument", &msg))?,
                )
            } else {
                None
            };

        let parsed_fps =
            if let Some(fps_val) = args.get("fixed_fps").or_else(|| args.get("fixedFps")) {
                let Some(fps) = fps_val.as_f64() else {
                    return Err(self.error_out(
                        "invalid_argument",
                        "Parameter 'fixed_fps' must be a positive finite number.",
                    ));
                };
                if !(fps.is_finite() && fps > 0.0) {
                    return Err(self.error_out(
                        "invalid_argument",
                        &format!("Invalid fixed_fps '{fps}': expected a positive finite number."),
                    ));
                }
                Some(fps)
            } else {
                None
            };

        let vwc_arg = args
            .get("virtual_wall_clock")
            .or_else(|| args.get("virtualWallClock"));
        let start_arg = args
            .get("virtual_clock_start")
            .or_else(|| args.get("virtualClockStart"));
        let parsed_vwc: Option<(bool, Option<Option<i64>>)> =
            if vwc_arg.is_some() || start_arg.is_some() {
                let next_enabled = match vwc_arg {
                    Some(val) => val.as_bool().ok_or_else(|| {
                        self.error_out(
                            "invalid_argument",
                            "Parameter 'virtual_wall_clock' must be a boolean.",
                        )
                    })?,
                    None => self.virtual_wall_clock,
                };
                let start_update: Option<Option<i64>> = match start_arg {
                    Some(val) if val.is_null() => Some(None),
                    Some(val) => {
                        if !next_enabled {
                            return Err(self.error_out(
                                "invalid_argument",
                                "Parameter 'virtual_clock_start' requires virtual_wall_clock=true.",
                            ));
                        }
                        let ticks = unbound_mcp::parse_virtual_clock_start_json(val)
                            .map_err(|msg| self.error_out("invalid_argument", &msg))?;
                        Some(Some(ticks))
                    }
                    None => None,
                };
                Some((next_enabled, start_update))
            } else {
                None
            };

        // Phase 2: apply validated updates atomically.
        let mut just_initialized = false;
        let mut snapshot_dirty = false;
        if let Some(mode) = parsed_mode {
            just_initialized = self
                .set_render_mode(mode)
                .map_err(|err| self.error_out("renderer_init_failed", &format!("{err:#}")))?;
        }
        if let Some(fps) = parsed_fps {
            self.game.fix_frame_rate(fps);
            snapshot_dirty = true;
        }
        if let Some((next_enabled, start_update)) = parsed_vwc {
            if let Some(new_start) = start_update {
                self.virtual_clock_start_ticks = new_start;
            }
            if next_enabled != self.virtual_wall_clock || start_update.is_some() {
                self.virtual_wall_clock = next_enabled;
                self.game
                    .set_virtual_wall_clock(next_enabled, start_update, false);
                snapshot_dirty = true;
            }
        }
        if snapshot_dirty {
            self.sync_render_status_snapshot();
        }
        Ok(just_initialized)
    }

    pub(super) fn handle_play_enter(&mut self, arguments: Value, reply: SyncSender<ToolOutput>) {
        let just_initialized = match self.apply_optional_sim_config(&arguments) {
            Ok(init) => init,
            Err(err_out) => {
                let _ = reply.send(err_out);
                return;
            }
        };
        self.set_phase(SessionPhase::EnteringPlay);
        let mut out = self.exec_managed_tool("play_enter", &arguments);
        self.sync_status_from_managed();
        if let Some(bridge) = self.gui_bridge.as_ref() {
            bridge.bump_mutation_revision();
        }
        if let ToolOutput::Json(Value::Object(ref mut map)) = out {
            map.insert(
                "render_mode".to_string(),
                Value::String(self.render_mode.as_str().to_string()),
            );
            map.insert(
                "fixed_fps".to_string(),
                self.game.fixed_fps().map_or(Value::Null, |fps| json!(fps)),
            );
            map.insert(
                "renderer_initialized".to_string(),
                Value::Bool(self.renderer_initialized()),
            );
            map.insert(
                "renderer_backend".to_string(),
                self.renderer_backend_kind()
                    .map_or(Value::Null, |b| Value::String(b.to_string())),
            );
            map.insert(
                "gpu_lazy_initialized".to_string(),
                Value::Bool(just_initialized),
            );
            map.insert(
                "virtual_wall_clock".to_string(),
                Value::Bool(self.virtual_wall_clock),
            );
            map.insert(
                "virtual_clock_start".to_string(),
                self.virtual_clock_start_ticks
                    .map(unbound_mcp::format_utc_ticks_iso8601)
                    .map_or(Value::Null, Value::String),
            );
            map.insert(
                "virtual_clock_utc".to_string(),
                self.game
                    .virtual_wall_clock_utc_ticks()
                    .map(unbound_mcp::format_utc_ticks_iso8601)
                    .map_or(Value::Null, Value::String),
            );
        }
        let _ = reply.send(out);
    }

    pub(super) fn handle_playmode_control(
        &mut self,
        arguments: Value,
        reply: SyncSender<ToolOutput>,
    ) {
        let just_initialized = match self.apply_optional_sim_config(&arguments) {
            Ok(init) => init,
            Err(err_out) => {
                let _ = reply.send(err_out);
                return;
            }
        };
        self.sync_status_from_managed();
        let _ = reply.send(ToolOutput::Json(json!({
            "ok": true,
            "render_mode": self.render_mode.as_str(),
            "fixed_fps": self.game.fixed_fps(),
            "renderer_initialized": self.renderer_initialized(),
            "renderer_backend": self.renderer_backend_kind(),
            "gpu_frames_rendered": self.game.gpu_submitted_frames(),
            "gpu_lazy_initialized": just_initialized,
            "virtual_wall_clock": self.virtual_wall_clock,
            "virtual_clock_start": self.virtual_clock_start_ticks.map(unbound_mcp::format_utc_ticks_iso8601),
            "virtual_clock_utc": self.game.virtual_wall_clock_utc_ticks().map(unbound_mcp::format_utc_ticks_iso8601),
            "phase": self.mcp.shared().phase().as_str(),
        })));
    }

    pub(super) fn handle_play_step(&mut self, arguments: Value, reply: SyncSender<ToolOutput>) {
        let phase = self.mcp.shared().phase();
        if !matches!(phase, SessionPhase::Play | SessionPhase::Paused) {
            let _ = reply.send(self.error_out("invalid_phase", "play_step requires Play mode."));
            return;
        }
        if let Err(err_out) = self.apply_optional_sim_config(&arguments) {
            let _ = reply.send(err_out);
            return;
        }
        let frames: u32 = if let Some(f_val) = arguments.get("frames") {
            let Some(n) = f_val.as_u64() else {
                let _ = reply.send(self.error_out(
                    "invalid_argument",
                    "Parameter 'frames' must be an integer between 1 and 100000.",
                ));
                return;
            };
            if !(1..=100_000).contains(&n) {
                let _ = reply.send(self.error_out(
                    "invalid_argument",
                    "Parameter 'frames' must be between 1 and 100000.",
                ));
                return;
            }
            n as u32
        } else if let Some(s_val) = arguments.get("seconds") {
            let Some(secs) = s_val.as_f64() else {
                let _ = reply.send(self.error_out(
                    "invalid_argument",
                    "Parameter 'seconds' must be a positive finite number.",
                ));
                return;
            };
            if !(secs.is_finite() && secs > 0.0) {
                let _ = reply.send(self.error_out(
                    "invalid_argument",
                    "Parameter 'seconds' must be a positive finite number.",
                ));
                return;
            }
            let fps = self.game.fixed_fps().unwrap_or(60.0);
            let computed = (secs * fps).ceil();
            if !(computed.is_finite() && computed >= 1.0 && computed <= 100_000.0) {
                let _ = reply.send(self.error_out(
                    "invalid_argument",
                    "Requested 'seconds' exceeds the 100000-frame batch step limit.",
                ));
                return;
            }
            computed as u32
        } else {
            1
        };

        // Preserve Unity `EditorApplication.Step()` semantics: stepping from unpaused Play mode
        // pauses Play mode first so the outer headless loop does not free-run extra frames after
        // the deterministic batch finishes and before the next MCP command (e.g. `screenshot`).
        if phase == SessionPhase::Play {
            if let ToolOutput::Error {
                code,
                message,
                stack_trace,
                phase,
                details,
            } = self.exec_managed_tool("play_pause", &json!({}))
            {
                let _ = reply.send(ToolOutput::Error {
                    code,
                    message,
                    stack_trace,
                    phase,
                    details,
                });
                return;
            }
            self.set_phase(SessionPhase::Paused);
        }

        let started = Instant::now();
        let console_seq_before = self.mcp.shared().latest_console_seq();
        let gpu_frames_before = self.game.gpu_submitted_frames();
        let step_flags = self.current_skip_render_flags() | FrameInput::EDITOR_FLAG_FORCE_STEP;

        let mut frames_stepped: u32 = 0;
        let mut exited_play_mode = false;
        for _ in 0..frames {
            if !self
                .game
                .step_headless_frame_with_flags(self.width, self.height, step_flags)
            {
                self.should_quit = true;
                break;
            }
            frames_stepped = frames_stepped.saturating_add(1);
            if (unbound_runtime::play_state_flags() & unbound_runtime::FRAME_STATUS_PLAYING) == 0 {
                exited_play_mode = true;
                break;
            }
            if self.mcp.shared().is_shutdown_requested() {
                break;
            }
        }

        let wall_ms = started.elapsed().as_secs_f64() * 1000.0;
        let dt = self.game.fixed_delta().unwrap_or(1.0 / 60.0);
        let simulated_seconds = f64::from(frames_stepped) * dt;
        let effective_fps = if wall_ms > 0.0 {
            f64::from(frames_stepped) / (wall_ms / 1000.0)
        } else {
            0.0
        };
        let gpu_frames_rendered = self
            .game
            .gpu_submitted_frames()
            .saturating_sub(gpu_frames_before);
        let new_errors = self.mcp.shared().entries_since(
            console_seq_before,
            &[
                ConsoleLevel::Error,
                ConsoleLevel::Assert,
                ConsoleLevel::Exception,
            ],
            64,
        );

        self.sync_status_from_managed();
        if let Some(bridge) = self.gui_bridge.as_ref() {
            bridge.set_hierarchy_revision(unbound_runtime::hierarchy_revision());
            bridge.set_has_custom_windows(unbound_runtime::has_custom_editor_windows());
        }

        let _ = reply.send(ToolOutput::Json(json!({
            "stepped": true,
            "frameCount": self.game.frame_count(),
            "isPaused": self.mcp.shared().snapshot().is_paused,
            "exitedPlayMode": exited_play_mode,
            "frames_stepped": frames_stepped,
            "simulated_seconds": simulated_seconds,
            "wall_ms": wall_ms,
            "effective_fps": effective_fps,
            "render_mode": self.render_mode.as_str(),
            "gpu_frames_rendered": gpu_frames_rendered,
            "virtual_wall_clock": self.virtual_wall_clock,
            "virtual_clock_utc": self.game.virtual_wall_clock_utc_ticks().map(unbound_mcp::format_utc_ticks_iso8601),
            "new_error_count": new_errors.len(),
            "new_errors": new_errors,
        })));
    }

    pub(super) fn handle_screenshot(&mut self, arguments: Value, reply: SyncSender<ToolOutput>) {
        let force_render = arguments
            .get("force_render")
            .or_else(|| arguments.get("forceRender"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if self.render_mode == RenderMode::None && !force_render {
            let _ = reply.send(self.error_out(
                "render_disabled",
                "screenshot is disabled in render_mode='none'. Switch render_mode to 'on_demand' or 'always' via playmode(action='set_render_mode'), or pass force_render=true.",
            ));
            return;
        }
        let (just_initialized, backend_kind) = match self.ensure_renderer_initialized() {
            Ok(pair) => pair,
            Err(err) => {
                let _ = reply.send(self.error_out(
                    "renderer_init_failed",
                    &format!("Could not initialize offscreen renderer for screenshot: {err:#}"),
                ));
                return;
            }
        };
        let mut out = self.exec_managed_tool("screenshot", &arguments);
        self.sync_render_status_snapshot();
        if let ToolOutput::Image {
            ref mut metadata, ..
        } = out
            && let Some(map) = metadata.as_object_mut()
        {
            map.insert(
                "render_mode".to_string(),
                Value::String(self.render_mode.as_str().to_string()),
            );
            map.insert(
                "lazy_rendered".to_string(),
                Value::Bool(self.render_mode != RenderMode::Always),
            );
            map.insert(
                "gpu_lazy_initialized".to_string(),
                Value::Bool(just_initialized),
            );
            map.insert(
                "renderer_backend".to_string(),
                Value::String(backend_kind.to_string()),
            );
            if force_render {
                map.insert("force_render".to_string(), Value::Bool(true));
            }
        }
        let _ = reply.send(out);
    }
}
