use super::EditSession;
use serde_json::{Value, json};
use std::{path::PathBuf, sync::mpsc::SyncSender, time::Instant};
use unbound_mcp::{ConsoleLevel, SessionPhase, ToolOutput};
use unbound_runtime::{
    FrameInput,
    checkpoint::{
        CHECKPOINT_FLAG_INCLUDE_SCRIPTABLE_OBJECTS, CHECKPOINT_FLAG_INCLUDE_STATICS,
        CheckpointCompression, CheckpointSummary, InputEventKind, InputLogEvent,
        RestoreFidelityReport,
    },
};

impl EditSession {
    pub(super) fn handle_checkpoint(&mut self, arguments: Value, reply: SyncSender<ToolOutput>) {
        let Some(action) = arguments.get("action").and_then(Value::as_str) else {
            let _ = reply.send(self.error_out(
                "invalid_argument",
                "checkpoint requires string 'action' ('save' | 'restore' | 'list' | 'inspect' | 'delete' | 'replay').",
            ));
            return;
        };

        let out = match action {
            "save" => self.checkpoint_save(&arguments),
            "restore" => self.checkpoint_restore(&arguments),
            "list" => self.checkpoint_list(),
            "inspect" => self.checkpoint_inspect(&arguments),
            "delete" => self.checkpoint_delete(&arguments),
            "replay" => self.checkpoint_replay(&arguments),
            other => self.error_out(
                "invalid_argument",
                &format!(
                    "Invalid checkpoint action '{other}'. Allowed actions: save, restore, list, inspect, delete, replay."
                ),
            ),
        };
        let _ = reply.send(out);
    }

    fn checkpoint_flags_from_args(args: &Value) -> u32 {
        let include_statics = args
            .get("include_statics")
            .or_else(|| args.get("includeStatics"))
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let include_so = args
            .get("include_scriptable_objects")
            .or_else(|| args.get("includeScriptableObjects"))
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let mut flags = 0u32;
        if include_statics {
            flags |= CHECKPOINT_FLAG_INCLUDE_STATICS;
        }
        if include_so {
            flags |= CHECKPOINT_FLAG_INCLUDE_SCRIPTABLE_OBJECTS;
        }
        flags
    }

    fn parse_input_log_json(val: &Value) -> std::result::Result<Vec<InputLogEvent>, String> {
        let arr = val.as_array().ok_or_else(|| {
            "Parameter 'input_log' must be an array of event objects.".to_string()
        })?;
        let mut out = Vec::with_capacity(arr.len());
        for (idx, item) in arr.iter().enumerate() {
            let obj = item
                .as_object()
                .ok_or_else(|| format!("input_log[{idx}] must be an object."))?;
            let frame_offset_raw = obj
                .get("frame")
                .or_else(|| obj.get("frame_offset"))
                .and_then(Value::as_u64)
                .ok_or_else(|| format!("input_log[{idx}] requires integer 'frame' >= 0."))?;
            if frame_offset_raw > 100_000 {
                return Err(format!(
                    "input_log[{idx}] 'frame' {frame_offset_raw} exceeds 100000 limit."
                ));
            }
            let frame_offset = frame_offset_raw as u32;
            let kind_str = obj
                .get("kind")
                .and_then(Value::as_str)
                .ok_or_else(|| format!("input_log[{idx}] requires string 'kind'."))?;
            let kind = match kind_str {
                "key" => {
                    let key = obj
                        .get("key")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| format!("input_log[{idx}] kind='key' requires 'key'."))?
                        .to_string();
                    let down = obj.get("down").and_then(Value::as_bool).unwrap_or(true);
                    if down {
                        InputEventKind::KeyDown { key }
                    } else {
                        InputEventKind::KeyUp { key }
                    }
                }
                "mouse_move" => {
                    let x = obj.get("x").and_then(Value::as_f64).ok_or_else(|| {
                        format!("input_log[{idx}] kind='mouse_move' requires 'x'.")
                    })? as f32;
                    let y = obj.get("y").and_then(Value::as_f64).ok_or_else(|| {
                        format!("input_log[{idx}] kind='mouse_move' requires 'y'.")
                    })? as f32;
                    InputEventKind::MouseMove { x, y }
                }
                "mouse_button" => {
                    let button_raw = obj.get("button").and_then(Value::as_u64).unwrap_or(0);
                    if button_raw > 6 {
                        return Err(format!(
                            "input_log[{idx}] mouse button {button_raw} out of range 0..=6."
                        ));
                    }
                    let button = button_raw as u8;
                    let down = obj.get("down").and_then(Value::as_bool).unwrap_or(true);
                    InputEventKind::MouseButton { button, down }
                }
                "mouse_scroll" => {
                    let dx = obj.get("dx").and_then(Value::as_f64).unwrap_or(0.0) as f32;
                    let dy = obj.get("dy").and_then(Value::as_f64).unwrap_or(0.0) as f32;
                    InputEventKind::MouseScroll { dx, dy }
                }
                "text" => {
                    let text = obj
                        .get("text")
                        .and_then(Value::as_str)
                        .ok_or_else(|| format!("input_log[{idx}] kind='text' requires 'text'."))?
                        .to_string();
                    InputEventKind::Text { text }
                }
                other => {
                    return Err(format!(
                        "input_log[{idx}] unsupported event kind '{other}'."
                    ));
                }
            };
            out.push(InputLogEvent { frame_offset, kind });
        }
        Ok(out)
    }

    fn checkpoint_summary_json(s: &CheckpointSummary, include_input_log: bool) -> Value {
        let ratio = if s.raw_bytes > 0 {
            f64::from(s.compressed_bytes) / f64::from(s.raw_bytes)
        } else {
            1.0
        };
        let mut obj = json!({
            "id": s.id,
            "name": s.name,
            "path": s.path.as_ref().map(|p| p.display().to_string()),
            "created_unix_ms": s.created_unix_ms,
            "codec": s.codec.as_str(),
            "frameCount": s.frame_count,
            "simTime": s.sim_time,
            "sceneCount": s.scene_count,
            "gameObjectCount": s.game_object_count,
            "componentCount": s.component_count,
            "raw_bytes": s.raw_bytes,
            "compressed_bytes": s.compressed_bytes,
            "compressed_kb": f64::from(s.compressed_bytes) / 1024.0,
            "container_bytes": s.container_bytes,
            "compression_ratio": ratio,
            "checksum": format!("{:08x}", s.checksum),
            "breakdown": {
                "tables_bytes": s.tables_bytes,
                "globals_bytes": s.globals_bytes,
                "tier1_bytes": s.tier1_bytes,
                "tier2_bytes": s.tier2_bytes,
            },
            "tier2": {
                "behaviours": s.tier2_behaviour_count,
                "fields": s.tier2_field_count,
                "static_fields": s.tier2_static_field_count,
                "scriptable_objects": s.tier2_scriptable_object_count,
                "skipped_fields": s.skipped_field_count,
                "warnings": s.warning_count,
            },
            "timings_ms": {
                "capture_ms": s.capture_ms,
                "tier1_capture_ms": s.tier1_capture_ms,
                "tier2_capture_ms": s.tier2_capture_ms,
                "compress_ms": s.compress_ms,
            },
            "input_log_count": s.input_log.len(),
        });
        if include_input_log && let Some(map) = obj.as_object_mut() {
            let events: Vec<Value> = s
                .input_log
                .iter()
                .map(|ev| match &ev.kind {
                    InputEventKind::KeyDown { key } => {
                        json!({ "frame": ev.frame_offset, "kind": "key", "key": key, "down": true })
                    }
                    InputEventKind::KeyUp { key } => {
                        json!({ "frame": ev.frame_offset, "kind": "key", "key": key, "down": false })
                    }
                    InputEventKind::KeyPress { key, hold_frames } => {
                        json!({ "frame": ev.frame_offset, "kind": "key_press", "key": key, "hold_frames": hold_frames })
                    }
                    InputEventKind::MouseMove { x, y } => {
                        json!({ "frame": ev.frame_offset, "kind": "mouse_move", "x": x, "y": y })
                    }
                    InputEventKind::MouseButton { button, down } => {
                        json!({ "frame": ev.frame_offset, "kind": "mouse_button", "button": button, "down": down })
                    }
                    InputEventKind::MouseClick {
                        button,
                        x,
                        y,
                        hold_frames,
                    } => {
                        json!({ "frame": ev.frame_offset, "kind": "mouse_click", "button": button, "x": x, "y": y, "hold_frames": hold_frames })
                    }
                    InputEventKind::MouseScroll { dx, dy } => {
                        json!({ "frame": ev.frame_offset, "kind": "mouse_scroll", "dx": dx, "dy": dy })
                    }
                    InputEventKind::Text { text } => {
                        json!({ "frame": ev.frame_offset, "kind": "text", "text": text })
                    }
                })
                .collect();
            map.insert("input_log".to_string(), Value::Array(events));
        }
        obj
    }

    fn restore_report_json(r: &RestoreFidelityReport) -> Value {
        let skipped: Vec<Value> = r
            .skipped_fields
            .iter()
            .map(|g| {
                json!({
                    "reason": g.reason,
                    "type": g.type_name,
                    "sample_field": g.sample_field,
                    "count": g.count,
                })
            })
            .collect();
        let total_tier2_attempted = r
            .tier2_fields_restored
            .saturating_add(r.tier2_static_fields_restored)
            .saturating_add(r.skipped_fields_total);
        let tier2_fidelity_pct = if total_tier2_attempted > 0 {
            100.0
                * f64::from(
                    r.tier2_fields_restored
                        .saturating_add(r.tier2_static_fields_restored),
                )
                / f64::from(total_tier2_attempted)
        } else {
            100.0
        };
        json!({
            "restoredObjects": r.restored_objects,
            "recreatedObjects": r.recreated_objects,
            "destroyedObjects": r.destroyed_objects,
            "tier1ComponentsRestored": r.tier1_components_restored,
            "tier2BehavioursRestored": r.tier2_behaviours_restored,
            "tier2FieldsRestored": r.tier2_fields_restored,
            "tier2StaticFieldsRestored": r.tier2_static_fields_restored,
            "tier2ScriptableObjectsRestored": r.tier2_scriptable_objects_restored,
            "skippedFieldsTotal": r.skipped_fields_total,
            "tier2FidelityPct": tier2_fidelity_pct,
            "skippedFields": skipped,
            "warnings": r.warnings,
            "restoredFrameCount": r.restored_frame_count,
            "restoredSimTime": r.restored_sim_time,
        })
    }

    fn checkpoint_save(&mut self, args: &Value) -> ToolOutput {
        let phase = self.mcp.shared().phase();
        if !matches!(phase, SessionPhase::Play | SessionPhase::Paused) {
            return self.error_out(
                "invalid_phase",
                "checkpoint action 'save' requires Play mode (Play or Paused).",
            );
        }
        let codec = match args.get("compression").and_then(Value::as_str) {
            Some(raw) => match CheckpointCompression::parse(raw) {
                Ok(c) => c,
                Err(e) => return self.error_out("invalid_argument", &e.to_string()),
            },
            None => CheckpointCompression::Deflate,
        };
        let input_log = match args.get("input_log").or_else(|| args.get("inputLog")) {
            Some(val) if !val.is_null() => match Self::parse_input_log_json(val) {
                Ok(log) => log,
                Err(msg) => return self.error_out("invalid_argument", &msg),
            },
            _ => Vec::new(),
        };
        let flags = Self::checkpoint_flags_from_args(args);
        let persist = args.get("persist").and_then(Value::as_bool).unwrap_or(true);
        let id = args.get("id").and_then(Value::as_str);
        let name = args.get("name").and_then(Value::as_str);
        let custom_path = args.get("path").and_then(Value::as_str).map(PathBuf::from);

        let started = Instant::now();
        let ffi = match self.game.editor_gui_ffi() {
            Ok(ffi) => ffi,
            Err(err) => {
                return self
                    .error_out("ffi_unavailable", &format!("Checkpoint FFI error: {err:#}"));
            }
        };
        let (raw_ubck, metrics) = match ffi.capture_playmode_checkpoint(flags) {
            Ok(res) => res,
            Err(err) => {
                return self.error_out(
                    "checkpoint_capture_failed",
                    &format!("Checkpoint capture failed: {err:#}"),
                );
            }
        };

        let summary = match self.checkpoints.save(
            id,
            name,
            &raw_ubck,
            metrics,
            flags,
            codec,
            input_log,
            persist,
            custom_path.as_deref(),
        ) {
            Ok(s) => s,
            Err(err) => {
                return self.error_out(
                    "checkpoint_save_failed",
                    &format!("Checkpoint save failed: {err:#}"),
                );
            }
        };
        let total_save_ms = started.elapsed().as_secs_f64() * 1000.0;

        let mut payload = Self::checkpoint_summary_json(&summary, false);
        if let Some(map) = payload.as_object_mut() {
            map.insert("ok".to_string(), Value::Bool(true));
            if let Some(timings) = map.get_mut("timings_ms").and_then(Value::as_object_mut) {
                timings.insert("total_save_ms".to_string(), json!(total_save_ms));
            }
        }
        ToolOutput::Json(payload)
    }

    fn execute_checkpoint_restore(
        &mut self,
        args: &Value,
    ) -> std::result::Result<(CheckpointSummary, RestoreFidelityReport), ToolOutput> {
        let phase = self.mcp.shared().phase();
        if !matches!(phase, SessionPhase::Play | SessionPhase::Paused) {
            return Err(self.error_out(
                "invalid_phase",
                "checkpoint restore requires Play mode (Play or Paused).",
            ));
        }
        let id = args.get("id").and_then(Value::as_str);
        let path = args.get("path").and_then(Value::as_str).map(PathBuf::from);
        let flags = Self::checkpoint_flags_from_args(args);

        let started = Instant::now();
        let (summary, raw_ubck, decompress_ms) = self
            .checkpoints
            .load_for_restore(id, path.as_deref())
            .map_err(|e| self.error_out("checkpoint_not_found", &format!("{e:#}")))?;

        self.game.reset_scripted_input();

        let ffi = self.game.editor_gui_ffi().map_err(|e| {
            self.error_out("ffi_unavailable", &format!("Checkpoint FFI error: {e:#}"))
        })?;
        let mut report = ffi
            .restore_playmode_checkpoint(&raw_ubck, flags, decompress_ms)
            .map_err(|e| {
                self.error_out(
                    "checkpoint_restore_failed",
                    &format!("Checkpoint restore failed: {e:#}"),
                )
            })?;
        report.total_restore_ms = started.elapsed().as_secs_f64() * 1000.0;

        self.sync_status_from_managed();
        if let Some(bridge) = self.gui_bridge.as_ref() {
            bridge.bump_mutation_revision();
            bridge.set_hierarchy_revision(unbound_runtime::hierarchy_revision());
            bridge.set_has_custom_windows(unbound_runtime::has_custom_editor_windows());
        }
        Ok((summary, report))
    }

    fn checkpoint_restore(&mut self, args: &Value) -> ToolOutput {
        let (summary, mut report) = match self.execute_checkpoint_restore(args) {
            Ok(pair) => pair,
            Err(err_out) => return err_out,
        };

        let step_after = args
            .get("step_after_restore")
            .or_else(|| args.get("stepAfterRestore"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if step_after {
            let phase = self.mcp.shared().phase();
            if phase == SessionPhase::Play {
                if let ToolOutput::Error {
                    code,
                    message,
                    stack_trace,
                    phase,
                    details,
                } = self.exec_managed_tool("play_pause", &json!({}))
                {
                    return ToolOutput::Error {
                        code,
                        message,
                        stack_trace,
                        phase,
                        details,
                    };
                }
                self.set_phase(SessionPhase::Paused);
            }
            let step_flags = self.current_skip_render_flags() | FrameInput::EDITOR_FLAG_FORCE_STEP;
            let frame_start = Instant::now();
            if !self
                .game
                .step_headless_frame_with_flags(self.width, self.height, step_flags)
            {
                self.should_quit = true;
            }
            report.first_resumed_frame_ms = Some(frame_start.elapsed().as_secs_f64() * 1000.0);
            self.sync_status_from_managed();
        }

        ToolOutput::Json(json!({
            "ok": true,
            "id": summary.id,
            "name": summary.name,
            "path": summary.path.as_ref().map(|p| p.display().to_string()),
            "snapshot": {
                "codec": summary.codec.as_str(),
                "raw_bytes": summary.raw_bytes,
                "compressed_bytes": summary.compressed_bytes,
                "compressed_kb": f64::from(summary.compressed_bytes) / 1024.0,
                "frameCount": summary.frame_count,
                "simTime": summary.sim_time,
            },
            "fidelity": Self::restore_report_json(&report),
            "timings_ms": {
                "decompress_ms": report.decompress_ms,
                "deserialize_ms": report.deserialize_ms,
                "tier1_restore_ms": report.tier1_restore_ms,
                "tier2_restore_ms": report.tier2_restore_ms,
                "total_managed_restore_ms": report.total_managed_restore_ms,
                "total_restore_ms": report.total_restore_ms,
                "first_resumed_frame_ms": report.first_resumed_frame_ms,
            },
        }))
    }

    fn checkpoint_list(&self) -> ToolOutput {
        let items: Vec<Value> = self
            .checkpoints
            .list()
            .iter()
            .map(|s| Self::checkpoint_summary_json(s, false))
            .collect();
        ToolOutput::Json(json!({
            "ok": true,
            "count": items.len(),
            "directory": self.checkpoints.dir().display().to_string(),
            "checkpoints": items,
        }))
    }

    fn checkpoint_inspect(&self, args: &Value) -> ToolOutput {
        let id = args.get("id").and_then(Value::as_str);
        let path = args.get("path").and_then(Value::as_str).map(PathBuf::from);
        match self.checkpoints.inspect(id, path.as_deref()) {
            Ok(summary) => {
                let mut payload = Self::checkpoint_summary_json(&summary, true);
                if let Some(map) = payload.as_object_mut() {
                    map.insert("ok".to_string(), Value::Bool(true));
                }
                ToolOutput::Json(payload)
            }
            Err(err) => self.error_out("checkpoint_not_found", &format!("{err:#}")),
        }
    }

    fn checkpoint_delete(&mut self, args: &Value) -> ToolOutput {
        let id = args.get("id").and_then(Value::as_str);
        let path = args.get("path").and_then(Value::as_str).map(PathBuf::from);
        if let Some(id_str) = id {
            match self.checkpoints.delete(id_str) {
                Ok(deleted) => ToolOutput::Json(json!({
                    "ok": true,
                    "id": id_str,
                    "deleted": deleted,
                })),
                Err(err) => self.error_out("checkpoint_delete_failed", &format!("{err:#}")),
            }
        } else if let Some(p) = path {
            let evicted = self.checkpoints.evict_path(&p);
            let removed_file = if p.exists() {
                if let Err(err) = std::fs::remove_file(&p) {
                    return self.error_out(
                        "checkpoint_delete_failed",
                        &format!("failed to delete {}: {err}", p.display()),
                    );
                }
                true
            } else {
                false
            };
            ToolOutput::Json(json!({
                "ok": true,
                "path": p.display().to_string(),
                "deleted": evicted || removed_file,
            }))
        } else {
            self.error_out(
                "invalid_argument",
                "checkpoint action 'delete' requires string 'id' or 'path'.",
            )
        }
    }

    fn checkpoint_replay(&mut self, args: &Value) -> ToolOutput {
        let phase = self.mcp.shared().phase();
        if !matches!(phase, SessionPhase::Play | SessionPhase::Paused) {
            return self.error_out(
                "invalid_phase",
                "checkpoint action 'replay' requires Play mode (Play or Paused).",
            );
        }
        if let Err(err_out) = self.apply_optional_sim_config(args) {
            return err_out;
        }

        let explicit_log = match args.get("input_log").or_else(|| args.get("inputLog")) {
            Some(val) if !val.is_null() => match Self::parse_input_log_json(val) {
                Ok(log) => Some(log),
                Err(msg) => return self.error_out("invalid_argument", &msg),
            },
            _ => None,
        };

        let (summary, mut report) = match self.execute_checkpoint_restore(args) {
            Ok(pair) => pair,
            Err(err_out) => return err_out,
        };

        let events = explicit_log.unwrap_or_else(|| summary.input_log.clone());
        let max_event_frame = events.iter().map(|e| e.frame_offset).max();

        let frames: u32 = if let Some(f_val) = args.get("frames") {
            let Some(n) = f_val.as_u64() else {
                return self.error_out(
                    "invalid_argument",
                    "Parameter 'frames' must be an integer between 0 and 100000.",
                );
            };
            if n > 100_000 {
                return self.error_out(
                    "invalid_argument",
                    "Parameter 'frames' must be between 0 and 100000.",
                );
            }
            n as u32
        } else if let Some(s_val) = args.get("seconds") {
            let Some(secs) = s_val.as_f64() else {
                return self.error_out(
                    "invalid_argument",
                    "Parameter 'seconds' must be a positive finite number.",
                );
            };
            if !(secs.is_finite() && secs > 0.0) {
                return self.error_out(
                    "invalid_argument",
                    "Parameter 'seconds' must be a positive finite number.",
                );
            }
            let fps = self.game.fixed_fps().unwrap_or(60.0);
            let computed = (secs * fps).ceil();
            if !(computed.is_finite() && computed >= 1.0 && computed <= 100_000.0) {
                return self.error_out(
                    "invalid_argument",
                    "Requested 'seconds' exceeds the 100000-frame replay limit.",
                );
            }
            computed as u32
        } else {
            let computed = max_event_frame.map_or(0, |m| m.saturating_add(1));
            if computed > 100_000 {
                return self.error_out(
                    "invalid_argument",
                    "Derived replay frame count from input_log exceeds the 100000-frame limit.",
                );
            }
            computed
        };

        // Pause Play mode if currently free-running so deterministic replay does not
        // free-run extra frames between commands.
        if self.mcp.shared().phase() == SessionPhase::Play {
            if let ToolOutput::Error {
                code,
                message,
                stack_trace,
                phase,
                details,
            } = self.exec_managed_tool("play_pause", &json!({}))
            {
                return ToolOutput::Error {
                    code,
                    message,
                    stack_trace,
                    phase,
                    details,
                };
            }
            self.set_phase(SessionPhase::Paused);
        }

        // Schedule all input_log events relative to the current restored frame.
        // If any event fails validation (e.g. unknown key name), clear the scripted input queue so
        // partial events do not leak into subsequent steps.
        for ev in &events {
            match &ev.kind {
                InputEventKind::KeyDown { key } => {
                    if let Err(e) = self.game.inject_key(ev.frame_offset, key, true) {
                        self.game.reset_scripted_input();
                        return self.error_out("invalid_argument", &e.to_string());
                    }
                }
                InputEventKind::KeyUp { key } => {
                    if let Err(e) = self.game.inject_key(ev.frame_offset, key, false) {
                        self.game.reset_scripted_input();
                        return self.error_out("invalid_argument", &e.to_string());
                    }
                }
                InputEventKind::KeyPress { key, hold_frames } => {
                    if let Err(e) = self.game.inject_key(ev.frame_offset, key, true) {
                        self.game.reset_scripted_input();
                        return self.error_out("invalid_argument", &e.to_string());
                    }
                    if let Err(e) = self.game.inject_key(
                        ev.frame_offset.saturating_add((*hold_frames).max(1)),
                        key,
                        false,
                    ) {
                        self.game.reset_scripted_input();
                        return self.error_out("invalid_argument", &e.to_string());
                    }
                }
                InputEventKind::MouseMove { x, y } => {
                    self.game.inject_mouse_move(ev.frame_offset, *x, *y);
                }
                InputEventKind::MouseButton { button, down } => {
                    self.game
                        .inject_mouse_button(ev.frame_offset, *button, *down);
                }
                InputEventKind::MouseClick {
                    button,
                    x,
                    y,
                    hold_frames,
                } => {
                    self.game.inject_mouse_move(ev.frame_offset, *x, *y);
                    self.game
                        .inject_mouse_button(ev.frame_offset, *button, true);
                    self.game.inject_mouse_button(
                        ev.frame_offset.saturating_add((*hold_frames).max(1)),
                        *button,
                        false,
                    );
                }
                InputEventKind::MouseScroll { dx, dy } => {
                    self.game.inject_mouse_scroll(ev.frame_offset, *dx, *dy);
                }
                InputEventKind::Text { text } => {
                    self.game.inject_text(ev.frame_offset, text);
                }
            }
        }

        let started = Instant::now();
        let console_seq_before = self.mcp.shared().latest_console_seq();
        let gpu_frames_before = self.game.gpu_submitted_frames();
        let step_flags = self.current_skip_render_flags() | FrameInput::EDITOR_FLAG_FORCE_STEP;

        let mut frames_stepped: u32 = 0;
        let mut exited_play_mode = false;
        let mut first_frame_ms: Option<f64> = None;
        for i in 0..frames {
            let f_start = if i == 0 { Some(Instant::now()) } else { None };
            if !self
                .game
                .step_headless_frame_with_flags(self.width, self.height, step_flags)
            {
                self.should_quit = true;
                break;
            }
            if let Some(fs) = f_start {
                first_frame_ms = Some(fs.elapsed().as_secs_f64() * 1000.0);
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
        report.first_resumed_frame_ms = first_frame_ms;

        let replay_ms = started.elapsed().as_secs_f64() * 1000.0;
        let dt = self.game.fixed_delta().unwrap_or(1.0 / 60.0);
        let simulated_seconds = f64::from(frames_stepped) * dt;
        let effective_fps = if replay_ms > 0.0 && frames_stepped > 0 {
            f64::from(frames_stepped) / (replay_ms / 1000.0)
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

        ToolOutput::Json(json!({
            "ok": true,
            "id": summary.id,
            "name": summary.name,
            "fidelity": Self::restore_report_json(&report),
            "timings_ms": {
                "decompress_ms": report.decompress_ms,
                "deserialize_ms": report.deserialize_ms,
                "tier1_restore_ms": report.tier1_restore_ms,
                "tier2_restore_ms": report.tier2_restore_ms,
                "total_managed_restore_ms": report.total_managed_restore_ms,
                "total_restore_ms": report.total_restore_ms,
                "first_resumed_frame_ms": first_frame_ms,
                "replay_ms": replay_ms,
            },
            "replay": {
                "events_replayed": events.len(),
                "frames_stepped": frames_stepped,
                "simulated_seconds": simulated_seconds,
                "replay_ms": replay_ms,
                "effective_fps": effective_fps,
                "render_mode": self.render_mode.as_str(),
                "gpu_frames_rendered": gpu_frames_rendered,
                "exitedPlayMode": exited_play_mode,
                "new_error_count": new_errors.len(),
                "new_errors": new_errors,
            },
        }))
    }
}
