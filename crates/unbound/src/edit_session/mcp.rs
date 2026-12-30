use super::{
    EditSession, PendingOp,
    gui_encode::{encode_transform_set_op, parse_mcp_transform_set},
};
use anyhow::Result;
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use unbound_editor_ui::EditorBridge;
use unbound_mcp::{
    CommandReply, CompileDiagnostic, CompileState, ConsoleLevel, McpCommand, SessionPhase,
    ToolOutput,
};
use unbound_runtime::editor_gui_ffi::NativeOpResponse;

impl EditSession {
    pub(super) fn handle_command(&mut self, cmd: McpCommand) {
        let McpCommand {
            tool,
            arguments,
            reply,
            ..
        } = cmd;

        match tool.as_str() {
            "wait_frames" => {
                let frames = arguments
                    .get("frames")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(1)
                    .clamp(1, 10_000) as u32;
                self.pending = Some(PendingOp::WaitFrames {
                    remaining: frames,
                    started_frame: self.game.frame_count(),
                    reply,
                });
            }
            "wait_for" => self.start_wait_for(arguments, reply),
            "input_mouse" => self.handle_input_mouse(arguments, reply),
            "input_key" => self.handle_input_key(arguments, reply),
            "input_text" => self.handle_input_text(arguments, reply),
            "scripts_compile" => {
                let reload = arguments
                    .get("reload")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true);
                let force = arguments
                    .get("force")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let out = self.run_compile_and_reload(reload, force);
                let _ = reply.send(out);
            }
            "script_create" => {
                let out = self.handle_script_create(&arguments);
                self.sync_status_from_managed();
                self.apply_post_tool_revisions(&tool, &out);
                let _ = reply.send(out);
            }
            "transform_set" => {
                let out = self.handle_transform_set(&arguments);
                self.sync_status_from_managed();
                self.apply_post_tool_revisions(&tool, &out);
                let _ = reply.send(out);
            }
            "asset_references_find" => {
                let out = self.handle_asset_references_find(&arguments);
                let _ = reply.send(out);
            }
            "tests_run" => self.spawn_tests_run(arguments, reply),
            "build" => self.spawn_build_command(arguments, reply),
            "play_enter" => self.handle_play_enter(arguments, reply),
            "play_stop" => {
                self.set_phase(SessionPhase::ExitingPlay);
                let out = self.exec_managed_tool(&tool, &arguments);
                self.sync_status_from_managed();
                if let Some(bridge) = self.gui_bridge.as_ref() {
                    bridge.bump_mutation_revision();
                }
                let _ = reply.send(out);
            }
            "play_step" => self.handle_play_step(arguments, reply),
            "playmode" => self.handle_playmode_control(arguments, reply),
            "checkpoint" => self.handle_checkpoint(arguments, reply),
            "screenshot" => self.handle_screenshot(arguments, reply),
            "session_close" => {
                let out = self.exec_managed_tool("session_close", &arguments);
                let closed = matches!(
                    &out,
                    ToolOutput::Json(v) if v.get("closed").and_then(|c| c.as_bool()) == Some(true)
                );
                if closed {
                    self.set_phase(SessionPhase::ShuttingDown);
                    if let Some(renderer) = self.headless_renderer.as_mut() {
                        renderer.flush_caches();
                    }
                    self.should_quit = true;
                }
                let _ = reply.send(out);
            }
            _ => {
                let out = self.exec_managed_tool(&tool, &arguments);
                let is_scene_mutation =
                    is_structural_mcp_mutation(&tool) || is_inspector_only_mcp_mutation(&tool);
                let is_status_sync_only =
                    matches!(
                        tool.as_str(),
                        "editor_camera_set"
                            | "editor_camera_focus"
                            | "editor_tool_set"
                            | "undo_begin_group"
                            | "undo_end_group"
                    ) || (matches!(
                        self.mcp.shared().phase(),
                        SessionPhase::Play | SessionPhase::Paused
                    ) && matches!(tool.as_str(), "scene_find" | "scene_hierarchy"));

                if is_scene_mutation || is_status_sync_only {
                    self.sync_status_from_managed();
                }
                self.apply_post_tool_revisions(&tool, &out);
                let _ = reply.send(out);
            }
        }
    }

    fn handle_transform_set(&self, arguments: &Value) -> ToolOutput {
        let op = match parse_mcp_transform_set(arguments) {
            Ok(op) => op,
            Err((code, msg)) => return self.error_out(code, &msg),
        };
        let (opcode, payload) = encode_transform_set_op(&op);
        let ffi = match self.game.editor_gui_ffi() {
            Ok(ffi) => ffi,
            Err(err) => return self.error_out("managed_bridge_error", &format!("{err:#}")),
        };
        match ffi.execute_op(opcode, &payload) {
            Ok(NativeOpResponse::Ok(val)) => ToolOutput::Json(val),
            Ok(NativeOpResponse::Err { code, message }) => self.error_out(&code, &message),
            Err(err) => self.error_out("managed_bridge_error", &format!("{err:#}")),
        }
    }

    fn apply_post_tool_revisions(&self, tool: &str, out: &ToolOutput) {
        if let Some(bridge) = self.gui_bridge.as_ref() {
            let succeeded = !matches!(out, ToolOutput::Error { .. });
            apply_mcp_tool_gui_revisions(bridge, tool, succeeded);
        }
    }

    fn start_wait_for(&mut self, args: Value, reply: CommandReply) {
        let Some(kind) = args
            .get("kind")
            .and_then(|v| v.as_str())
            .map(|s| s.to_ascii_lowercase())
        else {
            let _ = reply.send(ToolOutput::Error {
                code: "invalid_argument".into(),
                message: "wait_for requires string parameter 'kind' ('object_exists' | 'object_missing' | 'property' | 'console_log').".into(),
                stack_trace: None,
                phase: self.mcp.shared().phase().as_str().into(),
                details: None,
            });
            return;
        };

        let timeout_ms = args
            .get("timeoutMs")
            .and_then(|v| v.as_u64())
            .unwrap_or(5_000)
            .clamp(10, 120_000);
        let max_frames = args
            .get("maxFrames")
            .and_then(|v| v.as_u64())
            .unwrap_or(600)
            .clamp(1, 60_000) as u32;
        let include_existing_logs = args
            .get("includeExisting")
            .and_then(|v| v.as_bool())
            .unwrap_or(true);
        let after_console_seq = if include_existing_logs {
            0
        } else {
            self.mcp.shared().latest_console_seq()
        };

        match self.evaluate_wait_for(&kind, &args, after_console_seq) {
            Ok(Some(match_val)) => {
                self.sync_status_from_managed();
                let _ = reply.send(ToolOutput::Json(json!({
                    "matched": true,
                    "kind": kind,
                    "framesWaited": 0,
                    "match": match_val,
                })));
            }
            Ok(None) => {
                self.pending = Some(PendingOp::WaitFor {
                    kind,
                    args,
                    after_console_seq,
                    deadline: Instant::now() + Duration::from_millis(timeout_ms),
                    max_frames,
                    frames_waited: 0,
                    reply,
                });
            }
            Err(err_output) => {
                let _ = reply.send(err_output);
            }
        }
    }

    pub(super) fn evaluate_wait_for(
        &self,
        kind: &str,
        args: &Value,
        after_console_seq: u64,
    ) -> std::result::Result<Option<Value>, ToolOutput> {
        if kind == "console_log" {
            let pattern = args
                .get("pattern")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty());
            let use_regex = args.get("regex").and_then(|v| v.as_bool()).unwrap_or(false);
            let levels: Option<Vec<ConsoleLevel>> =
                args.get("levels").and_then(|v| v.as_array()).map(|arr| {
                    arr.iter()
                        .filter_map(|item| item.as_str().and_then(ConsoleLevel::parse))
                        .collect()
                });
            match self.mcp.shared().matches_console_since(
                after_console_seq,
                levels.as_deref(),
                pattern,
                use_regex,
            ) {
                Ok(Some(entry)) => Ok(Some(serde_json::to_value(entry).unwrap_or(Value::Null))),
                Ok(None) => Ok(None),
                Err(msg) => Err(ToolOutput::Error {
                    code: "invalid_argument".into(),
                    message: msg,
                    stack_trace: None,
                    phase: self.mcp.shared().phase().as_str().into(),
                    details: None,
                }),
            }
        } else {
            let out = self.exec_managed_tool("_wait_for_probe", args);
            match out {
                ToolOutput::Json(val) => {
                    if val.get("satisfied").and_then(|v| v.as_bool()) == Some(true) {
                        Ok(Some(val))
                    } else {
                        Ok(None)
                    }
                }
                ToolOutput::Error { .. } => Err(out),
                _ => Ok(None),
            }
        }
    }

    fn handle_input_mouse(&mut self, args: Value, reply: CommandReply) {
        let Some(action) = args
            .get("action")
            .and_then(|v| v.as_str())
            .map(|s| s.to_ascii_lowercase())
        else {
            let _ = reply.send(self.error_out(
                "invalid_argument",
                "input_mouse requires 'action' ('move' | 'down' | 'up' | 'click' | 'drag' | 'scroll').",
            ));
            return;
        };
        let button = args.get("button").and_then(|v| v.as_u64()).unwrap_or(0) as u8;
        let x = args.get("x").and_then(|v| v.as_f64()).map(|v| v as f32);
        let y = args.get("y").and_then(|v| v.as_f64()).map(|v| v as f32);

        let frames_to_run = match action.as_str() {
            "move" => {
                let (Some(mx), Some(my)) = (x, y) else {
                    let _ =
                        reply.send(self.error_out(
                            "invalid_argument",
                            "input_mouse move requires 'x' and 'y'.",
                        ));
                    return;
                };
                self.game.inject_mouse_move(0, mx, my);
                1
            }
            "down" => {
                if let (Some(mx), Some(my)) = (x, y) {
                    self.game.inject_mouse_move(0, mx, my);
                }
                self.game.inject_mouse_button(0, button, true);
                1
            }
            "up" => {
                if let (Some(mx), Some(my)) = (x, y) {
                    self.game.inject_mouse_move(0, mx, my);
                }
                self.game.inject_mouse_button(0, button, false);
                1
            }
            "click" => {
                if let (Some(mx), Some(my)) = (x, y) {
                    self.game.inject_mouse_move(0, mx, my);
                }
                self.game.inject_mouse_button(0, button, true);
                self.game.inject_mouse_button(1, button, false);
                2
            }
            "drag" => {
                let (Some(sx), Some(sy)) = (x, y) else {
                    let _ = reply.send(self.error_out(
                        "invalid_argument",
                        "input_mouse drag requires start 'x' and 'y'.",
                    ));
                    return;
                };
                let (Some(ex), Some(ey)) = (
                    args.get("toX").and_then(|v| v.as_f64()).map(|v| v as f32),
                    args.get("toY").and_then(|v| v.as_f64()).map(|v| v as f32),
                ) else {
                    let _ = reply.send(self.error_out(
                        "invalid_argument",
                        "input_mouse drag requires 'toX' and 'toY'.",
                    ));
                    return;
                };
                let steps = args
                    .get("steps")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(5)
                    .clamp(1, 120) as u32;
                self.game.inject_mouse_move(0, sx, sy);
                self.game.inject_mouse_button(0, button, true);
                for s in 1..=steps {
                    let t = s as f32 / steps as f32;
                    let ix = sx + (ex - sx) * t;
                    let iy = sy + (ey - sy) * t;
                    self.game.inject_mouse_move(s, ix, iy);
                }
                self.game.inject_mouse_button(steps + 1, button, false);
                steps + 2
            }
            "scroll" => {
                let dx = args.get("deltaX").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
                let dy = args.get("deltaY").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
                if let (Some(mx), Some(my)) = (x, y) {
                    self.game.inject_mouse_move(0, mx, my);
                }
                self.game.inject_mouse_scroll(0, dx, dy);
                1
            }
            other => {
                let _ = reply.send(self.error_out(
                    "invalid_argument",
                    &format!("Unknown input_mouse action '{other}'."),
                ));
                return;
            }
        };

        self.pending = Some(PendingOp::InputFrames {
            remaining: frames_to_run,
            summary: json!({
                "ok": true,
                "action": action,
                "frames": frames_to_run,
            }),
            reply,
        });
    }

    fn handle_input_key(&mut self, args: Value, reply: CommandReply) {
        let Some(action) = args
            .get("action")
            .and_then(|v| v.as_str())
            .map(|s| s.to_ascii_lowercase())
        else {
            let _ = reply.send(self.error_out(
                "invalid_argument",
                "input_key requires 'action' ('down' | 'up' | 'press').",
            ));
            return;
        };
        let Some(key) = args.get("key").and_then(|v| v.as_str()) else {
            let _ =
                reply.send(self.error_out("invalid_argument", "input_key requires 'key' name."));
            return;
        };
        let hold_frames = args
            .get("holdFrames")
            .and_then(|v| v.as_u64())
            .unwrap_or(1)
            .clamp(1, 120) as u32;

        let frames_to_run = match action.as_str() {
            "down" => {
                if let Err(e) = self.game.inject_key(0, key, true) {
                    let _ = reply.send(self.error_out("invalid_argument", &e.to_string()));
                    return;
                }
                1
            }
            "up" => {
                if let Err(e) = self.game.inject_key(0, key, false) {
                    let _ = reply.send(self.error_out("invalid_argument", &e.to_string()));
                    return;
                }
                1
            }
            "press" => {
                if let Err(e) = self.game.inject_key(0, key, true) {
                    let _ = reply.send(self.error_out("invalid_argument", &e.to_string()));
                    return;
                }
                if let Err(e) = self.game.inject_key(hold_frames, key, false) {
                    let _ = reply.send(self.error_out("invalid_argument", &e.to_string()));
                    return;
                }
                hold_frames + 1
            }
            other => {
                let _ = reply.send(self.error_out(
                    "invalid_argument",
                    &format!("Unknown input_key action '{other}'."),
                ));
                return;
            }
        };

        self.pending = Some(PendingOp::InputFrames {
            remaining: frames_to_run,
            summary: json!({
                "ok": true,
                "action": action,
                "key": key,
                "frames": frames_to_run,
            }),
            reply,
        });
    }

    fn handle_input_text(&mut self, args: Value, reply: CommandReply) {
        let Some(text) = args.get("text").and_then(|v| v.as_str()) else {
            let _ = reply
                .send(self.error_out("invalid_argument", "input_text requires string 'text'."));
            return;
        };
        self.game.inject_text(0, text);
        self.pending = Some(PendingOp::InputFrames {
            remaining: 1,
            summary: json!({
                "ok": true,
                "text": text,
                "frames": 1,
            }),
            reply,
        });
    }

    pub(super) fn run_compile_and_reload(&mut self, reload: bool, force: bool) -> ToolOutput {
        let prev_phase = self.mcp.shared().phase();
        self.set_phase(SessionPhase::Compiling);
        self.mcp.shared().update_snapshot(|snap| {
            snap.compile.status = "compiling".into();
        });

        // Ingest already-settled watcher events and script compile/reload requests BEFORE
        // starting compilation, and capture a generation snapshot. On completion we acknowledge
        // ONLY up to this snapshot — never discarding edits or requests that arrive mid-compile.
        self.game
            .ingest_pending_changes(self.watch, &mut self.pending_changes);
        let compile_snapshot = self.pending_changes.snapshot();
        let effective_force = resolve_compile_force(&self.pending_changes, reload, force);

        let result = self.game.edit_compile_and_reload(reload, effective_force);
        match result {
            Ok(val) => {
                let error_count =
                    val.get("errorCount").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                let reloaded = val
                    .get("reloaded")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let reload_deferred_playmode = val.get("status").and_then(|v| v.as_str())
                    == Some("compiled-reload-deferred-playmode");
                let ack_reload = reload && (reloaded || error_count > 0);
                ack_compile_completion(
                    &mut self.pending_changes,
                    compile_snapshot,
                    ack_reload,
                    reload_deferred_playmode,
                );
                let warning_count = val
                    .get("warningCount")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0) as usize;
                let duration_ms = val.get("durationMs").and_then(|v| v.as_u64()).unwrap_or(0);
                let diagnostics: Vec<CompileDiagnostic> = val
                    .get("diagnostics")
                    .and_then(|v| serde_json::from_value(v.clone()).ok())
                    .unwrap_or_default();

                self.mcp.shared().update_snapshot(|snap| {
                    snap.compile = CompileState {
                        status: if error_count > 0 {
                            "failed".into()
                        } else {
                            "succeeded".into()
                        },
                        error_count,
                        warning_count,
                        diagnostics,
                        last_duration_ms: duration_ms,
                    };
                });
                self.sync_status_from_managed();
                if self.mcp.shared().phase().is_busy() {
                    self.set_phase(prev_phase);
                }
                ToolOutput::Json(val)
            }
            Err(e) => {
                ack_compile_completion(&mut self.pending_changes, compile_snapshot, reload, false);
                self.mcp.shared().update_snapshot(|snap| {
                    snap.compile.status = "failed".into();
                });
                self.sync_status_from_managed();
                if self.mcp.shared().phase().is_busy() {
                    self.set_phase(prev_phase);
                }
                self.error_out("compile_failed", &format!("{e:#}"))
            }
        }
    }

    pub(super) fn exec_managed_raw(&self, tool: &str, arguments: Value) -> Result<Vec<u8>> {
        let payload = serde_json::to_vec(&json!({
            "tool": tool,
            "arguments": arguments,
        }))?;
        self.game.call_managed_raw("mcp-exec", &payload)
    }

    pub(super) fn exec_managed_tool(&self, tool: &str, arguments: &Value) -> ToolOutput {
        let payload = match serde_json::to_vec(&json!({
            "tool": tool,
            "arguments": arguments,
        })) {
            Ok(p) => p,
            Err(e) => return self.error_out("serialization_error", &e.to_string()),
        };

        let raw = match self.game.call_managed_raw("mcp-exec", &payload) {
            Ok(bytes) => bytes,
            Err(e) => return self.error_out("managed_bridge_error", &format!("{e:#}")),
        };

        let parsed: Value = match serde_json::from_slice(&raw) {
            Ok(v) => v,
            Err(e) => {
                return self.error_out(
                    "invalid_managed_response",
                    &format!("Managed bridge returned invalid JSON: {e}"),
                );
            }
        };

        if parsed.get("ok").and_then(|v| v.as_bool()) == Some(true) {
            if let Some(b64) = parsed.get("imageBase64").and_then(|v| v.as_str()) {
                let mime = parsed
                    .get("mimeType")
                    .and_then(|v| v.as_str())
                    .unwrap_or("image/png")
                    .to_string();
                let metadata = parsed.get("metadata").cloned().unwrap_or_else(|| json!({}));
                return ToolOutput::Image {
                    mime_type: mime,
                    data_base64: b64.to_string(),
                    metadata,
                };
            }
            return ToolOutput::Json(parsed.get("result").cloned().unwrap_or_else(|| json!({})));
        }

        let err = parsed.get("error");
        let code = err
            .and_then(|e| e.get("code"))
            .and_then(|v| v.as_str())
            .unwrap_or("error")
            .to_string();
        let message = err
            .and_then(|e| e.get("message"))
            .and_then(|v| v.as_str())
            .unwrap_or("Unknown managed error")
            .to_string();
        let stack_trace = err
            .and_then(|e| e.get("stackTrace"))
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        let details = err.and_then(|e| e.get("details")).cloned();
        let phase = err
            .and_then(|e| e.get("phase"))
            .and_then(|v| v.as_str())
            .unwrap_or_else(|| self.mcp.shared().phase().as_str())
            .to_string();
        ToolOutput::Error {
            code,
            message,
            stack_trace,
            phase,
            details,
        }
    }

    pub(super) fn error_out(&self, code: &str, message: &str) -> ToolOutput {
        ToolOutput::Error {
            code: code.into(),
            message: message.into(),
            stack_trace: None,
            phase: self.mcp.shared().phase().as_str().into(),
            details: None,
        }
    }
}

/// Resolves whether compilation/reload must force a domain reload even when `force` was `false`.
///
/// When a script previously requested `EditorUtility.RequestScriptReload()` or
/// `CompilationPipeline.RequestScriptCompilation()` and the caller asks for `reload = true`,
/// forcing prevents an `"unchanged"` no-op from skipping or discarding the pending reload.
pub(super) fn resolve_compile_force(
    pending_changes: &unbound_runtime::watch::PendingChangeAccumulator,
    reload: bool,
    force: bool,
) -> bool {
    force
        || (reload
            && (pending_changes.has_pending_reload_request()
                || pending_changes.has_pending_compile_request()))
}

/// Acknowledges only up to the pre-compile generation snapshot `compile_snapshot`.
/// If domain reload was deferred because the session was in Play mode, records a pending reload
/// request so exiting Play mode immediately triggers the deferred reload without another write.
pub(super) fn ack_compile_completion(
    pending_changes: &mut unbound_runtime::watch::PendingChangeAccumulator,
    compile_snapshot: unbound_runtime::watch::ChangeGenerations,
    reload: bool,
    reload_deferred_playmode: bool,
) {
    if reload_deferred_playmode {
        pending_changes.ack_compile(compile_snapshot, false);
        pending_changes.record_requests(false, true);
    } else {
        pending_changes.ack_compile(compile_snapshot, reload);
    }
}

fn is_inspector_only_mcp_mutation(tool: &str) -> bool {
    matches!(
        tool,
        "transform_set"
            | "rect_transform_set"
            | "property_set"
            | "material_set"
            | "light_configure"
            | "camera_configure"
            | "audio_source_set"
            | "collider_configure"
            | "rigidbody_configure"
            | "particle_system_set"
            | "component_copy_values"
            | "asset_property_set"
    )
}

fn is_structural_mcp_mutation(tool: &str) -> bool {
    matches!(
        tool,
        "play_pause"
            | "play_resume"
            | "scene_new"
            | "scene_open"
            | "scene_close"
            | "scene_set_active"
            | "scene_save"
            | "scene_save_as"
            | "scene_save_all"
            | "editor_selection_set"
            | "undo"
            | "redo"
            | "gameobject_create"
            | "gameobject_delete"
            | "gameobject_duplicate"
            | "gameobject_modify"
            | "component_add"
            | "component_remove"
            | "component_set_enabled"
            | "component_reorder"
            | "prefab_instantiate"
            | "prefab_create"
            | "importer_set"
            | "project_settings_set"
            | "sprite_slice_set"
            | "batch_execute"
            | "ui_create"
            | "render_settings_set"
            | "tilemap_create"
            | "tilemap_set_tiles"
            | "physics_settings_set"
            | "asmdef_create"
            | "tags_layers_set"
            | "build_settings_set"
            | "quality_settings_set"
            | "player_settings_set"
            | "audio_import_set"
            | "prefab_override_apply"
            | "prefab_override_revert"
            | "prefab_unpack"
            | "navmesh_bake"
            | "navmesh_clear"
            | "navmesh_settings_set"
            | "scriptable_object_create"
            | "scriptable_object_set"
            | "material_create"
            | "undo_redo"
            | "terrain_create"
            | "terrain_heights_set"
            | "terrain_layers_set"
            | "physics_material_create"
            | "sprite_atlas_create"
            | "sprite_atlas_configure"
    )
}

fn is_asset_mutating_mcp_tool(tool: &str) -> bool {
    matches!(
        tool,
        "asset_create"
            | "asset_copy"
            | "asset_move"
            | "asset_delete"
            | "asset_refresh"
            | "asset_reimport"
            | "prefab_create"
            | "animator_controller_create"
            | "script_create"
            | "scriptable_object_create"
            | "sprite_atlas_create"
            | "sprite_atlas_configure"
            | "physics_material_create"
            | "material_create"
            | "terrain_create"
            | "asmdef_create"
    )
}

/// Applies the unified post-tool Editor GUI revision bumps (hierarchy/mutation, inspector, and
/// project asset browser) for all MCP tools — including Rust-intercepted tools such as
/// `script_create` and `transform_set` so open panels refresh reliably even when file watching
/// is disabled.
pub(super) fn apply_mcp_tool_gui_revisions(bridge: &EditorBridge, tool: &str, succeeded: bool) {
    if !succeeded {
        return;
    }
    if is_structural_mcp_mutation(tool) {
        bridge.bump_mutation_revision();
    } else if is_inspector_only_mcp_mutation(tool) {
        bridge.bump_inspector_revision();
    }
    if is_asset_mutating_mcp_tool(tool) {
        bridge.bump_asset_revision();
    }
}
